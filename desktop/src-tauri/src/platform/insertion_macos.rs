//! macOS: remembers where each dictation started and pastes its words there.
//!
//! The clipboard carries the words. What the user had copied is saved first and
//! put back shortly after the paste, unless they copied something newer. A
//! clipboard that can't be saved never blocks a paste; the result says so.
//! AppKit's clipboard belongs to the main thread. Accessibility questions don't:
//! another app can take its time to answer, and meanwhile the shortcut and the
//! overlay have to keep working.
use crate::platform::app_control_macos as app_control;
use crate::platform::clipboard_shared::{restore_if_owned, ClipboardAdapter};
use crate::platform::insertion_shared::{
    apart_from, code, validate_text, Backup, DestinationAdapter, InsertionResult, Targets,
};
use core_foundation::{
    base::{CFEqual, CFGetTypeID, CFRange, CFRelease, CFRetain, CFTypeRef, TCFType},
    boolean::CFBoolean,
    string::{CFString, CFStringGetCharacters, CFStringRef},
};
use objc2::{class, msg_send, rc::autoreleasepool, runtime::AnyObject};
use std::{
    ffi::c_void,
    ptr,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};

/// Room for a large screenshot or photo. Anything bigger is not put back.
const MAX_CLIPBOARD_BYTES: usize = 256 * 1024 * 1024;
const MAX_ITEMS: usize = 256;
const MAX_FORMATS: usize = 512;
/// The app needs a moment to read the clipboard before it's put back.
const PASTE_SETTLE: Duration = Duration::from_millis(250);
/// Longer than the wait for an earlier paste to put its clipboard back.
const TURN_PATIENCE: Duration = Duration::from_secs(5);
const KEYS_PATIENCE: Duration = Duration::from_secs(4);
const MODIFIERS: u64 = (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20); // Shift/Control/Option/Command
/// kAXValueCFRangeType
const AX_RANGE: u32 = 4;
/// Next to our words, this keeps them out of clipboard managers. See
/// nspasteboard.org.
const NOT_FOR_HISTORY: &str = "org.nspasteboard.TransientType";
/// NSPasteboardContentsCurrentHostOnly: not offered to the user's other devices.
const THIS_MAC_ONLY: usize = 1;
const AX_UNSUPPORTED: i32 = -25205;
const AX_NO_VALUE: i32 = -25212;
// A cold Electron tree took about 1.5 s to appear in manual checks, and Chrome
// web content about 2 s. The recording doesn't wait for this.
const WAKE_POLLS: u32 = 50;
const WAKE_INTERVAL: Duration = Duration::from_millis(100);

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
    fn AXUIElementIsAttributeSettable(
        element: CFTypeRef,
        name: CFTypeRef,
        settable: *mut u8,
    ) -> i32;
    fn AXUIElementSetAttributeValue(element: CFTypeRef, name: CFTypeRef, value: CFTypeRef) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, output: *mut c_void) -> u8;
    fn AXValueCreate(kind: u32, input: *const c_void) -> CFTypeRef;
}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventCreateKeyboardEvent(source: CFTypeRef, key: u16, down: bool) -> CFTypeRef;
    fn CGEventSetFlags(event: CFTypeRef, flags: u64);
    fn CGEventPost(tap: u32, event: CFTypeRef);
}

// Owned immutable CF objects (AX remote handles and CG events). CF retain/release
// are thread-safe, and AX messages are sent under `WORK` only. Store an opaque
// address so no Objective-C pointer escapes a callback.
struct OwnedCf(usize);
impl OwnedCf {
    unsafe fn new(value: CFTypeRef) -> Result<Self, String> {
        if value.is_null() {
            Err(code::NOWHERE.into())
        } else {
            Ok(Self(value as usize))
        }
    }
    fn raw(&self) -> CFTypeRef {
        self.0 as CFTypeRef
    }
}
impl Clone for OwnedCf {
    fn clone(&self) -> Self {
        unsafe {
            CFRetain(self.raw());
        }
        Self(self.0)
    }
}
impl Drop for OwnedCf {
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.raw());
        }
    }
}
impl PartialEq for OwnedCf {
    fn eq(&self, other: &Self) -> bool {
        unsafe { CFEqual(self.raw(), other.raw()) != 0 }
    }
}

#[derive(Clone, PartialEq)]
struct Target {
    pid: i32,
    window: Option<OwnedCf>,
    /// None where the app doesn't say which control has the focus.
    focus: Option<OwnedCf>,
    /// None where the app doesn't report a text cursor, as in some terminals.
    selection: Option<Range>,
}

impl Target {
    fn same_window(&self, other: &Target) -> bool {
        self.pid == other.pid && self.window == other.window
    }
    fn same_field(&self, other: &Target) -> bool {
        self.same_window(other) && self.focus == other.focus
    }
}

/// Clipboard items, each with its types and their bytes in the source's order.
#[derive(Clone, Default, Debug, PartialEq)]
struct ClipboardSnapshot(Vec<Vec<(String, Vec<u8>)>>);

#[derive(Default)]
struct InsertionData {
    targets: Targets<Target>,
    /// Where nothing seemed to take text. Asking again there pastes anyway.
    refused: Option<Target>,
    /// Windows where the user did that. They aren't questioned again.
    trusted: Vec<Target>,
}
#[derive(Default)]
pub struct InsertionState {
    data: Mutex<InsertionData>,
    /// Held from writing the words until the user's clipboard is back, so a
    /// second dictation never saves the first one's words as the user's.
    clipboard: Arc<tokio::sync::Mutex<()>>,
}

