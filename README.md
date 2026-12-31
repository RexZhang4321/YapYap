<div align="center">

<img src="desktop/src/assets/app-icon.png" alt="YapYap icon" width="112" />

# YapYap

**Talk it out.** Hold-to-talk dictation for your desktop, using your own OpenAI API key.

Hold your shortcut, talk, let go. Your words appear where your cursor is.

[![Download for Windows](https://img.shields.io/badge/Download-Windows-0078D4?style=for-the-badge&logo=windows&logoColor=white)](https://github.com/RexZhang4321/YapYap/releases/latest/download/YapYap-Windows-x64-setup.exe)
[![Download for macOS](https://img.shields.io/badge/Download-macOS-000000?style=for-the-badge&logo=apple&logoColor=white)](https://github.com/RexZhang4321/YapYap/releases/latest/download/YapYap-macOS-universal.dmg)

<sub>Windows 11 x64 · macOS on Apple Silicon and Intel · [All releases](https://github.com/RexZhang4321/YapYap/releases)</sub>

[![Release](https://img.shields.io/github/v/release/RexZhang4321/YapYap?label=release&color=blue)](https://github.com/RexZhang4321/YapYap/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/RexZhang4321/YapYap/ci.yml?branch=main&label=CI&logo=githubactions&logoColor=white)](https://github.com/RexZhang4321/YapYap/actions/workflows/ci.yml?query=branch%3Amain)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

![Windows](https://img.shields.io/badge/Windows-signed%20installer-0078D4?logo=windows&logoColor=white)
![macOS](https://img.shields.io/badge/macOS-notarized%20app-000000?logo=apple&logoColor=white)
![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)
![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)
![Rust](https://img.shields.io/badge/Rust-native-000000?logo=rust&logoColor=white)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/yapyap-dark.png" />
  <img src="docs/images/yapyap-light.png" alt="YapYap while someone talks. The window shows the shortcut being held, the voice, and what was said before. A small overlay below shows the words as they are spoken." width="1000" />
</picture>

</div>

---

## Why YapYap

- **Bring your own key.** Audio goes straight to OpenAI. There is no dictation backend in between, and no analytics.
- **Fast.** Live words show up in a small overlay while you talk, and `gpt-realtime-2.1-mini` writes the final tidied text right after you let go. If it misses or fails, YapYap falls back to the live words or transcribes the full recording. You can also transcribe the full recording always, or never.
- **Tidied up, not rewritten.** An optional light pass drops filler words and fixes punctuation. Numbers, identifiers, URLs and filenames are left as you said them.
- **Learns your words.** Add names and terms YapYap should get right, or just fix a word it misheard. After the same fix twice, it corrects that word by itself.
- **Your words aren't lost.** If OpenAI can't be reached or a paste isn't possible, YapYap keeps the recording and the words in memory until you've used them. The shortcut keeps working meanwhile.
- **Pastes where you started, or not at all.** If you clicked somewhere else, YapYap doesn't guess: click a text box, tap the shortcut, and the words go there. What you had copied is put back afterward, and a newer copy is never overwritten.
- **Keeps itself up to date.** YapYap checks for a new version when it opens and updates itself silently, never in the middle of a dictation. Every update is signature-checked before it installs.

## How it works

```mermaid
flowchart LR
    A["🎙️ Hold shortcut<br/>record in memory"] --> R["gpt-realtime-2.1-mini<br/>final tidied text"]
    A --> B["gpt-live-transcribe<br/>words while you talk"]
    R -->|done| D["gpt-6-luna<br/>tidy up, if needed"]
    R -.->|fallback| B
    B -->|fallback, or<br/>Always double-check| C["gpt-transcribe<br/>the full recording"]
    C --> D
    D --> E["Guarded paste<br/>at the cursor"]
```

When they disagree, YapYap trusts them in this order:
**original audio › full-recording transcript › single-step realtime reply › tidied transcript › live words while you talk**.
Unfinished live words are never pasted. You choose what runs in **Settings › Dictation**.

## Platforms

| Platform | Support |
| --- | --- |
| **Windows 11** (x64) | Signed installer on the [Releases](https://github.com/RexZhang4321/YapYap/releases/latest) page. Windows 10 and ARM64 are untested. |
| **macOS** (Apple Silicon and Intel) | Signed, notarized universal app on the [Releases](https://github.com/RexZhang4321/YapYap/releases/latest) page |
| **Linux** | Not supported |

### Known limitations

- **SmartScreen may still warn on Windows.** The installer is signed, but a new publisher has to build reputation first. If Windows warns you, choose **More info → Run anyway**.
- **Unfinished recordings are lost if YapYap crashes.** They are kept in memory only, by design. Before you quit, YapYap asks.
- **One recording lasts about four minutes** with most microphones. Then YapYap stops by itself and pastes what it has.
- **Needs an internet connection and an OpenAI API key.** There is no offline mode.
- **Windows can't paste into apps running as administrator.** Use **Copy** in YapYap and paste by hand.

Open work is listed in [TASKS.md](docs/dev/TASKS.md), and the reasoning behind decisions is recorded in [DECISIONS.md](docs/dev/DECISIONS.md).

## Install

### Windows

1. [Download the installer](https://github.com/RexZhang4321/YapYap/releases/latest/download/YapYap-Windows-x64-setup.exe), run it, then launch **YapYap** from the Start menu.
   It installs for the current user only, in `%LOCALAPPDATA%\YapYap`. It needs no admin rights, except that Windows may ask for permission if it has to install the WebView2 runtime.
2. YapYap leads you through the rest: add your [OpenAI API key](https://platform.openai.com/api-keys), check the microphone, and try it. The shortcut is `Ctrl+Alt+D`, and you can change it.
3. Closing the window keeps YapYap running in the tray. Choose **Quit YapYap** from the tray icon to exit.

The [user guide](docs/USER_GUIDE.md) covers everything else, including what happens when something goes wrong.

### macOS

1. [Download the app](https://github.com/RexZhang4321/YapYap/releases/latest/download/YapYap-macOS-universal.dmg), open it and drag **YapYap** to **Applications**. It runs on Apple Silicon and Intel Macs, and it's signed and notarized by Apple.
2. YapYap leads you through the rest: add your [OpenAI API key](https://platform.openai.com/api-keys), allow the microphone, let YapYap type in other apps, and try it. For typing, System Settings opens with a small card next to it: drag YapYap from the card into the list and approve. From macOS 27.3 the card shows the steps instead: add YapYap with **+**, then choose **Override System Protections**. The shortcut is `Option+D`, and you can change it.
3. Closing the window keeps YapYap running in the menu bar. Choose **Quit YapYap** from the menu bar icon to exit.

### Updates

YapYap updates itself. Each time it opens, it checks for a new version and, if there is one, installs it silently and reopens. This takes a few seconds, and you can see the progress in the window. You can also check at any time, under **Settings › Advanced** or with **Check for updates…** in the tray or menu bar icon. Updates come from this repository's [Releases](https://github.com/RexZhang4321/YapYap/releases) page and are signature-checked before they install.

## Cost

YapYap is free. OpenAI bills your API account directly for each dictation:

- single-step streaming dictation (`gpt-realtime-2.1-mini`, when **Tidy up what I say** is on and **Double-check the full recording** isn't **Always**);
- live streaming words while you talk (`gpt-live-transcribe`), when **Show words while I talk** is on, or when **Tidy up what I say** is off and **Double-check the full recording** isn't **Always**;
- a transcription of the full recording (`gpt-transcribe`), always, only when needed, or never, depending on **Double-check the full recording**;
- a short text request (`gpt-6-luna`), when **Tidy up what I say** is on and a self-correction phrase remains (or on the live/full-recording route when the words need it).

In synthetic-voice tests on one PC (not tried with a real voice yet), the default costs about 2.4¢ a minute with **Show words while I talk** on, or about 0.7¢ a minute with it off. All of these are under **Settings › Dictation**. See [OpenAI pricing](https://developers.openai.com/api/docs/pricing) for current rates, and consider setting a usage limit in your OpenAI account.

## Develop

You need Node.js 22.12 to 25 (the tests don't run on 26 yet), Rust and the Tauri 2 prerequisites for your platform. All app source is in [`desktop/`](desktop/).

### Windows

```powershell
cd desktop
npm install
npm run tauri -- dev
```

To build a local unsigned installer, run `npm.cmd run release:windows`. The output goes to `desktop/src-tauri/target/release/bundle/nsis/`. Public releases are built, signed and notarized by GitHub Actions when a `v*` tag is pushed; see the [release guide](desktop/RELEASE.md).

### macOS

```sh
cd desktop
npm ci
npm run dev:macos          # development app
npm run install:macos      # build YapYap Dev, install it in /Applications and launch it
```

### YapYap Dev

To try a build like an installed app, make **YapYap Dev**: `npm run install:macos` on a Mac, `npm run build:dev` on Windows (then run the installer from the folder above). It has its own name, an orange icon, its own key and settings, and the shortcut `Ctrl+Alt+F` (`Option+F` on a Mac), so it can sit next to YapYap. It never updates itself.

### Tests

```sh
npm test                   # deterministic frontend and platform tests
npm run test:ui            # rendered UI checks (Playwright)
npm run test:group3        # all of the above for both platforms, native tests and the key scan
```

Real API checks are opt-in. Regular tests use fixtures and fakes.

## Project layout

```
YapYap/
├── desktop/
│   ├── src/                 # the app's logic (app.ts, dictations.ts), overlay and window
│   │   ├── platform/        # build-time platform modules (windows / macos / unsupported)
│   │   └── ui/              # React components of the main window and Settings
│   ├── src-tauri/           # Rust: capture, credentials, shortcuts, overlay, insertion, transport
│   └── scripts/             # tests, install and release scripts
└── docs/
    ├── USER_GUIDE.md        # setting up, dictating and recovering your words
    ├── KEY_SECURITY.md      # API-key handling and leak audit
    └── dev/                 # notes for working on YapYap
        ├── REQUIREMENTS.md  # product requirements and principles (P0 / P1 / P2)
        ├── TASKS.md         # open tasks, in build order
        ├── DECISIONS.md     # decision log
        ├── MACOS_PROBES.md  # macOS feature-parity checklist and results
        └── verification/    # live checklists and benchmark records
```

## Privacy

- Your API key is stored in Windows Credential Manager or the macOS Keychain. Only native code reads it, and no command returns it to the window you type it into.
- The microphone is off until you talk.
- Audio is kept in memory only. It is released once your words are ready, or when you discard a recording that couldn't be finished. The one exception is one you choose yourself: saving such a recording in your Downloads folder. That file stays there until you delete it.
- Your last ten dictations are kept in memory so you can copy them, and forgotten when you quit.
- Audio and transcripts go only to OpenAI, under your own API account. OpenAI's [data controls](https://developers.openai.com/api/docs/guides/your-data) describe how long they keep API data. YapYap has no server of its own and no analytics.
- Dictated text and keys are never logged.
- Your vocabulary is saved only in `personalization.json` in YapYap's app data folder. Each transcription request to OpenAI includes your vocabulary as spelling hints. With **Match the app I'm in** on, it also includes the kind of app you're dictating into (code editor, terminal, coding assistant, chat, email or document), never the app's name or window title. In code editors, terminals and coding assistants, it also sends a built-in list of common programming terms as spelling hints after your own vocabulary and any on-screen words. You can remove words one by one under **Settings › Vocabulary**.
- With **Use words on my screen** on (the default), YapYap reads the text in the window you're in when you start dictating, and sends up to 40 unusual single words, such as names and file names, to OpenAI as spelling hints. The rest of the text stays on your device. YapYap leaves out anything that looks like a password, key or email address, but it can't recognise every one. Some apps built with Chromium or Electron then keep accessibility on until restarted, which may use a little more memory. Turn it off under **Settings › Dictation**.
- Dictated words pass through the clipboard for a moment. They are marked as temporary, so they stay out of the Windows clipboard history and most Mac clipboard managers, and aren't synced to other devices.
- Right before pasting, YapYap reads the one character in front of your cursor to decide whether a space is needed. It never leaves that check.
- To learn from your corrections (on by default), YapYap rereads the text field it just pasted into for up to a minute after each dictation, using Windows UI Automation or macOS Accessibility. The field's text stays in memory and is discarded when the minute ends. Only learned word pairs such as "tari" → "Tauri" are saved, in the same local file, and nothing read from the field is sent anywhere. Password fields and password managers are never read. Turn it off with **Settings › Vocabulary › Learn from my corrections**.
- Uninstalling does not delete the saved key. Choose **Remove** next to it in **Settings › General** first, or delete `com.jingxuan-zhang.yapyap/openai-api-key` in Windows Credential Manager or Keychain Access.

See [KEY_SECURITY.md](docs/KEY_SECURITY.md) for the repeatable local leak audit. To report a security problem, see [SECURITY.md](SECURITY.md).

## Contributing

Bug reports and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for how to set up, test and submit changes, and [CHANGELOG.md](CHANGELOG.md) for what changed in each release.

## Roadmap

Longer recordings, transcribing while you talk, formatting voice commands, per-app profiles, and offline/local models. See [REQUIREMENTS.md](docs/dev/REQUIREMENTS.md) and the **Deferred after P0** section of [TASKS.md](docs/dev/TASKS.md).

## License

[MIT](LICENSE)
