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
/// Default overall time limit for a screen read.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(400);
/// Default maximum accessibility elements visited during a window walk.
pub const DEFAULT_MAX_ELEMENTS: usize = 2_000;
/// Maximum tree depth during a content walk.
pub(crate) const MAX_WALK_DEPTH: usize = 32;
/// Maximum lines kept when falling back without a visible range (e.g., terminal scrollback).
pub(crate) const FALLBACK_MAX_LINES: usize = 60;
/// Maximum characters kept when falling back without a visible range.
pub(crate) const FALLBACK_MAX_CHARS: usize = 4_000;

/// Single-flight gate so at most one screen read runs at a time.
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// Maximum Chromium/Electron PIDs remembered for wake-once-per-process tracking.
const MAX_WOKEN_PIDS: usize = 64;
#[cfg_attr(
    not(any(windows, target_os = "macos", test)),
    allow(dead_code) // Unsupported stub never wakes Chromium/Electron processes.
)]
static WOKEN_PIDS: Mutex<VecDeque<u32>> = Mutex::new(VecDeque::new());

fn claim_wake_in(woken: &Mutex<VecDeque<u32>>, pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let Ok(mut guard) = woken.lock() else {
        return false;
    };
    if guard.contains(&pid) {
        return false;
    }
    while guard.len() >= MAX_WOKEN_PIDS {
        guard.pop_front();
    }
    guard.push_back(pid);
    true
}

