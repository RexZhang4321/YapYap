//! Bounded, non-blocking reader for visible text in the frontmost window.
//!
//! Enforces privacy, content-only filtering, and resource invariants in one
//! shared place so fake trees test both Windows and macOS behavior:
//! - Never runs two reads at once (single-flight guard).
//! - Never blocks the caller's thread or the main thread.
//! - Refuses unknown apps, YapYap itself, desktop/shell surfaces, apps on
//!   `correction_watch::private_app`, and password/secure fields (fail-closed:
//!   unknown or timed-out security/role queries count as secure).
//! - Reads only content areas (starting from the focused document/content area
//!   when available), strictly skipping window titles, title bars, tab strips,
//!   toolbars, menu bars, status bars, bookmarks, and address bars. If only
//!   chrome is visible, returns nothing.
//! - Verifies at the end of a foreground read that the same window/app is still
//!   in front; if focus moved mid-read, drops the text.
//! - Enforces character, element, and overall wall-clock limits (giving waking
//!   its own bounded share of the budget), reporting `truncated = true` when
//!   any limit is hit, and redacting screen text from `Debug` output.
use std::collections::VecDeque;
use std::fmt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

#[cfg(windows)]
#[path = "screen_text_windows.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "screen_text_macos.rs"]
mod imp;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "screen_text_unsupported.rs"]
mod imp;

/// Default maximum characters read from the frontmost window.
pub const DEFAULT_MAX_CHARS: usize = 20_000;
/// Default overall walk time limit for a screen read.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(400);
/// Extra grace the caller waits after the walk budget so the worker can finish
/// its final front-window check and hand over partial text (~600 ms total).
pub(crate) const CALLER_GRACE: Duration = Duration::from_millis(200);
/// Default maximum accessibility elements visited during a window walk.
pub const DEFAULT_MAX_ELEMENTS: usize = 2_000;
/// Maximum tree depth during a content walk.
pub(crate) const MAX_WALK_DEPTH: usize = 32;
/// Without a visible range, a text box may be read only if its whole text fits
/// within this character limit; longer documents are skipped.
pub(crate) const MAX_WHOLE_TEXT_FALLBACK_CHARS: usize = 4_000;

/// What one element is, on the way up from the focused one.
#[cfg(any(windows, target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    /// A toolbar, tab strip, menu or address bar.
    Chrome,
    /// The top of the window being read.
    Window,
    /// A web page or document.
    Document,
    /// A scroll area or pane.
    Area,
    Other,
}

/// Walks up from the focused element. `Err` means chrome is above it, or that
/// this couldn't be ruled out: a level or a parent that can't be looked up, too
/// many levels, or no time left. `Ok` holds the content root found on the way:
/// a document, else the nearest area.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn content_above<N>(
    focused: N,
    max_hops: usize,
    deadline: Instant,
    level: impl Fn(&N) -> Option<Level>,
    parent: impl Fn(&N) -> Option<N>,
) -> Result<Option<N>, ()> {
    let mut area = None;
    let mut current = focused;
    for _ in 0..max_hops {
        if Instant::now() >= deadline {
            break;
        }
        let here = match level(&current) {
            None | Some(Level::Chrome) => break,
            Some(Level::Window) => return Ok(area),
            Some(Level::Document) => return Ok(Some(current)),
            Some(here) => here,
        };
        let Some(next) = parent(&current) else {
            break;
        };
        if area.is_none() && here == Level::Area {
            area = Some(current);
        }
        current = next;
    }
    Err(())
}

/// Whether the window in front now is the one that was read. Without both there
/// is nothing to compare, so the answer is no and the text is dropped.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn same_window<W>(
    first: Option<&W>,
    now: Option<W>,
    equal: impl FnOnce(&W, &W) -> bool,
) -> bool {
    matches!((first, now), (Some(first), Some(now)) if equal(first, &now))
}

/// A label longer than this can't all be on screen.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn label_fits(chars: isize) -> bool {
    (1..=MAX_WHOLE_TEXT_FALLBACK_CHARS as isize).contains(&chars)
}

/// The text of a label that says it holds `declared` characters. Over the limit
/// it can't all be on screen. A count of 0 means unknown, since Chromium reports
/// it for labels that have text. `read` checks the real length.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn label_text(
    declared: Option<isize>,
    read: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if declared.is_some_and(|chars| chars > MAX_WHOLE_TEXT_FALLBACK_CHARS as isize) {
        return None;
    }
    read()
}

/// How much of a "visible" range to read. One longer than any screen holds is
/// the whole document or scrollback, so it doesn't count.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn visible_length(length: isize, cap: isize) -> Option<isize> {
    (length <= DEFAULT_MAX_CHARS as isize).then(|| length.min(cap))
}

/// Whether the windows of this app may be asked about at all: never YapYap's
/// own, a password manager's, or those of an app that can't be named.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn may_ask_windows(app_id: Option<&str>) -> bool {
    app_id.is_some_and(|id| !is_yapyap_app(id) && !crate::correction_watch::private_app(id))
}

/// Whether an app without a focused window may have its main one read. Not
/// Finder: it keeps a main window while the desktop has focus.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn main_window_will_do(app_id: Option<&str>) -> bool {
    app_id != Some("com.apple.finder")
}

/// The answers for "this element has no such attribute".
#[cfg(any(target_os = "macos", test))]
pub(crate) const AX_UNSUPPORTED: i32 = -25205;
#[cfg(any(target_os = "macos", test))]
pub(crate) const AX_NO_VALUE: i32 = -25212;

/// Role and subrole from a batched answer. The batch can report another error
/// for an attribute an element simply lacks, so an unexpected one is settled by
/// asking again one at a time. `None` for a password field, or if that fails.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn role_and_subrole(
    role: Result<String, i32>,
    subrole: Result<String, i32>,
    ask_singly: impl FnOnce() -> Option<(String, Option<String>)>,
) -> Option<(String, Option<String>)> {
    let (role, subrole) = match (role, subrole) {
        (Ok(role), Ok(subrole)) => (role, Some(subrole)),
        (Ok(role), Err(AX_UNSUPPORTED | AX_NO_VALUE)) => (role, None),
        _ => ask_singly()?,
    };
    let secure = "AXSecureTextField";
    (role != secure && subrole.as_deref() != Some(secure)).then_some((role, subrole))
}

/// A rectangle on screen.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Whether an element lies wholly outside what can be seen. Not known to, if
/// either rectangle is unknown.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn out_of_view(clip: Option<Rect>, frame: Option<Rect>) -> bool {
    let (Some(clip), Some(frame)) = (clip, frame) else {
        return false;
    };
    let cut = overlap(clip, frame);
    cut.width <= 0.0 || cut.height <= 0.0
}

/// What can still be seen inside a scroll area or page at `frame`.
pub(crate) fn cut_to(clip: Option<Rect>, frame: Option<Rect>) -> Option<Rect> {
    match (clip, frame) {
        (Some(clip), Some(frame)) => Some(overlap(clip, frame)),
        (clip, frame) => clip.or(frame),
    }
}

fn overlap(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    Rect {
        x,
        y,
        width: ((a.x + a.width).min(b.x + b.width) - x).max(0.0),
        height: ((a.y + a.height).min(b.y + b.height) - y).max(0.0),
    }
}

/// What the walk has to know about a node to keep to what a web page shows.
/// Only the Mac reader says.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PagePart {
    /// The node is a web page or web view.
    pub web_area: bool,
    pub frame: Option<Rect>,
}

/// Chromium reports what is scrolled out of a box in a page as a sliver one
/// pixel high (or wide) at the box's edge.
fn sliver(frame: &Rect) -> bool {
    frame.width <= 1.0 || frame.height <= 1.0
}

/// What an element answers when asked for its visible text.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) enum Visible {
    /// It has no notion of a visible range.
    NoRanges,
    /// The text in view, which may be empty or blank, and whether it was cut.
    Text(String, bool),
    /// It may have visible ranges, but they can't be read.
    Unreadable,
}

/// The text to take from an element. Only what it says is in view, even if that
/// is nothing. An element without visible ranges at all may have its whole text
/// read, but only a short one. `whole` returns up to the asked number of UTF-16
/// units; more than the limit is asked for, so that a longer text shows.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn visible_or_short(
    visible: Visible,
    max_chars: usize,
    whole: impl FnOnce(usize) -> Option<String>,
) -> Option<(String, bool)> {
    match visible {
        Visible::Text(text, cut) => (!text.trim().is_empty()).then_some((text, cut)),
        Visible::Unreadable => None,
        Visible::NoRanges => {
            // Two more: a provider may stop short of splitting a pair.
            let text = whole(MAX_WHOLE_TEXT_FALLBACK_CHARS + 2)?;
            if text.encode_utf16().count() > MAX_WHOLE_TEXT_FALLBACK_CHARS {
                return None;
            }
            let text = text.trim();
            (!text.is_empty()).then(|| truncate_head(text, max_chars))
        }
    }
}

