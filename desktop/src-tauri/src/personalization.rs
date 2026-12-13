//! Local personalization: vocabulary, learned corrections and app context.
//! Stored only in a JSON file in the app's data folder. Requests to OpenAI
//! receive the keyword list and a one-line profile prompt, never the app name.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

const FILE_NAME: &str = "personalization.json";
const MAX_TERMS: usize = 300;
const MAX_CORRECTIONS: usize = 300;
const MAX_TERM_CHARS: usize = 64;
const MAX_KEYWORDS: usize = 100;
const MAX_FIX_WORDS: usize = 4;
const MAX_FIX_TEXT_BYTES: usize = 64 * 1024;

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
    pub terms: Vec<Term>,
    pub corrections: Vec<Correction>,
}
impl Default for Personalization {
    fn default() -> Self {
        Self {
            app_context: true,
            terms: Vec::new(),
            corrections: Vec::new(),
        }
    }
}

struct Store {
    path: Option<PathBuf>,
    data: Personalization,
    profile: Option<&'static str>,
}
static STORE: Mutex<Store> = Mutex::new(Store {
    path: None,
    data: Personalization {
        app_context: true,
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
    if exe(&[
        "code.exe",
        "code - insiders.exe",
        "cursor.exe",
        "windsurf.exe",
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
        "com.todesktop.230313mzl4w4u92",
        "com.exafunction.windsurf",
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
    ]) || bundle(&[
        "com.apple.terminal",
        "com.googlecode.iterm2",
        "dev.warp.",
        "io.alacritty",
        "net.kovidgoyal.kitty",
        "com.github.wez.wezterm",
        "com.mitchellh.ghostty",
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
        "code" => Some("Dictation into a code editor. Expect programming terms, identifiers, file names and technical vocabulary."),
        "terminal" => Some("Dictation into a terminal. Expect shell commands, flags, file paths and technical vocabulary."),
        "chat" => Some("A short, casual chat message."),
        "email" => Some("Dictation of an email."),
        "docs" => Some("Dictation into a document."),
        _ => None,
    }
}

/// One extra cleanup sentence. Style only: word preservation still applies.
pub fn cleanup_style() -> Option<&'static str> {
    match current_profile()? {
        "chat" => Some("This is a casual chat message: keep the informal tone, and do not add a final period to a single short sentence."),
        "code" | "terminal" => Some("This text goes into a code editor or terminal: keep commands, identifiers, symbols and casing exactly, and do not add sentence punctuation around commands or code."),
        _ => None,
    }
}

fn current_profile() -> Option<&'static str> {
    STORE.lock().ok()?.profile
}

/// Records the profile of the app that will receive this dictation. Returns
/// only the profile name to the UI. "off" when app context is disabled.
#[tauri::command]
pub fn capture_dictation_context() -> String {
    let Ok(mut store) = STORE.lock() else {
        return "general".into();
    };
    if !store.data.app_context {
        store.profile = None;
        return "off".into();
    }
    let profile = crate::platform::app_identity::frontmost_app_id()
        .map(|id| classify(&id))
        .unwrap_or("general");
    store.profile = Some(profile);
    profile.into()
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
    let keywords = terms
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

fn personalize_with(data: &Personalization, text: &str) -> String {
    let mut result = text.to_owned();
    for fix in &data.corrections {
        result = replace_all(&result, &fix.heard, &fix.meant);
    }
    // Restore the saved spelling and casing of vocabulary terms.
    for term in &data.terms {
        result = replace_all(&result, &term.text, &term.text);
    }
    result
}

/// Applies learned corrections and vocabulary casing to a transcript.
#[tauri::command]
pub fn personalize_transcript(text: String) -> String {
    if text.len() > 1024 * 1024 {
        return text;
    }
    match STORE.lock() {
        Ok(store) => personalize_with(&store.data, &text),
        Err(_) => text,
    }
}

// ---- Learning from an explicit fix -------------------------------------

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

fn learn_into(data: &mut Personalization, original: &str, corrected: &str) -> Vec<Learned> {
    let mut learned = Vec::new();
    for (heard, meant) in diff_fixes(original, corrected) {
        if !valid_term(&heard) || !valid_term(&meant) {
            continue;
        }
        // Vocabulary: the intended spelling becomes a keyword hint.
        if let Some(term) = data.terms.iter_mut().find(|t| same(&t.text, &meant)) {
            term.text = meant.clone();
            term.uses = term.uses.saturating_add(1);
        } else if data.terms.len() < MAX_TERMS {
            data.terms.push(Term {
                text: meant.clone(),
                learned: true,
                uses: 1,
            });
        }
        let case_only = same(&heard, &meant);
        let ambiguous = heard.split_whitespace().count() == 1
            && (COMMON.contains(&heard.to_lowercase().as_str()) || heard.chars().count() < 3);
        let rule = !case_only && !ambiguous;
        if rule {
            if let Some(fix) = data.corrections.iter_mut().find(|c| same(&c.heard, &heard)) {
                fix.meant = meant.clone();
                fix.count = fix.count.saturating_add(1);
            } else if data.corrections.len() < MAX_CORRECTIONS {
                data.corrections.push(Correction {
                    heard: heard.clone(),
                    meant: meant.clone(),
                    count: 1,
                });
            }
        }
        learned.push(Learned { heard, meant, rule });
    }
    learned
}

/// Learns from the user's corrected version of a transcript.
#[tauri::command]
pub fn learn_correction(original: String, corrected: String) -> Result<Vec<Learned>, String> {
    if original.len() > MAX_FIX_TEXT_BYTES || corrected.len() > MAX_FIX_TEXT_BYTES {
        return Err("personalization_text_too_large".into());
    }
    let mut store = STORE.lock().map_err(|_| "personalization_unavailable")?;
    let learned = learn_into(&mut store.data, &original, &corrected);
    if !learned.is_empty() {
        persist(&store)?;
    }
    Ok(learned)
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
                    count: 1,
                })
                .collect(),
        }
    }

    #[test]
    fn classifies_known_apps_and_defaults_to_general() {
        assert_eq!(classify("Code.exe"), "code");
        assert_eq!(classify("com.microsoft.VSCode"), "code");
        assert_eq!(classify("com.jetbrains.intellij"), "code");
        assert_eq!(classify("windowsterminal.exe"), "terminal");
        assert_eq!(classify("com.googlecode.iterm2"), "terminal");
        assert_eq!(classify("slack.exe"), "chat");
        assert_eq!(classify("com.tinyspeck.slackmacgap"), "chat");
        assert_eq!(classify("com.apple.mail"), "email");
        assert_eq!(classify("winword.exe"), "docs");
        assert_eq!(classify("chrome.exe"), "general");
        assert_eq!(classify("xcode-helper.exe"), "general");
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
        assert_eq!(h.keywords, vec!["YapYap", "Tauri", "Rare"]);
        assert!(h.prompt.unwrap().contains("code editor"));
        assert_eq!(hints_from(&d, Some("general")).prompt, None);
        d.app_context = false;
        assert_eq!(hints_from(&d, Some("code")).prompt, None);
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
    }

    #[test]
    fn corrections_replace_whole_words_case_insensitively() {
        let d = data(
            &["YapYap"],
            &[("tari", "Tauri"), ("jing shuan", "Jingxuan")],
        );
        assert_eq!(
            personalize_with(&d, "Tari apps by jing  shuan use yapyap, not Taring."),
            "Tauri apps by Jingxuan use YapYap, not Taring."
        );
    }

    #[test]
    fn cjk_terms_match_inside_sentences() {
        let d = data(&[], &[("压压", "YapYap")]);
        assert_eq!(personalize_with(&d, "我在用压压听写"), "我在用YapYap听写");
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
    fn learning_adds_terms_and_rules_but_not_rules_for_common_words() {
        let mut d = Personalization::default();
        let learned = learn_into(&mut d, "their is tari here", "there is Tauri here");
        assert_eq!(learned.len(), 2);
        assert!(!learned[0].rule, "common word must not become a rule");
        assert!(learned[1].rule);
        assert_eq!(
            d.corrections,
            vec![Correction {
                heard: "tari".into(),
                meant: "Tauri".into(),
                count: 1
            }]
        );
        assert!(d.terms.iter().any(|t| t.text == "Tauri" && t.learned));
        learn_into(&mut d, "tari again", "Tauri again");
        assert_eq!(d.corrections[0].count, 2);
        assert_eq!(d.terms.iter().filter(|t| t.text == "Tauri").count(), 1);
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
