# Thencee desktop icons

`thencee-app-icon-painted-508.png` and `thencee-mark-ink-1024.png` are the original artwork. The browser and native builds consume the checked-in exports. To regenerate them, run this command from the repository root with Python 3 and Pillow installed.

```sh
sh scripts/package-app-icon.sh
```

- **macOS** uses `icon.icns` with 16, 32, 64, 128, 256, and 512 px images in the standard and Retina slots. Each image keeps the existing transparent Dock padding of approximately 10% per edge.
- **Windows** uses `icon.ico` with 16, 24, 32, 48, 64, 128, and 256 px images for the executable and NSIS installer.
- **Linux** uses the 32, 128, and 256 px PNGs for desktop integration. The 512 px `icon.png` is the full-size PNG export, and the 32 px image also supplies the browser favicon and the Windows and Linux tray icon.
- **macOS menu bar** uses `menu-bar.png`, a 44 px template made from the supplied Thencee mark. macOS tints it for contrast with the menu bar.

Rebuild the native executable after changing these files. Tauri also embeds the icon in development executables, so replacing a resource in an existing bundle does not update its running Dock icon.
