# HAN-69 — Screen Words Verification

Sections 1–5 measure on-device reading (`platform/screen_text*.rs`) and word picking (`screen_words.rs`); they send nothing over the network, and no real screen text, picked words or window titles are logged or stored. Sections 2 and 3 were measured before the last reader changes and have not been repeated. The [real API check](#real-api-check-2026-12-30) at the end sends made-up sentences to OpenAI.

## 1. Method

### 1.1 Word Picker (`desktop/src-tauri/src/screen_words.rs`)
- **Entry points:** `pick_words(text, known, limit)` and `pick_words_near(text, caret_byte, known, limit)`.
- **Vocabulary & validation reuse:** Reuses `personalization::valid_term` and `personalization::COMMON` with zero new dependencies or dictionaries.
- **Categories picked:** File names (`liveTranscription.ts`, `Cargo.toml`), identifiers (`camelCase`, `PascalCase`, `snake_case`, code-like `kebab-case`, clean bare hosts / reverse-DNS bundle IDs, `C++`/`C#`), acronyms (`UIA`, `HWND`, `CSP`), proper names inside running text, and genuinely rare technical lowercase words (`cpal`, `reqwest`, `kubectl`, `objc2`).
- **Each line by itself:** no other line says what a line is. It is one of: **English** (two different words from a short list of very common words that the other languages listed below rarely use, or one in a line of up to 6 words), which gives rare lowercase words and capitalised words inside a sentence, the latter only when fewer than a third of the line's words are capitalised; **unspaced** (Chinese, Japanese, Korean), which gives capitalised Latin words; **code** (`::`, `()`, `{`, `=>`, `$ `, `import`, a path), which adds rare lowercase words, its comment being judged as prose on its own; or **other**, which gives only identifiers, file names, acronyms, ticket ids and hosts. The word after `Hi`, `Hey`, `Hello`, `Dear` or `Thanks` at the start of any line counts as a name. Headings, menus and buttons in ordinary words have none of this evidence; a token with a telling shape, such as a file name or an identifier, is picked from them too. An all-capitals word of letters counts as an acronym only if it has 2 to 6 letters and its line, or comment, also has a word that isn't all capitals, so a list in capitals read one item per line gives nothing (`a_list_in_capitals_gives_no_words`).
- **Other languages:** at least 4 ordinary sentences each in German, Dutch, French, Spanish, Italian, Portuguese, Polish, Swedish, Russian, Arabic, Chinese and Japanese, each alone, below an English line and as a comment in three kinds of code line, give no words except the names listed in the test (`ordinary_sentences_give_no_words_wherever_they_stand`).
- **Ranking:** Closeness to `caret_byte` (or end of `text` when unknown), then occurrence frequency (`ln_1p`), then unusualness tier; case-insensitive deduplication; case-insensitive exclusion of `known`.
- **Secrets:** grouped keys, PEM blocks and recovery phrases are found in the original text before anything is cut. A line naming a secret anywhere (password, passphrase, passcode, pwd, secret, token, credential, bearer, authorization, cookie, PIN, CVV, SSN, the recovery, backup, security, access and one-time codes, API, private, signing, license and other keys, those words in a few other languages, and names ending in `_PASS`, `_PWD`, `_SECRET`, `_TOKEN`, `_KEY` or `_CREDENTIALS`, matched on whole words after splitting camelCase and snake_case) gives nothing, nor does the next line with letters or digits (the next twelve when the line is only a label: up to four words and no value after `:` or `=`); in a table (lines with `|` or tabs) the whole table gives nothing. `nothing_of_a_labelled_secret_is_picked_however_it_is_laid_out` checks 35 labels × 12 layouts × 5 values.
- **Single words and PII:** also dropped are emails (the whole run of non-spaces around an `@` that has a letter, digit or `._-+` on both sides), credentials in URLs, query strings, non-file URL paths, folders (only the file name is kept, so no user name leaks), digit runs like phone and card numbers, UUIDs, hashes, known key prefixes (`sk-`, `ghp_`, `AKIA`, `AIza`, `eyJ`, `xoxb-`, …), high-entropy strings, and words with two or more digits and no `_`, `-` or `.` unless the digits are a usual size (8 to 512).
- **Unicode & complexity:** linear in the text, with a capped candidate map (`MAX_CANDIDATES = 8,192`); Latin identifiers are split cleanly from adjacent CJK text. 20,000 characters of awkward input take under 20 ms in an optimised build (`worst_inputs_stay_fast`).

### 1.2 Screen Reader (`desktop/src-tauri/src/platform/screen_text*.rs`)
- **Shared invariants & tree walker (`screen_text.rs`):**
  - Single-flight atomic gate (`IN_FLIGHT`) ensures at most one read runs at a time (`ReadMethod::SkippedBusy` if busy).
  - Runs on a dedicated OS thread awaited via `tokio::sync::oneshot` + `tokio::time::timeout` so it never blocks the caller or main thread; the worker stops walking after 400 ms, checks that the same window is still in front and only then hands over partial text; the caller waits about 600 ms in total and gets nothing from a stuck worker.
  - Refuses unknown apps (`SkippedUnknownApp`), YapYap itself, desktop/shell windows (`SkippedShell`), apps on `correction_watch::private_app` (`SkippedPrivateApp`), missing permission (`NoPermission`), and password/secure fields (`SkippedPassword` when focused; fail-closed `NodeKind::SecureOrUnknown` during walks whenever `IsPassword` or `AXRole`/`AXSubrole` fails or times out).
  - **Content-only policy:** Starts from the focused element's enclosing document or content area (`Document` or content `Pane` on Windows; `AXWebArea`, `AXScrollArea`, or `AXTextArea` on macOS) and prunes window titles, title bars, tab strips, toolbars, menu bars, status bars, bookmarks, address bars, and caption buttons (`NodeKind::Chrome`). If only chrome is visible, returns nothing (`ReadMethod::Empty`). A focused element under chrome, or one whose parents can't all be looked up to the window or document, is not read on its own; the window walk is used instead.
  - **Race-free identity & foreground verification:** Captures window/PID/app-id from one OS handle (`HWND` on Windows, one `NSRunningApplication` on macOS) and verifies at the end of a foreground read that the same window/PID is still in front (`ReadMethod::FocusChanged` drops the text if focus moved).
  - **Bounded wake budget & caps:** Waking gets at most its own share of `options.timeout` (`wake_deadline`, always reserving time for the walk). Hitting the element cap, child cap, char cap, or deadline always sets `truncated = true`. An element whose visible range is empty or blank gives nothing; only one without visible ranges at all has its whole text read, if that is at most 4,000 UTF-16 units.
  - Custom `Debug` impl on `ScreenText` prints only `text_chars` so screen text never appears in logs or panic messages.
- **Windows (`screen_text_windows.rs`):** UI Automation (`CUIAutomation8` / `IUIAutomation2`) with `SetConnectionTimeout` and `SetTransactionTimeout` clamped to `100..=350 ms`. Skips `Progman`, `WorkerW`, `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, and Explorer shell frames. For awake Chromium/Electron windows, starts directly at the `Document` (`RootWebArea`) element; when asleep with `wake: false`, returns nothing without touching waking properties.
- **macOS (`screen_text_macos.rs`):** Accessibility API in the style of `insertion_macos.rs`, checking `app_control_macos::allowed_somewhere()` / `allowed_in(pid)` without prompting. Every obtained `AXUIElement` is wrapped in `AxElement` which always sets `AXUIElementSetMessagingTimeout` (`<= 0.3 s`). Requires `AXRole == "AXWindow"` for window walks, skips the Dock, reads Finder only when it has a focused window (a main window alone means the desktop has focus), caps child copying before retaining and falls back to `AXChildren` when `AXVisibleChildren` is empty, checks `AXNumberOfCharacters` before `AXValue` so huge scrollback is never copied, and reuses `insertion_macos::{is_chromium_pid, chromium_app_awake_or_wake}` so waking applies only to Chromium/Electron apps and wakes at most once. YapYap and private apps are rejected before any question about their windows; the window, cut by every enclosing scroll area and web area, decides what is on screen; a role or subrole the batched call fails on is asked for singly; and the focused element is read only if its window is the checked one.
- **macOS in web pages:** every element with a size cuts down what can be seen inside it; an element 1 px high or wide gives no text, since that is how Chromium reports lines scrolled out of a box; and once a window walk meets a web area only web-area text is kept. A label that reports a length of 0, as Electron's labels do, is read and judged by its real length. Measured in [Mac, real windows](#mac-real-windows-2026-12-30).

---

## 2. Live Open-Window Measurements on Windows (`wake: false`, 5 reads/window)

**These numbers predate the reader changes made after review** (`980a7e8` and later): the toolbar walk, the front-window check before partial text, the rule for text boxes without a visible range, and bounded text requests. They have not been measured again.

Measured on Windows 11 with host idle (`50,300+ s`). Apps not listed below (`Code.exe`, `Cursor.exe`, `WindowsTerminal.exe`, `msedge.exe`, `notepad.exe`) had no open top-level windows on this PC at measurement time and were not opened.

**After Round 2 fixes (content-only + shell skipping + tightened word picker):**

| Executable | Win # | Window Class | Minimized | Chars (Before → After) | Elements | Median ms (min–max) | Truncated | How | Words (Before → After) |
| :--- | :---: | :--- | :---: | :---: | :---: | :---: | :---: | :--- | :---: |
| `t3 code (beta).exe` | 1 | `Chrome_WidgetWin_1` | No | 23 → **0** | 14 | 10.7 (10.0–23.8) | No | `empty` | 2 → **0** |
| `chrome.exe` | 1 | `Chrome_WidgetWin_1` | Yes | 563 → **0** | 15 | 12.4 (12.2–13.2) | No | `empty` | 31 → **0** |
| `claude.exe` | 1 | `Chrome_WidgetWin_1` | Yes | 23 → **0** | 17 | 12.2 (11.4–13.0) | No | `empty` | 2 → **0** |
| `chatgpt.exe` | 1 | `Chrome_WidgetWin_1` | Yes | 0 → **0** | 9 | 8.7 (8.5–10.4) | No | `empty` | 0 → **0** |
| `explorer.exe` | 1 | `CabinetWClass` | Yes | 0 → **0** | 3 | 5.8 (5.8–6.9) | No | `empty` | 0 → **0** |
| `explorer.exe` | 2 | `ApplicationFrameWindow` | No | 0 → **0** | 0 | 0.1 (0.1–0.2) | No | `skipped_shell` | 0 → **0** |
| `explorer.exe` | 3 | `Progman` | No | 447 → **0** | 0 | 0.1 (0.1–0.1) | No | `skipped_shell` | 52 → **0** |

**Key observations:**
- Desktop/shell windows (`explorer.exe` `Progman`, `ApplicationFrameWindow`) are skipped immediately in ~0.1 ms (`skipped_shell`).
- Asleep Chromium/Electron windows (`t3 code (beta).exe`, `chrome.exe`, `claude.exe`, `chatgpt.exe`) no longer leak window caption buttons, tab titles, bookmarks, or toolbar labels — all return `0 chars / 0 words` (`empty`) and remain unwoken across all 5 runs.

---

## 3. Chromium / Electron Wake Investigation & Measurements

The source findings in §3.1 still apply. **The timings and counts in §3.2 predate the reader changes made after review** (`980a7e8` and later) and have not been measured again.

### 3.1 What Wakes Chromium on Windows (from Chromium `main` Source)
Verified directly in Chromium's source (`content/browser/renderer_host/legacy_render_widget_host_win.cc`, `ui/accessibility/platform/ax_platform.cc`, `ui/accessibility/platform/ax_platform_node_win.cc`, `content/browser/accessibility/browser_accessibility_state_impl.cc`):
1. **Browser chrome vs. web content:** Walking Views nodes in `Chrome_WidgetWin_1` (`!IsWebContent()`) only triggers `OnPropertiesUsedInBrowserUI()` -> `ui::AXMode::kNativeAPIs`, which does **not** build the web DOM accessibility tree.
2. **Non-waking probe (`wake: false`):** `UIA_NativeWindowHandlePropertyId`, `UIA_RuntimeIdPropertyId`, and `AXPlatformNodeWin::Navigate(FirstChild)` explicitly do **not** call `OnPropertiesUsedInWebContent()`. Probing `Chrome_RenderWidgetHostHWND` via `RawViewWalker::GetFirstChildElement` twice detects whether web accessibility is asleep without waking it.
3. **Waking web content (`wake: true`):**
   - **Native UIA provider (modern Chrome/Edge/Electron):** Querying a waking UIA property (`Name`, `ControlType`, `IsOffscreen`, `IsPassword`) or `UIA_TextPatternId` on the `RootWebArea` child of `Chrome_RenderWidgetHostHWND` triggers `AXPlatformNodeWin::NotifyAPIObserverForPropertyRequest` / `NotifyAPIObserverForPatternRequest` -> `OnPropertiesUsedInWebContent()` / `OnInlineTextBoxesUsedInWebContent()` -> `EnableAXModeFromPlatform(ui::kAXModeBasic | kExtendedProperties | kInlineTextBoxes)`.
   - **Legacy MSAA fallback (older Chromium/Electron):** Sending `WM_GETOBJECT` with `kIdScreenReaderHoneyPot` (`lParam = 1`) to `Chrome_RenderWidgetHostHWND` sets `screen_reader_honeypot_queried_ = true`; pairing it with `LegacyIAccessiblePattern::CurrentName` (MSAA `get_accName`) sets `is_name_used_ = true` (`crbug.com/416429182`), which together trigger `OnPropertiesUsedInWebContent()`.
4. **Persistence:** `BrowserAccessibilityStateImpl::EnableAXModeFromPlatform` installs a process-scoped `ScopedAccessibilityMode` (`CreateScopedModeForProcess`). Once woken, accessibility **stays enabled for that Chromium/Electron process until it exits**.

### 3.2 Synthetic Chrome 159 Wake Measurement (`idle_secs = 50,344.4`)
Fresh `chrome.exe` (`159.0.8154.113`) launched with a temporary profile and synthetic HTML page (`314` visible body chars including `liveTranscription.ts`, `screen_words.rs`, `tokio-tungstenite`, `GraphQL`, `WebSocket`, `Priya`, `Kowalski`, `Ghostty`, `Playwright`, `Supabase`, `Kubernetes`):

| Phase | Run | Chars (Before → After) | Elements | Time (ms) | Truncated | How | Words (Before → After) | Synthetic Term Found |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- | :---: | :---: |
| `wake_false_before` | 1 | 325 → **0** | 0 | 21.9 | No | `empty` | 4 → **0** | No |
| `wake_false_before` | 2 | 325 → **0** | 0 | 2.2 | No | `empty` | 4 → **0** | No |
| `wake_true_cold` | 1 | 459 → **314** | 1 | 8.3 | No | `tree_walk` | 23 → **16** | Yes |
| `wake_false_after` | 1 | 459 → **314** | 1 | 4.3 | No | `tree_walk` | 23 → **16** | Yes |
| `wake_false_after` | 2 | 459 → **314** | 1 | 4.3 | No | `tree_walk` | 23 → **16** | Yes |
| `wake_false_after` | 3 | 459 → **314** | 1 | 4.5 | No | `tree_walk` | 23 → **16** | Yes |

**Findings:**
- With `wake: false`, Chrome stays asleep and returns `0 chars / 0 words` in **2.2 ms** (no browser chrome leaked).
- With `wake: true`, waking and reading the 314-char page directly from its `Document` (`RootWebArea`) via `TextPattern::GetVisibleRanges` took **8.3 ms** (1 element, 16 words, zero browser chrome). Subsequent warm `wake: false` reads took **4.3–4.5 ms**, confirming accessibility stays on for that process. Larger real-world web/Electron DOMs can still take hundreds of milliseconds to ~1.5–2 s on the first cold wake.

---

## 4. Synthetic Yield Fixtures

Printed by `cargo test --lib --locked screen_words::tests::print_synthetic_fixture_yield -- --ignored --nocapture`. "Before" is the last version that judged the whole text (`8f3c1b9`); "Now" drops whole lines around a secret label and judges each line by itself:

| Fixture | Before | Now | Lost, and why |
| :--- | :---: | :--- | :--- |
| **Code file** | 9 | **8:** `liveTranscription.ts`, `IUIAutomationTextPattern`, `readVisibleRanges`, `uia_timeout_ms`, `max_chars`, `ScreenTextCollector`, `valid_term`, `COMMON` | `API`: its comment line says "API key" |
| **Chat** | 9 | **7:** `liveTranscription.ts`, `WebSocket`, `Cargo.toml`, `HAN-69`, `Playwright`, `YapYap`, `Ghostty` | `Priya`, `Tauri`: their line has one English marker and more than 6 words |
| **Terminal** | 6 | **5:** `screen-words`, `HEAD`, `PS`, `screen_words`, `linear_time_on_200k_characters` | `kubectl`: on the `OPENAI_API_KEY=` line |
| **Email** | 8 | **6:** `Supabase`, `PostgreSQL`, `DevOps`, `FastAPI`, `Marcus`, `Kowalski` | `postgres.sql`, `docs.supabase.com`: their line holds `token=` |
| **Web page** | 11 | **11:** `Node.js`, `tokio-tungstenite`, `macOS`, `TypeScript`, `tauri.conf.json`, `reqwest`, `Vitest`, `Vite`, `CSP`, `WebviewWindowBuilder`, `docs.tauri.app` | — |

Six suites of ordinary UI text (menus, browser chrome, settings, file manager, headings and buttons) yield no words (`ordinary_ui_text_yields_no_words`).

Secrets/PII excluded in all runs: `sk-disposable-*`, emails (`soren@example.com`, `nadia.kowalski@acme.io`, `marcus@acme.io`), phone `+1-415-555-0199`, OS username `alice`, git SHA `083f890`, query params (`?token=secret123`, `?ref=nav`), password value `TempPassValue99`.

---

## 5. Which apps are worth reading

- **Worthwhile:** native editors and terminals expose their content with no wake. Chromium and Electron coding, assistant and browser apps expose nothing until woken; once woken, reading the document takes a few to tens of milliseconds.
- **Skipped:** desktop and shell surfaces, password managers and other private apps, and every YapYap build.

Current limits: 20,000 characters; a 400 ms walk budget and about 600 ms of waiting by the caller; 40 words; 64 held dictations.

Not yet measured: real Windows editors and terminals (none was open in §2).

## Mac, real windows (2026-12-30)

macOS 27.3.1, Mac idle and unlocked. Apps the test opened held made-up text only; for the owner's T3 Code window only counts were printed. Times are the reader's own; a first read includes start-up cost. No text or picked words were logged.

| App and window | Read | Characters | Words | Time | What was checked |
| :--- | :--- | :---: | :---: | :---: | :--- |
| T3 Code, as open | 5 reads | 1,950 | 14 | 32 ms, then 18–19 ms | Counts only |
| TextEdit, own file | 5 reads | 149 | 1 | 27 ms, then 1 ms | Document read; file name in the title not read; key and password lines read on the device, none of them picked |
| Terminal, own script | 5 reads | 76 | 3 | 26 ms, then 1 ms | Printed file read; script name not read |
| Safari, own page, first read after launch | 1 read | 124 | 0 | 42 ms | None of the page: only Safari's own text |
| Safari, own page, later | 5 reads | 719 | 4 | 11–50 ms | Visible words yes; far below, title and password no; hidden line of a `role="region"` scrolling box no; **hidden line of a bare `div` scrolling box yes** |
| Chrome, own instance, first read, waking | 1 read | 211 | 3 | 305 ms | Visible words yes; far below, title, password and both scrolling boxes' hidden lines no |
| Chrome, 2 s later | 3 reads | 211 | 3 | 38 ms, then 10–12 ms | As above |
| Chrome, focused password field | 1 read | 0 | 0 | 23 ms | `skipped_password` |

- The first dictation after an app such as Safari starts may get no words: it builds its accessibility tree only when first asked.
- Safari's tree has no element for a bare `div` that scrolls, so the lines hidden in it can't be told from visible ones.
- In the T3 Code window, 29 static texts (1,477 characters) were 1 px slivers on the edge of an enclosing element; with the sliver rule off, a read of it gave 2,932 characters instead of 1,950.
- A paused app (TextEdit, at `8f3c1b9`) gave nothing after 606 ms and was read again once resumed.

## Real API check (2026-12-30)

### Method

- 11 made-up sentences: 8 with target words (names, file names, identifiers) and 3 controls that sound like them ("cargo", "prism", "tip top"). One synthetic voice (`gpt-4o-mini-tts`, `marin`), 24 kHz audio, sent at real speed after the session was ready.
- Hint lists of 40 words: the sentence's target words (for controls, the sound-alike words) among made-up and technical distractors.
- Words spelled as intended are counted per target word. A wrong insertion is a hint word in the transcript that was not spoken. WER is the word error rate against the intended spelling. "Wait" is from finishing the audio to the completed transcript; for `gpt-transcribe` it is the upload request.
- Keys and provider messages were never written out. The test code is on branch `factory/screen-words-probe`.

### Part A: what a mid-session `session.update` does (one sentence, 6.6 s)

| Model | Update | Outcome | Acknowledged in | Target words | First word kept | Wait |
| :--- | :--- | :--- | ---: | :---: | :---: | ---: |
| `gpt-live-transcribe` | none | — | — | 0/3 | yes | 525 ms |
| `gpt-live-transcribe` | 0.5 s into the audio | accepted | 66 ms | 2/3 | **no** | 486 ms |
| `gpt-live-transcribe` | right before commit | accepted | 77 ms | 0/3 | **empty transcript** | 514 ms |
| `gpt-live-transcribe` | invalid value | rejected, our `event_id` in `error.event_id` | 74 ms | 0/3 | yes | 734 ms |
| `gpt-realtime-2.1-mini` | 0.5 s into the audio | accepted | 80 ms | 3/3 | yes | 370 ms |
| `gpt-realtime-2.1-mini` | right before commit | accepted | 86 ms | 3/3 | yes | 572 ms |
| `gpt-realtime-2.1-mini` | invalid value | rejected, same field | 66 ms | 0/3 | yes | 364 ms |
| `gpt-realtime-2.1` | 0.5 s into the audio | accepted | 65 ms | 3/3 | yes | 527 ms |
| `gpt-realtime-2.1` | right before commit | accepted | 102 ms | 3/3 | yes | 817 ms |
| `gpt-realtime-2.1` | invalid value | rejected, same field | 66 ms | 2/3 | yes | 554 ms |

After a rejected update the dictation went on and completed on all three models.

### Part B: how much the words help

| Model | Hints | Runs | Target words | First word kept | Wrong insertions | WER, targets | WER, controls | Median wait |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `gpt-live-transcribe` | none | 22 | 11/48 | 22/22 | 0 | 0.372 | 0.000 | 688 ms |
| `gpt-live-transcribe` | first configuration | 22 | 34/48 | 22/22 | 4 | 0.168 | 0.079 | 674 ms |
| `gpt-live-transcribe` | update at 0.4 s | 22 | 35/48 | **2/22** | 2 | 0.241 | 0.197 | 523 ms |
| `gpt-realtime-2.1-mini` | none | 22 | 15/48 | 22/22 | 0 | 0.275 | 0.000 | 413 ms |
| `gpt-realtime-2.1-mini` | first configuration | 22 | 43/48 | 22/22 | 0 | 0.043 | 0.000 | 428 ms |
| `gpt-realtime-2.1-mini` | update at 0.4 s | 22 | 43/48 | 22/22 | 0 | 0.048 | 0.026 | 435 ms |
| `gpt-realtime-2.1` | none | 11 | 13/24 | 11/11 | 0 | 0.175 | 0.000 | 574 ms |
| `gpt-realtime-2.1` | first configuration | 11 | 24/24 | 11/11 | 0 | 0.000 | 0.000 | 619 ms |
| `gpt-realtime-2.1` | update at 0.4 s | 11 | 24/24 | 11/11 | 0 | 0.000 | 0.000 | 645 ms |
| `gpt-transcribe` | none | 22 | 17/48 | 22/22 | 0 | 0.367 | 0.000 | 479 ms |
| `gpt-transcribe` | with the upload | 22 | 40/48 | 22/22 | 1 | 0.078 | 0.014 | 490 ms |

Accepted updates were acknowledged in 65 to 107 ms.

### Part C: the app's order on the live model

Run after the hold was built, to check that the live model keeps all audio when the update and the held audio go out back to back, without waiting for the acknowledgement. The app's streaming loop ran on a ready connection, audio in 50 ms pieces at real speed from the start, and the words arrived after the first piece. Four sentences (targets 01, 02 and 06, control 03) per delay.

| Words arrive after the first audio | Runs | Update sent before any audio | Accepted | First word kept | Target words | Wrong insertions | Wait, median (range) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 30 ms | 4 | 4 | 4 | 4/4 | 6/9 | 1 | 486 ms (455–713) |
| 200 ms | 4 | 4 | 4 | 4/4 | 7/9 | 1 | 632 ms (496–710) |
| 600 ms (after the 350 ms hold) | 4 | 0 (none sent) | — | 4/4 | 1/9 | 0 | 528 ms (467–746) |

No transcript was shorter than its sentence. Acknowledgements took 66 to 120 ms, and once 991 ms; the audio did not wait for them and was kept. The wrong insertion is "Prisma" for "prism" again.

### Cost

About $0.42 by estimate (from published prices and audio length): 244 requests in total for the three parts and the preparation, none failed. Parts A and B had used $0.40 and 232 requests.

### Findings

- **The live model loses audio received before a `session.update`.** An update 0.4 s into the audio lost the first word in 20 of 22 runs; an update right before commit left the transcript empty. The realtime models lost nothing. This is why the app updates the live model only before the first audio (see [`DECISIONS.md`](../DECISIONS.md)).
- **Hints can put a wrong word into sound-alike sentences.** On the control sentences the live model wrote "Prisma" for "prism" and "Tiptap" for "tip top"; `gpt-transcribe` wrote "Prisma" for "prism" once. The realtime models did not in these runs.

### Limits

One synthetic voice, 11 sentences, clean audio, one network and one day. Part C ran the app's streaming loop with four sentences and recorded audio; a real microphone and the app itself were not part of it.
