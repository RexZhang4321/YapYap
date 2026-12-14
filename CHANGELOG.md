# Changelog

All notable changes to YapYap are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.0] — 2026-12-14

### Added

- Personal vocabulary in Settings, sent to OpenAI as spelling hints for both live and full transcription.
- Learning from your corrections, on by default. After a paste, YapYap rereads that field on your device for up to a minute. When you fix a misheard word, it learns the spelling, and after the same fix twice it corrects that word automatically. Shows **Learned … · Undo** in the main window. Field text is never stored or sent.
- App context: YapYap adapts transcription and cleanup to the kind of app you're dictating into (code editor, terminal, chat, email or document), without reading window titles or text.
- "Decide automatically" processing option, on by default. YapYap skips the cleanup request when the transcript already reads cleanly, and runs it when it hears fillers, stutters, a self-correction ("no wait", "sorry,", "I mean", "scratch that") or missing punctuation. It uses the completed live words instead of re-uploading the recording, falling back to full audio if live words are incomplete. Decisions happen on your device. Processing time shows what was decided, along with a running estimate of the waiting it saved.

### Changed

- Cleanup now edits lightly for readability instead of only fixing punctuation. It drops fillers and stutters, keeps only the corrected version when you correct yourself, and may smooth grammar or word order within a sentence. A safety check still keeps the original if the edit invents numbers, names or content, flips a negation, or cuts too much.
- The overlay is now see-through, so you can still read what is underneath it.
- The overlay grows wider (up to 60% of the screen, then taller up to 40%) to show a long error message in full. Live words keep the usual size.
- Live words appear sooner after you press the shortcut. While you are using the computer (any keyboard or mouse input in the last 3 minutes), YapYap keeps one OpenAI live connection ready, as long as a key is saved and live transcription is on. It closes once you have been idle that long. No audio is sent until you dictate.
- The live latency line in Settings now shows where startup time goes: microphone, connection, first audio and first words, measured from the shortcut.

### Fixed

- Moving the mouse while dictating no longer stops YapYap from inserting text. It still refuses when the focused app, text field or text cursor changes.

## [0.1.0] — 2026-12-12

First public release.

### Added

- Hold-to-talk dictation with a global shortcut (default `Ctrl+Alt+F8`). YapYap keeps running in the tray or menu bar.
- Live words in a floating overlay while you speak, followed by a transcription of the full recording when you release.
- Optional light cleanup that removes filler words and fixes punctuation, leaving numbers, identifiers, URLs and filenames as spoken.
- Guarded paste at the cursor. YapYap checks that the target app, window and caret haven't changed, and afterward restores your clipboard without overwriting a newer copy.
- Recovery when something fails: retry transcription, copy the original transcript, play back or download the recording, or paste again into a new target.
- Processing phases (full audio transcription and cleanup) that you can turn on and off separately.
- The OpenAI API key is kept in Windows Credential Manager or the macOS Keychain and read only by native code.
- Windows x64 per-user installer, code-signed.
- macOS universal app (Apple Silicon and Intel), signed and notarized.
- Automatic updates. When YapYap opens it checks for a new version, shows progress, installs it silently and reopens. **Check for updates…** in the tray or menu bar downloads in the background and offers **Restart to update**. Updates never interrupt a dictation, and each one's signature is verified first.

### Security

- A strict Content Security Policy for packaged builds.

[Unreleased]: https://github.com/RexZhang4321/YapYap/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/RexZhang4321/YapYap/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/RexZhang4321/YapYap/releases/tag/v0.1.0
