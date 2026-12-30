//! Windows visible screen-text reader using UI Automation (`CUIAutomation8`).
//!
//! # Content-only & safety guarantees
//! - Captures window handle, PID, and executable name from one `HWND`, and
//!   verifies at the end of a foreground read that the same `HWND` is still in
//!   front.
//! - Skips desktop/shell surfaces (`Progman`, `WorkerW`, `Shell_TrayWnd`,
//!   `Shell_SecondaryTrayWnd`, etc.).
//! - Fail-closed on `IsPassword`: any failed/timed-out `IsPassword` query counts
//!   as secure and skips the element.
//! - Starts from the focused element's `Document` or nearest content `Pane` when
//!   available, and strictly prunes title bars, tab strips, toolbars, menu bars,
//!   status bars, bookmarks, address bars (`OmniboxViewViews`), and caption
//!   buttons so window titles and browser chrome are never read.
//! - When `options.wake == false`, asleep `Chrome_RenderWidgetHostHWND` subtrees
//!   are pruned using non-waking `NativeWindowHandle` / `RuntimeId` checks before
//!   building any property cache, so Chromium/Electron accessibility is never
//!   silently woken. When `options.wake == true`, wakes within the bounded wake
//!   budget; Chromium keeps accessibility enabled for that process until exit.
use super::{
    claim_process_wake, truncate_head, FocusedRead, NodeInfo, NodeKind, ProcessKey, ReadMethod,
    ReadOptions, ScreenTextSource, MAX_WHOLE_TEXT_FALLBACK_CHARS,
};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayUnaccessData,
};
use windows::Win32::UI::Accessibility::*;

/// Minimum/maximum UIA connection and transaction timeout so normal IPC succeeds
/// while hung windows still unwind promptly.
const MIN_UIA_TIMEOUT_MS: u32 = 100;
const MAX_UIA_TIMEOUT_MS: u32 = 350;
/// Maximum upward hops when climbing from focus to an enclosing content container.
const MAX_ANCESTOR_HOPS: usize = 32;
/// Chromium's `kIdScreenReaderHoneyPot` custom object ID in `legacy_render_widget_host_win.cc`.
const CHROMIUM_HONEYPOT_OBJ_ID: isize = 1;
const WM_GETOBJECT: u32 = 0x003D;
const SMTO_ABORTIFHUNG: u32 = 0x0002;
const WAKE_POLL_INTERVAL: Duration = Duration::from_millis(15);

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn GetWindowThreadProcessId(hwnd: isize, process_id: *mut u32) -> u32;
    fn GetClassNameW(hwnd: isize, name: *mut u16, count: i32) -> i32;
    fn EnumChildWindows(
        parent: isize,
        callback: unsafe extern "system" fn(isize, isize) -> i32,
        lparam: isize,
    ) -> i32;
    fn SendMessageTimeoutW(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
        flags: u32,
        timeout_ms: u32,
        result: *mut usize,
    ) -> isize;
    fn GetGUIThreadInfo(thread_id: u32, info: *mut GuiThreadInfo) -> i32;
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct FileTime {
    low: u32,
    high: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> isize;
    fn QueryFullProcessImageNameW(
        process: isize,
        flags: u32,
        name: *mut u16,
        size: *mut u32,
    ) -> i32;
    fn GetProcessTimes(
        process: isize,
        creation_time: *mut FileTime,
        exit_time: *mut FileTime,
        kernel_time: *mut FileTime,
        user_time: *mut FileTime,
    ) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default)]
struct GuiThreadInfo {
    size: u32,
    flags: u32,
    active: isize,
    focus: isize,
    capture: isize,
    menu_owner: isize,
    move_size: isize,
    caret: isize,
    caret_rect: Rect,
}

struct Apartment(bool);
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub(crate) struct NativeSource {
    // Field order matters: COM interfaces must drop before `_apartment`.
    automation: IUIAutomation2,
    full_cache: IUIAutomationCacheRequest,
    nav_cache: IUIAutomationCacheRequest,
    control_walker: IUIAutomationTreeWalker,
    raw_walker: IUIAutomationTreeWalker,
    _apartment: Apartment,
    hwnd: isize,
    window_class: String,
    pid: u32,
    process_start_time: u64,
    app_id: Option<String>,
    verify_frontmost: bool,
    asleep_rwh_hwnds: HashSet<isize>,
    asleep_web_root_ids: HashSet<Vec<i32>>,
}

// `NativeSource` is constructed and used exclusively on the dedicated worker thread.
unsafe impl Send for NativeSource {}

impl NativeSource {
    pub(crate) fn new(options: &ReadOptions) -> Result<Self, ReadMethod> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd == 0 {
            return Err(ReadMethod::Unavailable);
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        if pid == 0 {
            return Err(ReadMethod::SkippedUnknownApp);
        }
        if pid == std::process::id() {
            return Err(ReadMethod::SkippedSelf);
        }
        Self::for_window(hwnd, true, options).ok_or(ReadMethod::Unavailable)
    }

