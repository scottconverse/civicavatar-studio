#Requires -Version 5.1
<#
.SYNOPSIS
  Rebuild the three engine Python environments (FlashHead, LatentSync, aligner)
  from this repo's hash-checked lock files, plus the pinned FFmpeg build.

.DESCRIPTION
  Everything is created under -BaseDir (default %LOCALAPPDATA%\CivicAvatar):
    python313\tools\python.exe      base CPython 3.13.5 (NuGet package)
    envs\flashhead                  sealed venv (include-system-site-packages = false)
    envs\latentsync                 sealed venv
    envs\aligner                    sealed venv
    tools\ffmpeg\bin\ffmpeg.exe     pinned FFmpeg 9.1 full build

  Each environment is installed with its own Python and pip and
  --no-deps --require-hashes, so no package can come from the system Python
  or the per-user site. Re-running with no -Force is a no-op when the lock
  file is unchanged (a .lock-sha256 marker is written in each environment).

.PARAMETER BaseDir
  Root folder for the sealed install. Default %LOCALAPPDATA%\CivicAvatar.

.PARAMETER Force
  Delete and rebuild the environments (and re-extract FFmpeg) even when the
  lock marker matches.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File setup\build_envs.ps1
#>
[CmdletBinding()]
param(
    [string]$BaseDir = "$env:LOCALAPPDATA\CivicAvatar",
    [switch]$Force,
    # Build only one engine (flashhead, latentsync or aligner). Default: all.
    [string]$Engine = '',
    # Where to look for the vendored wheels (default <repo>\wheels).
    [string]$WheelsDir = ''
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Here = $PSScriptRoot
$Downloads = Join-Path $BaseDir 'downloads'
$PythonDir = Join-Path $BaseDir 'python313'
$Python = Join-Path $PythonDir 'tools\python.exe'
$EnvsDir = Join-Path $BaseDir 'envs'
$FfmpegDir = Join-Path $BaseDir 'tools\ffmpeg'

# Pinned downloads (see setup\pins.json for provenance).
$BasePythonUrl = 'https://www.nuget.org/api/v2/package/python/3.13.5'
$BasePythonSha = 'FC496AE8AA3F7318704E24C4885C0CC0E3E6060C6E8AF28AAA266226C01D96A1'
$FfmpegUrl = 'https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-full_build.zip'
$FfmpegSha = 'F9A83BE8F97B8989A223A15E4AF234ACCD0842BACF7C126AF5A3AAE759785E48'

$Engines = if ($Engine) { @($Engine) } else { @('flashhead', 'latentsync', 'aligner') }
if (-not $WheelsDir) { $WheelsDir = Join-Path $Here 'wheels' }

# The ROCm torch wheel carries license files nested about 160 characters deep.
# Built straight into <BaseDir>\envs the full path passes the 260-character
# MAX_PATH limit when Windows long paths are off (the default) and pip fails
# with WinError 206. Build in a short folder, then move the finished
# environment into place with robocopy (which understands long paths).
function Get-ShortStageRoot([string]$EngineName) {
    $candidates = @(
        (Join-Path $env:WINDIR 'Temp\ca-env'),
        (Join-Path $env:SystemDrive 'ca-env'),
        (Join-Path ([System.IO.Path]::GetTempPath()) 'ca-env')
    )
    foreach ($candidate in $candidates) {
        try {
            New-Item -ItemType Directory -Force -Path $candidate -ErrorAction Stop | Out-Null
            $probe = Join-Path $candidate ('probe-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
            New-Item -ItemType Directory -Path $probe -ErrorAction Stop | Out-Null
            Remove-Item -LiteralPath $probe -Recurse -Force
            $deepest = Join-Path $candidate ("$EngineName-12345678\$EngineName\Lib\site-packages")
            if ($deepest.Length -le 80) { return $candidate }
        } catch { }
    }
    # No short writable folder: fall back to the user temp folder. Systems that
    # also have long paths off may then hit WinError 206 on the torch license
    # files; the pip error above the failure line says so.
    Write-Warning 'No short temporary folder found; building in the user temp folder.'
    return (Join-Path ([System.IO.Path]::GetTempPath()) 'ca-env')
}

function Write-Step([string]$Text) {
    Write-Host ""
    Write-Host "== $Text" -ForegroundColor Cyan
}

function Get-Sha256([string]$Path) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash
}

function Get-File([string]$Url, [string]$Dest, [string]$Sha256) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Dest) | Out-Null
    if ((Test-Path -LiteralPath $Dest) -and ((Get-Sha256 $Dest) -eq $Sha256)) {
        Write-Host "  cached $Dest"
        return
    }
    Write-Host "  downloading $Url"
    Invoke-WebRequest -Uri $Url -OutFile $Dest -UseBasicParsing
    $got = Get-Sha256 $Dest
    if ($got -ne $Sha256) {
        Remove-Item -LiteralPath $Dest -Force
        throw "SHA-256 mismatch for $Url`n  expected $Sha256`n  got      $got"
    }
}

