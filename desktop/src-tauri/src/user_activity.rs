//! How long since the user last used the keyboard or mouse anywhere on the
//! system. Reads only a timestamp: no keys, positions or app information.
use std::time::Duration;

#[cfg(windows)]
pub(crate) fn idle_for() -> Option<Duration> {
    #[repr(C)]
    struct LastInputInfo {
        size: u32,
        time: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTickCount() -> u32;
    }
    let mut info = LastInputInfo {
        size: std::mem::size_of::<LastInputInfo>() as u32,
        time: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return None;
    }
    // Both are 32-bit millisecond tick counts; wrapping keeps this right across rollover.
    let idle = unsafe { GetTickCount() }.wrapping_sub(info.time);
    Some(Duration::from_millis(u64::from(idle)))
}

#[cfg(target_os = "macos")]
pub(crate) fn idle_for() -> Option<Duration> {
    // kCGEventSourceStateCombinedSessionState and kCGAnyInputEventType.
    // Needs no Accessibility or Input Monitoring permission.
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    let seconds = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    (seconds.is_finite() && seconds >= 0.0).then(|| Duration::from_secs_f64(seconds))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn idle_for() -> Option<Duration> {
    None
}
