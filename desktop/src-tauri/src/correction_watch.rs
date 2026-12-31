//! Learns from corrections the user makes right after a paste. For up to a
//! minute, the focused field is re-read through the OS accessibility API and
//! the pasted span is tracked through the user's edits. Field text stays in
//! memory on this thread and is dropped when the watch ends; only learned word
//! pairs are stored, locally. Nothing read here is sent anywhere.
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tauri::Emitter;

const SETTLE: Duration = Duration::from_millis(400);
const POLL: Duration = Duration::from_millis(500);
const WATCH_FOR: Duration = Duration::from_secs(60);
const MAX_FIELD_CHARS: usize = 200_000;
const MAX_INSERTED_BYTES: usize = 64 * 1024;
/// Extra characters a retyped word may have over the text it replaces.
const RETYPE_SLACK: usize = 8;
const MAX_RETYPE: usize = 200;

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Ends any running watch. The watch still learns from what it saw.
pub fn cancel() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// Reads the focused editable field. Implementations must return None for
/// password fields and for fields they cannot read.
pub trait FieldReader {
    type Element;
    fn focused(&self) -> Option<(Self::Element, String)>;
    fn same(&self, a: &Self::Element, b: &Self::Element) -> bool;
}

fn is_break(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '\n' | '。' | '！' | '？')
}

fn normalize(text: &str) -> Vec<char> {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .collect()
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Continue,
    /// The field was emptied (for example a chat message was sent).
    Finished,
    /// An edit crossed the pasted span's edges; its words can't be tracked.
    Lost,
}

/// Follows the pasted span `[start, end)` through successive field readings.
pub struct Tracker {
    prev: Vec<char>,
    start: usize,
    end: usize,
    /// Where text was just deleted inside the span, and how many characters
    /// typed there next still belong to the span (retyped words at its start
    /// or end, which would otherwise look like typing before or after it).
    /// (position, characters still owed, sentence breaks that were deleted)
    retype: Option<(usize, usize, usize)>,
    /// The span as of the last reading that matched the one before it. A
    /// reading taken mid-typing (just before a send or a click away) can hold
    /// a half-typed word, so only settled text is learned from.
    settled: String,
}

impl Tracker {
    pub fn new(inserted: &str, baseline: &str) -> Option<Self> {
        let needle = normalize(inserted.trim());
        let hay = normalize(baseline);
        if needle.is_empty() || hay.len() > MAX_FIELD_CHARS || needle.len() > hay.len() {
            return None;
        }
        // The newest paste is most often the last occurrence.
        let start = (0..=hay.len() - needle.len())
            .rev()
            .find(|&i| hay[i..i + needle.len()] == needle[..])?;
        Some(Self {
            end: start + needle.len(),
            start,
            prev: hay,
            retype: None,
            settled: needle.iter().collect(),
        })
    }