impl InsertionState {
    fn data(&self) -> Result<MutexGuard<'_, InsertionData>, String> {
        self.data.lock().map_err(|_| code::STATE_UNAVAILABLE.into())
    }
}

/// One piece of work at a time: a capture must not run in the middle of a paste.
static WORK: Mutex<()> = Mutex::new(());

/// For accessibility questions, which wait for another app.
async fn off_main<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(&AppHandle) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // A panic elsewhere leaves nothing half-done that the next work relies on.
        let _one = WORK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        autoreleasepool(|_| work(&app))
    })
    .await
    .map_err(|_| code::APP_UNAVAILABLE.to_string())?
}

/// For the clipboard. Blocks its caller, so never call it on the main thread.
fn on_main<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(&AppHandle) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (send, receive) = std::sync::mpsc::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(autoreleasepool(|_| work(&handle)));
    })
    .map_err(|_| code::APP_UNAVAILABLE)?;
    receive
        .recv()
        .map_err(|_| code::APP_UNAVAILABLE.to_string())?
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
    unsafe { OwnedCf::new(value) }.map_err(|_| AX_NO_VALUE)
}
fn copy_attribute(element: &OwnedCf, name: &str) -> Result<OwnedCf, i32> {
    let name = CFString::new(name);
    let mut value = ptr::null();
    let status =
        unsafe { AXUIElementCopyAttributeValue(element.raw(), name.as_CFTypeRef(), &mut value) };
    answer(status, value)
}
/// Another element, such as the focused window or control.
fn element(owner: &OwnedCf, name: &str) -> Option<OwnedCf> {
    copy_attribute(owner, name)
        .ok()
        .filter(|value| unsafe { CFGetTypeID(value.raw()) == AXUIElementGetTypeID() })
}
/// Read as UTF-16, because an app may answer with half an emoji. `to_string`
/// panics on that.
fn text(value: &OwnedCf) -> Option<String> {
    unsafe {
        if CFGetTypeID(value.raw()) != CFString::type_id() {
            return None;
        }
        let string = CFString::wrap_under_get_rule(value.raw() as CFStringRef);
        let mut units = vec![0u16; string.char_len() as usize];
        let all = CFRange::init(0, string.char_len());
        CFStringGetCharacters(string.as_concrete_TypeRef(), all, units.as_mut_ptr());
        Some(String::from_utf16_lossy(&units))
    }
}
fn text_attribute(element: &OwnedCf, name: &str) -> Option<String> {
    text(&copy_attribute(element, name).ok()?)
}
/// Offsets only: never AXValue, AXSelectedText or window titles.
fn selection(focus: &OwnedCf) -> Option<Range> {
    let value = copy_attribute(focus, "AXSelectedTextRange").ok()?;
    let mut range = Range::default();
    let read = unsafe {
        CFGetTypeID(value.raw()) == AXValueGetTypeID()
            && AXValueGetValue(value.raw(), AX_RANGE, &mut range as *mut _ as _) != 0
    };
    (read && range.location >= 0 && range.length >= 0).then_some(range)
}
/// Chrome and Electron report a cursor for everything, also for buttons and
/// pages without a selected box, but it can only be moved where text goes.
/// Without an answer the app is trusted.
fn cursor_moves(focus: &OwnedCf) -> bool {
    let name = CFString::new("AXSelectedTextRange");
    let mut settable = 1;
    let status =
        unsafe { AXUIElementIsAttributeSettable(focus.raw(), name.as_CFTypeRef(), &mut settable) };
    status != 0 || settable != 0
}
/// The character in front of the cursor or the selected text, so that words
/// pasted after others get a space. The only text read here, and never in
/// password boxes.
fn character_before_cursor(target: &Target) -> Option<char> {
    let (focus, selection) = (target.focus.as_ref()?, target.selection?);
    let secure = ["AXRole", "AXSubrole"]
        .iter()
        .any(|name| text_attribute(focus, name).is_some_and(|role| role == "AXSecureTextField"));
    if secure || selection.location == 0 {
        return None;
    }
    let range = Range {
        location: selection.location - 1,
        length: 1,
    };
    let name = CFString::new("AXStringForRange");
    let mut value = ptr::null();
    let status = unsafe {
        let range = OwnedCf::new(AXValueCreate(AX_RANGE, &range as *const _ as _)).ok()?;
        AXUIElementCopyParameterizedAttributeValue(
            focus.raw(),
            name.as_CFTypeRef(),
            range.raw(),
            &mut value,
        )
    };
    text(&answer(status, value).ok()?)?.chars().next_back()
}
fn frontmost() -> Result<*mut AnyObject, String> {
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let application: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if application.is_null() {
            Err(code::NOWHERE.into())
        } else {
            Ok(application)
        }
    }
}
fn front_pid() -> Result<i32, String> {
    Ok(unsafe { msg_send![frontmost()?, processIdentifier] })
}
fn app_element(pid: i32) -> Result<OwnedCf, String> {
    let app = unsafe { OwnedCf::new(AXUIElementCreateApplication(pid))? };
    unsafe {
        AXUIElementSetMessagingTimeout(app.raw(), 0.3);
    }
    Ok(app)
}

