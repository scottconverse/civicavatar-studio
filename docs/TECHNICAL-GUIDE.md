# CivicAvatar Studio technical guide

The Windows release installs per user. Its Rust process serves Studio at
`http://127.0.0.1:8787/` and the Setup and Engines pages at
`http://127.0.0.1:8787/app/`. A separate launcher opens Studio. The manual
covers everyday use in the [user guide](USER-GUIDE.md) and process boundaries in
[architecture](ARCHITECTURE.md).

## Configure a workstation

The default configuration file is `%LOCALAPPDATA%\CivicAvatar\settings.json`.
Set `CIVICAVATAR_SETTINGS` to use a different file. Save it as UTF-8 without a
BOM. Environment variables override file keys. Missing settings use the
portable defaults. Use absolute paths for folder overrides.

```json
{
  "data_root": "E:\\CivicAvatarData",
  "port": 8787
}
```

| Key | Default | What it sets |
| --- | --- | --- |
| `data_root` | `%LOCALAPPDATA%\CivicAvatar` | The folder all other data folders hang from |
| `models_dir` | `<data_root>\models` | Model weights |
| `tools_dir` | `<data_root>\tools` | FFmpeg, OmniVoice, Gufo, engine source, the RVM add-on |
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

## Environment overrides

| Variable | Effect |
| --- | --- |
| `CIVICAVATAR_SETTINGS` | Full path of `settings.json` |
| `CIVICAVATAR_DATA_ROOT`, `CIVICAVATAR_ROOT` | Data root (`ROOT` is a short alias) |
| `CIVICAVATAR_MODELS_DIR` | Models folder |
| `CIVICAVATAR_TOOLS_DIR` | Tools folder |
| `CIVICAVATAR_OMNIVOICE_BIN` | Full path to the native Windows speech server |
| `CIVICAVATAR_OMNIVOICE_MODELS_DIR` | Folder with both Q8_0 GGUF files |
| `CIVICAVATAR_OMNIVOICE_BACKEND` | Optional GGML device override, such as `Vulkan0` or `CPU` |
| `CIVICAVATAR_RELEASE_BASE` | Override the base URL for release-host assets |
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

## Voice, rendering, and setup

Automatic voice selection tries OmniVoice, then Gufo. A choice made explicitly
under **Engines** targets that provider. The separate Ears job uses Gufo ASR.
The normal OmniVoice binary lives at
`<tools>\omnivoice\tts-server-windows-x86_64.exe` with its companion DLLs.
Keep `omnivoice-base-Q8_0.gguf` and `omnivoice-tokenizer-Q8_0.gguf` together
under `<models>\omnivoice`. The job log records the engines that were attempted.

The supported installer and Setup flow target Windows 11 x64 on AMD Radeon
8060S-class graphics. The sealed FlashHead and LatentSync environments use
ROCm, and the forced aligner uses CPU Torch. A separate Video Twin exercise on
an RTX 5060 Ti used manually provisioned CUDA LatentSync and Vulkan OmniVoice.
That exercise does not extend the installer or Setup hardware support.

The Rust build embeds `setup/manifest.json`. The downloader checks each
package's SHA-256, writes downloads to `.part` files, and uses HTTP Range to
resume. For OmniVoice it extracts only the speech runtime and libraries and
installs the model pair separately. It keeps a size-and-mtime marker for
verified large files. Assets hosted in the release use the current version
in their URL. See [the manifest guide](SETUP.md).

The sealed Python environments are created by `setup/build_envs.ps1`, which
bootstraps CPython 3.13.5 and installs packages from
`setup/locks/<engine>-amd.txt` with `--no-deps --require-hashes`.
FFmpeg and ffprobe resolve from `CIVICAVATAR_FFMPEG_DIR`, then
`<tools>\ffmpeg\bin`, then PATH. The separate RVM add-on enables photo
background cutout when its script and at least one supported weight are present.

## Data, logs, and recovery

| Location under the data root | Contents |
| --- | --- |
| `state\civicavatar.db` | Job records, saved engine choices and app settings |
| `profiles\<id>` | Portraits, reference WAVs and transcripts, and Video Twin footage |
| `private-outputs\studio` | MP4, WAV and caption outputs, partial video, and per-job work folders |
| `logs\studio` | Job logs and warm worker stderr |
| `engine-tests` | Built-in engine test output |
| `models`, `tools`, `envs` | Downloadable weights, executables and Python environments |

Use `GET /api/jobs/:id/logs` for the job log tail. Inspect the per-job work
folder when a provider fails to initialize. `CIVICAVATAR_DEBUG_PATHS=1` includes
resolved paths in `GET /api/health`. Back up the data folder with the app closed
to keep the SQLite records and output paths together.

## Automate locally

The API checks browser-origin, Host and fetch metadata where present. It binds
to loopback. The [HTTP API reference](API.md) describes the accepted inputs and
the response body for queueing, cancelling, and recovering jobs. The update
check is off by default. When enabled it checks the public GitHub release and
caches the response for 24 hours.

Use `civic-avatar.exe mcp` to expose the running application's local API over
stdio. Set `--port N` to match the app, or use the default 8787. The MCP adapter
starts no rendering server and returns text and local paths. See [MCP setup
and examples](MCP.md).

## Build and verify

Use stable Rust, Node 20 or later, pnpm, PowerShell 7, and Inno Setup 6 or later.
Install UI dependencies from `ui` with `pnpm install --frozen-lockfile`. From
the repository root, build the installer and release assets from a committed
tree with the following command.

```powershell
pwsh -File installer/build-release.ps1
```

The script reads the application version from Cargo, stages the runtime, and
builds the per-user installer. It also assembles the versioned Setup downloads.
See the [installer guide](../installer/README.md) for staged inputs, signing,
and checksum order.

Run Rust tests from `rust-app` with `cargo test --locked`. Run
`pnpm typecheck`, `pnpm test`, and `pnpm build` from `ui`. Run
`python -m pytest -q` from `app` and the cutout tests separately from the
repository root with `python -m pytest -q addons/rvm-cutout` in a suitable
Python environment.

[Manual contents](MANUAL.md)