    pub(crate) fn for_window(
        hwnd: isize,
        verify_frontmost: bool,
        options: &ReadOptions,
    ) -> Option<Self> {
        if hwnd == 0 {
            return None;
        }
        // Derive PID, executable name, and window class from this single HWND
        // so the app identity can never race with a foreground switch.
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let (app_id, process_start_time) = process_identity_for_pid(pid);
        let window_class = window_class_name(hwnd);

        unsafe {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let apartment = Apartment(com);
            let automation: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            let uia_ms =
                (options.timeout.as_millis() as u32).clamp(MIN_UIA_TIMEOUT_MS, MAX_UIA_TIMEOUT_MS);
            let _ = automation.SetConnectionTimeout(uia_ms);
            let _ = automation.SetTransactionTimeout(uia_ms);

            let full_cache = build_full_cache_request(&automation).ok()?;
            let nav_cache = build_hwnd_only_cache_request(&automation).ok()?;
            let control_walker = automation.ControlViewWalker().ok()?;
            let raw_walker = automation.RawViewWalker().ok()?;

            Some(Self {
                automation,
                full_cache,
                nav_cache,
                control_walker,
                raw_walker,
                _apartment: apartment,
                hwnd,
                window_class,
                pid,
                process_start_time,
                app_id,
                verify_frontmost,
                asleep_rwh_hwnds: HashSet::new(),
                asleep_web_root_ids: HashSet::new(),
            })
        }
    }

    fn guard_chromium(&self) -> bool {
        !self.asleep_rwh_hwnds.is_empty()
    }

    /// Returns `true` if `elem` or any enclosing ancestor (before `Window` or a
    /// content `Document`) is window chrome (toolbar, tab strip, menu, address bar).
    unsafe fn is_in_chrome(&self, elem: &IUIAutomationElement, deadline: Instant) -> bool {
        let mut current = elem.clone();
        for _ in 0..MAX_ANCESTOR_HOPS {
            if Instant::now() >= deadline {
                return true;
            }
            let Ok(kind) = current.CurrentControlType() else {
                return true;
            };
            let cls = current
                .CurrentClassName()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let auto_id = current
                .CurrentAutomationId()
                .map(|s| s.to_string())
                .unwrap_or_default();
            if is_chrome_element(kind, &cls, &auto_id) {
                return true;
            }
            if kind == UIA_WindowControlTypeId || kind == UIA_DocumentControlTypeId {
                return false;
            }
            let Ok(parent) = self.control_walker.GetParentElement(&current) else {
                return false;
            };
            current = parent;
        }
        // Too deep to tell: treat it as chrome.
        true
    }

    /// Walks up from `focused` to find an enclosing `Document` or non-chrome
    /// content `Pane` / `Edit`. Returns `None` if focus is inside window chrome
    /// (toolbar, tab strip, address bar, title bar, menu bar) so `content_root`
    /// falls back to the window walk with chrome excluded.
    unsafe fn focused_content_container(&self, deadline: Instant) -> Option<IUIAutomationElement> {
        if !self.verify_frontmost || Instant::now() >= deadline {
            return None;
        }
        if self.focus_in_asleep_chromium() {
            return None;
        }
        let focused = self.automation.GetFocusedElement().ok()?;
        let elem_pid = focused.CurrentProcessId().ok()?;
        if elem_pid as u32 != self.pid {
            return None;
        }
        // Fail-closed on IsPassword.
        if !matches!(focused.CurrentIsPassword(), Ok(v) if !v.as_bool()) {
            return None;
        }

        let mut best_pane: Option<IUIAutomationElement> = None;
        let mut current = focused;
        for _ in 0..MAX_ANCESTOR_HOPS {
            // Without reaching the top, a toolbar above can't be ruled out.
            if Instant::now() >= deadline {
                return None;
            }
            let kind = current.CurrentControlType().ok()?;
            let cls = current
                .CurrentClassName()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let auto_id = current
                .CurrentAutomationId()
                .map(|s| s.to_string())
                .unwrap_or_default();
            if is_chrome_element(kind, &cls, &auto_id) {
                // Focus is inside address bar / tab strip / toolbar / title bar:
                // not a content root, so fall back to the window walk.
                return None;
            }
            if kind == UIA_WindowControlTypeId {
                return best_pane;
            }
            if kind == UIA_DocumentControlTypeId {
                return current.BuildUpdatedCache(&self.full_cache).ok();
            }
            if best_pane.is_none() && [UIA_PaneControlTypeId, UIA_EditControlTypeId].contains(&kind)
            {
                best_pane = current.BuildUpdatedCache(&self.full_cache).ok();
            }
            let Ok(parent) = self.control_walker.GetParentElement(&current) else {
                return best_pane;
            };
            current = parent;
        }
        None
    }

    fn focus_in_asleep_chromium(&self) -> bool {
        let rwh_hwnds = find_chromium_render_hosts(self.hwnd);
        if rwh_hwnds.is_empty() {
            return false;
        }
        let mut thread_pid = 0u32;
        let thread_id = unsafe { GetWindowThreadProcessId(self.hwnd, &mut thread_pid) };
        let mut info = GuiThreadInfo {
            size: std::mem::size_of::<GuiThreadInfo>() as u32,
            ..Default::default()
        };
        if unsafe { GetGUIThreadInfo(thread_id, &mut info) } != 0 && rwh_hwnds.contains(&info.focus)
        {
            return !is_chromium_host_awake(&self.automation, &self.raw_walker, info.focus);
        }
        false
    }
}

impl ScreenTextSource for NativeSource {
    type Node = IUIAutomationElement;

    fn has_permission(&self) -> bool {
        true
    }

    fn app_id(&self) -> Option<String> {
        self.app_id.clone()
    }

    fn is_shell_or_desktop(&self) -> bool {
        is_windows_shell_window(self.app_id.as_deref(), &self.window_class)
    }

    fn still_frontmost(&self) -> bool {
        !self.verify_frontmost || unsafe { GetForegroundWindow() == self.hwnd }
    }