// Chromium and Electron build their accessibility tree only after an assistive
// client asks, so until then their focused input reports no value.
fn chromium_app(application: *mut AnyObject) -> bool {
    let path = unsafe {
        let url: *mut AnyObject = msg_send![application, bundleURL];
        if url.is_null() {
            return false;
        }
        match string_value(msg_send![url, path]) {
            Ok(path) => path,
            Err(_) => return false,
        }
    };
    chromium_bundle(std::path::Path::new(&path))
}
/// True when `pid` belongs to a Chromium or Electron bundle.
pub(crate) fn is_chromium_pid(pid: i32) -> bool {
    autoreleasepool(|_| unsafe {
        let application: *mut AnyObject = msg_send![class!(NSRunningApplication),
            runningApplicationWithProcessIdentifier: pid];
        !application.is_null() && chromium_app(application)
    })
}
// Chrome and every Electron app ship Chromium's crash handler in a framework.
fn chromium_bundle(bundle: &std::path::Path) -> bool {
    std::fs::read_dir(bundle.join("Contents/Frameworks")).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry.file_name().to_string_lossy().ends_with(".framework")
                && entry
                    .path()
                    .join("Versions/Current/Helpers/chrome_crashpad_handler")
                    .exists()
        })
    })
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
/// Checks whether a Chromium/Electron app element already exposes focus; if not
/// and `wake` is true, sends the wake attribute at most once (Electron honors
/// `AXManualAccessibility`, Chromium browsers need `AXEnhancedUserInterface`,
/// which stays on for that process). Returns `true` when already awake.
pub(crate) fn chromium_app_awake_or_wake(app_raw: CFTypeRef, wake: bool) -> bool {
    if app_raw.is_null() {
        return true;
    }
    unsafe {
        CFRetain(app_raw);
    }
    let Ok(app) = (unsafe { OwnedCf::new(app_raw) }) else {
        return true;
    };
    if !matches!(copy_attribute(&app, "AXFocusedUIElement"), Err(AX_NO_VALUE)) {
        return true;
    }
    if wake
        && set_true(&app, "AXManualAccessibility") == AX_UNSUPPORTED
        && !is_true(&app, "AXEnhancedUserInterface")
    {
        set_true(&app, "AXEnhancedUserInterface");
    }
    false
}
// True once the frontmost input is readable or waking it cannot help. Wakes
// at most once per capture: re-sending Chrome's flag restarts its tree build.
fn destination_awake(wake: bool) -> bool {
    let Ok(application) = frontmost() else {
        return true;
    };
    let pid: i32 = unsafe { msg_send![application, processIdentifier] };
    if pid == std::process::id() as i32
        || !app_control::allowed_somewhere()
        || !chromium_app(application)
    {
        return true;
    }
    let Ok(app) = app_element(pid) else {
        return true;
    };
    chromium_app_awake_or_wake(app.raw(), wake)
}
// Waits while a woken destination builds its tree.
async fn wake_destination(app: &AppHandle) {
    for poll in 0..WAKE_POLLS {
        if off_main(app, move |_| Ok(destination_awake(poll == 0)))
            .await
            .unwrap_or(true)
        {
            return;
        }
        tokio::time::sleep(WAKE_INTERVAL).await;
    }
}
struct NativeDestination;
impl DestinationAdapter for NativeDestination {
    type Target = Target;
    fn capture() -> Result<Target, String> {
        target()
    }
    fn verify(original: &Target) -> Result<(), String> {
        same_target(original)
    }
    fn dispatch_paste() -> Result<(), String> {
        paste()
    }
}

fn target() -> Result<Target, String> {
    let pid = front_pid()?;
    typing_allowed(pid, || {
        app_control::allowed_somewhere()
            && unsafe { CGPreflightPostEventAccess() }
            && app_control::allowed_in(pid)
    })?;
    let app = app_element(pid)?;
    let focus = element(&app, "AXFocusedUIElement");
    Ok(Target {
        pid,
        window: element(&app, "AXFocusedWindow"),
        selection: focus.as_ref().and_then(selection),
        focus,
    })
}
/// YapYap's own window comes first: typing there needs no permission.
fn typing_allowed(pid: i32, allowed: impl FnOnce() -> bool) -> Result<(), String> {
    if pid == std::process::id() as i32 {
        return Err(code::SELF_FOCUSED.into());
    }
    if !allowed() {
        return Err(code::ACCESSIBILITY_DENIED.into());
    }
    Ok(())
}
/// Controls that never take text. Anything else is trusted: an app that says
/// little about itself, such as a terminal, still gets its paste.
fn rejects_text(role: &str, has_cursor: bool) -> bool {
    !has_cursor
        && matches!(
            role,
            "AXButton"
                | "AXCheckBox"
                | "AXRadioButton"
                | "AXPopUpButton"
                | "AXMenuButton"
                | "AXMenu"
                | "AXMenuBar"
                | "AXMenuBarItem"
                | "AXMenuItem"
                | "AXLink"
                | "AXImage"
                | "AXList"
                | "AXTable"
                | "AXOutline"
                | "AXBrowser"
                | "AXTabGroup"
                | "AXToolbar"
                | "AXSlider"
                | "AXScrollBar"
                | "AXProgressIndicator"
                | "AXWebArea"
        )
}
/// Finder's desktop calls itself a window, with the role of a scroll area.
fn is_desktop(window_role: &str, reports_cursor: bool) -> bool {
    !reports_cursor && window_role == "AXScrollArea"
}
fn nowhere_to_type(target: &Target) -> bool {
    let reports_cursor = target.selection.is_some();
    let on_desktop = target
        .window
        .as_ref()
        .and_then(|window| text_attribute(window, "AXRole"))
        .is_some_and(|role| is_desktop(&role, reports_cursor));
    if on_desktop {
        return true;
    }
    match &target.focus {
        Some(focus) => {
            let has_cursor = reports_cursor && cursor_moves(focus);
            text_attribute(focus, "AXRole").is_some_and(|role| rejects_text(&role, has_cursor))
        }
        // No window and no focus: the app in front has nothing open.
        None => target.window.is_none(),
    }
}
fn guard_matches(
    same_field: bool,
    selection: Option<Range>,
    original_selection: Option<Range>,
) -> Result<(), String> {
    // The mouse pointer is deliberately not compared: moving it does not change
    // where Command+V lands. A click that moves focus or the caret is caught here.
    if !same_field {
        return Err(code::FOCUS_CHANGED.into());
    }
    if selection != original_selection {
        return Err(code::CARET_MOVED.into());
    }
    Ok(())
}
fn same_target(original: &Target) -> Result<(), String> {
    let current = target()?;
    guard_matches(
        current.same_field(original),
        current.selection,
        original.selection,
    )
}

