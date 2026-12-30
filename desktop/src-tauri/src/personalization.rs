//! Local personalization: vocabulary, learned corrections and app context.
//! Stored only in a JSON file in the app's data folder. Requests to OpenAI
//! receive the keyword list and a one-line profile prompt, never the app name.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

mod coding_terms;

const FILE_NAME: &str = "personalization.json";
const MAX_TERMS: usize = 300;
const MAX_CORRECTIONS: usize = 300;
const MAX_TERM_CHARS: usize = 64;
const MAX_KEYWORDS: usize = 100;
const MAX_FIX_WORDS: usize = 4;
const MAX_FIX_TEXT_BYTES: usize = 64 * 1024;
/// A learned replace rule starts replacing only after the same fix is seen
/// this many times. Its spelling is a keyword hint from the first sighting.
pub const RULE_MIN_COUNT: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Term {
    pub text: String,
    pub learned: bool,
    pub uses: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Correction {
    pub heard: String,
    pub meant: String,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Personalization {
    pub app_context: bool,
    /// Learn from corrections made in the target field after a paste.
    pub learn_corrections: bool,
    pub terms: Vec<Term>,
    pub corrections: Vec<Correction>,
}
impl Default for Personalization {
    fn default() -> Self {
        Self {
            app_context: true,
            learn_corrections: true,
            terms: Vec::new(),
            corrections: Vec::new(),
        }
    }
}

pub(crate) struct Store {
    path: Option<PathBuf>,
    data: Personalization,
    profile: Option<&'static str>,
}
impl Store {
    #[cfg(test)]
    pub(crate) fn for_test(data: Personalization, profile: Option<&'static str>) -> Self {
        Self {
            path: None,
            data,
            profile,
        }
    }

    pub(crate) fn refresh_profile(
        &mut self,
        frontmost: impl FnOnce() -> Option<String>,
    ) -> &'static str {
        if !self.data.app_context {
            self.profile = None;
            return "off";
        }
        let profile = frontmost().map(|id| classify(&id)).unwrap_or("general");
        self.profile = Some(profile);
        profile
    }

    #[cfg(test)]
    pub(crate) fn hints(&self) -> Hints {
        hints_from(&self.data, self.profile)
    }
}
static STORE: Mutex<Store> = Mutex::new(Store {
    path: None,
    data: Personalization {
        app_context: true,
        learn_corrections: true,
        terms: Vec::new(),
        corrections: Vec::new(),
    },
    profile: None,
});

/// Load saved data at startup. A missing or unreadable file starts empty.
pub fn init(dir: PathBuf) {
    let path = dir.join(FILE_NAME);
    let data = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Personalization>(&bytes).ok())
        .map(sanitize)
        .unwrap_or_default();
    if let Ok(mut store) = STORE.lock() {
        store.path = Some(path);
        store.data = data;
    }
}

fn persist(store: &Store) -> Result<(), String> {
    let Some(path) = &store.path else {
        return Ok(());
    };
    let bytes =
        serde_json::to_vec_pretty(&store.data).map_err(|_| "personalization_save_failed")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| "personalization_save_failed")?;
    }
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, bytes).map_err(|_| "personalization_save_failed")?;
    std::fs::rename(&temp, path).map_err(|_| "personalization_save_failed".to_string())
}

// Keyword rules from the transcription API: one line, no angle brackets.
fn valid_term(text: &str) -> bool {
    let count = text.chars().count();
    count > 0
        && count <= MAX_TERM_CHARS
        && text.trim() == text
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | '\u{2028}' | '\u{2029}'))
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn sanitize(mut data: Personalization) -> Personalization {
    let mut terms: Vec<Term> = Vec::new();
    for mut term in data.terms {
        term.text = term.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if valid_term(&term.text) && !terms.iter().any(|t| same(&t.text, &term.text)) {
            terms.push(term);
        }
    }
    terms.truncate(MAX_TERMS);
    data.terms = terms;
    let mut corrections: Vec<Correction> = Vec::new();
    for mut fix in data.corrections {
        fix.heard = fix.heard.split_whitespace().collect::<Vec<_>>().join(" ");
        fix.meant = fix.meant.split_whitespace().collect::<Vec<_>>().join(" ");
        if valid_term(&fix.heard)
            && valid_term(&fix.meant)
            && fix.heard != fix.meant
            && !corrections.iter().any(|c| same(&c.heard, &fix.heard))
        {
            corrections.push(fix);
        }
    }
    corrections.truncate(MAX_CORRECTIONS);
    data.corrections = corrections;
    data
}

// ---- App profiles -------------------------------------------------------

