# Installer and release build

`build-release.ps1` builds everything a release needs. Run it from any folder:

```powershell
pwsh -File installer/build-release.ps1                # version from rust-app/Cargo.toml
pwsh -File installer/build-release.ps1 -Version 1.0.0
```

Options: `-OutDir` (default `dist\release-<version>` in this repo; `dist\` is git-ignored),
`-InsightfaceWheel` and `-LatentSyncSrc` (the local copies of the
`civicavatar-release` host files the manifest names).

## What it makes

- `<OutDir>\stage\`: `civic-avatar.exe`, `civic-avatar-launcher.exe`, `ui\`
  (Vite build), `app\` (the
  run-time Python helpers only), `setup\` (`manifest.release.json`, `pins.json`,
  `build_envs.ps1`, `locks\`), `backgrounds-default\` (the 4 studio backgrounds),
  `LICENSE`, `NOTICE`, `README.txt`.
  Not staged: addons, models, environments, FFmpeg, Gufo, presenter data.
- `<OutDir>\release\`:
  - `CivicAvatar-Studio-Setup-<ver>.exe` - **unsigned**; sign it, then make
    `SHA256SUMS.txt` (the script does not make the sums).
  - `rvm-cutout-addon-<ver>.zip` - the GPL-3.0 add-on program, `LICENSE` and
    `README.md` (no tests, no upstream code, no weights).
  - the host files from `setup/manifest.json`: the InsightFace wheel and the
    three LatentSync extra files, each checked against the manifest SHA-256
    (the script stops on a mismatch).
  - `manifest.release.json` - the hand manifest with this build's add-on
    SHA-256 and size.

## Installer

`CivicAvatar.iss` (Inno Setup 6 or later) makes a per-user install with no
admin prompt:

- Folder: `%LOCALAPPDATA%\Programs\CivicAvatar Studio`, fixed `AppId`.
- Start menu shortcut "CivicAvatar Studio" runs `civic-avatar-launcher.exe`.
  It is a GUI-subsystem Rust binary (no console, no VBScript) that starts
  `civic-avatar.exe` with CREATE_NO_WINDOW unless the app already answers
  `/api/health`, in which case it opens `http://127.0.0.1:<port>/app/` instead
  of starting a second copy. Desktop shortcut is optional (unchecked).
- Licence page shows `LICENSE`.
- Uninstall removes the program folder only. `%LOCALAPPDATA%\CivicAvatar`
  (presenters, clips, downloads) is kept, and the uninstaller says so.

The build needs `cargo`, `pnpm`, and `iscc` on PATH.

## Known issue in 1.0.0

`unins000.exe /VERYSILENT /SUPPRESSMSGBOXES` removes the app but still shows
the "has been removed" message box and waits for OK. Fixed in 1.0.1. See the
[technical guide](../docs/TECHNICAL-GUIDE.md#known-issues-in-100).
