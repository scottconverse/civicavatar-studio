# CivicAvatar Studio architecture

The Windows launcher starts the Rust application and opens the Studio page at
`/`. The React UI at `/app/` holds Setup, Engines, Sign-ins and Make a video.
Studio jobs, native engines and wrappers run on the same workstation.
The API and the native speech servers use loopback addresses.

| Layer | Implementation | Responsibility |
| --- | --- | --- |
| Desktop entry | `rust-app/src/launcher.rs` | Starts the local studio and opens the browser |
| HTTP and settings | `main.rs`, `config.rs`, `guard.rs` | Routes, configuration, and browser-origin checks |
| Queue | `db.rs`, `worker.rs` | SQLite state, progress, cancellation, and one GPU job at a time |
| Voice | `tts.rs`, `adapters/ears.rs` | OmniVoice synthesis, Gufo fallback synthesis and transcription |
| Video | `avatar.rs`, `twin.rs`, `app/` | FlashHead motion, LatentSync lip-sync, and caption alignment |
| Setup | `setup.rs`, `setup/manifest.json` | Plans, downloads, verifies, and installs components |
| Automation | `mcp.rs` | Stdio tools that call the running local HTTP API |

## System and data boundary

```mermaid
flowchart LR
    UI["Studio and React pages in browser"]
    MCP["MCP adapter over stdio"]
    RS["Rust HTTP server on loopback"]
    JOB["GPU job worker"]
    DB["SQLite settings and jobs"]
    DISK["Local profiles, outputs, and logs"]
    WR["Selected Writer"]
    SRC["Setup download hosts"]
    UI --> RS
    MCP --> RS
    RS --> DB
    RS --> JOB
    RS --> DISK
    JOB --> DB
    JOB --> DISK
    RS -->|"Draft or translate request"| WR
    RS -->|"Setup downloads"| SRC
```

Writer traffic is separate from rendering. The Writer can be local or
explicitly selected from the cloud options. A URL supplied as a drafting source
can cause an outbound fetch. An enabled release check can contact GitHub.

## Voice and audio

Profile import can transcribe the source through Gufo Qwen3-ASR. Rendering reads
the selected reference WAV and its transcript from the profile and splits the
new script into chunks. With Automatic selected, a provider failure triggers
a fresh synthesis attempt with Gufo. An explicit selection uses that provider.

```mermaid
flowchart TD
    INPUT["Reference WAV, transcript, and script"] --> PICK{"Voice choice"}
    PICK -->|"Automatic or explicit OmniVoice"| OMNI["Native OmniVoice server"]
    PICK -->|"Explicit Gufo"| GUFO["Gufo Qwen3-TTS server"]
    OMNI -->|"Automatic and provider failed"| GUFO
    OMNI -->|"Success"| MASTER["FFmpeg joins chunks and masters audio"]
    GUFO -->|"Success"| MASTER
    MASTER --> OUT["24 kHz master and 16 kHz engine copy"]
```

`worker.rs` resolves the saved voice choice. `tts.rs` starts the selected
provider, waits for its local HTTP endpoint, requests each speech chunk and
stops the provider when done. OmniVoice starts on an available loopback port,
loads both Q8_0 files, and registers the WAV and reference text. Gufo receives
the reference when its local server starts. The master WAV accompanies the
video, while the 16 kHz copy is used by lip-sync and alignment.

## Photo avatar and Video Twin

The default photo engine is hybrid. FlashHead renders motion from a portrait,
the app composites the broadcast frame, and LatentSync lip-syncs the composite.
The Video Twin mode starts with uploaded footage and repeats sections forward
and backward if the spoken audio is longer than the footage.

```mermaid
flowchart LR
    A["16 kHz audio"] --> FH["FlashHead photo motion"]
    POR["Presenter portrait"] --> FH
    FH --> COMP["Composite own room or RVM backdrop"]
    COMP --> PH["LatentSync on the composition"]
    FOOT["Video Twin footage"] --> SEG["Cut footage to match the audio"]
    A --> SEG
    SEG --> TWIN["LatentSync on the footage"]
    PH --> WANT{"Captions enabled?"}
    TWIN --> WANT
    WANT -->|"Yes"| CAP["Align words, write SRT and VTT, burn captions"]
    WANT -->|"No"| MUX["Mux 24 kHz master"]
    CAP --> MUX
    MUX --> OUT["Finished MP4"]
```

The two alternate photo modes are `latentsync`, which lip-syncs a video made
from the still image before compositing, and `flashhead`, which composites
FlashHead motion directly. See `worker.rs` for the exact render order and
`twin.rs` for segment planning and captions. The FlashHead and LatentSync
runners reuse workers and communicate over stdin and stdout.

## Setup and verified downloads

```mermaid
sequenceDiagram
    participant UI as Setup page
    participant API as Rust API
    participant DL as Installation task
    participant SRC as Download host
    UI->>API: Read plan and checks
    UI->>API: Start download
    API->>DL: Start the selected items in manifest order
    loop Each download item
        DL->>SRC: GET with Range when resuming
        SRC-->>DL: File bytes
        DL->>DL: Save partial file and verify SHA 256
        alt Verified archive
            DL->>DL: Extract expected files and install
        else Verified file
            DL->>DL: Move file into its destination
        else Invalid data
            DL->>DL: Record failure
        end
    end
    UI->>API: Read progress
    UI->>API: Refresh engine readiness after completion
```

The 7-Zip tool and the VoiceStudio package are read as archives. The runtime
extractor copies the native speech server and companion DLLs and checks the
expected inventory. The base model and tokenizer land in the models folder.
Gufo remains in the same download plan. See [Setup reference](SETUP.md).

## Queue and recovery

```mermaid
stateDiagram-v2
    [*] --> QUEUED: Submitted
    QUEUED --> RUNNING: Worker starts
    QUEUED --> CANCELLED: Cancel while queued
    RUNNING --> SUCCEEDED: Output ready
    RUNNING --> FAILED: Processing error
    RUNNING --> CANCELLED: Processing stops
    RUNNING --> INTERRUPTED: Studio restarts
    FAILED --> SUCCEEDED: Recover partial video
    CANCELLED --> SUCCEEDED: Recover partial video
```

The SQLite row persists job state, stage text, progress, and output paths.
Setup downloads have a separate installation task. Engine tests and
studio jobs that use the GPU share a lock. Cancellation sets a flag and stops
the warm video workers. A job can leave partial video for the recovery API.

[Manual contents](MANUAL.md) · [Technical guide](TECHNICAL-GUIDE.md)
