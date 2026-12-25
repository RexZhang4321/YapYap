//! Whether macOS lets YapYap read the focused field of other apps and paste
//! there. One Accessibility switch covered every app until macOS 27.3, where
//! "System & App Protection Override" took its place and can cover a few apps
//! only. `AXIsProcessTrusted` then still says yes, and keys sent to any other
//! app may simply not arrive, so the app in question has to be named.
use core_foundation::{
    base::TCFType,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use objc2::{class, msg_send, runtime::AnyObject};
use std::ffi::{c_char, c_void, CStr};

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
}
extern "C" {
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// A string constant that only newer systems have.
fn constant(name: &CStr) -> Option<CFString> {
    const ANY_LIBRARY: *mut c_void = -2isize as *mut c_void;
    unsafe {
        let address = dlsym(ANY_LIBRARY, name.as_ptr()) as *const CFStringRef;
        if address.is_null() || (*address).is_null() {
            return None;
        }
        Some(CFString::wrap_under_get_rule(*address))
    }
}

fn target_option() -> Option<CFString> {
    constant(c"kAXTrustedCheckOptionTargetBundleIdentifier")
}

/// macOS 27.3 and later: the user picks apps in a list of their own.
pub(crate) fn chosen_per_app() -> bool {
    target_option().is_some()
}

fn allowed_for(target: Option<CFString>) -> bool {
    if !unsafe { AXIsProcessTrusted() } {
        return false;
    }
    let (Some(option), Some(target)) = (target_option(), target) else {
        return true;
    };
    let options = CFDictionary::from_CFType_pairs(&[(option, target)]);
    unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) }
}

/// At least one app may be pasted into.
pub(crate) fn allowed_somewhere() -> bool {
    unsafe { AXIsProcessTrusted() }
}

pub(crate) fn allowed_everywhere() -> bool {
    allowed_for(constant(c"kAXTrustedCheckTargetAllApplications"))
}

pub(crate) fn allowed_in(pid: i32) -> bool {
    let identifier = unsafe {
        let application: *mut AnyObject = msg_send![class!(NSRunningApplication),
            runningApplicationWithProcessIdentifier: pid];
        if application.is_null() {
            None
        } else {
            let identifier: *mut AnyObject = msg_send![application, bundleIdentifier];
            (!identifier.is_null()).then(|| CFString::wrap_under_get_rule(identifier as _))
        }
    };
    allowed_for(identifier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_constants_are_not_an_error() {
        assert!(constant(c"kYapYapNoSuchConstant").is_none());
        assert!(constant(c"kAXTrustedCheckOptionPrompt").is_some());
        // Naming an app never allows more than the general answer.
        assert!(allowed_somewhere() || !(allowed_everywhere() || allowed_in(1)));
    }
}
