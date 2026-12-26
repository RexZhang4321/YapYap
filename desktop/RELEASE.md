# Windows packaging and release

The initial package is YapYap 0.1.0 for Windows x64. The NSIS installer installs for the current Windows user, with `yapyap.exe` in `%LOCALAPPDATA%\YapYap`. The npm and Rust packages are named `yapyap`; the native library is `yapyap_lib`. The app and installer use the generated teal waveform icon; its source and regeneration instructions live in src-tauri/icons/.

## App identity

YapYap uses `com.jingxuan-zhang.yapyap` as its app identifier, `com.jingxuan-zhang.yapyap/preferences` as its preference storage key, and `com.jingxuan-zhang.yapyap/openai-api-key` as its Credential Manager target. Changing any of these makes existing users save their key and preferences again, so treat them as fixed once released. Installed and development builds share the same app identity. NSIS identifies the uninstall entry by product name.

Historical verification records describe pre-release builds under the earlier name BYOK Dictation (`app.byokdictation.hotkeyprobe`).

## Build a local test installer

Use Windows with Node/npm, Rust's MSVC toolchain, Visual Studio C++ build tools and a Windows SDK, Python 3, and Microsoft Edge installed. Dependencies come from package-lock.json and Cargo.lock. First-time dependency and packaging-tool downloads require network access. Quit the native client through its tray menu before launching an installed replacement; closing the window only hides it.

From desktop/:

```powershell
npm.cmd run release:windows
```

The script reinstalls npm dependencies from the lockfile, checks npm advisories (high/critical findings fail the run), runs deterministic frontend tests, rendered Edge checks, Rust formatting and native tests, then builds the release executable and NSIS installer with Cargo's lockfile enforced. It runs the credential scanner regression checks and the default repository/build/Git leak scan. Dependency installation/audit needs npm registry access. It reads no saved credential and makes no provider requests. It keeps compiler/browser temporary files in ignored src-tauri/target/release-temp and restores the calling process's environment afterward.

Outputs are in src-tauri/target/release/bundle/nsis/:

- YapYap_0.1.0_x64-setup.exe (the bundler determines the precise filename).
- SHA256SUMS.txt, containing the installer SHA-256.
- release-manifest.json, containing version, source commit, dirty-tree status, signature status, size and hash. A dirty-tree build is a test candidate; commit final source and rebuild for external release.

The default build is explicitly unsigned and suitable for local acceptance testing. The script does not install, publish, read a user's key, or run live dictation. Run the generated installer directly from File Explorer in your normal Windows desktop session, then launch YapYap from the Start menu with all development servers stopped. Confirm that Windows Settings > Apps > Installed apps lists YapYap and its uninstall action works. An installer launched by automation and a readable uninstall registry entry do not establish that Settings can see the app. Installation and acceptance results belong in [Task 17 verification](../docs/dev/verification/task17-verification.md).

## Windows permissions and runtime requirements

