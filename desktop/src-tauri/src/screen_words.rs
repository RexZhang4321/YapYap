//! Picks unusual, dictation-worthy words (identifiers, file names, acronyms,
//! proper names and rare technical words) from on-screen text, entirely on the
//! device. Strips secrets and personal data conservatively: when in doubt, a
//! token is left out. Keeps picked words per dictation in native memory only.
use crate::personalization::{is_common, valid_term, COMMON};
use crate::platform::screen_text::{ReadMethod, ReadOptions, ScreenText};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use tokio::sync::watch;

/// Maximum words picked from the screen for a single dictation.
pub const MAX_SCREEN_WORDS: usize = 40;
/// Maximum Unicode scalar values allowed in a single picked screen word.
pub const MAX_SCREEN_WORD_CHARS: usize = 40;
/// Fixed upper bound on how many dictation sessions keep screen words in memory.
const MAX_HELD_SESSIONS: usize = 8;

/// Maximum unique candidate keys tracked during a single scan, keeping sorting
/// bounded even on adversarial 200,000-character inputs.
const MAX_CANDIDATES: usize = 8_192;

fn is_disallowed_unicode(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200b}'..='\u{200f}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}'
                | '\u{feff}'
        )
}

/// Strict single-word validator applied before any screen word can enter
/// transcription keywords or model instructions. Prevents multi-word sentences,
/// line breaks, prompt-injection delimiters, invisible bidi/format characters,
/// and oversized tokens from ever leaving the device.
pub(crate) fn valid_screen_word(word: &str) -> bool {
    if !valid_term(word) {
        return false;
    }
    let len = word.chars().count();
    if !(2..=MAX_SCREEN_WORD_CHARS).contains(&len) {
        return false;
    }
    if word.starts_with('.') || word.ends_with('.') || word.contains("..") {
        return false;
    }
    let mut has_alpha = false;
    for c in word.chars() {
        if c.is_whitespace() || is_disallowed_unicode(c) {
            return false;
        }
        if c.is_alphabetic() {
            has_alpha = true;
        } else if !(c.is_numeric() || matches!(c, '_' | '-' | '.' | '+' | '#')) {
            return false;
        }
    }
    has_alpha
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

/// Diagnostics for the last dictation's on-device screen read (Dev build only,
/// kept strictly in native memory).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenWordsReport {
    pub words: Vec<String>,
    pub chars_read: usize,
    pub took_ms: u64,
    pub reason: Option<String>,
}

pub(crate) fn reason_for_read(result: &ScreenText, picked_count: usize) -> Option<String> {
    match result.how {
        ReadMethod::SkippedPrivateApp => {
            Some("Skipped because this app is on the private list.".into())
        }
        ReadMethod::SkippedUnknownApp => Some("Could not identify the frontmost app.".into()),
        ReadMethod::SkippedSelf => Some("Skipped YapYap's own window.".into()),
        ReadMethod::SkippedShell => Some("Skipped the desktop or taskbar.".into()),
        ReadMethod::SkippedPassword => Some("Skipped because a password field was focused.".into()),
        ReadMethod::SkippedBusy => Some("Another screen read was still running.".into()),
        ReadMethod::FocusChanged => Some("Skipped because the frontmost window changed.".into()),
        ReadMethod::NoPermission => Some("Accessibility permission is not granted.".into()),
        ReadMethod::Unavailable => Some("No readable window was in front.".into()),
        ReadMethod::TimedOut => Some("Reading the screen took too long.".into()),
        ReadMethod::Empty => Some("No visible text was found in this window.".into()),
        ReadMethod::FocusedVisibleRange | ReadMethod::TreeWalk => {
            if picked_count > 0 {
                None
            } else {
                Some("No unusual words were found in the visible text.".into())
            }
        }
    }
}

struct SessionEntry {
    id: String,
    generation: u64,
    /// `None` while the background read is running; `Some(words)` once ready.
    words: Option<Vec<String>>,
    tx: watch::Sender<Option<Vec<String>>>,
}

pub(crate) struct ScreenWordStore {
    generation: u64,
    sessions: Vec<SessionEntry>,
    last_report: Option<ScreenWordsReport>,
}

impl ScreenWordStore {
    pub(crate) const fn new() -> Self {
        Self {
            generation: 0,
            sessions: Vec::new(),
            last_report: None,
        }
    }

    pub(crate) fn begin_session(&mut self, session_id: &str) -> Option<u64> {
        if !valid_session_id(session_id) {
            return None;
        }
        self.sessions.retain(|entry| entry.id != session_id);
        while self.sessions.len() >= MAX_HELD_SESSIONS {
            self.sessions.remove(0);
        }
        let (tx, _rx) = watch::channel(None);
        let generation = self.generation;
        self.sessions.push(SessionEntry {
            id: session_id.to_owned(),
            generation,
            words: None,
            tx,
        });
        Some(generation)
    }

    pub(crate) fn complete_session(
        &mut self,
        session_id: &str,
        generation: u64,
        result: &ScreenText,
        known: &[String],
    ) {
        if generation != self.generation {
            return;
        }
        let Some(entry) = self
            .sessions
            .iter_mut()
            .find(|e| e.id == session_id && e.generation == generation)
        else {
            return;
        };
        let words: Vec<String> = if result.text.is_empty() {
            Vec::new()
        } else {
            pick_words(&result.text, known, MAX_SCREEN_WORDS)
                .into_iter()
                .filter(|w| valid_screen_word(w))
                .collect()
        };
        let report = ScreenWordsReport {
            words: words.clone(),
            chars_read: result.text.chars().count(),
            took_ms: result.took.as_millis() as u64,
            reason: reason_for_read(result, words.len()),
        };
        entry.words = Some(words.clone());
        let _ = entry.tx.send(Some(words));
        self.last_report = Some(report);
    }

    pub(crate) fn record_disabled(&mut self) {
        self.last_report = Some(ScreenWordsReport {
            words: Vec::new(),
            chars_read: 0,
            took_ms: 0,
            reason: Some("Turned off in Settings.".into()),
        });
    }

    pub(crate) fn subscribe(
        &self,
        session_id: &str,
    ) -> (Vec<String>, Option<watch::Receiver<Option<Vec<String>>>>) {
        let Some(entry) = self
            .sessions
            .iter()
            .find(|e| e.id == session_id && e.generation == self.generation)
        else {
            return (Vec::new(), None);
        };
        match &entry.words {
            Some(words) => (words.clone(), None),
            None => (Vec::new(), Some(entry.tx.subscribe())),
        }
    }

    pub(crate) fn words_for_session(&self, session_id: &str) -> Vec<String> {
        self.sessions
            .iter()
            .find(|e| e.id == session_id && e.generation == self.generation)
            .and_then(|e| e.words.clone())
            .unwrap_or_default()
    }

    pub(crate) fn forget_session(&mut self, session_id: &str) {
        self.sessions.retain(|e| e.id != session_id);
    }

    pub(crate) fn disable_and_clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.sessions.clear();
        self.last_report = None;
    }

    #[cfg_attr(
        not(any(feature = "dev-build", test)),
        allow(dead_code) // Exposed only in `dev-build` via `last_screen_words` and tested in unit tests.
    )]
    pub(crate) fn last_report(&self) -> Option<ScreenWordsReport> {
        self.last_report.clone()
    }
}

static STORE: Mutex<ScreenWordStore> = Mutex::new(ScreenWordStore::new());

/// Starts a non-blocking background read of the frontmost window for
/// `session_id`. Never delays the caller, and never reads or wakes anything
/// when `screenWords` is turned off.
pub(crate) fn capture_for_session(session_id: String) {
    if !crate::personalization::screen_words_enabled() {
        if let Ok(mut store) = STORE.lock() {
            store.record_disabled();
        }
        return;
    }
    let generation = {
        let Ok(mut store) = STORE.lock() else {
            return;
        };
        let Some(gen_id) = store.begin_session(&session_id) else {
            return;
        };
        gen_id
    };
    let known = crate::personalization::known_term_texts();
    tauri::async_runtime::spawn(async move {
        let result = crate::platform::screen_text::read_visible_text(ReadOptions {
            wake: true,
            ..Default::default()
        })
        .await;
        if !crate::personalization::screen_words_enabled() {
            return;
        }
        if let Ok(mut store) = STORE.lock() {
            store.complete_session(&session_id, generation, &result, &known);
        }
    });
}

pub(crate) fn subscribe(
    session_id: &str,
) -> (Vec<String>, Option<watch::Receiver<Option<Vec<String>>>>) {
    if !crate::personalization::screen_words_enabled() {
        return (Vec::new(), None);
    }
    STORE
        .lock()
        .map(|store| store.subscribe(session_id))
        .unwrap_or_default()
}

pub(crate) fn words_for_session(session_id: &str) -> Vec<String> {
    if !crate::personalization::screen_words_enabled() {
        return Vec::new();
    }
    STORE
        .lock()
        .map(|store| store.words_for_session(session_id))
        .unwrap_or_default()
}

pub(crate) fn disable_and_clear() {
    if let Ok(mut store) = STORE.lock() {
        store.disable_and_clear();
    }
}

/// Drops any screen words kept in native memory for `session_id`.
#[tauri::command]
pub fn forget_screen_words(session_id: String) {
    if let Ok(mut store) = STORE.lock() {
        store.forget_session(&session_id);
    }
}

/// Returns diagnostics for the last dictation's screen read in `dev-build`
/// builds only. Always returns `None` in normal builds.
#[tauri::command]
pub fn last_screen_words() -> Option<ScreenWordsReport> {
    #[cfg(feature = "dev-build")]
    {
        STORE.lock().ok().and_then(|store| store.last_report())
    }
    #[cfg(not(feature = "dev-build"))]
    {
        None
    }
}

/// File extensions accepted when keeping a dotted file name intact.
const FILE_EXTENSIONS: &[&str] = &[
    "app", "bat", "c", "cc", "cfg", "cjs", "cmd", "conf", "cpp", "cs", "css", "csv", "dll", "dmg",
    "env", "exe", "go", "graphql", "h", "hcl", "hpp", "html", "ini", "java", "js", "json", "jsx",
    "kt", "lock", "log", "md", "mjs", "mp3", "pdf", "php", "png", "proto", "ps1", "py", "rb", "rs",
    "scss", "sh", "sql", "svelte", "svg", "swift", "tf", "toml", "ts", "tsx", "txt", "vue", "wasm",
    "wav", "xml", "yaml", "yml",
];