    pub fn update(&mut self, text: &str) -> Step {
        let cur = normalize(text);
        if cur.len() > MAX_FIELD_CHARS {
            return Step::Lost;
        }
        if cur.iter().all(|c| c.is_whitespace()) {
            return Step::Finished;
        }
        let prev = &self.prev;
        let max = prev.len().min(cur.len());
        let mut a = 0;
        while a < max && prev[a] == cur[a] {
            a += 1;
        }
        if a == prev.len() && a == cur.len() {
            self.settled = self.current();
            return Step::Continue;
        }
        let mut suffix = 0;
        while suffix < max - a && prev[prev.len() - 1 - suffix] == cur[cur.len() - 1 - suffix] {
            suffix += 1;
        }
        let b = prev.len() - suffix; // edited region in prev: [a, b)
        let added = cur.len() - suffix - a;
        let removed = b - a;
        let pure_insert = removed == 0;
        let inside = a >= self.start && b <= self.end;
        let mut retype = None;
        let typed = &cur[a..a + added];
        // Typing where text was just deleted is a retype inside the span, up
        // to the deleted amount plus slack; past that, only the rest of the
        // word being typed counts.
        let retake = match self.retype {
            Some((pos, remaining, breaks)) if pure_insert && a == pos => {
                // A sentence break the deleted text didn't have starts new
                // text, so the retype stops there whatever its timing.
                let cut = typed
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| is_break(**c))
                    .nth(breaks)
                    .map_or(usize::MAX, |(i, _)| i);
                let allowed = if remaining > 0 {
                    remaining + RETYPE_SLACK
                } else {
                    typed
                        .iter()
                        .take_while(|c| c.is_alphanumeric())
                        .count()
                        .min(RETYPE_SLACK)
                }
                .min(cut);
                if a == self.end {
                    Some((added.min(allowed), remaining, breaks))
                } else if added <= allowed {
                    Some((added, 0, 0)) // at the start: all of it or none
                } else {
                    None
                }
            }
            _ => None,
        };
        let step =
            if let Some((taken, remaining, breaks)) = retake.filter(|(taken, _, _)| *taken > 0) {
                let at_end = a == self.end;
                self.end += taken;
                let left = remaining.saturating_sub(taken);
                if at_end && taken == added && (left > 0 || typed[taken - 1].is_alphanumeric()) {
                    let used = typed[..taken].iter().filter(|c| is_break(**c)).count();
                    retype = Some((self.end, left, breaks.saturating_sub(used)));
                }
                Step::Continue
            } else if inside && !(pure_insert && (a == self.start || a == self.end)) {
                self.end = self.end + added - removed;
                if added == 0 {
                    let (carried, carried_breaks) = self
                        .retype
                        .map_or((0, 0), |(_, left, breaks)| (left, breaks));
                    let breaks = prev[a..b].iter().filter(|c| is_break(**c)).count();
                    retype = Some((
                        a,
                        (carried + removed).min(MAX_RETYPE),
                        carried_breaks + breaks,
                    ));
                }
                Step::Continue
            } else if b <= self.start {
                self.start = self.start + added - removed;
                self.end = self.end + added - removed;
                Step::Continue
            } else if a >= self.end {
                Step::Continue
            } else {
                Step::Lost
            };
        self.retype = retype;
        self.prev = cur;
        step
    }

    /// The pasted text as it reads now.
    pub fn current(&self) -> String {
        self.prev[self.start..self.end].iter().collect()
    }

    /// The pasted text as of the last reading that had stopped changing.
    pub fn settled(&self) -> &str {
        &self.settled
    }
}

/// Watches one paste; returns the edited span, or None if it can't be told.
pub fn watch<R: FieldReader>(
    reader: &R,
    inserted: &str,
    stop: impl Fn() -> bool,
    wait: impl Fn(Duration),
    now: impl Fn() -> Instant,
) -> Option<String> {
    wait(SETTLE);
    let (element, baseline) = reader.focused()?;
    let mut tracker = Tracker::new(inserted, &baseline)?;
    let deadline = now() + WATCH_FOR;
    while !stop() && now() < deadline {
        wait(POLL);
        let Some((current, text)) = reader.focused() else {
            break; // focus left or the field became unreadable
        };
        if !reader.same(&element, &current) {
            break;
        }
        match tracker.update(&text) {
            Step::Continue => {}
            Step::Finished => break,
            Step::Lost => return None,
        }
    }
    Some(tracker.settled().to_owned())
}

/// Called by the UI after a paste was sent. Returns at once; the watch runs
/// on its own thread and emits `personalization-learned` when it learns.
#[tauri::command]
pub fn watch_corrections(app: tauri::AppHandle, text: String) {
    if text.len() > MAX_INSERTED_BYTES || !crate::personalization::learning_enabled() {
        return;
    }
    if crate::platform::app_identity::frontmost_app_id().is_some_and(|id| private_app(&id)) {
        return;
    }
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    std::thread::spawn(move || {
        // The reader (and its COM apartment) ends with this block.
        let edited = {
            let Some(reader) = crate::platform::field_reader::Reader::new() else {
                return;
            };
            watch(
                &reader,
                &text,
                || GENERATION.load(Ordering::Acquire) != generation,
                std::thread::sleep,
                Instant::now,
            )
        };
        let Some(edited) = edited else { return };
        if edited.trim() == text.trim() {
            return;
        }
        let learned = crate::personalization::learn_from_edit(&text, &edited);
        if !learned.is_empty() {
            let _ = app.emit("personalization-learned", learned);
        }
    });
}

