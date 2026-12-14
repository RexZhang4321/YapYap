<div align="center">

<img src="desktop/src/assets/app-icon.png" alt="YapYap icon" width="112" />

# YapYap

**Talk it out.** Hold-to-talk dictation for your desktop, using your own OpenAI API key.

Hold your shortcut → speak → see words almost immediately → release → get an accurate, cleaned-up version at the cursor.

[![Download for Windows](https://img.shields.io/badge/Download-Windows-0078D4?style=for-the-badge&logo=windows&logoColor=white)](https://github.com/RexZhang4321/YapYap/releases/latest/download/YapYap-Windows-x64-setup.exe)
[![Download for macOS](https://img.shields.io/badge/Download-macOS-000000?style=for-the-badge&logo=apple&logoColor=white)](https://github.com/RexZhang4321/YapYap/releases/latest/download/YapYap-macOS-universal.dmg)

<sub>Windows 11 x64 · macOS on Apple Silicon and Intel · [All releases](https://github.com/RexZhang4321/YapYap/releases)</sub>

![Version](https://img.shields.io/badge/version-0.2.0-blue)
![Windows](https://img.shields.io/badge/Windows-signed%20installer-0078D4?logo=windows&logoColor=white)
![macOS](https://img.shields.io/badge/macOS-notarized%20app-000000?logo=apple&logoColor=white)
![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)
![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)
![Rust](https://img.shields.io/badge/Rust-native-000000?logo=rust&logoColor=white)
![License](https://img.shields.io/badge/license-MIT-green)

</div>

---

## Why YapYap

- **Bring your own key.** Audio goes straight to OpenAI. There is no dictation backend in between, and no analytics.
- **Feels instant, ends up accurate.** Live words show up in a floating overlay while you speak. When you release, the full recording is transcribed again for the final text.
- **Cleanup keeps your meaning.** An optional light pass removes filler words and fixes punctuation. Numbers, identifiers, URLs and filenames are left as you said them.
- **Your dictation isn't lost.** Audio and transcripts stay in memory. If a stage fails, you can retry, copy the original transcript, or paste again into a new target.
- **Keeps itself up to date.** YapYap checks for a new version when it opens and updates itself silently, never in the middle of a dictation. Every update is signature-checked before it installs.
- **Safe insertion.** YapYap checks the destination before it pastes and refuses if the app, caret or window changed. Your clipboard is restored afterward, and a newer copy is never overwritten.

## How it works

```mermaid
flowchart LR
    A[🎙️ Hold shortcut<br/>record in memory] --> B[gpt-live-transcribe<br/>provisional overlay]
    A --> C[gpt-transcribe<br/>canonical transcript]
    C --> D[gpt-6-luna<br/>light cleanup]
    D --> E[Guarded paste<br/>at the cursor]
    C -. cleanup fails .-> E
```

When stages disagree, YapYap trusts them in this order:
**original audio › canonical transcript › cleaned transcript › live preview**.
Each phase can be turned off on its own under **Processing phases** in the app.

## Platforms

| Platform | Support |
| --- | --- |
| **Windows 11** (x64) | Signed installer on the [Releases](https://github.com/RexZhang4321/YapYap/releases/latest) page. Windows 10 and ARM64 are untested. |
| **macOS** (Apple Silicon and Intel) | Signed, notarized universal app on the [Releases](https://github.com/RexZhang4321/YapYap/releases/latest) page |
| **Linux** | Not supported |

### Known limitations

- **SmartScreen may still warn on Windows.** The installer is signed, but a new publisher has to build reputation first. If Windows warns you, choose **More info → Run anyway**.
- **Pending audio is lost if the app quits or crashes.** YapYap keeps recordings in memory only, by design.
- **Needs an internet connection and an OpenAI API key.** There is no offline mode.
- **Windows can't paste into apps running as administrator.** Use **Copy** in YapYap and paste by hand.

Open work is listed in [TASKS.md](docs/dev/TASKS.md), and the reasoning behind decisions is recorded in [DECISIONS.md](docs/dev/DECISIONS.md).

## Install

### Windows

1. [Download the installer](https://github.com/RexZhang4321/YapYap/releases/latest/download/YapYap-Windows-x64-setup.exe), run it, then launch **YapYap** from the Start menu.
   It installs for the current user only, in `%LOCALAPPDATA%\YapYap`. It needs no admin rights, except that Windows may ask for permission if it has to install the WebView2 runtime.
2. Open **Settings**, save your [OpenAI API key](https://platform.openai.com/api-keys), allow microphone access, and choose a shortcut. The default is `Ctrl+Alt+F8`. Windows records with the system microphone, so desktop apps must be allowed to use it.
3. Closing the window keeps YapYap running in the tray. Choose **Quit** from the tray to exit.

The [user guide](docs/USER_GUIDE.md) covers dictating, cancelling and recovering your words.

### macOS

1. [Download the app](https://github.com/RexZhang4321/YapYap/releases/latest/download/YapYap-macOS-universal.dmg), open it and drag **YapYap** to **Applications**. It runs on Apple Silicon and Intel Macs, and it's signed and notarized by Apple.
2. Open **Settings**, save your [OpenAI API key](https://platform.openai.com/api-keys), and choose a shortcut. Allow **Microphone** access when asked, and turn on YapYap under **System Settings → Privacy & Security → Accessibility** so it can paste at your cursor.
3. Closing the window keeps YapYap running in the menu bar. Choose **Quit** from the menu bar icon to exit.

### Updates

YapYap updates itself. Each time it opens, it checks for a new version and, if there is one, installs it silently and reopens. This takes a few seconds, and you can see the progress in the window. You can also choose **Check for updates…** from the tray or menu bar icon at any time. Updates come from this repository's [Releases](https://github.com/RexZhang4321/YapYap/releases) page and are signature-checked before they install.

## Cost

YapYap is free. OpenAI bills your API account directly for each dictation:

- a transcription of the full recording, when **Full audio transcription** is on;
- streaming transcription while you speak, when **Show live words** is on (or when full audio transcription is off, since the live transcript is then the final one);
- a short text request, when cleanup is on.

You can turn each of these off under **Processing phases** or in **Settings**. See [OpenAI pricing](https://developers.openai.com/api/docs/pricing) for current rates, and consider setting a usage limit in your OpenAI account.

## Develop

You need Node.js, Rust and the Tauri 2 prerequisites for your platform. All app source is in [`desktop/`](desktop/).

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
npm run install:macos      # build, sign, replace /Applications/YapYap.app and launch it
```

`install:macos` keeps a single signed copy of the app. That way the Accessibility, Microphone and Keychain grants survive rebuilds.

### Tests

```sh
npm test                   # deterministic frontend and platform tests
npm run test:ui            # rendered UI checks (Playwright)
npm run test:group3        # macOS group 3 regression suite
```

Real API checks are opt-in. Regular tests use fixtures and fakes.

## Project layout

```
YapYap/
├── desktop/
│   ├── src/                 # React UI, dictation controller, session and recovery logic
│   │   └── platform/        # build-time platform modules (windows / macos / unsupported)
│   ├── src-tauri/           # Rust: capture, credentials, shortcuts, overlay, insertion, transport
│   └── scripts/             # tests, smoke harnesses, install and release scripts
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

- Your API key is stored in Windows Credential Manager or the macOS Keychain. Only native code reads it, and it never goes through the UI layer.
- Audio is kept in memory only. It is released after a successful insert or when you discard the session. Quitting the app or a crash loses any pending audio. The one exception is **Download WAV**, which you choose yourself: it saves the recording to your Downloads folder, and that file stays there until you delete it.
- Audio and transcripts go only to OpenAI, under your own API account. OpenAI's [data controls](https://developers.openai.com/api/docs/guides/your-data) describe how long they keep API data. YapYap has no server of its own and no analytics.
- Dictated text and keys are never logged.
- Your vocabulary is saved only in `personalization.json` in YapYap's app data folder. Each request to OpenAI includes your vocabulary as spelling hints. With app context on, it also includes the kind of app you're dictating into (code editor, terminal, chat, email or document), never the app's name, window title or text. **Settings → Clear vocabulary and learned fixes** deletes them.
- To learn from your corrections (on by default), YapYap rereads the text field it just pasted into for up to a minute after each dictation, using Windows UI Automation or macOS Accessibility. The field's text stays in memory and is discarded when the minute ends. Only learned word pairs such as "tari" → "Tauri" are saved, in the same local file, and nothing read from the field is sent anywhere. Password fields and password managers are never read. Turn it off under **Settings → Learn from words you correct after dictating**.
- Uninstalling does not delete the saved key. Choose **Settings → Remove key** first, or delete `com.jingxuan-zhang.yapyap/openai-api-key` in Windows Credential Manager or Keychain Access.

See [KEY_SECURITY.md](docs/KEY_SECURITY.md) for the repeatable local leak audit. To report a security problem, see [SECURITY.md](SECURITY.md).

## Contributing

Bug reports and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for how to set up, test and submit changes, and [CHANGELOG.md](CHANGELOG.md) for what changed in each release.

## Roadmap

After the core pipeline is finished: personal vocabulary and app-aware context, undo and a raw-vs-cleaned comparison view, true inline live transcription, formatting voice commands, per-app profiles, and offline/local models. See [REQUIREMENTS.md](docs/dev/REQUIREMENTS.md) and the **Deferred after P0** section of [TASKS.md](docs/dev/TASKS.md).

## License

[MIT](LICENSE)