/// Single-flight gate so at most one screen read runs at a time.
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// Identifies a running process across PID reuse by pairing PID with start time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(any(windows, target_os = "macos", test)),
    allow(dead_code) // Unsupported stub never wakes Chromium/Electron processes.
)]
pub(crate) struct ProcessKey {
    pub pid: u32,
    pub start_time: u64,
}

/// Maximum Chromium/Electron processes remembered for wake-once tracking.
const MAX_WOKEN_PROCESSES: usize = 1_024;
#[cfg_attr(
    not(any(windows, target_os = "macos", test)),
    allow(dead_code) // Unsupported stub never wakes Chromium/Electron processes.
)]
static WOKEN_PROCESSES: Mutex<VecDeque<ProcessKey>> = Mutex::new(VecDeque::new());

fn claim_wake_in(woken: &Mutex<VecDeque<ProcessKey>>, key: ProcessKey) -> bool {
    if key.pid == 0 {
        return false;
    }
    let Ok(mut guard) = woken.lock() else {
        return false;
    };
    if guard.contains(&key) {
        return false;
    }
    while guard.len() >= MAX_WOKEN_PROCESSES {
        guard.pop_front();
    }
    guard.push_back(key);
    true
}

/// Records a Chromium/Electron wake attempt for `(pid, start_time)`, returning
/// `true` only on the first wake for that process instance during this run.
#[cfg_attr(
    not(any(windows, target_os = "macos", test)),
    allow(dead_code) // Unsupported stub never wakes Chromium/Electron processes.
)]
pub(crate) fn claim_process_wake(key: ProcessKey) -> bool {
    claim_wake_in(&WOKEN_PROCESSES, key)
}

/// True for any YapYap build (released or YapYap Dev) on Windows or macOS.
pub(crate) fn is_yapyap_app(app_id: &str) -> bool {
    let id = app_id.trim().to_ascii_lowercase();
    matches!(
        id.as_str(),
        "yapyap.exe"
            | "yapyap-dev.exe"
            | "yapyap dev.exe"
            | "com.jingxuan-zhang.yapyap"
            | "com.jingxuan-zhang.yapyap.dev"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Platform-specific variants (e.g. NoPermission on macOS, SkippedSelf).
pub enum ReadMethod {
    FocusedVisibleRange,
    TreeWalk,
    SkippedPrivateApp,
    SkippedUnknownApp,
    SkippedSelf,
    SkippedShell,
    SkippedPassword,
    SkippedBusy,
    FocusChanged,
    NoPermission,
    Unavailable,
    TimedOut,
    Empty,
}

impl ReadMethod {
    #[allow(dead_code)] // Used by measurement tests and diagnostics.
    pub fn as_str(self) -> &'static str {
        match self {
            ReadMethod::FocusedVisibleRange => "focused_visible_range",
            ReadMethod::TreeWalk => "tree_walk",
            ReadMethod::SkippedPrivateApp => "skipped_private_app",
            ReadMethod::SkippedUnknownApp => "skipped_unknown_app",
            ReadMethod::SkippedSelf => "skipped_self",
            ReadMethod::SkippedShell => "skipped_shell",
            ReadMethod::SkippedPassword => "skipped_password",
            ReadMethod::SkippedBusy => "skipped_busy",
            ReadMethod::FocusChanged => "focus_changed",
            ReadMethod::NoPermission => "no_permission",
            ReadMethod::Unavailable => "unavailable",
            ReadMethod::TimedOut => "timed_out",
            ReadMethod::Empty => "empty",
        }
    }
}

#[derive(Clone)]
pub struct ReadOptions {
    pub max_chars: usize,
    pub timeout: Duration,
    pub max_elements: usize,
    /// When `true`, explicitly wakes lazy Chromium/Electron accessibility trees.
    /// Once woken, Chromium keeps accessibility enabled for that process.
    pub wake: bool,
    /// Optional cancellation predicate (e.g. switch turned off while reading).
    pub is_cancelled: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl ReadOptions {
    pub(crate) fn cancelled(&self) -> bool {
        self.is_cancelled.as_ref().is_some_and(|f| f())
    }
}

impl fmt::Debug for ReadOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadOptions")
            .field("max_chars", &self.max_chars)
            .field("timeout", &self.timeout)
            .field("max_elements", &self.max_elements)
            .field("wake", &self.wake)
            .field("has_cancel", &self.is_cancelled.is_some())
            .finish()
    }
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            max_chars: DEFAULT_MAX_CHARS,
            timeout: DEFAULT_TIMEOUT,
            max_elements: DEFAULT_MAX_ELEMENTS,
            wake: false,
            is_cancelled: None,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ScreenText {
    pub text: String,
    pub took: Duration,
    pub truncated: bool,
    pub how: ReadMethod,
    pub elements_visited: usize,
}

impl ScreenText {
    pub(crate) fn empty(how: ReadMethod, took: Duration) -> Self {
        Self {
            text: String::new(),
            took,
            truncated: false,
            how,
            elements_visited: 0,
        }
    }
}

// Never expose screen text in Debug output or panic/error messages.
impl fmt::Debug for ScreenText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScreenText")
            .field("text_chars", &self.text.chars().count())
            .field("took", &self.took)
            .field("truncated", &self.truncated)
            .field("how", &self.how)
            .field("elements_visited", &self.elements_visited)
            .finish()
    }
}

#[allow(dead_code)] // Step 1 (HAN-69): variants constructed per-platform and in tests.
pub(crate) enum FocusedRead {
    Text { text: String, truncated: bool },
    Password,
    Unavailable,
}

/// Coarse classification of an accessibility element for shared content-only
/// walking across Windows UIA and macOS AX.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Step 1 (HAN-69): some variants are platform-specific or used in tests.
pub(crate) enum NodeKind {
    /// Top-level window container (its title is never read).
    Window,
    /// Primary content container (`Document`, `AXWebArea`, `AXScrollArea`, focused pane).
    ContentContainer,
    /// Editable or scrollable text surface (`Edit`, `AXTextArea`, `AXTextField`).
    TextArea,
    /// Static content leaf (`Text`, `AXStaticText`, content hyperlink/item).
    TextLeaf,
    /// Neutral layout container (`Group`, `Pane`, `AXGroup`, `AXSplitGroup`).
    Container,
    /// Window chrome that must never be read or descended into: title bars,
    /// tab strips, toolbars, menu bars, status bars, bookmarks, address bars,
    /// scroll bars, caption buttons.
    Chrome,
    /// Offscreen or hidden subtree: skip without descending.
    Offscreen,
    /// Password/secure element OR failed/unknown role/password query (fail-closed).
    SecureOrUnknown,
}

pub(crate) struct NodeInfo {
    pub kind: NodeKind,
    /// Visible text extracted directly from this node (e.g. `TextPattern`,
    /// `AXVisibleCharacterRange`, `AXStaticText` value), plus whether it was
    /// truncated by a per-element cap.
    pub text: Option<(String, bool)>,
    /// True when extracting `text` already covers this node's descendants
    /// (e.g. `Document`/`Edit` `TextPattern`, `AXTextArea`, `AXStaticText`).
    pub stop_descending: bool,
    /// What the children can be seen in, if this node cuts that down.
    pub clip: Option<Rect>,
}

impl NodeInfo {
    pub(crate) fn skip(kind: NodeKind) -> Self {
        Self {
            kind,
            text: None,
            stop_descending: true,
            clip: None,
        }
    }

    pub(crate) fn container(kind: NodeKind) -> Self {
        Self {
            kind,
            text: None,
            stop_descending: false,
            clip: None,
        }
    }

    pub(crate) fn leaf(kind: NodeKind, text: String, truncated: bool) -> Self {
        Self {
            kind,
            text: Some((text, truncated)),
            stop_descending: true,
            clip: None,
        }
    }
}

/// Shared partial buffer updated incrementally by the worker thread so that if
/// the overall timeout fires mid-call, the caller immediately returns whatever
/// visible text was already collected.
pub(crate) struct PartialBuffer {
    text: String,
    char_count: usize,
    elements_visited: usize,
    truncated: bool,
    max_chars: usize,
    max_elements: usize,
}

impl PartialBuffer {
    fn new(max_chars: usize, max_elements: usize) -> Self {
        Self {
            text: String::new(),
            char_count: 0,
            elements_visited: 0,
            truncated: false,
            max_chars,
            max_elements,
        }
    }
}

#[derive(Clone)]
pub(crate) struct TextCollector {
    inner: Arc<Mutex<PartialBuffer>>,
}

