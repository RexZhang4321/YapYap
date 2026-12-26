# YapYap — Open tasks

What is left to do, in build order. Tasks 0–12 (capability probes, session lifecycle, live overlay, cleanup and the failure-recovery audit) are complete; their checklists and evidence are in the [completed task list](https://github.com/RexZhang4321/YapYap/blob/a111e24/docs/archive/TASKS-completed.md).

Status markers: `[ ]` not started, `[-]` in progress, `[x]` verified complete.

## Working rules

- Keep the app runnable after every task.
- Demonstrate each task with real platform and API behavior before starting the next.
- Use deterministic fixtures and fakes for regular tests; keep real API checks opt-in.
- Preserve the source-of-truth order: original audio → canonical transcript → cleaned transcript → live transcript.
- Keep audio in memory only; release it after successful finalization or explicit discard.
- Add recovery, cancellation and privacy behavior with each capability.
- Record non-obvious choices in [DECISIONS.md](DECISIONS.md).

## Acceptance still open on shipped work

The redesign of December 25, 2026 was played through on Windows 11 and macOS 27.2 with real key presses into real windows, a pretend microphone and a local stand-in for OpenAI: first run, dictation in both modes, every way a paste or a request can fail, the clipboard, learning, Settings, closing, quitting and starting again. That covers the combined Windows flow (Task 10) and the native recording and recovery flow. It also replaces the [Windows regression checklist](verification/windows-regression-verification.md), which describes the old screens.

- [ ] **With a real microphone:** the system's permission question and its denial, unplugging the microphone while talking, playing and saving a kept recording.
- [ ] **On Windows:** sleep and resume, signing in with **Open when I sign in** on, a screen with another scale, and the clipboard history switched on.
- [ ] **On the Mac:** a second screen, a Dock that is always visible, and signing in with **Open when I sign in** on.
- [-] **On the Mac, the card for the typing permission:** on macOS 27.3.1 the steps were tried up to the file window that takes YapYap. Left are the steps after it (**Override System Protections**, the warnings, **Allow**), the card saying that YapYap can type, and the first paste without a restart. On 27.2.1 everything was tried up to the drop into the list, which needs Touch ID or a password. The drop itself needs a Mac with 27.2 or older. Reduce Motion and VoiceOver weren't tried either.

## Milestone 3 — Full P0 processing pipeline

### 13. Evaluation baseline

- [x] Add a local per-stage timing display for audio preparation, final transcription, cleanup, destination checks, insertion and total time after release.
- [ ] Create a small corpus covering short and long speech, corrections, numbers, identifiers and intended languages.
- [ ] Measure first-visible-text and release-to-insertion latency, canonical accuracy, cleanup meaning changes and total API cost.
- [ ] Set acceptance targets from the real probe results, including typical and slow-case latency.
- [ ] Save the whole-recording baseline for comparison with segmentation.

Done when: the same corpus can measure speed, accuracy, cleanup safety and cost before and after optimization.

### Capture ownership (prerequisite for 14 and 15)

- [x] Windows and macOS record through one native interface. The original PCM stays in Rust. The webview receives levels; live upload and the final WAV are sliced from that buffer.
- [ ] Confirm that path on a Windows machine with a physical microphone. This environment cannot open one. The macOS device-lifecycle test is still ignored and needs a Mac.

Voice activity detection and incremental transcription are not started. They can read the Rust buffer next; transcription itself is unchanged.

### 14. Voice activity detection and segmentation

- [ ] Add local VAD behind an isolated interface.
- [ ] Emit ordered segment IDs and boundary timestamps.
- [ ] Flush the final unfinished segment on stop.
- [ ] Keep the single-segment path as a fallback.
- [ ] Set a maximum segment duration for speech without pauses.
- [ ] Test pauses, silence, boundary word clipping, repeated words and continuous speech.

Done when: audio coverage has no gaps, any boundary overlap is explicit, and transcript checks show no lost or duplicated boundary words in the evaluation corpus.

### 15. Incremental canonical transcription

- [ ] Transcribe completed segments while recording continues.
- [ ] Accumulate canonical segments in order.
- [ ] Bound concurrency, define the backlog policy and add retry behavior.
- [ ] Test out-of-order completion and a failed middle segment without silently inserting an incomplete transcript.
- [ ] Measure whether release normally waits only for the final segment; include whole-session cleanup in total latency.
- [ ] Release in-memory segment audio only after its recovery requirements are satisfied.

Done when: the evaluation corpus meets the agreed latency and accuracy targets against the whole-recording baseline.

### 16. Privacy and lifecycle audit

- [ ] Verify audio stays in memory and is released after successful finalization or explicit discard.
- [ ] Verify dictated text, audio and credentials are absent from ordinary logs.
- [ ] Confirm no analytics or third-party dictation backend is used.
- [ ] Verify retry, cancel and recovery behavior for interrupted sessions.
- [ ] Document what is sent to the configured provider and when.

Done when: the default lifecycle matches the project's local-first privacy requirements.

### 17. Packaging and release checks

- [x] Build a Windows installer. A per-user Windows x64 NSIS package is generated; see [Task 17 verification](verification/task17-verification.md).
- [x] Document required Windows permissions. See the [Windows release guide](../../desktop/RELEASE.md).
- [ ] Test startup, restart, suspend/resume and microphone changes.
- [-] Add a Windows signing workflow before external distribution. The release script supports a local signing config and checks signatures; verification with a real certificate or signing service is pending.
- [ ] macOS trusted distribution: Developer ID signing for release, notarization and downloaded-app acceptance. Feature parity itself is complete; see the [macOS probe results](MACOS_PROBES.md).

Done when: the P0 flow is installable and manually verified on each supported platform.

## Deferred after P0

- [ ] Broader macOS OS and hardware coverage.
- [ ] Personal vocabulary and application-aware context.
- [ ] Undo, richer raw-vs-cleaned comparison UI, and polished cleanup mode.
- [ ] True inline live transcription.
- [ ] Formatting voice commands.
- [ ] Per-application profiles.
- [ ] Adaptive vocabulary.
- [ ] Offline/local model support.
- [ ] Optional local history and settings sync.
