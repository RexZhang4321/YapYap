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
      │ typed Tauri IPC (src/native.ts; enforced by native-contract.test.mjs)
      ▼
Rust Native Core (desktop/src-tauri/src/)
  lib.rs · audio_capture · pcm_buffer · streaming · transcription · cleanup
  credentials · openai · platform/insertion_* · correction_watch · overlay · updater
      │                                              │
      ▼                                              ▼
OS Hardware / Security / Accessibility        Overlay Webview (overlay.html)
  Win11: WASAPI (cpal), Cred Manager,           Plain-DOM TS (overlay.ts, pill.ts)
         Win32 hotkey thread, UI Automation     Click-through, non-activating window;
  macOS: AVAudioEngine, Keychain, NSPanel,      receives snapshots & voice levels
         Carbon hotkeys, Accessibility/CGEvent  from Rust events only (read-only IPC)
```

**Core architectural split:**
- **TypeScript (`desktop/src/`)** owns session orchestration: dictation lifecycle, non-blocking concurrent recordings, ordered paste queueing, fallback decisions between live words and WAV upload, regex pre-checks for cleanup, and UI/notice state.
- **Rust (`desktop/src-tauri/src/`)** owns everything touching secrets, microphone hardware, in-memory PCM buffers, OpenAI HTTPS/WebSocket networking, global hotkeys, OS accessibility inspection, clipboard save/paste/restore, and auto-updates.

---

## 2. Lifecycle of One Dictation

1. **Press & Target Capture:** Global hotkey press triggers `Dictations.press()`, creating an independent `Dictation` instance (a dictation never blocks the next press) and asking Rust to snapshot the focused text destination. Presses shorter than **350 ms** count as a tap (pastes an actionable on-screen notice or explains holding) rather than a recording. `Esc` is registered only during active capture and for **3 s** afterward.
2. **Native In-Memory Capture:** Rust opens the microphone on press (`audio_capture.rs`), appends mono Float32 samples into an in-memory buffer (`pcm_buffer.rs`, capped at the 25 MB WAV limit), and closes the mic immediately on release. The webview receives loudness levels only; 24 kHz PCM16 live slices and final WAV bytes stay in Rust.
3. **Live Preview (`showWords: true`):** Rust streams 24 kHz PCM16 slices over WebSocket (`streaming.rs`) to OpenAI Realtime (`intent=transcription`, `turn_detection: null`, `delay: "low"`), rendering provisional words in the overlay pill.
4. **Release & Transcript Resolution (`Dictation.understand`):** Controlled by **Double-check the full recording** (`check`):
   - `needed` *(default)*: uses completed live words directly if the live turn finished cleanly within 2.5 s; falls back to uploading the full in-memory WAV to `gpt-transcribe` (`transcription.rs`) if the live socket failed, dropped audio, timed out, or returned empty despite speech.
   - `always`: always uploads the full WAV to `gpt-transcribe`.
   - `never`: uses completed live words only; if incomplete, retains the recording in memory for manual retry without uploading.
5. **Conditional Cleanup (`tidy: true`):** `autoDecision.ts` runs local regex heuristics for fillers, stutters, punctuation, or capitalization issues. Only when needed does Rust call `gpt-6-luna` (`cleanup.rs`), validating output against the canonical text before accepting it.
6. **Ordered, Guarded Paste (`platform/insertion_*.rs`):** Paste waits up to **4 s** for earlier dictations (so rapid dictations land in spoken order) and until any currently held shortcut keys are released. Rust re-verifies target focus, reads at most **1 character** before the caret (skipping password fields, 150 ms timeout) to insert a leading space when needed, marks clipboard data transient/local-only so dictations stay out of clipboard history and Universal Clipboard, waits for Windows clipboard monitors to settle (**45 ms** + **8 ms** quiet window), dispatches paste at most once, and restores prior clipboard contents if untouched by the user.
7. **Implicit Correction Learning (`correction_watch.rs`):** For up to 60 s after paste (until focus leaves), Rust re-reads the field via Accessibility/UI Automation; small word edits are learned as `"heard -> meant"` rules in `personalization.json` (`Forget` in Settings › Vocabulary).

---

## 3. Compiled Models, Defaults & App Identities (v0.3.0)

### OpenAI Models (`desktop/src-tauri/src/models.rs`)

| Stage | Constant | Model ID | Transport & Key Options |
| :--- | :--- | :--- | :--- |
| Live words while speaking | `LIVE_STT` | `gpt-live-transcribe` | `wss://api.openai.com/v1/realtime?intent=transcription`, 24 kHz PCM16, `delay: "low"` |
| Full-recording transcription | `FINAL_STT` | `gpt-transcribe` | Multipart HTTPS `/v1/audio/transcriptions` from in-memory WAV |
| Transcript tidy-up | `CLEANUP` | `gpt-6-luna` | HTTPS `/v1/responses`, `service_tier: "fast"`, `reasoning.effort: "none"` |

