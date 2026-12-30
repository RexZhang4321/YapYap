//! macOS visible screen-text reader using the Accessibility API.
//!
//! Written in the style of `insertion_macos.rs` and `field_reader.rs`:
//! - Checks Accessibility permission via `app_control_macos` without prompting.
//! - Takes PID and bundle identifier from one `NSRunningApplication` snapshot,
//!   and checks at the end of a foreground read that the same PID is still in
//!   front.
//! - Wraps every obtained `AXUIElement` through `AxElement::from_raw`, setting
//!   `AXUIElementSetMessagingTimeout` on every element (app, window, focused,
//!   ancestors, and children) so a suspended app cannot stall YapYap.
//! - Fail-closed on security: failed or timed-out `AXRole`/`AXSubrole` queries
//!   count as secure and skip the element; `AXSecureTextField` is never read.
//! - Skips the Dock and Finder's desktop, requires `AXRole == "AXWindow"` for
//!   window walks, starts from the focused element's `AXWebArea`, `AXScrollArea`,
//!   or `AXTextArea` when available, and prunes toolbars, tab groups, menus,
//!   address/search bars, bookmarks, and caption buttons.
//! - Without a visible range, reads a text box only when its whole text is at
//!   most 4,000 characters (`AXNumberOfCharacters` is asked first, so huge
//!   scrollback is never copied) and otherwise skips it.
//! - Reuses `insertion_macos` Chromium detection and wake-at-most-once logic,
//!   bounded to its own share of the read budget.
use super::{
    claim_process_wake, truncate_head, FocusedRead, NodeInfo, NodeKind, ProcessKey, ReadMethod,
    ReadOptions, ScreenTextSource, DEFAULT_MAX_CHARS, MAX_WHOLE_TEXT_FALLBACK_CHARS,
};
use crate::platform::{app_control_macos as app_control, insertion_macos};
use core_foundation::{
    array::CFArray,
    base::{CFEqual, CFGetTypeID, CFRange, CFRelease, CFRetain, CFType, CFTypeRef, TCFType},
    number::CFNumber,
    string::{CFString, CFStringGetCharacters, CFStringRef},
};
use objc2::{class, msg_send, rc::autoreleasepool, runtime::AnyObject};
use std::{
    ffi::{c_char, c_void, CStr},
    ptr,
    time::{Duration, Instant},
};