/// Apps whose fields are never read, even when not marked as passwords.
pub(crate) fn private_app(id: &str) -> bool {
    let id = id.to_lowercase();
    [
        "1password",
        "keepass",
        "bitwarden",
        "lastpass",
        "dashlane",
        "enpass",
        "keeper",
        "com.apple.keychainaccess",
        "com.apple.passwords",
        "agilebits",
        "nordpass",
        "proton",
    ]
    .iter()
    .any(|name| id.contains(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn track(inserted: &str, readings: &[&str]) -> Option<String> {
        let mut tracker = Tracker::new(inserted, readings[0])?;
        for text in &readings[1..] {
            match tracker.update(text) {
                Step::Continue => {}
                Step::Finished => break,
                Step::Lost => return None,
            }
        }
        Some(tracker.settled().to_owned())
    }

    #[test]
    fn a_word_still_being_typed_when_the_field_clears_is_not_learned() {
        // "Taur" was read mid-typing, then the message was sent.
        assert_eq!(
            track(
                "see you at tari",
                &["see you at tari", "see you at ", "see you at Taur", ""]
            ),
            Some("see you at tari".into())
        );
        // Once a reading repeats, the fix is settled and kept.
        assert_eq!(
            track(
                "see you at tari",
                &[
                    "see you at tari",
                    "see you at Tauri",
                    "see you at Tauri",
                    ""
                ]
            ),
            Some("see you at Tauri".into())
        );
    }

    #[test]
    fn follows_a_replaced_word_inside_the_paste() {
        assert_eq!(
            track(
                "built with tari today",
                &[
                    "Hi, built with tari today",
                    "Hi, built with Tauri today",
                    "Hi, built with Tauri today"
                ]
            ),
            Some("built with Tauri today".into())
        );
    }

    #[test]
    fn typing_before_or_after_the_paste_is_not_part_of_it() {
        assert_eq!(
            track(
                "uses tari",
                &[
                    "Note: uses tari",
                    "Note: uses Tauri",
                    "Big note: uses Tauri",
                    "Big note: uses Tauri and Rust",
                    "Big note: uses Tauri and Rust"
                ]
            ),
            Some("uses Tauri".into())
        );
    }

    #[test]
    fn retyping_the_last_word_after_deleting_it_stays_in_the_span() {
        assert_eq!(
            track(
                "built with tari",
                &[
                    "built with tari",
                    "built with ",
                    "built with Tau",
                    "built with Tauri",
                    "built with Tauri"
                ]
            ),
            Some("built with Tauri".into())
        );
    }

    #[test]
    fn retyping_the_first_word_after_deleting_it_stays_in_the_span() {
        assert_eq!(
            track(
                "tari rocks",
                &["> tari rocks", ">  rocks", "> Tauri rocks", "> Tauri rocks"]
            ),
            Some("Tauri rocks".into())
        );
    }

    #[test]
    fn retyping_several_words_at_the_end_stays_in_the_span() {
        assert_eq!(
            track(
                "built with tari today",
                &[
                    "built with tari today",
                    "built with ",
                    "built with Tauri today",
                    "built with Tauri today. More",
                    "built with Tauri today. More",
                ]
            ),
            Some("built with Tauri today".into())
        );
    }

    #[test]
    fn a_retype_typed_straight_into_a_new_sentence_stops_at_the_break() {
        // Seen on Windows: one reading caught the retype mid-way into the
        // next sentence.
        assert_eq!(
            track(
                "see you at tari today",
                &[
                    "see you at tari today",
                    "see you at ",
                    "see you at Tauri today. Thank",
                    "see you at Tauri today. Thanks",
                    "see you at Tauri today. Thanks",
                ]
            ),
            Some("see you at Tauri today".into())
        );
    }

    #[test]
    fn a_retype_keeps_a_sentence_break_it_replaced() {
        assert_eq!(
            track(
                "Built it with tari. Done",
                &[
                    "Built it with tari. Done",
                    "Built it with tari. ",
                    "Built it with ",
                    "Built it with Tauri. Done",
                    "Built it with Tauri. Done",
                ]
            ),
            Some("Built it with Tauri. Done".into())
        );
    }

    #[test]
    fn a_retype_spread_over_several_readings_ends_with_its_word() {
        assert_eq!(
            track(
                "built with tari today",
                &[
                    "built with tari today",
                    "built with ",
                    "built with Tauri to",
                    "built with Tauri toda",
                    "built with Tauri today",
                    "built with Tauri today. More",
                    "built with Tauri today. More",
                ]
            ),
            Some("built with Tauri today".into())
        );
    }

    #[test]
    fn an_edit_across_the_edge_cannot_be_tracked() {
        assert_eq!(track("uses tari", &["Note: uses tari", "Notes tari"]), None);
    }

    #[test]
    fn a_cleared_field_ends_the_watch_with_the_last_reading() {
        assert_eq!(
            track(
                "see you at tari",
                &[
                    "see you at tari",
                    "see you at Tauri",
                    "see you at Tauri",
                    ""
                ]
            ),
            Some("see you at Tauri".into())
        );
    }

    #[test]
    fn windows_line_endings_match_the_pasted_newlines() {
        assert_eq!(
            track(
                "one\ntwo tari",
                &["one\r\ntwo tari", "one\r\ntwo Tauri", "one\r\ntwo Tauri"]
            ),
            Some("one\ntwo Tauri".into())
        );
    }

    #[test]
    fn a_paste_missing_from_the_field_is_not_watched() {
        assert!(Tracker::new("hello", "goodbye").is_none());
    }

    struct Fake {
        readings: RefCell<Vec<(u32, String)>>,
    }
    impl FieldReader for Fake {
        type Element = u32;
        fn focused(&self) -> Option<(u32, String)> {
            let mut r = self.readings.borrow_mut();
            if r.len() > 1 {
                Some(r.remove(0))
            } else {
                r.first().cloned()
            }
        }
        fn same(&self, a: &u32, b: &u32) -> bool {
            a == b
        }
    }

    fn run(readings: &[(u32, &str)], stop_after: u32) -> Option<String> {
        let fake = Fake {
            readings: RefCell::new(readings.iter().map(|(e, t)| (*e, t.to_string())).collect()),
        };
        let polls = Cell::new(0u32);
        let clock = Cell::new(Instant::now());
        watch(
            &fake,
            "a tari b",
            || polls.get() >= stop_after,
            |d| {
                polls.set(polls.get() + 1);
                clock.set(clock.get() + d);
            },
            || clock.get(),
        )
    }

    #[test]
    fn watch_stops_when_focus_moves_and_keeps_what_it_saw() {
        assert_eq!(
            run(
                &[
                    (1, "a tari b"),
                    (1, "a Tauri b"),
                    (1, "a Tauri b"),
                    (2, "other field")
                ],
                100
            ),
            Some("a Tauri b".into())
        );
    }

    #[test]
    fn watch_ends_on_a_new_dictation_and_after_its_time_limit() {
        assert_eq!(
            run(&[(1, "a tari b"), (1, "a Tauri b")], 3),
            Some("a Tauri b".into())
        );
        // 60 s of 0.5 s polls ends the watch even if nothing else happens.
        assert_eq!(run(&[(1, "a tari b")], u32::MAX), Some("a tari b".into()));
    }

    #[test]
    fn password_managers_are_never_watched() {
        assert!(private_app("1Password.exe"));
        assert!(private_app("com.bitwarden.desktop"));
        assert!(!private_app("slack.exe"));
    }
}

/// End-to-end checks against a real editor on this machine. They type into a
/// new Notepad (Windows) or TextEdit (macOS) document, fix a word the way a
/// user would, and run the real field reader, tracker and learning code.
/// Run on a desktop session: `cargo test --lib device_ -- --ignored --nocapture`.
/// Close other Notepad windows first. On macOS the terminal running the test
/// needs the Accessibility permission.
#[cfg(all(test, any(windows, target_os = "macos")))]
mod device_tests {
    use super::*;
    use crate::platform::field_reader::Reader;
    use std::process::Command;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::thread::sleep;

    #[cfg(windows)]
    mod editor {
        use super::*;
        use std::sync::OnceLock;

        /// A unique file name, so the test's Notepad window can be told apart
        /// from any other window, including the user's own Notepad.
        fn marker() -> &'static str {
            static MARKER: OnceLock<String> = OnceLock::new();
            MARKER.get_or_init(|| format!("yapyap-device-test-{}", std::process::id()))
        }
        fn file() -> std::path::PathBuf {
            std::env::temp_dir().join(format!("{}.txt", marker()))
        }

        /// Brings the test window to the front, then sends keys only if it is
        /// really in front. Never types into another window.
        const FRONT: &str = r#"
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public static class W {
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  public static string Title() { var s = new StringBuilder(512); GetWindowText(GetForegroundWindow(), s, 512); return s.ToString(); }
  [StructLayout(LayoutKind.Sequential)] struct MOUSEINPUT { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
  [StructLayout(LayoutKind.Explicit)] struct UNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
  [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint type; public UNION u; }
  [DllImport("user32.dll", SetLastError = true)] static extern uint SendInput(uint n, INPUT[] inputs, int size);
  static void Key(ushort vk, ushort scan, uint flags) {
    var i = new INPUT[1]; i[0].type = 1; i[0].u.ki.vk = vk; i[0].u.ki.scan = scan; i[0].u.ki.flags = flags;
    if (SendInput(1, i, Marshal.SizeOf(typeof(INPUT))) != 1) throw new Exception("SendInput failed");
    System.Threading.Thread.Sleep(15);
  }
  // Each character goes in as itself (KEYEVENTF_UNICODE), so no Shift is
  // involved and none can be dropped or stuck.
  public static void Type(string text) { foreach (var c in text) { Key(0, c, 4); Key(0, c, 4 | 2); } }
  public static void Back(int n) { for (var k = 0; k < n; k++) { Key(8, 0, 0); Key(8, 0, 2); } }
}
"@
$p = Get-Process notepad -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -like "*MARKER*" } | Select-Object -First 1
if (-not $p) { Write-Error "test Notepad window not found"; exit 2 }
for ($i = 0; $i -lt 5 -and -not ([W]::Title() -like "*MARKER*"); $i++) {
  [void][W]::ShowWindow($p.MainWindowHandle, 6); [void][W]::ShowWindow($p.MainWindowHandle, 9)
  [void][W]::SetForegroundWindow($p.MainWindowHandle); Start-Sleep -Milliseconds 300
}
if (-not ([W]::Title() -like "*MARKER*")) { Write-Error ("refusing to type: foreground is '" + [W]::Title() + "'"); exit 3 }
"#;

        fn powershell(script: &str) -> bool {
            Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .status()
                .is_ok_and(|status| status.success())
        }

        pub fn open() {
            std::fs::write(file(), "").expect("create test file");
            Command::new("notepad.exe")
                .arg(file())
                .spawn()
                .expect("start Notepad");
            sleep(Duration::from_secs(3));
            assert!(
                powershell(&FRONT.replace("MARKER", marker())),
                "could not bring the test Notepad to the front; no keys were sent"
            );
        }
        fn send(call: &str) {
            let script = format!("{}\n{call}", FRONT.replace("MARKER", marker()));
            assert!(
                powershell(&script),
                "test Notepad was not in front; no keys were sent"
            );
            // Notepad handles input late; let it catch up.
            sleep(Duration::from_millis(1000));
        }
        pub fn type_text(text: &str) {
            send(&format!("[W]::Type('{}')", text.replace('\'', "''")));
        }
        pub fn backspace(count: usize) {
            send(&format!("[W]::Back({count})"));
        }
        pub fn close() {
            // Empty the test document, then end only the test's Notepad.
            let script = format!(
                "{}\n$w = New-Object -ComObject WScript.Shell; $w.SendKeys('^a{{DELETE}}^s')",
                FRONT.replace("MARKER", marker())
            );
            let _ = powershell(&script);
            sleep(Duration::from_millis(500));
            let _ = powershell(&format!(
                "Get-Process notepad -ErrorAction SilentlyContinue | Where-Object {{ $_.MainWindowTitle -like '*{}*' }} | Stop-Process -Force",
                marker()
            ));
            let _ = std::fs::remove_file(file());
        }
        /// The window in front must be the test's before its field is read.
        pub fn assert_in_front() {
            assert!(
                powershell(&FRONT.replace("MARKER", marker())),
                "test Notepad is not in front"
            );
        }
    }

    #[cfg(target_os = "macos")]
    mod editor {
        use super::*;

        /// Brings TextEdit to the front and stops the script, before any key
        /// is sent, unless it really is in front. Never types elsewhere.
        const FRONT: &str = "tell application \"TextEdit\" to activate
delay 0.3
tell application \"System Events\"
  if (name of first application process whose frontmost is true) is not \"TextEdit\" then error \"refusing to type: TextEdit is not in front\"
end tell";

        fn osascript(script: &str) -> bool {
            Command::new("osascript")
                .args(["-e", script])
                .status()
                .is_ok_and(|status| status.success())
        }
        fn send(keys: &str) {
            assert!(
                osascript(&format!(
                    "{FRONT}\ntell application \"System Events\"\n{keys}\nend tell"
                )),
                "TextEdit was not in front, or the terminal lacks Accessibility; no keys were sent"
            );
        }
        pub fn open() {
            assert!(
                osascript("tell application \"TextEdit\" to make new document"),
                "could not open a TextEdit document"
            );
            sleep(Duration::from_secs(2));
            assert_in_front();
        }
        pub fn type_text(text: &str) {
            let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
            send(&format!("keystroke \"{escaped}\""));
        }
        pub fn backspace(count: usize) {
            send(&format!("repeat {count} times\nkey code 51\nend repeat"));
        }
        pub fn close() {
            let _ = osascript("tell application \"TextEdit\" to close front document saving no");
        }
        /// The app in front must be TextEdit before its field is read.
        pub fn assert_in_front() {
            assert!(osascript(FRONT), "TextEdit is not in front");
        }
    }

    /// Types `pasted`, starts a watch, runs `edit`, and returns what the
    /// watch saw the pasted text become.
    fn observe(pasted: &str, edit: impl FnOnce()) -> Option<String> {
        /// Closes the test document even when an assertion fails.
        struct Close;
        impl Drop for Close {
            fn drop(&mut self) {
                editor::close();
            }
        }
        // Editors may capitalize a sentence's first letter, so test text
        // starts with a capital.
        editor::open();
        let _close = Close;
        editor::type_text(pasted);
        sleep(Duration::from_millis(800));
        editor::assert_in_front();
        let stop = Arc::new(AtomicBool::new(false));
        let watcher = {
            let stop = stop.clone();
            let pasted = pasted.to_owned();
            std::thread::spawn(move || {
                let reader = Reader::new().expect(
                    "field reader unavailable (macOS: grant Accessibility to this terminal)",
                );
                let (_, text) = reader
                    .focused()
                    .expect("focused editor field is not readable");
                assert!(
                    text.contains(&pasted),
                    "field text {text:?} did not contain the typed text {pasted:?}"
                );
                watch(
                    &reader,
                    &pasted,
                    || stop.load(Ordering::Acquire),
                    std::thread::sleep,
                    Instant::now,
                )
            })
        };
        sleep(Duration::from_millis(1500));
        edit();
        // Let at least two readings see the settled edit.
        sleep(Duration::from_millis(2000));
        stop.store(true, Ordering::Release);
        watcher.join().expect("watch thread panicked")
    }

    #[test]
    #[ignore = "drives a real editor; run on a desktop"]
    fn device_learns_a_fixed_last_word() {
        let seen = observe("We built it with tari", || {
            editor::backspace(4);
            editor::type_text("Tauri");
        });
        assert_eq!(seen.as_deref(), Some("We built it with Tauri"));
        let mut data = crate::personalization::Personalization::default();
        let learned = crate::personalization::learn_observed(
            &mut data,
            "We built it with tari",
            seen.as_deref().unwrap(),
        );
        assert_eq!(learned.len(), 1);
        assert_eq!(
            (learned[0].heard.as_str(), learned[0].meant.as_str()),
            ("tari", "Tauri")
        );
        println!("device: learned {:?}", learned);
    }

    #[test]
    #[ignore = "drives a real editor; run on a desktop"]
    fn device_learns_when_retyping_two_words_and_ignores_text_typed_after() {
        let seen = observe("See you at tari today", || {
            editor::backspace(10);
            editor::type_text("Tauri today. Thanks");
        });
        assert_eq!(seen.as_deref(), Some("See you at Tauri today"));
        println!("device: saw {:?}", seen);
    }

    #[test]
    #[ignore = "drives a real editor; run on a desktop"]
    fn device_learns_nothing_from_a_change_of_mind() {
        let seen = observe("Meet on Tuesday", || {
            editor::backspace(7);
            editor::type_text("Wednesday");
        })
        .expect("watch saw the field");
        let mut data = crate::personalization::Personalization::default();
        assert!(
            crate::personalization::learn_observed(&mut data, "Meet on Tuesday", &seen).is_empty()
        );
        println!("device: saw {seen:?}, learned nothing");
    }
}
