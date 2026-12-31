# YapYap — Agent Playbook

- **Domain:** `desktop-app`, `tauri-2`, `rust`, `typescript-react`, `cross-platform-windows-macos`
- **Backlog:** `linear (YapYap)` *(offline/public fallback: `docs/dev/TASKS.md`)*
- **Living Architecture Map:** [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
- **Decision Log:** [`docs/dev/DECISIONS.md`](docs/dev/DECISIONS.md)

## Setup & Inner-Loop Checks

All desktop source lives in [`desktop/`](desktop/). Node `>=22.12 <26` (see `desktop/.nvmrc`) and stable Rust are required.

From `desktop/`:
```sh
npm ci                     # install locked dependencies
npm test                   # frontend & platform logic tests (Windows condition + bundle checks)
npm run test:macos         # frontend & platform logic tests (macOS condition)
npm run build              # TypeScript check (tsc) + Vite production bundle
npm run test:ui            # Playwright rendered UI tests under packaged CSP
```

From `desktop/src-tauri/`:
```sh
cargo fmt --check
cargo test --lib --locked
```

Regular tests use deterministic fixtures/fakes and never call OpenAI. Real-API tests are `#[ignore]` and opt-in only.

## Outer-Loop & Safe Local App Verification (`YapYap Dev`)

Never overwrite, quit, or disturb the user's installed **YapYap** app or saved credentials during automated testing:
- **Windows:** `npm --prefix desktop run build:dev` builds **YapYap Dev** (orange icon, separate app ID, credential store, settings, and `Ctrl+Alt+F` default shortcut).
- **macOS:** `npm --prefix desktop run install:macos` builds and installs `/Applications/YapYap Dev.app` (`Option+F` default shortcut, `--no-launch` to install without opening).
- **Idle safety:** Before running any check that opens real OS windows, simulates global hotkeys, or writes to the system clipboard, confirm the host machine has been idle for at least 120 seconds.

## Non-Negotiable Ground Rules

1. **Zero sensitive logging:** Never log, display, or echo the OpenAI API key, raw audio, or dictated text—including provider error bodies (map failures to fixed error codes).
2. **Memory-only audio:** Never persist recordings or transcripts to disk. The sole exception is an explicit user-requested WAV download to Downloads (`download_recording`).
3. **Key isolation & strict CSP:** Newly entered keys travel from the settings UI to Rust via `save_api_key`, and only native Rust reads stored keys from Windows Credential Manager / macOS Keychain—never add a command that returns a stored key to any webview, and never loosen the packaged Content Security Policy (webviews make zero network requests).
4. **Never commit keys or certificates:** Not even expired ones. Use obviously fake placeholders such as `sk-disposable-…` in fixtures.
5. **Source-of-truth order:** `original audio` › `canonical transcript` (`gpt-transcribe`) › `single-step realtime` (`gpt-realtime-2.1-mini` in released builds, or `gpt-realtime-2.1` when chosen in YapYap Dev's Dev tab) › `cleaned transcript` (`gpt-6-luna`) › `live preview` (`gpt-live-transcribe`). Provisional live preview deltas are never auto-inserted; only a cleanly completed realtime response (`gpt-realtime-2.1-mini`, or `gpt-realtime-2.1` in YapYap Dev), a cleanly completed live turn (`live.finish`), or canonical WAV transcription is eligible for insertion.
6. **Compile-time platform separation:** OS differences belong in `desktop/src/platform/` (`#platform`) and per-OS modules under `desktop/src-tauri/src/`, never behind ad-hoc runtime OS checks in shared logic.

## Orchestration & Visibility Rules

- **Root checkout stays clean:** When coordinating multi-agent work, keep the root checkout on `main` and run edits inside isolated Git worktrees.
- **Contract-first IPC:** `desktop/src/native.ts` and `desktop/src-tauri/src/lib.rs` command and event names are checked by `scripts/native-contract.test.mjs`. Land shared IPC contract changes before fanning out parallel frontend and native branches.
- **Keep `docs/ARCHITECTURE.md` current:** Every PR that alters user-visible behavior, default settings/shortcuts, OpenAI models, IPC commands, or module responsibilities **must update [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)** (and [`CHANGELOG.md`](CHANGELOG.md) under **Unreleased** if user-facing; [`docs/dev/DECISIONS.md`](docs/dev/DECISIONS.md) for non-obvious trade-offs) in the same diff.