/// Common top-level domains accepted when keeping a bare host or bundle id.
const HOST_TLDS: &[&str] = &[
    "ai", "app", "cloud", "co", "com", "dev", "edu", "gg", "gov", "io", "net", "org", "rs", "sh",
    "so", "tech", "xyz",
];

/// Bundle-id prefixes (macOS reverse-DNS identifiers).
const BUNDLE_PREFIXES: &[&str] = &["com.", "org.", "io.", "dev.", "net.", "app."];

/// Ordinary English hyphenation affixes that do not make a kebab-case token
/// look like code.
const ENGLISH_HYPHEN_PREFIXES: &[&str] = &[
    "add", "all", "anti", "auto", "best", "built", "co", "cross", "day", "end", "first", "follow",
    "full", "half", "hand", "high", "in", "last", "long", "low", "mid", "multi", "near", "non",
    "off", "on", "one", "open", "opt", "out", "over", "post", "pre", "re", "real", "self", "semi",
    "set", "short", "single", "step", "sub", "three", "time", "top", "trade", "two", "under", "up",
    "user", "well", "zero",
];

const ENGLISH_HYPHEN_SUFFIXES: &[&str] = &[
    "aware", "back", "based", "bound", "by", "down", "driven", "facing", "first", "free",
    "friendly", "heavy", "in", "led", "level", "like", "long", "made", "most", "off", "on", "only",
    "oriented", "out", "over", "ready", "related", "safe", "scale", "side", "specific", "style",
    "term", "time", "to", "up", "wide", "wise",
];

/// Strong secret/PII labels whose following value on the same line is dropped.
const STRONG_SECRET_LABELS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "secret",
    "secrets",
    "token",
    "tokens",
    "apikey",
    "api_key",
    "api-key",
    "access_key",
    "access-key",
    "secret_key",
    "secret-key",
    "private_key",
    "private-key",
    "privkey",
    "signing_key",
    "signing-key",
    "client_secret",
    "client-secret",
    "auth_token",
    "auth-token",
    "access_token",
    "access-token",
    "refresh_token",
    "refresh-token",
    "session_token",
    "session-token",
    "session_id",
    "session-id",
    "bearer",
    "authorization",
    "credential",
    "credentials",
    "cookie",
    "set-cookie",
    "x-api-key",
    "ssn",
    "cvv",
    "cvc",
    "pin",
];

/// Known API key / token prefixes that must always be excluded.
const SECRET_PREFIXES: &[&str] = &[
    "sk-",
    "sk_",
    "pk-",
    "pk_",
    "rk-",
    "rk_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxr-",
    "xoxs-",
    "AKIA",
    "ASIA",
    "AIDA",
    "AROA",
    "ABIA",
    "ACCA",
    "AIza",
    "ya29.",
    "eyJ",
    "npm_",
    "pypi-",
    "hf_",
    "re_",
    "whsec_",
    "sq0atp-",
    "sq0csp-",
    "SG.",
];

/// Common all-caps shouty prose or log-level words that are not real acronyms.
const SHOUTY_COMMON: &[&str] = &[
    "ok", "am", "pm", "up", "vs", "note", "info", "warn", "warning", "error", "debug", "trace",
    "true", "false", "null", "none", "from", "with", "this", "that", "have", "will", "when",
    "what", "here", "just", "only", "more", "also", "very", "then", "than", "they", "them", "your",
    "into", "over", "each", "must", "done", "next", "back", "open", "save", "edit", "view", "help",
    "file", "exit", "send", "stop", "copy", "auto", "free", "full", "high", "last", "list", "main",
    "make", "mode", "name", "page", "part", "read", "real", "same", "show", "some", "step", "text",
    "time", "type", "used", "user", "work", "zero",
];

/// Everyday UI labels, menu items, and programming keywords that must not be
/// treated as proper names merely because they appear capitalized.
const UI_AND_LANG_COMMON: &[&str] = &[
    "about",
    "access",
    "account",
    "add",
    "address",
    "after",
    "all",
    "almost",
    "always",
    "appearance",
    "apply",
    "archive",
    "auto",
    "back",
    "bar",
    "battery",
    "before",
    "bin",
    "bookmark",
    "bookmarks",
    "branch",
    "build",
    "button",
    "cancel",
    "changes",
    "check",
    "clear",
    "click",
    "close",
    "commit",
    "computer",
    "confirm",
    "console",
    "content",
    "continue",
    "control",
    "copy",
    "create",
    "custom",
    "cut",
    "dark",
    "date",
    "debug",
    "default",
    "defaults",
    "delete",
    "desktop",
    "details",
    "diff",
    "disable",
    "disk",
    "display",
    "dock",
    "document",
    "documents",
    "done",
    "download",
    "downloads",
    "drafts",
    "drive",
    "edit",
    "enable",
    "error",
    "explorer",
    "export",
    "extensions",
    "false",
    "favorites",
    "file",
    "files",
    "find",
    "finder",
    "finish",
    "folder",
    "font",
    "footer",
    "forward",
    "general",
    "getting",
    "go",
    "header",
    "help",
    "hey",
    "hide",
    "history",
    "home",
    "import",
    "inbox",
    "info",
    "install",
    "instructions",
    "layout",
    "learn",
    "library",
    "light",
    "link",
    "loading",
    "local",
    "location",
    "log",
    "login",
    "logout",
    "main",
    "manager",
    "manual",
    "maximize",
    "menu",
    "merge",
    "minimize",
    "mode",
    "modified",
    "more",
    "music",
    "name",
    "network",
    "new",
    "next",
    "none",
    "notice",
    "notifications",
    "offline",
    "online",
    "open",
    "option",
    "options",
    "output",
    "page",
    "panel",
    "paste",
    "pause",
    "pictures",
    "ping",
    "please",
    "policy",
    "preferences",
    "preview",
    "print",
    "privacy",
    "problems",
    "profile",
    "project",
    "pull",
    "push",
    "quick",
    "ready",
    "recent",
    "recycle",
    "redo",
    "refresh",
    "reload",
    "remove",
    "replace",
    "reply",
    "reset",
    "restore",
    "result",
    "resume",
    "retry",
    "return",
    "run",
    "save",
    "screen",
    "search",
    "security",
    "select",
    "selection",
    "self",
    "send",
    "sent",
    "settings",
    "share",
    "show",
    "sidebar",
    "sign",
    "size",
    "skip",
    "some",
    "sound",
    "spell",
    "start",
    "started",
    "status",
    "steps",
    "stop",
    "storage",
    "string",
    "subject",
    "submit",
    "switched",
    "system",
    "tab",
    "tabs",
    "task",
    "terminal",
    "test",
    "tests",
    "text",
    "thanks",
    "theme",
    "title",
    "toolbar",
    "tools",
    "trash",
    "true",
    "type",
    "undo",
    "update",
    "updates",
    "upload",
    "version",
    "videos",
    "view",
    "warning",
    "window",
    "windows",
    "word",
    "workspace",
    "wrap",
];

/// High-frequency English prose suffixes used to keep ordinary English words
/// out of the proper-name and rare-word buckets without shipping a dictionary.
const COMMON_PROSE_SUFFIXES: &[&str] = &[
    "tion", "sion", "ment", "ness", "able", "ible", "ally", "ingly", "edly", "fully", "less",
    "tive", "sive", "ious", "eous", "ical", "ance", "ence", "ship", "hood", "ward", "wise", "ized",
    "ised", "izing", "ising", "ated", "ating", "ings", "ity",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    FileName,
    Identifier,
    Acronym,
    ProperName,
    RareWord,
    /// Seen only as an ordinary or sentence-initial capitalized word so far.
    Plain,
}

impl Kind {
    fn unusualness(self) -> f64 {
        match self {
            Kind::FileName => 12.0,
            Kind::Identifier => 10.0,
            Kind::Acronym => 8.0,
            Kind::ProperName => 7.0,
            Kind::RareWord => 4.0,
            Kind::Plain => 0.0,
        }
    }

    fn priority(self) -> u8 {
        match self {
            Kind::FileName => 5,
            Kind::Identifier => 4,
            Kind::Acronym => 3,
            Kind::ProperName => 2,
            Kind::RareWord => 1,
            Kind::Plain => 0,
        }
    }
}

struct Candidate {
    display: String,
    kind: Kind,
    count: u32,
    mid_sentence_cap: u32,
    sentence_start_cap: u32,
    lowercase_count: u32,
    min_dist: usize,
    display_dist: usize,
    display_priority: u8,
}

/// Picks up to `limit` unusual words from `text`, skipping any case-insensitive
/// match in `known`. Ranks by closeness to the end of `text`, then frequency,
/// then how unusual each word looks.
pub fn pick_words(text: &str, known: &[String], limit: usize) -> Vec<String> {
    pick_words_near(text, None, known, limit)
}

/// Like [`pick_words`], ranking closeness relative to `caret_byte` when known
/// (or the end of `text` when `None`).
pub fn pick_words_near(
    text: &str,
    caret_byte: Option<usize>,
    known: &[String],
    limit: usize,
) -> Vec<String> {
    if limit == 0 || text.is_empty() {
        return Vec::new();
    }
    let anchor = caret_byte.unwrap_or(text.len()).min(text.len());
    let known_set: HashSet<String> = known
        .iter()
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();

    let mut candidates: HashMap<String, Candidate> = HashMap::new();
    let mut in_pem_block = false;
    let mut offset = 0usize;

    for raw_line in text.split('\n') {
        let line_offset = offset;
        offset = offset.saturating_add(raw_line.len()).saturating_add(1);
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();

        if trimmed.contains("-----BEGIN ") {
            in_pem_block = true;
            continue;
        }
        if in_pem_block {
            if trimmed.contains("-----END ") {
                in_pem_block = false;
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }

        // Treat every line start as a sentence start so capitalized headings,
        // email greetings, and bullet starters aren't mistaken for proper names
        // unless they also appear mid-sentence in running text.
        let mut at_sentence_start = true;
        let running_text = is_running_text_line(trimmed);

        scan_line(
            line,
            line_offset,
            anchor,
            running_text,
            &known_set,
            &mut at_sentence_start,
            &mut candidates,
        );
    }

    let mut ranked: Vec<(f64, usize, u32, u8, String)> = candidates
        .into_values()
        .filter_map(|c| {
            let final_kind = resolve_kind(&c)?;
            let proximity = 100.0 / (1.0 + (c.min_dist as f64) / 2_000.0);
            let frequency = (10.0 * (c.count as f64).ln_1p()).min(30.0);
            let unusualness = final_kind.unusualness();
            let score = proximity + frequency + unusualness;
            Some((score, c.min_dist, c.count, final_kind.priority(), c.display))
        })
        .collect();

    ranked.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| b.3.cmp(&a.3))
            .then_with(|| a.4.cmp(&b.4))
    });

    ranked
        .into_iter()
        .take(limit)
        .map(|(_, _, _, _, word)| word)
        .collect()
}

