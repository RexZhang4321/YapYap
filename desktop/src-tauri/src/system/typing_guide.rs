//! Helps people let YapYap type, right beside System Settings: a small card with
//! YapYap's icon to drag into the list there. From macOS 27.3 only the file window
//! behind its + button takes it, so for that the card lists the steps.
//!
//! AppKit draws the card. A WebView can't hand a file to another app, and this
//! one is on screen at once.
use crate::{
    menus::show_main_window,
    platform::{
        app_control_macos as app_control,
        screen_macos::{screen_at, windows_of, Point, Rect, Size},
    },
};
use core_foundation::{base::TCFType, string::CFString};
use objc2::{
    class, msg_send,
    rc::autoreleasepool,
    runtime::{AnyClass, AnyObject, AnyProtocol, Bool, ClassBuilder, Sel},
    sel,
};
use std::{
    cell::Cell,
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        OnceLock,
    },
    thread::sleep,
    time::{Duration, Instant},
};
use tauri::AppHandle;

const SETTINGS_APP: &str = "com.apple.systempreferences";
/// Its window is wider than most questions it asks.
const SETTINGS_WIDTH: f64 = 600.0;
/// The part of that window beside the list.
const SIDEBAR: f64 = 232.0;

/// The dev build's longer name needs more room.
const WIDTH: f64 = if cfg!(feature = "dev-build") {
    368.0
} else {
    336.0
};
const HEIGHT: f64 = 84.0;
const ICON: Rect = Rect {
    x: 16.0,
    y: 16.0,
    width: 52.0,
    height: 52.0,
};
const CLOSE: Rect = Rect {
    x: WIDTH - 36.0,
    y: 4.0,
    width: 32.0,
    height: 32.0,
};
const TEXT: f64 = 82.0;
const STEP: f64 = 23.0;
/// Between the card and the window it belongs to.
const GAP: f64 = 12.0;
/// A click may wobble this much without picking the icon up.
const WOBBLE: f64 = 3.0;

/// System Settings can take its time to start.
const PATIENCE: Duration = Duration::from_secs(20);
/// It has no window for a moment when it changes pages.
const BLINK: Duration = Duration::from_millis(1500);
const LONGEST: Duration = Duration::from_secs(600);
/// With the list in front of them for this long, they may have run into an
/// entry that is on and does nothing.
const STUCK: Duration = Duration::from_secs(15);
const STUCK_AFTER_DROP: Duration = Duration::from_secs(6);
const CELEBRATE: Duration = Duration::from_millis(1300);
/// How often the gesture is shown without being asked for.
const FLIGHTS: u32 = 3;
const FIRST_FLIGHT: Duration = Duration::from_millis(700);
const NEXT_FLIGHT: Duration = Duration::from_millis(3600);
const FLIGHT: Duration = Duration::from_millis(1200);
/// Parts of that time.
const PICKED_UP: f64 = 0.14;
const LET_GO: f64 = 0.85;

/// What the card says.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Say {
    Drag,
    /// macOS keeps the entry of a YapYap that was signed differently. It looks
    /// switched on, and only adding YapYap again helps.
    DragAgain,
    /// macOS 27.3 and later take no app dragged into the list itself, only into
    /// the file window that "Choose App…" in the menu of its + button opens.
    Steps,
    Allowed,
}

const STEPS: [&str; 4] = [
    "Click +, then Choose App…",
    concat!("Drag ", app_name!(), " into that window"),
    "Choose Override System Protections",
    "Click OK on each warning, then Allow",
];

impl Say {
    fn title(self) -> &'static str {
        match self {
            Say::Drag | Say::DragAgain => concat!("Drag ", app_name!(), " into the list"),
            Say::Steps => concat!("Add ", app_name!(), " to the list"),
            Say::Allowed => concat!(app_name!(), " can type now"),
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Say::Drag => "Already there? Turn it on.",
            Say::DragAgain => "Already on? Remove it with −, then drag it in again.",
            Say::Steps | Say::Allowed => "",
        }
    }
    fn height(self) -> f64 {
        match self {
            Say::Steps => HEIGHT + STEP * STEPS.len() as f64 + 12.0,
            _ => HEIGHT,
        }
    }
    fn aloud(self) -> String {
        match self {
            Say::Steps => format!("{}. {}.", self.title(), STEPS.join(". ")),
            _ => format!("{}. {}", self.title(), self.hint()),
        }
    }
}

/// Where the card is, seen from the window.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Below,
    Right,
    Left,
    /// No room around it. The card covers as little of the list as it can, and
    /// not the + and − buttons at its left.
    Over,
}

/// Beside the window and fully on screen. A drag is shortest from below. The
/// steps open more windows in the middle, so they go to the side, at the top.
fn place(window: Rect, area: Rect, say: Say) -> (Rect, Side) {
    let height = say.height();
    let card = |x: f64, y: f64| Rect {
        x: x.round(),
        y: y.round(),
        width: WIDTH,
        height,
    };
    let list = window.x + SIDEBAR + (window.width - SIDEBAR) / 2.0;
    let steps = say == Say::Steps;
    let beside = if steps {
        window.top() - height
    } else {
        window.center().y - height / 2.0
    }
    .min(area.top() - height)
    .max(area.y);
    let below = (list - WIDTH / 2.0).min(area.right() - WIDTH).max(area.x);
    let below = (card(below, window.y - GAP - height), Side::Below);
    let right = (card(window.right() + GAP, beside), Side::Right);
    let left = (card(window.x - GAP - WIDTH, beside), Side::Left);
    let places = if steps {
        [right, left, below]
    } else {
        [below, right, left]
    };
    places
        .into_iter()
        .find(|(card, _)| area.holds(card))
        .unwrap_or_else(|| {
            let x = window.right().min(area.right()) - WIDTH;
            let y = (window.y - GAP - height).max(area.y);
            (card(x, y), Side::Over)
        })
}

