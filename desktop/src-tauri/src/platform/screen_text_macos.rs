//! macOS visible screen-text reader using the Accessibility API.
//!
//! Written in the style of `insertion_macos.rs` and `field_reader.rs`:
//! - Checks Accessibility permission via `app_control_macos` without ever
//!   prompting the user.
//! - Sets `AXUIElementSetMessagingTimeout` so a slow app cannot hang YapYap.
//! - Never reads `AXSecureTextField` (neither focused nor during window walks).
//! - Prefers `AXVisibleCharacterRange` + `AXStringForRange` on the focused
//!   element; clamps to the tail of `AXNumberOfCharacters` / `AXValue` so
//!   terminals such as Ghostty never return their whole scrollback.
//! - Leaves Chromium/Electron accessibility asleep unless `options.wake` is true.
use super::{truncate_tail, FocusedRead, ReadOptions, ScreenTextSource, TextCollector};
use crate::platform::app_control_macos as app_control;
use core_foundation::{
    array::CFArray,
    base::{CFEqual, CFGetTypeID, CFRange, CFRelease, CFRetain, CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    number::CFNumber,
    string::{CFString, CFStringGetCharacters, CFStringRef},
};
use objc2::{class, msg_send, rc::autoreleasepool, runtime::AnyObject};
use std::{
    ffi::c_void,
    ptr,
    time::{Duration, Instant},
};

const AX_RANGE: u32 = 4; // kAXValueCFRangeType
const AX_UNSUPPORTED: i32 = -25205;
const AX_NO_VALUE: i32 = -25212;
const MAX_WALK_DEPTH: usize = 32;
const MAX_AX_TIMEOUT_SECS: f32 = 0.3;
const WAKE_POLL_INTERVAL: Duration = Duration::from_millis(50);

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Range {
    location: isize,
    length: isize,
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        name: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: CFTypeRef,
        name: CFTypeRef,
        parameter: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(element: CFTypeRef, name: CFTypeRef, value: CFTypeRef) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, output: *mut c_void) -> u8;
    fn AXValueCreate(kind: u32, input: *const c_void) -> CFTypeRef;
}

struct OwnedCf(usize);
impl OwnedCf {
    unsafe fn new(value: CFTypeRef) -> Option<Self> {
        (!value.is_null()).then_some(Self(value as usize))
    }

    fn raw(&self) -> CFTypeRef {
        self.0 as CFTypeRef
    }
}
impl Drop for OwnedCf {
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.raw());
        }
    }
}

fn answer(status: i32, value: CFTypeRef) -> Result<OwnedCf, i32> {
    if status != 0 {
        if !value.is_null() {
            unsafe {
                CFRelease(value);
            }
        }
        return Err(status);
    }
    unsafe { OwnedCf::new(value) }.ok_or(AX_NO_VALUE)
}

fn copy_attribute(element: &OwnedCf, name: &str) -> Result<OwnedCf, i32> {
    let name = CFString::new(name);
    let mut value = ptr::null();
    let status =
        unsafe { AXUIElementCopyAttributeValue(element.raw(), name.as_CFTypeRef(), &mut value) };
    answer(status, value)
}

fn child_element(owner: &OwnedCf, name: &str) -> Option<OwnedCf> {
    copy_attribute(owner, name)
        .ok()
        .filter(|value| unsafe { CFGetTypeID(value.raw()) == AXUIElementGetTypeID() })
}

/// Read as UTF-16 so half a surrogate pair never panics (same as `insertion_macos.rs`).
fn cf_string(value: &OwnedCf) -> Option<String> {
    unsafe {
        if CFGetTypeID(value.raw()) != CFString::type_id() {
            return None;
        }
        let string = CFString::wrap_under_get_rule(value.raw() as CFStringRef);
        let len = string.char_len();
        if len <= 0 {
            return Some(String::new());
        }
        let mut units = vec![0u16; len as usize];
        let all = CFRange::init(0, len);
        CFStringGetCharacters(string.as_concrete_TypeRef(), all, units.as_mut_ptr());
        Some(String::from_utf16_lossy(&units))
    }
}

fn text_attribute(element: &OwnedCf, name: &str) -> Option<String> {
    cf_string(&copy_attribute(element, name).ok()?)
}

fn range_attribute(element: &OwnedCf, name: &str) -> Option<Range> {
    let value = copy_attribute(element, name).ok()?;
    let mut range = Range::default();
    let ok = unsafe {
        CFGetTypeID(value.raw()) == AXValueGetTypeID()
            && AXValueGetValue(value.raw(), AX_RANGE, &mut range as *mut _ as _) != 0
    };
    (ok && range.location >= 0 && range.length >= 0).then_some(range)
}