/// Records a Chromium/Electron wake attempt for `pid`, returning `true` only on
/// the first wake for that process during this YapYap run.
#[cfg_attr(
    not(any(windows, target_os = "macos", test)),
    allow(dead_code) // Unsupported stub never wakes Chromium/Electron processes.
)]
pub(crate) fn claim_process_wake(pid: u32) -> bool {
    claim_wake_in(&WOKEN_PIDS, pid)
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadOptions {
    pub max_chars: usize,
    pub timeout: Duration,
    pub max_elements: usize,
    /// When `true`, explicitly wakes lazy Chromium/Electron accessibility trees.
    /// Once woken, Chromium keeps accessibility enabled for that process.
    pub wake: bool,
}

impl Default for ReadOptions {
    fn default() -> Self {
        Self {
            max_chars: DEFAULT_MAX_CHARS,
            timeout: DEFAULT_TIMEOUT,
            max_elements: DEFAULT_MAX_ELEMENTS,
            wake: false,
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
}

impl NodeInfo {
    pub(crate) fn skip(kind: NodeKind) -> Self {
        Self {
            kind,
            text: None,
            stop_descending: true,
        }
    }

    pub(crate) fn container(kind: NodeKind) -> Self {
        Self {
            kind,
            text: None,
            stop_descending: false,
        }
    }

    pub(crate) fn leaf(kind: NodeKind, text: String, truncated: bool) -> Self {
        Self {
            kind,
            text: Some((text, truncated)),
            stop_descending: true,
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

    pub(crate) fn remaining_elements(&self) -> usize {
        self.inner
            .lock()
            .map(|b| b.max_elements.saturating_sub(b.elements_visited))
            .unwrap_or(0)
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

    pub(crate) fn snapshot(&self) -> (String, usize, bool) {
        let Ok(buf) = self.inner.lock() else {
            return (String::new(), 0, true);
        };
        (buf.text.clone(), buf.elements_visited, buf.truncated)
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

    /// Inspects one node, returning its coarse kind and any visible text.
    /// Must return `NodeKind::SecureOrUnknown` on failed/timed-out security or
    /// role queries (fail-closed), and `NodeKind::Chrome` for title bars, tab
    /// strips, toolbars, menu bars, status bars, bookmarks, and address bars.
    fn inspect_node(
        &mut self,
        node: &Self::Node,
        is_root: bool,
        remaining_chars: usize,
        deadline: Instant,
    ) -> NodeInfo;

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

/// Keeps the last `max_chars` Unicode scalar values of `text`.
pub(crate) fn truncate_tail(text: &str, max_chars: usize) -> (String, bool) {
    if max_chars == 0 {
        return (String::new(), !text.is_empty());
    }
    let total = text.chars().count();
    if total <= max_chars {
        return (text.to_owned(), false);
    }
    let skip = total - max_chars;
    let start_byte = text
        .char_indices()
        .nth(skip)
        .map_or(text.len(), |(idx, _)| idx);
    (text[start_byte..].to_owned(), true)
}

/// Keeps at most the last `max_lines` lines and at most `max_chars` characters
/// (used when a terminal/editor exposes no visible range so off-screen
/// scrollback is capped to roughly the last screenful).
pub(crate) fn truncate_last_screenful(
    text: &str,
    max_lines: usize,
    max_chars: usize,
) -> (String, bool) {
    if max_lines == 0 || max_chars == 0 {
        return (String::new(), !text.is_empty());
    }
    let lines: Vec<&str> = text.lines().collect();
    let (slice, lines_cut) = if lines.len() > max_lines {
        (&lines[lines.len() - max_lines..], true)
    } else {
        (&lines[..], false)
    };
    let joined = slice.join("\n");
    let (tail, chars_cut) = truncate_tail(&joined, max_chars);
    (tail, lines_cut || chars_cut)
}

/// Shared bounded DFS over a `ScreenTextSource` tree. Prunes chrome, offscreen,
/// and secure/unknown subtrees; never reads window titles; reports
/// `truncated = true` whenever the element cap, char cap, or deadline stops
/// traversal early.
pub(crate) fn walk_source_tree<S: ScreenTextSource>(
    source: &mut S,
    root: S::Node,
    deadline: Instant,
    sink: &TextCollector,
) {
    let mut stack: Vec<(S::Node, usize, bool)> = Vec::with_capacity(64);
    stack.push((root, 0, true));

    while let Some((node, depth, is_root)) = stack.pop() {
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

        let info = source.inspect_node(&node, is_root, remaining_chars, deadline);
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
                if let Some((text, cut)) = info.text {
                    if cut {
                        sink.mark_truncated();
                    }
                    if !text.trim().is_empty() && !sink.push_chunk(&text) {
                        // Character cap reached.
                        break;
                    }
                }
            }
        }

        if info.stop_descending || depth >= MAX_WALK_DEPTH {
            continue;
        }

        let remaining_elements = sink.remaining_elements();
        if remaining_elements == 0 {
            // We cannot visit any children of this node; probe if at least one
            // child exists so hitting the exact element cap sets `truncated`.
            let (probe, capped) = source.children(&node, 1, deadline);
            if capped || !probe.is_empty() {
                sink.mark_truncated();
            }
            break;
        }

        let (children, capped) = source.children(&node, remaining_elements, deadline);
        if capped {
            sink.mark_truncated();
        }
        for child in children.into_iter().rev() {
            stack.push((child, depth + 1, false));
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
    if !source.has_permission() {
        return ScreenText::empty(ReadMethod::NoPermission, started.elapsed());
    }
    if source.is_shell_or_desktop() {
        return ScreenText::empty(ReadMethod::SkippedShell, started.elapsed());
    }
    let Some(app_id) = source.app_id() else {
        return ScreenText::empty(ReadMethod::SkippedUnknownApp, started.elapsed());
    };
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
        walk_source_tree(&mut source, root, deadline, collector);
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

    match tokio::time::timeout(options.timeout, rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => ScreenText::empty(ReadMethod::Unavailable, started.elapsed()),
        Err(_) => {
            let (text, elements_visited, _) = collector.snapshot();
            let how = if text.is_empty() {
                ReadMethod::TimedOut
            } else {
                ReadMethod::TreeWalk
            };
            ScreenText {
                text,
                took: started.elapsed(),
                truncated: true,
                how,
                elements_visited,
            }
        }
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
    }

    impl FakeNode {
        fn container(kind: NodeKind, children: Vec<FakeNode>) -> Self {
            Self {
                kind,
                text: None,
                delay: Duration::ZERO,
                children,
            }
        }

        fn leaf(kind: NodeKind, text: &str) -> Self {
            Self {
                kind,
                text: Some(text.to_owned()),
                delay: Duration::ZERO,
                children: Vec::new(),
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
        still_front: Arc<AtomicBool>,
        flip_focus_on_walk: bool,
        focused: Option<FocusedRead>,
        root: Option<FakeNode>,
        wake_delay: Duration,
        walk_called: Arc<AtomicBool>,
    }

    impl FakeSource {
        fn new(app: Option<&str>) -> Self {
            Self {
                permission: true,
                shell: false,
                app: app.map(str::to_owned),
                still_front: Arc::new(AtomicBool::new(true)),
                flip_focus_on_walk: false,
                focused: None,
                root: None,
                wake_delay: Duration::ZERO,
                walk_called: Arc::new(AtomicBool::new(false)),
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
            _is_root: bool,
            _remaining_chars: usize,
            _deadline: Instant,
        ) -> NodeInfo {
            if !node.delay.is_zero() {
                std::thread::sleep(node.delay);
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
                    },
                    None => NodeInfo::container(kind),
                },
            }
        }

        fn children(
            &mut self,
            node: &FakeNode,
            max_children: usize,
            _deadline: Instant,
        ) -> (Vec<FakeNode>, bool) {
            let capped = node.children.len() > max_children;
            (
                node.children.iter().take(max_children).cloned().collect(),
                capped,
            )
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
    async fn timeout_returns_partial_text_promptly_and_blocks_concurrent_read() {
        static GATE_SLOW: AtomicBool = AtomicBool::new(false);
        let opts = ReadOptions {
            timeout: Duration::from_millis(90),
            ..Default::default()
        };
        let first = tokio::spawn(read_visible_text_with(&GATE_SLOW, opts.clone(), || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.root = Some(FakeNode::container(
                NodeKind::ContentContainer,
                vec![
                    FakeNode::leaf(NodeKind::TextLeaf, "PartialVisibleWord"),
                    FakeNode::leaf(NodeKind::TextLeaf, "TooSlowWord")
                        .with_delay(Duration::from_millis(250)),
                ],
            ));
            Some(s)
        }));

        tokio::time::sleep(Duration::from_millis(25)).await;
        let second = read_visible_text_with(&GATE_SLOW, opts, || {
            Some(FakeSource::new(Some("notepad.exe")))
        })
        .await;
        assert_eq!(second.how, ReadMethod::SkippedBusy);
        assert!(second.text.is_empty());

        let first_res = first.await.unwrap();
        assert_eq!(first_res.how, ReadMethod::TreeWalk);
        assert_eq!(first_res.text, "PartialVisibleWord");
        assert!(first_res.truncated);
        assert!(first_res.took < Duration::from_millis(240));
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
    fn truncate_last_screenful_caps_lines_and_chars() {
        let lines: Vec<String> = (1..=100).map(|i| format!("line-{i:03}")).collect();
        let big = lines.join("\n");
        let (screenful, cut) =
            truncate_last_screenful(&big, FALLBACK_MAX_LINES, FALLBACK_MAX_CHARS);
        assert!(cut);
        assert_eq!(screenful.lines().count(), FALLBACK_MAX_LINES);
        assert!(screenful.starts_with("line-041"));
        assert!(screenful.ends_with("line-100"));

        // Also enforces char cap when lines are huge.
        let long_line = "x".repeat(6_000);
        let (clamped, cut2) =
            truncate_last_screenful(&long_line, FALLBACK_MAX_LINES, FALLBACK_MAX_CHARS);
        assert!(cut2);
        assert_eq!(clamped.chars().count(), FALLBACK_MAX_CHARS);
    }

    #[test]
    fn claim_process_wake_wakes_each_pid_at_most_once_and_bounds_cache() {
        let woken = Mutex::new(VecDeque::new());
        assert!(!claim_wake_in(&woken, 0));
        assert!(claim_wake_in(&woken, 4242));
        assert!(!claim_wake_in(&woken, 4242));
        assert!(claim_wake_in(&woken, 4243));
        assert!(!claim_wake_in(&woken, 4243));
        for pid in 100..200 {
            assert!(claim_wake_in(&woken, pid));
        }
        assert!(woken.lock().unwrap().len() <= MAX_WOKEN_PIDS);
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