/// The middle of the list, where the icon belongs.
fn target(window: Rect) -> Point {
    Point {
        x: window.x + SIDEBAR + (window.width - SIDEBAR) * 0.45,
        y: window.y + window.height * 0.45,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Front {
    Settings,
    /// Without a Dock icon, such as the one that asks for the password.
    Helper,
    Other,
}

#[derive(Clone, Copy, Debug)]
struct Look {
    window: Option<Rect>,
    front: Front,
    allowed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Next {
    Hide,
    Show(Say, Rect),
    End,
}

/// Decides what to show, from one look at the screen to the next.
struct Guide {
    say: Say,
    opened: Instant,
    looked: Instant,
    window: Option<(Rect, Instant)>,
    visible: bool,
    /// How long the card has been on screen.
    shown: Duration,
    dropped: Option<Instant>,
}

impl Guide {
    fn new(now: Instant, steps: bool) -> Self {
        Self {
            say: if steps { Say::Steps } else { Say::Drag },
            opened: now,
            looked: now,
            window: None,
            visible: false,
            shown: Duration::ZERO,
            dropped: None,
        }
    }

    fn next(&mut self, now: Instant, look: Look) -> Next {
        if self.visible {
            self.shown += now - self.looked;
        }
        self.looked = now;
        let next = self.decide(now, look);
        self.visible = matches!(next, Next::Show(..));
        next
    }

    fn decide(&mut self, now: Instant, look: Look) -> Next {
        if now - self.opened > LONGEST {
            return Next::End;
        }
        let Some(window) = look.window else {
            // Closing the window means they're done with it.
            let patience = match self.window {
                Some((_, seen)) => now - seen <= BLINK,
                None => now - self.opened <= PATIENCE,
            };
            return if patience { Next::Hide } else { Next::End };
        };
        // It moves a little while it opens.
        let before = self.window.replace((window, now));
        let still = before.is_some_and(|(before, _)| before == window);
        let here = match look.front {
            Front::Settings => self.visible || still,
            Front::Helper => self.visible,
            Front::Other => false,
        };
        if look.allowed {
            // Nothing to say to someone who went on to something else.
            return match look.front {
                Front::Other => Next::End,
                _ if here => Next::Show(Say::Allowed, window),
                _ => Next::Hide,
            };
        }
        if !here {
            return Next::Hide;
        }
        let stuck = self.shown >= STUCK
            || self
                .dropped
                .is_some_and(|dropped| now - dropped >= STUCK_AFTER_DROP);
        if self.say == Say::Drag && stuck {
            self.say = Say::DragAgain;
        }
        Next::Show(self.say, window)
    }
}

/// Whether to show the gesture again, by letting a copy of the icon fly.
fn flies(shown: Duration, flights: u32) -> bool {
    flights < FLIGHTS && shown >= FIRST_FLIGHT + NEXT_FLIGHT * flights
}

/// Counts the guides. A newer one, or the close button, ends the one before.
static ROUND: AtomicU64 = AtomicU64::new(0);
/// The user holds the icon. Nothing may move or close until they let go.
static DRAGGING: AtomicBool = AtomicBool::new(false);
static DRAGGED: AtomicBool = AtomicBool::new(false);
static DROPPED: AtomicBool = AtomicBool::new(false);
/// They clicked the icon instead of dragging it.
static CLICKED: AtomicBool = AtomicBool::new(false);

/// Follows System Settings until YapYap may type or the user has had enough.
pub(super) fn show(app: &AppHandle) {
    let round = ROUND.fetch_add(1, Ordering::AcqRel) + 1;
    for flag in [&DRAGGING, &DRAGGED, &DROPPED, &CLICKED] {
        flag.store(false, Ordering::Release);
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let allowed = follow(&app, round);
        let main = app.clone();
        let _ = app.run_on_main_thread(move || {
            if ROUND.load(Ordering::Acquire) != round {
                return;
            }
            autoreleasepool(|_| unsafe { close() });
            if allowed {
                let _ = show_main_window(&main);
            }
        });
    });
}

/// Returns whether to go back to YapYap, because it may type now.
fn follow(app: &AppHandle, round: u64) -> bool {
    const REST: Duration = Duration::from_millis(100);
    const FRAME: Duration = Duration::from_millis(16);
    const CHECK: Duration = Duration::from_millis(300);
    let mut guide = Guide::new(Instant::now(), app_control::chosen_per_app());
    let mut drawn = Next::Hide;
    let mut moved: Option<Instant> = None;
    let mut allowed = false;
    let mut checked: Option<Instant> = None;
    let mut flights = 0;
    let mut airborne: Option<Instant> = None;
    loop {
        let still = moved.is_none_or(|moved| moved.elapsed() > FIRST_FLIGHT);
        // Often enough to stay with a window that is being moved.
        sleep(if still { REST } else { FRAME });
        if ROUND.load(Ordering::Acquire) != round {
            return false;
        }
        if DRAGGING.load(Ordering::Acquire) {
            continue;
        }
        let now = Instant::now();
        if DROPPED.swap(false, Ordering::AcqRel) {
            guide.dropped = Some(now);
        }
        if checked.is_none_or(|checked| now - checked >= CHECK) {
            allowed = app_control::allowed_somewhere();
            checked = Some(now);
        }
        let next = guide.next(now, autoreleasepool(|_| look(allowed)));
        if next == Next::End {
            return false;
        }
        if next != drawn {
            if matches!((drawn, next), (Next::Show(_, a), Next::Show(_, b)) if a != b) {
                moved = Some(now);
            }
            drawn = next;
            airborne = None;
            on_main(app, round, move || unsafe {
                land();
                match next {
                    Next::Show(say, window) => draw_card(say, window),
                    _ => hide(),
                }
            });
        }
        if let Next::Show(Say::Allowed, _) = next {
            sleep(CELEBRATE);
            return true;
        }
        if airborne.is_some_and(|start| now - start > FLIGHT) {
            airborne = None;
            on_main(app, round, || unsafe { land() });
        }
        if let Next::Show(Say::Drag | Say::DragAgain, window) = next {
            let asked = CLICKED.swap(false, Ordering::AcqRel);
            let by_itself = !DRAGGED.load(Ordering::Acquire) && flies(guide.shown, flights);
            if airborne.is_none() && still && (asked || by_itself) {
                flights += u32::from(by_itself);
                airborne = Some(now);
                on_main(app, round, move || unsafe { fly(target(window)) });
            }
        }
    }
}

/// Unless the guide ended by the time the main thread gets to it.
fn on_main(app: &AppHandle, round: u64, work: impl FnOnce() + Send + 'static) {
    let _ = app.run_on_main_thread(move || {
        if ROUND.load(Ordering::Acquire) == round {
            autoreleasepool(|_| work());
        }
    });
}

fn look(allowed: bool) -> Look {
    let nothing = Look {
        window: None,
        front: Front::Other,
        allowed,
    };
    unsafe {
        let identifier = CFString::from_static_string(SETTINGS_APP);
        let running: *mut AnyObject = msg_send![class!(NSRunningApplication),
            runningApplicationsWithBundleIdentifier: identifier.as_CFTypeRef() as *mut AnyObject];
        let settings: *mut AnyObject = msg_send![running, firstObject];
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let front: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if settings.is_null() || front.is_null() {
            return nothing;
        }
        let pid: i32 = msg_send![settings, processIdentifier];
        let front_pid: i32 = msg_send![front, processIdentifier];
        const REGULAR: isize = 0;
        let policy: isize = msg_send![front, activationPolicy];
        Look {
            // Whatever it asks lies in front of the window itself.
            window: windows_of(pid)
                .into_iter()
                .rfind(|window| window.width >= SETTINGS_WIDTH),
            front: if front_pid == pid {
                Front::Settings
            } else if policy == REGULAR {
                Front::Other
            } else {
                Front::Helper
            },
            allowed,
        }
    }
}

// The card. From here on, everything runs on the main thread.

const NONACTIVATING: usize = 1 << 7;
const BUFFERED: usize = 2;
/// Above ordinary windows, below menus and the questions macOS asks.
const FLOATING: isize = 3;
/// On the Space the user is on, also beside a full-screen app, and never part
/// of cycling through windows.
const COMPANION: usize = (1 << 1) | (1 << 6) | (1 << 8);

/// AppKit animates no window of an app in the background, so the card fades by
/// itself.
const NO_ANIMATION: isize = 2;
const FADE_IN: f64 = 0.16;
const FADE_OUT: f64 = 0.12;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Nothing,
    Icon,
    Close,
}

thread_local! {
    static CARD: Cell<*mut AnyObject> = const { Cell::new(ptr::null_mut()) };
    static GHOST: Cell<*mut AnyObject> = const { Cell::new(ptr::null_mut()) };
    static CONTENT: Cell<(Say, Side)> = const { Cell::new((Say::Drag, Side::Below)) };
    /// What the pointer is over.
    static HOVER: Cell<Part> = const { Cell::new(Part::Nothing) };
    /// Where the button went down.
    static PRESSED: Cell<(Part, Point)> =
        const { Cell::new((Part::Nothing, Point { x: 0.0, y: 0.0 })) };
}

/// A borderless panel that never takes the keyboard from System Settings.
unsafe fn new_panel(frame: Rect) -> *mut AnyObject {
    let panel: *mut AnyObject = msg_send![class!(NSPanel), alloc];
    let panel: *mut AnyObject = msg_send![panel, initWithContentRect: frame,
        styleMask: NONACTIVATING, backing: BUFFERED, defer: false];
    if panel.is_null() {
        return panel;
    }
    let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
    let _: () = msg_send![panel, setReleasedWhenClosed: true];
    let _: () = msg_send![panel, setBackgroundColor: clear];
    let _: () = msg_send![panel, setOpaque: false];
    let _: () = msg_send![panel, setHidesOnDeactivate: false];
    let _: () = msg_send![panel, setExcludedFromWindowsMenu: true];
    let _: () = msg_send![panel, setLevel: FLOATING];
    let _: () = msg_send![panel, setCollectionBehavior: COMPANION];
    let _: () = msg_send![panel, setAnimationBehavior: NO_ANIMATION];
    panel
}

unsafe fn draw_card(say: Say, window: Rect) {
    let screen = screen_at(Some(window.center()));
    if screen.is_null() {
        return;
    }
    let (frame, side) = place(window, msg_send![screen, visibleFrame], say);
    CONTENT.set((say, side));
    let mut panel = CARD.get();
    if panel.is_null() {
        panel = new_card(frame);
        if panel.is_null() {
            return;
        }
        CARD.set(panel);
    }
    let _: () = msg_send![panel, setFrame: frame, display: false];
    let view: *mut AnyObject = msg_send![panel, contentView];
    let aloud = CFString::new(&say.aloud());
    let _: () = msg_send![view,
        setAccessibilityLabel: aloud.as_CFTypeRef() as *mut AnyObject];
    let _: () = msg_send![view, setNeedsDisplay: true];
    let _: () = msg_send![view, displayIfNeeded];
    let _: () = msg_send![panel, invalidateShadow];
    stay(panel);
    let visible: bool = msg_send![panel, isVisible];
    if !visible {
        let _: () = msg_send![panel, setAlphaValue: 0.0f64];
        let _: () = msg_send![panel, orderFrontRegardless];
    }
    fade(panel, 1.0, FADE_IN);
}

unsafe fn fade(panel: *mut AnyObject, alpha: f64, seconds: f64) {
    let _: () = msg_send![class!(NSAnimationContext), beginGrouping];
    let context: *mut AnyObject = msg_send![class!(NSAnimationContext), currentContext];
    let _: () = msg_send![context, setDuration: seconds];
    let animator: *mut AnyObject = msg_send![panel, animator];
    let _: () = msg_send![animator, setAlphaValue: alpha];
    let _: () = msg_send![class!(NSAnimationContext), endGrouping];
}

/// Fades the card away. Then `gone` takes the panel off the screen.
unsafe fn leave(panel: *mut AnyObject, gone: Sel) {
    stay(panel);
    fade(panel, 0.0, FADE_OUT);
    let _: () = msg_send![panel, performSelector: gone,
        withObject: ptr::null_mut::<AnyObject>(), afterDelay: FADE_OUT];
}

/// Takes back an earlier `leave`.
unsafe fn stay(panel: *mut AnyObject) {
    let _: () = msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: panel];
}