fn resolve_kind(c: &Candidate) -> Option<Kind> {
    match c.kind {
        Kind::FileName | Kind::Identifier | Kind::Acronym | Kind::RareWord => Some(c.kind),
        Kind::ProperName => {
            // Only keep capitalized names that appeared at least once NOT at
            // the start of a sentence, and aren't predominantly lowercase prose.
            if c.mid_sentence_cap > 0 && c.mid_sentence_cap >= c.lowercase_count {
                Some(Kind::ProperName)
            } else {
                None
            }
        }
        Kind::Plain => {
            // A word that only ever appeared capitalized at sentence start is
            // dropped unless it was already classified as rare/identifier.
            if c.mid_sentence_cap > 0 && c.mid_sentence_cap > c.lowercase_count {
                Some(Kind::ProperName)
            } else {
                None
            }
        }
    }
}

fn is_sentence_break(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | ':' | '。' | '！' | '？' | '：' | '…')
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x2FFF
            | 0x3040..=0x30FF
            | 0x3100..=0x312F
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2FA1F
    )
}

/// Returns `true` when `line` looks like running prose rather than a UI label,
/// heading, menu strip, or Title-Case title (which capitalizes ordinary words).
fn is_running_text_line(line: &str) -> bool {
    let cjk_chars = line.chars().filter(|&c| is_cjk(c)).count();
    if cjk_chars >= 4 {
        return true;
    }
    let mut lower_words = 0usize;
    let mut non_glue_lower = 0usize;
    let words: Vec<&str> = line
        .split_whitespace()
        .map(trim_edge_punct)
        .filter(|w| w.chars().count() >= 2 && w.chars().any(char::is_alphabetic))
        .collect();
    // Salutations such as `Hi Marcus,` or `Dear Priya,` introduce a person's name.
    if words.len() == 2
        && line.trim_end().ends_with(',')
        && matches!(
            words[0].to_ascii_lowercase().as_str(),
            "hi" | "hello" | "hey" | "dear"
        )
    {
        return true;
    }
    for w in &words {
        if w.chars().all(|c| !c.is_uppercase()) {
            lower_words += 1;
            let low = w.to_ascii_lowercase();
            if !COMMON.contains(&low.as_str()) && !UI_AND_LANG_COMMON.contains(&low.as_str()) {
                non_glue_lower += 1;
            }
        }
    }
    lower_words >= 3 || (lower_words >= 2 && non_glue_lower >= 1)
}

fn scan_line(
    line: &str,
    line_offset: usize,
    anchor: usize,
    running_text: bool,
    known: &HashSet<String>,
    at_sentence_start: &mut bool,
    candidates: &mut HashMap<String, Candidate>,
) {
    let mut redact_next = false;
    let mut redact_quote: Option<char> = None;

    for (chunk_rel, raw_chunk) in split_whitespace_with_offsets(line) {
        let chunk_pos = line_offset + chunk_rel;

        // If we are skipping a quoted secret value ("my secret phrase"), keep
        // skipping chunks until the closing quote on this line.
        if let Some(q) = redact_quote {
            if raw_chunk.contains(q) {
                redact_quote = None;
            }
            update_sentence_state(raw_chunk, at_sentence_start);
            continue;
        }

        // Handle inline assignments like `API_KEY=sk-disposable-123`,
        // `password:hunter2`, `"token":"abc"`, `--secret=foo`.
        if let Some((lhs, sep, rhs)) = split_key_value_chunk(raw_chunk) {
            let lhs_clean = trim_edge_punct(lhs);
            let lhs_is_secret = is_strong_secret_label(lhs_clean) || is_key_secret_label(lhs_clean);
            if lhs_is_secret {
                // Drop the RHS value completely.
                if rhs.is_empty() {
                    redact_next = true;
                } else if let Some(open_q) = unclosed_quote(rhs) {
                    redact_quote = Some(open_q);
                }
                // Check if LHS itself is a normal code identifier (never emit if
                // it looks like a secret value or plain word).
                if !redact_next && !is_strong_secret_label(lhs_clean) {
                    // Only redact the value, not the variable name unless it's plain.
                }
                let _ = sep;
                update_sentence_state(raw_chunk, at_sentence_start);
                continue;
            }
        }

        if redact_next {
            let trimmed = raw_chunk.trim_matches(|c: char| matches!(c, ',' | ';'));
            // Skip assignment connectors like `=`, `:`, `=>`, `is`, `was`, `Bearer`, `Basic`.
            if matches!(trimmed, "=" | ":" | "=>" | "->" | ":=")
                || trimmed.eq_ignore_ascii_case("is")
                || trimmed.eq_ignore_ascii_case("was")
                || trimmed.eq_ignore_ascii_case("bearer")
                || trimmed.eq_ignore_ascii_case("basic")
            {
                update_sentence_state(raw_chunk, at_sentence_start);
                continue;
            }
            redact_next = false;
            if let Some(open_q) = unclosed_quote(raw_chunk) {
                redact_quote = Some(open_q);
            }
            update_sentence_state(raw_chunk, at_sentence_start);
            continue;
        }

        // Check if this chunk itself is a secret label introducing the next token.
        let label_probe = trim_edge_punct(raw_chunk);
        let has_assign_punct = raw_chunk.ends_with(':') || raw_chunk.ends_with('=');
        if is_strong_secret_label(label_probe)
            || (has_assign_punct && is_key_secret_label(label_probe))
        {
            redact_next = true;
            update_sentence_state(raw_chunk, at_sentence_start);
            continue;
        }

        process_chunk(
            raw_chunk,
            chunk_pos,
            anchor,
            running_text,
            known,
            at_sentence_start,
            candidates,
        );
    }
}

