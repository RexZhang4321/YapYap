//! Windows visible screen-text reader using UI Automation (`CUIAutomation8`).
//!
//! # Chromium & Electron wake behavior
//! Chromium-based browsers and Electron apps on Windows keep their web-content
//! accessibility tree disabled until an assistive client signals usage
//! (`ui/accessibility/platform/ax_platform_node_win.cc`,
//! `content/browser/renderer_host/legacy_render_widget_host_win.cc`):
//! - Querying web-content UIA properties (`Name`, `ControlType`, `IsOffscreen`,
//!   `IsPassword`, `TextPattern`) on a `Chrome_RenderWidgetHostHWND` descendant
//!   triggers `AXPlatformNodeWin::NotifyAPIObserverForPropertyRequest` ->
//!   `OnPropertiesUsedInWebContent()` -> `EnableAXModeFromPlatform(kAXModeBasic)`.
//! - Legacy MSAA builds respond to `WM_GETOBJECT` with `kIdScreenReaderHoneyPot`
//!   (`lParam = 1`) paired with `get_accName`.
//! - Navigation (`Navigate(FirstChild)`) and `NativeWindowHandle` do NOT enable
//!   web-content accessibility.
//!
//! When `options.wake == false`, any asleep `Chrome_RenderWidgetHostHWND` child
//! is detected non-invasively via `RawViewWalker` and skipped before requesting
//! waking properties, so YapYap never silently wakes accessibility in an app.
//! When `options.wake == true`, YapYap explicitly wakes the web-content root
//! and polls within the remaining time budget; once woken, Chromium installs a
//! process-scoped `AXMode` (`CreateScopedModeForProcess`), so accessibility
//! stays enabled for that process until it exits.
use super::{truncate_tail, FocusedRead, ReadOptions, ScreenTextSource, TextCollector};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::*;

const MAX_WALK_DEPTH: usize = 32;
/// Minimum UIA connection/transaction timeout so normal IPC succeeds while
/// hung windows still unwind promptly.
const MIN_UIA_TIMEOUT_MS: u32 = 100;
const MAX_UIA_TIMEOUT_MS: u32 = 350;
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

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> isize;
    fn QueryFullProcessImageNameW(
        process: isize,
        flags: u32,
        name: *mut u16,
        size: *mut u32,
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
    // Field order matters: `automation` must drop before `_apartment`.
    automation: IUIAutomation2,
    _apartment: Apartment,
    hwnd: isize,
    pid: u32,
    app_id: Option<String>,
    allow_focused_read: bool,
    asleep_rwh_hwnds: HashSet<isize>,
    asleep_web_root_ids: HashSet<Vec<i32>>,
}

// `NativeSource` is constructed and used exclusively on the dedicated worker thread.
unsafe impl Send for NativeSource {}

impl NativeSource {
    #[allow(dead_code)] // Step 1 (HAN-69): called by `read_visible_text` in Step 2.
    pub(crate) fn new(options: &ReadOptions) -> Option<Self> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd == 0 {
            return None;
        }
        Self::for_window(hwnd, true, options)
    }

    pub(crate) fn for_window(
        hwnd: isize,
        allow_focused_read: bool,
        options: &ReadOptions,
    ) -> Option<Self> {
        if hwnd == 0 {
            return None;
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let app_id = if allow_focused_read {
            // For live foreground reads, reuse `app_identity::frontmost_app_id()`
            // and verify the foreground window didn't change.
            let id = crate::platform::app_identity::frontmost_app_id();
            if unsafe { GetForegroundWindow() } != hwnd {
                return None;
            }
            id
        } else {
            exe_name_for_pid(pid)
        };

        unsafe {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let apartment = Apartment(com);
            let automation: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            let uia_ms =
                (options.timeout.as_millis() as u32).clamp(MIN_UIA_TIMEOUT_MS, MAX_UIA_TIMEOUT_MS);
            let _ = automation.SetConnectionTimeout(uia_ms);
            let _ = automation.SetTransactionTimeout(uia_ms);

            Some(Self {
                automation,
                _apartment: apartment,
                hwnd,
                pid,
                app_id,
                allow_focused_read,
                asleep_rwh_hwnds: HashSet::new(),
                asleep_web_root_ids: HashSet::new(),
            })
        }
    }

    /// Inspects `Chrome_RenderWidgetHostHWND` child windows. When `wake` is
    /// `false`, records asleep render hosts so we never query waking properties
    /// on them. When `wake` is `true`, wakes them and waits within `deadline`.
    fn prepare_chromium_hosts(&mut self, wake: bool, deadline: Instant) {
        let rwh_hwnds = find_chromium_render_hosts(self.hwnd);
        if rwh_hwnds.is_empty() {
            return;
        }
        let Ok(raw_walker) = (unsafe { self.automation.RawViewWalker() }) else {
            if !wake {
                self.asleep_rwh_hwnds.extend(rwh_hwnds);
            }
            return;
        };

        for rwh in rwh_hwnds {
            if Instant::now() >= deadline {
                if !wake {
                    self.asleep_rwh_hwnds.insert(rwh);
                }
                break;
            }
            if is_chromium_host_awake(&self.automation, &raw_walker, rwh) {
                continue;
            }
            if !wake {
                self.asleep_rwh_hwnds.insert(rwh);
                if let Some(id) = chromium_web_root_runtime_id(&self.automation, &raw_walker, rwh) {
                    self.asleep_web_root_ids.insert(id);
                }
            } else {
                wake_chromium_host(&self.automation, &raw_walker, rwh, deadline);
            }
        }
    }
}