const AX_CGPOINT: u32 = 1; // kAXValueCGPointType
const AX_CGSIZE: u32 = 2; // kAXValueCGSizeType
const AX_RANGE: u32 = 4; // kAXValueCFRangeType
const AX_ERROR: u32 = 5; // kAXValueAXErrorType
const AX_UNSUPPORTED: i32 = -25205;
const AX_NO_VALUE: i32 = -25212;
const MAX_AX_TIMEOUT_SECS: f32 = 0.3;
const MAX_ANCESTOR_HOPS: usize = 32;
const WAKE_POLL_INTERVAL: Duration = Duration::from_millis(50);

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct CGSize {
    width: f64,
    height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct AxRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn rects_intersect(a: AxRect, b: AxRect) -> bool {
    if a.width <= 0.0 || a.height <= 0.0 || b.width <= 0.0 || b.height <= 0.0 {
        return false;
    }
    a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y
}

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
    fn AXUIElementCopyMultipleAttributeValues(
        element: CFTypeRef,
        attributes: CFTypeRef,
        options: u32,
        values: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementGetAttributeValueCount(
        element: CFTypeRef,
        attribute: CFTypeRef,
        count: *mut isize,
    ) -> i32;
    fn AXUIElementCopyAttributeValues(
        element: CFTypeRef,
        attribute: CFTypeRef,
        index: isize,
        max_values: isize,
        values: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: CFTypeRef,
        name: CFTypeRef,
        parameter: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, output: *mut c_void) -> u8;
    fn AXValueCreate(kind: u32, input: *const c_void) -> CFTypeRef;
}

struct OwnedCf(usize);
impl OwnedCf {
    unsafe fn new(value: CFTypeRef) -> Option<Self> {
        if value.is_null() {
            None
        } else {
            Some(Self(value as usize))
        }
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

/// An owned `AXUIElement` whose messaging timeout is always set on creation.
/// Every AX call takes `&AxElement` so no element can be queried without a
/// bounded messaging timeout.
pub(crate) struct AxElement(OwnedCf);
impl AxElement {
    /// Takes ownership of a `+1` retained `CFTypeRef`, verifies it is an
    /// `AXUIElement`, and sets its messaging timeout. Releases on mismatch.
    unsafe fn from_owned(owned: OwnedCf, timeout_secs: f32) -> Option<Self> {
        if CFGetTypeID(owned.raw()) != AXUIElementGetTypeID() {
            return None;
        }
        AXUIElementSetMessagingTimeout(owned.raw(), timeout_secs);
        Some(Self(owned))
    }

    /// Retains a borrowed `CFTypeRef`, verifies it is an `AXUIElement`, and
    /// sets its messaging timeout.
    unsafe fn from_borrowed(raw: CFTypeRef, timeout_secs: f32) -> Option<Self> {
        if raw.is_null() || CFGetTypeID(raw) != AXUIElementGetTypeID() {
            return None;
        }
        CFRetain(raw);
        let owned = OwnedCf::new(raw)?;
        AXUIElementSetMessagingTimeout(owned.raw(), timeout_secs);
        Some(Self(owned))
    }

    fn raw(&self) -> CFTypeRef {
        self.0.raw()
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

fn copy_attribute(element: &AxElement, name: &str) -> Result<OwnedCf, i32> {
    let name = CFString::new(name);
    let mut value = ptr::null();
    let status =
        unsafe { AXUIElementCopyAttributeValue(element.raw(), name.as_CFTypeRef(), &mut value) };
    answer(status, value)
}

fn child_element(owner: &AxElement, name: &str, timeout_secs: f32) -> Option<AxElement> {
    let owned = copy_attribute(owner, name).ok()?;
    unsafe { AxElement::from_owned(owned, timeout_secs) }
}

fn cf_string_raw(raw: CFTypeRef) -> Option<String> {
    unsafe {
        if raw.is_null() || CFGetTypeID(raw) != CFString::type_id() {
            return None;
        }
        let string = CFString::wrap_under_get_rule(raw as CFStringRef);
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

/// Read as UTF-16 so half a surrogate pair never panics (same as `insertion_macos.rs`).
fn cf_string(value: &OwnedCf) -> Option<String> {
    cf_string_raw(value.raw())
}

fn ax_error_raw(raw: CFTypeRef) -> Option<i32> {
    if raw.is_null() {
        return Some(AX_NO_VALUE);
    }
    let mut err = 0i32;
    let ok = unsafe {
        CFGetTypeID(raw) == AXValueGetTypeID()
            && AXValueGetValue(raw, AX_ERROR, &mut err as *mut _ as _) != 0
    };
    ok.then_some(err)
}

fn ax_point_raw(raw: CFTypeRef) -> Option<CGPoint> {
    if raw.is_null() {
        return None;
    }
    let mut pt = CGPoint::default();
    let ok = unsafe {
        CFGetTypeID(raw) == AXValueGetTypeID()
            && AXValueGetValue(raw, AX_CGPOINT, &mut pt as *mut _ as _) != 0
    };
    ok.then_some(pt)
}

fn ax_size_raw(raw: CFTypeRef) -> Option<CGSize> {
    if raw.is_null() {
        return None;
    }
    let mut sz = CGSize::default();
    let ok = unsafe {
        CFGetTypeID(raw) == AXValueGetTypeID()
            && AXValueGetValue(raw, AX_CGSIZE, &mut sz as *mut _ as _) != 0
    };
    ok.then_some(sz)
}

struct NodeAttrs {
    role: String,
    subrole: Option<String>,
    identifier: Option<String>,
    frame: Option<AxRect>,
}

/// Fetches `AXRole`, `AXSubrole`, `AXIdentifier`, `AXPosition`, and `AXSize`
/// in one `AXUIElementCopyMultipleAttributeValues` IPC call. Fail-closed on
/// missing/timed-out `AXRole`, unexpected `AXSubrole` errors, or
/// `AXSecureTextField`.
fn fetch_node_attrs(element: &AxElement) -> Option<NodeAttrs> {
    let names = CFArray::from_CFTypes(&[
        CFString::new("AXRole"),
        CFString::new("AXSubrole"),
        CFString::new("AXIdentifier"),
        CFString::new("AXPosition"),
        CFString::new("AXSize"),
    ]);
    let mut raw_values = ptr::null();
    let status = unsafe {
        AXUIElementCopyMultipleAttributeValues(
            element.raw(),
            names.as_CFTypeRef(),
            0,
            &mut raw_values,
        )
    };
    let values = answer(status, raw_values).ok()?;
    let cf = unsafe { CFType::wrap_under_get_rule(values.raw()) };
    let array = cf.downcast::<CFArray>()?;
    if array.len() < 5 {
        return None;
    }
    let item = |idx: isize| -> CFTypeRef { *array.get(idx).unwrap() };

    // 0: AXRole (mandatory, fail-closed)
    let role_raw = item(0);
    if ax_error_raw(role_raw).is_some() {
        return None;
    }
    let role = cf_string_raw(role_raw)?;
    if role == "AXSecureTextField" {
        return None;
    }

    // 1: AXSubrole (unsupported/no-value is fine; other errors fail closed)
    let sub_raw = item(1);
    let subrole = match ax_error_raw(sub_raw) {
        Some(AX_UNSUPPORTED) | Some(AX_NO_VALUE) => None,
        Some(_) => return None,
        None => {
            let sub = cf_string_raw(sub_raw)?;
            if sub == "AXSecureTextField" {
                return None;
            }
            Some(sub)
        }
    };

    // 2: AXIdentifier (optional)
    let id_raw = item(2);
    let identifier = if ax_error_raw(id_raw).is_some() {
        None
    } else {
        cf_string_raw(id_raw)
    };

    // 3 & 4: AXPosition + AXSize (optional frame)
    let frame = match (ax_point_raw(item(3)), ax_size_raw(item(4))) {
        (Some(pos), Some(size)) => Some(AxRect {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
        }),
        _ => None,
    };

    Some(NodeAttrs {
        role,
        subrole,
        identifier,
        frame,
    })
}

fn element_frame(element: &AxElement) -> Option<AxRect> {
    let pos_val = copy_attribute(element, "AXPosition").ok()?;
    let size_val = copy_attribute(element, "AXSize").ok()?;
    let pos = ax_point_raw(pos_val.raw())?;
    let size = ax_size_raw(size_val.raw())?;
    Some(AxRect {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
    })
}

fn text_attribute(element: &AxElement, name: &str) -> Option<String> {
    cf_string(&copy_attribute(element, name).ok()?)
}

fn range_attribute(element: &AxElement, name: &str) -> Option<Range> {
    let value = copy_attribute(element, name).ok()?;
    let mut range = Range::default();
    let ok = unsafe {
        CFGetTypeID(value.raw()) == AXValueGetTypeID()
            && AXValueGetValue(value.raw(), AX_RANGE, &mut range as *mut _ as _) != 0
    };
    (ok && range.location >= 0 && range.length >= 0).then_some(range)
}

fn number_attribute(element: &AxElement, name: &str) -> Option<isize> {
    let value = copy_attribute(element, name).ok()?;
    let cf = unsafe { CFType::wrap_under_get_rule(value.raw()) };
    cf.downcast::<CFNumber>()?.to_i64().map(|v| v as isize)
}

fn string_for_range(element: &AxElement, range: Range) -> Option<String> {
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

/// Fail-closed role/subrole lookup: returns `None` if `AXRole` fails/times out,
/// if `AXSubrole` fails with an unexpected error (e.g., timeout), or if either
/// reports `AXSecureTextField`.
fn safe_role_and_subrole(element: &AxElement) -> Option<(String, Option<String>)> {
    let role_val = copy_attribute(element, "AXRole").ok()?;
    let role = cf_string(&role_val)?;
    if role == "AXSecureTextField" {
        return None;
    }
    let subrole = match copy_attribute(element, "AXSubrole") {
        Ok(val) => {
            let sub = cf_string(&val)?;
            if sub == "AXSecureTextField" {
                return None;
            }
            Some(sub)
        }
        // Elements without a subrole legitimately answer unsupported/no-value.
        Err(AX_UNSUPPORTED) | Err(AX_NO_VALUE) => None,
        // Any other error (timeout, IPC failure) fails closed as secure/unknown.
        Err(_) => return None,
    };
    Some((role, subrole))
}

fn is_chrome_role(role: &str, subrole: Option<&str>, identifier: Option<&str>) -> bool {
    // Note: `AXTabGroup` is NOT chrome — Safari places its `AXWebArea` inside
    // an `AXTabGroup`. Individual tabs (`AXRadioButton` / `AXTabButton` / `AXTabBar`)
    // are skipped as chrome instead.
    if matches!(
        role,
        "AXToolbar"
            | "AXTabBar"
            | "AXTab"
            | "AXRadioButton"
            | "AXMenuBar"
            | "AXMenu"
            | "AXMenuItem"
            | "AXMenuButton"
            | "AXStatusItem"
            | "AXScrollBar"
            | "AXRuler"
            | "AXGrowArea"
            | "AXImage"
            | "AXProgressIndicator"
            | "AXBusyIndicator"
            | "AXButton"
            | "AXPopUpButton"
            | "AXDisclosureTriangle"
            | "AXSplitter"
    ) {
        return true;
    }
    if subrole.is_some_and(|s| {
        matches!(
            s,
            "AXCloseButton"
                | "AXMinimizeButton"
                | "AXZoomButton"
                | "AXFullScreenButton"
                | "AXToolbarButton"
                | "AXTabButton"
                | "AXSearchField"
                | "AXDesktop"
        )
    }) {
        return true;
    }
    // A tab group holds the page in Safari, whatever it is called.
    if role != "AXWebArea" && role != "AXTabGroup" {
        if let Some(id) = identifier {
            let lower = id.to_ascii_lowercase();
            if [
                "toolbar",
                "tabbar",
                "tabstrip",
                "bookmark",
                "address",
                "locationbar",
                "statusbar",
                "titlebar",
                "omnibox",
            ]
            .iter()
            .any(|needle| lower.contains(needle))
            {
                return true;
            }
        }
    }
    false
}

/// Copies at most `max_children` child elements using bounded
/// `AXUIElementGetAttributeValueCount` + `AXUIElementCopyAttributeValues`,
/// falling back to `AXChildren` when `AXVisibleChildren` fails or is empty.
/// Returns `(children, hit_cap)`.
fn element_children(
    element: &AxElement,
    max_children: usize,
    timeout_secs: f32,
) -> (Vec<AxElement>, bool) {
    if max_children == 0 {
        return (Vec::new(), false);
    }
    let count_attr = |attr: &str| -> Option<usize> {
        let name = CFString::new(attr);
        let mut count = 0isize;
        let status = unsafe {
            AXUIElementGetAttributeValueCount(element.raw(), name.as_CFTypeRef(), &mut count)
        };
        if status == 0 && count > 0 {
            Some(count as usize)
        } else {
            None
        }
    };
    let (attr_name, total) = match count_attr("AXVisibleChildren") {
        Some(n) => ("AXVisibleChildren", n),
        None => match count_attr("AXChildren") {
            Some(n) => ("AXChildren", n),
            None => return (Vec::new(), false),
        },
    };
    let ask = total.min(max_children);
    let capped = total > max_children;
    let name = CFString::new(attr_name);
    let mut raw_values = ptr::null();
    let status = unsafe {
        AXUIElementCopyAttributeValues(
            element.raw(),
            name.as_CFTypeRef(),
            0,
            ask as isize,
            &mut raw_values,
        )
    };
    let Ok(values) = answer(status, raw_values) else {
        return (Vec::new(), false);
    };
    let cf = unsafe { CFType::wrap_under_get_rule(values.raw()) };
    let Some(array) = cf.downcast::<CFArray>() else {
        return (Vec::new(), false);
    };
    let take = (array.len().max(0) as usize).min(ask);
    let mut out = Vec::with_capacity(take);
    for item in array.iter().take(take) {
        let raw: CFTypeRef = *item;
        if let Some(child) = unsafe { AxElement::from_borrowed(raw, timeout_secs) } {
            out.push(child);
        }
    }
    (out, capped)
}

/// Reads visible text from a text area/field.
/// - Prefers `AXVisibleCharacterRange` + `AXStringForRange`.
/// - Without a visible range, reads the element ONLY if `AXNumberOfCharacters`
///   is known and at most `MAX_WHOLE_TEXT_FALLBACK_CHARS` (4,000); longer or
///   unbounded documents are skipped so off-screen text is never copied.
fn read_text_area(
    element: &AxElement,
    max_chars: usize,
    allow_small_whole_fallback: bool,
) -> Option<(String, bool)> {
    if max_chars == 0 {
        return None;
    }
    let cap = max_chars as isize;
    // A "visible" range longer than any screen holds is the whole document or
    // scrollback, so it doesn't count as one.
    if let Some(mut visible) = range_attribute(element, "AXVisibleCharacterRange")
        .filter(|range| range.length <= DEFAULT_MAX_CHARS as isize)
    {
        let mut truncated = false;
        if visible.length > cap {
            visible.length = cap;
            truncated = true;
        }
        if let Some(text) = string_for_range(element, visible) {
            if !text.trim().is_empty() {
                return Some((text, truncated));
            }
        }
    }

    if !allow_small_whole_fallback {
        return None;
    }
    let total = number_attribute(element, "AXNumberOfCharacters")?;
    if total <= 0 || total > MAX_WHOLE_TEXT_FALLBACK_CHARS as isize {
        return None;
    }
    let ask = total.min(cap);
    if let Some(text) = string_for_range(
        element,
        Range {
            location: 0,
            length: ask,
        },
    ) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Some((trimmed.to_owned(), total > ask));
        }
    }
    // Length was verified <= 4,000 above, so `AXValue` is bounded.
    let value = text_attribute(element, "AXValue")?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_head(trimmed, max_chars))
}

/// A label's text, or nothing when it is too long to be all on screen.
fn short_text(element: &AxElement, name: &str) -> Option<String> {
    let value = copy_attribute(element, name).ok()?;
    let raw = value.raw();
    let fits = unsafe {
        CFGetTypeID(raw) == CFString::type_id()
            && CFString::wrap_under_get_rule(raw as CFStringRef).char_len()
                <= MAX_WHOLE_TEXT_FALLBACK_CHARS as isize
    };
    if !fits {
        return None;
    }
    cf_string(&value).filter(|text| !text.trim().is_empty())
}

/// Captures PID, lowercased bundle identifier, and process launch timestamp
/// from a single `NSRunningApplication` snapshot so they can never disagree
/// across an app switch.
fn frontmost_app_identity() -> Result<(i32, String, u64), ReadMethod> {
    autoreleasepool(|_| unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let application: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if application.is_null() {
            return Err(ReadMethod::SkippedUnknownApp);
        }
        let pid: i32 = msg_send![application, processIdentifier];
        if pid <= 0 {
            return Err(ReadMethod::SkippedUnknownApp);
        }
        if pid == std::process::id() as i32 {
            return Err(ReadMethod::SkippedSelf);
        }
        let bundle: *mut AnyObject = msg_send![application, bundleIdentifier];
        if bundle.is_null() {
            return Err(ReadMethod::SkippedUnknownApp);
        }
        let utf8: *const c_char = msg_send![bundle, UTF8String];
        if utf8.is_null() {
            return Err(ReadMethod::SkippedUnknownApp);
        }
        let id = CStr::from_ptr(utf8).to_string_lossy().to_lowercase();
        if id.is_empty() {
            return Err(ReadMethod::SkippedUnknownApp);
        }
        let launch_date: *mut AnyObject = msg_send![application, launchDate];
        let start_time = if launch_date.is_null() {
            0
        } else {
            let secs: f64 = msg_send![launch_date, timeIntervalSinceReferenceDate];
            if secs.is_finite() && secs >= 0.0 {
                (secs * 1_000_000.0) as u64
            } else {
                0
            }
        };
        Ok((pid, id, start_time))
    })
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
    process_start_time: u64,
    app_id: Option<String>,
    permission: bool,
    verify_frontmost: bool,
    timeout_secs: f32,
    app: Option<AxElement>,
    initial_window: Option<AxElement>,
    window_frame: Option<AxRect>,
    window_title: Option<String>,
    title_element: Option<AxElement>,
}

impl NativeSource {
    pub(crate) fn new(options: &ReadOptions) -> Result<Self, ReadMethod> {
        if !app_control::allowed_somewhere() {
            return Err(ReadMethod::NoPermission);
        }
        let (pid, app_id, start_time) = frontmost_app_identity()?;
        Self::for_pid(pid, Some(app_id), start_time, true, options).ok_or(ReadMethod::Unavailable)
    }

    fn for_pid(
        pid: i32,
        app_id: Option<String>,
        process_start_time: u64,
        verify_frontmost: bool,
        options: &ReadOptions,
    ) -> Option<Self> {
        let permission = app_control::allowed_somewhere() && app_control::allowed_in(pid);
        let timeout_secs = options
            .timeout
            .as_secs_f32()
            .clamp(0.05, MAX_AX_TIMEOUT_SECS);
        let app = if permission {
            let owned = unsafe { OwnedCf::new(AXUIElementCreateApplication(pid))? };
            unsafe { AxElement::from_owned(owned, timeout_secs) }
        } else {
            None
        };
        let mut source = Self {
            pid,
            process_start_time,
            app_id,
            permission,
            verify_frontmost,
            timeout_secs,
            app,
            initial_window: None,
            window_frame: None,
            window_title: None,
            title_element: None,
        };
        if let Some(win) = source.verified_window() {
            source.window_frame = element_frame(&win);
            source.window_title = text_attribute(&win, "AXTitle").filter(|s| !s.trim().is_empty());
            source.title_element = child_element(&win, "AXTitleUIElement", timeout_secs);
            source.initial_window = Some(win);
        }
        Some(source)
    }

    fn verified_window(&self) -> Option<AxElement> {
        let app = self.app.as_ref()?;
        let window = child_element(app, "AXFocusedWindow", self.timeout_secs)
            .or_else(|| child_element(app, "AXMainWindow", self.timeout_secs))?;
        let (role, subrole) = safe_role_and_subrole(&window)?;
        if role != "AXWindow" || subrole.as_deref() == Some("AXDesktop") {
            return None;
        }
        Some(window)
    }

    /// Returns `true` if `element` or an ancestor before content (`AXWebArea` /
    /// `AXWindow`) is window chrome (toolbar, tab bar, menu, address bar), or if
    /// that can't be found out.
    fn focused_is_in_chrome(&self, element: &AxElement, deadline: Instant) -> bool {
        let mut current =
            match unsafe { AxElement::from_borrowed(element.raw(), self.timeout_secs) } {
                Some(el) => el,
                None => return true,
            };
        for _ in 0..MAX_ANCESTOR_HOPS {
            if Instant::now() >= deadline {
                return true;
            }
            let Some((role, subrole)) = safe_role_and_subrole(&current) else {
                return true;
            };
            let ident = text_attribute(&current, "AXIdentifier");
            if is_chrome_role(&role, subrole.as_deref(), ident.as_deref()) {
                return true;
            }
            // A scroll area may itself sit in a toolbar, so keep climbing.
            if matches!(role.as_str(), "AXWindow" | "AXWebArea") {
                return false;
            }
            let Some(parent) = child_element(&current, "AXParent", self.timeout_secs) else {
                return true;
            };
            current = parent;
        }
        true
    }

    /// Climbs from `AXFocusedUIElement` to its enclosing `AXWebArea`,
    /// `AXScrollArea`, or `AXTextArea`. Returns `None` if focus is inside window
    /// chrome (so `content_root` falls back to the window walk, which leaves
    /// chrome out). A tab group is not chrome, so the scroll area found inside
    /// Safari's is kept.
    fn focused_content_container(&self, deadline: Instant) -> Option<AxElement> {
        let app = self.app.as_ref()?;
        let focused = child_element(app, "AXFocusedUIElement", self.timeout_secs)?;
        let mut best: Option<AxElement> = None;
        let mut current = focused;
        for _ in 0..MAX_ANCESTOR_HOPS {
            if Instant::now() >= deadline {
                return best;
            }
            let Some((role, subrole)) = safe_role_and_subrole(&current) else {
                return best;
            };
            let ident = text_attribute(&current, "AXIdentifier");
            if is_chrome_role(&role, subrole.as_deref(), ident.as_deref()) {
                return None;
            }
            if role == "AXWindow" {
                break;
            }
            if role == "AXWebArea" {
                return Some(current);
            }
            if best.is_none() && matches!(role.as_str(), "AXScrollArea" | "AXTextArea") {
                best = Some(current);
                let Some(parent) =
                    child_element(best.as_ref().unwrap(), "AXParent", self.timeout_secs)
                else {
                    break;
                };
                current = parent;
                continue;
            }
            let Some(parent) = child_element(&current, "AXParent", self.timeout_secs) else {
                break;
            };
            current = parent;
        }
        best
    }
}

impl ScreenTextSource for NativeSource {
    type Node = AxElement;

    fn has_permission(&self) -> bool {
        self.permission
    }

    fn app_id(&self) -> Option<String> {
        self.app_id.clone()
    }

    fn is_shell_or_desktop(&self) -> bool {
        match self.app_id.as_deref() {
            Some("com.apple.dock") => true,
            // Finder's desktop has no ordinary AXWindow (or has AXDesktop subrole).
            Some("com.apple.finder") => self.initial_window.is_none(),
            _ => false,
        }
    }

    fn window_title(&self) -> Option<&str> {
        self.window_title.as_deref()
    }

    fn still_frontmost(&self) -> bool {
        if !self.verify_frontmost {
            return true;
        }
        if frontmost_pid() != Some(self.pid) {
            return false;
        }
        let Some(initial) = self.initial_window.as_ref() else {
            return false;
        };
        let Some(current) = self.verified_window() else {
            return false;
        };
        unsafe { CFEqual(initial.raw(), current.raw()) != 0 }
    }

    fn prepare_for_walk(&mut self, options: &ReadOptions, wake_deadline: Instant) {
        if !options.wake || options.cancelled() || Instant::now() >= wake_deadline {
            return;
        }
        if !insertion_macos::is_chromium_pid(self.pid) {
            return;
        }
        let Some(app) = self.app.as_ref() else {
            return;
        };
        // Already awake: no need to send a wake flag or consume the per-process claim.
        if insertion_macos::chromium_app_awake_or_wake(app.raw(), false) {
            return;
        }
        if options.cancelled() {
            return;
        }
        // Wake each Chromium/Electron process instance at most once.
        let key = ProcessKey {
            pid: self.pid as u32,
            start_time: self.process_start_time,
        };
        if !claim_process_wake(key) {
            return;
        }
        let mut sent_wake = false;
        loop {
            if options.cancelled() {
                return;
            }
            if insertion_macos::chromium_app_awake_or_wake(app.raw(), !sent_wake) {
                return;
            }
            sent_wake = true;
            let remaining = wake_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return;
            }
            std::thread::sleep(WAKE_POLL_INTERVAL.min(remaining));
        }
    }

    fn read_focused(&mut self, max_chars: usize, deadline: Instant) -> FocusedRead {
        if Instant::now() >= deadline {
            return FocusedRead::Unavailable;
        }
        let Some(app) = self.app.as_ref() else {
            return FocusedRead::Unavailable;
        };
        let Some(focused) = child_element(app, "AXFocusedUIElement", self.timeout_secs) else {
            return FocusedRead::Unavailable;
        };
        // Fail-closed: unknown/failed role or subrole counts as secure.
        let Some((_role, _subrole)) = safe_role_and_subrole(&focused) else {
            return FocusedRead::Password;
        };
        if self.focused_is_in_chrome(&focused, deadline) {
            return FocusedRead::Unavailable;
        }
        match read_text_area(&focused, max_chars, true) {
            Some((text, truncated)) => FocusedRead::Text { text, truncated },
            None => FocusedRead::Unavailable,
        }
    }

    fn content_root(&mut self, deadline: Instant) -> Option<AxElement> {
        if let Some(focused_area) = self.focused_content_container(deadline) {
            return Some(focused_area);
        }
        if let Some(win) = self.initial_window.as_ref() {
            return unsafe { AxElement::from_borrowed(win.raw(), self.timeout_secs) };
        }
        self.verified_window()
    }

    fn inspect_node(
        &mut self,
        node: &AxElement,
        is_root: bool,
        remaining_chars: usize,
        _deadline: Instant,
    ) -> NodeInfo {
        if let Some(title_el) = self.title_element.as_ref() {
            if unsafe { CFEqual(node.raw(), title_el.raw()) != 0 } {
                return NodeInfo::skip(NodeKind::Chrome);
            }
        }
        let Some(attrs) = fetch_node_attrs(node) else {
            return NodeInfo::skip(NodeKind::SecureOrUnknown);
        };
        if attrs.role == "AXWindow" {
            if attrs.subrole.as_deref() == Some("AXDesktop") {
                return NodeInfo::skip(NodeKind::Chrome);
            }
            return NodeInfo::container(NodeKind::Window);
        }
        if is_chrome_role(
            &attrs.role,
            attrs.subrole.as_deref(),
            attrs.identifier.as_deref(),
        ) {
            return NodeInfo::skip(NodeKind::Chrome);
        }
        // Skip elements positioned outside the window's visible bounds.
        if !is_root {
            if let (Some(win_rect), Some(el_rect)) = (self.window_frame, attrs.frame) {
                if !rects_intersect(win_rect, el_rect) {
                    return NodeInfo::skip(NodeKind::Offscreen);
                }
            }
        }
        if is_root && attrs.role == "AXWebArea" {
            return NodeInfo::container(NodeKind::ContentContainer);
        }

        match attrs.role.as_str() {
            "AXWebArea" | "AXScrollArea" => NodeInfo::container(NodeKind::ContentContainer),
            "AXTextArea" | "AXTextField" => match read_text_area(node, remaining_chars, true) {
                Some((text, cut)) => NodeInfo::leaf(NodeKind::TextArea, text, cut),
                None => NodeInfo::skip(NodeKind::TextArea),
            },
            "AXStaticText" => {
                if let Some(len) = number_attribute(node, "AXNumberOfCharacters") {
                    if len <= 0 || len > MAX_WHOLE_TEXT_FALLBACK_CHARS as isize {
                        return NodeInfo::skip(NodeKind::TextLeaf);
                    }
                }
                let text = short_text(node, "AXValue").or_else(|| short_text(node, "AXTitle"));
                match text {
                    Some(t) => NodeInfo::leaf(NodeKind::TextLeaf, t, false),
                    None => NodeInfo::skip(NodeKind::TextLeaf),
                }
            }
            _ => NodeInfo::container(NodeKind::Container),
        }
    }

    fn children(
        &mut self,
        node: &AxElement,
        max_children: usize,
        deadline: Instant,
    ) -> (Vec<AxElement>, bool) {
        if Instant::now() >= deadline {
            return (Vec::new(), false);
        }
        element_children(node, max_children, self.timeout_secs)
    }
}

#[cfg(test)]
mod measure_tests {
    use super::*;
    use crate::platform::screen_text::{
        read_visible_text, run_source_sync, ScreenText, TextCollector,
    };
    use crate::screen_words::pick_words;

    #[test]
    fn mac_chrome_roles_and_frame_intersection_work() {
        assert!(is_chrome_role("AXToolbar", None, None));
        assert!(is_chrome_role("AXRadioButton", None, None));
        assert!(is_chrome_role("AXMenuBar", None, None));
        assert!(is_chrome_role("AXButton", Some("AXCloseButton"), None));
        assert!(is_chrome_role("AXButton", Some("AXTabButton"), None));
        assert!(is_chrome_role("AXTextField", Some("AXSearchField"), None));
        assert!(is_chrome_role(
            "AXTextField",
            None,
            Some("WEB_BROWSER_ADDRESS_AND_SEARCH_FIELD")
        ));
        // Safari hosts AXWebArea inside AXTabGroup, so AXTabGroup must be traversed.
        assert!(!is_chrome_role("AXTabGroup", None, None));
        assert!(!is_chrome_role(
            "AXTabGroup",
            None,
            Some("BrowserTabStripGroup")
        ));
        assert!(!is_chrome_role("AXWebArea", None, None));
        assert!(!is_chrome_role("AXStaticText", None, None));
        assert!(!is_chrome_role("AXTextArea", None, None));

        let win = AxRect {
            x: 100.0,
            y: 100.0,
            width: 800.0,
            height: 600.0,
        };
        assert!(rects_intersect(
            win,
            AxRect {
                x: 200.0,
                y: 200.0,
                width: 100.0,
                height: 20.0
            }
        ));
        assert!(!rects_intersect(
            win,
            AxRect {
                x: 950.0,
                y: 200.0,
                width: 100.0,
                height: 20.0
            }
        ));
        assert!(!rects_intersect(
            win,
            AxRect {
                x: 200.0,
                y: 200.0,
                width: 0.0,
                height: 20.0
            }
        ));
    }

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
        let source = NativeSource::for_pid(pid, Some(bundle.to_lowercase()), 0, false, options)?;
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
                let has_window = NativeSource::for_pid(pid, None, 0, false, &options)
                    .is_some_and(|source| source.verified_window().is_some());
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
