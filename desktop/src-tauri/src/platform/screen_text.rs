//! Bounded, non-blocking reader for visible text in the frontmost window.
//!
//! Enforces privacy and resource invariants in one shared place:
//! - Never runs two reads at once (single-flight guard).
//! - Never blocks the caller's thread or the main thread.
//! - Refuses unknown apps, YapYap itself, apps on `correction_watch::private_app`,
//!   and password/secure fields.
//! - Enforces character, element, and overall wall-clock limits, returning
//!   whatever partial text was already collected if the deadline expires.
//! - Redacts screen text from `Debug` output so nothing read can leak into logs
//!   or error messages.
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

/// Single-flight gate so at most one screen read runs at a time.
#[allow(dead_code)] // Step 1 (HAN-69): wired into dictation in Step 2.
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // Step 1 (HAN-69): some variants are platform-specific or used in Step 2.
pub enum ReadMethod {
    FocusedVisibleRange,
    TreeWalk,
    SkippedPrivateApp,
    SkippedUnknownApp,
    SkippedPassword,
    SkippedBusy,
    NoPermission,
    Unavailable,
    TimedOut,
    Empty,
}

impl ReadMethod {
    #[allow(dead_code)] // Step 1 (HAN-69): used by measurement reports and Step 2.
    pub fn as_str(self) -> &'static str {
        match self {
            ReadMethod::FocusedVisibleRange => "focused_visible_range",
            ReadMethod::TreeWalk => "tree_walk",
            ReadMethod::SkippedPrivateApp => "skipped_private_app",
            ReadMethod::SkippedUnknownApp => "skipped_unknown_app",
            ReadMethod::SkippedPassword => "skipped_password",
            ReadMethod::SkippedBusy => "skipped_busy",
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

    pub(crate) fn remaining_chars(&self) -> usize {
        self.inner
            .lock()
            .map(|b| b.max_chars.saturating_sub(b.char_count))
            .unwrap_or(0)
    }

    pub(crate) fn is_full(&self) -> bool {
        self.inner
            .lock()
            .map(|b| b.char_count >= b.max_chars || b.elements_visited >= b.max_elements)
            .unwrap_or(true)
    }

    #[allow(dead_code)] // Step 1 (HAN-69): used by platform backends on timeout/cap.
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
            return !self.is_full();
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

/// Platform accessibility backend trait so privacy rules, caps, timeouts,
/// password skipping, and concurrency are testable with deterministic fakes.
pub(crate) trait ScreenTextSource: Send + 'static {
    fn has_permission(&self) -> bool;
    fn app_id(&self) -> Option<String>;
    fn read_focused(&mut self, max_chars: usize, deadline: Instant) -> FocusedRead;
    fn walk_window(&mut self, options: &ReadOptions, deadline: Instant, sink: &TextCollector);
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

/// Keeps the last `max_chars` Unicode scalar values of `text` (used for
/// terminal scrollback so recent output is preserved).
#[allow(dead_code)] // Step 1 (HAN-69): used on macOS terminals and fallback DocumentRange.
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

struct InFlightGuard(&'static AtomicBool);
impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Reads visible text from the frontmost window asynchronously. Never blocks
/// the caller's thread or the main thread, and never runs two reads at once.
#[allow(dead_code)] // Step 1 (HAN-69): wired into dictation in Step 2.
pub async fn read_visible_text(options: ReadOptions) -> ScreenText {
    let opts_for_factory = options.clone();
    read_visible_text_with(&IN_FLIGHT, options, move || {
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

    source.walk_window(options, deadline, collector);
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

pub(crate) async fn read_visible_text_with<S, F>(
    gate: &'static AtomicBool,
    options: ReadOptions,
    factory: F,
) -> ScreenText
where
    S: ScreenTextSource,
    F: FnOnce() -> Option<S> + Send + 'static,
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
                Some(source) => run_source_sync(
                    source,
                    &worker_options,
                    started,
                    deadline,
                    &worker_collector,
                ),
                None => ScreenText::empty(ReadMethod::Unavailable, started.elapsed()),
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

    struct FakeSource {
        permission: bool,
        app: Option<String>,
        focused: Option<FocusedRead>,
        elements: Vec<(bool, String, Duration)>, // (is_password, text, delay_per_element)
        walk_called: Arc<AtomicBool>,
    }

    impl FakeSource {
        fn new(app: Option<&str>) -> Self {
            Self {
                permission: true,
                app: app.map(str::to_owned),
                focused: None,
                elements: Vec::new(),
                walk_called: Arc::new(AtomicBool::new(false)),
            }
        }
    }

    impl ScreenTextSource for FakeSource {
        fn has_permission(&self) -> bool {
            self.permission
        }

        fn app_id(&self) -> Option<String> {
            self.app.clone()
        }

        fn read_focused(&mut self, _max_chars: usize, _deadline: Instant) -> FocusedRead {
            self.focused.take().unwrap_or(FocusedRead::Unavailable)
        }

        fn walk_window(&mut self, _options: &ReadOptions, deadline: Instant, sink: &TextCollector) {
            self.walk_called.store(true, Ordering::SeqCst);
            for (is_password, text, delay) in &self.elements {
                if Instant::now() >= deadline || sink.is_full() {
                    sink.mark_truncated();
                    break;
                }
                if !delay.is_zero() {
                    std::thread::sleep(*delay);
                }
                if !sink.record_element() {
                    break;
                }
                if *is_password {
                    continue;
                }
                if !sink.push_chunk(text) {
                    break;
                }
            }
        }
    }

    #[tokio::test]
    async fn skips_unknown_apps_and_private_apps_without_reading() {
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
            s.elements
                .push((false, "ShouldNotBeWalked".into(), Duration::ZERO));
            s.walk_called = flag;
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::SkippedPassword);
        assert!(res.text.is_empty());
        assert!(!walked.load(Ordering::SeqCst));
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
    async fn tree_walk_skips_passwords_and_enforces_char_and_element_caps() {
        static GATE_WALK: AtomicBool = AtomicBool::new(false);
        let opts = ReadOptions {
            max_chars: 20,
            max_elements: 3,
            ..Default::default()
        };
        let res = read_visible_text_with(&GATE_WALK, opts, || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.elements = vec![
                (false, "GraphQL".into(), Duration::ZERO),
                (true, "TopSecretPassword".into(), Duration::ZERO),
                (false, "liveTranscription.ts".into(), Duration::ZERO),
                (false, "NeverVisitedFourth".into(), Duration::ZERO),
            ];
            Some(s)
        })
        .await;
        assert_eq!(res.how, ReadMethod::TreeWalk);
        assert!(res.truncated);
        assert!(res.text.contains("GraphQL"));
        assert!(!res.text.contains("TopSecretPassword"));
        assert!(!res.text.contains("NeverVisitedFourth"));
        assert!(res.text.chars().count() <= 20);
        assert!(res.elements_visited <= 3);
    }

    #[tokio::test]
    async fn timeout_returns_partial_text_promptly_and_blocks_concurrent_read() {
        static GATE_SLOW: AtomicBool = AtomicBool::new(false);
        let opts = ReadOptions {
            timeout: Duration::from_millis(80),
            ..Default::default()
        };
        let first = tokio::spawn(read_visible_text_with(&GATE_SLOW, opts.clone(), || {
            let mut s = FakeSource::new(Some("code.exe"));
            s.elements = vec![
                (false, "PartialVisibleWord".into(), Duration::ZERO),
                (false, "TooSlowWord".into(), Duration::from_millis(250)),
            ];
            Some(s)
        }));

        // Give the first worker a moment to start and hold GATE_SLOW.
        tokio::time::sleep(Duration::from_millis(20)).await;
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
        assert!(first_res.took < Duration::from_millis(220));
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
    fn truncate_tail_preserves_recent_unicode_text() {
        let (tail, cut) = truncate_tail("old history\n你好YapYap", 8);
        assert!(cut);
        assert_eq!(tail, "你好YapYap");
    }
}