unsafe fn new_card(frame: Rect) -> *mut AnyObject {
    let Some(class) = card_class() else {
        return ptr::null_mut();
    };
    let panel = new_panel(frame);
    if panel.is_null() {
        return panel;
    }
    let bounds = Rect {
        width: frame.width,
        height: frame.height,
        ..Rect::default()
    };
    let view: *mut AnyObject = msg_send![class, alloc];
    let view: *mut AnyObject = msg_send![view, initWithFrame: bounds];
    let _: () = msg_send![panel, setHasShadow: true];
    let _: () = msg_send![panel, setAcceptsMouseMovedEvents: true];
    let _: () = msg_send![panel, setContentView: view];
    // Entered, exited and moved, also while another app is active.
    const WATCH: usize = 0x01 | 0x02 | 0x80 | 0x200;
    let area: *mut AnyObject = msg_send![class!(NSTrackingArea), alloc];
    let area: *mut AnyObject = msg_send![area, initWithRect: bounds, options: WATCH,
        owner: view, userInfo: ptr::null_mut::<AnyObject>()];
    let _: () = msg_send![view, addTrackingArea: area];
    let _: () = msg_send![area, release];
    let role = CFString::from_static_string("AXGroup");
    let _: () = msg_send![view, setAccessibilityElement: true];
    let _: () = msg_send![view, setAccessibilityRole: role.as_CFTypeRef() as *mut AnyObject];
    let _: () = msg_send![view, release];
    panel
}