function Install-BasePython {
    if (Test-Path -LiteralPath $Python) {
        Write-Host "  base Python present: $Python"
        return
    }
    $nupkg = Join-Path $Downloads 'python.3.13.5.nupkg'
    Get-File -Url $BasePythonUrl -Dest $nupkg -Sha256 $BasePythonSha
    if (Test-Path -LiteralPath $PythonDir) { Remove-Item -LiteralPath $PythonDir -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $PythonDir | Out-Null
    # A .nupkg is a zip archive; the interpreter lands in tools\python.exe.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::ExtractToDirectory($nupkg, $PythonDir)
    if (-not (Test-Path -LiteralPath $Python)) { throw "base Python missing after extract: $Python" }
    & $Python -V
}

function Install-Ffmpeg {
    $exe = Join-Path $FfmpegDir 'bin\ffmpeg.exe'
    if ((-not $Force) -and (Test-Path -LiteralPath $exe)) {
        Write-Host "  FFmpeg present: $exe"
        return
    }
    $zip = Join-Path $Downloads 'ffmpeg-9.1-full_build.zip'
    Get-File -Url $FfmpegUrl -Dest $zip -Sha256 $FfmpegSha
    $tmp = Join-Path $BaseDir 'tools\_ffmpeg_extract'
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::ExtractToDirectory($zip, $tmp)
    $inner = Join-Path $tmp 'ffmpeg-9.1-full_build'
    if (-not (Test-Path -LiteralPath (Join-Path $inner 'bin\ffmpeg.exe'))) {
        throw "unexpected FFmpeg archive layout under $tmp"
    }
    if (Test-Path -LiteralPath $FfmpegDir) { Remove-Item -LiteralPath $FfmpegDir -Recurse -Force }
    Move-Item -LiteralPath $inner -Destination $FfmpegDir
    Remove-Item -LiteralPath $tmp -Recurse -Force
    & $exe -version | Select-Object -First 1
}

function Set-SealedVenvConfig([string]$EnvDir) {
    # venv already writes false; rewrite explicitly so a copied env can never
    # borrow the system Python.
    $cfg = Join-Path $EnvDir 'pyvenv.cfg'
    if (-not (Test-Path -LiteralPath $cfg)) { throw "missing $cfg" }
    $lines = Get-Content -LiteralPath $cfg
    $seen = $false
    $out = foreach ($line in $lines) {
        if ($line -match '^\s*include-system-site-packages\s*=') {
            $seen = $true
            'include-system-site-packages = false'
        } else { $line }
    }
    if (-not $seen) { $out += 'include-system-site-packages = false' }
    Set-Content -LiteralPath $cfg -Value $out -Encoding ASCII
}

# Delete a tree that may hold paths longer than MAX_PATH. Remove-Item walks it
# one file at a time and can take many minutes (or fail) on the deep torch
# license folders; robocopy /MIR from an empty folder does it in one pass.
function Remove-Tree([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    $empty = Join-Path ([System.IO.Path]::GetTempPath()) ('ca-empty-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Force -Path $empty | Out-Null
    & robocopy $empty $Path /MIR /NFL /NDL /NJH /NJS /NP | Out-Null
    Remove-Item -LiteralPath $Path -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $empty -Recurse -Force -ErrorAction SilentlyContinue
}

function Install-Engine([string]$Engine) {
    Write-Step "engine: $Engine"
    $lock = Join-Path $Here "locks\$Engine-amd.txt"
    if (-not (Test-Path -LiteralPath $lock)) { throw "lock file missing: $lock" }
    $lockSha = (Get-Sha256 $lock).ToLowerInvariant()

    $envDir = Join-Path $EnvsDir $Engine
    $marker = Join-Path $envDir '.lock-sha256'
    $envPy = Join-Path $envDir 'Scripts\python.exe'

    $rebuild = [bool]$Force
    if ((-not $rebuild) -and (Test-Path -LiteralPath $envPy) -and (Test-Path -LiteralPath $marker)) {
        if ((Get-Content -LiteralPath $marker -Raw).Trim() -eq $lockSha) {
            Write-Host "  up to date (lock $lockSha)"
        } else {
            Write-Host "  lock changed; reinstalling"
            $rebuild = $true
        }
    }

    if ($rebuild -or -not (Test-Path -LiteralPath $envPy)) {
        Remove-Tree $envDir
        New-Item -ItemType Directory -Force -Path $EnvsDir | Out-Null

        # Build in a short folder first (see Get-ShortStageRoot).
        $stageRoot = Join-Path (Get-ShortStageRoot $Engine) ($Engine + '-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
        $buildDir = Join-Path $stageRoot $Engine
        $buildPy = Join-Path $buildDir 'Scripts\python.exe'
        try {
            New-Item -ItemType Directory -Force -Path $stageRoot | Out-Null
            & $Python -m venv $buildDir
            if ($LASTEXITCODE -ne 0) { throw "venv failed for $Engine" }
            Set-SealedVenvConfig $buildDir

            $env:PYTHONNOUSERSITE = '1'
            $env:PYTHONPATH = ''
            Write-Host "  installing from $(Split-Path -Leaf $lock) (staging in $stageRoot)"
            # --isolated: ignore PIP_* env vars and any user pip.ini; the lock's
            # index URLs are the only package sources. --no-deps: the lock is the
            # full closure.
            & $buildPy -s -m pip install --isolated --no-deps --require-hashes `
                --find-links $WheelsDir -r $lock
            if ($LASTEXITCODE -ne 0) { throw "pip install failed for $Engine" }

            Set-Content -LiteralPath (Join-Path $buildDir '.lock-sha256') -Value $lockSha -Encoding ASCII

            # robocopy understands long paths, so the move succeeds even for the
            # deep license files. Those files are not imported at run time.
            & robocopy $buildDir $envDir /E /MOVE /NFL /NDL /NJH /NJS /NP | Out-Null
            if ($LASTEXITCODE -ge 8) { throw "robocopy failed for $Engine (exit $LASTEXITCODE)" }
        } finally {
            if (Test-Path -LiteralPath $stageRoot) {
                Remove-Item -LiteralPath $stageRoot -Recurse -Force -ErrorAction SilentlyContinue
            }
        }
    }
    Write-Host "  torch: $(& $envPy -s -c 'import torch; print(torch.__file__)')"
    Write-Host "  torch.version.hip: $(& $envPy -s -c 'import torch; print(torch.version.hip)')"
}

Write-Step "base Python 3.13.5"
Install-BasePython

Write-Step "FFmpeg 9.1 full build"
Install-Ffmpeg

foreach ($engine in $Engines) {
    Install-Engine $engine
}

Write-Step "done"
Write-Host "environments: $EnvsDir"
foreach ($engine in $Engines) {
    $envPy = Join-Path $EnvsDir "$engine\Scripts\python.exe"
    if (Test-Path -LiteralPath $envPy) {
        $ver = & $envPy -s -c 'import torch; print(torch.__version__, torch.version.hip)'
        Write-Host ("  {0,-11} {1}" -f $engine, $ver)
    }
}
Write-Host "ffmpeg: $FfmpegDir\bin\ffmpeg.exe"