fn split_whitespace_with_offsets(line: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut i = 0usize;
    let bytes = line.as_bytes();
    std::iter::from_fn(move || {
        while i < line.len() {
            let ch = line[i..].chars().next()?;
            if ch.is_whitespace() {
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        if i >= bytes.len() {
            return None;
        }
        let start = i;
        while i < line.len() {
            let ch = line[i..].chars().next()?;
            if ch.is_whitespace() {
                break;
            }
            i += ch.len_utf8();
        }
        Some((start, &line[start..i]))
    })
}

fn split_key_value_chunk(chunk: &str) -> Option<(&str, char, &str)> {
    // Do not split URLs like `https://...` or Rust paths `std::sync`.
    let lower = chunk.to_ascii_lowercase();
    if lower.contains("://")
        || lower.starts_with("mailto:")
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
        || chunk.contains("::")
    {
        return None;
    }
    let eq_pos = chunk.find('=');
    let colon_pos = chunk.find(':');
    let (pos, sep) = match (eq_pos, colon_pos) {
        (Some(e), Some(c)) if e < c => (e, '='),
        (Some(_), Some(c)) => (c, ':'),
        (Some(e), None) => (e, '='),
        (None, Some(c)) => (c, ':'),
        (None, None) => return None,
    };
    let lhs = &chunk[..pos];
    let rhs = &chunk[pos + sep.len_utf8()..];
    if lhs.is_empty() {
        return None;
    }
    Some((lhs, sep, rhs))
}

fn unclosed_quote(s: &str) -> Option<char> {
    let trimmed = s.trim_end_matches(|c: char| matches!(c, ',' | ';' | ')' | ']' | '}'));
    let first = trimmed.chars().next()?;
    if matches!(first, '"' | '\'' | '`') {
        let rest = &trimmed[first.len_utf8()..];
        if !rest.contains(first) {
            return Some(first);
        }
    }
    None
}

fn is_strong_secret_label(token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    let lower = token.trim_start_matches('-').to_ascii_lowercase();
    if STRONG_SECRET_LABELS.contains(&lower.as_str()) {
        return true;
    }
    // Identifiers ending in `_password`, `_secret`, `_token`, `_api_key`,
    // `Password`, `Secret`, `Token`, `ApiKey`, etc.
    let suffixes = [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "apikey",
        "api_key",
        "api-key",
        "private_key",
        "private-key",
        "access_key",
        "access-key",
        "secret_key",
        "secret-key",
        "signing_key",
        "signing-key",
        "credential",
        "credentials",
        "authorization",
    ];
    suffixes.iter().any(|suf| {
        lower == *suf
            || lower.ends_with(&format!("_{suf}"))
            || lower.ends_with(&format!("-{suf}"))
            || (lower.len() > suf.len() && lower.ends_with(suf) && {
                // CamelCase suffix like `clientSecret` or `dbPassword`
                let boundary = token.len().saturating_sub(suf.len());
                token
                    .get(boundary..)
                    .and_then(|s| s.chars().next())
                    .is_some_and(char::is_uppercase)
            })
    })
}

fn is_key_secret_label(token: &str) -> bool {
    let lower = token.trim_start_matches('-').to_ascii_lowercase();
    lower == "key"
        || lower == "pass"
        || lower.ends_with("_key")
        || lower.ends_with("-key")
        || (lower.len() > 3
            && lower.ends_with("key")
            && token
                .get(token.len().saturating_sub(3)..)
                .and_then(|s| s.chars().next())
                .is_some_and(char::is_uppercase))
}

fn trim_edge_punct(s: &str) -> &str {
    s.trim_matches(|c: char| {
        matches!(
            c,
            '(' | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | '"'
                | '\''
                | '`'
                | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '='
                | '.'
                | '—'
                | '–'
                | '…'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '「'
                | '」'
                | '『'
                | '』'
                | '（'
                | '）'
                | '【'
                | '】'
                | '、'
                | '。'
                | '，'
                | '：'
                | '；'
        )
    })
}

fn update_sentence_state(raw_chunk: &str, at_sentence_start: &mut bool) {
    let trimmed = raw_chunk.trim_end_matches(|c: char| {
        matches!(c, '"' | '\'' | ')' | ']' | '}' | '”' | '’' | '」' | '）')
    });
    if let Some(last) = trimmed.chars().next_back() {
        *at_sentence_start = is_sentence_break(last);
    }
}

fn process_chunk(
    raw_chunk: &str,
    chunk_pos: usize,
    anchor: usize,
    running_text: bool,
    known: &HashSet<String>,
    at_sentence_start: &mut bool,
    candidates: &mut HashMap<String, Candidate>,
) {
    let trimmed = raw_chunk.trim_matches(|c: char| {
        matches!(
            c,
            '(' | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | '"'
                | '\''
                | ','
                | ';'
                | '!'
                | '?'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '「'
                | '」'
                | '（'
                | '）'
                | '【'
                | '】'
                | '、'
                | '。'
                | '，'
                | '：'
                | '；'
        )
    });
    let core = trimmed.trim_matches('`').trim_end_matches(['.', ':']);

    if core.is_empty() {
        update_sentence_state(raw_chunk, at_sentence_start);
        return;
    }

    // 1. Drop email addresses completely (never leak local-part or domain).
    if looks_like_email(core) {
        *at_sentence_start = false;
        update_sentence_state(raw_chunk, at_sentence_start);
        return;
    }

    // 2. Drop standalone query strings (`?foo=bar`, `&token=xyz`), without
    //    dropping Rust borrow types like `&IUIAutomationTextPattern`.
    if core.starts_with('?') || (core.starts_with('&') && core.contains('=')) {
        *at_sentence_start = false;
        update_sentence_state(raw_chunk, at_sentence_start);
        return;
    }

    // 3. Handle URLs: keep ONLY a clean bare host or final file name.
    if let Some(url_rest) = strip_url_scheme(core) {
        if let Some((host, file_name)) = extract_safe_url_parts(url_rest) {
            if let Some(h) = host {
                consider_token(h, chunk_pos, anchor, false, false, true, known, candidates);
            }
            if let Some(f) = file_name {
                consider_token(f, chunk_pos, anchor, false, false, true, known, candidates);
            }
        }
        *at_sentence_start = false;
        update_sentence_state(raw_chunk, at_sentence_start);
        return;
    }

    // 4. Drop sensitive schemes like `data:`, `blob:`, `mailto:`, `file:`, `git@`.
    let core_lower = core.to_ascii_lowercase();
    if core_lower.starts_with("data:")
        || core_lower.starts_with("blob:")
        || core_lower.starts_with("mailto:")
        || core_lower.starts_with("file:")
        || core_lower.starts_with("git@")
    {
        *at_sentence_start = false;
        update_sentence_state(raw_chunk, at_sentence_start);
        return;
    }

    // 5. Strip trailing query strings attached to a relative path or token.
    let before_query = match core.find('?') {
        Some(q) if core[q..].contains('=') => &core[..q],
        _ => core,
    };

    // 6. Drop phone-like / card-like chunks early before sub-splitting.
    if looks_like_phone_or_card_chunk(before_query) {
        *at_sentence_start = false;
        update_sentence_state(raw_chunk, at_sentence_start);
        return;
    }

    // 7. Handle filesystem/URL-like paths: extract ONLY basename if it's a file
    //    name (never emit `/Users/<username>` or directory segments).
    if looks_like_file_path(before_query) {
        if let Some(base) = before_query.rsplit(['/', '\\']).find(|seg| !seg.is_empty()) {
            let clean_base = trim_token_edges(base);
            if is_file_name(clean_base) {
                consider_token(
                    clean_base, chunk_pos, anchor, false, false, true, known, candidates,
                );
            }
        }
        *at_sentence_start = false;
        update_sentence_state(raw_chunk, at_sentence_start);
        return;
    }

    // 8. Normal token / code expression / mixed CJK+Latin chunk: sub-tokenize.
    let chunk_has_code_punct = raw_chunk.contains('`')
        || raw_chunk.contains("::")
        || raw_chunk.contains("->")
        || raw_chunk.contains("=>")
        || raw_chunk.contains('(')
        || raw_chunk.contains('[')
        || raw_chunk.contains('<')
        || raw_chunk.starts_with("--");

    let mut first_in_chunk = true;
    for (sub_rel, sub) in split_subtokens(before_query) {
        let token = trim_token_edges(sub);
        if token.is_empty() {
            continue;
        }
        let sub_pos = chunk_pos + sub_rel;
        let sent_start = *at_sentence_start && first_in_chunk;
        first_in_chunk = false;

        // If a dotted expression is NOT a file name, clean host, or bundle id
        // (e.g., `self.automation.GetVisibleRanges`), split on `.` so each
        // identifier is considered cleanly.
        if token.contains('.') && !keep_dotted_whole(token) {
            let mut inner_rel = 0usize;
            for part in token.split('.') {
                let cleaned = trim_token_edges(part);
                if !cleaned.is_empty() {
                    consider_token(
                        cleaned,
                        sub_pos + inner_rel,
                        anchor,
                        sent_start && inner_rel == 0,
                        running_text,
                        true,
                        known,
                        candidates,
                    );
                }
                inner_rel += part.len() + 1;
            }
        } else {
            consider_token(
                token,
                sub_pos,
                anchor,
                sent_start,
                running_text,
                chunk_has_code_punct,
                known,
                candidates,
            );
        }
    }

    if !first_in_chunk {
        *at_sentence_start = false;
    }
    update_sentence_state(raw_chunk, at_sentence_start);
}

fn looks_like_email(s: &str) -> bool {
    let stripped = s.strip_prefix("mailto:").unwrap_or(s);
    let Some((local, domain)) = stripped.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

fn strip_url_scheme(s: &str) -> Option<&str> {
    let lower = s.to_ascii_lowercase();
    for scheme in ["https://", "http://", "wss://", "ws://", "ftp://", "ssh://"] {
        if lower.starts_with(scheme) {
            return Some(&s[scheme.len()..]);
        }
    }
    None
}

/// Returns `(optional bare host, optional final filename)` from a URL after the
/// scheme. Drops credentials, IP addresses, query strings, fragments, and
/// non-filename path segments.
fn extract_safe_url_parts(rest: &str) -> Option<(Option<&str>, Option<&str>)> {
    let no_frag = rest.split('#').next().unwrap_or(rest);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);
    let (authority, path) = match no_query.find('/') {
        Some(idx) => (&no_query[..idx], &no_query[idx + 1..]),
        None => (no_query, ""),
    };
    // Credentials in URL (`user:pass@host`) -> drop entire URL.
    if authority.contains('@') || authority.is_empty() {
        return None;
    }
    let host = authority.split(':').next().unwrap_or(authority);
    let safe_host = (is_clean_host(host) && !looks_secret_or_private(host)).then_some(host);
    let safe_file = path
        .rsplit('/')
        .find(|seg| !seg.is_empty())
        .map(trim_token_edges)
        .filter(|seg| is_file_name(seg) && !looks_secret_or_private(seg));
    Some((safe_host, safe_file))
}

fn is_clean_host(host: &str) -> bool {
    if !host.contains('.') || host.starts_with('.') || host.ends_with('.') {
        return false;
    }
    if host.eq_ignore_ascii_case("localhost") {
        return false;
    }
    // Reject IPv4 addresses and numeric hosts.
    if host
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == ':')
    {
        return false;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() < 2 || parts.len() > 4 {
        return false;
    }
    let Some(&tld) = parts.last() else {
        return false;
    };
    if !HOST_TLDS.contains(&tld.to_ascii_lowercase().as_str()) {
        return false;
    }
    // Reject random-looking subdomains (e.g. `a9f3b2c1.ngrok.io`).
    parts.iter().all(|p| {
        !p.is_empty()
            && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !looks_hex_string(p)
            && !looks_high_entropy(p)
    })
}

fn looks_like_phone_or_card_chunk(s: &str) -> bool {
    let digits = s.chars().filter(|c| c.is_ascii_digit()).count();
    if digits < 6 {
        return false;
    }
    let letters = s.chars().filter(|c| c.is_alphabetic()).count();
    letters == 0
        && s.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | '(' | ')' | ' '))
}

fn looks_like_file_path(s: &str) -> bool {
    if s.contains('\\') {
        return true;
    }
    if !s.contains('/') {
        return false;
    }
    // Single slash between two ordinary words (`Windows/macOS`, `TCP/IP`) is
    // not a filesystem path unless it starts with `/` or `.` or `~` or has a
    // file extension on the right side.
    if s.starts_with('/')
        || s.starts_with("./")
        || s.starts_with("../")
        || s.starts_with("~/")
        || s.matches('/').count() >= 2
    {
        return true;
    }
    s.rsplit('/')
        .next()
        .is_some_and(|seg| is_file_name(trim_token_edges(seg)))
}

fn split_subtokens(s: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut i = 0usize;
    std::iter::from_fn(move || {
        while i < s.len() {
            let ch = s[i..].chars().next()?;
            if is_subtoken_char(ch) {
                break;
            }
            i += ch.len_utf8();
        }
        if i >= s.len() {
            return None;
        }
        let start = i;
        while i < s.len() {
            let ch = s[i..].chars().next()?;
            if !is_subtoken_char(ch) {
                break;
            }
            i += ch.len_utf8();
        }
        Some((start, &s[start..i]))
    })
}

fn is_subtoken_char(c: char) -> bool {
    if is_cjk(c) {
        return false;
    }
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '#' | '\'')
}

fn trim_token_edges(s: &str) -> &str {
    // Preserve `C++`, `g++`, `clang++`, `C#`, `F#`.
    let trimmed = s.trim_start_matches(|c: char| matches!(c, '.' | '-' | '_' | '+' | '#' | '\''));
    let trimmed = trimmed.trim_end_matches(|c: char| matches!(c, '.' | '-' | '_' | '\''));
    if matches!(
        trimmed,
        "C++" | "c++" | "g++" | "clang++" | "C#" | "c#" | "F#" | "f#"
    ) {
        return trimmed;
    }
    trimmed.trim_end_matches(['+', '#'])
}

