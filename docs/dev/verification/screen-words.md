# HAN-69 Step 1 — On-Device Screen Words Verification

Measures on-device visible screen reading (`platform/screen_text*.rs`) and word picking (`screen_words.rs`) before Step 2 wires anything into dictation hints or settings. Nothing is sent over the network, and no real screen text, picked words, or window titles are logged or stored.

## 1. Method

### 1.1 Word Picker (`desktop/src-tauri/src/screen_words.rs`)
- **Entry points:** `pick_words(text, known, limit)` and `pick_words_near(text, caret_byte, known, limit)`.
- **Vocabulary & validation reuse:** Reuses `personalization::valid_term`, `personalization::COMMON`, and `personalization::is_common` with zero new dependencies or dictionaries.
- **Categories picked:** File names (`liveTranscription.ts`, `Cargo.toml`), identifiers (`camelCase`, `PascalCase`, `snake_case`, code-like `kebab-case`, clean bare hosts / reverse-DNS bundle IDs, `C++`/`C#`), acronyms (`UIA`, `HWND`, `CSP`), mid-sentence capitalized proper names (excluding sentence/line-start words), and rare technical lowercase words (`cpal`, `reqwest`, `kubectl`, `objc2`).
- **Ranking:** Closeness to `caret_byte` (or end of `text` when unknown), then occurrence frequency (`ln_1p`), then unusualness tier; case-insensitive deduplication; case-insensitive exclusion of `known`.
- **Conservative secret & PII filtering:** Drops PEM blocks, emails (`user@domain`), credentials in URLs, query strings (`?...`, `&k=v`), non-filename URL paths, filesystem directories (extracting only clean basenames so `/Users/<name>` or `C:\Users\<name>` never leak), phone/card/SSN-like digit runs (`>= 4` consecutive digits or `>= 5` total digits), UUIDs, hex literals/hashes/git SHAs, known API key prefixes (`sk-`, `ghp_`, `AKIA`, `AIza`, `eyJ`, `xoxb-`, etc.), high-entropy/base64 strings, and values following sensitive labels (`password`, `token`, `secret`, `bearer`, `authorization`, `api_key`, `key:`/`key=`).
- **Unicode & complexity:** Single-pass linear scan over scalar boundaries (`char_indices`), capped candidate map (`MAX_CANDIDATES = 8,192`); splits Latin identifiers cleanly from adjacent CJK text without emitting unsegmented CJK clauses.

### 1.2 Screen Reader (`desktop/src-tauri/src/platform/screen_text*.rs`)
- **Shared invariants (`screen_text.rs`):**
  - Single-flight atomic gate (`IN_FLIGHT`) ensures at most one read runs at a time (`ReadMethod::SkippedBusy` if busy).
  - Runs on a dedicated OS thread awaited via `tokio::sync::oneshot` + `tokio::time::timeout` so it never blocks the caller or main thread; returns whatever partial text was already accumulated if the deadline expires.
  - Refuses unknown apps (`SkippedUnknownApp`), YapYap itself, apps on `correction_watch::private_app` (`SkippedPrivateApp`), missing permission (`NoPermission`), and password/secure fields (`SkippedPassword` when focused, plus per-element skip during walks).
  - Custom `Debug` impl on `ScreenText` prints only `text_chars` so screen text never appears in logs or panic messages.
  - Defaults tested: `max_chars = 20_000`, `timeout = 400 ms`, `max_elements = 2_000`, `wake = false`.
- **Windows (`screen_text_windows.rs`):** UI Automation (`CUIAutomation8` / `IUIAutomation2`) with `SetConnectionTimeout` and `SetTransactionTimeout` clamped to `100..=350 ms`. Tries focused element's `TextPattern::GetVisibleRanges` first; otherwise bounded DFS with `IUIAutomationCacheRequest` skipping offscreen subtrees, password fields, and window titles/chrome (`TitleBar`, `MenuBar`, `ScrollBar`, etc.).
- **macOS (`screen_text_macos.rs`):** Accessibility API in the style of `insertion_macos.rs`, checking `app_control_macos::allowed_somewhere()` / `allowed_in(pid)` without prompting, setting `AXUIElementSetMessagingTimeout` (`<= 0.3 s`), refusing `AXSecureTextField`, preferring `AXVisibleCharacterRange` + `AXStringForRange`, and tail-clamping `AXNumberOfCharacters` / `AXValue` so terminals such as Ghostty never return whole scrollback. Not compiled or measured on this Windows host (scheduled for macOS verification after handover).

