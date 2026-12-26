# YapYap desktop app

Developer notes for the Tauri app. For an overview, install steps and project status, start with the [project README](../README.md). For how to use the app, see the [user guide](../docs/USER_GUIDE.md).

YapYap's npm and Rust packages are `yapyap`, its native library is `yapyap_lib`, and its Windows executable is `yapyap.exe`. Install the generated `YapYap_<version>_x64-setup.exe` and launch **YapYap** from Start.

For the Windows installer, required permissions, release checks and signing workflow, see [Windows release guide](RELEASE.md). Run `npm.cmd run release:windows` for an unsigned local test installer. GitHub Actions builds and signs the public releases for both platforms.

Run `npm install` and `npm run tauri dev` from this directory. The normal flow is **hold shortcut → speak → release → insert**; the app stays available in the system tray when its window closes.

## macOS

The public Mac app runs on Apple Silicon and Intel, is signed with a Developer ID
and notarized. All three parity probe groups (recording and overlay, insertion and
clipboard, pipeline and recovery) passed in the packaged app.
See the [Mac checklist](../docs/dev/MACOS_PROBES.md) and historical
[MP-00 evidence](https://github.com/RexZhang4321/YapYap/blob/a111e24/docs/archive/verification/macos-mp-00-verification.md).

Install Node, Rust and Xcode tools, then run from `desktop/`:

```sh
npm ci
npm run dev:macos
# Quit the development app before launching a packaged build.
npm run build:macos -- --ci
```

For probing, run `npm run install:macos` instead of copying builds around. It
builds [YapYap Dev](#yapyap-dev), quits a running one, replaces
`/Applications/YapYap Dev.app`, verifies the signature and launches it, so the
typing permission, Microphone and Keychain always refer to one copy.
`--skip-build` installs the existing build and `--no-launch` leaves it closed.

The local app and DMG are in `src-tauri/target/release/bundle/macos/` and
`src-tauri/target/release/bundle/dmg/`. These use ad-hoc signing for local probes;
the release workflow signs the public ones with the Developer ID and has them
notarized.
Microphone and physical-shortcut acceptance are separate probes.

## YapYap Dev

`npm run build:dev` builds the current commit as an app of its own, which can be
installed and open next to YapYap:

- It is called **YapYap Dev** everywhere and has an orange icon. In the Mac's
  menu bar, where icons have no colour, it says "Dev" next to the icon.
- It has its own key, settings and vocabulary, and asks for a key the first time.
- Its shortcut is `Ctrl+Alt+F` (`Option+F` on a Mac), so only one of the two
  answers.
- It never updates itself. **Settings › Advanced** shows its commit, such as
  `0.2.0+89c5ef3`.

On Windows, run the installer from `src-tauri/target/release/bundle/nsis/`. On a
Mac, `npm run install:macos` also installs it. There it signs with
`YAPYAP_SIGNING_IDENTITY`, else a valid Developer ID Application, else Apple
Development identity, so macOS keeps its permissions after a rebuild. With no
valid identity it signs ad hoc, which macOS treats as a new app each time.

What differs is in `src-tauri/tauri.dev.conf.json`, the `dev-build` feature of the
native code, and `src/build.ts`.

## Native development

To launch the native client from the repository root, run `cd desktop`, then `npm run tauri -- dev`. Tauri starts Vite automatically; do not start a separate `npm run dev` first. If startup reports **Port 1420 is already in use**, stop the earlier Vite/Tauri terminal with Ctrl+C and retry. `npm run dev` alone is only the browser frontend and does not provide native dictation capabilities.

Opening the native app again restores and focuses its existing window, including when it is minimized or hidden in the tray. Closing the main window keeps dictation active; use the tray's **Quit** command to exit. Quit an installed YapYap before you start `tauri dev`: they share the same app identity. YapYap Dev has its own.

## Frontend development

Platform differences are selected at build time. Frontend code imports ordinary
named exports from `#platform`, for example:

```ts
import { asksToType, shortcutName, systemSettings } from "#platform";
```

`platform.config.mjs` configures Vite to resolve that import to
`src/platform/platform.windows.ts`, `platform.macos.ts`, or
`platform.unsupported.ts`. Tauri's `TAURI_ENV_PLATFORM` chooses the target during
native builds; the build machine's OS is only a fallback for standalone Vite.
There is no runtime platform detection, adapter object or capability-query IPC.
TypeScript checks every implementation against the named-export contract in
`src/platform/platform.d.ts`.

For frontend-only builds or browser development, an explicit selection is useful:

```sh
YAPYAP_BUILD_PLATFORM=windows npm run build
YAPYAP_BUILD_PLATFORM=macos npm run dev
```

An override that conflicts with Tauri's target is rejected. Vite dependency
caches are isolated by platform. These frontend builds do not cross-compile the
native executable. Node's package-import conditions select the same modules for
unbundled tests; `npm test` uses the Windows condition for the shared regressions
and also verifies the other module selections and production bundle contents.

The modules hold only words and small differences, such as how shortcuts are
written and whether the system asks before an app may type in others.
Preferences and shortcut registration keep canonical `Ctrl`/`Alt`/`Super`
accelerators. Rust selects its backends at compile time in
`src-tauri/src/platform/mod.rs`.

The app has two windows, `index.html` (main) and `overlay.html`. The main
window's page runs for as long as YapYap does, also while its window is closed,
and holds all the logic. It is plain TypeScript without React:

| File | What it does |
| --- | --- |
| `src/app.ts` | The window's state and everything a user can do. |
| `src/dictations.ts` | All dictations: the shortcut, the order of pastes, kept recordings, the list, notices. |
| `src/dictation.ts` | One dictation, from the first sound to its final words. |
| `src/recorder.ts`, `src/liveTranscription.ts` | The microphone and the live connection. The sound stays in Rust (`pcm_buffer.rs`). |
| `src/homeView.ts`, `src/overlayView.ts` | Which one thing the headline and the overlay show. |
| `src/messages.ts` | The sentences for native result codes. |
| `src/native.ts` | Every native command, typed. `native-contract.test.mjs` compares it with `lib.rs`. |

`src/ui/` draws the main window with React 19 and reads the state through
`useApp`. `src/overlay.ts` and `src/pill.ts` draw the overlay without React. The
overlay's native window has a fixed size and lets clicks through; only the pill
inside it moves. Colours, type and spacing are in `src/styles.css`, for light
and dark. No styles in the HTML: the Content Security Policy forbids them.

When the windows look different, draw the project README's pictures again with
`node scripts/readme-picture.mjs`. Use Windows, for its font.

API-key drafts stay in an uncontrolled password input and are cleared before
they are sent to native code. They never enter the app's state or preferences.

## Tests

- `npm test` runs the logic with the Windows modules, `npm run test:macos` with
  the Mac ones. Time, the microphone and native code are faked, so nothing waits.
- `npm run test:ui` builds both platforms for production, serves them on ports
  1424 and 1425 under the app's own security policy, and drives them in
  installed Google Chrome with a real mouse and keyboard. Only native code is
  faked. Set `YAPYAP_UI_CHANNEL` for another browser, such as `msedge`.
- `cargo test --lib --locked` and `cargo fmt --check`, from `src-tauri/`.
- `npm run test:group3` runs all of these and the search for leaked keys. Add
  `-- --quick` for logic and native code only, or `-- --native-probes` to also
  try the credential store with a disposable item, OpenAI with an invalid key,
  and on the Mac a disposable microphone that is unplugged while recording.

Regular tests use fixtures and make no requests to OpenAI. Real requests are
opt-in (`cargo test -- --ignored`) and may cost money. Tests marked as using the
real clipboard replace what is on it for a moment. `npm run format:ui` formats
the front end.

None of this proves that pasting, shortcuts or the overlay work with other apps.
Try those in the real app, with the
[Windows regression checklist](../docs/dev/verification/windows-regression-verification.md)
and the [macOS probes](../docs/dev/MACOS_PROBES.md) as reminders of what can break.

**Settings › Advanced** helps with that: how long each step of the last dictation
took, a paste test that needs no recording, and a list of what happened lately,
which never includes what was said.

The per-task implementation and manual-check notes that used to follow here are in the [archived probe notes](https://github.com/RexZhang4321/YapYap/blob/a111e24/docs/archive/desktop-probe-notes.md).

## macOS insertion and clipboard notes

YapYap needs to be allowed under **System Settings → Privacy & Security**. The
page is called **Accessibility** up to macOS 26, **Device Control and Data
Access** from 27.0, and **System & App Protection Override** from 27.3, so
YapYap's own texts don't name it. Its button opens the page, and
`src-tauri/src/system/typing_guide.rs` puts a card next to it with YapYap's icon
to drag into the list, or from 27.3 into the window that **+ → Choose App…**
opens. Without the permission, YapYap can only type into its own window. A
rebuilt ad-hoc app may need approval again. If it is already allowed but pasting
still fails, quit YapYap, remove its entry, add the current packaged
`YapYap.app` again, and start that exact app. macOS may ask for Touch ID or your
login password. Check which bundle is running rather than assuming another app
with the same name is the allowed one.

The probe config uses ad-hoc signing (`signingIdentity: "-"`). Its designated
requirement identifies an exact binary, so rebuilding can change the permission
identity even with the same bundle identifier/path. See [Apple's code-signing
requirements](https://developer.apple.com/library/archive/documentation/Security/Conceptual/CodeSigningGuide/RequirementLang/RequirementLang.html).
A permission survives an update only if both builds are signed by the same
developer, as the public ones are.

Before pasting, the Mac adapter asks the app in front which window and text box
have the focus and where the selection is, waits until no modifier key is down,
and asks again right before sending Command+V. A different window, box or cursor
position refuses the paste. An app that doesn't report a cursor, such as a
terminal, still gets it, unless its focus clearly takes no text. For the space
between two dictations it also reads the one character in front of the cursor;
no other text and no window titles are read. A switch away and back between two
checks can't be noticed, and sending the keys doesn't prove that the app
accepted them.

The clipboard is saved with all its formats, up to 256 MB, and put back 250 ms
after the paste if nobody copied anything newer. File promises and unreadable
formats can't be saved; the paste goes ahead and the overlay says so. NSPasteboard
has no lock, so its change count is checked right before every write.

Native adapters are selected at compile time. Mac AppKit/Accessibility/CGEvent
code stays in `src-tauri/src/platform/insertion_macos.rs`; Windows uses
`src-tauri/src/platform/insertion_windows.rs`. See [probe status](../docs/dev/MACOS_PROBES.md) for the
observed packaged acceptance and remaining checks.