### Default Preferences (`desktop/src/preferences.ts`)

| Setting | Default (New Users) | Notes |
| :--- | :--- | :--- |
| `shortcut` (Windows) | `Ctrl+Alt+D` | Dedicated Win32 hotkey thread (`windows_shortcuts.rs`) suppresses stray partial-modifier repeats on release; upgrading v0.2 users keep `Ctrl+Alt+F8` |
| `shortcut` (macOS) | `Option+D` | Carbon `RegisterEventHotKey` (`macos_shortcuts.rs`); upgrading v0.2 users keep `Ctrl+Alt+F8` |
| `talk` | `"hold"` | `"hold"` (push-to-talk) or `"tap"` (toggle) |
| `showWords` | `true` | Streams live words to the click-through overlay |
| `tidy` | `true` | Regex-gated cleanup via `gpt-6-luna` |
| `check` | `"needed"` | `"never"` \| `"needed"` \| `"always"` |
| `microphone` | `""` | Empty tracks system default device |

### Production `YapYap` vs. `YapYap Dev`

| Property | Released `YapYap` | `YapYap Dev` (`dev-build` Cargo feature / `build:dev` / `install:macos`) |
| :--- | :--- | :--- |
| Display name & icon | **YapYap** (standard icon) | **YapYap Dev** (orange icon; `"Dev"` menu bar label on macOS) |
| Default shortcut | `Ctrl+Alt+D` (Win) / `Option+D` (Mac) | `Ctrl+Alt+F` (Win) / `Option+F` (Mac) |
| Storage & permissions | Production credential target, preferences, TCC identity | Isolated credential target, preferences, vocabulary, single-instance lock, and TCC entry |
| Auto-updater | Enabled (signed releases) | Disabled |

---

## 4. Module Ownership & Contract Boundaries

| Path | Responsibility | Contract / Invariant |
| :--- | :--- | :--- |
| `desktop/src/app.ts`, `homeView.ts`, `overlayView.ts` | App state, onboarding, settings, single-headline home/overlay view projection | Plain TypeScript; holds no secrets, raw audio, or network calls |
| `desktop/src/dictations.ts`, `dictation.ts`, `autoDecision.ts` | Concurrent dictation sessions, paste ordering, fallback & cleanup gating | Never auto-inserts unfinished live words |
| `desktop/src/native.ts` ↔ `desktop/src-tauri/src/lib.rs` | Typed IPC bridge (~35 commands); overlay window restricted to read-only snapshot | **Contract-first boundary:** checked by `scripts/native-contract.test.mjs` |
| `desktop/src/platform/*` (`#platform`) | Build-time Vite/Node platform resolution (`windows`, `macos`, `unsupported`) | Checked against `platform.d.ts`; no runtime OS branching |
| `desktop/src/ui/*` vs. `overlay.ts` + `pill.ts` | React 19 main window vs. zero-React DOM overlay pill | Packaged builds run under strict CSP (`default-src 'self'`, `connect-src` IPC only; windows created at end of Tauri `setup`) |
| `desktop/src-tauri/src/audio_capture*`, `pcm_buffer.rs` | WASAPI shared-mode (`cpal`) & macOS `AVAudioEngine` capture into Rust RAM | Zero disk writes; overwritten & freed on completion/discard |
| `desktop/src-tauri/src/credentials*`, `openai.rs`, `streaming.rs`, `transcription.rs`, `cleanup.rs` | OS credential vault access and native TLS calls to OpenAI | Secret buffers wiped after read; provider errors mapped to fixed codes |
| `desktop/src-tauri/src/platform/*`, `*_shortcuts.rs`, `overlay/*` | Per-OS hotkeys, clipboard exclusion markers, focus/caret checks, macOS typing-permission guide card (including macOS 27.3 `+ › Choose App…` flow) | Clipboard always restored unless user copied meanwhile; accessibility calls run off main thread |