unsafe fn hide() {
    let panel = CARD.get();
    if !panel.is_null() {
        leave(panel, sel!(orderOut:));
    }
}

unsafe fn close() {
    land();
    HOVER.set(Part::Nothing);
    let panel = CARD.replace(ptr::null_mut());
    if !panel.is_null() {
        let _: () = msg_send![panel, setIgnoresMouseEvents: true];
        leave(panel, sel!(close));
    }
}

/// The close button.
unsafe fn dismiss() {
    ROUND.fetch_add(1, Ordering::AcqRel);
    close();
}

/// AppKit's view that draws the card and hands out the icon.
fn card_class() -> Option<&'static AnyClass> {
    static CLASS: OnceLock<Option<&'static AnyClass>> = OnceLock::new();
    type This = *mut AnyObject;
    type Event = *mut AnyObject;
    *CLASS.get_or_init(|| {
        let mut class = ClassBuilder::new(c"YapYapTypingGuide", class!(NSView))?;
        if let Some(source) = AnyProtocol::get(c"NSDraggingSource") {
            class.add_protocol(source);
        }
        unsafe {
            class.add_method(
                sel!(isFlipped),
                always as extern "C-unwind" fn(This, Sel) -> Bool,
            );
            class.add_method(
                sel!(acceptsFirstMouse:),
                always_for as extern "C-unwind" fn(This, Sel, Event) -> Bool,
            );
            class.add_method(
                sel!(ignoreModifierKeysForDraggingSession:),
                always_for as extern "C-unwind" fn(This, Sel, Event) -> Bool,
            );
            class.add_method(
                sel!(drawRect:),
                draw as extern "C-unwind" fn(This, Sel, Rect),
            );
            for (name, method) in [
                (
                    sel!(mouseMoved:),
                    pointer_moved as extern "C-unwind" fn(This, Sel, Event),
                ),
                (sel!(mouseEntered:), pointer_moved),
                (sel!(mouseExited:), pointer_left),
                (sel!(mouseDown:), pressed),
                (sel!(mouseDragged:), dragged),
                (sel!(mouseUp:), released),
            ] {
                class.add_method(name, method);
            }
            class.add_method(
                sel!(draggingSession:sourceOperationMaskForDraggingContext:),
                operations as extern "C-unwind" fn(This, Sel, *mut AnyObject, isize) -> usize,
            );
            class.add_method(
                sel!(draggingSession:willBeginAtPoint:),
                picked_up as extern "C-unwind" fn(This, Sel, *mut AnyObject, Point),
            );
            class.add_method(
                sel!(draggingSession:endedAtPoint:operation:),
                let_go as extern "C-unwind" fn(This, Sel, *mut AnyObject, Point, usize),
            );
        }
        Some(class.register())
    })
}

extern "C-unwind" fn always(_: *mut AnyObject, _: Sel) -> Bool {
    Bool::YES
}
/// The first click counts too, although another app is active.
extern "C-unwind" fn always_for(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> Bool {
    Bool::YES
}

unsafe fn point_of(view: *mut AnyObject, event: *mut AnyObject) -> Point {
    let point: Point = msg_send![event, locationInWindow];
    msg_send![view, convertPoint: point, fromView: ptr::null_mut::<AnyObject>()]
}
fn part_at(point: Point) -> Part {
    match CONTENT.get().0 {
        Say::Allowed => Part::Nothing,
        _ if CLOSE.contains(point) => Part::Close,
        _ if ICON.contains(point) => Part::Icon,
        _ => Part::Nothing,
    }
}
unsafe fn hover(view: *mut AnyObject, part: Part) {
    if HOVER.replace(part) != part {
        let _: () = msg_send![view, setNeedsDisplay: true];
    }
}
extern "C-unwind" fn pointer_moved(view: *mut AnyObject, _: Sel, event: *mut AnyObject) {
    unsafe { hover(view, part_at(point_of(view, event))) }
}
extern "C-unwind" fn pointer_left(view: *mut AnyObject, _: Sel, _: *mut AnyObject) {
    unsafe { hover(view, Part::Nothing) }
}
extern "C-unwind" fn pressed(view: *mut AnyObject, _: Sel, event: *mut AnyObject) {
    let point = unsafe { point_of(view, event) };
    PRESSED.set((part_at(point), point));
}
extern "C-unwind" fn released(view: *mut AnyObject, _: Sel, event: *mut AnyObject) {
    let (part, _) = PRESSED.replace((Part::Nothing, Point::default()));
    if part != part_at(unsafe { point_of(view, event) }) {
        return;
    }
    match part {
        Part::Close => unsafe { dismiss() },
        Part::Icon => CLICKED.store(true, Ordering::Release),
        Part::Nothing => {}
    }
}

/// Picks up the icon: YapYap itself as a file, the way the Finder drags it.
extern "C-unwind" fn dragged(view: *mut AnyObject, _: Sel, event: *mut AnyObject) {
    let (part, start) = PRESSED.get();
    let point = unsafe { point_of(view, event) };
    let distance = (point.x - start.x).hypot(point.y - start.y);
    if part != Part::Icon || distance < WOBBLE {
        return;
    }
    PRESSED.set((Part::Nothing, point));
    unsafe {
        let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
        let address: *mut AnyObject = msg_send![bundle, bundleURL];
        let item: *mut AnyObject = msg_send![class!(NSDraggingItem), alloc];
        let item: *mut AnyObject = msg_send![item, initWithPasteboardWriter: address];
        let _: () = msg_send![item, setDraggingFrame: ICON, contents: icon()];
        let items: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: item];
        let _: () = msg_send![item, release];
        let session: *mut AnyObject = msg_send![view, beginDraggingSessionWithItems: items,
            event: event, source: view];
        // Sliding back, it would fade out in its place before it is drawn there again.
        let _: () = msg_send![session, setAnimatesToStartingPositionsOnCancelOrFail: false];
    }
}
extern "C-unwind" fn operations(_: *mut AnyObject, _: Sel, _: *mut AnyObject, _: isize) -> usize {
    1 | 2 | 4 // Copy, link or generic: whatever the list prefers, but never move.
}
extern "C-unwind" fn picked_up(view: *mut AnyObject, _: Sel, _: *mut AnyObject, _: Point) {
    DRAGGING.store(true, Ordering::Release);
    DRAGGED.store(true, Ordering::Release);
    unsafe {
        land();
        // A card over the list lets the icon through. Anywhere else, letting go
        // too early must not leave a copy of YapYap on the desktop behind it.
        let over = CONTENT.get().1 == Side::Over;
        let panel: *mut AnyObject = msg_send![view, window];
        let _: () = msg_send![panel, setIgnoresMouseEvents: over];
        let _: () = msg_send![view, setNeedsDisplay: true];
    }
}
extern "C-unwind" fn let_go(
    view: *mut AnyObject,
    _: Sel,
    _: *mut AnyObject,
    _: Point,
    operation: usize,
) {
    if operation != 0 {
        DROPPED.store(true, Ordering::Release);
    }
    DRAGGING.store(false, Ordering::Release);
    unsafe {
        let panel: *mut AnyObject = msg_send![view, window];
        let _: () = msg_send![panel, setIgnoresMouseEvents: false];
        HOVER.set(Part::Nothing);
        let _: () = msg_send![view, setNeedsDisplay: true];
    }
}

