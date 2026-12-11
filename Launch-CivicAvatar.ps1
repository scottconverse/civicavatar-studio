# Starts CivicAvatar Studio from this folder and opens it in the browser.
# Put civic-avatar.exe, the app folder and the ui folder in the same folder
# as this script (the release layout).
$ErrorActionPreference = "SilentlyContinue"

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$exe = Join-Path $here "civic-avatar.exe"

# The port comes from settings.json, the same file the app reads.
$port = 8787
$settings = $env:CIVICAVATAR_SETTINGS
if (-not $settings) {
  $settings = Join-Path $env:LOCALAPPDATA "CivicAvatar\settings.json"
}
if (Test-Path $settings) {
  try {
    $saved = Get-Content -Raw $settings | ConvertFrom-Json
    if ($saved.port) { $port = [int]$saved.port }
  } catch {
    # A malformed settings file: the app will report it; use the default here.
  }
}
$url = "http://127.0.0.1:$port"

if (-not (Test-Path $exe)) {
  Add-Type -AssemblyName PresentationFramework
  [System.Windows.MessageBox]::Show(
    "civic-avatar.exe was not found in $here. Keep the exe, the app folder and the ui folder together.",
    "CivicAvatar Studio"
  ) | Out-Null
  exit 1
}

# Start the server only when it is not already running.
$up = $false
try { $null = Invoke-RestMethod -Uri "$url/api/health" -TimeoutSec 1; $up = $true } catch {}
if (-not $up) {
  Start-Process -FilePath $exe -WorkingDirectory $here
  for ($i = 0; $i -lt 60; $i++) {
    Start-Sleep -Milliseconds 500
    try { $null = Invoke-RestMethod -Uri "$url/api/health" -TimeoutSec 1; $up = $true; break } catch {}
  }
}

Start-Process "$url/app/"