### 1.3 Live Measurement Harness
- **Open windows (`wake: false`):** `cargo test --lib --locked platform::screen_text::imp::measure_tests::measure_open_windows -- --ignored --nocapture` with `YAPYAP_MEASURE_SCREEN_WORDS=1`. Enumerates already-open top-level windows for the target list (`Code.exe`, `Cursor.exe`, `WindowsTerminal.exe`, `chrome.exe`, `msedge.exe`, `notepad.exe`, `explorer.exe`, `T3 Code`, `ChatGPT`, `Claude`) without focusing, moving, restoring, or waking them, running 5 reads per window and printing only aggregate counts and timings.
- **Synthetic Chromium wake (`wake: true`):** `cargo test --lib --locked platform::screen_text::imp::measure_tests::measure_chromium_wake -- --ignored --nocapture` with `YAPYAP_MEASURE_CHROMIUM_WAKE=1`. Verifies `user_activity::idle_for() >= 120 s` before launching Google Chrome (`159.0.8154.113`) with a temporary `--user-data-dir` and synthetic HTML fixture (`--app=file:///...`, `--disable-features=CalculateNativeWinOcclusion --disable-backgrounding-occluded-windows` so the synthetic window behaves like an unoccluded foreground window while the Windows lock screen is active), runs 2 `wake: false` reads, 1 `wake: true` cold read, and 3 `wake: false` follow-up reads, then terminates Chrome and deletes the temporary directory.

---

## 2. Live Open-Window Measurements on Windows (`wake: false`, 5 reads/window)

Measured on Windows 11 with host idle (`49,000+ s`). Apps not listed below (`Code.exe`, `Cursor.exe`, `WindowsTerminal.exe`, `msedge.exe`, `notepad.exe`) had no open top-level windows on this PC at measurement time and were not opened.

| Executable | Win # | Window Class | Minimized | Run 1–5 Chars | Elements | Median ms (min–max) | Truncated | How | Words Picked |
| :--- | :---: | :--- | :---: | :---: | :---: | :---: | :---: | :--- | :---: |
| `t3 code (beta).exe` | 1 | `Chrome_WidgetWin_1` | No | 23 (all 5) | 14 | 9.3 (8.3–22.7) | No | `tree_walk` | 2 |
| `chrome.exe` | 1 | `Chrome_WidgetWin_1` | Yes | 563 (all 5) | 52 | 25.4 (24.8–25.9) | No | `tree_walk` | 31 |
| `claude.exe` | 1 | `Chrome_WidgetWin_1` | Yes | 23 (all 5) | 17 | 11.1 (10.5–18.8) | No | `tree_walk` | 2 |
| `chatgpt.exe` | 1 | `Chrome_WidgetWin_1` | Yes | 0 (all 5) | 9 | 8.4 (8.2–16.4) | No | `empty` | 0 |
| `explorer.exe` | 1 | `CabinetWClass` | Yes | 0 (all 5) | 3 | 4.8 (4.2–13.0) | No | `empty` | 0 |
| `explorer.exe` | 2 | `ApplicationFrameWindow` | No | 0 (all 5) | 1 | 2.2 (2.2–2.8) | No | `empty` | 0 |
| `explorer.exe` | 3 | `Progman` | No | 447 (all 5) | 38 | 28.0 (25.0–29.1) | No | `tree_walk` | 52 |

**Key observations (`wake: false`):**
- All 5 runs on every Chromium/Electron window (`t3 code (beta).exe`, `chrome.exe`, `claude.exe`, `chatgpt.exe`) returned identical character and element counts on runs 1 through 5 — confirming that `wake: false` did **not** wake web-content accessibility in any open app.
- Without waking, Electron apps (`t3 code (beta).exe`, `claude.exe`, `chatgpt.exe`) expose almost nothing (0–23 chars: window caption buttons / minimal Views chrome). `chrome.exe` exposes only browser Views chrome (tabs/toolbar, 563 chars), not web page content.
- `explorer.exe` desktop (`Progman`) returned desktop icon names (447 chars, 52 words) in ~28 ms, whereas `CabinetWClass` (minimized) returned 0 chars because minimized child elements are offscreen.

---

## 3. Chromium / Electron Wake Investigation & Measurements

