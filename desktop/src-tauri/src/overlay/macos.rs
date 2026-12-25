//! A plain window of a Dock app never appears over another app in full screen,
//! whatever its flags say; a non-activating panel does. So the overlay's
//! WebView moves into a panel of our own, and Tauri's window stays hidden.
//! Everything here runs on the main thread, in AppKit's points and coordinates
//! (the origin is the bottom left of the primary screen).
use core_foundation::{
    array::{CFArray, CFArrayRef},
    base::{CFType, TCFType},
    dictionary::CFDictionary,
    number::CFNumber,
    string::CFString,
};
use objc2::{
    class,
    encode::{Encode, Encoding},
    msg_send,
    runtime::AnyObject,
};
use std::{
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};
use tauri::WebviewWindow;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}
// Same layout as CGRect, which nests its origin and size.
unsafe impl Encode for Rect {
    const ENCODING: Encoding = Encoding::Struct(
        "CGRect",
        &[
            Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]),
            Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]),
        ],
    );
}
impl Rect {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
    fn top(&self) -> f64 {
        self.y + self.height
    }
}

const BORDERLESS_NONACTIVATING: usize = 1 << 7;
const BUFFERED: usize = 2;
/// Above ordinary windows and the Dock, below open menus.
const STATUS_LEVEL: isize = 25;
/// On every Space and over full-screen apps, still during Mission Control, and
/// never part of cycling through windows.
const EVERYWHERE: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
const NO_ANIMATION: isize = 2;
const FILL_PARENT: usize = (1 << 1) | (1 << 4);

/// Made once and kept until the app quits.
static PANEL: AtomicPtr<AnyObject> = AtomicPtr::new(ptr::null_mut());

unsafe fn new_panel(size: (f64, f64)) -> *mut AnyObject {
    let frame = Rect {
        width: size.0,
        height: size.1,
        ..Rect::default()
    };
    let panel: *mut AnyObject = msg_send![class!(NSPanel), alloc];
    let panel: *mut AnyObject = msg_send![panel, initWithContentRect: frame,
        styleMask: BORDERLESS_NONACTIVATING, backing: BUFFERED, defer: false];
    if panel.is_null() {
        return panel;
    }
    let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
    let _: () = msg_send![panel, setReleasedWhenClosed: false];
    let _: () = msg_send![panel, setBackgroundColor: clear];
    let _: () = msg_send![panel, setOpaque: false];
    let _: () = msg_send![panel, setHasShadow: false];
    let _: () = msg_send![panel, setIgnoresMouseEvents: true];
    let _: () = msg_send![panel, setAnimationBehavior: NO_ANIMATION];
    let _: () = msg_send![panel, setExcludedFromWindowsMenu: true];
    // Panels leave with their app by default. Dictation happens in other apps,
    // also after the user hid YapYap.
    let _: () = msg_send![panel, setHidesOnDeactivate: false];
    let _: () = msg_send![panel, setCanHide: false];
    let _: () = msg_send![panel, setLevel: STATUS_LEVEL];
    let _: () = msg_send![panel, setCollectionBehavior: EVERYWHERE];
    panel
}

/// Moves the overlay's WebView into the panel.
pub(super) fn prepare(window: &WebviewWindow, size: (f64, f64)) -> tauri::Result<()> {
    window.with_webview(move |webview| unsafe {
        if !PANEL.load(Ordering::Acquire).is_null() {
            return;
        }
        let panel = new_panel(size);
        if panel.is_null() {
            return;
        }
        let webview = webview.inner() as *mut AnyObject;
        let content: *mut AnyObject = msg_send![panel, contentView];
        let bounds: Rect = msg_send![content, bounds];
        let _: () = msg_send![content, addSubview: webview];
        let _: () = msg_send![webview, setFrame: bounds];
        let _: () = msg_send![webview, setAutoresizingMask: FILL_PARENT];
        PANEL.store(panel, Ordering::Release);
    })
}

fn panel() -> tauri::Result<*mut AnyObject> {
    let panel = PANEL.load(Ordering::Acquire);
    if panel.is_null() {
        Err(tauri::Error::WindowNotFound)
    } else {
        Ok(panel)
    }
}

/// The frontmost app's top window, in CoreGraphics' coordinates (the origin is
/// the top left of the primary screen). Reads geometry only, never titles.
fn front_window() -> Option<Rect> {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGWindowListCopyWindowInfo(options: u32, relative_to: u32) -> CFArrayRef;
    }
    fn value(dictionary: &CFDictionary, key: &str) -> Option<CFType> {
        let key = CFString::new(key);
        dictionary
            .find(key.as_CFTypeRef())
            .map(|value| unsafe { CFType::wrap_under_get_rule(*value) })
    }
    fn number(dictionary: &CFDictionary, key: &str) -> Option<f64> {
        value(dictionary, key)?.downcast::<CFNumber>()?.to_f64()
    }
    let pid: i32 = unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let application: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if application.is_null() {
            return None;
        }
        msg_send![application, processIdentifier]
    };
    let list = unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) }; // On-screen, exclude desktop.
    if list.is_null() {
        return None;
    }
    let windows = unsafe { CFArray::<CFType>::wrap_under_create_rule(list) };
    for item in windows.iter() {
        let Some(window) = item.downcast::<CFDictionary>() else {
            continue;
        };
        if number(&window, "kCGWindowOwnerPID") != Some(pid as f64)
            || number(&window, "kCGWindowLayer") != Some(0.0)
        {
            continue;
        }
        let bounds = value(&window, "kCGWindowBounds")?.downcast::<CFDictionary>()?;
        return Some(Rect {
            x: number(&bounds, "X")?,
            y: number(&bounds, "Y")?,
            width: number(&bounds, "Width")?,
            height: number(&bounds, "Height")?,
        });
    }
    None
}