    fn prepare_for_walk(&mut self, options: &ReadOptions, wake_deadline: Instant) {
        if options.cancelled() {
            return;
        }
        let rwh_hwnds = find_chromium_render_hosts(self.hwnd);
        if rwh_hwnds.is_empty() {
            return;
        }
        let mut wake_allowed: Option<bool> = None;
        for rwh in rwh_hwnds {
            if options.cancelled() {
                return;
            }
            if Instant::now() >= wake_deadline {
                if !options.wake {
                    self.asleep_rwh_hwnds.insert(rwh);
                }
                break;
            }
            if is_chromium_host_awake(&self.automation, &self.raw_walker, rwh) {
                continue;
            }
            if !options.wake {
                self.asleep_rwh_hwnds.insert(rwh);
                if let Some(id) =
                    chromium_web_root_runtime_id(&self.automation, &self.raw_walker, rwh)
                {
                    self.asleep_web_root_ids.insert(id);
                }
            } else {
                // Wake each Chromium/Electron process instance at most once.
                let key = ProcessKey {
                    pid: self.pid,
                    start_time: self.process_start_time,
                };
                let may_wake = *wake_allowed.get_or_insert_with(|| claim_process_wake(key));
                if may_wake {
                    wake_chromium_host(&self.automation, &self.raw_walker, rwh, wake_deadline);
                } else {
                    self.asleep_rwh_hwnds.insert(rwh);
                    if let Some(id) =
                        chromium_web_root_runtime_id(&self.automation, &self.raw_walker, rwh)
                    {
                        self.asleep_web_root_ids.insert(id);
                    }
                }
            }
        }
    }

    fn read_focused(&mut self, max_chars: usize, deadline: Instant) -> FocusedRead {
        if !self.verify_frontmost || Instant::now() >= deadline {
            return FocusedRead::Unavailable;
        }
        if self.focus_in_asleep_chromium() {
            return FocusedRead::Unavailable;
        }
        unsafe {
            let Ok(focused) = self.automation.GetFocusedElement() else {
                return FocusedRead::Unavailable;
            };
            let Ok(elem_pid) = focused.CurrentProcessId() else {
                return FocusedRead::Unavailable;
            };
            if elem_pid as u32 != self.pid {
                return FocusedRead::Unavailable;
            }
            // Fail-closed: unknown/failed IsPassword counts as secure.
            match focused.CurrentIsPassword() {
                Ok(v) if !v.as_bool() => {}
                _ => return FocusedRead::Password,
            }
            // Never read a focused field inside browser/window chrome
            // (address bar, tab strip, toolbar, menu).
            if focused.CurrentControlType().is_err() {
                return FocusedRead::Password;
            }
            if self.is_in_chrome(&focused, deadline) {
                return FocusedRead::Unavailable;
            }

            let Ok(pattern) =
                focused.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            else {
                return FocusedRead::Unavailable;
            };
            match read_text_pattern_visible(&pattern, max_chars, deadline) {
                Some((text, truncated)) if !text.trim().is_empty() => {
                    FocusedRead::Text { text, truncated }
                }
                _ => FocusedRead::Unavailable,
            }
        }
    }

    fn content_root(&mut self, deadline: Instant) -> Option<IUIAutomationElement> {
        unsafe {
            if let Some(focused_container) = self.focused_content_container(deadline) {
                return Some(focused_container);
            }
            // For Chromium/Electron windows whose web-content host is awake,
            // start directly at its `Document` (`RootWebArea`) so browser chrome
            // (title bar, tab strip, bookmarks, address bar) is never visited.
            for rwh in find_chromium_render_hosts(self.hwnd) {
                if self.asleep_rwh_hwnds.contains(&rwh) {
                    continue;
                }
                if is_chromium_host_awake(&self.automation, &self.raw_walker, rwh) {
                    if let Ok(rwh_el) = self.automation.ElementFromHandle(HWND(rwh as _)) {
                        if let Ok(doc) = self.raw_walker.GetFirstChildElement(&rwh_el) {
                            if let Ok(cached) = doc.BuildUpdatedCache(&self.full_cache) {
                                return Some(cached);
                            }
                        }
                    }
                }
            }
            // If this is a Chromium window and every render host is asleep,
            // only browser chrome exists — return nothing instead of reading chrome.
            if !self.asleep_rwh_hwnds.is_empty() {
                return None;
            }
            let root = self
                .automation
                .ElementFromHandle(HWND(self.hwnd as _))
                .ok()?;
            root.BuildUpdatedCache(&self.full_cache).ok()
        }
    }