/// YapYap's icon as the Finder shows it. The caller doesn't own it.
unsafe fn icon() -> *mut AnyObject {
    let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
    let path: *mut AnyObject = msg_send![bundle, bundlePath];
    let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
    msg_send![workspace, iconForFile: path]
}

type Ink = (f64, f64, f64, f64);
const fn ink(hex: u32) -> Ink {
    const fn part(hex: u32, shift: u32) -> f64 {
        ((hex >> shift) & 0xff) as f64 / 255.0
    }
    (part(hex, 16), part(hex, 8), part(hex, 0), 1.0)
}
/// The pill's colours, on light and dark desktops alike.
const NIGHT: Ink = ink(0x11242a);
const WHITE: Ink = ink(0xf1f8f8);
const QUIET: Ink = ink(0xa9bdc1);
const LIT: Ink = ink(0x35d3cf);
const EDGE: Ink = (1.0, 1.0, 1.0, 0.13);

unsafe fn color((red, green, blue, alpha): Ink) -> *mut AnyObject {
    msg_send![class!(NSColor), colorWithSRGBRed: red, green: green, blue: blue, alpha: alpha]
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    static NSFontAttributeName: *mut AnyObject;
    static NSForegroundColorAttributeName: *mut AnyObject;
    static NSParagraphStyleAttributeName: *mut AnyObject;
}

#[derive(Clone, Copy)]
struct Type {
    size: f64,
    weight: f64,
    line: f64,
    ink: Ink,
}
const SEMIBOLD: f64 = 0.3;
const TITLE: Type = Type {
    size: 15.0,
    weight: SEMIBOLD,
    line: 20.0,
    ink: WHITE,
};
const HINT: Type = Type {
    size: 13.0,
    weight: 0.0,
    line: 18.0,
    ink: QUIET,
};
const STEP_TEXT: Type = Type {
    line: STEP,
    ink: WHITE,
    ..HINT
};
const NUMBER: Type = Type {
    weight: SEMIBOLD,
    line: STEP,
    ink: LIT,
    ..HINT
};

unsafe fn attributes(style: Type) -> *mut AnyObject {
    let paragraph: *mut AnyObject = msg_send![class!(NSMutableParagraphStyle), new];
    let paragraph: *mut AnyObject = msg_send![paragraph, autorelease];
    let _: () = msg_send![paragraph, setMinimumLineHeight: style.line];
    let _: () = msg_send![paragraph, setMaximumLineHeight: style.line];
    let font: *mut AnyObject =
        msg_send![class!(NSFont), systemFontOfSize: style.size, weight: style.weight];
    let all: *mut AnyObject = msg_send![class!(NSMutableDictionary), dictionary];
    for (value, name) in [
        (font, NSFontAttributeName),
        (color(style.ink), NSForegroundColorAttributeName),
        (paragraph, NSParagraphStyleAttributeName),
    ] {
        let _: () = msg_send![all, setObject: value, forKey: name];
    }
    all
}
unsafe fn write(text: &str, frame: Rect, style: Type) {
    let text = CFString::new(text);
    let _: () = msg_send![text.as_CFTypeRef() as *mut AnyObject,
        drawInRect: frame, withAttributes: attributes(style)];
}
/// The space these words take when their lines may be this wide.
unsafe fn measure(text: &str, width: f64, style: Type) -> Size {
    const WHOLE_LINES: isize = 1;
    let text = CFString::new(text);
    let used: Rect = msg_send![text.as_CFTypeRef() as *mut AnyObject,
        boundingRectWithSize: Size { width, height: 1000.0 },
        options: WHOLE_LINES,
        attributes: attributes(style),
        context: ptr::null_mut::<AnyObject>()];
    Size {
        width: used.width.ceil(),
        height: used.height.ceil(),
    }
}

/// A line through these points, in the round style of the pill's tick.
unsafe fn stroke(points: &[(f64, f64)], at: Point, width: f64, ink: Ink) {
    const ROUND_ENDS: usize = 1;
    let path: *mut AnyObject = msg_send![class!(NSBezierPath), bezierPath];
    for (index, (x, y)) in points.iter().enumerate() {
        let point = Point {
            x: at.x + x,
            y: at.y + y,
        };
        let _: () = if index == 0 {
            msg_send![path, moveToPoint: point]
        } else {
            msg_send![path, lineToPoint: point]
        };
    }
    let _: () = msg_send![path, setLineWidth: width];
    let _: () = msg_send![path, setLineCapStyle: ROUND_ENDS];
    let _: () = msg_send![path, setLineJoinStyle: ROUND_ENDS];
    let _: () = msg_send![color(ink), setStroke];
    let _: () = msg_send![path, stroke];
}

