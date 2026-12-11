# CivicAvatar Studio technical guide

This guide is for people who need to configure, inspect, script or rebuild the
app. For day-to-day use, see the [user guide](USER-GUIDE.md).

CivicAvatar Studio is a Rust server (`rust-app/`) that serves a React UI
(`ui/`) at `/app` and runs Python engine helpers (`app/`) as separate
processes. It listens on `127.0.0.1` only.

## Settings file

The settings file is optional. A missing file or key means "use the portable
default".

- Default path: `%LOCALAPPDATA%\CivicAvatar\settings.json`.
- Override the path with `CIVICAVATAR_SETTINGS`.
- Use absolute paths for the folder keys.
- Save the file as UTF-8 without a byte order mark (BOM). In 1.0.0 a file
  with a BOM is ignored; see [Known issues](#known-issues-in-100).
- An environment variable always beats the file, and the file beats the
  default.

| Key | Default | What it sets |
| --- | --- | --- |
| `data_root` | `%LOCALAPPDATA%\CivicAvatar` | The folder all other data folders hang from |
| `models_dir` | `<data_root>\models` | Model weights |
| `tools_dir` | `<data_root>\tools` | FFmpeg, Gufo, engine source, the RVM add-on |
| `gufo_dir` | `<tools_dir>\gufo` | The Gufo program |
| `envs_dir` | `<data_root>\envs` | The sealed Python environments |
| `flashhead_python` | `<envs>\flashhead\Scripts\python.exe` | Python that runs the FlashHead worker |
| `latentsync_python` | `<envs>\latentsync\Scripts\python.exe` | Python that runs the LatentSync worker |
| `aligner_python` | `<envs>\aligner\Scripts\python.exe` | Python that runs the aligner |
| `flashhead_repo` | `<tools>\SoulX-FlashHead-ROCm` | FlashHead source |
| `latentsync_dir` | `<tools>\LatentSync` | LatentSync source and checkpoints |
| `aligner_dir` | `<tools>\aligner` | Qwen3-ForcedAligner model |
| `rvm_addon_dir` | `<tools>\addons\rvm-cutout` | The separate GPL-3.0 cutout add-on |
| `app_dir` | `<exe folder>\app` | The Python helpers next to the exe |
| `ui_dir` | `<exe folder>\ui` | The built React UI |
| `port` | `8787` | The local HTTP port |

Example:

```json
{
  "data_root": "E:\\CivicAvatarData",
  "port": 8787
}
```

## Environment variables

Paths and behaviour can also be set from the environment.

| Variable | Effect |
| --- | --- |
| `CIVICAVATAR_SETTINGS` | Full path of `settings.json` |
| `CIVICAVATAR_DATA_ROOT`, `CIVICAVATAR_ROOT` | Data root (`ROOT` is a short alias) |
| `CIVICAVATAR_MODELS_DIR` | Models folder |
| `CIVICAVATAR_TOOLS_DIR` | Tools folder |
| `CIVICAVATAR_GUFO_DIR` | Gufo program folder |
| `CIVICAVATAR_ENVS_DIR` | Python environments folder |
| `CIVICAVATAR_APP_DIR` | Python helpers folder |
| `CIVICAVATAR_UI_DIR` | Built UI folder |
| `CIVICAVATAR_BACKGROUNDS_DIR` | Backgrounds folder |
| `CIVICAVATAR_MATTING_DIR` | Matting folder used by the add-on |
| `CIVICAVATAR_RVM_ADDON_DIR` | The RVM cutout add-on folder |
| `CIVICAVATAR_LATENTSYNC_DIR` | LatentSync source folder |
| `CIVICAVATAR_ALIGNER_DIR` | Aligner model folder |
| `CIVICAVATAR_FLASHHEAD_REPO` | FlashHead source folder |
| `CIVICAVATAR_FLASHHEAD_PYTHON` | FlashHead Python |
| `CIVICAVATAR_LATENTSYNC_PYTHON` | LatentSync Python |
| `CIVICAVATAR_ALIGNER_PYTHON` | Aligner Python |
| `CIVICAVATAR_FFMPEG_DIR` | Folder holding `ffmpeg.exe` and `ffprobe.exe` |
| `CIVICAVATAR_PORT` | Local HTTP port (default 8787) |
| `CIVICAVATAR_GUFO_PORT` | Gufo TTS port (default 18891) |
| `CIVICAVATAR_GUFO_ASR_PORT` | Gufo ASR port |
| `CIVICAVATAR_OLLAMA_URL` | Ollama base URL (default `http://127.0.0.1:11434`) |
| `CIVICAVATAR_ALLOWED_ORIGINS` | Extra origins the API guard allows, comma separated |
| `CIVICAVATAR_PHOTO_ENGINE` | `hybrid` (default), `latentsync` or `flashhead` |
| `CIVICAVATAR_UPDATE_URL` | Override the release URL the update check asks |
| `CIVICAVATAR_DEBUG_PATHS` | `1` adds resolved paths to `GET /api/health` |
| `CIVICAVATAR_FFMPEG`, `CIVICAVATAR_FFPROBE` | Set by the app for its Python children |
| `CIVICAVATAR_CLAUDE_CMD`, `CIVICAVATAR_CODEX_CMD`, `CIVICAVATAR_GEMINI_CMD`, `CIVICAVATAR_AGY_CMD` | Replace a cloud Writer program (tests and custom installs) |

## Folders

Under the data folder:

| Folder | Holds |
| --- | --- |
| `state\civicavatar.db` | The SQLite job database |
| `profiles\<id>\` | One presenter: `portrait.png`, `portrait_16x9.png`, `portrait_16x9.json`, `voice_ref_calm.wav` and `.txt`, optional `voice_ref_best.wav`, `twin_footage.mp4`, `display_name.txt` |
| `private-outputs\studio\` | Finished `.mp4`, `.srt`, `.vtt`, `.wav`, per-job work folders and a part-rendered MKV on failure |
| `logs\studio\<job>.log` | One log per job |
| `backgrounds\` | Background images and videos |
| `models\` | Weights, including `gufo\`, `matting\`, `facedet\`, `SoulX-FlashHead-1_3B\`, `wav2vec2-base-960h\` |
| `tools\` | `ffmpeg\bin`, `gufo\`, engine source, `addons\rvm-cutout\` |
| `envs\` | `flashhead\`, `latentsync\`, `aligner\` |
| `engine-tests\` | Output of the Engines page test buttons |

## Setup manifest, hash and resume

- `setup/manifest.json` is compiled into the app, so the Setup page and the
  manifest cannot disagree.
- Each item names a source URL, destination, SHA-256 and size.
- Downloads go to `<dest>.part` one at a time.
- A dropped connection is retried three times with a growing delay.
- An existing `.part` file is resumed with an HTTP `Range` request.
- The SHA-256 is computed while writing. A mismatch deletes the `.part` file
  and fails that item.
- A good file is renamed into place; archives are extracted to a temporary
  folder and moved.
- A `<dest>.sha256ok` marker records size and modified time so later loads do
  not re-hash large files.
- Items from `civicavatar-release` use the release download base and are marked
  `skipped` ("Not published yet") if the asset does not exist.

See [SETUP.md](SETUP.md) for the item list and the exact API routes.

## Sealed Python environments

The three engine environments are rebuilt from lock files, not from the
system Python:

- `setup/build_envs.ps1 -Engine <engine>` creates the base CPython 3.13.5
  interpreter and that engine's packages.
- Packages come from `setup/locks/<engine>-amd.txt`, installed with the
  environment's own Python and `pip --no-deps --require-hashes`.
- `include-system-site-packages = false` and `PYTHONNOUSERSITE=1` keep
  packages from leaking in from the system or the per-user site.
- `setup/pins.json` records the download URLs.

The FlashHead and LatentSync environments use the ROCm torch stack; the aligner
environment uses CPU torch.

## FFmpeg

- The app and the Python helpers call FFmpeg by full path.
- Resolution order: `CIVICAVATAR_FFMPEG_DIR`, then `<tools>\ffmpeg\bin`, then
  the bare `ffmpeg` on `PATH` with a warning.
- The setup build is a GPL-3.0-or-later full build, called as a separate
  executable.

## The RVM cutout add-on

- RobustVideoMatting is GPL-3.0. It ships as a separate GPL-3.0 add-on in
  `addons/rvm-cutout/`, with its own `LICENSE` and `README.md`.
- The Apache-2.0 app never imports RVM code. It starts `rvm_cutout.py` as a
  separate program and passes file paths as arguments and environment
  variables.
- The add-on is available when `rvm_cutout.py` and at least one weight file
  (`rvm_resnet50.pth` or `rvm_mobilenetv3.pth`) are present.
- Without it, photo jobs with a non-room background show "Background cutout is
  not installed. Install it on the Setup page." and the Make a video page's
  backdrop choices are hidden.

## Local API

The API listens on `127.0.0.1` only and is guarded against web pages. The
guard answers **403** when an `Origin` is present and not allowed, when `Host`
is not a loopback name (DNS rebinding), or when `Sec-Fetch-Site: cross-site`
is present. Requests with no `Origin`, `Host` or `Sec-Fetch-Site`, as curl and
the MCP server send, pass.

Routes, bodies and examples are in [API.md](API.md). The short version:

- Health and settings: `GET /api/health`, `GET/PUT /api/settings`,
  `GET /api/update`.
- Presenters: `GET /api/profiles`, `POST /api/profiles/import`,
  `POST /api/profiles/:id/footage`, `POST /api/profiles/:id/voice-sample`.
- Backgrounds: `GET /api/backgrounds`, `POST /api/backgrounds/upload`.
- Videos: `POST /api/jobs`, `GET /api/jobs`, `GET /api/jobs/:id`,
  `POST /api/jobs/:id/cancel`, `DELETE /api/jobs/:id`, plus the `video`,
  `audio`, `thumb`, `captions.srt`, `captions.vtt` and `logs` routes.
- Scripts: `POST /api/script/draft`, `POST /api/script/translate`.

## MCP server

`civic-avatar.exe mcp` speaks the Model Context Protocol over stdio and calls
the running app's local API. It starts no server, worker, window or browser.
Set the port with `--port N`, else `CIVICAVATAR_PORT`, else `8787`.

```json
{
  "mcpServers": {
    "civicavatar": {
      "command": "C:\\path\\to\\civic-avatar.exe",
      "args": ["mcp", "--port", "8787"]
    }
  }
}
```

Tools: `list_presenters`, `list_backgrounds`, `make_video`, `job_status`,
`job_result`, `cancel_job`. Every result is text; media is never sent. See
[MCP.md](MCP.md).

## Update check

- Off by default. Turn it on with **Check for new versions** on the Setup page
  (`PUT /api/settings`).
- When on, the app asks GitHub for the newest release tag once; the answer is
  cached in memory for 24 hours.
- It sends no cookies and nothing about the person, uses a fixed User-Agent and
  a 5 second timeout.
- `GET /api/update?force=1` re-checks now (the **Check now** button).
- Errors still answer 200 with a plain sentence and `newer: false`.

## Logs

- Per job: `logs\studio\<job>.log` in the data folder, also readable from
  `GET /api/jobs/:id/logs` (last 12000 characters).
- Warm worker stderr goes to `logs\studio\flashhead_worker_stderr.log` and
  `logs\studio\latentsync_worker_stderr.log`; the tail is copied into the job
  log on failure.
- The app prints its resolved paths at startup and logs them when
  `CIVICAVATAR_DEBUG_PATHS=1`.

## Known issues in 1.0.0

These will be fixed in 1.0.1. Neither stops you from making videos.

- **Silent uninstall still shows a message.** `unins000.exe /VERYSILENT /SUPPRESSMSGBOXES`
  removes the app, then shows the "CivicAvatar Studio has been removed" box and waits for
  **OK**. A script that uninstalls the app must close that box.
- **A `settings.json` with a byte order mark is ignored.** If the file starts with a UTF-8
  byte order mark (BOM, three hidden bytes that Windows PowerShell 5 `Set-Content -Encoding utf8`
  and some editors add), the app prints a warning and uses the built-in defaults instead. Save
  the file as UTF-8 without a BOM, for example with Notepad on Windows 11 or with
  `[IO.File]::WriteAllText(path, text)` in PowerShell.

## Building from source

Requirements: Rust (stable), pnpm and Node 20 or later, and Inno Setup 6 or
later (`iscc` on `PATH`).

```powershell
# 1. Build the UI
cd ui
pnpm install --frozen-lockfile
pnpm build

# 2. Build the server
cd ..\rust-app
cargo build --release

# 3. Build the release assets and installer
cd ..
pwsh -File installer/build-release.ps1 -Version 1.0.0
```

`installer/build-release.ps1` stages the exe, the UI build, the runtime Python
helpers, the setup files, `LICENSE`, `NOTICE` and `README.txt`, then builds
`CivicAvatar-Studio-Setup-1.0.0.exe`, the RVM add-on zip and
`manifest.release.json`. It does not sign the installer and does not write the
checksum file. See [installer/README.md](../installer/README.md).

To run a development build without the installer, keep `civic-avatar.exe`, the
`app` folder and the `ui` folder together and start the exe. It listens on
`http://127.0.0.1:8787`; open `/app/`. Add `--headless` to skip opening a
browser window.

## Running tests

```bash
# Rust
cd rust-app && cargo test --locked

# UI
cd ui && pnpm typecheck && pnpm test && pnpm build

# Python helpers and the add-on
python -m pytest -q
python -m pytest -q addons/rvm-cutout
```

The CI workflow (`.github/workflows/ci.yml`) runs these on Windows and Linux
runners and skips docs-only changes.
