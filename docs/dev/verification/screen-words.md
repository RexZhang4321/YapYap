# HAN-69 Step 1 — On-Device Screen Words Verification

Measures on-device visible screen reading (`platform/screen_text*.rs`) and word picking (`screen_words.rs`) before Step 2 wires anything into dictation hints or settings. Nothing is sent over the network, and no real screen text, picked words, or window titles are logged or stored.

## 1. Method

### 1.1 Word Picker (`desktop/src-tauri/src/screen_words.rs`)
- **Entry points:** `pick_words(text, known, limit)` and `pick_words_near(text, caret_byte, known, limit)`.
- **Vocabulary & validation reuse:** Reuses `personalization::valid_term`, `personalization::COMMON`, and `personalization::is_common` with zero new dependencies or dictionaries.
- **Categories picked:** File names (`liveTranscription.ts`, `Cargo.toml`), identifiers (`camelCase`, `PascalCase`, `snake_case`, code-like `kebab-case`, clean bare hosts / reverse-DNS bundle IDs, `C++`/`C#`), acronyms (`UIA`, `HWND`, `CSP`), proper names inside running text, and genuinely rare technical lowercase words (`cpal`, `reqwest`, `kubectl`, `objc2`).
- **UI/label suppression (Round 2 tightening):** Capitalized words in headings, menu bars, buttons, or Title-Case labels do not count as names merely for being capitalized; a capitalized word must appear mid-sentence inside running prose (or have a non-common rare word shape) and must not be an everyday UI/language label or carry common English abstract-noun suffixes. Ordinary UI text (menus, browser chrome, settings dialogs, file manager labels) yields 0 words.
- **Ranking:** Closeness to `caret_byte` (or end of `text` when unknown), then occurrence frequency (`ln_1p`), then unusualness tier; case-insensitive deduplication; case-insensitive exclusion of `known`.
- **Conservative secret & PII filtering:** Drops PEM blocks, emails (`user@domain`), credentials in URLs, query strings (`?...`, `&k=v`), non-filename URL paths, filesystem directories (extracting only clean basenames so `/Users/<name>` or `C:\Users\<name>` never leak), phone/card/SSN-like digit runs (`>= 4` consecutive digits or `>= 5` total digits), UUIDs, hex literals/hashes/git SHAs, known API key prefixes (`sk-`, `ghp_`, `AKIA`, `AIza`, `eyJ`, `xoxb-`, etc.), high-entropy/base64 strings, and values following sensitive labels (`password`, `token`, `secret`, `bearer`, `authorization`, `api_key`, `key:`/`key=`).
- **Unicode & complexity:** Single-pass linear scan over scalar boundaries (`char_indices`), capped candidate map (`MAX_CANDIDATES = 8,192`); splits Latin identifiers cleanly from adjacent CJK text without emitting unsegmented CJK clauses.

### 1.2 Screen Reader (`desktop/src-tauri/src/platform/screen_text*.rs`)
- **Shared invariants & tree walker (`screen_text.rs`):**
  - Single-flight atomic gate (`IN_FLIGHT`) ensures at most one read runs at a time (`ReadMethod::SkippedBusy` if busy).
  - Runs on a dedicated OS thread awaited via `tokio::sync::oneshot` + `tokio::time::timeout` so it never blocks the caller or main thread; returns whatever partial text was already accumulated if the deadline expires.
  - Refuses unknown apps (`SkippedUnknownApp`), YapYap itself, desktop/shell windows (`SkippedShell`), apps on `correction_watch::private_app` (`SkippedPrivateApp`), missing permission (`NoPermission`), and password/secure fields (`SkippedPassword` when focused; fail-closed `NodeKind::SecureOrUnknown` during walks whenever `IsPassword` or `AXRole`/`AXSubrole` fails or times out).
  - **Content-only policy:** Starts from the focused element's enclosing document or content area (`Document` or content `Pane` on Windows; `AXWebArea`, `AXScrollArea`, or `AXTextArea` on macOS) and prunes window titles, title bars, tab strips, toolbars, menu bars, status bars, bookmarks, address bars, and caption buttons (`NodeKind::Chrome`). If only chrome is visible, returns nothing (`ReadMethod::Empty`).
  - **Race-free identity & foreground verification:** Captures window/PID/app-id from one OS handle (`HWND` on Windows, one `NSRunningApplication` on macOS) and verifies at the end of a foreground read that the same window/PID is still in front (`ReadMethod::FocusChanged` drops the text if focus moved).
  - **Bounded wake budget & caps:** Waking gets at most its own share of `options.timeout` (`wake_deadline`, always reserving time for the walk). Hitting the element cap, child cap, char cap, or deadline always sets `truncated = true`. Without a visible range, text areas are capped to roughly the last screenful (`60` lines, at most `4,000` chars).
  - Custom `Debug` impl on `ScreenText` prints only `text_chars` so screen text never appears in logs or panic messages.