    fn inspect_node(
        &mut self,
        node: &IUIAutomationElement,
        is_root: bool,
        remaining_chars: usize,
        deadline: Instant,
    ) -> NodeInfo {
        unsafe {
            // When guarding asleep Chromium render hosts (`wake: false`), check
            // non-waking `NativeWindowHandle` / `RuntimeId` BEFORE building
            // `full_cache` (which queries waking properties).
            let cached = if !is_root && self.guard_chromium() {
                if node
                    .CachedNativeWindowHandle()
                    .is_ok_and(|h| self.asleep_rwh_hwnds.contains(&(h.0 as isize)))
                {
                    return NodeInfo::skip(NodeKind::Offscreen);
                }
                if !self.asleep_web_root_ids.is_empty()
                    && element_runtime_id(node)
                        .is_some_and(|id| self.asleep_web_root_ids.contains(&id))
                {
                    return NodeInfo::skip(NodeKind::Offscreen);
                }
                match node.BuildUpdatedCache(&self.full_cache) {
                    Ok(c) => c,
                    Err(_) => return NodeInfo::skip(NodeKind::SecureOrUnknown),
                }
            } else {
                node.clone()
            };

            // Fail-closed: unknown/failed IsPassword counts as secure.
            match cached.CachedIsPassword() {
                Ok(v) if !v.as_bool() => {}
                _ => return NodeInfo::skip(NodeKind::SecureOrUnknown),
            }

            if !is_root && cached.CachedIsOffscreen().is_ok_and(|off| off.as_bool()) {
                return NodeInfo::skip(NodeKind::Offscreen);
            }

            let Ok(control_type) = cached.CachedControlType() else {
                return NodeInfo::skip(NodeKind::SecureOrUnknown);
            };
            let class_name = cached
                .CachedClassName()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let auto_id = cached
                .CachedAutomationId()
                .map(|s| s.to_string())
                .unwrap_or_default();

            if control_type == UIA_WindowControlTypeId {
                return NodeInfo::container(NodeKind::Window);
            }
            if is_chrome_element(control_type, &class_name, &auto_id) {
                return NodeInfo::skip(NodeKind::Chrome);
            }

            if let Ok(pattern) =
                cached.GetCachedPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            {
                if let Some((text, cut)) =
                    read_text_pattern_visible_or_small(&pattern, remaining_chars, deadline)
                {
                    if !text.trim().is_empty() {
                        let stop = [UIA_EditControlTypeId, UIA_DocumentControlTypeId]
                            .contains(&control_type);
                        let kind = if control_type == UIA_DocumentControlTypeId {
                            NodeKind::ContentContainer
                        } else {
                            NodeKind::TextArea
                        };
                        return NodeInfo {
                            kind,
                            text: Some((text, cut)),
                            stop_descending: stop,
                        };
                    }
                }
            }

            if is_content_name_control(control_type) {
                if let Ok(name) = cached.CachedName() {
                    let s = name.to_string();
                    if !s.trim().is_empty() {
                        return NodeInfo::leaf(NodeKind::TextLeaf, s, false);
                    }
                }
            }

            let container_kind = if control_type == UIA_DocumentControlTypeId {
                NodeKind::ContentContainer
            } else {
                NodeKind::Container
            };
            NodeInfo::container(container_kind)
        }
    }

    fn children(
        &mut self,
        node: &IUIAutomationElement,
        max_children: usize,
        deadline: Instant,
    ) -> (Vec<IUIAutomationElement>, bool) {
        if max_children == 0 || Instant::now() >= deadline {
            return (Vec::new(), false);
        }
        unsafe {
            let (walker, cache) = if self.guard_chromium() {
                (&self.raw_walker, &self.nav_cache)
            } else {
                (&self.control_walker, &self.full_cache)
            };
            let mut out = Vec::new();
            let mut capped = false;
            let mut next = walker.GetFirstChildElementBuildCache(node, cache).ok();
            while let Some(child) = next {
                if Instant::now() >= deadline {
                    capped = true;
                    break;
                }
                if out.len() >= max_children {
                    capped = true;
                    break;
                }
                let sibling = walker.GetNextSiblingElementBuildCache(&child, cache).ok();
                out.push(child);
                next = sibling;
            }
            (out, capped)
        }
    }
}

fn is_windows_shell_window(app_id: Option<&str>, window_class: &str) -> bool {
    if matches!(
        window_class,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    ) {
        return true;
    }
    app_id.is_some_and(|id| id == "explorer.exe")
        && matches!(
            window_class,
            "ThumbnailDeviceHelperWnd" | "ApplicationFrameWindow"
        )
}

fn is_chrome_element(kind: UIA_CONTROLTYPE_ID, class_name: &str, auto_id: &str) -> bool {
    if [
        UIA_TitleBarControlTypeId,
        UIA_TabControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_ToolBarControlTypeId,
        UIA_MenuBarControlTypeId,
        UIA_MenuControlTypeId,
        UIA_MenuItemControlTypeId,
        UIA_StatusBarControlTypeId,
        UIA_ScrollBarControlTypeId,
        UIA_ThumbControlTypeId,
        UIA_SeparatorControlTypeId,
        UIA_ToolTipControlTypeId,
        UIA_ImageControlTypeId,
        UIA_SliderControlTypeId,
        UIA_ProgressBarControlTypeId,
        UIA_HeaderControlTypeId,
        UIA_HeaderItemControlTypeId,
        UIA_ButtonControlTypeId,
        UIA_SplitButtonControlTypeId,
    ]
    .contains(&kind)
    {
        return true;
    }
    let cls = class_name.to_ascii_lowercase();
    if matches!(
        cls.as_str(),
        "omniboxviewviews"
            | "locationbarview"
            | "toolbarview"
            | "bookmarkbarview"
            | "tabstrip"
            | "tabstripregionview"
            | "topcontainerview"
            | "browsercaptionbuttoncontainer"
            | "windowscaptionbutton"
            | "tabiconview"
            | "labelbuttonlabel"
            | "multicontentsviewminitoolbar"
            | "newtabfooterwebview"
    ) {
        return true;
    }
    let aid = auto_id.to_ascii_lowercase();
    [
        "addressdisplaybox",
        "titlebar",
        "statusbar",
        "menubar",
        "tabstrip",
        "bookmarkbar",
        "toolbar",
    ]
    .iter()
    .any(|needle| aid.contains(needle) || cls.contains(needle))
}

fn process_identity_for_pid(pid: u32) -> (Option<String>, u64) {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process == 0 {
            return (None, 0);
        }
        let mut creation = FileTime::default();
        let mut exit = FileTime::default();
        let mut kernel = FileTime::default();
        let mut user = FileTime::default();
        let start_time =
            if GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) != 0 {
                ((creation.high as u64) << 32) | (creation.low as u64)
            } else {
                0
            };
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut size);
        CloseHandle(process);
        if ok == 0 || size == 0 {
            return (None, start_time);
        }
        let path = String::from_utf16_lossy(&buffer[..size as usize]);
        let name = path
            .rsplit(['\\', '/'])
            .next()
            .map(str::to_lowercase)
            .filter(|n| !n.is_empty());
        (name, start_time)
    }
}

