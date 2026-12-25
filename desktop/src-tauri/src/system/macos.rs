//! macOS asks for the microphone itself. Pasting into other apps needs the
//! Accessibility switch, which only the user can turn on.
use super::{Access, Permission};
use crate::audio_capture;
use core_foundation::{
    base::TCFType,
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use objc2::{
    class, msg_send,
    rc::autoreleasepool,
    runtime::{AnyClass, AnyObject},
};
use std::ptr;
use tauri::AppHandle;

const MICROPHONE_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";
const TYPING_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
}
// SMAppService, macOS 13 and later. Looked up by name, so older systems still start.
#[link(name = "ServiceManagement", kind = "framework")]
extern "C" {}

pub(super) fn access(kind: Permission) -> Access {
    match kind {
        Permission::Microphone => match audio_capture::microphone_allowed() {
            Some(true) => Access::Ready,
            None => Access::Ask,
            Some(false) => Access::Blocked,
        },
        Permission::Typing if unsafe { AXIsProcessTrusted() } => Access::Ready,
        Permission::Typing => Access::Blocked,
    }
}

pub(super) fn request_access(kind: Permission) -> Access {
    match (kind, access(kind)) {
        (_, Access::Ready) => return Access::Ready,
        (Permission::Microphone, Access::Ask) => {
            audio_capture::request_microphone();
        }
        (Permission::Microphone, _) => {
            open(MICROPHONE_SETTINGS);
        }
        (Permission::Typing, _) => {
            // Adds YapYap to the list, so the user only has to turn it on.
            unsafe {
                let prompt = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
                let options = CFDictionary::from_CFType_pairs(&[(prompt, CFBoolean::true_value())]);
                AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef());
            }
            open(TYPING_SETTINGS);
        }
    }
    access(kind)
}

pub(super) fn open(address: &str) -> bool {
    std::process::Command::new("/usr/bin/open")
        .arg(address)
        .status()
        .is_ok_and(|status| status.success())
}

/// The app itself as a login item, shown by name in System Settings.
fn login_service() -> Option<*mut AnyObject> {
    let class = AnyClass::get(c"SMAppService")?;
    let service: *mut AnyObject = unsafe { msg_send![class, mainAppService] };
    (!service.is_null()).then_some(service)
}

pub(super) fn opens_at_login(_: &AppHandle) -> Option<bool> {
    const ENABLED: isize = 1;
    autoreleasepool(|_| {
        let status: isize = unsafe { msg_send![login_service()?, status] };
        Some(status == ENABLED)
    })
}

pub(super) fn set_open_at_login(_: &AppHandle, enabled: bool) -> Result<(), &'static str> {
    autoreleasepool(|_| {
        let service = login_service().ok_or("login_item_unavailable")?;
        let mut error: *mut AnyObject = ptr::null_mut();
        let changed: bool = unsafe {
            if enabled {
                msg_send![service, registerAndReturnError: &mut error]
            } else {
                msg_send![service, unregisterAndReturnError: &mut error]
            }
        };
        if changed {
            Ok(())
        } else {
            Err("login_item_failed")
        }
    })
}

/// The launch event says when macOS opened the app as a login item. It is only
/// readable while the app is starting.
pub(super) fn opened_at_login() -> bool {
    const PROPERTY_DATA: u32 = u32::from_be_bytes(*b"prdt");
    const LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");
    autoreleasepool(|_| unsafe {
        let manager: *mut AnyObject =
            msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        let event: *mut AnyObject = msg_send![manager, currentAppleEvent];
        if event.is_null() {
            return false;
        }
        let reason: *mut AnyObject = msg_send![event, paramDescriptorForKeyword: PROPERTY_DATA];
        if reason.is_null() {
            return false;
        }
        let code: u32 = msg_send![reason, enumCodeValue];
        code == LAUNCHED_AS_LOGIN_ITEM
    })
}
