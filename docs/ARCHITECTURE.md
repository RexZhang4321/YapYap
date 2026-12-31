# YapYap — Architecture & Current Defaults

Living one-page map of how YapYap works right now. **Update this file in the same PR whenever behavior, defaults, models, IPC commands, or module responsibilities change.** Historical rationale lives in [`docs/dev/DECISIONS.md`](dev/DECISIONS.md).

---

## 1. High-Level Topology

YapYap is a local-first, bring-your-own-key **Tauri 2** dictation app for **Windows 11** and **macOS** (Apple Silicon & Intel). Audio and transcripts travel directly between native Rust and OpenAI; there is no YapYap backend.

```text
Main Webview (index.html — stays alive while hidden in tray)
  React 19 UI (desktop/src/ui/*)
      │ subscribes via useApp
      ▼
  Plain-TS State & Session Orchestration
  App (src/app.ts) ──► Dictations (src/dictations.ts) ──► Dictation (src/dictation.ts)
                                                            ├─ Recorder (src/recorder.ts)
                                                            └─ LiveTranscription (src/liveTranscription.ts)
      │ Tauri IPC (src/native.ts — 44 commands; names/events checked by native-contract.test.mjs)
      ▼
Rust Native Core (desktop/src-tauri/src/)
  lib.rs · audio_capture · pcm_buffer · streaming · transcription · cleanup
  personalization (+ personalization/coding_terms) · screen_words · credentials · openai
  platform/{insertion_*,screen_text*} · correction_watch · overlay · system · updater
      │                                              │
      ▼                                              ▼
OS Hardware / Security / Accessibility        Overlay Webview (overlay.html)
  Win11: WASAPI (cpal), Cred Manager,           Plain-DOM TS (overlay.ts, pill.ts)
         Win32 hotkey thread, UI Automation     Click-through, non-activating window;
  macOS: AVAudioEngine, Keychain, NSPanel,      calls overlay_snapshot on startup, then
         Carbon hotkeys, Accessibility/CGEvent  renders snapshots & voice levels from Rust events
```

**Core architectural split:**
- **TypeScript (`desktop/src/`)** owns session orchestration: dictation lifecycle, overlapping post-capture processing sessions, serialized microphone handover (`Recorder`), ordered paste queueing, live-vs-WAV resolution, regex pre-checks for cleanup, in-memory WAV `Blob` retention for retry/download, and UI/notice state.
- **Rust (`desktop/src-tauri/src/`)** owns stored secrets, microphone hardware capture, native PCM buffering/WAV encoding, all OpenAI HTTPS/WebSocket networking, global hotkeys, OS accessibility inspection, clipboard save/paste/restore, and auto-updates.

---

## 2. Lifecycle of One Dictation

