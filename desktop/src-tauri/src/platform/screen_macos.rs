//! Rectangles the way AppKit passes them, and where the windows of other apps
//! are. All in AppKit's coordinates: points, with the origin at the bottom left
//! of the primary screen.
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

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Point {
    pub x: f64,
    pub y: f64,
}
unsafe impl Encode for Point {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Size {
    pub width: f64,
    pub height: f64,
}
unsafe impl Encode for Size {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
// Same layout as CGRect, which nests its origin and size.
unsafe impl Encode for Rect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
}
impl Rect {
    pub fn contains(&self, point: Point) -> bool {
        (self.x..self.right()).contains(&point.x) && (self.y..self.top()).contains(&point.y)
    }
    pub fn holds(&self, other: &Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.top() <= self.top()
    }
    pub fn center(&self) -> Point {
        Point {
            x: self.x + self.width / 2.0,
            y: self.y + self.height / 2.0,
        }
    }
    pub fn top(&self) -> f64 {
        self.y + self.height
    }
    pub fn right(&self) -> f64 {
        self.x + self.width
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(options: u32, relative_to: u32) -> CFArrayRef;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> Rect;
}

/// The ordinary windows of an app that are on screen, front to back. Reads
/// their owner and geometry, never their titles.
pub(crate) fn windows_of(pid: i32) -> Vec<Rect> {
    fn value(dictionary: &CFDictionary, key: &str) -> Option<CFType> {
        let key = CFString::new(key);
        dictionary
            .find(key.as_CFTypeRef())
            .map(|value| unsafe { CFType::wrap_under_get_rule(*value) })
    }
    fn number(dictionary: &CFDictionary, key: &str) -> Option<f64> {
        value(dictionary, key)?.downcast::<CFNumber>()?.to_f64()
    }
    let list = unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) }; // On-screen, exclude desktop.
    if list.is_null() {
        return Vec::new();
    }
    let windows = unsafe { CFArray::<CFType>::wrap_under_create_rule(list) };
    // CoreGraphics counts down from the top left of the primary screen.
    let primary = unsafe { CGDisplayBounds(CGMainDisplayID()) };
    let frame = |item: &CFType| {
        let window = item.downcast::<CFDictionary>()?;
        if number(&window, "kCGWindowOwnerPID") != Some(pid as f64)
            || number(&window, "kCGWindowLayer") != Some(0.0)
        {
            return None;
        }
        let bounds = value(&window, "kCGWindowBounds")?.downcast::<CFDictionary>()?;
        let height = number(&bounds, "Height")?;
        Some(Rect {
            x: number(&bounds, "X")?,
            y: primary.height - number(&bounds, "Y")? - height,
            width: number(&bounds, "Width")?,
            height,
        })
    };
    windows.iter().filter_map(|item| frame(&item)).collect()
}

/// The screen with this point on it, else the one with the keyboard focus.
/// Null without any screen. Main thread only.
pub(crate) unsafe fn screen_at(point: Option<Point>) -> *mut AnyObject {
    if let Some(point) = point {
        let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
        let count: usize = msg_send![screens, count];
        for index in 0..count {
            let screen: *mut AnyObject = msg_send![screens, objectAtIndex: index];
            let frame: Rect = msg_send![screen, frame];
            if frame.contains(point) {
                return screen;
            }
        }
    }
    msg_send![class!(NSScreen), mainScreen]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_belongs_to_one_of_two_screens_side_by_side() {
        // The second display is to the left and lower.
        let left = Rect {
            x: -1920.0,
            y: -400.0,
            width: 1920.0,
            height: 1080.0,
        };
        let primary = Rect {
            x: 0.0,
            y: 0.0,
            width: 1512.0,
            height: 982.0,
        };
        let edge = Point { x: 0.0, y: 0.0 };
        assert!(primary.contains(edge) && !left.contains(edge));
        assert!(left.contains(Point {
            x: -1920.0,
            y: -400.0
        }));
        assert!(left.contains(left.center()) && !primary.contains(left.center()));
        assert!(primary.holds(&primary) && !primary.holds(&left));
    }
}
