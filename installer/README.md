# Build the Windows release

Use PowerShell 7, Rust, pnpm and Inno Setup 6 or later. Start from a clean
commit. The version comes from `rust-app/Cargo.toml`. An explicit
`-Version` must match it.

```powershell
pwsh -NoProfile -File installer/build-release.ps1 -StageOnly `
  -InsightfaceWheel '<path-to-pinned-InsightFace-wheel>' `
  -LatentSyncSrc '<path-to-LatentSync-checkout-with-pinned-release-assets>'
```

The default output is `dist/release-<version>`. Choose a new `-OutDir` to
keep a previous candidate. The build stages the two CivicAvatar executables,
browser UI, Python helpers and Video Twin mask, documentation, default
backgrounds and Setup scripts. It generates the RVM add-on and release
manifest, and verifies the required host files against the pinned sizes and
SHA-256 hashes.

## Sign and package

1. Sign both executables in `stage/` using the project’s Windows signing
   workflow. Place the verified signed copies in `stage/`.
2. Create a separate directory for the signing cache, outside `stage/` and
   `release/`. Run Inno Setup with these definitions, using absolute paths
   for the three folders.

   ```powershell
   iscc '/DAppVersion=1.1.1' '/DStageDir=<stage>' '/DOutDir=<release>' `
     '/DSignedRelease=<uninstaller-cache-directory>' installer/CivicAvatar.iss
   ```

3. On the first compile, Inno Setup writes a versioned uninstaller to its
   signing cache and requests a signature. Sign that file, place the signed
   copy at the same cache path, then run the same Inno command again. The
   final Setup executable embeds that signed uninstaller.
4. Sign `release/CivicAvatar-Studio-Setup-1.1.1.exe`. Verify the installer
   and its installed executable signatures, then generate `SHA256SUMS.txt`
   from the final release files. The staging script does not write release
   checksums.

## Installed behavior

CivicAvatar installs per user in `%LOCALAPPDATA%\Programs\CivicAvatar Studio`
by default. The launcher opens the existing local server if one is running.
The optional desktop shortcut is off by default. Silent install skips
launching the app. Uninstall removes the program folder and leaves the data
folder, presenters and generated clips available for a later reinstall.

Setup downloads the engines and model weights after installation. OmniVoice
is the default voice clone. Gufo remains installed for fallback and
transcription. The installed manuals begin at `docs/MANUAL.md`. For test and
configuration details, see the [technical manual](../docs/TECHNICAL-GUIDE.md).