#[cfg(test)]
fn exe_name_for_pid(pid: u32) -> Option<String> {
    process_identity_for_pid(pid).0
}

fn window_class_name(hwnd: isize) -> String {
    let mut buffer = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    String::from_utf16_lossy(&buffer[..len.max(0) as usize])
}

fn find_chromium_render_hosts(parent_hwnd: isize) -> Vec<isize> {
    unsafe extern "system" fn collect_cb(hwnd: isize, lparam: isize) -> i32 {
        let list = &mut *(lparam as *mut Vec<isize>);
        if window_class_name(hwnd) == "Chrome_RenderWidgetHostHWND" {
            list.push(hwnd);
        }
        1
    }
    let mut list = Vec::new();
    unsafe {
        EnumChildWindows(
            parent_hwnd,
            collect_cb,
            (&mut list as *mut Vec<isize>) as isize,
        );
    }
    list
}

/// Reads `RuntimeId` (explicitly non-waking in Chromium's `ax_platform_node_win.cc`)
/// as a `Vec<i32>` from a UIA element.
unsafe fn element_runtime_id(elem: &IUIAutomationElement) -> Option<Vec<i32>> {
    struct OwnedSafeArray(*mut SAFEARRAY);
    impl Drop for OwnedSafeArray {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = SafeArrayDestroy(self.0);
                }
            }
        }
    }
    let sa = OwnedSafeArray(elem.GetRuntimeId().ok()?);
    if sa.0.is_null() {
        return None;
    }
    let lb = SafeArrayGetLBound(sa.0, 1).ok()?;
    let ub = SafeArrayGetUBound(sa.0, 1).ok()?;
    if ub < lb {
        return None;
    }
    let len = (ub - lb + 1) as usize;
    let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    SafeArrayAccessData(sa.0, &mut ptr).ok()?;
    let slice = std::slice::from_raw_parts(ptr as *const i32, len);
    let out = slice.to_vec();
    let _ = SafeArrayUnaccessData(sa.0);
    Some(out)
}

fn chromium_web_root_runtime_id(
    automation: &IUIAutomation2,
    raw_walker: &IUIAutomationTreeWalker,
    rwh_hwnd: isize,
) -> Option<Vec<i32>> {
    unsafe {
        let root = automation.ElementFromHandle(HWND(rwh_hwnd as _)).ok()?;
        let web_root = raw_walker.GetFirstChildElement(&root).ok()?;
        element_runtime_id(&web_root)
    }
}

/// Non-waking probe: checks whether a `Chrome_RenderWidgetHostHWND` already has
/// web-content children via `RawViewWalker::GetFirstChildElement` only (never
/// queries waking properties like `Name` or `ControlType`).
fn is_chromium_host_awake(
    automation: &IUIAutomation2,
    raw_walker: &IUIAutomationTreeWalker,
    rwh_hwnd: isize,
) -> bool {
    unsafe {
        let Ok(root) = automation.ElementFromHandle(HWND(rwh_hwnd as _)) else {
            return false;
        };
        let Ok(first) = raw_walker.GetFirstChildElement(&root) else {
            return false;
        };
        raw_walker.GetFirstChildElement(&first).is_ok()
    }
}

/// Explicitly wakes a Chromium/Electron `Chrome_RenderWidgetHostHWND` using
/// both Chromium's UIA property trigger (`NotifyAPIObserverForPropertyRequest`)
/// and the legacy MSAA honeypot (`WM_GETOBJECT` with `kIdScreenReaderHoneyPot`),
/// then polls until web-content children appear or `wake_deadline` expires.
fn wake_chromium_host(
    automation: &IUIAutomation2,
    raw_walker: &IUIAutomationTreeWalker,
    rwh_hwnd: isize,
    wake_deadline: Instant,
) {
    unsafe {
        let mut ignored = 0usize;
        let _ = SendMessageTimeoutW(
            rwh_hwnd,
            WM_GETOBJECT,
            0,
            CHROMIUM_HONEYPOT_OBJ_ID,
            SMTO_ABORTIFHUNG,
            100,
            &mut ignored,
        );

        if let Ok(root) = automation.ElementFromHandle(HWND(rwh_hwnd as _)) {
            let _ = root.CurrentName();
            if let Ok(web_root) = raw_walker.GetFirstChildElement(&root) {
                let _ = web_root.CurrentName();
                let _ = web_root.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId);
                if let Ok(legacy) = web_root
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                        UIA_LegacyIAccessiblePatternId,
                    )
                {
                    let _ = legacy.CurrentName();
                }
            }
        }
    }

    while Instant::now() < wake_deadline {
        if is_chromium_host_awake(automation, raw_walker, rwh_hwnd) {
            return;
        }
        let remaining = wake_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return;
        }
        std::thread::sleep(WAKE_POLL_INTERVAL.min(remaining));
    }
}

unsafe fn build_full_cache_request(
    automation: &IUIAutomation2,
) -> windows::core::Result<IUIAutomationCacheRequest> {
    let req = automation.CreateCacheRequest()?;
    req.SetTreeScope(TreeScope_Element)?;
    req.AddProperty(UIA_ControlTypePropertyId)?;
    req.AddProperty(UIA_ClassNamePropertyId)?;
    req.AddProperty(UIA_AutomationIdPropertyId)?;
    req.AddProperty(UIA_NamePropertyId)?;
    req.AddProperty(UIA_IsOffscreenPropertyId)?;
    req.AddProperty(UIA_IsPasswordPropertyId)?;
    req.AddProperty(UIA_NativeWindowHandlePropertyId)?;
    req.AddPattern(UIA_TextPatternId)?;
    Ok(req)
}