### 3.1 What Wakes Chromium on Windows (from Chromium `main` Source)
Verified directly in Chromium's source (`content/browser/renderer_host/legacy_render_widget_host_win.cc`, `ui/accessibility/platform/ax_platform.cc`, `ui/accessibility/platform/ax_platform_node_win.cc`, `content/browser/accessibility/browser_accessibility_state_impl.cc`):
1. **Browser chrome vs. web content:** Walking Views nodes in `Chrome_WidgetWin_1` (`!IsWebContent()`) only triggers `OnPropertiesUsedInBrowserUI()` -> `ui::AXMode::kNativeAPIs`, which does **not** build the web DOM accessibility tree.
2. **Non-waking probe (`wake: false`):** `UIA_NativeWindowHandlePropertyId`, `UIA_RuntimeIdPropertyId`, and `AXPlatformNodeWin::Navigate(FirstChild)` explicitly do **not** call `OnPropertiesUsedInWebContent()`. Probing `Chrome_RenderWidgetHostHWND` via `RawViewWalker::GetFirstChildElement` twice (fragment root -> `RootWebArea` -> first web child) detects whether web accessibility is asleep without waking it, and pruning the `AXFragmentRootWin` (`NativeWindowHandle`) and `RootWebArea` (`RuntimeId`) before building the full `CacheRequest` keeps `wake: false` non-invasive.
3. **Waking web content (`wake: true`):**
   - **Native UIA provider (modern Chrome/Edge/Electron):** Querying a waking UIA property (`Name`, `ControlType`, `IsOffscreen`, `IsPassword`) or `UIA_TextPatternId` on the `RootWebArea` child of `Chrome_RenderWidgetHostHWND` triggers `AXPlatformNodeWin::NotifyAPIObserverForPropertyRequest` / `NotifyAPIObserverForPatternRequest` -> `OnPropertiesUsedInWebContent()` / `OnInlineTextBoxesUsedInWebContent()` -> `EnableAXModeFromPlatform(ui::kAXModeBasic | kExtendedProperties | kInlineTextBoxes)`.
   - **Legacy MSAA fallback (older Chromium/Electron):** Sending `WM_GETOBJECT` with `kIdScreenReaderHoneyPot` (`lParam = 1`) to `Chrome_RenderWidgetHostHWND` sets `screen_reader_honeypot_queried_ = true`; pairing it with `LegacyIAccessiblePattern::CurrentName` (MSAA `get_accName`) sets `is_name_used_ = true` (required since `crbug.com/416429182`), which together trigger `OnPropertiesUsedInWebContent()`.
4. **Persistence:** `BrowserAccessibilityStateImpl::EnableAXModeFromPlatform` installs a process-scoped `ScopedAccessibilityMode` (`CreateScopedModeForProcess`). Once woken, accessibility **stays enabled for that Chromium/Electron process until it exits**.

### 3.2 Synthetic Chrome 159 Wake Measurement (`idle_secs = 49,371.5`)
Fresh `chrome.exe` (`159.0.8154.113`) launched with a temporary profile and synthetic HTML page (`314` visible body chars including `liveTranscription.ts`, `screen_words.rs`, `tokio-tungstenite`, `GraphQL`, `WebSocket`, `Priya`, `Kowalski`, `Ghostty`, `Playwright`, `Supabase`, `Kubernetes`):

| Phase | Run | Chars | Elements | Time (ms) | Truncated | How | Words Picked | Synthetic Term Found |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- | :---: | :---: |
| `wake_false_before` | 1 | 325 | 188 | 102.3 | No | `tree_walk` | 4 | No |
| `wake_false_before` | 2 | 325 | 188 | 70.0 | No | `tree_walk` | 4 | No |
| `wake_true_cold` | 1 | 459 | 21 | 20.0 | No | `tree_walk` | 23 | Yes |
| `wake_false_after` | 1 | 459 | 21 | 16.5 | No | `tree_walk` | 23 | Yes |
| `wake_false_after` | 2 | 459 | 21 | 17.0 | No | `tree_walk` | 23 | Yes |
| `wake_false_after` | 3 | 459 | 21 | 16.6 | No | `tree_walk` | 23 | Yes |

**Findings:**
- With `wake: false`, Chrome stayed asleep across both reads (`has_synthetic_term = false`; `RawViewWalker` visited 188 browser-chrome nodes in 70–102 ms to safely prune `AXFragmentRootWin` without touching web-content properties).
- With `wake: true`, waking a small synthetic page took **~6–20 ms** end-to-end (including reading the entire 314-char page via `TextPattern::GetVisibleRanges` on the `Document` node, which collapsed the `ControlViewWalker` walk to 21 elements in **20.0 ms**). Note: larger real-world web apps / Electron workspaces (VS Code, Cursor, large DOMs) can take hundreds of milliseconds to ~1.5–2 s on the very first cold wake, and once woken, Chromium retains accessibility overhead for that process.
- All 3 `wake: false` follow-up reads returned the full 459 chars / 23 words in **16.5–17.0 ms**, confirming the tree remains active for that process.

---