impl ScreenTextSource for NativeSource {
    fn has_permission(&self) -> bool {
        true
    }

    fn app_id(&self) -> Option<String> {
        self.app_id.clone()
    }

    fn read_focused(&mut self, max_chars: usize, deadline: Instant) -> FocusedRead {
        if !self.allow_focused_read || Instant::now() >= deadline {
            return FocusedRead::Unavailable;
        }
        // Check Win32 focus HWND before calling UIA on Chromium so `wake: false`
        // never wakes an asleep web-content host through `GetFocusedElement`.
        let rwh_hwnds = find_chromium_render_hosts(self.hwnd);
        if !rwh_hwnds.is_empty() {
            let mut thread_pid = 0u32;
            let thread_id = unsafe { GetWindowThreadProcessId(self.hwnd, &mut thread_pid) };
            let mut info = GuiThreadInfo {
                size: std::mem::size_of::<GuiThreadInfo>() as u32,
                ..Default::default()
            };
            if unsafe { GetGUIThreadInfo(thread_id, &mut info) } != 0
                && rwh_hwnds.contains(&info.focus)
            {
                if let Ok(raw_walker) = unsafe { self.automation.RawViewWalker() } {
                    if !is_chromium_host_awake(&self.automation, &raw_walker, info.focus) {
                        return FocusedRead::Unavailable;
                    }
                } else {
                    return FocusedRead::Unavailable;
                }
            }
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
            if focused
                .CurrentIsPassword()
                .is_ok_and(|is_pw| is_pw.as_bool())
            {
                return FocusedRead::Password;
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

    fn walk_window(&mut self, options: &ReadOptions, deadline: Instant, sink: &TextCollector) {
        self.prepare_chromium_hosts(options.wake, deadline);
        if Instant::now() >= deadline {
            sink.mark_truncated();
            return;
        }

        unsafe {
            let guard_chromium = !self.asleep_rwh_hwnds.is_empty();
            // When guarding asleep Chromium render hosts (`wake: false`), use
            // `RawViewWalker` so `AXFragmentRootWin` (which is not a control
            // element) is visited and pruned via non-waking `NativeWindowHandle`
            // / `RuntimeId` BEFORE ever touching `RootWebArea` properties.
            let walker = if guard_chromium {
                match self.automation.RawViewWalker() {
                    Ok(w) => w,
                    Err(_) => return,
                }
            } else {
                match self.automation.ControlViewWalker() {
                    Ok(w) => w,
                    Err(_) => return,
                }
            };
            let Ok(full_cache) = build_full_cache_request(&self.automation) else {
                return;
            };
            let nav_cache = if guard_chromium {
                match build_hwnd_only_cache_request(&self.automation) {
                    Ok(c) => Some(c),
                    Err(_) => return,
                }
            } else {
                None
            };

            let Ok(root) = self.automation.ElementFromHandle(HWND(self.hwnd as _)) else {
                return;
            };

            // Explicit DFS stack: `(element, depth, is_root)`.
            let mut stack: Vec<(IUIAutomationElement, usize, bool)> = Vec::with_capacity(64);
            stack.push((root, 0, true));

            while let Some((elem, depth, is_root)) = stack.pop() {
                if Instant::now() >= deadline {
                    sink.mark_truncated();
                    break;
                }
                if sink.is_full() {
                    break;
                }

                // When guarding asleep Chromium render hosts (`wake: false`),
                // check `NativeWindowHandle` and `RuntimeId` FIRST (both are
                // explicitly non-waking in Chromium) before requesting
                // `Name`/`ControlType`/`TextPattern` or descending.
                let cached = if is_root {
                    match elem.BuildUpdatedCache(&full_cache) {
                        Ok(c) => c,
                        Err(_) => continue,
                    }
                } else if guard_chromium {
                    if elem
                        .CachedNativeWindowHandle()
                        .is_ok_and(|h| self.asleep_rwh_hwnds.contains(&(h.0 as isize)))
                    {
                        continue;
                    }
                    if !self.asleep_web_root_ids.is_empty()
                        && element_runtime_id(&elem)
                            .is_some_and(|id| self.asleep_web_root_ids.contains(&id))
                    {
                        continue;
                    }
                    match elem.BuildUpdatedCache(&full_cache) {
                        Ok(c) => c,
                        Err(_) => continue,
                    }
                } else {
                    elem
                };

                if !sink.record_element() {
                    break;
                }

                // Never read or descend into password fields.
                if cached.CachedIsPassword().is_ok_and(|pw| pw.as_bool()) {
                    continue;
                }

                // Skip offscreen subtrees (e.g. background tabs, scrolled-out rows),
                // except the root top-level window itself.
                if !is_root && cached.CachedIsOffscreen().is_ok_and(|off| off.as_bool()) {
                    continue;
                }

                let control_type = cached
                    .CachedControlType()
                    .unwrap_or(UIA_CustomControlTypeId);

                if !is_root && skip_subtree_control(control_type) {
                    continue;
                }

                let mut extracted_text_subtree = false;
                if !is_root {
                    let remaining = sink.remaining_chars();
                    if remaining == 0 {
                        sink.mark_truncated();
                        break;
                    }
                    if let Ok(pattern) =
                        cached.GetCachedPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                    {
                        if let Some((text, cut)) =
                            read_text_pattern_visible_or_tail(&pattern, remaining, deadline)
                        {
                            if cut {
                                sink.mark_truncated();
                            }
                            if !text.trim().is_empty() {
                                let keep_going = sink.push_chunk(&text);
                                extracted_text_subtree =
                                    [UIA_EditControlTypeId, UIA_DocumentControlTypeId]
                                        .contains(&control_type);
                                if !keep_going {
                                    break;
                                }
                            }
                        }
                    }
                    if !extracted_text_subtree && is_value_control(control_type) {
                        if let Ok(val_pat) = cached
                            .GetCachedPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                        {
                            if let Ok(val) = val_pat.CurrentValue() {
                                let s = val.to_string();
                                if !s.trim().is_empty() {
                                    if !sink.push_chunk(&s) {
                                        break;
                                    }
                                    extracted_text_subtree = true;
                                }
                            }
                        }
                    }
                    if !extracted_text_subtree && is_name_control(control_type) {
                        if let Ok(name) = cached.CachedName() {
                            let s = name.to_string();
                            if !s.trim().is_empty() && !sink.push_chunk(&s) {
                                break;
                            }
                        }
                    }
                }

                if extracted_text_subtree || depth >= MAX_WALK_DEPTH {
                    continue;
                }

                // Collect children in reverse so DFS visits them in natural top-to-bottom order.
                let child_cache = nav_cache.as_ref().unwrap_or(&full_cache);
                let mut children: Vec<IUIAutomationElement> = Vec::new();
                let mut next = walker
                    .GetFirstChildElementBuildCache(&cached, child_cache)
                    .ok();
                while let Some(child) = next {
                    if Instant::now() >= deadline {
                        sink.mark_truncated();
                        break;
                    }
                    let sibling = walker
                        .GetNextSiblingElementBuildCache(&child, child_cache)
                        .ok();
                    children.push(child);
                    next = sibling;
                }
                for child in children.into_iter().rev() {
                    stack.push((child, depth + 1, false));
                }
            }
        }
    }
}

fn exe_name_for_pid(pid: u32) -> Option<String> {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process == 0 {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut size);
        CloseHandle(process);
        if ok == 0 || size == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buffer[..size as usize]);
        let name = path.rsplit(['\\', '/']).next()?.to_lowercase();
        (!name.is_empty()).then_some(name)
    }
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
    use windows::Win32::System::Com::SAFEARRAY;
    use windows::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
        SafeArrayUnaccessData,
    };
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
        // In Chromium's UIA tree, `root` is either `AXFragmentRootWin` (whose
        // sole child is `RootWebArea`) or `RootWebArea` directly. An asleep
        // `RootWebArea` has no children; an awake one has real DOM children.
        raw_walker.GetFirstChildElement(&first).is_ok()
    }
}