unsafe fn build_hwnd_only_cache_request(
    automation: &IUIAutomation2,
) -> windows::core::Result<IUIAutomationCacheRequest> {
    let req = automation.CreateCacheRequest()?;
    req.SetTreeScope(TreeScope_Element)?;
    // `UIA_NativeWindowHandlePropertyId` is explicitly non-waking in Chromium.
    req.AddProperty(UIA_NativeWindowHandlePropertyId)?;
    Ok(req)
}

fn is_content_name_control(kind: UIA_CONTROLTYPE_ID) -> bool {
    [
        UIA_TextControlTypeId,
        UIA_HyperlinkControlTypeId,
        UIA_ListItemControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_DataItemControlTypeId,
        UIA_EditControlTypeId,
    ]
    .contains(&kind)
}

unsafe fn read_text_pattern_visible(
    pattern: &IUIAutomationTextPattern,
    max_chars: usize,
    deadline: Instant,
) -> Option<(String, bool)> {
    let ranges = pattern.GetVisibleRanges().ok()?;
    let count = ranges.Length().ok()?;
    if count <= 0 {
        return None;
    }
    let mut out = String::new();
    let mut chars_read = 0usize;
    let mut truncated = false;
    for i in 0..count {
        if Instant::now() >= deadline {
            truncated = true;
            break;
        }
        let remaining = max_chars.saturating_sub(chars_read);
        if remaining == 0 {
            truncated = true;
            break;
        }
        let Ok(range) = ranges.GetElement(i) else {
            continue;
        };
        let ask = (remaining.saturating_add(1)).min(i32::MAX as usize) as i32;
        let Ok(bstr) = range.GetText(ask) else {
            continue;
        };
        let piece = bstr.to_string();
        let trimmed = piece.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
            chars_read += 1;
        }
        let piece_chars = trimmed.chars().count();
        if piece_chars > remaining {
            let cut_at = trimmed
                .char_indices()
                .nth(remaining)
                .map_or(trimmed.len(), |(idx, _)| idx);
            out.push_str(&trimmed[..cut_at]);
            truncated = true;
            break;
        } else {
            out.push_str(trimmed);
            chars_read += piece_chars;
        }
    }
    Some((out, truncated))
}

/// Prefers `GetVisibleRanges()`. Without visible ranges, reads the document
/// ONLY when its whole text is at most `MAX_WHOLE_TEXT_FALLBACK_CHARS` (4,000);
/// longer documents without visible ranges are skipped so off-screen text is
/// never read.
unsafe fn read_text_pattern_visible_or_small(
    pattern: &IUIAutomationTextPattern,
    max_chars: usize,
    deadline: Instant,
) -> Option<(String, bool)> {
    if let Some((text, cut)) = read_text_pattern_visible(pattern, max_chars, deadline) {
        if !text.trim().is_empty() {
            return Some((text, cut));
        }
    }
    if Instant::now() >= deadline {
        return None;
    }
    let doc = pattern.DocumentRange().ok()?;
    let probe = (MAX_WHOLE_TEXT_FALLBACK_CHARS + 1) as i32;
    let raw = doc.GetText(probe).ok()?.to_string();
    if raw.chars().count() > MAX_WHOLE_TEXT_FALLBACK_CHARS {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_head(trimmed, max_chars))
}

