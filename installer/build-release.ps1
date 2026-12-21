#requires -Version 7.0
<#
.SYNOPSIS
  Builds the CivicAvatar Studio release: the staged program folder, the Inno
  Setup installer and the release assets the Setup page downloads from the
  civicavatar-release host.

.DESCRIPTION
  Steps:
    1. cargo build --release  and  pnpm build (the React UI).
    2. Stage the program folder: civic-avatar.exe, ui\, app\ (run-time Python
       helpers only), setup\, LICENSE, NOTICE, README.txt.
    3. Build the release assets in <OutDir>\release\:
         CivicAvatar-Studio-Setup-<ver>.exe   (unsigned here; signed later)
         rvm-cutout-addon-<ver>.zip           (GPL add-on; deterministic zip)
         the civicavatar-release host files named by setup/manifest.json
         manifest.release.json
       Every copied host file is checked against the SHA-256 in the manifest;
       the script stops on a mismatch.
    4. Writes manifest.release.json (the hand manifest with the add-on zip's
       SHA-256 and size) and stages it as setup\manifest.release.json in place
       of the hand manifest.json.

  SHA256SUMS.txt is NOT made here: it is made after the installer is signed.
  Not staged: addons, models, environments, FFmpeg, Gufo, any presenter data.

.EXAMPLE
  pwsh -File installer/build-release.ps1
  pwsh -File installer/build-release.ps1 -StageOnly
