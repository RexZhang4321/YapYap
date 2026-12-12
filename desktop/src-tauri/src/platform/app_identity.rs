//! Identity of the frontmost application only: a Windows executable name or a
//! macOS bundle identifier. Never reads window titles, field text or selection.

/// Lowercased executable file name (Windows) or bundle identifier (macOS) of
/// the frontmost app, or None when it is YapYap itself or cannot be read.
#[cfg(windows)]
pub fn frontmost_app_id() -> Option<String> {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, process_id: *mut u32) -> u32;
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
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    unsafe {
        let window = GetForegroundWindow();
        if window == 0 {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return None;
        }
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

#[cfg(target_os = "macos")]
pub fn frontmost_app_id() -> Option<String> {
    use objc2::{class, msg_send, runtime::AnyObject};
    use std::ffi::{c_char, CStr};
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let application: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if application.is_null() {
            return None;
        }
        let pid: i32 = msg_send![application, processIdentifier];
        if pid == std::process::id() as i32 {
            return None;
        }
        let bundle: *mut AnyObject = msg_send![application, bundleIdentifier];
        if bundle.is_null() {
            return None;
        }
        let utf8: *const c_char = msg_send![bundle, UTF8String];
        if utf8.is_null() {
            return None;
        }
        let id = CStr::from_ptr(utf8).to_string_lossy().to_lowercase();
        (!id.is_empty()).then_some(id)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn frontmost_app_id() -> Option<String> {
    None
}