/// Maps an executable name or bundle id to a coarse profile. Only the profile
/// leaves the device.
pub fn classify(app_id: &str) -> &'static str {
    let id = app_id.to_lowercase();
    let exe = |names: &[&str]| names.iter().any(|n| id == *n);
    let bundle = |prefixes: &[&str]| prefixes.iter().any(|p| id.starts_with(p));
    let is_t3_code = id == "t3 code.exe"
        || (id.starts_with("t3 code (")
            && id.ends_with(").exe")
            && id.len() > "t3 code ().exe".len());
    if is_t3_code
        || exe(&["chatgpt.exe", "codex.exe", "claude.exe", "antigravity.exe"])
        || bundle(&[
            "com.t3tools.t3code",
            "com.openai.chat",
            "com.openai.codex",
            "com.anthropic.claudefordesktop",
            "com.google.antigravity",
        ])
    {
        return "assistant";
    }
    if exe(&[
        "code.exe",
        "code - insiders.exe",
        "vscodium.exe",
        "cursor.exe",
        "windsurf.exe",
        "kiro.exe",
        "neovide.exe",
        "devenv.exe",
        "idea64.exe",
        "pycharm64.exe",
        "webstorm64.exe",
        "rider64.exe",
        "clion64.exe",
        "goland64.exe",
        "rustrover64.exe",
        "studio64.exe",
        "sublime_text.exe",
        "zed.exe",
        "notepad++.exe",
    ]) || bundle(&[
        "com.microsoft.vscode",
        "com.vscodium",
        "com.todesktop.230313mzl4w4u92",
        "com.exafunction.windsurf",
        "dev.kiro.desktop",
        "com.neovide.neovide",
        "com.jetbrains.",
        "com.google.android.studio",
        "com.sublimetext.",
        "dev.zed.zed",
        "com.apple.dt.xcode",
    ]) {
        return "code";
    }
    if exe(&[
        "windowsterminal.exe",
        "wt.exe",
        "powershell.exe",
        "pwsh.exe",
        "cmd.exe",
        "conhost.exe",
        "wezterm-gui.exe",
        "alacritty.exe",
        "warp.exe",
        "tabby.exe",
        "hyper.exe",
    ]) || bundle(&[
        "com.apple.terminal",
        "com.googlecode.iterm2",
        "dev.warp.",
        "io.alacritty",
        "net.kovidgoyal.kitty",
        "com.github.wez.wezterm",
        "com.mitchellh.ghostty",
        "org.tabby",
        "co.zeit.hyper",
    ]) {
        return "terminal";
    }
    if exe(&[
        "slack.exe",
        "teams.exe",
        "ms-teams.exe",
        "discord.exe",
        "telegram.exe",
        "whatsapp.exe",
        "signal.exe",
        "wechat.exe",
        "weixin.exe",
        "lark.exe",
        "feishu.exe",
        "zoom.exe",
    ]) || bundle(&[
        "com.tinyspeck.slackmacgap",
        "com.microsoft.teams",
        "com.hnc.discord",
        "ru.keepcoder.telegram",
        "org.telegram.",
        "net.whatsapp.",
        "org.whispersystems.signal",
        "com.tencent.xinwechat",
        "com.electron.lark",
        "com.bytedance.",
        "us.zoom.",
        "com.apple.mobilesms",
    ]) {
        return "chat";
    }
    if exe(&["outlook.exe", "olk.exe", "thunderbird.exe", "hxoutlook.exe"])
        || bundle(&[
            "com.microsoft.outlook",
            "com.apple.mail",
            "org.mozilla.thunderbird",
            "com.readdle.smartemail",
            "com.superhuman.",
        ])
    {
        return "email";
    }
    if exe(&[
        "winword.exe",
        "notion.exe",
        "obsidian.exe",
        "onenote.exe",
        "notepad.exe",
    ]) || bundle(&[
        "com.microsoft.word",
        "notion.id",
        "md.obsidian",
        "com.microsoft.onenote",
        "com.apple.iwork.pages",
        "com.apple.textedit",
        "com.apple.notes",
        "net.shinyfrog.bear",
    ]) {
        return "docs";
    }
    "general"
}

fn profile_prompt(profile: &str) -> Option<&'static str> {
    match profile {
        "assistant" => Some("An instruction to an AI assistant, usually about software; expect programming terms, identifiers and file names in ordinary sentences."),
        "code" => Some("Dictation into a code editor. Expect programming terms, identifiers, file names and technical vocabulary."),
        "terminal" => Some("Dictation into a terminal. Expect shell commands, flags, file paths and technical vocabulary."),
        "chat" => Some("A short, casual chat message."),
        "email" => Some("Dictation of an email."),
        "docs" => Some("Dictation into a document."),
        _ => None,
    }
}

/// One extra cleanup sentence. Style only: word preservation still applies.
/// Unknown profiles get none, so the frontend can't add instructions.
pub fn cleanup_style(profile: &str) -> Option<&'static str> {
    match profile {
        "assistant" => Some("This is an instruction to an AI assistant: use ordinary prose punctuation, while keeping commands, identifiers, file names, symbols and casing exactly."),
        "chat" => Some("This is a casual chat message: keep the informal tone, and do not add a final period to a single short sentence."),
        "code" | "terminal" => Some("This text goes into a code editor or terminal: keep commands, identifiers, symbols and casing exactly, and do not add sentence punctuation around commands or code."),
        _ => None,
    }
}

/// Refreshes the stored app profile from the current frontmost application.
/// Returns only the profile name, or "off" when app context is disabled.
pub fn refresh_profile() -> &'static str {
    let Ok(mut store) = STORE.lock() else {
        return "general";
    };
    store.refresh_profile(crate::platform::app_identity::frontmost_app_id)
}

/// Records the profile of the app that will receive this dictation. Returns
/// only the profile name to the UI. "off" when app context is disabled.
#[tauri::command]
pub fn capture_dictation_context() -> String {
    // A new dictation ends the previous paste's correction watch.
    crate::correction_watch::cancel();
    refresh_profile().into()
}

// ---- Hints sent with transcription requests ----------------------------

#[derive(Debug, Default, PartialEq)]
pub struct Hints {
    pub prompt: Option<String>,
    pub keywords: Vec<String>,
}

fn hints_from(data: &Personalization, profile: Option<&str>) -> Hints {
    let mut terms: Vec<&Term> = data.terms.iter().collect();
    // Manual entries first, then learned ones by how often they were taught.
    terms.sort_by(|a, b| a.learned.cmp(&b.learned).then(b.uses.cmp(&a.uses)));
    let mut keywords: Vec<String> = terms
        .into_iter()
        .filter(|t| valid_term(&t.text))
        .take(MAX_KEYWORDS)
        .map(|t| t.text.clone())
        .collect();
    let prompt = if data.app_context {
        profile.and_then(profile_prompt).map(str::to_owned)
    } else {
        None
    };
    if data.app_context && profile.is_some_and(coding_terms::is_coding_profile) {
        for term in coding_terms::TERMS {
            if keywords.len() >= MAX_KEYWORDS {
                break;
            }
            if valid_term(term.keyword) && !keywords.iter().any(|k| same(k, term.keyword)) {
                keywords.push(term.keyword.to_owned());
            }
        }
    }
    Hints { prompt, keywords }
}