fn number_attribute(element: &OwnedCf, name: &str) -> Option<isize> {
    let value = copy_attribute(element, name).ok()?;
    let cf = unsafe { CFType::wrap_under_get_rule(value.raw()) };
    cf.downcast::<CFNumber>()?.to_i64().map(|v| v as isize)
}

fn string_for_range(element: &OwnedCf, range: Range) -> Option<String> {
    if range.length <= 0 {
        return None;
    }
    let name = CFString::new("AXStringForRange");
    let mut value = ptr::null();
    let status = unsafe {
        let param = OwnedCf::new(AXValueCreate(AX_RANGE, &range as *const _ as _))?;
        AXUIElementCopyParameterizedAttributeValue(
            element.raw(),
            name.as_CFTypeRef(),
            param.raw(),
            &mut value,
        )
    };
    cf_string(&answer(status, value).ok()?)
}

fn is_secure_field(element: &OwnedCf) -> bool {
    ["AXRole", "AXSubrole"]
        .iter()
        .any(|attr| text_attribute(element, attr).is_some_and(|role| role == "AXSecureTextField"))
}

fn element_children(element: &OwnedCf) -> Vec<OwnedCf> {
    let array_val = copy_attribute(element, "AXVisibleChildren")
        .or_else(|_| copy_attribute(element, "AXChildren"));
    let Ok(array_val) = array_val else {
        return Vec::new();
    };
    let cf = unsafe { CFType::wrap_under_get_rule(array_val.raw()) };
    // Only the untyped array can be downcast; each item's type is checked below.
    let Some(array) = cf.downcast::<CFArray>() else {
        return Vec::new();
    };
    let ax_type_id = unsafe { AXUIElementGetTypeID() };
    let mut out = Vec::with_capacity(array.len() as usize);
    for item in array.iter() {
        let raw: CFTypeRef = *item;
        if unsafe { CFGetTypeID(raw) == ax_type_id } {
            unsafe {
                CFRetain(raw);
            }
            if let Some(owned) = unsafe { OwnedCf::new(raw) } {
                out.push(owned);
            }
        }
    }
    out
}

fn set_true(element: &OwnedCf, name: &str) -> i32 {
    let name = CFString::new(name);
    unsafe {
        AXUIElementSetAttributeValue(
            element.raw(),
            name.as_CFTypeRef(),
            CFBoolean::true_value().as_CFTypeRef(),
        )
    }
}

fn is_true(element: &OwnedCf, name: &str) -> bool {
    copy_attribute(element, name).is_ok_and(|value| unsafe {
        CFEqual(value.raw(), CFBoolean::true_value().as_CFTypeRef()) != 0
    })
}

/// Reads visible text from a text area/field, clamping to the visible range or
/// the last `max_chars` characters so terminals like Ghostty never return their
/// entire scrollback history.
fn read_visible_or_tail_text(element: &OwnedCf, max_chars: usize) -> Option<(String, bool)> {
    if max_chars == 0 {
        return None;
    }
    let cap = max_chars as isize;
    if let Some(mut visible) = range_attribute(element, "AXVisibleCharacterRange") {
        let mut truncated = false;
        if visible.length > cap {
            visible.location = visible.location.saturating_add(visible.length - cap);
            visible.length = cap;
            truncated = true;
        }
        if let Some(text) = string_for_range(element, visible) {
            if !text.trim().is_empty() {
                return Some((text, truncated));
            }
        }
    }

    // Fallback: ask for the tail range via `AXNumberOfCharacters` + `AXStringForRange`
    // before touching full `AXValue`, avoiding transferring huge scrollback buffers.
    if let Some(total) = number_attribute(element, "AXNumberOfCharacters") {
        if total > 0 {
            let truncated = total > cap;
            let len = total.min(cap);
            let loc = total.saturating_sub(len);
            if let Some(text) = string_for_range(
                element,
                Range {
                    location: loc,
                    length: len,
                },
            ) {
                if !text.trim().is_empty() {
                    return Some((text, truncated));
                }
            }
        }
    }

    None
}

fn frontmost_pid() -> Option<i32> {
    autoreleasepool(|_| unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let application: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if application.is_null() {
            return None;
        }
        let pid: i32 = msg_send![application, processIdentifier];
        (pid > 0 && pid != std::process::id() as i32).then_some(pid)
    })
}

pub(crate) struct NativeSource {
    pid: i32,
    app_id: Option<String>,
    permission: bool,
    app: Option<OwnedCf>,
}