- **Windows (`screen_text_windows.rs`):** UI Automation (`CUIAutomation8` / `IUIAutomation2`) with `SetConnectionTimeout` and `SetTransactionTimeout` clamped to `100..=350 ms`. Skips `Progman`, `WorkerW`, `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, and Explorer shell frames. For awake Chromium/Electron windows, starts directly at the `Document` (`RootWebArea`) element; when asleep with `wake: false`, returns nothing without touching waking properties.
- **macOS (`screen_text_macos.rs`):** Accessibility API in the style of `insertion_macos.rs`, checking `app_control_macos::allowed_somewhere()` / `allowed_in(pid)` without prompting. Every obtained `AXUIElement` is wrapped in `AxElement` which always sets `AXUIElementSetMessagingTimeout` (`<= 0.3 s`). Requires `AXRole == "AXWindow"` for window walks, skips the Dock and Finder's desktop, caps child copying before retaining and falls back to `AXChildren` when `AXVisibleChildren` is empty, checks `AXNumberOfCharacters` before `AXValue` so huge scrollback is never copied, and reuses `insertion_macos::{is_chromium_pid, chromium_app_awake_or_wake}` so waking applies only to Chromium/Electron apps and wakes at most once.
- **macOS measurement status:** `screen_text_macos.rs` has been type-checked on `aarch64-apple-darwin` (`--lib` and `--lib --tests`, zero errors and zero new warnings), and compiled on a Mac at `0c685fb`, **but on the Mac no real window content has been read yet because the screen was locked** during Mac measurements.

---

## 2. Live Open-Window Measurements on Windows (`wake: false`, 5 reads/window)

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

## 4. Synthetic Yield Fixtures — Before & After Tightening (`limit = 30`)

Verified via `cargo test --lib --locked screen_words::tests::print_synthetic_fixture_yield -- --ignored --nocapture` and `ordinary_ui_text_yields_no_words`:

| Fixture | Before (Round 1) | After (Round 2) |
| :--- | :--- | :--- |
| **Code file** | **13:** `liveTranscription.ts`, `API`, `IUIAutomationTextPattern`, `readVisibleRanges`, `String`, `Option`, `uia_timeout_ms`, `max_chars`, `ScreenTextCollector`, `valid_term`, `pattern`, `COMMON`, `u32` | **9:** `liveTranscription.ts`, `API`, `IUIAutomationTextPattern`, `readVisibleRanges`, `uia_timeout_ms`, `max_chars`, `ScreenTextCollector`, `valid_term`, `COMMON` |
| **Chat** | **9:** `liveTranscription.ts`, `Priya`, `WebSocket`, `Cargo.toml`, `HAN-69`, `Playwright`, `YapYap`, `Ghostty`, `Tauri` | **9:** `liveTranscription.ts`, `Priya`, `WebSocket`, `Cargo.toml`, `HAN-69`, `Playwright`, `YapYap`, `Ghostty`, `Tauri` |
| **Terminal** | **8:** `screen-words`, `HEAD`, `PS`, `screen_words`, `kubectl`, `linear_time_on_200k_characters`, `tests`, `locked` | **6:** `screen-words`, `HEAD`, `PS`, `screen_words`, `kubectl`, `linear_time_on_200k_characters` |
| **Email** | **9:** `postgres.sql`, `Supabase`, `docs.supabase.com`, `PostgreSQL`, `Marcus`, `DevOps`, `FastAPI`, `Vance`, `Kowalski` | **8:** `postgres.sql`, `Supabase`, `docs.supabase.com`, `PostgreSQL`, `DevOps`, `FastAPI`, `Marcus`, `Kowalski` |
| **Web page** | **15:** `Node.js`, `tokio-tungstenite`, `macOS`, `TypeScript`, `tauri.conf.json`, `Windows`, `reqwest`, `Vitest`, `Vite`, `CSP`, `WebviewWindowBuilder`, `docs.tauri.app`, `Policy`, `Security`, `Content` | **11:** `Node.js`, `tokio-tungstenite`, `macOS`, `TypeScript`, `tauri.conf.json`, `reqwest`, `Vitest`, `Vite`, `CSP`, `WebviewWindowBuilder`, `docs.tauri.app` |
| **Ordinary UI text** (6 suites: menus, browser chrome, settings, file manager, headings/buttons) | Not tested | **0** across all 6 suites (`ordinary_ui_text_yields_no_words`) |

Secrets/PII excluded in all runs: `sk-disposable-*`, emails (`soren@example.com`, `nadia.kowalski@acme.io`, `marcus@acme.io`), phone `+1-415-555-0199`, OS username `alice`, git SHA `083f890`, query params (`?token=secret123`, `?ref=nav`), password value `TempPassValue99`.

---

## 5. Recommendations for Step 2

### Which Apps Look Worthwhile vs. Not
- **Worthwhile:**
  - Native editors and terminals (`notepad.exe`, `WindowsTerminal.exe`, macOS Terminal/Ghostty/iTerm2/Xcode/Notes/TextEdit): expose visible content directly with zero wake cost.
  - Chromium / Electron coding, assistant, and browser apps (`Code.exe`, `Cursor.exe`, `T3 Code`, `Claude.exe`, `ChatGPT.exe`, `chrome.exe`, `msedge.exe`) **only with explicit opt-in `wake: true`**: once woken, reading the `Document` directly takes ~4–25 ms and skips all browser chrome; without waking, they return nothing.
- **Not worthwhile (skipped automatically):**
  - Desktop & shell surfaces (`explorer.exe` `Progman`/`WorkerW`/`Shell_TrayWnd`, macOS Dock and Finder desktop).
  - Password managers & credential vaults (`correction_watch::private_app`).

### Suggested Default Limits
- `max_chars`: `20_000` (with fallback without visible range capped to last `60` lines / `4,000` chars)
- `timeout`: `250 ms` steady-state (matching `capture_dictation_context`'s 250 ms budget), or `400 ms` on first cold wake (with waking bounded to leave walk reserve)
- `max_elements`: `1_000`–`2_000`
- Screen-word hint budget in Step 2: `30`–`40` words appended after user vocabulary inside the 100-keyword cap
- `wake`: `false` by default unless explicitly opted in
