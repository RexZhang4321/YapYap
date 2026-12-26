//! macOS asks for the microphone itself. Pasting into other apps needs a switch
//! in System Settings, which only the user can turn on.
use super::{Access, Permission, TypingSetting};
use crate::{audio_capture, platform::app_control_macos as app_control};
use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFType, TCFType},
    boolean::CFBoolean,
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
};
use objc2::{
    class, msg_send,
    rc::autoreleasepool,
    runtime::{AnyClass, AnyObject},
};
use std::{
    ptr,
    time::{Duration, Instant},
};
use tauri::AppHandle;

mod typing_guide;

const MICROPHONE_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";
const TYPING_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
}
// SMAppService, macOS 13 and later. Looked up by name, so older systems still start.
#[link(name = "ServiceManagement", kind = "framework")]
extern "C" {}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(options: u32, relative_to: u32) -> CFArrayRef;
}

pub(super) fn access(kind: Permission) -> Access {
    match kind {
        Permission::Microphone => match audio_capture::microphone_allowed() {
            Some(true) => Access::Ready,
            None => Access::Ask,
            Some(false) => Access::Blocked,
        },
        // Also when the user chose a few apps only: that's their decision, and
        // pasting anywhere else says so.
        Permission::Typing if app_control::allowed_somewhere() => Access::Ready,
        Permission::Typing => Access::Blocked,
    }
}

pub(super) fn typing_setting() -> Option<TypingSetting> {
    Some(if app_control::chosen_per_app() {
        TypingSetting::Override
    } else {
        TypingSetting::Accessibility
    })
}

pub(super) fn request_access(app: &AppHandle, kind: Permission) -> Access {
    match (kind, access(kind)) {
        (Permission::Microphone, Access::Ready) => {}
        (Permission::Microphone, Access::Ask) => {
            audio_capture::request_microphone();
        }
        (Permission::Microphone, _) => {
            open(MICROPHONE_SETTINGS);
        }
        // It may type, but not in the app they just talked to.
        (Permission::Typing, Access::Ready) => {
            open(TYPING_SETTINGS);
        }
        (Permission::Typing, _) => {
            // Never the question and the settings on top of each other.
            if app_control::chosen_per_app() {
                // Shows nothing. It makes YapYap one of the suggested apps.
                ask_about_typing();
            } else if voice_over() && system_asks_about_typing() {
                return access(kind);
            }
            open(TYPING_SETTINGS);
            typing_guide::show(app);
        }
    }
    access(kind)
}

fn ask_about_typing() {
    unsafe {
        let prompt = CFString::wrap_under_get_rule(kAXTrustedCheckOptionPrompt);
        let options = CFDictionary::from_CFType_pairs(&[(prompt, CFBoolean::true_value())]);
        AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef());
    }
}

/// Dragging is no help to someone who can't see where to.
fn voice_over() -> bool {
    autoreleasepool(|_| unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        msg_send![workspace, isVoiceOverEnabled]
    })
}

/// The system's own question puts YapYap in the list, so the user only has to
/// turn it on, and its button opens that page. macOS doesn't always ask again,
/// and never says so. Returns whether the question is on screen.
fn system_asks_about_typing() -> bool {
    const PATIENCE: Duration = Duration::from_millis(1200);
    ask_about_typing();
    let deadline = Instant::now() + PATIENCE;
    loop {
        if on_screen("universalAccessAuthWarn") {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether a process with this name shows a window. Reads no window titles.
fn on_screen(process: &str) -> bool {
    let list = unsafe { CGWindowListCopyWindowInfo(1, 0) }; // On-screen only.
    if list.is_null() {
        return false;
    }
    let windows = unsafe { CFArray::<CFType>::wrap_under_create_rule(list) };
    let owner = CFString::from_static_string("kCGWindowOwnerName");
    let found = windows.iter().any(|window| {
        window
            .downcast::<CFDictionary>()
            .and_then(|window| {
                let name = *window.find(owner.as_CFTypeRef())?;
                unsafe { CFType::wrap_under_get_rule(name) }.downcast::<CFString>()
            })
            .is_some_and(|name| name == process)
    });
    found
}

pub(super) fn open(address: &str) -> bool {
    std::process::Command::new("/usr/bin/open")
        .arg(address)
        .status()
        .is_ok_and(|status| status.success())
}

const ENABLED: isize = 1;
/// The user switched it off in System Settings, and only they can undo that.
const NEEDS_APPROVAL: isize = 2;

/// The app itself as a login item, shown by name in System Settings.
fn login_service() -> Option<*mut AnyObject> {
    let class = AnyClass::get(c"SMAppService")?;
    let service: *mut AnyObject = unsafe { msg_send![class, mainAppService] };
    (!service.is_null()).then_some(service)
}

pub(super) fn opens_at_login(_: &AppHandle) -> Option<bool> {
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
        let status: isize = unsafe { msg_send![service, status] };
        if enabled && status == NEEDS_APPROVAL {
            unsafe {
                let _: () = msg_send![class!(SMAppService), openSystemSettingsLoginItems];
            }
            return Ok(());
        }
        // Turning off what is off already is refused, and fine.
        if changed || (!enabled && status != ENABLED) {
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