impl NativeSource {
    #[allow(dead_code)] // Step 1 (HAN-69): called by `read_visible_text` in Step 2.
    pub(crate) fn new(options: &ReadOptions) -> Option<Self> {
        let pid = frontmost_pid()?;
        let app_id = crate::platform::app_identity::frontmost_app_id();
        Self::for_pid(pid, app_id, options)
    }

    fn for_pid(pid: i32, app_id: Option<String>, options: &ReadOptions) -> Option<Self> {
        let permission = app_control::allowed_somewhere() && app_control::allowed_in(pid);
        let app = if permission {
            let elem = unsafe { OwnedCf::new(AXUIElementCreateApplication(pid))? };
            let secs = options
                .timeout
                .as_secs_f32()
                .clamp(0.05, MAX_AX_TIMEOUT_SECS);
            unsafe {
                AXUIElementSetMessagingTimeout(elem.raw(), secs);
            }
            Some(elem)
        } else {
            None
        };
        Some(Self {
            pid,
            app_id,
            permission,
            app,
        })
    }

    fn maybe_wake(&self, deadline: Instant) {
        let Some(app) = self.app.as_ref() else {
            return;
        };
        if !matches!(copy_attribute(app, "AXFocusedUIElement"), Err(AX_NO_VALUE)) {
            return;
        }
        // Same wake strategy as `insertion_macos.rs`: Electron honors
        // `AXManualAccessibility`; Chromium browsers need `AXEnhancedUserInterface`,
        // which stays on for that process.
        if set_true(app, "AXManualAccessibility") == AX_UNSUPPORTED
            && !is_true(app, "AXEnhancedUserInterface")
        {
            set_true(app, "AXEnhancedUserInterface");
        }
        while Instant::now() < deadline {
            if !matches!(copy_attribute(app, "AXFocusedUIElement"), Err(AX_NO_VALUE)) {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return;
            }
            std::thread::sleep(WAKE_POLL_INTERVAL.min(remaining));
        }
    }
}

impl ScreenTextSource for NativeSource {
    fn has_permission(&self) -> bool {
        let _ = self.pid;
        self.permission
    }

    fn app_id(&self) -> Option<String> {
        self.app_id.clone()
    }

    fn read_focused(&mut self, max_chars: usize, deadline: Instant) -> FocusedRead {
        if Instant::now() >= deadline {
            return FocusedRead::Unavailable;
        }
        let Some(app) = self.app.as_ref() else {
            return FocusedRead::Unavailable;
        };
        let Some(focused) = child_element(app, "AXFocusedUIElement") else {
            return FocusedRead::Unavailable;
        };
        if is_secure_field(&focused) {
            return FocusedRead::Password;
        }
        match read_visible_or_tail_text(&focused, max_chars) {
            Some((text, truncated)) => FocusedRead::Text { text, truncated },
            None => FocusedRead::Unavailable,
        }
    }

    fn walk_window(&mut self, options: &ReadOptions, deadline: Instant, sink: &TextCollector) {
        if options.wake {
            self.maybe_wake(deadline);
        }
        if Instant::now() >= deadline {
            sink.mark_truncated();
            return;
        }
        let Some(app) = self.app.as_ref() else {
            return;
        };
        let Some(window) =
            child_element(app, "AXFocusedWindow").or_else(|| child_element(app, "AXMainWindow"))
        else {
            return;
        };

        let mut stack: Vec<(OwnedCf, usize, bool)> = Vec::with_capacity(64);
        stack.push((window, 0, true));

        while let Some((elem, depth, is_root)) = stack.pop() {
            if Instant::now() >= deadline {
                sink.mark_truncated();
                break;
            }
            if sink.is_full() || !sink.record_element() {
                break;
            }
            if is_secure_field(&elem) {
                continue;
            }

            let role = text_attribute(&elem, "AXRole").unwrap_or_default();
            let mut extracted_leaf = false;

            if !is_root {
                let remaining = sink.remaining_chars();
                if remaining == 0 {
                    sink.mark_truncated();
                    break;
                }
                match role.as_str() {
                    "AXTextArea" | "AXTextField" => {
                        if let Some((text, cut)) = read_visible_or_tail_text(&elem, remaining) {
                            if cut {
                                sink.mark_truncated();
                            }
                            if !sink.push_chunk(&text) {
                                break;
                            }
                            extracted_leaf = true;
                        } else if let Some(value) = text_attribute(&elem, "AXValue") {
                            let (tail, cut) = truncate_tail(value.trim(), remaining);
                            if cut {
                                sink.mark_truncated();
                            }
                            if !tail.is_empty() && !sink.push_chunk(&tail) {
                                break;
                            }
                            extracted_leaf = true;
                        }
                    }
                    "AXStaticText" => {
                        let text = text_attribute(&elem, "AXValue")
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| text_attribute(&elem, "AXTitle"));
                        if let Some(text) = text {
                            if !sink.push_chunk(&text) {
                                break;
                            }
                            extracted_leaf = true;
                        }
                    }
                    _ => {}
                }
            }

            if extracted_leaf || depth >= MAX_WALK_DEPTH {
                continue;
            }
            if matches!(
                role.as_str(),
                "AXScrollBar" | "AXMenuBar" | "AXImage" | "AXProgressIndicator"
            ) {
                continue;
            }

            let children = element_children(&elem);
            for child in children.into_iter().rev() {
                stack.push((child, depth + 1, false));
            }
        }
    }
}