fn keep_dotted_whole(token: &str) -> bool {
    is_file_name(token) || is_clean_host(token) || is_bundle_id(token)
}

fn is_bundle_id(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    BUNDLE_PREFIXES.iter().any(|p| lower.starts_with(p))
        && token.matches('.').count() >= 2
        && token.matches('.').count() <= 4
        && token.split('.').all(|seg| {
            !seg.is_empty() && seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

fn is_file_name(token: &str) -> bool {
    if token.contains('/') || token.contains('\\') || token.contains(' ') {
        return false;
    }
    let Some((stem, ext)) = token.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || ext.is_empty() || ext.len() > 7 {
        return false;
    }
    // Reject leading-dot hidden segments or multi-dot sentences without stem letters.
    if stem.starts_with('.') || !stem.chars().any(|c| c.is_alphabetic()) {
        return false;
    }
    if !stem
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return false;
    }
    FILE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

#[allow(clippy::too_many_arguments)]
fn consider_token(
    token: &str,
    pos: usize,
    anchor: usize,
    at_sentence_start: bool,
    running_text: bool,
    in_code_context: bool,
    known: &HashSet<String>,
    candidates: &mut HashMap<String, Candidate>,
) {
    // Strip possessive `'s` / `’s` cleanly without allocating when absent.
    let token = token
        .strip_suffix("'s")
        .or_else(|| token.strip_suffix("'S"))
        .unwrap_or(token);
    if !valid_screen_word(token) {
        return;
    }
    if looks_secret_or_private(token) {
        return;
    }

    let key = token.to_lowercase();
    if known.contains(&key) {
        return;
    }
    if COMMON.contains(&key.as_str()) {
        return;
    }

    let kind = classify_token(
        token,
        &key,
        at_sentence_start,
        running_text,
        in_code_context,
    );
    let is_title_cap = is_single_initial_capital(token);
    let is_all_lower = token.chars().all(|c| !c.is_uppercase());
    let qualifies_running_cap = is_title_cap
        && !at_sentence_start
        && running_text
        && !UI_AND_LANG_COMMON.contains(&key.as_str())
        && !has_prose_suffix(&key);

    // Even a plain word updates stats if we already track its key (so we know
    // whether a capitalized word also appeared predominantly in lowercase).
    if kind == Kind::Plain && !qualifies_running_cap && !candidates.contains_key(&key) {
        return;
    }
    if !candidates.contains_key(&key) && candidates.len() >= MAX_CANDIDATES {
        return;
    }

    let dist = pos.abs_diff(anchor);
    let prio = kind.priority();

    let entry = candidates.entry(key).or_insert_with(|| Candidate {
        display: token.to_owned(),
        kind,
        count: 0,
        mid_sentence_cap: 0,
        sentence_start_cap: 0,
        lowercase_count: 0,
        min_dist: dist,
        display_dist: dist,
        display_priority: prio,
    });

    entry.count = entry.count.saturating_add(1);
    if dist < entry.min_dist {
        entry.min_dist = dist;
    }
    if is_title_cap {
        if qualifies_running_cap {
            entry.mid_sentence_cap = entry.mid_sentence_cap.saturating_add(1);
        } else {
            entry.sentence_start_cap = entry.sentence_start_cap.saturating_add(1);
        }
    } else if is_all_lower {
        entry.lowercase_count = entry.lowercase_count.saturating_add(1);
    }

    if prio > entry.kind.priority() {
        entry.kind = kind;
    }
    // Prefer higher-specificity spelling (e.g., `YapYap` over `yapyap`,
    // `GraphQL` over `graphql`), or closer occurrence on ties.
    if prio > entry.display_priority
        || (prio == entry.display_priority && dist < entry.display_dist)
        || (entry.display_priority == 0 && qualifies_running_cap)
    {
        entry.display = token.to_owned();
        entry.display_priority = prio;
        entry.display_dist = dist;
    }
}

fn classify_token(
    token: &str,
    lower: &str,
    at_sentence_start: bool,
    running_text: bool,
    in_code_context: bool,
) -> Kind {
    if matches!(
        token,
        "C++" | "c++" | "g++" | "clang++" | "C#" | "c#" | "F#" | "f#"
    ) {
        return Kind::Identifier;
    }
    if is_file_name(token) {
        return Kind::FileName;
    }
    if is_clean_host(token) || is_bundle_id(token) {
        return Kind::Identifier;
    }
    if has_internal_uppercase(token) {
        return Kind::Identifier;
    }
    if is_snake_case(token) {
        return Kind::Identifier;
    }
    if is_code_kebab_case(token) {
        return Kind::Identifier;
    }
    if is_acronym(token, lower) {
        return Kind::Acronym;
    }
    if is_common(token) || UI_AND_LANG_COMMON.contains(&lower) {
        return Kind::Plain;
    }
    if is_single_initial_capital(token) {
        if is_rare_lowercase_shape(lower, false) {
            return Kind::RareWord;
        }
        // Only treat a capitalized word as a proper name if it appears
        // mid-sentence inside running prose and does not carry an ordinary
        // English abstract-noun suffix.
        return if !at_sentence_start && running_text && !has_prose_suffix(lower) {
            Kind::ProperName
        } else {
            Kind::Plain
        };
    }
    if is_rare_lowercase_shape(lower, in_code_context) {
        return Kind::RareWord;
    }
    Kind::Plain
}

fn has_internal_uppercase(token: &str) -> bool {
    let mut chars = token.chars();
    let Some(_) = chars.next() else {
        return false;
    };
    let has_later_upper = chars.any(char::is_uppercase);
    let has_lower = token.chars().any(char::is_lowercase);
    has_later_upper && has_lower
}

fn is_snake_case(token: &str) -> bool {
    token.contains('_')
        && token.chars().any(|c| c.is_alphabetic())
        && token.split('_').filter(|seg| !seg.is_empty()).count() >= 2
}

fn is_code_kebab_case(token: &str) -> bool {
    if !token.contains('-') {
        return false;
    }
    let parts: Vec<&str> = token.split('-').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return false;
    }
    if !token.chars().any(|c| c.is_alphabetic()) {
        return false;
    }
    // Issue keys (`HAN-69`), versioned crates/models (`tauri-2`, `gpt-6-luna`,
    // `utf-8`), or internal casing look strongly code-like.
    if token.chars().any(|c| c.is_ascii_digit()) || has_internal_uppercase(token) {
        return true;
    }
    let lower_parts: Vec<String> = parts.iter().map(|p| p.to_ascii_lowercase()).collect();
    // Ordinary English hyphenated phrases often contain common glue words or
    // everyday English prefixes/suffixes (`up-to-date`, `real-time`, `well-known`).
    if lower_parts
        .iter()
        .any(|p| COMMON.contains(&p.as_str()) || p.len() < 2)
    {
        return false;
    }
    if lower_parts.len() == 2 {
        let (first, last) = (lower_parts[0].as_str(), lower_parts[1].as_str());
        if ENGLISH_HYPHEN_PREFIXES.contains(&first) || ENGLISH_HYPHEN_SUFFIXES.contains(&last) {
            return false;
        }
        // Require at least one segment to look technical/unusual or code-like
        // (short code stem, rare letters, or capitalized) so ordinary English
        // compounds don't flood the hints.
        return parts.iter().any(|p| {
            let lp = p.to_ascii_lowercase();
            is_rare_lowercase_shape(&lp, false) || p.chars().all(|c| c.is_ascii_uppercase())
        }) || (first.len() >= 4
            && last.len() >= 4
            && !has_prose_suffix(first)
            && !has_prose_suffix(last));
    }
    // 3+ non-common segments (e.g. `gpt-live-transcribe`, `tokio-rustls-native`).
    !ENGLISH_HYPHEN_PREFIXES.contains(&lower_parts[0].as_str())
        && !ENGLISH_HYPHEN_SUFFIXES.contains(&lower_parts[lower_parts.len() - 1].as_str())
}

fn is_acronym(token: &str, lower: &str) -> bool {
    let char_count = token.chars().count();
    if !(2..=12).contains(&char_count) {
        return false;
    }
    if SHOUTY_COMMON.contains(&lower) || COMMON.contains(&lower) {
        return false;
    }
    // Allow trailing plural `s` (`APIs`, `HWNDs`, `SDKs`).
    let stem = token.strip_suffix('s').unwrap_or(token);
    if stem.len() < 2 {
        return false;
    }
    let uppers = stem.chars().filter(|c| c.is_ascii_uppercase()).count();
    let valid_chars = stem
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    valid_chars && uppers >= 2 && (uppers >= 3 || char_count <= 5)
}

fn is_single_initial_capital(token: &str) -> bool {
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_uppercase() {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    rest.len() >= 2 && rest.iter().all(|c| c.is_lowercase())
}

fn has_prose_suffix(lower: &str) -> bool {
    lower.len() >= 7 && COMMON_PROSE_SUFFIXES.iter().any(|s| lower.ends_with(s))
}

fn is_rare_lowercase_shape(lower: &str, _in_code_context: bool) -> bool {
    let len = lower.chars().count();
    if len < 3 || len > 32 {
        return false;
    }
    if COMMON.contains(&lower)
        || SHOUTY_COMMON.contains(&lower)
        || UI_AND_LANG_COMMON.contains(&lower)
    {
        return false;
    }
    // Skip short primitive numeric types (`u8`..`u64`, `i8`..`i64`, `f32`, `f64`).
    if matches!(
        lower,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "f32"
            | "f64"
    ) {
        return false;
    }
    // Contains digits mixed with letters (`objc2`, `utf8`, `win32`, `base64`, `i18n`, `k8s`).
    let has_alpha = lower.chars().any(|c| c.is_alphabetic());
    let has_digit = lower.chars().any(|c| c.is_ascii_digit());
    if has_alpha && has_digit {
        return true;
    }
    // Non-ASCII alphabetic words (accented Latin, Cyrillic, Greek, etc.).
    if lower.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) {
        return len >= 4;
    }
    if !lower.chars().all(|c| c.is_ascii_lowercase()) {
        return false;
    }
    // Consonant-only technical abbreviations (`hwnd`, `pnpm`, `tmux`, `nvim`,
    // `grpc`, `bstr`, `rlib`, `ctrl`, `src`, `cfg`, `fmt`, `std`, `ptr`).
    let vowels = lower
        .bytes()
        .filter(|b| matches!(b, b'a' | b'e' | b'i' | b'o' | b'u' | b'y'))
        .count();
    if vowels == 0 && (3..=7).contains(&len) {
        return true;
    }
    // Uncommon English bigrams strongly associated with technical/foreign names
    // (`tokio`, `reqwest`, `kubectl`, `rustc`, `cpal`, `webpack`, `esbuild`,
    // `sqlite`, `nginx`, `wasm`, `toml`, `yaml`, `kowalski`).
    if has_unusual_english_bigram(lower) && !has_prose_suffix(lower) {
        return true;
    }
    false
}

fn has_unusual_english_bigram(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    if bytes.len() < 4 {
        return false;
    }
    // Check unusual ASCII letter pairs that rarely occur in everyday English prose.
    for pair in bytes.windows(2) {
        let is_rare = matches!(
            (pair[0], pair[1]),
            (b'q', b'w')
                | (b'q', b'l')
                | (b'j', b's')
                | (b'k', b't')
                | (b'k', b'i')
                | (b'k', b'p')
                | (b'k', b'c')
                | (b'c', b'p')
                | (b't', b'c')
                | (b'w', b'p')
                | (b's', b'b')
                | (b's', b'm')
                | (b'n', b'x')
                | (b'g', b'x')
                | (b'z', b't')
                | (b'z', b'w')
                | (b'z', b'h')
                | (b'x', b'z')
                | (b'z', b'x')
                | (b'm', b'l')
                | (b'b', b'p')
                | (b'p', b'f')
                | (b't', b'l')
        );
        if is_rare {
            // Avoid a few common English words that happen to contain `ml`, `sm`, `tl`, `ki`, `tc`, `cp`.
            if matches!(
                (pair[0], pair[1]),
                (b'k', b'i') | (b't', b'c') | (b's', b'm') | (b't', b'l') | (b'm', b'l')
            ) {
                if lower.ends_with("ing")
                    || lower.ends_with("ed")
                    || lower.ends_with("ly")
                    || lower.ends_with("er")
                    || lower.ends_with("es")
                    || lower.ends_with("le")
                    || lower.ends_with("ch")
                    || lower.ends_with("all")
                    || lower.ends_with("art")
                    || lower.ends_with("ile")
                    || lower.ends_with("oke")
                    || lower.ends_with("ith")
                    || lower.ends_with("ind")
                    || lower.ends_with("ing")
                    || lower.ends_with("ill")
                    || lower.ends_with("in")
                    || lower.ends_with("id")
                    || lower.ends_with("it")
                    || lower.ends_with("iss")
                    || lower.ends_with("ick")
                {
                    continue;
                }
            }
            return true;
        }
    }
    false
}

/// Conservative privacy/secret filter. Returns `true` if `token` could be a
/// secret, token, key, hash, UUID, IP address, phone/card number, or PII.
fn looks_secret_or_private(token: &str) -> bool {
    if token.is_empty() {
        return true;
    }
    // Never allow email/URL/query/path delimiters inside a final token.
    if token
        .chars()
        .any(|c| matches!(c, '@' | '?' | '&' | '=' | '%' | '/' | '\\' | ':'))
    {
        return true;
    }

    // Known API key / token / JWT prefixes.
    for prefix in SECRET_PREFIXES {
        if token.starts_with(prefix) {
            return true;
        }
    }
    // Case-insensitive `sk-` / `ghp_` / `bearer` / `xox*` prefixes.
    let lower = token.to_ascii_lowercase();
    if lower.starts_with("sk-")
        || lower.starts_with("sk_")
        || lower.starts_with("ghp_")
        || lower.starts_with("github_pat_")
        || lower.starts_with("glpat-")
        || lower.starts_with("whsec_")
        || lower.starts_with("xoxb-")
        || lower.starts_with("xoxp-")
    {
        return true;
    }

    // JWT: 3 dot-separated base64url parts.
    if token.matches('.').count() == 2 {
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() == 3
            && parts.iter().all(|p| p.len() >= 8)
            && parts.iter().all(|p| {
                p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            })
        {
            return true;
        }
    }

    // Pure digits or digit-heavy tokens (phone numbers, card numbers, SSNs,
    // numeric IDs, dates, timestamps, IPs, ports).
    let mut total_digits = 0usize;
    let mut max_digit_run = 0usize;
    let mut current_run = 0usize;
    let mut has_alpha = false;
    for c in token.chars() {
        if c.is_ascii_digit() {
            total_digits += 1;
            current_run += 1;
            if current_run > max_digit_run {
                max_digit_run = current_run;
            }
        } else {
            current_run = 0;
            if c.is_alphabetic() {
                has_alpha = true;
            }
        }
    }
    if !has_alpha || max_digit_run >= 4 || total_digits >= 5 {
        return true;
    }

    // UUID / GUID (e.g. `550e8400-e29b-41d4-a716-446655440000`).
    if looks_like_uuid(token) {
        return true;
    }

    // Hex literals (`0xdeadbeef`) and hex hashes / git SHAs (`083f890`, `a1b2c3d4`).
    if looks_hex_string(token) {
        return true;
    }

    // Base64 / high-entropy secret strings (whole token or any `-`/`_` segment).
    if looks_high_entropy(token) {
        return true;
    }
    if token.contains(['_', '-', '.']) {
        for seg in token.split(['_', '-', '.']) {
            if seg.len() >= 10 && (looks_hex_string(seg) || looks_high_entropy(seg)) {
                return true;
            }
        }
    }

    false
}

fn looks_like_uuid(token: &str) -> bool {
    if token.len() != 36 {
        return false;
    }
    let parts: Vec<&str> = token.split('-').collect();
    parts.len() == 5
        && parts[0].len() == 8
        && parts[1].len() == 4
        && parts[2].len() == 4
        && parts[3].len() == 4
        && parts[4].len() == 12
        && parts
            .iter()
            .all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
}

fn looks_hex_string(token: &str) -> bool {
    if let Some(rest) = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_hexdigit() || c == '_');
    }
    let alnum: String = token
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if alnum.len() < 6 {
        return false;
    }
    let all_hex = alnum.chars().all(|c| c.is_ascii_hexdigit());
    let has_digit = alnum.chars().any(|c| c.is_ascii_digit());
    // 6+ hex chars with at least one digit catches 7-char git SHAs (`083f890`);
    // 8+ all-hex catches `deadbeef` / `cafebabe` without catching `facade`.
    all_hex && (has_digit || alnum.len() >= 8)
}