unsafe fn rounded(frame: Rect, radius: f64) -> *mut AnyObject {
    msg_send![class!(NSBezierPath),
        bezierPathWithRoundedRect: frame, xRadius: radius, yRadius: radius]
}

extern "C-unwind" fn draw(view: *mut AnyObject, _: Sel, _: Rect) {
    unsafe {
        let bounds: Rect = msg_send![view, bounds];
        let (say, side) = CONTENT.get();
        let border = Rect {
            x: 0.5,
            y: 0.5,
            width: bounds.width - 1.0,
            height: bounds.height - 1.0,
        };
        let _: () = msg_send![color(NIGHT), setFill];
        let _: () = msg_send![rounded(bounds, 22.0), fill];
        let _: () = msg_send![color(EDGE), setStroke];
        let _: () = msg_send![rounded(border, 21.5), stroke];
        if say == Say::Allowed {
            let tick = [(-10.5, 1.2), (-3.6, 8.1), (10.5, -6.6)];
            stroke(&tick, ICON.center(), 3.0, LIT);
        } else {
            draw_icon();
            let cross = if HOVER.get() == Part::Close {
                WHITE
            } else {
                QUIET
            };
            for line in [[(-3.5, -3.5), (3.5, 3.5)], [(3.5, -3.5), (-3.5, 3.5)]] {
                stroke(&line, CLOSE.center(), 1.6, cross);
            }
        }
        draw_words(say, side);
        if say == Say::Steps {
            draw_steps();
        }
    }
}

unsafe fn draw_words(say: Say, side: Side) {
    let wide = WIDTH - TEXT - 18.0;
    let hint = if say.hint().is_empty() {
        0.0
    } else {
        2.0 + measure(say.hint(), wide, HINT).height
    };
    let top = ((HEIGHT - TITLE.line - hint) / 2.0).round();
    let mut x = TEXT;
    // Towards the list, where one gesture does it all.
    let arrow = match (say, side) {
        (Say::Steps | Say::Allowed, _) => None,
        (_, Side::Below | Side::Over) => Some([(-4.5, -0.5), (0.0, -5.0), (4.5, -0.5)]),
        (_, Side::Right) => Some([(-0.5, -4.5), (-5.0, 0.0), (-0.5, 4.5)]),
        (_, Side::Left) => Some([(0.5, -4.5), (5.0, 0.0), (0.5, 4.5)]),
    };
    if let Some(head) = arrow {
        let at = Point {
            x: x + 5.5,
            y: top + TITLE.line / 2.0,
        };
        let tip = head[1];
        stroke(&head, at, 2.0, LIT);
        stroke(&[tip, (-tip.0, -tip.1)], at, 2.0, LIT);
        x += 17.0;
    }
    let title = Rect {
        x,
        y: top,
        width: CLOSE.x - x,
        height: TITLE.line,
    };
    write(say.title(), title, TITLE);
    let below = Rect {
        x: TEXT,
        y: title.top() + 2.0,
        width: wide,
        height: hint,
    };
    write(say.hint(), below, HINT);
}

unsafe fn draw_steps() {
    for (index, step) in STEPS.iter().enumerate() {
        let line = |x: f64, width: f64| Rect {
            x,
            y: HEIGHT - 3.0 + STEP * index as f64,
            width,
            height: STEP,
        };
        let number = (index + 1).to_string();
        let width = measure(&number, ICON.width, NUMBER).width;
        write(&number, line(ICON.center().x - width / 2.0, width), NUMBER);
        write(step, line(TEXT, WIDTH - TEXT - 10.0), STEP_TEXT);
    }
}

/// The icon, or its empty place while the user holds it.
unsafe fn draw_icon() {
    if DRAGGING.load(Ordering::Acquire) {
        let place = Rect {
            x: ICON.x + 4.0,
            y: ICON.y + 4.0,
            width: ICON.width - 8.0,
            height: ICON.height - 8.0,
        };
        let outline = rounded(place, 11.0);
        let dashes = [4.0f64, 4.0];
        let _: () = msg_send![outline,
            setLineDash: dashes.as_ptr(), count: dashes.len() as isize, phase: 0.0f64];
        let _: () = msg_send![outline, setLineWidth: 1.5f64];
        let _: () = msg_send![color((LIT.0, LIT.1, LIT.2, 0.6)), setStroke];
        let _: () = msg_send![outline, stroke];
        return;
    }
    let lift = if HOVER.get() == Part::Icon { 2.0 } else { 0.0 };
    let frame = Rect {
        x: ICON.x - lift,
        y: ICON.y - lift,
        width: ICON.width + 2.0 * lift,
        height: ICON.height + 2.0 * lift,
    };
    const OVER: usize = 2;
    let _: () = msg_send![icon(), drawInRect: frame, fromRect: Rect::default(),
        operation: OVER, fraction: 1.0f64, respectFlipped: true,
        hints: ptr::null_mut::<AnyObject>()];
}