1. **Press, Concurrency & Target Capture:** Global hotkey press triggers `Dictations.press()`, creating a `Dictation` session and asking Rust to snapshot the focused text destination. Post-release processing or kept sessions never block a new press, while `Recorder` serializes physical microphone takes so a new capture starts as soon as the prior take releases the device. In `"hold"` mode only, presses shorter than **350 ms** count as a tap (pastes an actionable on-screen notice or explains holding). `Esc` stays registered during capture, for up to **3 s** afterward while processing remains cancellable, and for up to **3 s** after **Try again** starts (stopping the retry while keeping its recordings; an active dictation always takes priority). If a processing dictation or a running retry (measured from the start of the retry across all its recordings) has waited **12 s** (`STALLED_MS`), the main window offers **Stop waiting**, which stops only what has waited at least **12 s**—leaving any newer dictation or retry running—and keeps the stopped recording(s).
2. **Native Capture & In-Memory Audio Transfer:** Rust opens the microphone on press (`audio_capture.rs`), records mono Float32 samples into `pcm_buffer.rs` (capped at the 25 MB WAV limit), and emits level/lifecycle events. `Recorder` pulls 24 kHz PCM16 slices (`take_native_live_audio`) and, on stop, the encoded WAV (`native_capture_wav`) across binary IPC into an in-memory main-webview `Blob` (retained only while needed for upload, retry, or user WAV export), then calls `clear_native_capture` to wipe and free Rust's buffer. Neither side writes audio to disk.
3. **Live Streaming (`showWords || check !== "always"`):** Right after microphone capture starts (with no wait before recording), `Dictation` calls `capture_dictation_context` once (bounded to **250 ms**, falling back to `"general"` if slower) and shares that single settled profile across every stage of the dictation. `capture_dictation_context` also updates Rust's last-seen profile for prewarming. Whenever live words are shown or `check` may rely on the live transcript, `LiveTranscription` waits for that profile promise (buffering incoming PCM16 slices meanwhile, and skipping `start_live_stream` if cancelled or failed before it settles) and passes `profile`, `engine` and the dictation's `sessionId` to `start_live_stream` (up to `MAX_STREAMS = 8`, allowing two concurrent streams per dictation in dev builds). Rust keeps an independent pre-warmed, configured socket slot per wanted engine kind (`prewarm_live_stream`, with per-slot generation, slot ownership held until back-off is recorded, back-off on retryable/unexpected disconnects cleared only after staying up 60 s or a stream becoming ready for that kind, and permanent-failure stop until key change, re-enabling, or a stream becoming ready), and `start_live_stream` synchronously snapshots its hints and app style from `stream_context_for_profile(&profile)` before spawning its worker so `stream()` never reads global profile state; when reusing a pre-warmed live-words socket from a different profile, it explicitly clears removed `prompt` (`""`) or `keywords` (`[]`) fields in `session.update`. When `app_context` is on, live and WAV requests include a one-line prompt for the app profile (`assistant`, `code`, `terminal`, `chat`, `email`, `docs`; unknown apps use `general` with no prompt). Keywords are capped at `MAX_KEYWORDS` (100), ordered user vocabulary → on-screen words → in `code`, `terminal` and `assistant` profiles a built-in list of 64 programming terms (`personalization/coding_terms.rs`), deduplicated case-insensitively so user spelling wins. App names, window titles and the surrounding screen text are never sent. Provisional deltas appear in the overlay when `showWords` is on.
   - **Words on your screen (`screenWords`, default on, independent of `appContext`):** once the microphone has really started (a refused one means no read), `Dictation` calls `read_screen_words(sessionId)` without waiting. Rust reads the front window's content (`platform/screen_text*.rs`: 20,000 characters, one reader at a time; the worker stops walking at 400 ms, checks that the same window is still in front, then hands over what it has; the caller gives up after about 600 ms). It skips YapYap builds, private apps, desktop/shell, password fields, window titles and chrome, and wakes a Chromium/Electron app once per process. Only visible text is taken: an element whose visible range is empty or blank gives nothing, and only one without visible ranges at all has its whole text read, up to 4,000 UTF-16 units. On the Mac, YapYap and private apps are rejected before any question about their windows, Finder is read only when it has a focused window (its desktop otherwise has focus), what a scroll area or web page has scrolled out is skipped (inside a page also 1 px slivers and whatever lies outside an enclosing element; a bare scrolling `div` in Safari has no element, so its hidden lines are still read), a window that holds a web page gives only the page's text, and the focused element is read only if it is in the window that was checked. Labels whose length the system doesn't report (Windows names, some Mac labels) are copied whole and then cut: there is no call for part of one, and skipping them would blind the reader on web pages. On the Mac it needs Accessibility already granted and never prompts. `screen_words.rs` picks up to **40** unusual single words and leaves out what looks like a secret or personal data (best effort). A line that names a password, key, token, code or PIN gives nothing, nor does the next line with letters or digits (the next twelve when the line is only a label: up to four words and no value after `:` or `=`); in a table such a line hides the whole table; grouped keys, PEM blocks and recovery phrases are removed wherever they stand, and single words shaped like keys or hashes are dropped. Each line is judged by itself: English prose (two different very common words that other languages rarely use, or one in a line of up to six words) gives names and rare words; Chinese, Japanese and Korean lines give capitalised Latin words; code lines add rare lowercase words; any other line gives only identifiers, file names, acronyms, ticket ids, hosts and the name after a greeting; an all-capitals word of letters needs 2 to 6 of them and a word not in capitals on its line. The words are held in memory per `sessionId` (up to 64) until `forget_screen_words` (dictation over, retry succeeded, or discarded); YapYap Dev also keeps the last list for its Dev tab. A reader whose provider hangs forever leaves at most that one stuck worker, and later dictations go without screen words.
   - **How they reach a live stream (`streaming.rs`):** the first configuration never contains screen words. They follow as one optional `session.update` with its own `event_id`, and a refusal of that event is ignored. The update is never buffered on its own: it is sent directly in front of an audio frame, after checking right then that the switch is still on. `gpt-live-transcribe` discards audio received before an update, so there it goes only in front of the first audio, and the first audio is held for at most **350 ms** from when it was queued while the read is still running (not from the stream's start, because a microphone may take longer than that to open and the read starts only then); after the first audio is out, the update is never sent. Time spent waiting for the connection counts towards the hold, and words that are already there go first even then. Realtime models never hold audio and take it in front of any audio frame until release. Turning `screenWords` off raises a generation that stops queued and running reads, waking, storing and sending, and clears held words.
   - **Full recordings:** `transcribe_recording` (including **Try again**) passes `x-dictation-profile` and `x-dictation-session`, so a retry reuses the same words unless the switch was turned off. The words are looked up after the API key has been read, right before the request is built and sent.
4. **Release & Transcript Resolution (`Dictation.understand`):**
   - **Released app (`engine === "today"`, or `tidy: false`):** If `check === "always"`, any active live preview stream is cancelled on release; silent/empty recordings return `{ kind: "nothing" }` without uploading, and audible recordings upload their WAV to `gpt-transcribe`. Otherwise, `live.finish` waits for the committed live turn with an inactivity timeout that resets on incoming non-empty events (**2.5 s** under `needed`, **8 s** under `never`). If completed non-empty words arrive, they move straight to polish/paste without waiting for WAV extraction. On live failure/timeout or empty live text: silent recordings return `{ kind: "nothing" }` without uploading; under `needed`, API-key errors (`isKeyProblem`) surface trouble immediately rather than retrying via WAV, while other live failures fall back to `gpt-transcribe`; under `never`, errors retain the recording in memory (an explicit user retry via `again(recording)`, or saving/unlocking a valid API key, retries retained recordings via `gpt-transcribe`).
   - **YapYap Dev realtime choice (`engine: "realtime-mini" | "realtime"` with `tidy: true`):** A second `LiveTranscription` streams the same 24 kHz PCM16 slices to `/v1/realtime?model=…` (`output_modalities: ["text"]`, `turn_detection: null`, `reasoning.effort: "minimal"`, tested verbatim dictation instructions + app style + `Likely terms` + `[no speech]` silence marker); `gpt-live-transcribe` runs alongside only when `showWords` is on. Silent recordings (`peak < AUDIBLE`) cancel both streams without requesting a response and return `{ kind: "nothing" }`. On audible release, both streams finish in parallel (`input_audio_buffer.commit` + `response.create` for realtime, finishing deadline extended per non-empty delta; realtime quiet timeout is **2.5 s**, or **8 s** only when live words are off and `check === "never"`). Only a `status: "completed"` reply with finalized output text (`response.output` or `response.output_text.done`, never accumulated deltas) passing size/control-character checks is accepted (`[no speech]` or present blank text becomes empty); when `showWords` is on, a non-empty realtime reply is used only if the live-words stream also heard speech (immediately if `live.text` already holds a word, otherwise after `live.finish` confirms words; if live finishes empty or fails, the realtime reply is discarded and today's route runs so audible noise without speech does not turn into invented text). On acceptance, live words are cancelled, `personalize_transcript` runs, and `gpt-6-luna` runs only if a self-correction phrase remains (`decideCleanup(text).reason === "self_correction"`). A key problem on the realtime stream surfaces immediately; if only the live-words stream reports one, it surfaces when the realtime reply also fails or is empty. Other failures, timeouts, or empty replies fall back to live words + cleanup, then WAV upload (unless `check === "never"`). **Try again** always uses the WAV upload.
5. **Conditional Cleanup (`tidy: true`):** Before cleanup gating, `personalize_transcript(text)` applies the user's own learned correction rules and vocabulary casing on-device. `autoDecision.ts` then checks the transcript with local regexes for fillers, stutters, punctuation, or capitalization issues. Only when triggered does Rust call `gpt-6-luna` (`cleanup.rs`) with the dictation's captured profile style (`cleanup_style_for_profile`, suppressed if `app_context` was turned off since; `assistant` uses ordinary prose punctuation while keeping commands, identifiers, file names, symbols, and casing intact; `code`/`terminal` omit sentence punctuation around commands/code), validating output against the original transcript before accepting it.
6. **Ordered, Best-Effort Guarded Paste (`platform/insertion_*.rs`):** Paste waits up to **4 s** for earlier dictations (preserving spoken order) and until any held shortcut keys are released. Rust re-verifies target focus and reads **1 character** before the caret (skipping password fields; **150 ms** UI Automation timeout on Windows, **0.3 s** AX messaging timeout on macOS) to prepend a space when needed. Clipboard backup and restoration are **best-effort**: inability to back up every clipboard format never blocks a paste—a successful paste reports `insertion_pasted_clipboard_lost` when initial clipboard backup signals loss, while asynchronous post-paste restoration is best-effort and never overwrites anything the user copied meanwhile. Dictated clipboard payloads carry exclusion/transient/host-only markers to stay out of clipboard history and Universal Clipboard, and Windows waits (up to a **225 ms** escape deadline) until **both** **45 ms** have elapsed since clipboard write **and** no process has opened the clipboard for **8 ms** before sending paste keys.
7. **Implicit Correction Learning (`correction_watch.rs`, `personalization.rs`):** When learning is enabled and the frontmost app is not in the private-app exclusion list, Rust watches the target field for up to 60 s (until focus moves). Only short, non-common, sound-alike word substitutions (`sounds_alike`) count: the corrected word is saved immediately as a vocabulary hint, while an automatic `"heard -> meant"` replacement rule activates only after **2 matching observations** (`RULE_MIN_COUNT = 2`).

---

## 3. Compiled Models, Defaults & App Identities (v0.3.0)

### OpenAI Models (`desktop/src-tauri/src/models.rs`)

| Stage | Constant | Model ID | Transport & Key Options |
| :--- | :--- | :--- | :--- |
| Live words while speaking | `LIVE_STT` | `gpt-live-transcribe` | `wss://api.openai.com/v1/realtime?intent=transcription`, 24 kHz PCM16, `delay: "low"` |
| Full-recording transcription | `FINAL_STT` | `gpt-transcribe` | Multipart HTTPS `/v1/audio/transcriptions` from in-memory WAV |
| Transcript tidy-up | `CLEANUP` | `gpt-6-luna` | HTTPS `/v1/responses`, `service_tier: "fast"`, `reasoning.effort: "none"` |
| Single-step realtime (Dev build only) | `REALTIME_MINI` / `REALTIME` | `gpt-realtime-2.1-mini` / `gpt-realtime-2.1` | `wss://api.openai.com/v1/realtime?model=…`, 24 kHz PCM16, `output_modalities: ["text"]`, `turn_detection: null`, `reasoning.effort: "minimal"` |

### Default Preferences (`desktop/src/preferences.ts`)

| Setting | Default (New Users) | Notes |
| :--- | :--- | :--- |
| `shortcut` (Windows) | `Ctrl+Alt+D` | Win32 hotkey thread (`windows_shortcuts.rs`) suppresses partial-modifier repeats on release. Valid saved shortcuts are preserved on upgrade; detected v0.2 installs (`latency-ledger`) without a valid saved shortcut keep `Ctrl+Alt+F8` |
| `shortcut` (macOS) | `Option+D` | Carbon `RegisterEventHotKey` (`macos_shortcuts.rs`). Valid saved shortcuts are preserved on upgrade; detected v0.2 installs without a valid saved shortcut keep `Ctrl+Alt+F8` |
| `talk` | `"hold"` | `"hold"` (push-to-talk) or `"tap"` (toggle) |
| `showWords` | `true` | Displays live preview words in the overlay |
| `tidy` | `true` | Regex-gated cleanup via `gpt-6-luna` |
| `check` | `"needed"` | `"never"` \| `"needed"` \| `"always"` |
| `engine` | `"today"` | `"today"` \| `"realtime-mini"` \| `"realtime"` (forced to `"today"` outside `devBuild`) |
| `microphone` | `""` | Empty tracks system default device |
| `welcomed` | `false` | Set `true` once first-run steps complete |

### Production `YapYap` vs. `YapYap Dev`

| Property | Released `YapYap` | `YapYap Dev` (`dev-build` Cargo feature / `build:dev` / `install:macos`) |
| :--- | :--- | :--- |
| Display name & icon | **YapYap** (standard icon) | **YapYap Dev** (orange icon; `"Dev"` menu bar label on macOS) |
| Default shortcut | `Ctrl+Alt+D` (Win) / `Option+D` (Mac) | `Ctrl+Alt+F` (Win) / `Option+F` (Mac) |
| Storage & permissions | Production credential target, preferences, TCC identity | Separate credential target, preferences, vocabulary, single-instance lock, and TCC entry |
| Auto-updater | Enabled (signed releases) | Disabled |
| Settings › Dev tab | Absent (`engine` forced to `"today"`, `last_screen_words` returns `None`) | Present last in Settings; switches speech model (`today` / `realtime-mini` / `realtime`), shows the newest 5 pasted dictations, and shows **Words on your screen** for the last dictation (picked words, characters read, duration, or plain-English skip reason; in-memory only) |

---

## 4. Key Module Boundaries

| Path | Responsibility & Invariants |
| :--- | :--- |
| `desktop/src/app.ts`, `homeView.ts`, `overlayView.ts` | Onboarding, settings, and single-headline home/overlay state projection (plain TypeScript; no network requests or stored keys) |
| `desktop/src/dictations.ts`, `dictation.ts`, `recorder.ts`, `liveTranscription.ts`, `autoDecision.ts` | Overlapping dictation sessions, serialized mic handover, live/WAV resolution, cleanup gating, and paste ordering |
| `desktop/src/native.ts` ↔ `desktop/src-tauri/src/lib.rs` | **Contract-first IPC boundary** (44 commands; command & selected event names verified by `scripts/native-contract.test.mjs`) |
| `desktop/src/platform/*` (`#platform`) | Build-time Vite/Node platform module selection (`windows`, `macos`, `unsupported`) checked against `platform.d.ts` |
| `desktop/src/ui/*` vs. `overlay.ts` + `pill.ts` | React 19 main window vs. plain-DOM overlay pill; packaged under strict CSP (`default-src 'self'`, IPC-only `connect-src`, windows created at end of Tauri `setup`) |
| `desktop/src-tauri/src/audio_capture*`, `pcm_buffer.rs`, `recording_export.rs` | WASAPI shared-mode (`cpal`) & macOS `AVAudioEngine` capture into Rust RAM; zero disk writes except explicit user WAV download |
| `desktop/src-tauri/src/credentials*`, `openai.rs`, `streaming.rs`, `transcription.rs`, `cleanup.rs` | Credential Manager / Keychain storage (owned secret buffers wiped after read) and native TLS OpenAI requests mapped to fixed error codes |
| `desktop/src-tauri/src/personalization.rs`, `personalization/coding_terms.rs`, `screen_words.rs`, `platform/screen_text*.rs` | Local vocabulary/corrections (`personalization.json`), coarse app classification, bounded on-device visible screen reader & secret-filtering word picker (memory-only per dictation), per-dictation hint assembly, and user-vocabulary personalization |
| `desktop/src-tauri/src/platform/*`, `*_shortcuts.rs`, `overlay/*`, `system/typing_guide.rs` | Per-OS hotkeys, focus/caret reads, best-effort guarded clipboard paste, non-activating overlay window, and macOS typing-permission guide card (including macOS 27.3 `+ › Choose App…` flow) |