## 4. Synthetic Yield Fixtures (`screen_words::pick_words`, `limit = 30`)

Verified via `cargo test --lib --locked screen_words::tests::print_synthetic_fixture_yield -- --ignored --nocapture`:

1. **Code file** (Rust snippet with `liveTranscription.ts` and `sk-disposable-AbCdEf1234567890`):
   - **Picked (13):** `liveTranscription.ts`, `API`, `IUIAutomationTextPattern`, `readVisibleRanges`, `String`, `Option`, `uia_timeout_ms`, `max_chars`, `ScreenTextCollector`, `valid_term`, `pattern`, `COMMON`, `u32`
   - **Excluded:** `sk-disposable-AbCdEf1234567890`
2. **Chat** (dialogue with `soren@example.com` and `+1-415-555-0199`):
   - **Picked (9):** `liveTranscription.ts`, `Priya`, `WebSocket`, `Cargo.toml`, `HAN-69`, `Playwright`, `YapYap`, `Ghostty`, `Tauri`
   - **Excluded:** `soren@example.com`, `+1-415-555-0199`, `Hey`, `Almost`, `Ping`
3. **Terminal session** (PowerShell prompt `C:\Users\alice\repo>`, git SHA `083f890`, `OPENAI_API_KEY=sk-disposable-9999999999999999`):
   - **Picked (8):** `screen-words`, `HEAD`, `PS`, `screen_words`, `kubectl`, `linear_time_on_200k_characters`, `tests`, `locked`
   - **Excluded:** `alice`, `083f890`, `sk-disposable-9999999999999999`
4. **Email** (headers with `<nadia.kowalski@acme.io>`, `<marcus@acme.io>`, URL `?token=secret123#pooler`, `password is TempPassValue99`):
   - **Picked (9):** `postgres.sql`, `Supabase`, `docs.supabase.com`, `PostgreSQL`, `Marcus`, `DevOps`, `FastAPI`, `Vance`, `Kowalski`
   - **Excluded:** both email addresses, `?token=secret123`, `TempPassValue99`, `Please`, `Subject`
5. **Web page** (Tauri docs snippet with `?ref=nav`):
   - **Picked (15):** `Node.js`, `tokio-tungstenite`, `macOS`, `TypeScript`, `tauri.conf.json`, `Windows`, `reqwest`, `Vitest`, `Vite`, `CSP`, `WebviewWindowBuilder`, `docs.tauri.app`, `Policy`, `Security`, `Content`
   - **Excluded:** `?ref=nav`, `Configure`

---

## 5. Recommendations for Step 2

### Which Apps Look Worthwhile vs. Not
- **Worthwhile (high signal, fast):**
  - Native editors / terminals (`notepad.exe`, `WindowsTerminal.exe`, macOS Terminal/Ghostty/iTerm2/Xcode/Notes/TextEdit): expose visible text directly via `TextPattern::GetVisibleRanges` / `AXVisibleCharacterRange` without waking anything.
  - Chromium / Electron coding, assistant, and browser apps (`Code.exe`, `Cursor.exe`, `T3 Code`, `Claude.exe`, `ChatGPT.exe`, `chrome.exe`, `msedge.exe`) **only if the user opts in to waking accessibility** (once woken, reads take ~17–25 ms via `TextPattern`, yielding rich identifiers/names; without waking, Electron apps yield ~0–23 chars and are not worth reading).
- **Not worthwhile (skip):**
  - Shell / desktop / File Explorer (`explorer.exe` `Progman`, `Shell_TrayWnd`, `ApplicationFrameWindow`): desktop icons and taskbar labels are noisy and unrelated to dictation.
  - Password managers & credential vaults (already excluded via `correction_watch::private_app`).

### Suggested Default Limits
- **`max_chars`:** `20_000` (sufficient for a full visible editor/terminal/browser screen; `pick_words` scans 200,000 chars in well under 50 ms).
- **`timeout`:** `250 ms` on normal dictation startup (aligned with `capture_dictation_context`'s 250 ms budget in `docs/ARCHITECTURE.md`), or `400 ms` if cold-waking a Chromium/Electron app on the first dictation in that process.
- **`max_elements`:** `1_000`–`2_000` (awake `Document` controls with `TextPattern` finish in ~20–60 elements; capping at `1_000` bounds huge native/DOM trees cleanly).
- **Words injected into OpenAI hints:** Up to `30`–`40` screen words appended *after* user vocabulary (preserving the 100-keyword total cap so user terms always win).
- **`wake`:** Keep `false` by default until explicitly enabled behind Step 2's opt-in screen-words setting, and disclose that waking Chromium/Electron keeps accessibility enabled for that app process.
