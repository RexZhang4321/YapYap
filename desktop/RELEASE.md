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

- **Microphone:** On Windows 11, use Settings > Privacy & security > Microphone. Enable Microphone access and desktop-app microphone access. Allow the app's capture permission if prompted. If denied, restore Windows access and use Allow microphone in app Settings; restart the app if Windows hasn't applied the change. See [Microsoft's microphone permissions guide](https://support.microsoft.com/en-us/windows/privacy/turn-on-app-permissions-for-your-microphone-in-windows).
- **WebView2:** The installer uses Tauri's downloadBootstrapper mode to install the runtime if missing. That step needs internet access and may involve a Windows elevation prompt. Don't ship with runtime installation skipped. Users need no Node, Rust, or development server. See [Tauri installer options](https://v2.tauri.app/distribute/windows-installer/).
- **Network/provider:** Dictation requires an OpenAI API key with access to the configured models and outbound HTTPS/WebSocket access to api.openai.com. The optional Check connection action sends a models request. Live preview streams audio while recording; full-audio transcription uploads the recording on release when enabled; cleanup sends the selected transcript when enabled. Live-only mode skips the full-recording request except for explicit full-audio recovery.
- **Credentials:** Windows Credential Manager stores the key for the current user. Preferences survive app restart; audio, transcripts, and recovery clipboard backups are memory-only and disappear on quit/crash. Uninstall should not be assumed to delete a generic Windows credential. Use Settings > Remove key before uninstall if desired, or remove com.jingxuan-zhang.yapyap/openai-api-key in Windows Credential Manager.
- **Shortcut and insertion:** No macOS-style Accessibility permission is required. Keep the shortcut available and run ordinary destination apps at the same privilege level. Windows SendInput cannot inject into higher-integrity processes, so insertion into an administrator-elevated editor is outside normal acceptance. Use manual Copy/paste recovery when needed. See [Microsoft's SendInput restrictions](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput).
- **Startup:** Launch from Start after reboot. Automatic launch at Windows login is not currently implemented. Relaunching restores and focuses the existing main window, including when minimized or hidden in the tray. Quit before switching between installed and development builds, which share the same app identity. See [app relaunch verification](https://github.com/RexZhang4321/YapYap/blob/a111e24/docs/archive/verification/app-launch-verification.md) for the Windows checks.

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