- **Microphone:** On Windows 11, use Settings > Privacy & security > Microphone. Enable Microphone access and desktop-app microphone access. If one of them is off, YapYap's window says so and opens that page; restart the app if Windows hasn't applied the change. See [Microsoft's microphone permissions guide](https://support.microsoft.com/en-us/windows/privacy/turn-on-app-permissions-for-your-microphone-in-windows).
- **WebView2:** The installer uses Tauri's downloadBootstrapper mode to install the runtime if missing. That step needs internet access and may involve a Windows elevation prompt. Don't ship with runtime installation skipped. Users need no Node, Rust, or development server. See [Tauri installer options](https://v2.tauri.app/distribute/windows-installer/).
- **Network/provider:** Dictation requires an OpenAI API key with access to the configured models and outbound HTTPS/WebSocket access to api.openai.com. Saving a key and opening Settings check it with a models request. Audio is streamed while recording, except when **Show words while I talk** is off and **Double-check the full recording** is set to **Always**. That second setting also decides when the full recording is uploaded after release. **Tidy up what I say** sends the transcript when it needs work.
- **Credentials:** Windows Credential Manager stores the key for the current user. Preferences survive app restart; audio and transcripts are memory-only and disappear on quit/crash. Uninstall should not be assumed to delete a generic Windows credential. Remove the key in Settings > General before uninstalling if desired, or remove com.jingxuan-zhang.yapyap/openai-api-key in Windows Credential Manager.
- **Shortcut and insertion:** No macOS-style Accessibility permission is required. Keep the shortcut available and run ordinary destination apps at the same privilege level. Windows SendInput cannot inject into higher-integrity processes, so insertion into an administrator-elevated editor is outside normal acceptance. Use manual Copy/paste recovery when needed. See [Microsoft's SendInput restrictions](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput).
- **Startup:** YapYap starts at sign-in, in the tray and without a window, only when **Settings > General > Open when I sign in** is on. Otherwise launch it from Start. Relaunching restores and focuses the existing main window, including when minimized or hidden in the tray. Quit before switching between installed and development builds, which share the same app identity. See [app relaunch verification](https://github.com/RexZhang4321/YapYap/blob/a111e24/docs/archive/verification/app-launch-verification.md) for the Windows checks.

Verify on each Windows version you intend to advertise. The build host is Windows 11 x64; Windows 10 and ARM64 support are not verified by an x64 installer build.

## Signing before external distribution

Use a code-signing certificate/service with a trusted publisher chain and timestamping. No usable CurrentUser code-signing certificate was found during this packaging pass. A self-signed certificate is not a substitute for trusted external distribution. Signing does not guarantee immediate Microsoft SmartScreen reputation.

For a signing provider that exposes a certificate usable by Windows SignTool:

1. Follow the issuer's setup instructions for its hardware token/KSP or signing client. Ensure Windows SDK SignTool is available.
2. Copy src-tauri/tauri.signing.example.json to src-tauri/tauri.signing.local.json (ignored by Git).
3. Replace the thumbprint and RFC 3161 timestamp URL with your provider's values. Never put passwords or private keys in this file.
4. Run from desktop/:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/release-windows.ps1 -Signed -SigningConfig src-tauri/tauri.signing.local.json
```

For a cloud or other provider, replace the certificate fields with bundle.windows.signCommand using the issuer's signing CLI. Tauri substitutes %1 with the artifact path. Keep service authentication outside the repository and command arguments; use the provider's credential mechanism. The same -Signed command then applies.

### Azure Artifact Signing (the configured provider)

YapYap signs with Azure Artifact Signing (formerly Trusted Signing): account `yapyapsign`, endpoint `https://wus2.codesigning.azure.net`, Public Trust certificate profile `yapyap-public`. These names are not secret. The certificate's publisher is the validated individual identity on that account. Certificates last 72 hours and renew automatically, so every signature must be timestamped; `artifact-signing-cli` does that. Signing stops if the identity validation or the App Registration client secret expires.

One-time setup on the Windows build machine:

1. Install the Windows 11 SDK 10.0.26100.0 or later, and add its `bin\<version>\x64` folder (which contains signtool.exe) to PATH.
2. Install the .NET 8 runtime and the Azure CLI, for example `winget install Microsoft.DotNet.Runtime.8` and `winget install Microsoft.AzureCLI`.
3. Run `cargo install artifact-signing-cli`.
4. Store the `yapyap-signer` App Registration's values in a SecretManagement vault named `YapYapSigning`. That registration needs the **Artifact Signing Certificate Profile Signer** role on the signing account; Owner or Contributor is not enough. Run these in **Windows PowerShell** (not PowerShell 7, which installs modules to a different folder), accepting the NuGet and PSGallery prompts:

   ```powershell
   Install-Module Microsoft.PowerShell.SecretManagement, Microsoft.PowerShell.SecretStore -Scope CurrentUser
   Set-SecretStoreConfiguration -Scope CurrentUser -Authentication None -Interaction None -Confirm:$false
   Register-SecretVault -Name YapYapSigning -ModuleName Microsoft.PowerShell.SecretStore
   Set-Secret -Vault YapYapSigning -Name AZURE_CLIENT_ID -Secret '<application (client) id>'
   Set-Secret -Vault YapYapSigning -Name AZURE_TENANT_ID -Secret '<directory (tenant) id>'
   Set-Secret -Vault YapYapSigning -Name AZURE_CLIENT_SECRET   # prompts; paste the secret value
   ```

   `-Authentication None` lets an unattended build read the vault without a password prompt. The store is encrypted on disk for the current Windows user, but any program running as that user can still read it, so revoke the client secret in Azure if the machine is compromised. The release script loads these values into its own process only for the `tauri build` step, after dependency installation and tests, and clears them afterwards. Environment variables of the same names, if set, take precedence. Never put these values in a file in the repository.
5. Copy src-tauri/tauri.signing.azure.example.json to src-tauri/tauri.signing.local.json.

Then build with the same command as above:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/release-windows.ps1 -Signed -SigningConfig src-tauri/tauri.signing.local.json
```

The script checks that artifact-signing-cli, signtool and the three vault entries are available before it starts the build. A 403 from the signing service usually means the endpoint region doesn't match the account, or the signer role is missing.

The build script requires a valid, timestamped installer signature. Tauri signs the patched executable that goes into NSIS, then restores the unsigned/unpatched standalone yapyap.exe; checking that standalone file would check the wrong artifact. This behavior is visible in the [installed CLI version's bundler source](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.11.5/crates/tauri-bundler/src/bundle.rs).

Install that signed candidate, then verify the actual installed payload together with its installer (adjust the filename if the version changes):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify-windows-signatures.ps1 -Installer "src-tauri/target/release/bundle/nsis/YapYap_0.1.0_x64-setup.exe" -InstalledExecutable "$env:LOCALAPPDATA\YapYap\yapyap.exe"
```

The verification script requires valid timestamped signatures with the same signer on both files and prints their hashes/publisher as JSON. Save that output with the release evidence, review the publisher identity, run the acceptance checks on this signed candidate, and retain its checksum. See [Tauri's current signing guidance](https://v2.tauri.app/distribute/sign/windows/); its legacy PFX walkthrough explicitly covers older certificates only. Signing-tool execution remains unverified until a real provider is configured.

## Releases and automatic updates

Installed copies update themselves from GitHub Releases. The first public release must already contain the updater and the real public key below: a copy installed without them can only be updated by hand.

### How it works

- **In the app** (see src-tauri/src/updater.rs; the policy knobs are constants at its top):
  - **At launch**, release builds check with a 5 second timeout. If a newer version exists, the window shows "Updating YapYap to x.y.z…" with a progress bar, then the update installs silently and YapYap reopens on the new version. Offline or slow, launch carries on normally. There is no periodic polling.
  - **Silent install:** Windows runs the NSIS installer in quiet mode (no wizard, no admin prompt, since YapYap installs per user); macOS replaces the app bundle.
  - **Never mid-dictation:** a restart waits until no dictation is recording or finishing.
  - **Tray "Check for updates…"** checks on demand. A found update downloads in the background, then a "YapYap x.y.z is ready · Restart to update" bar appears in the window and the tray item becomes **Restart to update**. "Up to date" and errors appear in a dialog.
  - A downloaded update that wasn't applied installs when YapYap quits.
  - **No loops:** if a launch-time install didn't take (the same version is offered again on the next launch), YapYap shows the restart bar instead of retrying by itself.
  - Debug builds (`tauri dev`) never check.
- **Trust:** every update package has a `.sig` made with the updater private key. The app checks it against `plugins.updater.pubkey` in src-tauri/tauri.conf.json before installing, in addition to the Windows Authenticode and macOS Developer ID signatures. Someone who could replace files on the release still couldn't ship an update without that key.
- **Infrastructure:** none beyond GitHub. Releases host the installers, update packages and latest.json; the `/releases/latest/` URL always points at the newest published, non-prerelease release. Drafts and prereleases are invisible to installed copies.
- **CI:** `.github/workflows/ci.yml` runs the frontend tests, type check and build, `cargo fmt --check` and `cargo test --lib` on Windows and macOS for every pull request and push to main. `.github/workflows/release.yml` runs on a `v*` tag: it reruns CI, checks the tag against the version in tauri.conf.json, package.json and Cargo.toml, creates a draft release, builds the signed Windows installer and a universal macOS app (Apple Silicon and Intel) with tauri-action, and finally writes latest.json with scripts/updater-manifest.mjs. That script fails if any platform's package or signature is missing, so a release can't leave Windows or Mac users behind silently.
- **Local builds stay unchanged:** `createUpdaterArtifacts` lives in src-tauri/tauri.release.conf.json, which only the release workflow passes, so `release:windows` and `build:macos` don't need the updater key.

### One-time setup

**1. Create the updater key pair** on the Windows PC, from desktop/, in PowerShell 7:

```powershell
npx tauri signer generate -w "$env:USERPROFILE\.tauri\yapyap-updater.key"
```

Pick a strong password when asked. This writes `yapyap-updater.key` (private) and `yapyap-updater.key.pub` (public).

**2. Back up the private key and its password now**, in two places that don't depend on this PC: for example your password manager (as a secure note holding the whole file, plus the password) and an encrypted USB drive. If you lose either one, installed copies can never be updated again: they only accept updates signed by this key, so every user would have to download and reinstall by hand. If the key leaks, anyone who can also get a file onto your release could push an update; revoke by shipping a release, signed with the old key, whose config has a new public key.

Also keep a copy in the signing vault so the PC can build releases locally:

```powershell
Set-Secret -Vault YapYapSigning -Name TAURI_SIGNING_PRIVATE_KEY -Secret (Get-Content -Raw "$env:USERPROFILE\.tauri\yapyap-updater.key")
Set-Secret -Vault YapYapSigning -Name TAURI_SIGNING_PRIVATE_KEY_PASSWORD   # prompts; paste the password
```

**3. Put the public key in the app.** Replace `REPLACE_WITH_UPDATER_PUBLIC_KEY` in src-tauri/tauri.conf.json with the whole contents of `yapyap-updater.key.pub` (one long base64 line), and commit it. The public key isn't secret. The release workflow refuses to run while the placeholder is there.

**4. Add the repository secrets** under GitHub > Settings > Secrets and variables > Actions (or with `gh secret set NAME -R RexZhang4321/YapYap`, which reads the value from standard input):

| Secret | Value |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | whole contents of `yapyap-updater.key` |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | its password |
| `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_CLIENT_SECRET` | the `yapyap-signer` values already in the `YapYapSigning` vault |

For example, without the values touching the clipboard or the screen:

```powershell
Get-Secret -Vault YapYapSigning -Name AZURE_CLIENT_SECRET -AsPlainText | gh secret set AZURE_CLIENT_SECRET -R RexZhang4321/YapYap
Get-Content -Raw "$env:USERPROFILE\.tauri\yapyap-updater.key" | gh secret set TAURI_SIGNING_PRIVATE_KEY -R RexZhang4321/YapYap
```

The Windows and macOS jobs run in a GitHub environment named `release`, created on first use. To require your approval before any signing job runs, add yourself as a required reviewer under Settings > Environments > release. The Azure client secret expires; when you renew it, update both the vault and the GitHub secret.

**5. macOS Developer ID (optional until you ship to Mac users).** Without these secrets the Mac build stays ad hoc signed, which Gatekeeper blocks on other Macs. Once you have the certificate, add `APPLE_CERTIFICATE` (base64 .p12), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY` (`Developer ID Application: Name (TEAMID)`), and for notarization either `APPLE_API_ISSUER`, `APPLE_API_KEY` (key ID) and `APPLE_API_PRIVATE_KEY` (the full .p8 text), or `APPLE_ID`, `APPLE_PASSWORD` (app-specific) and `APPLE_TEAM_ID`. The workflow turns signing and notarization on when `APPLE_CERTIFICATE` is set, and fails if notarization secrets are missing.

### Cutting a release

1. Set the same version in src-tauri/tauri.conf.json, package.json (run `npm install --package-lock-only` afterwards) and src-tauri/Cargo.toml, move the CHANGELOG entries under that version, and merge to main.
2. Tag main and push the tag: `git tag v0.2.0 && git push origin v0.2.0`.
3. Watch the **Release** workflow. It ends with a draft release holding `YapYap_<version>_x64-setup.exe`, the universal `.dmg`, the `.app.tar.gz` update package, their `.sig` files, `latest.json`, and copies named `YapYap-Windows-x64-setup.exe` and `YapYap-macOS-universal.dmg` that the README's download buttons link to through `releases/latest/download/`.
4. Download and test the draft's installers (the release gate below still applies), edit the notes, which become the "What's new" text in the update dialog, and then **Publish**. Installed copies update the next time they're opened, or right away from **Check for updates…**.

If a job fails, fix it and re-run the workflow for the same tag; it reuses the draft. Never delete a published release that installed copies already updated from; publish a newer version instead.

To test the update path itself, install an older signed build, publish a newer one (a prerelease won't do, since `/latest/` ignores them), and use **Check for updates…**.

## Release gate

Before external distribution:

1. Complete every applicable installed-app acceptance row in task17-verification.md with an observed result.
2. Run the saved-key/app-profile audit in your own Windows account after installed-app testing:

```powershell
# From the repository root; compares the saved key only in memory and prints no key.
python desktop/scripts/audit-key-leaks.py --check-saved-key --check-app-data
```

3. Resolve findings and unreadable files; an incomplete scan isn't a pass.
4. Finalize publisher/icon and supported Windows versions, commit source, and build the signed candidate.
5. Verify/retest that final installer; retain its manifest, checksum, verification record and release notes. Publish only the intended installer and public notes, never credentials or WebView profiles.

Task 17 remains incomplete until installed-app lifecycle acceptance and real signing are recorded. Building this current single-segment implementation does not claim completion of deferred segmentation, corpus evaluation, or the full Task 16 privacy/lifecycle audit.