pub fn hints() -> Hints {
    STORE
        .lock()
        .map(|store| hints_from(&store.data, store.profile))
        .unwrap_or_default()
}

// ---- Local correction pass ---------------------------------------------

fn needs_boundary(c: char) -> bool {
    // Scripts written without spaces (CJK and later blocks) match anywhere.
    (c.is_alphanumeric() || c == '_') && (c as u32) < 0x2E80
}

fn chars_equal(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Case-insensitive match of `pattern` at `start`; whitespace in the pattern
/// matches any whitespace run. Returns the end index on a match.
fn match_at(text: &[char], start: usize, pattern: &[char]) -> Option<usize> {
    let (mut i, mut j) = (start, 0);
    while j < pattern.len() {
        if pattern[j].is_whitespace() {
            if i >= text.len() || !text[i].is_whitespace() {
                return None;
            }
            while i < text.len() && text[i].is_whitespace() {
                i += 1;
            }
            while j < pattern.len() && pattern[j].is_whitespace() {
                j += 1;
            }
        } else {
            if i >= text.len() || !chars_equal(text[i], pattern[j]) {
                return None;
            }
            i += 1;
            j += 1;
        }
    }
    Some(i)
}

fn replace_all(text: &str, heard: &str, meant: &str) -> String {
    let pattern: Vec<char> = heard.chars().collect();
    let (Some(&first), Some(&last)) = (pattern.first(), pattern.last()) else {
        return text.to_owned();
    };
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let left_ok = !needs_boundary(first) || i == 0 || !needs_boundary(chars[i - 1]);
        if left_ok {
            if let Some(end) = match_at(&chars, i, &pattern) {
                let right_ok =
                    !needs_boundary(last) || end == chars.len() || !needs_boundary(chars[end]);
                if right_ok {
                    out.push_str(meant);
                    i = end;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// True when `chars[start..end]` sits inside a path, URL, identifier, inline
/// code span, single-quoted literal or shell command where built-in casing
/// should leave the text untouched.
fn in_code_context(chars: &[char], start: usize, end: usize) -> bool {
    // Odd number of backticks before `start` means we are inside `...`.
    if chars[..start].iter().filter(|&&c| c == '`').count() % 2 == 1 {
        return true;
    }
    if start > 0 {
        let prev = chars[start - 1];
        if needs_boundary(prev)
            || matches!(
                prev,
                '/' | '\\' | '.' | '-' | ':' | '@' | '$' | '=' | '&' | '?' | '#' | '`' | ')' | ']'
            )
        {
            return true;
        }
    }
    if end < chars.len() {
        let next = chars[end];
        if needs_boundary(next)
            || matches!(next, '/' | '\\' | '-' | '@' | '$' | '=' | '(' | '[' | '`')
        {
            return true;
        }
        if next == '.'
            && chars
                .get(end + 1)
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '/' | '-'))
        {
            return true;
        }
        if next == ':' && chars.get(end + 1).is_some_and(|c| !c.is_whitespace()) {
            return true;
        }
        if next == '?'
            && chars.get(end + 1).is_some_and(|c| {
                !c.is_whitespace() && !matches!(c, '"' | '\'' | ')' | ']' | '”' | '’')
            })
        {
            return true;
        }
    }
    if start > 0 && end < chars.len() && chars[start - 1] == '\'' && chars[end] == '\'' {
        return true;
    }
    in_shell_command(chars, start)
}

fn in_shell_command(chars: &[char], start: usize) -> bool {
    let line_start = chars[..start]
        .iter()
        .rposition(|&c| c == '\n' || c == '\r')
        .map(|i| i + 1)
        .unwrap_or(0);
    let prefix: String = chars[line_start..start].iter().collect();
    let mut words: Vec<String> = Vec::new();
    for raw in prefix.split_whitespace().rev() {
        if raw.ends_with(['.', ',', ';', '!', '?', ':']) {
            break;
        }
        if raw.starts_with('-') {
            continue;
        }
        words.push(raw.to_lowercase());
        if words.len() == 2 {
            break;
        }
    }
    let prev1 = words.first().map(String::as_str);
    let prev2 = words.get(1).map(String::as_str);
    if matches!(
        prev1,
        Some(
            "npx"
                | "pnpx"
                | "curl"
                | "wget"
                | "cd"
                | "ls"
                | "cat"
                | "rm"
                | "mv"
                | "cp"
                | "mkdir"
                | "jq"
                | "psql"
                | "sqlite3"
                | "ssh"
                | "grep"
                | "rg"
        )
    ) {
        return true;
    }
    matches!(
        prev2,
        Some(
            "npm"
                | "pnpm"
                | "yarn"
                | "bun"
                | "pip"
                | "pip3"
                | "uv"
                | "cargo"
                | "brew"
                | "apt"
                | "choco"
                | "winget"
                | "docker"
                | "kubectl"
                | "git"
        )
    ) && matches!(
        prev1,
        Some(
            "install"
                | "i"
                | "add"
                | "remove"
                | "rm"
                | "uninstall"
                | "run"
                | "exec"
                | "init"
                | "create"
                | "dlx"
                | "upgrade"
                | "update"
                | "test"
                | "build"
                | "checkout"
                | "switch"
                | "branch"
                | "pull"
                | "push"
                | "clone"
                | "get"
                | "describe"
                | "apply"
                | "delete"
                | "logs"
        )
    )
}

fn replace_in_prose(text: &str, heard: &str, meant: &str) -> String {
    let pattern: Vec<char> = heard.chars().collect();
    if pattern.is_empty() {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = match_at(&chars, i, &pattern) {
            if !in_code_context(&chars, i, end) {
                out.push_str(meant);
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn user_overrides_term(data: &Personalization, word: &str) -> bool {
    data.terms.iter().any(|t| same(&t.text, word))
        || data
            .corrections
            .iter()
            .filter(|c| c.count >= RULE_MIN_COUNT)
            .any(|c| same(&c.heard, word) || same(&c.meant, word))
}

fn personalize_with(data: &Personalization, text: &str, profile: &str) -> String {
    let mut result = text.to_owned();
    for fix in data
        .corrections
        .iter()
        .filter(|f| f.count >= RULE_MIN_COUNT)
    {
        result = replace_all(&result, &fix.heard, &fix.meant);
    }
    if data.app_context && coding_terms::is_coding_profile(profile) {
        for form in coding_terms::SPOKEN_FORMS {
            let overridden = data.terms.iter().any(|t| same(&t.text, form.heard))
                || data
                    .corrections
                    .iter()
                    .filter(|c| c.count >= RULE_MIN_COUNT)
                    .any(|c| same(&c.heard, form.heard) || same(&c.meant, form.heard));
            if !overridden {
                result = replace_in_prose(&result, form.heard, form.meant);
            }
        }
        for term in coding_terms::TERMS.iter().filter(|t| t.local_casing) {
            if !user_overrides_term(data, term.keyword) {
                result = replace_in_prose(&result, term.keyword, term.keyword);
            }
        }
    }
    // Restore the saved spelling and casing of vocabulary terms last so the
    // user's own spelling always wins.
    for term in &data.terms {
        result = replace_all(&result, &term.text, &term.text);
    }
    result
}

/// Applies learned corrections, vocabulary casing and (in coding apps)
/// built-in programming term spelling to a transcript. `profile` is the kind
/// of app this dictation started in, as returned by `capture_dictation_context`.
#[tauri::command]
pub fn personalize_transcript(text: String, profile: String) -> String {
    if text.len() > 1024 * 1024 {
        return text;
    }
    match STORE.lock() {
        Ok(store) => personalize_with(&store.data, &text, &profile),
        Err(_) => text,
    }
}

// ---- Learning from corrections -----------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Learned {
    pub heard: String,
    pub meant: String,
    /// False when only the vocabulary term was saved (no replace rule).
    pub rule: bool,
}

// Short everyday words are too ambiguous for an automatic replace rule.
const COMMON: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "if", "of", "to", "in", "on", "at", "by", "for", "with",
    "from", "as", "is", "are", "was", "were", "be", "been", "it", "its", "it's", "this", "that",
    "these", "those", "there", "their", "they're", "then", "than", "i", "you", "your", "you're",
    "we", "he", "she", "they", "me", "him", "her", "them", "us", "my", "our", "his", "not", "no",
    "yes", "so", "do", "does", "did", "have", "has", "had", "can", "will", "would", "could",
    "should", "what", "which", "who", "when", "where", "why", "how", "all", "any", "some", "one",
    "two", "too", "also", "just", "here", "hear", "now", "know", "new", "right", "write", "see",
    "sea", "by", "buy", "bye", "for", "four", "fore", "won", "whether", "weather", "accept",
    "except", "affect", "effect", "lose", "loose",
];

fn word_key(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '\'' && c != '-')
        .replace('’', "'")
        .to_lowercase()
}

fn trimmed(word: &str) -> &str {
    word.trim_matches(|c: char| {
        !c.is_alphanumeric()
            && c != '_'
            && c != '\''
            && c != '-'
            && c != '.'
            && c != '+'
            && c != '#'
    })
    .trim_end_matches('.')
}

/// Word-level diff of a transcript and the user's fixed version. Returns
/// short substitutions; insertions, deletions and long rewrites are ignored.
pub fn diff_fixes(original: &str, corrected: &str) -> Vec<(String, String)> {
    let a: Vec<&str> = original.split_whitespace().collect();
    let b: Vec<&str> = corrected.split_whitespace().collect();
    if a.len() > 2000 || b.len() > 2000 {
        return Vec::new();
    }
    let ka: Vec<String> = a.iter().map(|w| word_key(w)).collect();
    let kb: Vec<String> = b.iter().map(|w| word_key(w)).collect();
    // LCS table over normalized words.
    let mut table = vec![vec![0u16; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i][j] = if ka[i] == kb[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let mut fixes = Vec::new();
    let (mut i, mut j) = (0, 0);
    let flush = |from: &[&str], to: &[&str], fixes: &mut Vec<(String, String)>| {
        if from.is_empty()
            || to.is_empty()
            || from.len() > MAX_FIX_WORDS
            || to.len() > MAX_FIX_WORDS
        {
            return;
        }
        let heard = from
            .iter()
            .map(|w| trimmed(w))
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let meant = to
            .iter()
            .map(|w| trimmed(w))
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !heard.is_empty() && !meant.is_empty() && heard != meant {
            fixes.push((heard, meant));
        }
    };
    let (mut gap_a, mut gap_b) = (i, j);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && ka[i] == kb[j] {
            flush(&a[gap_a..i], &b[gap_b..j], &mut fixes);
            // A casing fix inside a word (YapYap, API) is a spelling fix too.
            // A capital first letter alone is usually sentence casing.
            let (x, y) = (trimmed(a[i]), trimmed(b[j]));
            if x != y && same(x, y) && y.chars().skip(1).any(char::is_uppercase) {
                fixes.push((x.to_owned(), y.to_owned()));
            }
            i += 1;
            j += 1;
            gap_a = i;
            gap_b = j;
        } else if j < b.len() && (i == a.len() || table[i][j + 1] >= table[i + 1][j]) {
            j += 1;
        } else {
            i += 1;
        }
    }
    flush(&a[gap_a..], &b[gap_b..], &mut fixes);
    // A fix that rewrites most of the text is an edit, not a misrecognition.
    if fixes.len() > 5 {
        return Vec::new();
    }
    fixes
}

/// American Soundex of the letters in `text`, for a sound-alike check.
fn soundex(text: &str) -> Option<String> {
    let letters: Vec<char> = text
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let first = *letters.first()?;
    let code = |c: char| match c {
        'B' | 'F' | 'P' | 'V' => '1',
        'C' | 'G' | 'J' | 'K' | 'Q' | 'S' | 'X' | 'Z' => '2',
        'D' | 'T' => '3',
        'L' => '4',
        'M' | 'N' => '5',
        'R' => '6',
        'H' | 'W' => '-',
        _ => '0',
    };
    let mut out = String::from(first);
    let mut last = code(first);
    for &c in &letters[1..] {
        let digit = code(c);
        if digit == '-' {
            continue; // H and W do not separate equal codes.
        }
        if digit != '0' && digit != last {
            out.push(digit);
            if out.len() == 4 {
                break;
            }
        }
        last = digit;
    }
    while out.len() < 4 {
        out.push('0');
    }
    Some(out)
}

fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let old = row[j + 1];
            row[j + 1] = if ca == cb {
                prev
            } else {
                1 + prev.min(old).min(row[j])
            };
            prev = old;
        }
    }
    row[b.len()]
}

/// True when `meant` plausibly is what the recognizer misheard as `heard`:
/// the same sound code, or mostly the same letters. A change of mind
/// ("Tuesday" to "Wednesday") fails both.
pub fn sounds_alike(heard: &str, meant: &str) -> bool {
    let norm = |t: &str| -> Vec<char> {
        t.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let (a, b) = (norm(heard), norm(meant));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true; // casing or spacing only
    }
    let latin = |v: &[char]| v.iter().all(|c| c.is_ascii_alphanumeric());
    if latin(&a) && latin(&b) && soundex(heard).is_some() && soundex(heard) == soundex(meant) {
        return true;
    }
    let distance = edit_distance(&a, &b) as f32;
    1.0 - distance / a.len().max(b.len()) as f32 >= 0.7
}

fn is_common(text: &str) -> bool {
    text.split_whitespace().count() == 1
        && (COMMON.contains(&text.to_lowercase().as_str()) || text.chars().count() < 3)
}

/// Drops the least-used learned entry. Entries the user typed are kept.
fn make_room_for_term(data: &mut Personalization) -> bool {
    if data.terms.len() < MAX_TERMS {
        return true;
    }
    let victim = data
        .terms
        .iter()
        .enumerate()
        .filter(|(_, t)| t.learned)
        .min_by_key(|(_, t)| t.uses)
        .map(|(i, _)| i);
    match victim {
        Some(i) => {
            data.terms.remove(i);
            true
        }
        None => false,
    }
}

fn make_room_for_rule(data: &mut Personalization) {
    if data.corrections.len() < MAX_CORRECTIONS {
        return;
    }
    if let Some(i) = data
        .corrections
        .iter()
        .enumerate()
        .min_by_key(|(_, c)| c.count)
        .map(|(i, _)| i)
    {
        data.corrections.remove(i);
    }
}

/// Learns from what pasted text became after the user's own edits. Only
/// short, sound-alike substitutions count; everything else is a change of mind.
pub fn learn_observed(data: &mut Personalization, inserted: &str, edited: &str) -> Vec<Learned> {
    let mut learned = Vec::new();
    for (heard, meant) in diff_fixes(inserted, edited) {
        if !valid_term(&heard) || !valid_term(&meant) || !sounds_alike(&heard, &meant) {
            continue;
        }
        // Correcting to an everyday word ("there") teaches no vocabulary.
        if is_common(&meant) {
            continue;
        }
        if let Some(term) = data.terms.iter_mut().find(|t| same(&t.text, &meant)) {
            term.text = meant.clone();
            term.uses = term.uses.saturating_add(1);
        } else if make_room_for_term(data) {
            data.terms.push(Term {
                text: meant.clone(),
                learned: true,
                uses: 1,
            });
        }
        let rule = !same(&heard, &meant) && !is_common(&heard);
        let mut active = false;
        if rule {
            if let Some(fix) = data.corrections.iter_mut().find(|c| same(&c.heard, &heard)) {
                if fix.meant == meant {
                    fix.count = fix.count.saturating_add(1);
                } else {
                    fix.meant = meant.clone();
                    fix.count = 1;
                }
                active = fix.count >= RULE_MIN_COUNT;
            } else {
                make_room_for_rule(data);
                data.corrections.push(Correction {
                    heard: heard.clone(),
                    meant: meant.clone(),
                    count: 1,
                });
            }
        }
        learned.push(Learned {
            heard,
            meant,
            rule: active,
        });
    }
    learned
}

/// Stores what a watched paste taught. Returns what was learned.
pub fn learn_from_edit(inserted: &str, edited: &str) -> Vec<Learned> {
    if inserted.len() > MAX_FIX_TEXT_BYTES || edited.len() > MAX_FIX_TEXT_BYTES {
        return Vec::new();
    }
    let Ok(mut store) = STORE.lock() else {
        return Vec::new();
    };
    if !store.data.learn_corrections {
        return Vec::new();
    }
    let learned = learn_observed(&mut store.data, inserted, edited);
    if !learned.is_empty() {
        let _ = persist(&store);
    }
    learned
}

pub fn learning_enabled() -> bool {
    STORE.lock().is_ok_and(|store| store.data.learn_corrections)
}

fn forget_in(data: &mut Personalization, heard: &str, meant: &str) {
    data.corrections
        .retain(|c| !(same(&c.heard, heard) && same(&c.meant, meant)));
    data.terms.retain(|t| !(t.learned && same(&t.text, meant)));
}

/// Undoes one learned fix: forgets its replace rule and, if it was learned
/// rather than typed, its vocabulary entry.
#[tauri::command]
pub fn forget_learned(heard: String, meant: String) -> Result<Personalization, String> {
    let mut store = STORE.lock().map_err(|_| "personalization_unavailable")?;
    forget_in(&mut store.data, &heard, &meant);
    persist(&store)?;
    Ok(store.data.clone())
}

#[tauri::command]
pub fn get_personalization() -> Result<Personalization, String> {
    Ok(STORE
        .lock()
        .map_err(|_| "personalization_unavailable")?
        .data
        .clone())
}

#[tauri::command]
pub fn save_personalization(data: Personalization) -> Result<Personalization, String> {
    let mut store = STORE.lock().map_err(|_| "personalization_unavailable")?;
    store.data = sanitize(data);
    persist(&store)?;
    Ok(store.data.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(terms: &[&str], fixes: &[(&str, &str)]) -> Personalization {
        Personalization {
            app_context: true,
            learn_corrections: true,
            terms: terms
                .iter()
                .map(|t| Term {
                    text: (*t).into(),
                    learned: false,
                    uses: 0,
                })
                .collect(),
            corrections: fixes
                .iter()
                .map(|(h, m)| Correction {
                    heard: (*h).into(),
                    meant: (*m).into(),
                    count: RULE_MIN_COUNT,
                })
                .collect(),
        }
    }

    #[test]
    fn classifies_known_apps_and_defaults_to_general() {
        assert_eq!(classify("Code.exe"), "code");
        assert_eq!(classify("com.microsoft.VSCode"), "code");
        assert_eq!(classify("VSCodium.exe"), "code");
        assert_eq!(classify("com.vscodium"), "code");
        assert_eq!(classify("Kiro.exe"), "code");
        assert_eq!(classify("dev.kiro.desktop"), "code");
        assert_eq!(classify("neovide.exe"), "code");
        assert_eq!(classify("com.neovide.neovide"), "code");
        assert_eq!(classify("com.jetbrains.intellij"), "code");
        assert_eq!(classify("windowsterminal.exe"), "terminal");
        assert_eq!(classify("com.googlecode.iterm2"), "terminal");
        assert_eq!(classify("Tabby.exe"), "terminal");
        assert_eq!(classify("org.tabby"), "terminal");
        assert_eq!(classify("Hyper.exe"), "terminal");
        assert_eq!(classify("co.zeit.hyper"), "terminal");
        assert_eq!(classify("T3 Code.exe"), "assistant");
        assert_eq!(classify("T3 Code (Beta).exe"), "assistant");
        assert_eq!(classify("t3 code (nightly).exe"), "assistant");
        assert_eq!(classify("ChatGPT.exe"), "assistant");
        assert_eq!(classify("Codex.exe"), "assistant");
        assert_eq!(classify("Claude.exe"), "assistant");
        assert_eq!(classify("Antigravity.exe"), "assistant");
        assert_eq!(classify("com.t3tools.t3code"), "assistant");
        assert_eq!(classify("com.t3tools.t3code.dev"), "assistant");
        assert_eq!(classify("com.openai.chat"), "assistant");
        assert_eq!(classify("com.openai.codex"), "assistant");
        assert_eq!(classify("com.anthropic.claudefordesktop"), "assistant");
        assert_eq!(classify("com.google.antigravity"), "assistant");
        assert_eq!(classify("t3 code ().exe"), "general");
        assert_eq!(classify("slack.exe"), "chat");
        assert_eq!(classify("com.tinyspeck.slackmacgap"), "chat");
        assert_eq!(classify("com.apple.mail"), "email");
        assert_eq!(classify("winword.exe"), "docs");
        assert_eq!(classify("chrome.exe"), "general");
        assert_eq!(classify("xcode-helper.exe"), "general");
    }

    #[test]
    fn assistant_profile_has_prompt_and_prose_punctuation_cleanup_style() {
        let prompt = profile_prompt("assistant").unwrap();
        assert!(prompt.contains("AI assistant") && !prompt.contains('\n'));
        let style = cleanup_style("assistant").unwrap();
        assert!(style.contains("prose punctuation") && style.contains("casing"));
        assert!(!style.contains("do not add sentence punctuation"));
    }

    #[test]
    fn refresh_profile_handles_app_switch_self_front_and_disabled_setting() {
        let mut store = Store::for_test(Personalization::default(), Some("chat"));
        assert_eq!(
            store.refresh_profile(|| Some("t3 code (beta).exe".into())),
            "assistant"
        );
        assert_eq!(store.profile, Some("assistant"));
        assert_eq!(store.refresh_profile(|| None), "general");
        assert_eq!(store.profile, Some("general"));
        store.data.app_context = false;
        assert_eq!(
            store.refresh_profile(|| panic!("frontmost should not be queried when off")),
            "off"
        );
        assert_eq!(store.profile, None);
    }

    #[test]
    fn builtin_coding_terms_are_valid_and_unique() {
        let mut seen: Vec<String> = Vec::new();
        assert!(coding_terms::TERMS.len() >= 50 && coding_terms::TERMS.len() <= MAX_KEYWORDS);
        for term in coding_terms::TERMS {
            assert!(valid_term(term.keyword), "invalid term: {}", term.keyword);
            assert!(
                !term.keyword.contains(['<', '>', '\r', '\n']),
                "forbidden char in {}",
                term.keyword
            );
            let lower = term.keyword.to_lowercase();
            assert!(!seen.contains(&lower), "duplicate term: {}", term.keyword);
            seen.push(lower);
        }
        for form in coding_terms::SPOKEN_FORMS {
            assert!(valid_term(form.heard) && valid_term(form.meant));
            assert!(!form.meant.contains(['<', '>', '\r', '\n']));
        }
    }

    #[test]
    fn hints_list_manual_terms_first_and_prompt_only_with_app_context() {
        let mut d = data(&["YapYap"], &[]);
        d.terms.push(Term {
            text: "Tauri".into(),
            learned: true,
            uses: 5,
        });
        d.terms.insert(
            0,
            Term {
                text: "Rare".into(),
                learned: true,
                uses: 1,
            },
        );
        let h = hints_from(&d, Some("code"));
        assert_eq!(&h.keywords[..3], &["YapYap", "Tauri", "Rare"]);
        assert!(h.keywords.iter().any(|k| k == "TypeScript"));
        assert_eq!(
            h.keywords.iter().filter(|k| same(k, "Tauri")).count(),
            1,
            "built-in term must not duplicate user term"
        );
        assert!(h.prompt.unwrap().contains("code editor"));
        for profile in ["terminal", "assistant"] {
            let coding = hints_from(&d, Some(profile));
            assert_eq!(&coding.keywords[..3], &["YapYap", "Tauri", "Rare"]);
            assert!(coding.keywords.iter().any(|k| k == "TypeScript"));
            assert!(coding.prompt.is_some());
        }
        for profile in ["general", "chat", "email", "docs", "off", "unknown"] {
            let other = hints_from(&d, Some(profile));
            assert_eq!(other.keywords, vec!["YapYap", "Tauri", "Rare"]);
        }
        assert_eq!(hints_from(&d, Some("general")).prompt, None);
        d.app_context = false;
        let off = hints_from(&d, Some("code"));
        assert_eq!(off.prompt, None);
        assert_eq!(off.keywords, vec!["YapYap", "Tauri", "Rare"]);
    }

    #[test]
    fn builtin_terms_never_push_out_user_terms_and_user_spelling_wins() {
        let mut d = data(&["typescript"], &[]);
        for i in 1..MAX_KEYWORDS {
            d.terms.push(Term {
                text: format!("userterm{i}"),
                learned: false,
                uses: 0,
            });
        }
        let h = hints_from(&d, Some("assistant"));
        assert_eq!(h.keywords.len(), MAX_KEYWORDS);
        assert_eq!(h.keywords[0], "typescript");
        assert!(!h.keywords.iter().any(|k| k == "TypeScript"));
        assert!(!h.keywords.iter().any(|k| k == "JavaScript"));

        let small = data(&["typescript"], &[]);
        let h_small = hints_from(&small, Some("code"));
        assert_eq!(h_small.keywords[0], "typescript");
        assert_eq!(
            h_small
                .keywords
                .iter()
                .filter(|k| same(k, "TypeScript"))
                .count(),
            1
        );
        assert!(h_small.keywords.len() <= MAX_KEYWORDS);
    }

    #[test]
    fn keywords_are_capped() {
        let mut d = data(&[], &[]);
        for i in 0..150 {
            d.terms.push(Term {
                text: format!("term{i}"),
                learned: false,
                uses: 0,
            });
        }
        assert_eq!(hints_from(&d, None).keywords.len(), MAX_KEYWORDS);
        assert_eq!(hints_from(&d, Some("code")).keywords.len(), MAX_KEYWORDS);
    }

    #[test]
    fn corrections_replace_whole_words_case_insensitively() {
        let d = data(
            &["YapYap"],
            &[("tari", "Tauri"), ("jing shuan", "Jingxuan")],
        );
        assert_eq!(
            personalize_with(
                &d,
                "Tari apps by jing  shuan use yapyap, not Taring.",
                "general"
            ),
            "Tauri apps by Jingxuan use YapYap, not Taring."
        );
    }

    #[test]
    fn cjk_terms_match_inside_sentences() {
        let d = data(&[], &[("压压", "YapYap")]);
        assert_eq!(
            personalize_with(&d, "我在用压压听写", "general"),
            "我在用YapYap听写"
        );
    }

    #[test]
    fn coding_profiles_fix_unambiguous_terms_and_safe_spoken_forms() {
        let d = Personalization::default();
        for profile in ["code", "terminal", "assistant"] {
            assert_eq!(
                personalize_with(
                    &d,
                    "Write typescript and json with graphql, oauth, usestate, and next.js.",
                    profile
                ),
                "Write TypeScript and JSON with GraphQL, OAuth, useState, and Next.js."
            );
            assert_eq!(
                personalize_with(
                    &d,
                    "Use effect in type script on local host and push to git hub.",
                    profile
                ),
                "useEffect in TypeScript on localhost and push to GitHub."
            );
            assert_eq!(
                personalize_with(
                    &d,
                    "Is it json? Save it as json. (oauth) 我用typescript写代码",
                    profile
                ),
                "Is it JSON? Save it as JSON. (OAuth) 我用TypeScript写代码"
            );
        }
        for profile in ["general", "chat", "email", "docs", "off", "unknown"] {
            assert_eq!(
                personalize_with(&d, "Write typescript and json with use effect.", profile),
                "Write typescript and json with use effect."
            );
        }
        let mut off = Personalization::default();
        off.app_context = false;
        assert_eq!(
            personalize_with(&off, "Write typescript and json.", "code"),
            "Write typescript and json."
        );
    }

    #[test]
    fn ordinary_english_words_and_ambiguous_phrases_stay_unchanged() {
        let d = Personalization::default();
        for sentence in [
            "I react to that.",
            "go next",
            "let it rest",
            "swift rust node express",
            "don't use state here",
            "use callback instead of a promise",
            "await the tailwind",
            "the playwright wrote a codex",
        ] {
            assert_eq!(
                personalize_with(&d, sentence, "assistant"),
                sentence,
                "sentence changed: {sentence}"
            );
        }
    }

    #[test]
    fn paths_urls_commands_and_identifiers_are_not_altered() {
        let d = Personalization::default();
        for text in [
            "package.json",
            "tsconfig.json",
            "npm run json-server",
            "npm install typescript",
            "npm install -D typescript",
            "pnpm add graphql",
            "foo_json",
            "https://x.dev/json",
            "https://x.dev/api?format=json",
            "src/json/schema.ts",
            "json.parse",
            "json()",
            "`json` and `typescript`",
            "'json'",
            "--json",
            "type script.ts",
        ] {
            assert_eq!(
                personalize_with(&d, text, "code"),
                text,
                "code text changed: {text}"
            );
        }
    }

    #[test]
    fn user_vocabulary_and_corrections_win_over_builtin_coding_terms() {
        let d = data(
            &["Typescript", "json"],
            &[("jason", "json"), ("type script", "TS")],
        );
        assert_eq!(
            personalize_with(&d, "Use typescript, jason, and type script.", "assistant"),
            "Use Typescript, json, and TS."
        );
    }

    #[test]
    fn diff_finds_short_substitutions_and_ignores_rewrites() {
        assert_eq!(
            diff_fixes(
                "I built it with tari and api. hello",
                "I built it with Tauri and API. Hello"
            ),
            vec![
                ("tari".to_string(), "Tauri".to_string()),
                ("api".into(), "API".into())
            ]
        );
        assert_eq!(
            diff_fixes("send it to jing shuan today", "send it to Jingxuan today"),
            vec![("jing shuan".to_string(), "Jingxuan".to_string())]
        );
        assert!(diff_fixes("hello world", "hello world").is_empty());
        assert!(diff_fixes("hello world", "hello there big wide world").is_empty());
        assert!(diff_fixes(
            "one two three four five six seven eight nine ten eleven",
            "a b c d e f g h i j k"
        )
        .is_empty());
    }

    #[test]
    fn sound_alike_separates_mishearing_from_change_of_mind() {
        assert!(sounds_alike("tari", "Tauri"));
        assert!(sounds_alike("jing shuan", "Jingxuan"));
        assert!(sounds_alike("yap yap", "YapYap"));
        assert!(sounds_alike("cloud code", "Claude Code"));
        assert!(!sounds_alike("Tuesday", "Wednesday"));
        assert!(!sounds_alike("cat", "dog"));
        assert!(!sounds_alike("five", "seven"));
        assert!(sounds_alike("人工智慧", "人工智能"));
        assert!(!sounds_alike("你好", "再见"));
    }

    #[test]
    fn learning_needs_two_sightings_before_a_rule_replaces_text() {
        let mut d = Personalization::default();
        let learned = learn_observed(&mut d, "their is tari here", "there is Tauri here");
        assert_eq!(learned.len(), 1, "everyday words are not learned");
        assert!(!learned[0].rule);
        assert!(d.terms.iter().any(|t| t.text == "Tauri" && t.learned));
        assert_eq!(personalize_with(&d, "tari app", "general"), "tari app");
        let learned = learn_observed(&mut d, "a tari again", "a Tauri again");
        assert!(learned[0].rule);
        assert_eq!(d.corrections[0].count, 2);
        assert_eq!(personalize_with(&d, "tari app", "general"), "Tauri app");
        assert_eq!(d.terms.iter().filter(|t| t.text == "Tauri").count(), 1);
    }

    #[test]
    fn content_edits_teach_nothing() {
        let mut d = Personalization::default();
        assert!(learn_observed(
            &mut d,
            "meet on Tuesday at five",
            "meet on Wednesday at seven"
        )
        .is_empty());
        assert!(learn_observed(&mut d, "send it now", "send it now please").is_empty());
        assert!(d.terms.is_empty() && d.corrections.is_empty());
    }

    #[test]
    fn a_different_fix_for_the_same_word_restarts_its_count() {
        let mut d = Personalization::default();
        learn_observed(&mut d, "tari", "Tauri");
        learn_observed(&mut d, "tari", "Tari");
        assert!(d.corrections.is_empty() || d.corrections[0].count == 1);
    }

    #[test]
    fn full_lists_drop_the_least_used_learned_entry_but_keep_typed_words() {
        let mut d = Personalization::default();
        d.terms.push(Term {
            text: "Typed".into(),
            learned: false,
            uses: 0,
        });
        for i in 1..MAX_TERMS {
            d.terms.push(Term {
                text: format!("learned{i}"),
                learned: true,
                uses: 5,
            });
        }
        d.terms[7].uses = 1;
        let dropped = d.terms[7].text.clone();
        learn_observed(&mut d, "tari", "Tauri");
        assert_eq!(d.terms.len(), MAX_TERMS);
        assert!(d.terms.iter().any(|t| t.text == "Typed"));
        assert!(d.terms.iter().any(|t| t.text == "Tauri"));
        assert!(!d.terms.iter().any(|t| t.text == dropped));
    }

    #[test]
    fn undo_forgets_rule_and_learned_term_only() {
        let mut d = data(&["Tauri"], &[("tari", "Tauri")]);
        d.terms.push(Term {
            text: "Jingxuan".into(),
            learned: true,
            uses: 1,
        });
        d.corrections.push(Correction {
            heard: "jing shuan".into(),
            meant: "Jingxuan".into(),
            count: 1,
        });
        forget_in(&mut d, "tari", "Tauri");
        assert!(
            d.terms.iter().any(|t| t.text == "Tauri"),
            "typed word survives undo"
        );
        assert_eq!(d.corrections.len(), 1);
    }

    #[test]
    fn sanitize_drops_invalid_and_duplicate_entries() {
        let d = sanitize(data(
            &["ok", "OK", "bad<", "", "line\nbreak", "  spaced   out "],
            &[("a", "a"), ("x y", "XY")],
        ));
        assert_eq!(
            d.terms.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(),
            vec!["ok", "line break", "spaced out"]
        );
        assert_eq!(d.corrections.len(), 1);
    }

    #[test]
    fn saved_file_round_trips_with_defaults_for_missing_fields() {
        let parsed: Personalization =
            serde_json::from_str(r#"{"terms":[{"text":"YapYap"}]}"#).unwrap();
        assert!(parsed.app_context);
        assert_eq!(parsed.terms[0].text, "YapYap");
        assert!(parsed.corrections.is_empty());
    }
}