/// Where the pill's window may stand: the area beside the Dock and menu bar,
/// or the whole screen when the front window is in full screen.
fn standing_area(screen: Rect, visible: Rect, front: Option<Rect>) -> Rect {
    let full_screen = front.is_some_and(|front| {
        (front.y - screen.y).abs() <= 1.0 && front.top() >= visible.top() - 1.0
    });
    if full_screen {
        screen
    } else {
        visible
    }
}

/// Bottom centre of the area, never larger than it.
fn frame_in(area: Rect, size: (f64, f64)) -> Rect {
    let (width, height) = (size.0.min(area.width), size.1.min(area.height));
    Rect {
        x: (area.x + (area.width - width) / 2.0).round(),
        y: area.y,
        width,
        height,
    }
}

/// Puts the panel on the screen the user is working on.
pub(super) fn place(_: &WebviewWindow, size: (f64, f64)) -> tauri::Result<()> {
    let panel = panel()?;
    unsafe {
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        let count: usize = msg_send![screens, count];
        if count == 0 {
            return Ok(());
        }
        let primary: *mut AnyObject = msg_send![screens, objectAtIndex: 0usize];
        let primary: Rect = msg_send![primary, frame];
        let front = front_window().map(|front| Rect {
            y: primary.height - front.top(),
            ..front
        });
        // Without a front window, the screen that has the keyboard focus.
        let mut screen: *mut AnyObject = msg_send![class!(NSScreen), mainScreen];
        if let Some(front) = front {
            let (x, y) = (front.x + front.width / 2.0, front.y + front.height / 2.0);
            for index in 0..count {
                let candidate: *mut AnyObject = msg_send![screens, objectAtIndex: index];
                let frame: Rect = msg_send![candidate, frame];
                if frame.contains(x, y) {
                    screen = candidate;
                    break;
                }
            }
        }
        if screen.is_null() {
            return Ok(());
        }
        let area = standing_area(
            msg_send![screen, frame],
            msg_send![screen, visibleFrame],
            front,
        );
        let _: () = msg_send![panel, setFrame: frame_in(area, size), display: false];
    }
    Ok(())
}

pub(super) fn show_passive(_: &WebviewWindow) -> tauri::Result<()> {
    let panel = panel()?;
    unsafe {
        let _: () = msg_send![panel, orderFrontRegardless];
    }
    Ok(())
}

pub(super) fn hide(_: &WebviewWindow) -> tauri::Result<()> {
    let panel = panel()?;
    unsafe {
        let _: () = msg_send![panel, orderOut: ptr::null_mut::<AnyObject>()];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f64, f64) = (560.0, 170.0);

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn panel_stands_on_the_dock_and_on_the_edge_in_full_screen() {
        let screen = rect(0.0, 0.0, 1512.0, 982.0);
        let above_dock = rect(0.0, 70.0, 1512.0, 879.0);
        let ordinary = Some(rect(100.0, 200.0, 800.0, 600.0));
        for front in [None, ordinary] {
            let area = standing_area(screen, above_dock, front);
            assert_eq!(frame_in(area, SIZE), rect(476.0, 70.0, 560.0, 170.0));
        }
        // Full-screen windows stop below the camera housing. Two can share the screen.
        for front in [
            rect(0.0, 0.0, 1512.0, 949.0),
            rect(0.0, 0.0, 1512.0, 982.0),
            rect(757.0, 0.0, 755.0, 949.0),
        ] {
            let area = standing_area(screen, above_dock, Some(front));
            assert_eq!(frame_in(area, SIZE), rect(476.0, 0.0, 560.0, 170.0));
        }
        // An ordinary window pushed partly below the screen isn't in full screen.
        let low = rect(0.0, -300.0, 1512.0, 900.0);
        assert_eq!(standing_area(screen, above_dock, Some(low)), above_dock);
    }

    #[test]
    fn panel_follows_other_screens_and_fits_small_ones() {
        // A display to the left and below, with the Dock on its left side.
        let screen = rect(-1920.0, -400.0, 1920.0, 1080.0);
        let beside_dock = rect(-1850.0, -400.0, 1850.0, 1055.0);
        let area = standing_area(screen, beside_dock, None);
        assert_eq!(frame_in(area, SIZE), rect(-1205.0, -400.0, 560.0, 170.0));
        assert!(screen.contains(-1920.0, -400.0) && !screen.contains(0.0, 0.0));
        let tiny = rect(0.0, 0.0, 500.0, 120.0);
        assert_eq!(frame_in(tiny, SIZE), tiny);
    }
}