#>
[CmdletBinding()]
param(
    [string]$Version,
    # Defaults are relative to this repo, so the committed script never names
    # a private build folder. Override them for a real release build.
    [string]$OutDir,
    [switch]$StageOnly,

    # The civicavatar-release host files this repo does not hold.
    [string]$InsightfaceWheel,
    [string]$LatentSyncSrc
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$repo = Split-Path -Parent $PSScriptRoot
$installerDir = $PSScriptRoot

function Assert-Ok($what) {
    if ($LASTEXITCODE -ne 0) { throw "$what failed (exit $LASTEXITCODE)." }
}

function Sha256Of($path) {
    (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Copy-Checked($source, $dest, $expectedSha, $expectedSize, $label) {
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
        throw "Missing input for ${label}: $source"
    }
    Copy-Item -LiteralPath $source -Destination $dest -Force
    $sha = Sha256Of $dest
    $size = (Get-Item -LiteralPath $dest).Length
    if ($sha -ne $expectedSha.ToLowerInvariant()) {
        throw "STOP: $label SHA-256 mismatch.`n  expected $expectedSha`n  got      $sha`n  source   $source"
    }
    if ($expectedSize -gt 0 -and $size -ne $expectedSize) {
        throw "STOP: $label size mismatch (expected $expectedSize, got $size)."
    }
    Write-Host "  checked $label ($size bytes)"
}

# --- Version --------------------------------------------------------------
$cargo = Get-Content -LiteralPath (Join-Path $repo 'rust-app\Cargo.toml') -Raw
$m = [regex]::Match($cargo, '(?m)^version\s*=\s*"([^"]+)"')
if (-not $m.Success) { throw 'Could not read the version from rust-app/Cargo.toml.' }
$cargoVersion = $m.Groups[1].Value
if ($Version -and $Version -ne $cargoVersion) {
    throw "Requested version $Version does not match Cargo version $cargoVersion."
}
$Version = $cargoVersion
if (-not $OutDir) { $OutDir = Join-Path $repo "dist\release-$Version" }
if (-not $InsightfaceWheel) {
    $InsightfaceWheel = Join-Path $repo 'setup\wheels\insightface-0.7.3-cp313-cp313-win_amd64.whl'
}
if (-not $LatentSyncSrc) { $LatentSyncSrc = Join-Path $repo 'vendor\latentsync-src' }

# A release build must come from committed code, so the version on the tag and
# the version in the installer match what git holds.
$dirty = @(& git -C $repo status --porcelain)
if ($LASTEXITCODE -ne 0) { throw "Could not read git status in $repo." }
if ($dirty.Count -gt 0) {
    throw ("The git tree has uncommitted changes. Commit or discard them first:`n  " +
        ($dirty -join "`n  "))
}

Write-Host "CivicAvatar Studio $Version"
Write-Host "Output: $OutDir"

$stage = Join-Path $OutDir 'stage'
$release = Join-Path $OutDir 'release'
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
foreach ($dir in @($stage, $release)) {
    if (Test-Path -LiteralPath $dir) { Remove-Item -LiteralPath $dir -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
}

# --- 1. Build -------------------------------------------------------------
Write-Host 'Building the Rust server (cargo build --release)...'
# Strip the build PC's personal paths from panic-location strings in the
# executable. Without this, dependency paths such as
# C:\Users\<name>\.cargo\registry\... are embedded as plain text.
$remap = @(
    "--remap-path-prefix=$env:USERPROFILE\.cargo=/cargo",
    "--remap-path-prefix=$env:USERPROFILE\.rustup=/rustup",
    "--remap-path-prefix=$repo=/src"
) -join ' '
$env:RUSTFLAGS = (@($env:RUSTFLAGS, $remap) | Where-Object { $_ }) -join ' '
Push-Location (Join-Path $repo 'rust-app')
try {
    & cargo build --release --locked
    Assert-Ok 'cargo build --release'
} finally { Pop-Location }
$exe = Join-Path $repo 'rust-app\target\release\civic-avatar.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "Build output missing: $exe" }

Write-Host 'Building the UI (pnpm run build)...'
Push-Location (Join-Path $repo 'ui')
try {
    & pnpm run build
    Assert-Ok 'pnpm run build'
} finally { Pop-Location }
$dist = Join-Path $repo 'ui\dist'
if (-not (Test-Path -LiteralPath (Join-Path $dist 'index.html'))) {
    throw "UI build output missing: $dist\index.html"
}

# --- 2. Stage -------------------------------------------------------------
Write-Host 'Staging the program folder...'
Copy-Item -LiteralPath $exe -Destination (Join-Path $stage 'civic-avatar.exe')
$launcher = Join-Path $repo 'rust-app\target\release\civic-avatar-launcher.exe'
if (-not (Test-Path -LiteralPath $launcher)) { throw "Build output missing: $launcher" }
Copy-Item -LiteralPath $launcher -Destination (Join-Path $stage 'civic-avatar-launcher.exe')
Copy-Item -LiteralPath $dist -Destination (Join-Path $stage 'ui') -Recurse -Force

# Run-time Python helpers only: no tests, no server.py/worker.py, no caches.
$runtimePy = @(
    'warm_flashhead_worker.py',
    'warm_latentsync_worker.py',
    'frame_portrait.py',
    'twin_core.py',
    'voice_pick.py',
    'chunk_math.py',
    'preroll.py',
    'seam_blend.py'
)
$appDest = Join-Path $stage 'app'
New-Item -ItemType Directory -Force -Path $appDest | Out-Null
foreach ($name in $runtimePy) {
    $src = Join-Path $repo "app\$name"
    if (-not (Test-Path -LiteralPath $src)) { throw "Missing run-time helper: $src" }
    Copy-Item -LiteralPath $src -Destination (Join-Path $appDest $name)
}
$appAssets = Join-Path $appDest 'assets'
New-Item -ItemType Directory -Path $appAssets | Out-Null
Copy-Item -LiteralPath (Join-Path $repo 'app\assets\latentsync_mask.png') -Destination $appAssets

# The four bundled studio backgrounds. On first start the app copies these
# into the data root when its backgrounds folder has no images yet.
$bgSrc = Join-Path $repo 'assets\backgrounds'
if (Test-Path -LiteralPath $bgSrc -PathType Container) {
    $bgDest = Join-Path $stage 'backgrounds-default'
    New-Item -ItemType Directory -Force -Path $bgDest | Out-Null
    Get-ChildItem -LiteralPath $bgSrc -File | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $bgDest $_.Name)
    }
    Write-Host "  staged $((Get-ChildItem -LiteralPath $bgDest -File).Count) default backgrounds"
} else {
    Write-Warning "No assets\backgrounds folder; the installer will have no default backgrounds."
}

Copy-Item -LiteralPath (Join-Path $repo 'LICENSE') -Destination (Join-Path $stage 'LICENSE')
Copy-Item -LiteralPath (Join-Path $repo 'NOTICE') -Destination (Join-Path $stage 'NOTICE')
Copy-Item -LiteralPath (Join-Path $installerDir 'README.txt') -Destination (Join-Path $stage 'README.txt')
Copy-Item -LiteralPath (Join-Path $repo 'README.md') -Destination $stage
Copy-Item -LiteralPath (Join-Path $repo 'CHANGELOG.md') -Destination $stage
$docsDest = Join-Path $stage 'docs'
New-Item -ItemType Directory -Path $docsDest | Out-Null
foreach ($name in @('MANUAL.md', 'USER-GUIDE.md', 'TECHNICAL-GUIDE.md', 'ARCHITECTURE.md', 'SETUP.md', 'API.md', 'MCP.md', 'COMPONENTS.md')) {
    Copy-Item -LiteralPath (Join-Path $repo "docs\$name") -Destination $docsDest
}

$setupDest = Join-Path $stage 'setup'
New-Item -ItemType Directory -Force -Path $setupDest | Out-Null
foreach ($name in @('pins.json', 'build_envs.ps1')) {
    Copy-Item -LiteralPath (Join-Path $repo "setup\$name") -Destination (Join-Path $setupDest $name)
}
Copy-Item -LiteralPath (Join-Path $repo 'setup\locks') -Destination (Join-Path $setupDest 'locks') -Recurse -Force

# --- 3. Release assets ----------------------------------------------------
Write-Host 'Building release assets...'
$manifestPath = Join-Path $repo 'setup\manifest.json'
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json

# 3a. The RVM cutout add-on zip: deterministic bytes (fixed timestamps, fixed
# order) so its SHA-256 is stable and can be pinned in the manifest.
$addonSrc = Join-Path $repo 'addons\rvm-cutout'
$addonZip = Join-Path $release "rvm-cutout-addon-$Version.zip"
$addonEntries = @('LICENSE', 'README.md', 'rvm_cutout.py')
$fixedTime = [DateTimeOffset]::new(2026, 12, 10, 0, 0, 0, [TimeSpan]::Zero)
$fs = [System.IO.File]::Open($addonZip, [System.IO.FileMode]::CreateNew)
try {
    $zip = New-Object System.IO.Compression.ZipArchive($fs, [System.IO.Compression.ZipArchiveMode]::Create, $false)
    try {
        foreach ($name in $addonEntries) {
            $entry = $zip.CreateEntry($name, [System.IO.Compression.CompressionLevel]::Optimal)
            $entry.LastWriteTime = $fixedTime
            $stream = $entry.Open()
            try {
                $bytes = [System.IO.File]::ReadAllBytes((Join-Path $addonSrc $name))
                $stream.Write($bytes, 0, $bytes.Length)
            } finally { $stream.Dispose() }
        }
    } finally { $zip.Dispose() }
} finally { $fs.Dispose() }
$addonSha = Sha256Of $addonZip
$addonSize = (Get-Item -LiteralPath $addonZip).Length
Write-Host "  rvm-cutout-addon-$Version.zip ($addonSize bytes, sha256 $addonSha)"

$addonItem = $manifest.items | Where-Object { $_.id -eq 'rvm-cutout-addon' }
if (-not $addonItem) {
    throw 'setup/manifest.json has no "rvm-cutout-addon" item. Add it (see docs/SETUP.md).'
}
if ($addonItem.sha256 -ne $addonSha -or $addonItem.size_bytes -ne $addonSize) {
    throw ("STOP: the rvm-cutout-addon item in setup/manifest.json does not match the built zip.`n" +
        "  manifest: sha256=$($addonItem.sha256) size=$($addonItem.size_bytes)`n" +
        "  zip:      sha256=$addonSha size=$addonSize`n" +
        "Update setup/manifest.json with these values (the add-on files changed).")
}

# 3b. The host files the manifest names (civicavatar-release).
Write-Host 'Copying and checking the host files...'
$hostFiles = @{
    'insightface-wheel'        = @{ Source = $InsightfaceWheel; Asset = 'insightface-0.7.3-cp313-cp313-win_amd64.whl' }
    'latentsync-extra-configs' = @{ Source = (Join-Path $LatentSyncSrc 'configs\unet\stage2_mask3.yaml'); Asset = 'stage2_mask3.yaml' }
    'latentsync-extra-config5' = @{ Source = (Join-Path $LatentSyncSrc 'configs\unet\stage2_mask5.yaml'); Asset = 'stage2_mask5.yaml' }
    'latentsync-extra-mask5'   = @{ Source = (Join-Path $LatentSyncSrc 'latentsync\utils\mask5_civicavatar.png'); Asset = 'mask5_civicavatar.png' }
}
foreach ($id in $hostFiles.Keys) {
    $item = $manifest.items | Where-Object { $_.id -eq $id }
    if (-not $item) { throw "setup/manifest.json has no item $id" }
    $target = Join-Path $release $hostFiles[$id].Asset
    Copy-Checked $hostFiles[$id].Source $target $item.sha256 $item.size_bytes $id
}

# 3c. The generated manifest: the hand manifest with this build's add-on
# SHA-256 and size. This is what a release publishes; the app compiles in
# setup/manifest.json, whose add-on values this script just verified.
$manifest.items | ForEach-Object {
    if ($_.id -eq 'rvm-cutout-addon') {
        $_.sha256 = $addonSha
        $_.size_bytes = $addonSize
    }
}
$manifestJson = $manifest | ConvertTo-Json -Depth 100
$releaseManifest = Join-Path $release 'manifest.release.json'
[System.IO.File]::WriteAllText($releaseManifest, $manifestJson, [System.Text.UTF8Encoding]::new($false))
Copy-Item -LiteralPath $releaseManifest -Destination (Join-Path $setupDest 'manifest.release.json')
Write-Host '  wrote manifest.release.json (staged as setup\manifest.release.json)'

if ($StageOnly) {
    Write-Host "Staged program folder: $stage"
    Write-Host "Release support files: $release"
    return
}

# 3d. The installer (unsigned here).
Write-Host 'Building the installer (iscc)...'
$iscc = Get-Command iscc -ErrorAction SilentlyContinue
if (-not $iscc) { throw 'iscc (Inno Setup) is not on PATH.' }
& iscc "/DAppVersion=$Version" "/DStageDir=$stage" "/DOutDir=$release" (Join-Path $installerDir 'CivicAvatar.iss')
Assert-Ok 'iscc'
$installerExe = Join-Path $release "CivicAvatar-Studio-Setup-$Version.exe"
if (-not (Test-Path -LiteralPath $installerExe)) { throw "Installer not built: $installerExe" }

# --- 4. Summary -----------------------------------------------------------
Write-Host ''
Write-Host 'Release assets:'
Get-ChildItem -LiteralPath $release -File | Sort-Object Name | ForEach-Object {
    '{0,14:N0}  {1}' -f $_.Length, $_.Name
}
Write-Host ''
Write-Host "Staged program folder: $stage"
Write-Host 'The installer is unsigned. It is signed before SHA256SUMS.txt is made.'
