# App icon

`source.png` is the transparent source artwork: five white waveform capsules on a
teal rounded-square tile that matches the app's accent palette.
Tauri's icon command derives the native PNG, ICO and ICNS assets from it; the
128-pixel PNG is also copied to `src/assets/app-icon.png` for the project README.
All production assets live in the repository.

NSIS has separate installer and uninstaller icon settings. Both
`bundle.windows.nsis.installerIcon` and `uninstallerIcon` in `tauri.conf.json`
explicitly point to `icons/icon.ico`, so setup and uninstall use the app artwork
instead of NSIS's default icons.

The icon uses a brighter teal gradient. The app's own colours are in
`src/styles.css`, for light and dark. The bars that move with your voice are the
icon's five capsules.

From `desktop`, regenerate into a disposable output directory with:

```powershell
npm.cmd run tauri -- icon src-tauri/icons/source.png --output src-tauri/target/generated-icons
```

Copy the corresponding files back to this directory and the 128-pixel PNG to
`src/assets/app-icon.png`. Mobile outputs are not used.
