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

`dev/` holds the same artwork in orange, for [YapYap Dev](../../README.md#yapyap-dev).

`disk-image.png` is the arrow between YapYap and Applications in the Mac
download. The Finder draws the rest of that window, always on white. It is
`disk-image.svg` at twice its size, marked as 144 dpi, so it is sharp on Retina
screens. Its position belongs to Tauri's default window of 660 × 400 points with
the icons at 180 and 480.

From `desktop`, regenerate the app icon into a disposable output directory with:

```powershell
npm.cmd run tauri -- icon src-tauri/icons/source.png --output src-tauri/target/generated-icons
```

Copy the corresponding files back to this directory and the 128-pixel PNG to
`src/assets/app-icon.png`. Mobile outputs are not used.