/// Shows the gesture: a copy of the icon goes from the card into the list, with
/// a pointer holding it. Clicks go through it.
unsafe fn fly(to: Point) {
    let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
    let still: bool = msg_send![workspace, accessibilityDisplayShouldReduceMotion];
    let card = CARD.get();
    if still || card.is_null() || !GHOST.get().is_null() {
        return;
    }
    let card: Rect = msg_send![card, frame];
    let from = Point {
        x: card.x + ICON.center().x,
        y: card.top() - ICON.center().y,
    };
    const ROOM: f64 = 60.0;
    let frame = Rect {
        x: from.x.min(to.x) - ROOM,
        y: from.y.min(to.y) - ROOM,
        width: (from.x - to.x).abs() + 2.0 * ROOM,
        height: (from.y - to.y).abs() + 2.0 * ROOM,
    };
    let panel = new_panel(frame);
    if panel.is_null() {
        return;
    }
    GHOST.set(panel);
    let _: () = msg_send![panel, setIgnoresMouseEvents: true];
    let _: () = msg_send![panel, setHasShadow: false];
    let _: () = msg_send![panel, setLevel: FLOATING + 1];
    let view: *mut AnyObject = msg_send![panel, contentView];
    let _: () = msg_send![view, setWantsLayer: true];
    let root: *mut AnyObject = msg_send![view, layer];
    let scale: f64 = msg_send![panel, backingScaleFactor];
    let inside = |point: Point| Point {
        x: point.x - frame.x,
        y: point.y - frame.y,
    };

    let picture = |image: *mut AnyObject, frame: Rect| {
        let layer: *mut AnyObject = msg_send![class!(CALayer), layer];
        let contents: *mut AnyObject = msg_send![image, layerContentsForContentsScale: scale];
        let _: () = msg_send![layer, setFrame: frame];
        let _: () = msg_send![layer, setContentsScale: scale];
        let _: () = msg_send![layer, setContents: contents];
        layer
    };
    let ghost = picture(
        icon(),
        Rect {
            width: ICON.width,
            height: ICON.height,
            ..Rect::default()
        },
    );
    let _: () = msg_send![ghost, setOpacity: 0.0f32];
    let _: () = msg_send![root, addSublayer: ghost];
    let cursor: *mut AnyObject = msg_send![class!(NSCursor), arrowCursor];
    let cursor: *mut AnyObject = msg_send![cursor, image];
    if !cursor.is_null() {
        let size: Size = msg_send![cursor, size];
        let place = Rect {
            x: ICON.width * 0.55,
            y: ICON.height * 0.42 - size.height,
            width: size.width,
            height: size.height,
        };
        let _: () = msg_send![ghost, addSublayer: picture(cursor, place)];
    }

    // A slight arc, as a hand would do it.
    let bend = Point {
        x: from.x * 0.72 + to.x * 0.28,
        y: from.y * 0.42 + to.y * 0.58,
    };
    let places: *mut AnyObject = msg_send![class!(NSMutableArray), array];
    for point in [from, bend, to].map(inside) {
        let value: *mut AnyObject = msg_send![class!(NSValue), valueWithPoint: point];
        let _: () = msg_send![places, addObject: value];
    }
    let path = keyframes("position", places, None);
    let cubic = CFString::from_static_string("cubic");
    let ease = CFString::from_static_string("easeInEaseOut");
    let ease: *mut AnyObject = msg_send![class!(CAMediaTimingFunction),
        functionWithName: ease.as_CFTypeRef() as *mut AnyObject];
    let both = CFString::from_static_string("both");
    let _: () = msg_send![path, setCalculationMode: cubic.as_CFTypeRef() as *mut AnyObject];
    let _: () = msg_send![path, setTimingFunction: ease];
    let _: () = msg_send![path, setFillMode: both.as_CFTypeRef() as *mut AnyObject];
    // It is picked up first, then carried over, and let go once it is there.
    let length = FLIGHT.as_secs_f64() - 0.1;
    let _: () = msg_send![path, setBeginTime: PICKED_UP * length];
    let _: () = msg_send![path, setDuration: (LET_GO - PICKED_UP) * length];
    let fade = keyframes(
        "opacity",
        numbers(&[0.0, 1.0, 1.0, 0.0]),
        Some(numbers(&[0.0, 0.08, LET_GO, 1.0])),
    );
    let lift = keyframes(
        "transform.scale",
        numbers(&[1.0, 1.1, 1.1, 0.7]),
        Some(numbers(&[0.0, PICKED_UP, LET_GO, 1.0])),
    );
    let together: *mut AnyObject = msg_send![class!(NSMutableArray), array];
    for animation in [path, fade, lift] {
        let _: () = msg_send![together, addObject: animation];
    }
    let flight: *mut AnyObject = msg_send![class!(CAAnimationGroup), animation];
    let _: () = msg_send![flight, setAnimations: together];
    let _: () = msg_send![flight, setDuration: length];
    let _: () = msg_send![panel, orderFrontRegardless];
    let _: () = msg_send![ghost, addAnimation: flight,
        forKey: ptr::null_mut::<AnyObject>()];
}

unsafe fn numbers(values: &[f64]) -> *mut AnyObject {
    let list: *mut AnyObject = msg_send![class!(NSMutableArray), array];
    for value in values {
        let number: *mut AnyObject = msg_send![class!(NSNumber), numberWithDouble: *value];
        let _: () = msg_send![list, addObject: number];
    }
    list
}

unsafe fn keyframes(
    property: &'static str,
    values: *mut AnyObject,
    times: Option<*mut AnyObject>,
) -> *mut AnyObject {
    let property = CFString::from_static_string(property);
    let animation: *mut AnyObject = msg_send![class!(CAKeyframeAnimation),
        animationWithKeyPath: property.as_CFTypeRef() as *mut AnyObject];
    let _: () = msg_send![animation, setValues: values];
    if let Some(times) = times {
        let _: () = msg_send![animation, setKeyTimes: times];
    }
    animation
}