#[cfg(not(test))]
unsafe fn board() -> *mut AnyObject {
    msg_send![class!(NSPasteboard), generalPasteboard]
}
/// Tests use a clipboard of their own, never the user's.
#[cfg(test)]
unsafe fn board() -> *mut AnyObject {
    msg_send![class!(NSPasteboard), pasteboardWithName:
        ns_string(&format!("yapyap-test-{}", std::process::id()))]
}
fn sequence() -> isize {
    unsafe { msg_send![board(), changeCount] }
}
unsafe fn ns_string(text: &str) -> *mut AnyObject {
    // CFString is toll-free bridged to NSString; return an autoreleased retain.
    let value = CFString::new(text);
    let object = value.as_CFTypeRef() as *mut AnyObject;
    let object: *mut AnyObject = msg_send![object, retain];
    msg_send![object, autorelease]
}
unsafe fn string_value(value: *mut AnyObject) -> Result<String, String> {
    if value.is_null() {
        return Err(code::CLIPBOARD_CHANGED.into());
    }
    let value = CFString::wrap_under_get_rule(value as _);
    Ok(value.to_string())
}
/// File promises describe something the source app would do, not data to save.
fn promised_type(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.contains("filepromise")
        || name.contains("filespromise")
        || name.contains("file-promise")
        || name.starts_with("com.apple.pasteboard.promised-file-")
}
fn read_clipboard(limit: usize) -> Backup<ClipboardSnapshot> {
    let mut snapshot = Vec::new();
    let (mut total, mut formats, mut lost) = (0usize, 0usize, false);
    unsafe {
        let types: *mut AnyObject = msg_send![board(), types];
        let offered: usize = if types.is_null() {
            0
        } else {
            msg_send![types, count]
        };
        let items: *mut AnyObject = msg_send![board(), pasteboardItems];
        let count: usize = if items.is_null() {
            0
        } else {
            msg_send![items, count]
        };
        for index in 0..count.min(MAX_ITEMS) {
            let item: *mut AnyObject = msg_send![items, objectAtIndex: index];
            let types: *mut AnyObject = msg_send![item, types];
            let count: usize = msg_send![types, count];
            let mut saved = Vec::new();
            for index in 0..count {
                let kind: *mut AnyObject = msg_send![types, objectAtIndex: index];
                let Ok(name) = string_value(kind) else {
                    continue;
                };
                formats += 1;
                if promised_type(&name) || formats > MAX_FORMATS {
                    lost = true;
                    continue;
                }
                // Missing where the user keeps other apps from reading the
                // clipboard, and for text macOS would convert from UTF-8.
                let data: *mut AnyObject = msg_send![item, dataForType: kind];
                if data.is_null() {
                    continue;
                }
                let length: usize = msg_send![data, length];
                if length > limit - total {
                    lost = true;
                    continue;
                }
                let bytes: *const u8 = msg_send![data, bytes];
                let content = if length == 0 || bytes.is_null() {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(bytes, length).to_vec()
                };
                total += content.len();
                saved.push((name, content));
            }
            if saved.is_empty() {
                lost = true;
            } else {
                snapshot.push(saved);
            }
        }
        if count > MAX_ITEMS || (offered > 0 && snapshot.is_empty()) {
            lost = true;
        }
    }
    Backup {
        contents: ClipboardSnapshot(snapshot),
        lost,
    }
}
fn write_clipboard(snapshot: &ClipboardSnapshot, expected: isize) -> Result<isize, String> {
    write_items(snapshot, expected, || unsafe {
        msg_send![board(), clearContents]
    })
}
/// Our words, only there to be pasted.
fn write_words(text: &str, expected: isize) -> Result<isize, String> {
    let mut words = plain_text(text);
    words.0[0].push((NOT_FOR_HISTORY.into(), Vec::new()));
    write_items(&words, expected, || unsafe {
        msg_send![board(), prepareForNewContentsWithOptions: THIS_MAC_ONLY]
    })
}
// Construct every item before clearing. The expected change count guards reads,
// delayed providers and restores; NSPasteboard has no atomic compare-and-swap.
fn write_items(
    snapshot: &ClipboardSnapshot,
    expected: isize,
    clear: impl FnOnce() -> isize,
) -> Result<isize, String> {
    unsafe {
        let objects: *mut AnyObject = msg_send![class!(NSMutableArray), array];
        for saved in &snapshot.0 {
            let item: *mut AnyObject = msg_send![class!(NSPasteboardItem), new];
            let item: *mut AnyObject = msg_send![item, autorelease];
            for (name, bytes) in saved {
                let data: *mut AnyObject =
                    msg_send![class!(NSData), dataWithBytes: bytes.as_ptr(), length: bytes.len()];
                let ok: bool = msg_send![item, setData: data, forType: ns_string(name)];
                if !ok {
                    return Err(code::CLIPBOARD_WRITE_FAILED.into());
                }
            }
            let _: () = msg_send![objects, addObject: item];
        }
        if sequence() != expected {
            return Err(code::CLIPBOARD_CHANGED.into());
        }
        let changed = clear();
        if sequence() != changed {
            return Err(code::CLIPBOARD_CHANGED.into());
        }
        if !snapshot.0.is_empty() {
            let ok: bool = msg_send![board(), writeObjects: objects];
            if !ok {
                return Err(code::CLIPBOARD_WRITE_FAILED.into());
            }
        }
        Ok(sequence())
    }
}
struct NativeClipboard;
impl ClipboardAdapter for NativeClipboard {
    type Snapshot = ClipboardSnapshot;
    type Revision = isize;
    fn back_up() -> Backup<Self::Snapshot> {
        read_clipboard(MAX_CLIPBOARD_BYTES)
    }
    fn revision() -> Self::Revision {
        sequence()
    }
    fn contains_text(expected: &str) -> bool {
        clipboard_contains_text(expected)
    }
    fn restore(snapshot: &Self::Snapshot, revision: Self::Revision) -> Result<(), String> {
        write_clipboard(snapshot, revision).map(|_| ())
    }
}