/// Explicitly wakes a Chromium/Electron `Chrome_RenderWidgetHostHWND` using
/// both Chromium's UIA property trigger (`NotifyAPIObserverForPropertyRequest`)
/// and the legacy MSAA honeypot (`WM_GETOBJECT` with `kIdScreenReaderHoneyPot`),
/// then polls until web-content children appear or `deadline` expires.
fn wake_chromium_host(
    automation: &IUIAutomation2,
    raw_walker: &IUIAutomationTreeWalker,
    rwh_hwnd: isize,
    deadline: Instant,
) {
    unsafe {
        // 1. Legacy MSAA honeypot trigger (for older Chromium/Electron builds).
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

        // 2. Modern native-UIA wake trigger: querying `Name` and `TextPattern`
        //    on the web-content root calls `AXPlatformNodeWin::NotifyAPIObserverForPropertyRequest`
        //    -> `OnPropertiesUsedInWebContent()` and `OnInlineTextBoxesUsed()`.
        //    Querying `LegacyIAccessiblePattern::CurrentName` also sets MSAA's
        //    `is_name_used_` flag to pair with the honeypot on older Chromium builds.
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

    while Instant::now() < deadline {
        if is_chromium_host_awake(automation, raw_walker, rwh_hwnd) {
            return;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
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
    req.AddProperty(UIA_NamePropertyId)?;
    req.AddProperty(UIA_IsOffscreenPropertyId)?;
    req.AddProperty(UIA_IsPasswordPropertyId)?;
    req.AddProperty(UIA_NativeWindowHandlePropertyId)?;
    req.AddPattern(UIA_TextPatternId)?;
    req.AddPattern(UIA_ValuePatternId)?;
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

fn skip_subtree_control(kind: UIA_CONTROLTYPE_ID) -> bool {
    [
        UIA_TitleBarControlTypeId,
        UIA_ScrollBarControlTypeId,
        UIA_ThumbControlTypeId,
        UIA_SeparatorControlTypeId,
        UIA_ToolTipControlTypeId,
        UIA_ImageControlTypeId,
        UIA_SliderControlTypeId,
        UIA_ProgressBarControlTypeId,
        UIA_MenuBarControlTypeId,
    ]
    .contains(&kind)
}

fn is_value_control(kind: UIA_CONTROLTYPE_ID) -> bool {
    [UIA_EditControlTypeId, UIA_ComboBoxControlTypeId].contains(&kind)
}

fn is_name_control(kind: UIA_CONTROLTYPE_ID) -> bool {
    [
        UIA_TextControlTypeId,
        UIA_HyperlinkControlTypeId,
        UIA_ListItemControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_DataItemControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_ButtonControlTypeId,
        UIA_HeaderItemControlTypeId,
        UIA_MenuItemControlTypeId,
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

unsafe fn read_text_pattern_visible_or_tail(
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
    // Fallback for controls that implement TextPattern without GetVisibleRanges.
    let doc = pattern.DocumentRange().ok()?;
    let cap = (max_chars.saturating_mul(2)).min(40_000) as i32;
    let raw = doc.GetText(cap).ok()?.to_string();
    if raw.trim().is_empty() {
        return None;
    }
    Some(truncate_tail(raw.trim(), max_chars))
}

#[cfg(test)]
mod measure_tests {
    use super::*;
    use crate::platform::screen_text::{run_source_sync, ScreenText, TextCollector};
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
            None => ScreenText::empty(
                crate::platform::screen_text::ReadMethod::Unavailable,
                started.elapsed(),
            ),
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
        println!("exe | win_idx | class | minimized | run | chars | elements | ms | truncated | how | words_picked");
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
        // Prefer Playwright's bundled Chromium (no sign-in / first-run modals),
        // then fall back to Google Chrome. Never launch Edge.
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

        // Wait up to 8s for the spawned process's top-level Chromium window.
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

        // Allow page load to settle.
        std::thread::sleep(Duration::from_millis(1200));

        if target_hwnd != 0 {
            let rwh_count = find_chromium_render_hosts(target_hwnd).len();
            println!("CHROMIUM_FOUND rwh_count={rwh_count}");
            println!("phase | run | chars | elements | ms | truncated | how | words_picked | has_synthetic_term");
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

            // Verify that accessibility stays on for subsequent `wake: false` reads.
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
        // Best-effort cleanup of temp profile directory.
        std::thread::sleep(Duration::from_millis(300));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