#[cfg(test)]
mod measure_tests {
    use super::*;
    use crate::platform::screen_text::{
        read_visible_text, run_source_sync, ScreenText, TextCollector,
    };
    use crate::screen_words::pick_words;

    fn running_pids(bundle: &str) -> Vec<i32> {
        autoreleasepool(|_| unsafe {
            let id = CFString::new(bundle);
            let apps: *mut AnyObject = msg_send![class!(NSRunningApplication),
                runningApplicationsWithBundleIdentifier: id.as_CFTypeRef() as *const AnyObject];
            let count: usize = msg_send![apps, count];
            (0..count)
                .map(|index| {
                    let app: *mut AnyObject = msg_send![apps, objectAtIndex: index];
                    msg_send![app, processIdentifier]
                })
                .collect()
        })
    }

    fn measure_pid_once(pid: i32, bundle: &str, options: &ReadOptions) -> Option<ScreenText> {
        let started = Instant::now();
        let collector = TextCollector::new(options.max_chars, options.max_elements);
        let source = NativeSource::for_pid(pid, Some(bundle.to_lowercase()), options)?;
        Some(run_source_sync(
            source,
            options,
            started,
            started + options.timeout,
            &collector,
        ))
    }

    /// Counts only. Never the text, the words or a window title.
    fn counts(result: &ScreenText) -> String {
        format!(
            "{} | {} | {:.1} | {} | {} | {}",
            result.text.chars().count(),
            result.elements_visited,
            result.took.as_secs_f64() * 1000.0,
            result.truncated,
            result.how.as_str(),
            pick_words(&result.text, &[], 100).len(),
        )
    }