/// Where the user keeps apps from reading the clipboard, even our own words
/// read as nothing. The change count, always checked too, then has to do.
fn clipboard_contains_text(expected: &str) -> bool {
    unsafe {
        let value: *mut AnyObject =
            msg_send![board(), stringForType: ns_string("public.utf8-plain-text")];
        string_value(value).map_or(true, |text| text == expected)
    }
}
fn plain_text(text: &str) -> ClipboardSnapshot {
    ClipboardSnapshot(vec![vec![(
        "public.utf8-plain-text".into(),
        text.as_bytes().to_vec(),
    )]])
}
const COMMAND: u64 = 1 << 20;
/// Command+V as key, down and flags. Command itself is let go too: otherwise
/// macOS reports it as held until the next key, and the next paste waits.
const PASTE_KEYS: [(u16, bool, u64); 4] = [
    (55, true, COMMAND),
    (9, true, COMMAND),
    (9, false, COMMAND),
    (55, false, 0),
];

fn paste() -> Result<(), String> {
    if !app_control::allowed_somewhere() || !unsafe { CGPreflightPostEventAccess() } {
        return Err(code::ACCESSIBILITY_DENIED.into());
    }
    // Allocate every event before posting any. Posting is void: acceptance by
    // the destination is never claimed and the session latch prevents repeats.
    let mut events = Vec::with_capacity(PASTE_KEYS.len());
    for (key, down, flags) in PASTE_KEYS {
        let event = unsafe { OwnedCf::new(CGEventCreateKeyboardEvent(ptr::null(), key, down))? };
        unsafe { CGEventSetFlags(event.raw(), flags) };
        events.push(event);
    }
    for event in &events {
        unsafe { CGEventPost(0, event.raw()) };
    }
    Ok(())
}

fn modifiers_held() -> bool {
    unsafe { CGEventSourceFlagsState(1) & MODIFIERS != 0 }
}

/// The user's clipboard, waiting to replace the words we put there.
struct Restore {
    previous: ClipboardSnapshot,
    sequence: isize,
    text: String,
}
impl Restore {
    /// Does nothing if the user copied something newer.
    fn put_back(&self) {
        let _ = restore_if_owned::<NativeClipboard>(&self.previous, self.sequence, &self.text);
    }
}