impl TextCollector {
    pub(crate) fn new(max_chars: usize, max_elements: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(PartialBuffer::new(max_chars, max_elements))),
        }
    }

    /// Records one visited element. Returns `false` if the element cap was
    /// already reached (marking `truncated = true`).
    pub(crate) fn record_element(&self) -> bool {
        let Ok(mut buf) = self.inner.lock() else {
            return false;
        };
        if buf.elements_visited >= buf.max_elements {
            buf.truncated = true;
            return false;
        }
        buf.elements_visited += 1;
        true
    }

    pub(crate) fn max_elements(&self) -> usize {
        self.inner.lock().map(|b| b.max_elements).unwrap_or(0)
    }

    pub(crate) fn remaining_chars(&self) -> usize {
        self.inner
            .lock()
            .map(|b| b.max_chars.saturating_sub(b.char_count))
            .unwrap_or(0)
    }

    pub(crate) fn is_chars_full(&self) -> bool {
        self.inner
            .lock()
            .map(|b| b.char_count >= b.max_chars)
            .unwrap_or(true)
    }

    pub(crate) fn mark_truncated(&self) {
        if let Ok(mut buf) = self.inner.lock() {
            buf.truncated = true;
        }
    }

    /// Appends visible text from an element, respecting `max_chars` safely on
    /// Unicode scalar boundaries. Returns `false` once the character cap is full.
    pub(crate) fn push_chunk(&self, chunk: &str) -> bool {
        let trimmed = chunk.trim();
        if trimmed.is_empty() {
            return !self.is_chars_full();
        }
        let Ok(mut buf) = self.inner.lock() else {
            return false;
        };
        if buf.char_count >= buf.max_chars {
            buf.truncated = true;
            return false;
        }
        if !buf.text.is_empty() {
            if buf.char_count + 1 >= buf.max_chars {
                buf.truncated = true;
                return false;
            }
            buf.text.push('\n');
            buf.char_count += 1;
        }
        let room = buf.max_chars - buf.char_count;
        let mut taken = 0usize;
        let mut end_byte = 0usize;
        let mut hit_cap = false;
        for (idx, ch) in trimmed.char_indices() {
            if taken >= room {
                hit_cap = true;
                break;
            }
            taken += 1;
            end_byte = idx + ch.len_utf8();
        }
        if end_byte > 0 {
            buf.text.push_str(&trimmed[..end_byte]);
            buf.char_count += taken;
        }
        if hit_cap {
            buf.truncated = true;
            return false;
        }
        buf.char_count < buf.max_chars
    }

    /// Forgets the text so far. Elements stay counted.
    fn drop_text(&self) {
        if let Ok(mut buf) = self.inner.lock() {
            buf.text.clear();
            buf.char_count = 0;
        }
    }

    pub(crate) fn take(&self) -> (String, usize, bool) {
        let Ok(mut buf) = self.inner.lock() else {
            return (String::new(), 0, true);
        };
        (
            std::mem::take(&mut buf.text),
            buf.elements_visited,
            buf.truncated,
        )
    }
}

/// Platform accessibility backend trait so privacy rules, shell skipping,
/// content-area selection, chrome pruning, fail-closed security, element/char
/// caps, timeouts, wake budgets, foreground stability, and concurrency are all
/// unit-testable with deterministic fake trees.
pub(crate) trait ScreenTextSource: Send + 'static {
    type Node;

    fn has_permission(&self) -> bool;
    fn app_id(&self) -> Option<String>;
    fn is_shell_or_desktop(&self) -> bool;
    /// Optional top-level window title used ONLY to filter out title-bar text
    /// that an accessibility tree exposes as a static-text child. Never returned
    /// or logged.
    fn window_title(&self) -> Option<&str> {
        None
    }
    /// Called at the end of a read: returns `false` if a foreground read's
    /// target window/app is no longer in front (so collected text is dropped).
    fn still_frontmost(&self) -> bool;

    /// Optionally wakes lazy Chromium/Electron trees within `wake_deadline`.
    fn prepare_for_walk(&mut self, options: &ReadOptions, wake_deadline: Instant);

    /// Attempts to read visible text from the focused content element first.
    /// Must return `FocusedRead::Password` if the focused element is secure OR
    /// if its security/role state cannot be verified (fail-closed), and
    /// `FocusedRead::Unavailable` if focus is in window chrome (e.g. address bar).
    fn read_focused(&mut self, max_chars: usize, deadline: Instant) -> FocusedRead;

    /// Returns the starting root for the content walk:
    /// 1. The focused element's enclosing document or content area (`Document` /
    ///    focused content pane on Windows; `AXWebArea` / `AXScrollArea` /
    ///    `AXTextArea` on macOS), when focus is inside content.
    /// 2. Otherwise the verified top-level window (`AXWindow` on macOS).
    fn content_root(&mut self, deadline: Instant) -> Option<Self::Node>;

    /// What can be seen around `root`, which the walk starts from: the window,
    /// cut by every scroll area and page that holds `root`.
    fn clip_around(&mut self, _root: &Self::Node, _deadline: Instant) -> Option<Rect> {
        None
    }

    /// Inspects one node, returning its coarse kind and any visible text. A
    /// node outside `clip` is `NodeKind::Offscreen`, unless it is the root.
    /// Must return `NodeKind::SecureOrUnknown` on failed/timed-out security or
    /// role queries (fail-closed), and `NodeKind::Chrome` for title bars, tab
    /// strips, toolbars, menu bars, status bars, bookmarks, and address bars.
    fn inspect_node(
        &mut self,
        node: &Self::Node,
        is_root: bool,
        clip: Option<Rect>,
        remaining_chars: usize,
        deadline: Instant,
    ) -> NodeInfo;

    /// About the node `inspect_node` was last asked about.
    fn page_part(&mut self, _node: &Self::Node) -> PagePart {
        PagePart::default()
    }

    /// Returns up to `max_children` child nodes plus whether the child list was
    /// capped before copying all children.
    fn children(
        &mut self,
        node: &Self::Node,
        max_children: usize,
        deadline: Instant,
    ) -> (Vec<Self::Node>, bool);
}

