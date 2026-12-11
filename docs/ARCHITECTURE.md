# CivicAvatar Studio architecture

This page shows how the parts fit together and how a video is made. Every
diagram was checked against the code named under it.

## Components

| Part | Where | Role |
| --- | --- | --- |
| React UI | `ui/` | The four pages: Make a video, Engines, Sign-ins, Setup |
| Rust server | `rust-app/` | Axum HTTP server, job queue, GPU worker, setup downloader, MCP server |
| Python helpers | `app/` | Warm FlashHead and LatentSync workers, alignment and captions, portrait framing, voice pick |
| Gufo | downloaded at setup | Local voice (Qwen3-TTS) and ears (Qwen3-ASR) servers |
| SoulX-FlashHead | downloaded at setup | Face motion from a portrait and audio |
| LatentSync 1.5 | downloaded at setup | Lip-sync pass |
| Qwen3-ForcedAligner | downloaded at setup | Word timestamps for captions |
| RVM cutout add-on | downloaded at setup | Person cut-out, separate GPL-3.0 program |
| FFmpeg / ffprobe | downloaded at setup | Muxing, stills, audio, captions, probes |
| Ollama | separate user install | Optional local Writer |
| SQLite | `<data folder>\state\civicavatar.db` | Job records |

## (a) System overview

```mermaid
flowchart TD
    BROWSER["Browser at 127.0.0.1:8787/app"] -->|"HTTP, same origin"| SERVER["civic-avatar.exe (Rust)"]
    MCP["MCP client (stdio)"] -->|"civic-avatar.exe mcp"| MCPPROC["MCP server (same exe)"]
    MCPPROC -->|"local API"| SERVER
    OTHER["curl, scripts"] -->|"local API"| SERVER
    SERVER -->|"queue and run"| WORKER["GPU worker (one job at a time)"]
    WORKER -->|"stdin/stdout"| FH["warm_flashhead_worker.py"]
    WORKER -->|"stdin/stdout"| LS["warm_latentsync_worker.py"]
    WORKER -->|"CLI"| GUFO["gufo.exe (TTS, ASR)"]
    WORKER -->|"separate process"| CUT["rvm_cutout.py (add-on)"]
    WORKER -->|"CLI"| FF["ffmpeg / ffprobe"]
    WORKER -->|"CLI"| ALIGN["twin_core.py align (CPU)"]
    SERVER -->|"optional"| OLLAMA["Ollama (Ollama on this PC)"]
    SERVER --> DB["SQLite job DB"]
    WORKER --> FILES["Data folder: profiles, private-outputs, logs"]
```

Source: `rust-app/src/main.rs` (routes and router), `worker.rs` (`GpuWorker`,
`GPU_LOCK`), `avatar.rs` (`WarmFlashHeadRunner`), `twin.rs`
(`WarmLatentSyncRunner`), `tts.rs` (`synthesize_with_gufo`), `mcp.rs`,
`script.rs`.

## (b) Photo avatar pipeline

The default photo engine is `hybrid` (`PhotoEngine::from_env` in
`config.rs`). It renders motion with SoulX-FlashHead, composites the broadcast
frame, then lip-syncs the finished frame with the LatentSync runner. The order
below is the order in `run_photo_hybrid` in `worker.rs`.

```mermaid
flowchart LR
    SCRIPT["Script text"] --> TTS["Gufo Qwen3-TTS voice clone<br/>synthesize_with_gufo"]
    TTS --> MASTER["24 kHz master WAV<br/>16 kHz copy for engines"]
    MASTER --> FH["SoulX-FlashHead motion<br/>WarmFlashHeadRunner.render"]
    FH --> COMP["Composite frame<br/>composite_aspect_ratio"]
    COMP -->|"real_room"| ROOM["Feathered blend into<br/>portrait_16x9.png"]
    COMP -->|"custom background"| RVM["rvm_cutout.py<br/>RVM cutout + layout"]
    ROOM --> LIP["LatentSync lip-sync<br/>WarmLatentSyncRunner.render"]
    RVM --> LIP
    LIP --> CAP{"Captions?"}
    CAP -->|"yes"| BURN["Align script, write SRT/VTT,<br/>burn captions, mux 24 kHz"]
    CAP -->|"no"| MUX["Mux 24 kHz master"]
    BURN --> OUT["Finished MP4"]
    MUX --> OUT
```