    /// Opt-in live measurement of already running apps with `wake: false`, read
    /// by process id. Never focuses, changes, or wakes anything, and prints ONLY
    /// counts and timings.
    #[test]
    #[ignore = "opt-in measurement; set YAPYAP_MEASURE_SCREEN_WORDS=1"]
    fn measure_open_windows() {
        if std::env::var("YAPYAP_MEASURE_SCREEN_WORDS").as_deref() != Ok("1") {
            return;
        }
        // Silent check: never prompts.
        let trusted = app_control::allowed_somewhere();
        println!("accessibility_trusted={trusted}");
        if !trusted {
            return;
        }
        let targets: Vec<String> = std::env::var("YAPYAP_MEASURE_APPS")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.split(',').map(|x| x.trim().to_owned()).collect())
            .unwrap_or_else(|| {
                [
                    "com.apple.Terminal",
                    "com.googlecode.iterm2",
                    "com.mitchellh.ghostty",
                    "com.apple.dt.Xcode",
                    "com.apple.Safari",
                    "com.google.Chrome",
                    "com.microsoft.VSCode",
                    "com.todesktop.230313mzl4w4u92",
                    "com.t3tools.t3code",
                    "com.openai.chat",
                    "com.openai.codex",
                    "com.anthropic.claudefordesktop",
                    "com.apple.Notes",
                    "com.apple.TextEdit",
                    "com.apple.finder",
                ]
                .into_iter()
                .map(str::to_owned)
                .collect()
            });
        let options = ReadOptions::default();
        assert!(!options.wake);
        println!("app | proc | allowed | has_window | run | chars | elements | ms | truncated | how | words_picked");
        for bundle in &targets {
            let pids = running_pids(bundle);
            if pids.is_empty() {
                println!("{bundle} | not running");
            }
            for (index, pid) in pids.into_iter().enumerate() {
                let allowed = app_control::allowed_in(pid);
                let has_window = NativeSource::for_pid(pid, None, &options)
                    .and_then(|source| source.app)
                    .is_some_and(|app| {
                        child_element(&app, "AXFocusedWindow")
                            .or_else(|| child_element(&app, "AXMainWindow"))
                            .is_some()
                    });
                for run in 1..=5 {
                    if let Some(result) = measure_pid_once(pid, bundle, &options) {
                        println!(
                            "{bundle} | {} | {allowed} | {has_window} | {run} | {}",
                            index + 1,
                            counts(&result)
                        );
                    }
                }
            }
        }
        // The path dictation will use: whatever is in front right now.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("runtime");
        let result = runtime.block_on(read_visible_text(ReadOptions::default()));
        println!("frontmost | {}", counts(&result));
    }

    const SECRET: &str = "SecretFixtureZebra";

    /// A Chrome of our own with a temporary profile. Closed and removed on drop.
    struct SyntheticChrome {
        child: std::process::Child,
        dir: std::path::PathBuf,
    }
    impl Drop for SyntheticChrome {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            std::thread::sleep(Duration::from_millis(500));
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn synthetic_chrome(name: &str, password_attributes: &str) -> SyntheticChrome {
        let dir = std::env::temp_dir().join(format!("yapyap-wake-{}-{name}", std::process::id()));
        std::fs::create_dir_all(dir.join("profile")).expect("temporary profile");
        let page = dir.join("synthetic.html");
        std::fs::write(
            &page,
            format!(
                r#"<!doctype html><meta charset="utf-8"><title>Synthetic fixture</title>
<h1>YapYap Screen Words Synthetic Fixture</h1>
<p>Inspecting liveTranscription.ts, screen_words.rs, and tokio-tungstenite with GraphQL and WebSocket.</p>
<p>Ask Priya and Kowalski about Ghostty, Playwright, and Supabase deployment on Kubernetes.</p>
<input type="password" value="{SECRET}" {password_attributes}>"#
            ),
        )
        .expect("synthetic page");
        let child = std::process::Command::new(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        )
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        // Keeps the temporary profile away from the real Keychain.
        .args(["--use-mock-keychain", "--password-store=basic"])
        .args(["--no-first-run", "--no-default-browser-check"])
        .args(["--disable-extensions", "--disable-sync"])
        .arg("--disable-backgrounding-occluded-windows")
        .arg(format!("--app=file://{}", page.display()))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("start synthetic Chrome");
        std::thread::sleep(Duration::from_secs(4));
        SyntheticChrome { child, dir }
    }

    fn report(phase: &str, run: usize, pid: i32, options: &ReadOptions) {
        let Some(result) = measure_pid_once(pid, "com.google.Chrome", options) else {
            println!("{phase} | {run} | no source");
            return;
        };
        let found = pick_words(&result.text, &[], 100)
            .iter()
            .any(|word| word == "liveTranscription.ts");
        println!(
            "{phase} | {run} | {} | {found} | {}",
            counts(&result),
            result.text.contains(SECRET),
        );
    }

    /// Opt-in check of `wake: false` against `wake: true` on made-up text only.
    /// Opens a window, so the Mac must have been idle for 120 seconds.
    #[test]
    #[ignore = "opt-in Chromium wake test; set YAPYAP_MEASURE_CHROMIUM_WAKE=1 when idle >= 120s"]
    fn measure_chromium_wake() {
        if std::env::var("YAPYAP_MEASURE_CHROMIUM_WAKE").as_deref() != Ok("1") {
            return;
        }
        let idle = crate::user_activity::idle_for().unwrap_or(Duration::ZERO);
        if idle < Duration::from_secs(120) {
            println!("SKIPPED_NOT_IDLE idle_secs={:.0}", idle.as_secs_f64());
            return;
        }
        if !app_control::allowed_somewhere() {
            println!("SKIPPED_NO_ACCESSIBILITY");
            return;
        }
        let asleep = ReadOptions::default();
        let waking = ReadOptions {
            wake: true,
            timeout: Duration::from_millis(2_500),
            ..Default::default()
        };
        println!("phase | run | chars | elements | ms | truncated | how | words_picked | term_found | secret_read");
        {
            let chrome = synthetic_chrome("page", "");
            let pid = chrome.child.id() as i32;
            for run in 1..=5 {
                report("wake_false_before", run, pid, &asleep);
            }
            report("wake_true_cold", 1, pid, &waking);
            for run in 1..=3 {
                std::thread::sleep(Duration::from_millis(500));
                report("wake_false_after", run, pid, &asleep);
            }
        }
        {
            let chrome = synthetic_chrome("password", "autofocus");
            let pid = chrome.child.id() as i32;
            report("password_wake_false", 1, pid, &asleep);
            report("password_wake_true", 1, pid, &waking);
            std::thread::sleep(Duration::from_millis(500));
            report("password_after", 1, pid, &asleep);
        }
    }
}