#[cfg(test)]
mod measure_tests {
    use super::*;
    use crate::platform::screen_text::{run_source_sync, ReadMethod, ScreenText, TextCollector};
    use crate::screen_words::pick_words;
    use std::path::PathBuf;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(
            callback: unsafe extern "system" fn(isize, isize) -> i32,
            lparam: isize,
        ) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn IsIconic(hwnd: isize) -> i32;
        fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
    }

    #[test]
    fn windows_shell_and_chrome_classification() {
        assert!(is_windows_shell_window(Some("explorer.exe"), "Progman"));
        assert!(is_windows_shell_window(Some("explorer.exe"), "WorkerW"));
        assert!(is_windows_shell_window(
            Some("explorer.exe"),
            "Shell_TrayWnd"
        ));
        assert!(is_windows_shell_window(
            Some("explorer.exe"),
            "Shell_SecondaryTrayWnd"
        ));
        assert!(!is_windows_shell_window(
            Some("explorer.exe"),
            "CabinetWClass"
        ));
        assert!(!is_windows_shell_window(
            Some("chrome.exe"),
            "Chrome_WidgetWin_1"
        ));

        assert!(is_chrome_element(UIA_TitleBarControlTypeId, "", ""));
        assert!(is_chrome_element(UIA_TabItemControlTypeId, "", ""));
        assert!(is_chrome_element(UIA_ToolBarControlTypeId, "", ""));
        assert!(is_chrome_element(UIA_StatusBarControlTypeId, "", ""));
        assert!(is_chrome_element(
            UIA_EditControlTypeId,
            "OmniboxViewViews",
            ""
        ));
        assert!(is_chrome_element(
            UIA_PaneControlTypeId,
            "BookmarkBarView",
            ""
        ));
        assert!(!is_chrome_element(UIA_DocumentControlTypeId, "", ""));
        assert!(!is_chrome_element(UIA_TextControlTypeId, "", ""));
    }

    fn matches_target_exe(exe: &str, targets: &[String]) -> bool {
        let lower = exe.to_lowercase();
        targets.iter().any(|t| {
            let tl = t.to_lowercase();
            if tl == "t3 code" {
                lower == "t3 code.exe"
                    || (lower.starts_with("t3 code (") && lower.ends_with(").exe"))
            } else {
                lower == tl
            }
        })
    }

    fn find_open_windows(targets: &[String]) -> Vec<(String, isize, bool, String)> {
        struct Ctx<'a> {
            targets: &'a [String],
            found: Vec<(String, isize, bool, String)>,
        }
        unsafe extern "system" fn enum_cb(hwnd: isize, lparam: isize) -> i32 {
            let ctx = &mut *(lparam as *mut Ctx<'_>);
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let minimized = IsIconic(hwnd) != 0;
            let mut rect = Rect::default();
            if !minimized
                && (GetWindowRect(hwnd, &mut rect) == 0
                    || (rect.right - rect.left) < 100
                    || (rect.bottom - rect.top) < 100)
            {
                return 1;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 || pid == std::process::id() {
                return 1;
            }
            if let Some(exe) = exe_name_for_pid(pid) {
                if matches_target_exe(&exe, ctx.targets) {
                    let class = window_class_name(hwnd);
                    ctx.found.push((exe, hwnd, minimized, class));
                }
            }
            1
        }
        let mut ctx = Ctx {
            targets,
            found: Vec::new(),
        };
        unsafe {
            EnumWindows(enum_cb, (&mut ctx as *mut Ctx<'_>) as isize);
        }
        ctx.found
    }

    fn measure_hwnd_once(hwnd: isize, options: &ReadOptions) -> ScreenText {
        let started = Instant::now();
        let deadline = started + options.timeout;
        let collector = TextCollector::new(options.max_chars, options.max_elements);
        match NativeSource::for_window(hwnd, false, options) {
            Some(source) => run_source_sync(source, options, started, deadline, &collector),
            None => ScreenText::empty(ReadMethod::Unavailable, started.elapsed()),
        }
    }

    /// Opt-in live measurement of already-open top-level windows with `wake: false`.
    /// Never focuses, moves, changes, or wakes any window, and prints ONLY counts
    /// and timings — never screen text, picked words, or window titles.
    #[test]
    #[ignore = "opt-in measurement; set YAPYAP_MEASURE_SCREEN_WORDS=1"]
    fn measure_open_windows() {
        if std::env::var("YAPYAP_MEASURE_SCREEN_WORDS").as_deref() != Ok("1") {
            return;
        }
        let targets: Vec<String> = std::env::var("YAPYAP_MEASURE_APPS")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.split(',').map(|x| x.trim().to_owned()).collect())
            .unwrap_or_else(|| {
                [
                    "Code.exe",
                    "Cursor.exe",
                    "WindowsTerminal.exe",
                    "chrome.exe",
                    "msedge.exe",
                    "notepad.exe",
                    "explorer.exe",
                    "t3 code",
                    "ChatGPT.exe",
                    "Claude.exe",
                ]
                .into_iter()
                .map(str::to_owned)
                .collect()
            });
        let runs: usize = std::env::var("YAPYAP_MEASURE_RUNS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5);

        let windows = find_open_windows(&targets);
        println!(
            "exe | win_idx | class | minimized | run | chars | elements | ms | truncated | how | words_picked"
        );
        let options = ReadOptions {
            wake: false,
            ..Default::default()
        };

        let mut per_exe_index: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for (exe, hwnd, minimized, class) in windows {
            let idx = per_exe_index.entry(exe.clone()).or_insert(0);
            *idx += 1;
            let win_idx = *idx;
            for run in 1..=runs {
                let res = measure_hwnd_once(hwnd, &options);
                let char_count = res.text.chars().count();
                let picked_count = pick_words(&res.text, &[], 100).len();
                // PRIVACY: print ONLY aggregate counts and timings.
                println!(
                    "{exe} | {win_idx} | {class} | {minimized} | {run} | {char_count} | {} | {:.1} | {} | {} | {picked_count}",
                    res.elements_visited,
                    res.took.as_secs_f64() * 1000.0,
                    res.truncated,
                    res.how.as_str(),
                );
            }
        }
    }

    fn find_chromium_binary() -> Option<PathBuf> {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let pw_dir = PathBuf::from(&local).join("ms-playwright");
            if let Ok(entries) = std::fs::read_dir(&pw_dir) {
                let mut dirs: Vec<PathBuf> = entries
                    .flatten()
                    .filter(|e| {
                        let name = e.file_name().to_string_lossy().to_lowercase();
                        name.starts_with("chromium-") && !name.contains("headless")
                    })
                    .map(|e| e.path())
                    .collect();
                dirs.sort();
                for dir in dirs.into_iter().rev() {
                    for rel in [r"chrome-win64\chrome.exe", r"chrome-win\chrome.exe"] {
                        let bin = dir.join(rel);
                        if bin.exists() {
                            return Some(bin);
                        }
                    }
                }
            }
        }
        let candidates = [
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ];
        for path in candidates {
            let p = PathBuf::from(path);
            if p.exists() {
                return Some(p);
            }
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let user_chrome = PathBuf::from(&local).join(r"Google\Chrome\Application\chrome.exe");
            if user_chrome.exists() {
                return Some(user_chrome);
            }
        }
        None
    }

    /// Opt-in test for `wake: false` vs `wake: true` on a freshly launched
    /// Chrome/Chromium instance with a temporary profile and synthetic HTML.
    /// Requires the host machine to have been idle for at least 120 seconds.
    #[test]
    #[ignore = "opt-in Chromium wake test; set YAPYAP_MEASURE_CHROMIUM_WAKE=1 when idle >= 120s"]
    fn measure_chromium_wake() {
        if std::env::var("YAPYAP_MEASURE_CHROMIUM_WAKE").as_deref() != Ok("1") {
            return;
        }
        let idle = crate::user_activity::idle_for().unwrap_or(Duration::ZERO);
        if idle < Duration::from_secs(120) {
            println!(
                "SKIPPED_NOT_IDLE: idle_secs={:.1} (< 120.0 required)",
                idle.as_secs_f64()
            );
            return;
        }
        let Some(binary) = find_chromium_binary() else {
            println!("SKIPPED_NO_CHROMIUM_BINARY");
            return;
        };

        let temp_dir =
            std::env::temp_dir().join(format!("yapyap-wake-test-{}", std::process::id()));
        let profile_dir = temp_dir.join("profile");
        let html_path = temp_dir.join("synthetic.html");
        let _ = std::fs::create_dir_all(&profile_dir);
        let synthetic_html = r#"<!doctype html>
<html><head><title>Synthetic Wake Fixture</title></head>
<body>
<h1>YapYap Screen Words Synthetic Fixture</h1>
<p>Inspecting liveTranscription.ts, screen_words.rs, and tokio-tungstenite with GraphQL and WebSocket.</p>
<p>Ask Priya and Kowalski about Ghostty, Playwright, and Supabase deployment on Kubernetes.</p>
<pre>pub fn capture_dictation_context(profile: &str) -> Vec&lt;String&gt; { vec!["Tauri".into()] }</pre>
</body></html>"#;
        std::fs::write(&html_path, synthetic_html).expect("write synthetic html");
        let file_url = format!("file:///{}", html_path.to_string_lossy().replace('\\', "/"));

        println!(
            "CHROMIUM_WAKE_TEST binary={} idle_secs={:.1}",
            binary.file_name().unwrap_or_default().to_string_lossy(),
            idle.as_secs_f64()
        );
        let mut child = std::process::Command::new(&binary)
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-extensions")
            .arg("--disable-sync")
            .arg("--disable-features=CalculateNativeWinOcclusion")
            .arg("--disable-backgrounding-occluded-windows")
            .arg("--window-size=1024,768")
            .arg(format!("--app={file_url}"))
            .spawn()
            .expect("spawn synthetic chromium");
        let child_pid = child.id();

        let mut target_hwnd = 0isize;
        let wait_start = Instant::now();
        while wait_start.elapsed() < Duration::from_secs(8) {
            struct FindByPid {
                pid: u32,
                hwnd: isize,
            }
            unsafe extern "system" fn cb(hwnd: isize, lparam: isize) -> i32 {
                let ctx = &mut *(lparam as *mut FindByPid);
                if IsWindowVisible(hwnd) == 0 {
                    return 1;
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid == ctx.pid && window_class_name(hwnd) == "Chrome_WidgetWin_1" {
                    let mut rect = Rect::default();
                    if GetWindowRect(hwnd, &mut rect) != 0
                        && (rect.right - rect.left) >= 200
                        && (rect.bottom - rect.top) >= 200
                    {
                        ctx.hwnd = hwnd;
                        return 0;
                    }
                }
                1
            }
            let mut finder = FindByPid {
                pid: child_pid,
                hwnd: 0,
            };
            unsafe {
                EnumWindows(cb, (&mut finder as *mut FindByPid) as isize);
            }
            if finder.hwnd != 0 {
                target_hwnd = finder.hwnd;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }

        std::thread::sleep(Duration::from_millis(1200));

        if target_hwnd != 0 {
            let rwh_count = find_chromium_render_hosts(target_hwnd).len();
            println!("CHROMIUM_FOUND rwh_count={rwh_count}");
            println!(
                "phase | run | chars | elements | ms | truncated | how | words_picked | has_synthetic_term"
            );
            let opts_no_wake = ReadOptions {
                wake: false,
                timeout: Duration::from_millis(400),
                ..Default::default()
            };
            for run in 1..=2 {
                let res = measure_hwnd_once(target_hwnd, &opts_no_wake);
                let words = pick_words(&res.text, &[], 100);
                let has_term = words.iter().any(|w| w == "liveTranscription.ts");
                println!(
                    "wake_false_before | {run} | {} | {} | {:.1} | {} | {} | {} | {has_term}",
                    res.text.chars().count(),
                    res.elements_visited,
                    res.took.as_secs_f64() * 1000.0,
                    res.truncated,
                    res.how.as_str(),
                    words.len()
                );
            }

            let opts_wake = ReadOptions {
                wake: true,
                timeout: Duration::from_millis(2_500),
                ..Default::default()
            };
            let res_wake = measure_hwnd_once(target_hwnd, &opts_wake);
            let words_wake = pick_words(&res_wake.text, &[], 100);
            let has_term_wake = words_wake.iter().any(|w| w == "liveTranscription.ts");
            println!(
                "wake_true_cold | 1 | {} | {} | {:.1} | {} | {} | {} | {has_term_wake}",
                res_wake.text.chars().count(),
                res_wake.elements_visited,
                res_wake.took.as_secs_f64() * 1000.0,
                res_wake.truncated,
                res_wake.how.as_str(),
                words_wake.len()
            );

            for run in 1..=3 {
                let res = measure_hwnd_once(target_hwnd, &opts_no_wake);
                let words = pick_words(&res.text, &[], 100);
                let has_term = words.iter().any(|w| w == "liveTranscription.ts");
                println!(
                    "wake_false_after | {run} | {} | {} | {:.1} | {} | {} | {} | {has_term}",
                    res.text.chars().count(),
                    res.elements_visited,
                    res.took.as_secs_f64() * 1000.0,
                    res.truncated,
                    res.how.as_str(),
                    words.len()
                );
            }
        } else {
            println!("CHROMIUM_WINDOW_NOT_FOUND");
        }

        let _ = child.kill();
        let _ = child.wait();
        std::thread::sleep(Duration::from_millis(300));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
