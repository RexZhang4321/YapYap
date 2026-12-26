//! A plain window of a Dock app never appears over another app in full screen,
//! whatever its flags say; a non-activating panel does. So the overlay's
//! WebView moves into a panel of our own, and Tauri's window stays hidden.
//! Everything here runs on the main thread, in AppKit's points and coordinates
//! (the origin is the bottom left of the primary screen).
use crate::platform::screen_macos::{screen_at, windows_of, Rect};
use objc2::{class, msg_send, runtime::AnyObject};
use std::{
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};
use tauri::WebviewWindow;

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

/// The frontmost app's top window.
fn front_window() -> Option<Rect> {
    let pid: i32 = unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let application: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if application.is_null() {
            return None;
        }
        msg_send![application, processIdentifier]
    };
    windows_of(pid).first().copied()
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
        let front = front_window();
        let screen = screen_at(front.map(|front| front.center()));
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
        let tiny = rect(0.0, 0.0, 500.0, 120.0);
        assert_eq!(frame_in(tiny, SIZE), tiny);
    }
}