There are two other photo engines, chosen with `CIVICAVATAR_PHOTO_ENGINE`:

- `latentsync`: `run_photo_latentsync`. A still video is made from the
  portrait, lip-synced by LatentSync, then composited.
- `flashhead`: the older path in `execute_job`. FlashHead renders motion and
  composites; there is no LatentSync pass.

## (c) Video Twin pipeline

`run_twin_job` in `worker.rs` re-drives an uploaded clip.

```mermaid
flowchart LR
    FOOT["twin_footage.mp4"] --> PLAN["build_segment_plan<br/>(forward, then ping-pong)"]
    AUDIO["16 kHz audio"] --> PLAN
    PLAN --> SEG["make_segment<br/>1920x1080, 25 fps"]
    SEG --> LS["LatentSync 1.5<br/>WarmLatentSyncRunner.render"]
    LS --> DEC{"Captions?"}
    DEC -->|"yes"| CAPS["twin_core.py align,<br/>burn captions, mux"]
    DEC -->|"no"| MUX["mux_audio"]
    CAPS --> OUT["Finished MP4"]
    MUX --> OUT
```

Source: `rust-app/src/twin.rs` (`build_segment_plan`, `make_segment`,
`caption_video`, `mux_audio`, `WarmLatentSyncRunner::render`), `worker.rs`.

## (d) Setup download sequence

The Setup page shows checks and a plan, starts a run, and polls progress. The
downloader writes one item at a time, resumes with a Range request, checks the
SHA-256 while writing, and renames a verified file into place.

```mermaid
sequenceDiagram
    participant UI as Setup page
    participant API as Rust API
    participant DL as setup::run_job
    participant SRC as Public source
    UI->>API: GET /api/setup/checks
    API-->>UI: four checks
    UI->>API: GET /api/setup/plan
    API-->>UI: items and present state
    UI->>API: POST /api/setup/start
    API->>DL: spawn run_job
    loop each item
        DL->>SRC: GET file (Range from .part)
        SRC-->>DL: bytes
        DL->>DL: write .part, hash while writing
        alt hash matches
            DL->>DL: rename into place, write .sha256ok
        else hash mismatch
            DL->>DL: delete .part, mark failed
        end
    end
    UI->>API: GET /api/setup/status (once a second)
    API-->>UI: progress for every item
    UI->>API: POST /api/setup/cancel (optional)
```

Source: `rust-app/src/setup.rs` (`run_job`, `download_to_part`,
`present_state`, `run_checks`), `ui/src/pages/Setup.tsx`. See
[SETUP.md](SETUP.md).

## (e) Job states

```mermaid
stateDiagram-v2
    [*] --> QUEUED: POST /api/jobs
    QUEUED --> RUNNING: worker picks it up
    QUEUED --> CANCELLED: cancel before start
    RUNNING --> SUCCEEDED: video written
    RUNNING --> FAILED: error
    RUNNING --> CANCELLED: cancel
    RUNNING --> INTERRUPTED: app restarted
    SUCCEEDED --> [*]
    FAILED --> [*]
    CANCELLED --> [*]
    INTERRUPTED --> [*]
```

- Statuses are `QUEUED`, `RUNNING`, `SUCCEEDED`, `FAILED`, `CANCELLED` and
  `INTERRUPTED` (`rust-app/src/db.rs`).
- On startup, any job left `RUNNING` becomes `INTERRUPTED` with the stage
  "Interrupted on restart" (`db.rs`).
- `cancel` sets a flag and stops the warm workers. A partial MKV over 10 KB is
  kept and the stage says "Cancelled (partial video saved)"
  (`worker.rs`).
- One GPU job runs at a time. Studio jobs and engine tests share `GPU_LOCK`
  (`worker.rs`).
- Every status change also carries a plain-words `stage` and a
  `progress_pct` (`db.rs::update_status`).

## Data flow for a presenter

1. `POST /api/profiles/import` saves the photo as `portrait_16x9.png`, runs
   `app/frame_portrait.py` to crop and frame `portrait.png`, and runs Gufo
   Qwen3-ASR to transcribe the voice reference (`main.rs`).
2. A video job reads the profile folder for the portrait and the picked voice
   reference (`worker.rs`).
3. Finished files land in `private-outputs\studio`, with a log per job in
   `logs\studio` (`config.rs`).