/// Gives waking a bounded share of the overall budget so waking can never
/// consume the entire timeout and leave zero time for the tree walk.
pub(crate) fn wake_deadline(total_timeout: Duration, now: Instant, deadline: Instant) -> Instant {
    let remaining = deadline.saturating_duration_since(now);
    let walk_reserve = (total_timeout / 3).min(Duration::from_millis(400));
    let max_wake = remaining
        .saturating_sub(walk_reserve)
        .min(Duration::from_millis(1_500));
    now + max_wake
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, returning
/// `(truncated_text, was_truncated)`.
pub(crate) fn truncate_head(text: &str, max_chars: usize) -> (String, bool) {
    if max_chars == 0 {
        return (String::new(), !text.is_empty());
    }
    let mut count = 0usize;
    for (idx, ch) in text.char_indices() {
        count += 1;
        if count == max_chars {
            let end = idx + ch.len_utf8();
            return (text[..end].to_owned(), end < text.len());
        }
    }
    (text.to_owned(), false)
}

/// Shared bounded DFS over a `ScreenTextSource` tree. Prunes chrome, offscreen,
/// and secure/unknown subtrees; never reads window titles (skipping direct
/// `TextLeaf` children of `Window` and any text equal to `window_title`); counts
/// queued children against the element cap; once a web page is met, keeps only
/// text from web pages, and in a page skips what lies outside an enclosing
/// element's frame and takes no text from slivers; reports `truncated = true` whenever
/// the element cap, char cap, or deadline stops traversal early.
pub(crate) fn walk_source_tree<S: ScreenTextSource>(
    source: &mut S,
    root: S::Node,
    options: &ReadOptions,
    deadline: Instant,
    sink: &TextCollector,
) {
    let max_elements = sink.max_elements();
    let mut enqueued: usize = 1;
    let clip = source.clip_around(&root, deadline);
    let mut stack = Vec::with_capacity(64);
    stack.push((root, 0, true, false, clip, false));
    let mut page_met = false;

    while let Some((node, depth, is_root, parent_is_window, clip, in_page)) = stack.pop() {
        if options.cancelled() {
            break;
        }
        if Instant::now() >= deadline {
            sink.mark_truncated();
            break;
        }
        if sink.is_chars_full() {
            sink.mark_truncated();
            break;
        }
        if !sink.record_element() {
            // `record_element` already marked `truncated = true`.
            break;
        }

        let remaining_chars = sink.remaining_chars();
        if remaining_chars == 0 {
            sink.mark_truncated();
            break;
        }

        let info = source.inspect_node(&node, is_root, clip, remaining_chars, deadline);
        let part = source.page_part(&node);
        let in_page = in_page || part.web_area;
        if in_page && !page_met {
            // What was read around the page is the app's own.
            page_met = true;
            sink.drop_text();
        }
        match info.kind {
            NodeKind::SecureOrUnknown | NodeKind::Chrome | NodeKind::Offscreen => {
                continue;
            }
            NodeKind::Window => {
                // Never read a window's title; only descend into its content children.
            }
            NodeKind::ContentContainer
            | NodeKind::TextArea
            | NodeKind::TextLeaf
            | NodeKind::Container => {
                // Direct static-text children of AXWindow/Window are title-bar labels
                // (e.g. AppKit window title exposed as AXStaticText).
                let is_direct_window_title_leaf =
                    parent_is_window && info.kind == NodeKind::TextLeaf;
                let hidden = in_page && part.frame.as_ref().is_some_and(sliver);
                if !is_direct_window_title_leaf && !hidden && (in_page || !page_met) {
                    if let Some((text, cut)) = info.text {
                        let trimmed = text.trim();
                        let matches_window_title = source
                            .window_title()
                            .map(str::trim)
                            .filter(|t| !t.is_empty())
                            .is_some_and(|title| trimmed == title);
                        if !matches_window_title {
                            if cut {
                                sink.mark_truncated();
                            }
                            if !trimmed.is_empty() && !sink.push_chunk(trimmed) {
                                // Character cap reached.
                                break;
                            }
                        }
                    }
                }
            }
        }

        if info.stop_descending || depth >= MAX_WALK_DEPTH {
            continue;
        }

        let remaining_to_enqueue = max_elements.saturating_sub(enqueued);
        if remaining_to_enqueue == 0 {
            // Cannot enqueue any more children; probe if at least one exists so
            // hitting the element cap sets `truncated = true`.
            let (probe, capped) = source.children(&node, 1, deadline);
            if capped || !probe.is_empty() {
                sink.mark_truncated();
            }
            continue;
        }

        let (children, capped) = source.children(&node, remaining_to_enqueue, deadline);
        if capped {
            sink.mark_truncated();
        }
        let child_parent_is_window = info.kind == NodeKind::Window;
        enqueued = enqueued.saturating_add(children.len());
        for child in children.into_iter().rev() {
            let mut clip = info.clip.or(clip);
            // A scrolling box in a page is a plain group, so every element with
            // a size cuts down what can be seen inside it.
            if in_page {
                if let Some(frame) = part.frame.filter(|frame| !sliver(frame)) {
                    clip = cut_to(clip, Some(frame));
                }
            }
            stack.push((
                child,
                depth + 1,
                false,
                child_parent_is_window,
                clip,
                in_page,
            ));
        }
    }
}

struct InFlightGuard(&'static AtomicBool);
impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Reads visible text from the frontmost window asynchronously. Never blocks
/// the caller's thread or the main thread, and never runs two reads at once.
pub async fn read_visible_text(options: ReadOptions) -> ScreenText {
    let opts_for_factory = options.clone();
    read_visible_text_result(&IN_FLIGHT, options, move || {
        imp::NativeSource::new(&opts_for_factory)
    })
    .await
}

pub(crate) fn run_source_sync<S: ScreenTextSource>(
    mut source: S,
    options: &ReadOptions,
    started: Instant,
    deadline: Instant,
    collector: &TextCollector,
) -> ScreenText {
    if options.cancelled() {
        return ScreenText::empty(ReadMethod::Empty, started.elapsed());
    }
    if !source.has_permission() {
        return ScreenText::empty(ReadMethod::NoPermission, started.elapsed());
    }
    if source.is_shell_or_desktop() {
        return ScreenText::empty(ReadMethod::SkippedShell, started.elapsed());
    }
    let Some(app_id) = source.app_id() else {
        return ScreenText::empty(ReadMethod::SkippedUnknownApp, started.elapsed());
    };
    if is_yapyap_app(&app_id) {
        return ScreenText::empty(ReadMethod::SkippedSelf, started.elapsed());
    }
    if crate::correction_watch::private_app(&app_id) {
        return ScreenText::empty(ReadMethod::SkippedPrivateApp, started.elapsed());
    }
    if options.max_chars == 0 || Instant::now() >= deadline {
        return ScreenText {
            text: String::new(),
            took: started.elapsed(),
            truncated: true,
            how: ReadMethod::TimedOut,
            elements_visited: 0,
        };
    }

    match source.read_focused(options.max_chars, deadline) {
        FocusedRead::Password => {
            return ScreenText::empty(ReadMethod::SkippedPassword, started.elapsed());
        }
        FocusedRead::Text { text, truncated } if !text.trim().is_empty() => {
            if options.cancelled() {
                return ScreenText::empty(ReadMethod::Empty, started.elapsed());
            }
            if !source.still_frontmost() {
                return ScreenText::empty(ReadMethod::FocusChanged, started.elapsed());
            }
            let (bounded, cut) = truncate_head(text.trim(), options.max_chars);
            return ScreenText {
                text: bounded,
                took: started.elapsed(),
                truncated: truncated || cut,
                how: ReadMethod::FocusedVisibleRange,
                elements_visited: 1,
            };
        }
        FocusedRead::Text { .. } | FocusedRead::Unavailable => {}
    }

    if options.cancelled() {
        return ScreenText::empty(ReadMethod::Empty, started.elapsed());
    }
    if Instant::now() >= deadline {
        return ScreenText {
            text: String::new(),
            took: started.elapsed(),
            truncated: true,
            how: ReadMethod::TimedOut,
            elements_visited: 0,
        };
    }

    let w_deadline = wake_deadline(options.timeout, Instant::now(), deadline);
    source.prepare_for_walk(options, w_deadline);

    if options.cancelled() {
        return ScreenText::empty(ReadMethod::Empty, started.elapsed());
    }
    if Instant::now() >= deadline {
        return ScreenText {
            text: String::new(),
            took: started.elapsed(),
            truncated: true,
            how: ReadMethod::TimedOut,
            elements_visited: 0,
        };
    }

    if let Some(root) = source.content_root(deadline) {
        walk_source_tree(&mut source, root, options, deadline, collector);
    }

    if options.cancelled() {
        let _ = collector.take();
        return ScreenText::empty(ReadMethod::Empty, started.elapsed());
    }
    if !source.still_frontmost() {
        let _ = collector.take();
        return ScreenText::empty(ReadMethod::FocusChanged, started.elapsed());
    }

    let (text, elements_visited, truncated) = collector.take();
    let timed_out = Instant::now() >= deadline;
    let how = if !text.is_empty() {
        ReadMethod::TreeWalk
    } else if timed_out {
        ReadMethod::TimedOut
    } else {
        ReadMethod::Empty
    };
    ScreenText {
        text,
        took: started.elapsed(),
        truncated: truncated || timed_out,
        how,
        elements_visited,
    }
}

#[cfg(test)]
pub(crate) async fn read_visible_text_with<S, F>(
    gate: &'static AtomicBool,
    options: ReadOptions,
    factory: F,
) -> ScreenText
where
    S: ScreenTextSource,
    F: FnOnce() -> Option<S> + Send + 'static,
{
    read_visible_text_result(gate, options, move || {
        factory().ok_or(ReadMethod::Unavailable)
    })
    .await
}

pub(crate) async fn read_visible_text_result<S, F>(
    gate: &'static AtomicBool,
    options: ReadOptions,
    factory: F,
) -> ScreenText
where
    S: ScreenTextSource,
    F: FnOnce() -> Result<S, ReadMethod> + Send + 'static,
{
    let started = Instant::now();
    if gate
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return ScreenText::empty(ReadMethod::SkippedBusy, started.elapsed());
    }

    let deadline = started + options.timeout;
    let collector = TextCollector::new(options.max_chars, options.max_elements);
    let worker_collector = collector.clone();
    let worker_options = options.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();

    let spawned = std::thread::Builder::new()
        .name("yapyap-screen-text".into())
        .spawn(move || {
            let guard = InFlightGuard(gate);
            let result = match factory() {
                Ok(source) => run_source_sync(
                    source,
                    &worker_options,
                    started,
                    deadline,
                    &worker_collector,
                ),
                Err(reason) => ScreenText::empty(reason, started.elapsed()),
            };
            // Release single-flight guard before notifying caller so an
            // immediate sequential call never races with `SkippedBusy`.
            drop(guard);
            let _ = tx.send(result);
        });

    if spawned.is_err() {
        gate.store(false, Ordering::Release);
        return ScreenText::empty(ReadMethod::Unavailable, started.elapsed());
    }

    // Worker stops walking at `options.timeout`, verifies the front window, and
    // sends back any partial text; caller waits a small grace period and drops
    // everything if the worker is genuinely stuck (never returning unverified
    // partial text).
    let caller_timeout = options.timeout.saturating_add(CALLER_GRACE);
    match tokio::time::timeout(caller_timeout, rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => ScreenText::empty(ReadMethod::Unavailable, started.elapsed()),
        Err(_) => ScreenText {
            text: String::new(),
            took: started.elapsed(),
            truncated: true,
            how: ReadMethod::TimedOut,
            elements_visited: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct FakeNode {
        kind: NodeKind,
        text: Option<String>,
        delay: Duration,
        children: Vec<FakeNode>,
        frame: Option<Rect>,
        /// A scroll area or page.
        cuts: bool,
        web_area: bool,
    }

    impl FakeNode {
        fn container(kind: NodeKind, children: Vec<FakeNode>) -> Self {
            Self {
                kind,
                text: None,
                delay: Duration::ZERO,
                children,
                frame: None,
                cuts: false,
                web_area: false,
            }
        }

        fn leaf(kind: NodeKind, text: &str) -> Self {
            Self {
                kind,
                text: Some(text.to_owned()),
                delay: Duration::ZERO,
                children: Vec::new(),
                frame: None,
                cuts: false,
                web_area: false,
            }
        }

        fn with_text(mut self, text: &str) -> Self {
            self.text = Some(text.to_owned());
            self
        }

        fn with_delay(mut self, delay: Duration) -> Self {
            self.delay = delay;
            self
        }
    }

    struct FakeSource {
        permission: bool,
        shell: bool,
        app: Option<String>,
        title: Option<String>,
        still_front: Arc<AtomicBool>,
        flip_focus_on_walk: bool,
        focused: Option<FocusedRead>,
        root: Option<FakeNode>,
        wake_delay: Duration,
        walk_called: Arc<AtomicBool>,
        children_copied: Arc<std::sync::atomic::AtomicUsize>,
        part: PagePart,
    }

    impl FakeSource {
        fn new(app: Option<&str>) -> Self {
            Self {
                part: PagePart::default(),
                permission: true,
                shell: false,
                app: app.map(str::to_owned),
                title: None,
                still_front: Arc::new(AtomicBool::new(true)),
                flip_focus_on_walk: false,
                focused: None,
                root: None,
                wake_delay: Duration::ZERO,
                walk_called: Arc::new(AtomicBool::new(false)),
                children_copied: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            }
        }
    }

    impl ScreenTextSource for FakeSource {
        type Node = FakeNode;

        fn has_permission(&self) -> bool {
            self.permission
        }

        fn app_id(&self) -> Option<String> {
            self.app.clone()
        }

        fn is_shell_or_desktop(&self) -> bool {
            self.shell
        }

        fn window_title(&self) -> Option<&str> {
            self.title.as_deref()
        }

        fn still_frontmost(&self) -> bool {
            self.still_front.load(Ordering::SeqCst)
        }

        fn prepare_for_walk(&mut self, options: &ReadOptions, wake_deadline: Instant) {
            if options.wake && !self.wake_delay.is_zero() {
                let wait = self
                    .wake_delay
                    .min(wake_deadline.saturating_duration_since(Instant::now()));
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
            }
        }

        fn read_focused(&mut self, _max_chars: usize, _deadline: Instant) -> FocusedRead {
            self.focused.take().unwrap_or(FocusedRead::Unavailable)
        }

        fn clip_around(&mut self, _root: &FakeNode, _deadline: Instant) -> Option<Rect> {
            Some(rect(0.0, 0.0, 800.0, 600.0))
        }

        fn content_root(&mut self, _deadline: Instant) -> Option<FakeNode> {
            self.walk_called.store(true, Ordering::SeqCst);
            if self.flip_focus_on_walk {
                self.still_front.store(false, Ordering::SeqCst);
            }
            self.root.clone()
        }

        fn inspect_node(
            &mut self,
            node: &FakeNode,
            is_root: bool,
            clip: Option<Rect>,
            _remaining_chars: usize,
            _deadline: Instant,
        ) -> NodeInfo {
            if !node.delay.is_zero() {
                std::thread::sleep(node.delay);
            }
            self.part = PagePart::default();
            if !is_root && out_of_view(clip, node.frame) {
                return NodeInfo::skip(NodeKind::Offscreen);
            }
            self.part = PagePart {
                web_area: node.web_area,
                frame: node.frame,
            };
            if node.cuts {
                return NodeInfo {
                    clip: cut_to(clip, node.frame),
                    ..NodeInfo::container(node.kind)
                };
            }
            match node.kind {
                NodeKind::Chrome | NodeKind::Offscreen | NodeKind::SecureOrUnknown => {
                    NodeInfo::skip(node.kind)
                }
                NodeKind::Window => NodeInfo::container(NodeKind::Window),
                kind => match &node.text {
                    Some(t) if node.children.is_empty() => NodeInfo::leaf(kind, t.clone(), false),
                    Some(t) => NodeInfo {
                        kind,
                        text: Some((t.clone(), false)),
                        stop_descending: false,
                        clip: None,
                    },
                    None => NodeInfo::container(kind),
                },
            }
        }

        fn page_part(&mut self, _node: &FakeNode) -> PagePart {
            self.part
        }

        fn children(
            &mut self,
            node: &FakeNode,
            max_children: usize,
            _deadline: Instant,
        ) -> (Vec<FakeNode>, bool) {
            let capped = node.children.len() > max_children;
            let taken: Vec<FakeNode> = node.children.iter().take(max_children).cloned().collect();
            self.children_copied
                .fetch_add(taken.len(), Ordering::SeqCst);
            (taken, capped)
        }
    }

    #[tokio::test]
    async fn skips_unknown_private_and_shell_apps_without_reading() {
        static GATE_UNKNOWN: AtomicBool = AtomicBool::new(false);
        let walk_called = Arc::new(AtomicBool::new(false));
        let flag = walk_called.clone();
        let res = read_visible_text_with(&GATE_UNKNOWN, ReadOptions::default(), move || {
            let mut s = FakeSource::new(None);
            s.walk_called = flag;
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::SkippedUnknownApp);
        assert!(res.text.is_empty());
        assert!(!walk_called.load(Ordering::SeqCst));

        static GATE_SHELL: AtomicBool = AtomicBool::new(false);
        let res = read_visible_text_with(&GATE_SHELL, ReadOptions::default(), || {
            let mut s = FakeSource::new(Some("explorer.exe"));
            s.shell = true;
            s.root = Some(FakeNode::leaf(NodeKind::TextLeaf, "DesktopIcon"));
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::SkippedShell);
        assert!(res.text.is_empty());

        for private in [
            "1password.exe",
            "Bitwarden.exe",
            "keepassxc.exe",
            "com.apple.keychainaccess",
            "com.apple.passwords",
            "protonpass.exe",
        ] {
            static GATE_PRIV: AtomicBool = AtomicBool::new(false);
            let called = Arc::new(AtomicBool::new(false));
            let f = called.clone();
            let app = private.to_owned();
            let r = read_visible_text_with(&GATE_PRIV, ReadOptions::default(), move || {
                let mut s = FakeSource::new(Some(&app));
                s.walk_called = f;
                Some(s)
            })
            .await;
            assert_eq!(r.how, ReadMethod::SkippedPrivateApp, "app={private}");
            assert!(r.text.is_empty());
            assert!(!called.load(Ordering::SeqCst));
        }
    }

    #[tokio::test]
    async fn skips_when_no_permission_or_password_focused() {
        static GATE_PERM: AtomicBool = AtomicBool::new(false);
        let res = read_visible_text_with(&GATE_PERM, ReadOptions::default(), || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.permission = false;
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::NoPermission);
        assert!(res.text.is_empty());

        static GATE_PW: AtomicBool = AtomicBool::new(false);
        let walked = Arc::new(AtomicBool::new(false));
        let flag = walked.clone();
        let res = read_visible_text_with(&GATE_PW, ReadOptions::default(), move || {
            let mut s = FakeSource::new(Some("chrome.exe"));
            s.focused = Some(FocusedRead::Password);
            s.root = Some(FakeNode::leaf(NodeKind::TextLeaf, "ShouldNotBeWalked"));
            s.walk_called = flag;
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::SkippedPassword);
        assert!(res.text.is_empty());
        assert!(!walked.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn strips_browser_chrome_titles_tabs_bookmarks_and_address_bar() {
        static GATE_CHROME: AtomicBool = AtomicBool::new(false);
        let browser_tree = FakeNode::container(
            NodeKind::Window,
            vec![
                FakeNode::container(
                    NodeKind::Chrome,
                    vec![
                        FakeNode::leaf(NodeKind::TextLeaf, "SecretTabTitle"),
                        FakeNode::leaf(NodeKind::TextLeaf, "PrivateBookmark"),
                        FakeNode::leaf(NodeKind::TextArea, "https://internal.corp/address-bar"),
                    ],
                )
                .with_text("WindowTitleMustNotAppear"),
                FakeNode::container(
                    NodeKind::ContentContainer,
                    vec![
                        FakeNode::leaf(NodeKind::SecureOrUnknown, "FailClosedPasswordOrUnknown"),
                        FakeNode::leaf(NodeKind::Offscreen, "BackgroundTabText"),
                        FakeNode::leaf(NodeKind::TextLeaf, "liveTranscription.ts"),
                        FakeNode::leaf(NodeKind::TextLeaf, "GraphQL"),
                    ],
                ),
            ],
        )
        .with_text("TopWindowTitleNeverRead");

        let res = read_visible_text_with(&GATE_CHROME, ReadOptions::default(), move || {
            let mut s = FakeSource::new(Some("chrome.exe"));
            s.root = Some(browser_tree);
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::TreeWalk);
        assert!(res.text.contains("liveTranscription.ts"));
        assert!(res.text.contains("GraphQL"));
        for forbidden in [
            "TopWindowTitleNeverRead",
            "WindowTitleMustNotAppear",
            "SecretTabTitle",
            "PrivateBookmark",
            "address-bar",
            "FailClosedPasswordOrUnknown",
            "BackgroundTabText",
        ] {
            assert!(!res.text.contains(forbidden), "leaked {forbidden}");
        }
    }

    #[tokio::test]
    async fn returns_empty_when_only_chrome_is_visible() {
        static GATE_ONLY_CHROME: AtomicBool = AtomicBool::new(false);
        let chrome_only = FakeNode::container(
            NodeKind::Window,
            vec![
                FakeNode::container(
                    NodeKind::Chrome,
                    vec![
                        FakeNode::leaf(NodeKind::TextLeaf, "Tab One"),
                        FakeNode::leaf(NodeKind::TextLeaf, "Minimize"),
                        FakeNode::leaf(NodeKind::TextLeaf, "Close"),
                    ],
                ),
                FakeNode::container(
                    NodeKind::Chrome,
                    vec![FakeNode::leaf(NodeKind::TextArea, "Address and search bar")],
                ),
            ],
        )
        .with_text("Browser Window Title");

        let res = read_visible_text_with(&GATE_ONLY_CHROME, ReadOptions::default(), move || {
            let mut s = FakeSource::new(Some("chrome.exe"));
            s.root = Some(chrome_only);
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::Empty);
        assert!(res.text.is_empty());
    }

    #[tokio::test]
    async fn drops_text_when_foreground_window_changes_mid_read() {
        static GATE_RACE: AtomicBool = AtomicBool::new(false);
        let res = read_visible_text_with(&GATE_RACE, ReadOptions::default(), || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.flip_focus_on_walk = true;
            s.root = Some(FakeNode::container(
                NodeKind::ContentContainer,
                vec![FakeNode::leaf(NodeKind::TextLeaf, "TextFromPreviousWindow")],
            ));
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::FocusChanged);
        assert!(res.text.is_empty());
    }

    #[tokio::test]
    async fn hitting_element_cap_always_sets_truncated_true() {
        static GATE_ELCAP: AtomicBool = AtomicBool::new(false);
        let opts = ReadOptions {
            max_chars: 10_000,
            max_elements: 3, // root + 2 children, 3rd child must trigger truncated=true
            ..Default::default()
        };
        let tree = FakeNode::container(
            NodeKind::ContentContainer,
            vec![
                FakeNode::leaf(NodeKind::TextLeaf, "Alpha"),
                FakeNode::leaf(NodeKind::TextLeaf, "Beta"),
                FakeNode::leaf(NodeKind::TextLeaf, "Gamma"),
            ],
        );
        let res = read_visible_text_with(&GATE_ELCAP, opts, move || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.root = Some(tree);
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::TreeWalk);
        assert!(res.truncated, "element cap must set truncated=true");
        assert!(res.text.contains("Alpha"));
        assert!(res.text.contains("Beta"));
        assert!(!res.text.contains("Gamma"));
        assert_eq!(res.elements_visited, 3);
    }

    #[tokio::test]
    async fn wake_budget_leaves_time_for_walk() {
        static GATE_WAKE: AtomicBool = AtomicBool::new(false);
        let opts = ReadOptions {
            timeout: Duration::from_millis(240),
            wake: true,
            ..Default::default()
        };
        let res = read_visible_text_with(&GATE_WAKE, opts, || {
            let mut s = FakeSource::new(Some("chrome.exe"));
            // Pretend waking wants 5 seconds; wake_deadline must cap it so walk still runs.
            s.wake_delay = Duration::from_secs(5);
            s.root = Some(FakeNode::container(
                NodeKind::ContentContainer,
                vec![FakeNode::leaf(NodeKind::TextLeaf, "AfterBoundedWake")],
            ));
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::TreeWalk);
        assert_eq!(res.text, "AfterBoundedWake");
    }

    #[tokio::test]
    async fn focused_visible_range_wins_and_respects_unicode_char_cap() {
        static GATE_FOCUSED: AtomicBool = AtomicBool::new(false);
        let walked = Arc::new(AtomicBool::new(false));
        let flag = walked.clone();
        let opts = ReadOptions {
            max_chars: 6,
            ..Default::default()
        };
        let res = read_visible_text_with(&GATE_FOCUSED, opts, move || {
            let mut s = FakeSource::new(Some("notepad.exe"));
            s.focused = Some(FocusedRead::Text {
                text: "🚀你好YapYapExtra".into(),
                truncated: false,
            });
            s.walk_called = flag;
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::FocusedVisibleRange);
        assert_eq!(res.text, "🚀你好Yap");
        assert!(res.truncated);
        assert!(!walked.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn timeout_verifies_front_window_for_partial_text_and_drops_when_worker_is_stuck() {
        // 1. Worker hits walk budget, verifies front window, and returns partial text.
        static GATE_PARTIAL: AtomicBool = AtomicBool::new(false);
        let opts = ReadOptions {
            timeout: Duration::from_millis(80),
            ..Default::default()
        };
        let first = tokio::spawn(read_visible_text_with(&GATE_PARTIAL, opts.clone(), || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.root = Some(FakeNode::container(
                NodeKind::ContentContainer,
                vec![
                    FakeNode::leaf(NodeKind::TextLeaf, "PartialVisibleWord")
                        .with_delay(Duration::from_millis(50)),
                    FakeNode::leaf(NodeKind::TextLeaf, "SecondNode")
                        .with_delay(Duration::from_millis(50)),
                    FakeNode::leaf(NodeKind::TextLeaf, "UnreachedWord"),
                ],
            ));
            Some(s)
        }));

        tokio::time::sleep(Duration::from_millis(20)).await;
        let second = read_visible_text_with(&GATE_PARTIAL, opts, || {
            Some(FakeSource::new(Some("notepad.exe")))
        })
        .await;
        assert_eq!(second.how, ReadMethod::SkippedBusy);
        assert!(second.text.is_empty());

        let first_res = first.await.unwrap();
        assert_eq!(first_res.how, ReadMethod::TreeWalk);
        assert!(first_res.text.contains("PartialVisibleWord"));
        assert!(!first_res.text.contains("UnreachedWord"));
        assert!(first_res.truncated);

        // 2. Worker genuinely stuck past timeout + caller grace returns NOTHING (no unverified partial text).
        static GATE_STUCK: AtomicBool = AtomicBool::new(false);
        let stuck_opts = ReadOptions {
            timeout: Duration::from_millis(50),
            ..Default::default()
        };
        let stuck_res = read_visible_text_with(&GATE_STUCK, stuck_opts, || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.root = Some(FakeNode::container(
                NodeKind::ContentContainer,
                vec![
                    FakeNode::leaf(NodeKind::TextLeaf, "UnverifiedPartial"),
                    FakeNode::leaf(NodeKind::TextLeaf, "HungForever")
                        .with_delay(Duration::from_millis(600)),
                ],
            ));
            Some(s)
        })
        .await;
        assert_eq!(stuck_res.how, ReadMethod::TimedOut);
        assert!(stuck_res.text.is_empty());
        assert!(stuck_res.truncated);
    }

    #[tokio::test]
    async fn partial_text_is_dropped_when_the_window_changed_during_the_walk() {
        static GATE: AtomicBool = AtomicBool::new(false);
        let opts = ReadOptions {
            timeout: Duration::from_millis(80),
            ..Default::default()
        };
        let res = read_visible_text_with(&GATE, opts, || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.flip_focus_on_walk = true;
            s.root = Some(FakeNode::container(
                NodeKind::ContentContainer,
                vec![
                    FakeNode::leaf(NodeKind::TextLeaf, "PartialVisibleWord")
                        .with_delay(Duration::from_millis(100)),
                    FakeNode::leaf(NodeKind::TextLeaf, "UnreachedWord"),
                ],
            ));
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::FocusChanged);
        assert!(res.text.is_empty());
    }

    #[test]
    fn a_focused_field_under_a_toolbar_is_no_content_root() {
        use Level::{Area, Chrome, Document, Other, Window};
        let later = Instant::now() + Duration::from_secs(60);
        // The focused element comes first, each next one is its parent.
        let walk = |chain: &[Option<Level>], hops, deadline| {
            content_above(
                0,
                hops,
                deadline,
                |&at| chain[at],
                |&at| (at + 1 < chain.len()).then_some(at + 1),
            )
        };
        let up = |chain: &[Level]| {
            let chain: Vec<_> = chain.iter().copied().map(Some).collect();
            walk(&chain, 32, later)
        };
        assert_eq!(up(&[Other, Area, Chrome, Window]), Err(()));
        assert_eq!(up(&[Chrome, Window]), Err(()));
        assert_eq!(up(&[Other, Area, Area, Window]), Ok(Some(1)));
        assert_eq!(up(&[Other, Area, Document]), Ok(Some(2)));
        assert_eq!(up(&[Other, Window]), Ok(None));
        // A parent that can't be looked up is not the top of the window.
        assert_eq!(up(&[Other, Area]), Err(()));
        // Nor is anything else that leaves the way up unknown.
        assert_eq!(walk(&[Some(Area), None, Some(Window)], 32, later), Err(()));
        assert_eq!(walk(&[Some(Area), Some(Window)], 1, later), Err(()));
        assert_eq!(
            walk(&[Some(Area), Some(Window)], 32, Instant::now()),
            Err(())
        );
    }

    #[test]
    fn without_a_first_window_to_compare_the_text_is_dropped() {
        let equal = |a: &u8, b: &u8| a == b;
        assert!(same_window(Some(&1), Some(1), equal));
        assert!(!same_window(Some(&1), Some(2), equal));
        assert!(!same_window(None, Some(1), equal));
        assert!(!same_window(Some(&1), None, equal));
        assert!(!same_window(None::<&u8>, None, equal));
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn text_scrolled_out_of_a_scroll_area_or_page_is_not_read() {
        let at = |mut node: FakeNode, y: f64, height: f64| {
            node.frame = Some(rect(0.0, y, 800.0, height));
            node
        };
        let cutting = |mut node: FakeNode| {
            node.cuts = true;
            node
        };
        let line = |text: &str, y: f64| at(FakeNode::leaf(NodeKind::TextLeaf, text), y, 20.0);
        // A page taller than the scroll area that holds it, under a header. All
        // of these lines are inside the 600-high window.
        let page = cutting(at(
            FakeNode::container(
                NodeKind::ContentContainer,
                vec![
                    line("scrolled above", 40.0),
                    line("in view", 200.0),
                    line("below the fold", 500.0),
                ],
            ),
            -100.0,
            2000.0,
        ));
        let area = cutting(at(
            FakeNode::container(NodeKind::ContentContainer, vec![page]),
            100.0,
            300.0,
        ));
        let root = FakeNode::container(NodeKind::Container, vec![line("header", 40.0), area]);
        let mut source = FakeSource::new(Some("app.exe"));
        source.root = Some(root);
        let options = ReadOptions::default();
        let started = Instant::now();
        let read = run_source_sync(
            source,
            &options,
            started,
            started + options.timeout,
            &TextCollector::new(options.max_chars, options.max_elements),
        );
        assert_eq!(read.text, "header\nin view");

        assert!(!out_of_view(None, Some(rect(0.0, 900.0, 1.0, 1.0))));
        assert!(!out_of_view(Some(rect(0.0, 0.0, 1.0, 1.0)), None));
        assert!(out_of_view(
            Some(rect(0.0, 0.0, 800.0, 600.0)),
            Some(rect(10.0, 10.0, 0.0, 20.0))
        ));
    }

    fn read_tree(root: FakeNode) -> String {
        let mut source = FakeSource::new(Some("app.exe"));
        source.root = Some(root);
        let options = ReadOptions::default();
        let started = Instant::now();
        run_source_sync(
            source,
            &options,
            started,
            started + options.timeout,
            &TextCollector::new(options.max_chars, options.max_elements),
        )
        .text
    }

    fn framed(mut node: FakeNode, y: f64, height: f64) -> FakeNode {
        node.frame = Some(rect(0.0, y, 800.0, height));
        node
    }

    fn line(text: &str, y: f64) -> FakeNode {
        framed(FakeNode::leaf(NodeKind::TextLeaf, text), y, 20.0)
    }

    fn group(children: Vec<FakeNode>) -> FakeNode {
        FakeNode::container(NodeKind::Container, children)
    }

    fn page(children: Vec<FakeNode>) -> FakeNode {
        let mut node = FakeNode::container(NodeKind::ContentContainer, children);
        node.web_area = true;
        node.cuts = true;
        framed(node, 0.0, 600.0)
    }

    #[test]
    fn a_label_that_says_it_is_empty_is_still_read() {
        let reply = || Some("text present".to_string());
        assert_eq!(label_text(Some(0), reply), reply());
        assert_eq!(label_text(None, reply), reply());
        let limit = MAX_WHOLE_TEXT_FALLBACK_CHARS as isize;
        assert_eq!(label_text(Some(limit), reply), reply());
        assert_eq!(
            label_text(Some(limit + 1), || panic!("too long to ask for")),
            None
        );
        assert_eq!(label_text(Some(0), || None), None);
    }

    #[test]
    fn text_scrolled_out_of_a_box_in_a_page_is_not_read() {
        // A scrolling box is a plain group. All of this is inside the page.
        let scrolling = || {
            framed(
                group(vec![
                    line("shown in box", 110.0),
                    line("scrolled out", 400.0),
                ]),
                100.0,
                60.0,
            )
        };
        let after = line("after box", 200.0);
        assert_eq!(
            read_tree(group(vec![page(vec![scrolling(), after])])),
            "shown in box\nafter box"
        );
        // It holds further down than the box's own children.
        let nested = framed(group(vec![group(vec![line("deep", 400.0)])]), 100.0, 60.0);
        assert_eq!(read_tree(page(vec![nested, line("kept", 20.0)])), "kept");
        // A frame without a size cuts nothing.
        let mut root = page(vec![line("under a flat root", 400.0)]);
        root.frame = Some(rect(0.0, 100.0, 0.0, 0.0));
        root.cuts = false;
        assert_eq!(read_tree(root), "under a flat root");
        // Outside a page an element's frame cuts nothing, as before.
        assert_eq!(
            read_tree(group(vec![scrolling()])),
            "shown in box\nscrolled out"
        );
    }

    #[test]
    fn a_sliver_in_a_page_gives_no_text() {
        // Chromium squeezes a scrolled-out line against the edge of its box.
        let squeezed =
            |text: &str| framed(group(vec![framed(line(text, 0.0), 159.0, 1.0)]), 159.0, 1.0);
        let scrolling = framed(
            group(vec![line("shown", 110.0), squeezed("scrolled out")]),
            100.0,
            60.0,
        );
        assert_eq!(read_tree(page(vec![scrolling])), "shown");
        // A thin wrapper cuts nothing: what it holds is judged by its own size.
        let thin = framed(group(vec![line("held by a thin one", 300.0)]), 100.0, 1.0);
        assert_eq!(read_tree(page(vec![thin])), "held by a thin one");
        // Outside a page nothing changes.
        assert_eq!(read_tree(group(vec![squeezed("native")])), "native");
    }

    #[test]
    fn a_window_with_a_web_page_gives_only_the_page() {
        let window = |children| FakeNode::container(NodeKind::Window, children);
        let banner = |text: &str| group(vec![FakeNode::leaf(NodeKind::TextLeaf, text)]);
        let with =
            |middle: FakeNode| window(vec![banner("before"), group(vec![middle]), banner("after")]);
        let text = || FakeNode::leaf(NodeKind::TextLeaf, "in page");
        assert_eq!(read_tree(with(page(vec![text()]))), "in page");
        // A page with nothing in it yet leaves nothing.
        assert_eq!(read_tree(with(page(Vec::new()))), "");
        // Two pages are both kept.
        let two = window(vec![
            page(vec![text()]),
            banner("between"),
            page(vec![FakeNode::leaf(NodeKind::TextLeaf, "second page")]),
        ]);
        assert_eq!(read_tree(two), "in page\nsecond page");
        // Without a web page everything is read, as before.
        assert_eq!(
            read_tree(with(group(vec![text()]))),
            "before\nin page\nafter"
        );
    }

    #[test]
    fn a_missing_subrole_the_batch_calls_an_error_is_asked_about_again() {
        let never = || -> Option<(String, Option<String>)> { panic!("asked again") };
        let group = || Ok::<_, i32>("AXGroup".to_string());
        let plain = Some(("AXGroup".to_string(), None));
        for none in [AX_UNSUPPORTED, AX_NO_VALUE] {
            assert_eq!(role_and_subrole(group(), Err(none), never), plain);
        }
        // -25200 is a plain failure; the single call says what is really there.
        assert_eq!(
            role_and_subrole(group(), Err(-25200), || plain.clone()),
            plain
        );
        assert_eq!(
            role_and_subrole(Err(-25200), Err(-25200), || plain.clone()),
            plain
        );
        assert_eq!(role_and_subrole(group(), Err(-25200), || None), None);
        assert_eq!(role_and_subrole(Err(-25204), group(), || None), None);
        // A password field, however it is found out.
        let secure = || Ok("AXSecureTextField".to_string());
        assert_eq!(role_and_subrole(secure(), Err(AX_NO_VALUE), never), None);
        assert_eq!(role_and_subrole(group(), secure(), never), None);
        assert_eq!(
            role_and_subrole(group(), Err(-25200), || {
                Some(("AXTextField".into(), Some("AXSecureTextField".into())))
            }),
            None
        );
    }

    #[test]
    fn finders_main_window_is_not_read_without_focus() {
        assert!(!main_window_will_do(Some("com.apple.finder")));
        assert!(main_window_will_do(Some("com.apple.textedit")));
    }

    #[test]
    fn a_private_app_has_no_window_asked_about() {
        for id in [
            "com.1password.1password",
            "com.apple.keychainaccess",
            "com.apple.Passwords",
            "com.jingxuan-zhang.yapyap",
            "com.jingxuan-zhang.yapyap.dev",
        ] {
            assert!(!may_ask_windows(Some(id)), "{id}");
        }
        assert!(!may_ask_windows(None));
        assert!(may_ask_windows(Some("com.apple.textedit")));
    }

    #[test]
    fn only_an_element_without_visible_ranges_has_its_short_whole_text_read() {
        let never = |_: usize| -> Option<String> { panic!("the whole text was asked for") };
        let shown = |text: &str| Visible::Text(text.into(), false);
        // Scrolled to blank lines, or nothing in view: nothing is read.
        assert_eq!(visible_or_short(shown("\n\n   \n"), 100, never), None);
        assert_eq!(visible_or_short(shown(""), 100, never), None);
        assert_eq!(visible_or_short(Visible::Unreadable, 100, never), None);
        assert_eq!(
            visible_or_short(shown("in view"), 100, never),
            Some(("in view".into(), false))
        );

        // Without visible ranges, what a provider would return for `ask` units.
        let whole = |text: String| {
            move |ask: usize| {
                let units: Vec<u16> = text.encode_utf16().take(ask).collect();
                Some(String::from_utf16_lossy(&units))
            }
        };
        let limit = MAX_WHOLE_TEXT_FALLBACK_CHARS;
        let read = |text: String| visible_or_short(Visible::NoRanges, 20_000, whole(text));
        assert_eq!(read("a".repeat(limit)).unwrap().0.len(), limit);
        assert_eq!(read("a".repeat(limit + 1)), None);
        // A character outside the basic plane takes two units.
        assert_eq!(
            read("\u{1F600}".repeat(limit / 2)).unwrap().0.len(),
            limit * 2
        );
        assert_eq!(read("\u{1F600}".repeat(limit / 2 + 1)), None);
        assert_eq!(read("\u{1F600}".repeat(limit * 3)), None);
    }

    #[test]
    fn long_labels_and_unbounded_visible_ranges_are_not_read() {
        let label = MAX_WHOLE_TEXT_FALLBACK_CHARS as isize;
        assert!(label_fits(1) && label_fits(label));
        assert!(!label_fits(0) && !label_fits(label + 1));

        let screen = DEFAULT_MAX_CHARS as isize;
        assert_eq!(visible_length(300, 1_000), Some(300));
        assert_eq!(visible_length(screen, 1_000), Some(1_000));
        assert_eq!(visible_length(screen + 1, 1_000), None);
    }

    #[tokio::test]
    async fn skips_both_released_and_dev_yapyap_builds() {
        for app in [
            "yapyap.exe",
            "YapYap.exe",
            "yapyap-dev.exe",
            "YapYap Dev.exe",
            "com.jingxuan-zhang.yapyap",
            "com.jingxuan-zhang.yapyap.dev",
        ] {
            static GATE_YAPYAP: AtomicBool = AtomicBool::new(false);
            let called = Arc::new(AtomicBool::new(false));
            let flag = called.clone();
            let id = app.to_owned();
            let res = read_visible_text_with(&GATE_YAPYAP, ReadOptions::default(), move || {
                let mut s = FakeSource::new(Some(&id));
                s.walk_called = flag;
                Some(s)
            })
            .await;
            assert_eq!(res.how, ReadMethod::SkippedSelf, "app={app}");
            assert!(res.text.is_empty());
            assert!(!called.load(Ordering::SeqCst));
        }
    }

    #[tokio::test]
    async fn skips_window_title_element_direct_static_text_and_matching_title() {
        static GATE_TITLE: AtomicBool = AtomicBool::new(false);
        let tree = FakeNode::container(
            NodeKind::Window,
            vec![
                // Direct AXStaticText child of AXWindow (AppKit window title).
                FakeNode::leaf(NodeKind::TextLeaf, "SecretDocumentName.rs"),
                // AXTitleUIElement marked as Chrome.
                FakeNode::leaf(NodeKind::Chrome, "TitleElementText"),
                // Nested content container containing both a duplicate of the window
                // title and actual document content.
                FakeNode::container(
                    NodeKind::ContentContainer,
                    vec![
                        FakeNode::leaf(NodeKind::TextLeaf, "SecretDocumentName.rs"),
                        FakeNode::leaf(NodeKind::TextLeaf, "ActualDocumentBody"),
                    ],
                ),
            ],
        )
        .with_text("SecretDocumentName.rs");

        let res = read_visible_text_with(&GATE_TITLE, ReadOptions::default(), move || {
            let mut s = FakeSource::new(Some("com.apple.textedit"));
            s.title = Some("SecretDocumentName.rs".into());
            s.root = Some(tree);
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::TreeWalk);
        assert_eq!(res.text, "ActualDocumentBody");
        assert!(!res.text.contains("SecretDocumentName"));
        assert!(!res.text.contains("TitleElementText"));
    }

    #[tokio::test]
    async fn queued_children_count_against_element_limit() {
        static GATE_QUEUE: AtomicBool = AtomicBool::new(false);
        let copied = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let copied_clone = copied.clone();
        // Root has 4 container children, each with 10 leaves. With max_elements = 5,
        // enqueuing root (1) + 4 children fills the budget; descending into those
        // containers must NOT copy another 4*4 children.
        let tree = FakeNode::container(
            NodeKind::ContentContainer,
            (0..4)
                .map(|i| {
                    FakeNode::container(
                        NodeKind::Container,
                        (0..10)
                            .map(|j| FakeNode::leaf(NodeKind::TextLeaf, &format!("Leaf{i}_{j}")))
                            .collect(),
                    )
                })
                .collect(),
        );
        let opts = ReadOptions {
            max_elements: 5,
            ..Default::default()
        };
        let res = read_visible_text_with(&GATE_QUEUE, opts, move || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.root = Some(tree);
            s.children_copied = copied_clone;
            Some(s)
        })
        .await;
        assert!(res.truncated);
        assert!(res.elements_visited <= 5);
        // 4 real children + at most 4 1-element probes = 8 (never 4 + 40).
        assert!(copied.load(Ordering::SeqCst) <= 8);
    }

    #[test]
    fn debug_output_never_includes_screen_text() {
        let sample = ScreenText {
            text: "PRIVATE_SCREEN_SENTENCE_NEVER_LOG".into(),
            took: Duration::from_millis(12),
            truncated: false,
            how: ReadMethod::TreeWalk,
            elements_visited: 4,
        };
        let formatted = format!("{sample:?}");
        assert!(!formatted.contains("PRIVATE_SCREEN_SENTENCE_NEVER_LOG"));
        assert!(formatted.contains("text_chars: 33"));
    }

    #[test]
    fn claim_process_wake_keys_on_pid_plus_start_time_and_bounds_cache() {
        let woken = Mutex::new(VecDeque::new());
        assert!(!claim_wake_in(
            &woken,
            ProcessKey {
                pid: 0,
                start_time: 1
            }
        ));
        let k1 = ProcessKey {
            pid: 4242,
            start_time: 100,
        };
        let k1_reused = ProcessKey {
            pid: 4242,
            start_time: 200,
        };
        assert!(claim_wake_in(&woken, k1));
        assert!(!claim_wake_in(&woken, k1));
        // Same PID with a new process start time counts as a new process.
        assert!(claim_wake_in(&woken, k1_reused));
        assert!(!claim_wake_in(&woken, k1_reused));

        for i in 0..(MAX_WOKEN_PROCESSES + 10) {
            assert!(claim_wake_in(
                &woken,
                ProcessKey {
                    pid: 10_000 + i as u32,
                    start_time: i as u64,
                }
            ));
        }
        assert_eq!(woken.lock().unwrap().len(), MAX_WOKEN_PROCESSES);
        // Oldest entries were evicted so k1 can be claimed again.
        assert!(claim_wake_in(&woken, k1));
    }

    #[tokio::test]
    async fn skipped_self_error_propagates_without_reading() {
        static GATE_SELF: AtomicBool = AtomicBool::new(false);
        let res =
            read_visible_text_result::<FakeSource, _>(&GATE_SELF, ReadOptions::default(), || {
                Err(ReadMethod::SkippedSelf)
            })
            .await;
        assert_eq!(res.how, ReadMethod::SkippedSelf);
        assert!(res.text.is_empty());
    }
}
