# CivicAvatar Studio

[![Release](https://img.shields.io/badge/release-1.0.0-blue)](https://github.com/scottconverse/civicavatar-studio/releases/tag/v1.0.0)
[![Licence](https://img.shields.io/badge/licence-Apache--2.0-green)](LICENSE)

CivicAvatar Studio makes talking-presenter videos on your own Windows PC. You
give it a photo of a presenter, a short voice sample and a script; it speaks
the script in that voice, animates the face and saves a finished video with
optional captions. Everything runs locally: your photos, voices and clips never
leave the computer, and no paid API or cloud service is needed.

**[Download for Windows](https://github.com/scottconverse/civicavatar-studio/releases/tag/v1.0.0)** ·
**[Website](https://scottconverse.github.io/civicavatar-studio/)** ·
**[User guide](docs/USER-GUIDE.md)**

## Who it is for

Towns, newsrooms, civic groups and anyone who needs a short spoken update
without a camera crew, a studio or a subscription. It is free and open source,
built as a local alternative to hosted avatar services.

## Features

- **Photo avatar.** A still photo of a presenter becomes a talking head, with
  local lip-sync and optional captions.
- **Video Twin.** Upload a short clip of the presenter talking; the app
  re-drives the mouth to say new words while keeping the original footage.
- **Your own voice.** A short voice sample lets the app speak new scripts in
  that voice. Nine languages are offered in the Make a video page: English,
  Spanish, French, German, Portuguese, Italian, Chinese, Japanese and Korean.
- **Backgrounds.** Keep your own room, or cut the presenter out and place them
  on a studio backdrop or an image or video you upload. Cutout needs the
  optional RVM add-on.
- **Captions.** Writes `.srt` and `.vtt` files and can burn captions into the
  video.
- **Script writing (optional).** A local Ollama model can draft or translate
  the script. Cloud writers you already signed in to are also offered, picked
  by hand only.
- **Automation.** A local API and an MCP server let other tools queue videos.

## Requirements

- Windows 11.
- An AMD Ryzen AI Max processor with a Radeon 8060S class graphics card
  (`gfx1151`). Version 1.0 supports this AMD hardware only.
- About 66 GB of downloads, including the optional local Writer model.
- Internet access once, to download the parts. After that the app works
  offline.

The installer does not bundle the engines or models. The Setup page downloads
each part from its public source and checks it. See [docs/SETUP.md](docs/SETUP.md).

## Quick start

1. Download `CivicAvatar-Studio-Setup-1.0.0.exe` from the
   [release page](https://github.com/scottconverse/civicavatar-studio/releases/tag/v1.0.0)
   and run it. It installs for the current user and asks for no admin password.
2. Start **CivicAvatar Studio** from the Start menu. It opens in your browser
   and shows the **Setup** page.
3. On Setup, read the checks, then press **Start download**. This takes a while
   and can be paused and resumed.
4. Open **Make a video**, enter a name, a photo and an optional voice sample,
   and press **Create presenter**.
5. Write the script, choose the look and press **Make video**. The finished
   clip appears under **Your videos**.

## Guides

- [User guide](docs/USER-GUIDE.md): for everyone, plain English.
- [Technical guide](docs/TECHNICAL-GUIDE.md): settings, folders, the API, MCP,
  building from source.
- [Architecture](docs/ARCHITECTURE.md): components, pipelines and job states.
- [Local API](docs/API.md) and [MCP server](docs/MCP.md).
- [Setup and downloads](docs/SETUP.md).
- [Components and licences](docs/COMPONENTS.md).
- [Changelog](CHANGELOG.md).

## How it fits together

```mermaid
flowchart LR
    UI["Browser UI<br/>(Make a video, Engines, Setup)"] --> APP["civic-avatar.exe<br/>Rust server"]
    APP --> VOICE["Gufo<br/>voice and ears"]
    APP --> FACE["SoulX-FlashHead<br/>and LatentSync"]
    APP --> CUT["RVM cutout add-on<br/>(optional)"]
    APP --> FF["FFmpeg"]
    APP --> OLL["Ollama<br/>(optional Writer)"]
    APP --> FILES["Data folder<br/>presenters, clips, logs"]
```

## Known issues

Two small issues in 1.0.0 affect technical users only: a silent uninstall
still shows a "removed" message, and a `settings.json` saved with a byte order
mark is ignored. Details and workarounds are in the
[technical guide](docs/TECHNICAL-GUIDE.md#known-issues-in-100). Both will be
fixed in 1.0.1.

## Licence

CivicAvatar Studio is released under the [Apache License 2.0](LICENSE). The
optional RVM cutout add-on is a separate GPL-3.0 package and is not part of the
Apache-2.0 program. Third-party parts and their licences are listed in
[NOTICE](NOTICE) and [docs/COMPONENTS.md](docs/COMPONENTS.md).

## Third-party parts

The app downloads and starts open-source components rather than bundling them.
Their names, versions, sizes, sources and licences are in
[docs/COMPONENTS.md](docs/COMPONENTS.md) and [NOTICE](NOTICE).