/// Takes the flying copy away, wherever it is.
unsafe fn land() {
    let panel = GHOST.replace(ptr::null_mut());
    if !panel.is_null() {
        let _: () = msg_send![panel, close];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        x: 0.0,
        y: 70.0,
        width: 1512.0,
        height: 879.0,
    };
    fn window(x: f64, y: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width: 740.0,
            height,
        }
    }

    #[test]
    fn card_stays_beside_the_window_and_on_screen() {
        let settings = window(386.0, 300.0, 600.0);
        let (card, side) = place(settings, AREA, Say::Drag);
        assert_eq!(side, Side::Below);
        assert_eq!(card.top(), settings.y - GAP);
        assert_eq!(card.center().x, 386.0 + SIDEBAR + 254.0);
        // The steps leave the middle to the windows that open there.
        let (card, side) = place(settings, AREA, Say::Steps);
        assert_eq!(side, Side::Right);
        assert_eq!((card.x, card.top()), (settings.right() + GAP, 900.0));

        // Too tall for a card below it.
        let tall = window(386.0, 90.0, 850.0);
        assert_eq!(place(tall, AREA, Say::Drag).1, Side::Right);
        let at_the_right = window(770.0, 90.0, 850.0);
        assert_eq!(place(at_the_right, AREA, Say::Drag).1, Side::Left);
        // Pushed over the edge of the screen.
        let low = window(1200.0, 300.0, 600.0);
        for say in [Say::Drag, Say::Steps] {
            assert!(AREA.holds(&place(low, AREA, say).0));
        }
    }

    #[test]
    fn card_without_room_leaves_the_plus_button_free() {
        let area = Rect {
            width: 1024.0,
            height: 700.0,
            ..AREA
        };
        let settings = window(140.0, 75.0, 690.0);
        for say in [Say::Drag, Say::Steps] {
            let (card, side) = place(settings, area, say);
            assert_eq!(side, Side::Over);
            assert!(area.holds(&card));
            assert_eq!(card.y, area.y);
            assert!(card.x > settings.x + SIDEBAR + 100.0);
        }
    }

    fn look(front: Front) -> Look {
        Look {
            window: Some(window(386.0, 300.0, 600.0)),
            front,
            allowed: false,
        }
    }
    fn say(next: Next) -> Option<Say> {
        match next {
            Next::Show(say, _) => Some(say),
            _ => None,
        }
    }

    /// A guide whose card is on screen since `start`.
    fn guide(start: Instant, steps: bool) -> Guide {
        let mut guide = Guide::new(start, steps);
        guide.next(start, look(Front::Settings));
        guide.next(start, look(Front::Settings));
        assert!(guide.visible);
        guide
    }

    #[test]
    fn guide_waits_for_the_window_and_ends_with_it() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let gone = Look {
            window: None,
            ..look(Front::Other)
        };
        let mut guide = Guide::new(start, false);
        assert_eq!(guide.next(at(100), gone), Next::Hide);
        // It opens with a little movement.
        let opening = Look {
            window: Some(window(386.0, 290.0, 600.0)),
            ..look(Front::Settings)
        };
        assert_eq!(guide.next(at(800), opening), Next::Hide);
        assert_eq!(guide.next(at(900), look(Front::Settings)), Next::Hide);
        assert_eq!(
            say(guide.next(at(1000), look(Front::Settings))),
            Some(Say::Drag)
        );
        // From then on the card goes where the window goes.
        assert_eq!(say(guide.next(at(1100), opening)), Some(Say::Drag));
        // System Settings has no window for a moment between two pages.
        assert_eq!(guide.next(at(1200), gone), Next::Hide);
        assert_eq!(say(guide.next(at(1300), opening)), Some(Say::Drag));
        assert_eq!(guide.next(at(2000), gone), Next::Hide);
        assert_eq!(guide.next(at(2900), gone), Next::End);

        let mut never = Guide::new(start, false);
        assert_eq!(never.next(at(19_000), gone), Next::Hide);
        assert_eq!(never.next(at(21_000), gone), Next::End);
        let mut forgotten = Guide::new(start, false);
        let late = forgotten.next(at(601_000), look(Front::Settings));
        assert_eq!(late, Next::End);
    }

    #[test]
    fn guide_is_only_there_with_system_settings_in_front() {
        let start = Instant::now();
        let mut ms = 0;
        let mut seen = |guide: &mut Guide, front| {
            ms += 100;
            say(guide.next(start + Duration::from_millis(ms), look(front)))
        };
        let mut guide = Guide::new(start, true);
        // The question for the password alone doesn't bring it up.
        assert_eq!(seen(&mut guide, Front::Helper), None);
        assert_eq!(seen(&mut guide, Front::Helper), None);
        assert_eq!(seen(&mut guide, Front::Settings), Some(Say::Steps));
        assert_eq!(seen(&mut guide, Front::Helper), Some(Say::Steps));
        assert_eq!(seen(&mut guide, Front::Other), None);
        assert_eq!(seen(&mut guide, Front::Helper), None);
        assert_eq!(seen(&mut guide, Front::Settings), Some(Say::Steps));
    }

    #[test]
    fn someone_who_is_stuck_hears_about_the_old_entry() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let settings = look(Front::Settings);
        let mut waiting = guide(start, false);
        assert_eq!(say(waiting.next(at(14_000), settings)), Some(Say::Drag));
        // Time in another app doesn't count.
        waiting.next(at(14_100), look(Front::Other));
        assert_eq!(say(waiting.next(at(60_000), settings)), Some(Say::Drag));
        assert_eq!(
            say(waiting.next(at(61_000), settings)),
            Some(Say::DragAgain)
        );

        let mut dropped = guide(start, false);
        dropped.dropped = Some(at(1000));
        assert_eq!(say(dropped.next(at(6000), settings)), Some(Say::Drag));
        assert_eq!(say(dropped.next(at(7000), settings)), Some(Say::DragAgain));
        // The steps say it all from the start.
        let mut steps = guide(start, true);
        assert_eq!(say(steps.next(at(60_000), settings)), Some(Say::Steps));
    }

    #[test]
    fn guide_celebrates_only_where_the_user_still_looks() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let allowed = |front| Look {
            allowed: true,
            ..look(front)
        };
        let mut watched = guide(start, false);
        let next = watched.next(at(100), allowed(Front::Settings));
        assert_eq!(say(next), Some(Say::Allowed));
        // Behind the question for the password, it waits until that is gone.
        let mut behind = Guide::new(start, false);
        behind.next(at(100), look(Front::Helper));
        assert_eq!(behind.next(at(200), allowed(Front::Helper)), Next::Hide);
        let next = behind.next(at(300), allowed(Front::Settings));
        assert_eq!(say(next), Some(Say::Allowed));
        let mut elsewhere = guide(start, false);
        assert_eq!(elsewhere.next(at(100), allowed(Front::Other)), Next::End);
    }

    #[test]
    fn the_gesture_is_shown_three_times() {
        let mut flights = 0;
        for ms in (0..60_000).step_by(100) {
            flights += u32::from(flies(Duration::from_millis(ms), flights));
            assert!(ms >= 700 || flights == 0);
        }
        assert_eq!(flights, FLIGHTS);
    }

    #[test]
    fn icon_can_be_dragged_until_yapyap_may_type() {
        for (say, icon) in [
            (Say::Drag, Part::Icon),
            (Say::DragAgain, Part::Icon),
            (Say::Steps, Part::Icon),
            (Say::Allowed, Part::Nothing),
        ] {
            CONTENT.set((say, Side::Below));
            assert_eq!(part_at(ICON.center()), icon, "{say:?}");
        }
        CONTENT.set((Say::Steps, Side::Below));
        assert_eq!(part_at(CLOSE.center()), Part::Close);
    }

    #[test]
    fn card_view_registers_once() {
        let class = card_class().expect("the view's class");
        assert_eq!(class.name(), c"YapYapTypingGuide");
        assert_eq!(card_class(), Some(class));
        for method in [
            sel!(drawRect:),
            sel!(mouseDragged:),
            sel!(draggingSession:endedAtPoint:operation:),
        ] {
            assert!(class.instance_method(method).is_some());
        }
    }
}