/// Pastes the words where the dictation started. Returns as soon as the keys
/// are sent; the caller finishes the returned `Restore` afterwards.
async fn paste_words(
    app: &AppHandle,
    session_id: String,
    text: String,
) -> Result<(InsertionResult, Target, Restore), String> {
    validate_text(&text)?;
    // Command+V with the shortcut's own keys held is a different command.
    let deadline = Instant::now() + KEYS_PATIENCE;
    while modifiers_held() {
        if Instant::now() >= deadline {
            return Err(code::MODIFIERS_HELD.into());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    off_main(app, move |app| {
        let original = app
            .state::<InsertionState>()
            .data()?
            .targets
            .pending(&session_id)?;
        NativeDestination::verify(&original)?;
        let text = apart_from(character_before_cursor(&original), &text);
        let (restore, lost) = on_main(app, move |_| replace_clipboard(text))?;
        // Recheck after saving the clipboard, immediately before the paste.
        let verified = NativeDestination::verify(&original);
        let pid = original.pid;
        on_main(app, move |app| {
            let ready = verified.and_then(|()| {
                if front_pid()? != pid {
                    return Err(code::FOCUS_CHANGED.into());
                }
                if modifiers_held() {
                    return Err(code::MODIFIERS_HELD.into());
                }
                if !clipboard_contains_text(&restore.text)
                    || NativeClipboard::revision() != restore.sequence
                {
                    return Err(code::CLIPBOARD_CHANGED.into());
                }
                app.state::<InsertionState>()
                    .data()?
                    .targets
                    .claim(&session_id)
            });
            if let Err(error) = ready {
                restore.put_back();
                return Err(error);
            }
            let result = InsertionResult::attempted(NativeDestination::dispatch_paste(), lost);
            Ok((result, original, restore))
        })
    })
    .await
}

/// Saves the user's clipboard and puts the words in its place.
fn replace_clipboard(text: String) -> Result<(Restore, bool), String> {
    let before = sequence();
    let Backup { contents, lost } = NativeClipboard::back_up();
    let sequence = match write_words(&text, before) {
        Ok(sequence) => sequence,
        Err(error) => {
            // Only our own half-finished write is undone, never a newer copy.
            if error == code::CLIPBOARD_WRITE_FAILED {
                let _ = write_clipboard(&contents, sequence());
            }
            return Err(error);
        }
    };
    let restore = Restore {
        previous: contents,
        sequence,
        text,
    };
    Ok((restore, lost))
}

/// Our paste moved the caret. A dictation started in the same spot meanwhile
/// belongs right after it.
fn follow_paste(state: &InsertionState, original: &Target) {
    let Ok(now) = target() else { return };
    if !now.same_field(original) {
        return;
    }
    if let Ok(mut data) = state.data() {
        data.targets.follow(|waiting| {
            if waiting == original {
                *waiting = now.clone();
            }
        });
    }
}

/// Remembers where this dictation's words go. `again` means the user asked to
/// paste at the current place after being told there was nowhere to.
///
/// Can take two seconds while Chrome or an Electron app builds its
/// accessibility tree, so the recording must not wait for it.
#[tauri::command]
pub async fn capture_dictation_target(
    app: AppHandle,
    session_id: String,
    again: bool,
) -> Result<(), String> {
    let id = session_id.clone();
    let front = off_main(&app, move |app| {
        app.state::<InsertionState>().data()?.targets.forget(&id);
        front_pid()
    })
    .await?;
    wake_destination(&app).await;
    off_main(&app, move |app| {
        let state = app.state::<InsertionState>();
        let found = NativeDestination::capture()?;
        if found.pid != front {
            return Err(code::FOCUS_CHANGED.into());
        }
        let nowhere = nowhere_to_type(&found);
        let mut data = state.data()?;
        let insisted =
            again && matches!(&data.refused, Some(refused) if refused.same_field(&found));
        let mut trusted = data.trusted.iter().any(|known| known.same_window(&found));
        if insisted && !trusted {
            data.trusted.push(found.clone());
            trusted = true;
        }
        if !trusted && nowhere {
            data.refused = Some(found);
            return Err(code::NOWHERE.into());
        }
        data.targets.remember(session_id, found);
        Ok(())
    })
    .await
}
#[tauri::command]
pub async fn discard_dictation_target(app: AppHandle, session_id: String) -> Result<(), String> {
    app.state::<InsertionState>()
        .data()?
        .targets
        .forget(&session_id);
    Ok(())
}
/// Answers right after the paste, so the overlay can say it's done, and puts
/// the clipboard back afterwards.
#[tauri::command]
pub async fn insert_dictation_text(
    app: AppHandle,
    session_id: String,
    text: String,
) -> InsertionResult {
    let turn = app.state::<InsertionState>().clipboard.clone().lock_owned();
    let Ok(turn) = tokio::time::timeout(TURN_PATIENCE, turn).await else {
        return InsertionResult::refused(code::CLIPBOARD_BUSY);
    };
    match paste_words(&app, session_id, text).await {
        Ok((result, original, restore)) => {
            tauri::async_runtime::spawn(async move {
                let _turn = turn;
                tokio::time::sleep(PASTE_SETTLE).await;
                let _ = off_main(&app, move |app| {
                    follow_paste(&app.state::<InsertionState>(), &original);
                    on_main(app, move |_| {
                        restore.put_back();
                        Ok(())
                    })
                })
                .await;
            });
            result
        }
        Err(error) => InsertionResult::refused(error),
    }
}
/// A plain copy the user asked for. It replaces the clipboard for good.
#[tauri::command]
pub async fn copy_text(app: AppHandle, text: String) -> Result<(), String> {
    validate_text(&text)?;
    off_main(&app, move |app| {
        on_main(app, move |_| {
            write_clipboard(&plain_text(&text), sequence()).map(|_| ())
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_foundation::string::CFStringCreateWithCharacters;
    /// What an app answers for the one unit in front of the cursor after an emoji.
    #[test]
    fn half_an_emoji_is_read_without_failing() {
        let read = |units: &[u16]| {
            let value = unsafe {
                OwnedCf::new(CFStringCreateWithCharacters(
                    ptr::null(),
                    units.as_ptr(),
                    units.len() as isize,
                ) as CFTypeRef)
            };
            text(&value.unwrap())
        };
        assert_eq!(read(&[0xde00]).as_deref(), Some("\u{fffd}"));
        assert_eq!(read(&[0xd83d, 0xde00]).as_deref(), Some("😀"));
        assert_eq!(read(&[]).as_deref(), Some(""));
        assert_eq!(apart_from(Some('\u{fffd}'), "Hello"), "Hello");
    }
    #[test]
    fn paste_lets_go_of_every_key() {
        for (key, ..) in PASTE_KEYS {
            let last = PASTE_KEYS.iter().rfind(|(other, ..)| *other == key);
            assert!(last.is_some_and(|(_, down, _)| !down));
        }
        let (_, _, flags) = PASTE_KEYS[PASTE_KEYS.len() - 1];
        assert_eq!(flags & MODIFIERS, 0);
    }
    #[test]
    fn own_window_needs_no_permission() {
        let own = std::process::id() as i32;
        assert_eq!(
            typing_allowed(own, || false),
            Err(code::SELF_FOCUSED.to_string())
        );
        assert_eq!(
            typing_allowed(own + 1, || false),
            Err(code::ACCESSIBILITY_DENIED.to_string())
        );
        assert_eq!(typing_allowed(own + 1, || true), Ok(()));
    }
    #[test]
    fn file_promises_are_skipped_and_concrete_formats_saved() {
        for name in [
            "com.apple.pasteboard.promised-file-url",
            "com.apple.pasteboard.promised-file-content-type",
            "com.apple.NSFilePromiseItemMetaData",
            "NSFilesPromisePboardType",
            "public.file-promise",
        ] {
            assert!(promised_type(name));
        }
        for name in [
            "public.file-url",
            "public.rtf",
            "public.png",
            "public.utf8-plain-text",
            "com.yapyap.custom",
        ] {
            assert!(!promised_type(name));
        }
    }
    #[test]
    fn only_controls_that_never_take_text_count_as_nowhere() {
        for role in ["AXList", "AXButton", "AXOutline", "AXLink", "AXWebArea"] {
            assert!(rejects_text(role, false));
            // It reports a text cursor, so it takes text after all.
            assert!(!rejects_text(role, true));
        }
        // Text boxes, terminals that say little, spreadsheets, unknown roles.
        for role in [
            "AXTextArea",
            "AXTextField",
            "AXComboBox",
            "AXWindow",
            "AXGroup",
            "AXCell",
            "AXUnknown",
            "",
        ] {
            assert!(!rejects_text(role, false));
        }
        // The desktop, unless a file there is being renamed.
        assert!(is_desktop("AXScrollArea", false));
        assert!(!is_desktop("AXScrollArea", true));
        assert!(!is_desktop("AXWindow", false));
    }
    #[test]
    fn chromium_bundles_are_detected_from_their_crash_handler() {
        let root = std::env::temp_dir().join(format!("yapyap-bundle-{}", std::process::id()));
        let helpers = root.join("Chromium.app/Contents/Frameworks/Electron Framework.framework/Versions/Current/Helpers");
        std::fs::create_dir_all(&helpers).unwrap();
        std::fs::create_dir_all(root.join("Native.app/Contents/Frameworks/Text.framework"))
            .unwrap();
        assert!(!chromium_bundle(&root.join("Chromium.app")));
        std::fs::write(helpers.join("chrome_crashpad_handler"), b"").unwrap();
        assert!(chromium_bundle(&root.join("Chromium.app")));
        assert!(!chromium_bundle(&root.join("Native.app")));
        assert!(!chromium_bundle(&root.join("Missing.app")));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn destination_guards_reject_each_change() {
        let range = Some(Range {
            location: 3,
            length: 0,
        });
        assert!(guard_matches(true, range, range).is_ok());
        // An app that reports no cursor is held to its window and control only.
        assert!(guard_matches(true, None, None).is_ok());
        assert_eq!(
            guard_matches(false, range, range).unwrap_err(),
            code::FOCUS_CHANGED
        );
        for selection in [
            Some(Range {
                location: 4,
                length: 0,
            }),
            Some(Range {
                location: 3,
                length: 1,
            }),
            None,
        ] {
            assert_eq!(
                guard_matches(true, selection, range).unwrap_err(),
                code::CARET_MOVED
            );
        }
    }
    #[test]
    fn unicode_payload_and_empty_clipboard_are_lossless() {
        let text = "你好 😀\nhttps://example.com?q=2\nsrc/main.ts user_id 12.50";
        assert_eq!(plain_text(text).0[0][0].1, text.as_bytes());
        assert!(ClipboardSnapshot::default().0.is_empty());
    }
    #[test]
    fn places_are_compared_by_app_window_control_and_cursor() {
        let handle = |name: &'static str| {
            let token = CFString::new(name);
            unsafe { OwnedCf::new(CFRetain(token.as_CFTypeRef())).unwrap() }
        };
        let place = Target {
            pid: 1,
            window: Some(handle("window")),
            focus: Some(handle("field")),
            selection: Some(Range::default()),
        };
        assert!(place.same_field(&place.clone()) && place == place.clone());
        let mut moved = place.clone();
        moved.selection = None;
        assert!(place.same_field(&moved) && place != moved);
        moved.focus = Some(handle("other field"));
        assert!(!place.same_field(&moved) && place.same_window(&moved));
        moved.window = None;
        assert!(!place.same_window(&moved));
        moved = place.clone();
        moved.pid = 2;
        assert!(!place.same_window(&moved));
    }

    /// Removes the test clipboard, also after a failed assertion.
    struct TestBoard<'a>(#[allow(dead_code)] MutexGuard<'a, ()>);
    impl TestBoard<'_> {
        fn new() -> Self {
            Self(WORK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
        }
    }
    impl Drop for TestBoard<'_> {
        fn drop(&mut self) {
            unsafe {
                let _: () = msg_send![board(), releaseGlobally];
            }
        }
    }
    fn item(formats: &[(&str, Vec<u8>)]) -> Vec<(String, Vec<u8>)> {
        formats
            .iter()
            .map(|(name, bytes)| (name.to_string(), bytes.clone()))
            .collect()
    }

    #[test]
    #[ignore = "Needs a desktop session. Uses a clipboard of its own"]
    fn device_clipboard_comes_back_after_our_words() {
        let _board = TestBoard::new();
        // Big enough for a full-screen screenshot, in both formats Preview copies.
        let image: Vec<u8> = (0..24_000_000u32).map(|n| (n / 3) as u8).collect();
        let copies: [(&str, Vec<_>); 4] = [
            ("nothing", vec![]),
            (
                "an image",
                vec![item(&[
                    ("public.tiff", image.clone()),
                    ("public.png", image[..4_000_000].to_vec()),
                ])],
            ),
            (
                "two files from Finder",
                ["file:///tmp/a.txt", "file:///tmp/b%20c.txt"]
                    .map(|url| {
                        item(&[
                            ("public.file-url", url.into()),
                            ("public.utf8-plain-text", b"name".to_vec()),
                        ])
                    })
                    .to_vec(),
            ),
            (
                "styled text and an empty format",
                vec![item(&[
                    ("public.rtf", b"{\\rtf1 hello}".to_vec()),
                    ("public.utf8-plain-text", "你好 😀".into()),
                    ("com.yapyap.empty", vec![]),
                ])],
            ),
        ];
        for (what, copied) in copies {
            autoreleasepool(|_| {
                write_clipboard(&ClipboardSnapshot(copied), sequence()).unwrap();
                let before = sequence();
                let started = Instant::now();
                let original = NativeClipboard::back_up();
                let text = "spoken words";
                let ours = write_words(text, before).unwrap();
                // This holds up the main thread.
                println!("{what}: words ready after {:?}", started.elapsed());
                assert!(!original.lost, "{what} is saved completely");
                assert!(clipboard_contains_text(text));
                let restore = Restore {
                    previous: original.contents.clone(),
                    sequence: ours,
                    text: text.into(),
                };
                restore.put_back();
                assert!(
                    NativeClipboard::back_up().contents == original.contents,
                    "{what} comes back"
                );
                // Something copied meanwhile stays.
                let newer = write_clipboard(&plain_text("newer"), sequence()).unwrap();
                restore.put_back();
                assert_eq!(sequence(), newer);
                assert!(clipboard_contains_text("newer"));
            });
        }
    }

    #[test]
    #[ignore = "Needs a desktop session. Uses a clipboard of its own"]
    fn device_only_words_to_paste_are_kept_out_of_the_history() {
        let _board = TestBoard::new();
        let marked = || unsafe {
            let types: *mut AnyObject = msg_send![board(), types];
            let marked: bool = msg_send![types, containsObject: ns_string(NOT_FOR_HISTORY)];
            marked
        };
        autoreleasepool(|_| {
            // The same write as `copy_text`.
            write_clipboard(&plain_text("copied"), sequence()).unwrap();
            assert!(!marked());
            let (restore, lost) = replace_clipboard("spoken words".into()).unwrap();
            assert!(marked() && !lost);
            assert!(clipboard_contains_text("spoken words"));
            restore.put_back();
            assert!(!marked());
            assert!(clipboard_contains_text("copied"));
            // Copying our words for good, right after a paste.
            write_words("spoken words", sequence()).unwrap();
            write_clipboard(&plain_text("spoken words"), sequence()).unwrap();
            assert!(!marked());
            // Something newer is never overwritten.
            let old = sequence();
            write_clipboard(&plain_text("newer"), old).unwrap();
            assert_eq!(
                write_words("late", old).unwrap_err(),
                code::CLIPBOARD_CHANGED
            );
            assert!(clipboard_contains_text("newer"));
        });
    }

    #[test]
    #[ignore = "Needs a desktop session. Uses a clipboard of its own"]
    fn device_clipboard_that_is_too_big_is_reported_lost() {
        let _board = TestBoard::new();
        autoreleasepool(|_| {
            let copied = vec![item(&[
                ("public.png", vec![7; 5_000]),
                ("public.utf8-plain-text", b"small".to_vec()),
            ])];
            write_clipboard(&ClipboardSnapshot(copied), sequence()).unwrap();
            let saved = read_clipboard(1_000);
            assert!(saved.lost);
            assert_eq!(saved.contents, plain_text("small"));
        });
    }
}