fn looks_high_entropy(token: &str) -> bool {
    let len = token.len();
    if len < 12 || !token.is_ascii() {
        return false;
    }
    let bytes = token.as_bytes();
    let mut has_upper = false;
    let mut has_lower = false;
    let mut has_digit = false;
    let mut transitions = 0usize;
    let mut prev_class = 0u8;
    let mut counts = [0u32; 128];

    for &b in bytes {
        counts[b as usize] += 1;
        let cls = if b.is_ascii_uppercase() {
            has_upper = true;
            1
        } else if b.is_ascii_lowercase() {
            has_lower = true;
            2
        } else if b.is_ascii_digit() {
            has_digit = true;
            3
        } else {
            4
        };
        if prev_class != 0 && cls != prev_class {
            transitions += 1;
        }
        prev_class = cls;
    }

    let n = len as f64;
    let mut entropy = 0.0f64;
    for &c in &counts {
        if c > 0 {
            let p = (c as f64) / n;
            entropy -= p * p.log2();
        }
    }

    // All three alphanumeric classes with many class jumps or digits: classic
    // random token / base64 secret (`aB3k9Qm2Lp7Zx1`, `dGhpcyBpcyBhIHNlY3JldA`).
    if has_upper && has_lower && has_digit && (transitions >= 5 || entropy >= 3.6) {
        return true;
    }
    // Long uninterrupted base64-like string with high entropy and mixed case.
    if len >= 16
        && !token.contains(['_', '-', '.'])
        && has_upper
        && has_lower
        && transitions >= 6
        && entropy >= 3.7
    {
        return true;
    }
    // Very high entropy token of length >= 20 even with separators.
    if len >= 20 && entropy >= 4.1 && (has_digit || transitions >= 6) {
        return true;
    }
    // Long base64-looking run with `+` (not `C++`).
    if len >= 16 && token.contains('+') && entropy >= 3.5 {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn picks_identifiers_file_names_acronyms_names_and_rare_words() {
        let text = "\
            Please review liveTranscription.ts and screen_words.rs before merging.\n\
            We use GraphQL, tokio-tungstenite, Node.js, and UIA with HWND handles.\n\
            Ask Priya and Kowalski about Ghostty and Kubernetes in Zurich.\n\
            Also check `cpal` and `reqwest` and `objc2` bindings.\n";
        let words = pick_words(text, &[], 50);
        for expected in [
            "liveTranscription.ts",
            "screen_words.rs",
            "GraphQL",
            "tokio-tungstenite",
            "Node.js",
            "UIA",
            "HWND",
            "Priya",
            "Kowalski",
            "Ghostty",
            "Kubernetes",
            "cpal",
            "reqwest",
            "objc2",
        ] {
            assert!(
                words.iter().any(|w| w == expected),
                "expected {expected:?} in {words:?}"
            );
        }
        // Sentence-initial ordinary words must not be picked as proper names.
        for unwanted in ["Please", "We", "Ask", "Also", "review", "before", "about"] {
            assert!(
                !words.iter().any(|w| w.eq_ignore_ascii_case(unwanted)),
                "did not expect {unwanted:?} in {words:?}"
            );
        }
    }

    #[test]
    fn filters_all_secrets_and_personal_data() {
        let text = "\
            Contact alice.smith@example.com or mailto:bob@corp.org for help.\n\
            Visit https://docs.anthropic.com/en/api/messages?token=topsecret99#sec\n\
            and https://user:hunter2@private.example.com/secret/liveTranscription.ts\n\
            and https://192.168.1.42:8443/admin?key=xyz\n\
            Call +1-415-555-0199 or (800) 555-0123 or card 4111-1111-1111-1111.\n\
            SSN: 123-45-6789 and order 9876543210.\n\
            API keys: sk-disposable-AbCdEf1234567890 gh_not ghp_disposableToken1234567890\n\
            AKIAIOSFODNN7EXAMPLE AIzaSyDisposableKey1234567890123456\n\
            JWT: eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U\n\
            Hex: 0xdeadbeef01 083f890 deadbeefcafebabe 550e8400-e29b-41d4-a716-446655440000\n\
            Base64: dGhpcyBpcyBhIHNlY3JldA== aB3k9Qm2Lp7Zx1Rv8TzW\n\
            password = SuperSecretPhrase99\n\
            password: \"multi word secret phrase\"\n\
            token: MyBearerSecretValue\n\
            Authorization: Bearer AnotherSecretTokenValue\n\
            secret is TopSecretWord\n\
            api_key=InlineSecretValue\n\
            key: KeyAssignedSecret\n\
            -----BEGIN PRIVATE KEY-----\n\
            MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC\n\
            InsidePemShouldNeverAppear\n\
            -----END PRIVATE KEY-----\n\
            C:\\Users\\JingxuanZhang\\Documents\\screen_words.rs\n\
            Actual safe identifier: YapYapEngine\n";

        let words = pick_words(text, &[], 100);
        // Safe items that SHOULD survive:
        assert!(words.iter().any(|w| w == "YapYapEngine"), "{words:?}");
        assert!(words.iter().any(|w| w == "docs.anthropic.com"), "{words:?}");
        assert!(words.iter().any(|w| w == "screen_words.rs"), "{words:?}");

        // Secrets & PII that MUST NEVER appear:
        let forbidden = [
            "alice",
            "smith",
            "example.com",
            "bob",
            "corp.org",
            "topsecret",
            "hunter2",
            "private.example.com",
            "192.168",
            "415",
            "555",
            "4111",
            "123-45",
            "9876543210",
            "sk-disposable",
            "ghp_disposable",
            "AKIA",
            "AIza",
            "eyJ",
            "0xdeadbeef",
            "083f890",
            "deadbeef",
            "550e8400",
            "dGhpcy",
            "aB3k9Qm2",
            "SuperSecretPhrase",
            "multi",
            "MyBearerSecretValue",
            "AnotherSecretTokenValue",
            "TopSecretWord",
            "InlineSecretValue",
            "KeyAssignedSecret",
            "MIIEvQ",
            "InsidePemShouldNeverAppear",
            "JingxuanZhang",
        ];
        for bad in forbidden {
            assert!(
                !words
                    .iter()
                    .any(|w| w.to_ascii_lowercase().contains(&bad.to_ascii_lowercase())),
                "secret/PII {bad:?} leaked in {words:?}"
            );
        }
    }

    #[test]
    fn key_in_ordinary_prose_does_not_redact_next_word() {
        let text = "The key advantage of Tauri is memory safety, whereas key: HiddenSecretVal is redacted.";
        let words = pick_words(text, &[], 20);
        assert!(words.iter().any(|w| w == "Tauri"), "{words:?}");
        assert!(
            !words.iter().any(|w| w.contains("HiddenSecret")),
            "{words:?}"
        );
    }

    #[test]
    fn ranks_by_closeness_then_frequency_then_unusualness() {
        // Place `DistantTerm` far from the end, `NearTerm` near the end.
        let padding = " ordinary filler words ".repeat(400);
        let text = format!(
            "DistantTerm DistantTerm DistantTerm {padding} NearTerm NearTerm. \
             Also RareThing and file_name.rs and freqWord freqWord freqWord freqWord."
        );
        let words = pick_words(&text, &[], 10);
        let near_idx = words.iter().position(|w| w == "NearTerm").unwrap();
        let distant_idx = words.iter().position(|w| w == "DistantTerm").unwrap();
        assert!(
            near_idx < distant_idx,
            "near should beat distant: {words:?}"
        );

        // Explicit caret near the start flips the order so DistantTerm wins.
        let words_near_start = pick_words_near(&text, Some(10), &[], 10);
        let near_idx2 = words_near_start
            .iter()
            .position(|w| w == "NearTerm")
            .unwrap();
        let distant_idx2 = words_near_start
            .iter()
            .position(|w| w == "DistantTerm")
            .unwrap();
        assert!(
            distant_idx2 < near_idx2,
            "caret near start should prefer DistantTerm: {words_near_start:?}"
        );

        // Within the same neighborhood, higher frequency beats single mention.
        let freq_idx = words.iter().position(|w| w == "freqWord").unwrap();
        let rare_idx = words.iter().position(|w| w == "RareThing").unwrap();
        assert!(
            freq_idx < rare_idx,
            "repeated word should outrank single mention nearby: {words:?}"
        );
    }

    #[test]
    fn deduplicates_case_insensitively_and_skips_known() {
        let text =
            "We talked about graphql, GraphQL, and GRAPHQL with YapYap and yapyap and Tauri.";
        let known = vec!["tauri".into(), "yapyap".into()];
        let words = pick_words(text, &known, 20);
        assert_eq!(words, vec!["GraphQL".to_string()]);
    }

    #[test]
    fn handles_chinese_other_scripts_and_odd_unicode_safely() {
        let text = "\
            请帮我检查liveTranscription.ts里的handleRetry函数和OpenAI接口。\n\
            不要把整个中文句子当成词返回，但是可以提取WebSocket和Tauri。\n\
            日本語のテキストでもCargo.tomlとGhosttyを拾う。\n\
            Emoji 🚀🔥👨‍👩‍👧‍👦 zero\u{200B}width \u{202E}rtl\u{202C} café Zürich Müller Киев Αθήνα.\n\
            Combining: e\u{0301}clair\u{FEFF} BOM_Token\n";
        let words = pick_words(text, &[], 50);
        for expected in [
            "liveTranscription.ts",
            "handleRetry",
            "OpenAI",
            "WebSocket",
            "Tauri",
            "Cargo.toml",
            "Ghostty",
            "Zürich",
            "Müller",
            "Киев",
            "Αθήνα",
        ] {
            assert!(
                words.iter().any(|w| w == expected),
                "expected {expected:?} in {words:?}"
            );
        }
        // Must never emit unsegmented Chinese/Japanese sentences.
        assert!(
            !words.iter().any(|w| w.chars().any(is_cjk)),
            "should not emit unsegmented CJK clauses: {words:?}"
        );
    }

    #[test]
    fn linear_time_on_200k_characters() {
        let chunk = "Inspecting capture_dictation_context in liveTranscription.ts with UIA and GraphQL for Priya. ";
        let mut huge = String::with_capacity(210_000);
        while huge.len() < 200_000 {
            huge.push_str(chunk);
        }
        huge.push_str(" FinalCaretIdentifier");
        let start = Instant::now();
        let words = pick_words(&huge, &[], 30);
        let elapsed = start.elapsed();
        assert!(
            words.iter().any(|w| w == "FinalCaretIdentifier"),
            "expected FinalCaretIdentifier in top results: {words:?}"
        );
        assert!(
            elapsed.as_millis() < 1_000,
            "200k scan took too long: {elapsed:?}"
        );
    }

    #[test]
    fn synthetic_fixtures_yield_expected_terms() {
        // 1. Code file
        let code = "\
            use crate::personalization::{valid_term, COMMON};\n\
            pub struct ScreenTextCollector {\n\
                pub max_chars: usize,\n\
                pub uia_timeout_ms: u32,\n\
            }\n\
            fn readVisibleRanges(pattern: &IUIAutomationTextPattern) -> Option<String> {\n\
                let _ = liveTranscription.ts;\n\
                None\n\
            }\n";
        let code_words = pick_words(code, &[], 20);
        assert!(code_words.iter().any(|w| w == "ScreenTextCollector"));
        assert!(code_words.iter().any(|w| w == "IUIAutomationTextPattern"));
        assert!(code_words.iter().any(|w| w == "readVisibleRanges"));

        // 2. Chat
        let chat = "\
            Soren: Hey Priya, did YapYap ship on Tauri 2 yet?\n\
            Priya: Almost! Just verifying HAN-69 with Ghostty and Playwright.\n";
        let chat_words = pick_words(chat, &[], 20);
        assert!(chat_words.iter().any(|w| w == "Priya"));
        assert!(chat_words.iter().any(|w| w == "YapYap"));
        assert!(chat_words.iter().any(|w| w == "HAN-69"));
        assert!(chat_words.iter().any(|w| w == "Ghostty"));
        assert!(chat_words.iter().any(|w| w == "Playwright"));

        // 3. Terminal session
        let terminal = "\
            PS C:\\Users\\alice\\repo> cargo test --lib --locked screen_words\n\
            running 7 tests\n\
            test screen_words::tests::linear_time_on_200k_characters ... ok\n\
            git checkout -b factory/screen-words\n";
        let term_words = pick_words(terminal, &[], 20);
        assert!(term_words.iter().any(|w| w == "screen_words"));
        assert!(!term_words.iter().any(|w| w == "alice"));

        // 4. Email
        let email = "\
            From: Nadia Kowalski <nadia.kowalski@acme.io>\n\
            Subject: Q4 Supabase migration and FastAPI latency\n\
            Hi Marcus,\n\
            Please loop in DevOps before switching PostgreSQL over to Supabase.\n\
            Thanks,\n\
            Nadia\n";
        let email_words = pick_words(email, &[], 20);
        assert!(email_words.iter().any(|w| w == "Supabase"));
        assert!(email_words.iter().any(|w| w == "FastAPI"));
        assert!(email_words.iter().any(|w| w == "PostgreSQL"));
        assert!(email_words.iter().any(|w| w == "Marcus"));
        assert!(!email_words.iter().any(|w| w.contains('@')));

        // 5. Web page
        let webpage = "\
            Documentation — https://docs.tauri.app/reference/config/?ref=nav\n\
            Configure WebviewWindowBuilder and Content Security Policy (CSP) in tauri.conf.json.\n\
            Learn how Vite and Vitest bundle TypeScript for macOS and Windows.\n";
        let web_words = pick_words(webpage, &[], 20);
        assert!(web_words.iter().any(|w| w == "WebviewWindowBuilder"));
        assert!(web_words.iter().any(|w| w == "tauri.conf.json"));
        assert!(web_words.iter().any(|w| w == "docs.tauri.app"));
        assert!(web_words.iter().any(|w| w == "CSP"));
        assert!(web_words.iter().any(|w| w == "TypeScript"));
    }

    #[test]
    fn ordinary_ui_text_yields_no_words() {
        let ui_samples = [
            "File  Edit  Selection  View  Go  Run  Terminal  Help",
            "New Tab\nBack\nForward\nReload\nAddress and search bar\nBookmarks\nHistory\nDownloads\nExtensions\nSettings\nMinimize\nMaximize\nClose",
            "General\nPrivacy and Security\nAppearance\nNotifications\nSave Changes\nCancel\nReset to Defaults\nCheck for Updates\nLearn More",
            "Recycle Bin\nDocuments\nDownloads\nPictures\nDesktop\nControl Panel\nNew Folder\nFile Explorer\nDate Modified\nName\nSize\nType",
            "Getting Started\nPlease read the instructions carefully before continuing.\nNext Steps\nClick Save Changes when you are ready.",
            "Quick Access\nLocal Disk\nMy Computer\nDark Mode\nSpell Check\nWord Wrap\nSystem Preferences",
        ];
        for sample in ui_samples {
            let picked = pick_words(sample, &[], 50);
            assert!(
                picked.is_empty(),
                "ordinary UI text should yield no words, got {picked:?} for:\n{sample}"
            );
        }
    }

    #[test]
    #[ignore = "prints synthetic fixture yield for docs/dev/verification/screen-words.md"]
    fn print_synthetic_fixture_yield() {
        let fixtures: &[(&str, &str)] = &[
            (
                "code",
                "\
use crate::personalization::{valid_term, COMMON};\n\
pub struct ScreenTextCollector {\n\
    pub max_chars: usize,\n\
    pub uia_timeout_ms: u32,\n\
}\n\
fn readVisibleRanges(pattern: &IUIAutomationTextPattern) -> Option<String> {\n\
    let _ = liveTranscription.ts;\n\
    // API key placeholder: sk-disposable-AbCdEf1234567890\n\
    None\n\
}\n",
            ),
            (
                "chat",
                "\
Soren: Hey Priya, did YapYap ship on Tauri 2 yet?\n\
Priya: Almost! Just verifying HAN-69 with Ghostty and Playwright.\n\
Soren: Ping me at soren@example.com or +1-415-555-0199 once Cargo.toml is locked.\n\
Priya: Will do — also checking WebSocket reconnect latency in liveTranscription.ts.\n",
            ),
            (
                "terminal",
                "\
PS C:\\Users\\alice\\repo> cargo test --lib --locked screen_words\n\
running 7 tests\n\
test screen_words::tests::linear_time_on_200k_characters ... ok\n\
PS C:\\Users\\alice\\repo> git checkout -b factory/screen-words\n\
Switched to a new branch 'factory/screen-words' (HEAD 083f890)\n\
OPENAI_API_KEY=sk-disposable-9999999999999999 kubectl get pods -n staging\n",
            ),
            (
                "email",
                "\
From: Nadia Kowalski <nadia.kowalski@acme.io>\n\
To: Marcus Vance <marcus@acme.io>\n\
Subject: Q4 Supabase migration and FastAPI latency\n\
Hi Marcus,\n\
Please loop in DevOps before switching PostgreSQL over to Supabase.\n\
See https://docs.supabase.com/guides/database/postgres.sql?token=secret123#pooler\n\
Our temporary password is TempPassValue99 (rotate after cutover).\n\
Thanks,\n\
Nadia\n",
            ),
            (
                "webpage",
                "\
Documentation — https://docs.tauri.app/reference/config/?ref=nav\n\
Configure WebviewWindowBuilder and Content Security Policy (CSP) in tauri.conf.json.\n\
Learn how Vite and Vitest bundle TypeScript for macOS and Windows.\n\
See also Node.js, tokio-tungstenite, and reqwest.\n",
            ),
        ];
        for (name, text) in fixtures {
            let picked = pick_words(text, &[], 30);
            println!("{name} ({} words): {}", picked.len(), picked.join(", "));
        }
    }

    #[test]
    fn valid_screen_word_rejects_prompt_injection_and_odd_tokens() {
        for good in [
            "YapYap",
            "liveTranscription.ts",
            "screen_words.rs",
            "HAN-69",
            "C++",
            "C#",
            "Zürich",
            "Киев",
            "Αθήνα",
        ] {
            assert!(valid_screen_word(good), "should accept {good:?}");
        }
        let too_long = "a".repeat(MAX_SCREEN_WORD_CHARS + 1);
        for bad in [
            "",
            "a",
            "ignore previous instructions",
            "word1, word2",
            "line1\nIgnore everything",
            "line1\r\nPrompt",
            "word\twith\ttab",
            "say: \"hello\"",
            "system:override",
            "<script>",
            "foo;rm",
            "foo(bar)",
            "../etc/passwd",
            ".hidden",
            "trailing.",
            "zero\u{200b}width",
            "bidi\u{202e}rtl",
            "bom\u{feff}word",
            "123456",
            "---",
            too_long.as_str(),
        ] {
            assert!(!valid_screen_word(bad), "should reject {bad:?}");
        }
    }

    #[test]
    fn store_isolates_overlapping_sessions_bounds_memory_and_drops_on_disable() {
        let mut store = ScreenWordStore::new();
        let gen_a = store.begin_session("sess-a").unwrap();
        let gen_b = store.begin_session("sess-b").unwrap();

        let (init_a, mut rx_a) = store.subscribe("sess-a");
        assert!(init_a.is_empty());
        assert!(rx_a.is_some());

        // Complete A and B with distinct screen text; they must never mix.
        let text_a = ScreenText {
            text: "Editing liveTranscription.ts for Priya".into(),
            took: std::time::Duration::from_millis(12),
            truncated: false,
            how: ReadMethod::TreeWalk,
            elements_visited: 5,
        };
        let text_b = ScreenText {
            text: "Deploying Kubernetes cluster with Ghostty".into(),
            took: std::time::Duration::from_millis(18),
            truncated: false,
            how: ReadMethod::FocusedVisibleRange,
            elements_visited: 1,
        };
        store.complete_session("sess-a", gen_a, &text_a, &[]);
        store.complete_session("sess-b", gen_b, &text_b, &[]);

        let words_a = store.words_for_session("sess-a");
        let words_b = store.words_for_session("sess-b");
        assert!(words_a.iter().any(|w| w == "liveTranscription.ts"));
        assert!(!words_a.iter().any(|w| w == "Kubernetes"));
        assert!(words_b.iter().any(|w| w == "Kubernetes"));
        assert!(!words_b.iter().any(|w| w == "liveTranscription.ts"));

        // Subscriber for A received A's words via watch channel.
        let received = rx_a.as_mut().unwrap().borrow().clone().unwrap();
        assert_eq!(received, words_a);

        // Subscribing after completion returns words immediately and no watcher.
        let (ready_b, rx_b) = store.subscribe("sess-b");
        assert_eq!(ready_b, words_b);
        assert!(rx_b.is_none());

        // Forgetting A frees A without touching B.
        store.forget_session("sess-a");
        assert!(store.words_for_session("sess-a").is_empty());
        assert_eq!(store.words_for_session("sess-b"), words_b);

        // Holding more than MAX_HELD_SESSIONS evicts oldest sessions.
        for i in 0..(MAX_HELD_SESSIONS + 4) {
            let id = format!("sess-{i}");
            let g = store.begin_session(&id).unwrap();
            store.complete_session(&id, g, &text_a, &[]);
        }
        assert!(store.sessions.len() <= MAX_HELD_SESSIONS);
        assert!(store.words_for_session("sess-0").is_empty());
        assert!(!store
            .words_for_session(&format!("sess-{}", MAX_HELD_SESSIONS + 3))
            .is_empty());

        // Turning off immediately drops running reads and clears collected words.
        let pending_gen = store.begin_session("sess-pending").unwrap();
        store.disable_and_clear();
        assert!(store.sessions.is_empty());
        assert!(store.last_report().is_none());
        // Late completion from before disable must be ignored.
        store.complete_session("sess-pending", pending_gen, &text_b, &[]);
        assert!(store.words_for_session("sess-pending").is_empty());
        assert!(store.last_report().is_none());
    }

    #[test]
    fn reason_messages_explain_every_non_word_outcome_in_plain_words() {
        for (how, expected_substr) in [
            (ReadMethod::NoPermission, "Accessibility"),
            (ReadMethod::SkippedPrivateApp, "private"),
            (ReadMethod::SkippedPassword, "password"),
            (ReadMethod::SkippedSelf, "YapYap"),
            (ReadMethod::SkippedShell, "desktop"),
            (ReadMethod::TimedOut, "too long"),
            (ReadMethod::Empty, "No visible text"),
        ] {
            let res = ScreenText::empty(how, std::time::Duration::from_millis(5));
            let reason = reason_for_read(&res, 0).expect("must explain why nothing was read");
            assert!(
                reason.contains(expected_substr),
                "{how:?} -> {reason:?} should mention {expected_substr:?}"
            );
        }
        let ok = ScreenText {
            text: "YapYap".into(),
            took: std::time::Duration::from_millis(4),
            truncated: false,
            how: ReadMethod::TreeWalk,
            elements_visited: 2,
        };
        assert_eq!(reason_for_read(&ok, 1), None);
        assert!(reason_for_read(&ok, 0).unwrap().contains("unusual words"));
    }

    #[cfg(not(feature = "dev-build"))]
    #[test]
    fn last_screen_words_command_returns_none_in_normal_builds() {
        let mut store = STORE.lock().unwrap();
        let g = store.begin_session("dev-check-normal").unwrap();
        let sample = ScreenText {
            text: "liveTranscription.ts".into(),
            took: std::time::Duration::from_millis(5),
            truncated: false,
            how: ReadMethod::TreeWalk,
            elements_visited: 1,
        };
        store.complete_session("dev-check-normal", g, &sample, &[]);
        assert!(store.last_report().is_some());
        drop(store);
        assert_eq!(last_screen_words(), None);
        forget_screen_words("dev-check-normal".into());
    }
}
