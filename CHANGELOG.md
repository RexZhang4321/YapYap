# Changelog

All notable changes to YapYap are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.4.0] — 2026-12-30

Your words arrive sooner, and more names and technical terms come out right. Your settings, key and vocabulary carry over.

### Added

- **Use words on my screen**, on by default. When you start dictating, YapYap reads the text in the window you're in, on your device, and sends up to 40 unusual single words from it, such as names and file names, to OpenAI as spelling hints. The rest of the text stays on your device. YapYap skips password fields and password managers, and leaves out anything that looks like a password, key or email address, but it can't recognise every one. Turn it off in **Settings › Dictation**.
- **Programming terms.** With **Match the app I'm in** on, YapYap also sends a built-in list of common programming terms as spelling hints in code editors, terminals and AI coding assistants. Your own vocabulary always comes first.
- **Match the app I'm in** now recognises AI coding assistants (T3 Code, ChatGPT, Codex, Claude Desktop, Antigravity, and Grok Bot on the Mac) and more code editors and terminals (VSCodium, Kiro, Neovide, Arduino IDE, Tabby, Hyper).

### Changed

- **Faster, and better with names and terms.** `gpt-realtime-2.1-mini` now writes the final, tidied text in one step. In tests with a synthetic voice on one PC, the typical wait after letting go went from 0.96 to 0.54 seconds, and 54 of 58 names, numbers and terms came out right, compared with 43 of 60 before. With **Show words while I talk** on, you still see live words while you talk, and YapYap uses them if the new model fails. With it off, YapYap transcribes the full recording if the new model fails, unless **Double-check the full recording** is **Never**.
- **The cost per minute changes.** By our estimate, it goes from about 1.8¢ to about 2.4¢ with **Show words while I talk** on, or to about 0.7¢ with it off.
- With **Tidy up what I say** off, or **Double-check the full recording** set to **Always**, YapYap uses the same models as before.

### Fixed

- Pressing Esc while YapYap was waiting for the last live words could still send the cancelled recording to OpenAI.
- Pressing Esc, or discarding a dictation, while YapYap was checking the text box could still paste the words.
- **Try again** could still send a recording you had just discarded, and Esc didn't stop it. Esc now stops it during the first three seconds and keeps your recordings. If a retry takes longer than 12 seconds, you can choose **Stop waiting**, which leaves newer dictations alone.
- When you switched apps quickly between two dictations, one could be handled as if you were in the other app. Turning **Match the app I'm in** off now also applies right away to retries and tidying up.
- After an error such as a rejected key, YapYap tried to reconnect every second. It now waits longer after each failure, and stops if the error is permanent.
- "Actually, make that…" and "actually, make it…" now count as correcting yourself.

## [0.3.0] — 2026-12-26

A new look for the overlay, the main window and Settings, and a dictation flow that no longer gets stuck. Your settings, key and vocabulary carry over.

### Added

- **First-run steps** in the main window: add your key, allow the microphone, let YapYap type in other apps (Mac), then try it.
- **Tap mode.** Press the shortcut once to start and again to stop, instead of holding it. Settings › General › How to talk.
- **Open when I sign in**, without opening the window. Settings › General.
- **Dark mode**, following your system.
- A **microphone test** in Settings.
- The overlay tells you when YapYap learned a word from your correction.
- When you dictate twice in a row, YapYap puts a space in between. For this it looks at the one character in front of your cursor, on your device and never in password fields.
- On the Mac, **Settings…** (⌘,) and **Check for Updates…** are in the app menu.
- **Help with the Mac's typing permission.** System Settings opens with a small card next to it: drag YapYap from the card into the list. From macOS 27.3 the card lists the steps.
- The Mac download shows where to drag YapYap.

### Changed

- **One hand is enough for the shortcut.** It's now `Ctrl+Alt+D` on Windows and `Option+D` on the Mac. If you already use YapYap, you keep your keys, and you can change them in Settings › General.
- **The overlay** shows moving bars and your words in one compact bar at the bottom of the screen, then a tick. On the Mac it now also shows over full-screen apps.
- **The main window** has one headline: which keys to press, or the one thing that needs you with the button that fixes it. Below are your last ten dictations, ready to copy.
- **Settings** has four short panels. The processing phases are now one switch, **Tidy up what I say**, and one choice, **Double-check the full recording** (Never, When needed, Always).
- **You can start the next dictation right away**, even while the last one is being finished or waiting for you. Words arrive in the order you said them.
- **When words can't be pasted**, click a text box and tap the shortcut. They go there, without recording again.
- **Something you copied never blocks a paste any more**, such as a screenshot on Windows. In the rare case that it can't be put back afterward, YapYap says so.
- On the Mac, YapYap also pastes into apps that don't report a text cursor, such as terminals.
- **The microphone is off until you talk.** It used to open for a moment each time YapYap started.
- Your OpenAI key is checked before it's saved, and a key OpenAI turns down is never stored.
- Dictated words stay out of the Windows clipboard history and most Mac clipboard managers, and aren't synced to your other devices.
- Quitting asks first if a dictation isn't finished. A recording that reaches the longest possible length is finished and pasted.
- If your microphone disconnects while you talk, the overlay says so at once, and you still get the words until then.
- The main window remembers its place and size.

### Fixed

- Words could go missing without a sign when another program looked at the clipboard at the same moment. This happened mostly with two quick dictations in a row.
- After a failed dictation the shortcut did nothing until you opened the window.
- Pressing the shortcut again shortly after letting go was ignored.
- Esc stayed taken over after a dictation, and pressing it in another app deleted words you hadn't pasted yet.
- **Copy** blocked all further pasting until you chose "Restore previous clipboard".
- On Windows, YapYap said the words were inserted when no text box was selected. It now says there's nowhere to paste.
- On Windows, letting go of the shortcut's keys in another order could type letters into your app or set off one of its own shortcuts.
- Reloading the window with F5, Ctrl+R or the right-click menu deleted recordings and words that were waiting for you.
- If the live connection went quiet, YapYap waited 10 seconds. It now moves on after 2.5.
- The shortcut did nothing visible when the key or the microphone wasn't set up yet. The overlay now says what is missing.
- Choosing a shortcut that another app has often did nothing. YapYap now explains why.
- On the Mac, the overlay appeared up to two seconds late when dictating into Chrome and Electron apps.
- On the Mac, ⌘Q quit at once in the middle of a dictation.

### Removed

- The estimate of time saved, the shortcut and insertion test modes (**Test a paste** in Settings › Advanced › Troubleshooting takes their place), and **Restore previous clipboard**, which is no longer needed.
- **Undo** for a learned word. Choose **Forget** in Settings › Vocabulary instead.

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

[Unreleased]: https://github.com/RexZhang4321/YapYap/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/RexZhang4321/YapYap/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/RexZhang4321/YapYap/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/RexZhang4321/YapYap/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/RexZhang4321/YapYap/releases/tag/v0.1.0
