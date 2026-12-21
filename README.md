# CivicAvatar Studio

Turn a civic briefing, meeting recap, or community announcement into a
presenter video on your Windows PC. Add a portrait, a voice reference, and a
script. CivicAvatar Studio produces an MP4 with cloned narration and lip-sync,
with captions if you want them.

[Download CivicAvatar Studio 1.1.2](https://github.com/scottconverse/civicavatar-studio/releases/tag/v1.1.2) ·
[Visit the website](https://scottconverse.github.io/civicavatar-studio/) ·
[Read the manual](docs/MANUAL.md)

## Make a presenter video

1. Run the Windows installer and open **CivicAvatar Studio** from the Start menu.
2. In **Setup**, check the graphics card and disk space, then choose **Start download**.
3. In **Make a video**, create a presenter with a photo and voice sample you have permission to use.
4. In **Studio**, choose **Photo avatar** to animate a portrait or **Video Twin** to use a presenter's saved clip or upload an MP4.
5. Add your script, choose captions if needed, and press **Make video**. Play the finished clip under **Your videos**.

## What runs on your PC

OmniVoice is the default voice-cloning engine. Gufo handles transcription and
provides fallback cloning. The photo pipeline renders motion from a portrait.
Video Twin uses footage you provide. Both can write caption files alongside
the MP4.

During lip-sync, the Studio code blends the reconstructed mouth mask inward
before compositing, leaving model weights and settings alone.

The installer targets Windows 11 x64 on AMD Ryzen AI Max with Radeon 8060S-class
graphics (`gfx1151`). Setup downloads and verifies the model and engine files,
so check its disk estimate before starting. Rendering is local after the
downloads. Drafting and translation are optional. Choosing a cloud Writer sends
the text for that Writer task to its provider.

```mermaid
flowchart LR
    Input["Presenter and script"] --> Studio["CivicAvatar Studio"]
    Studio --> Voice["OmniVoice or Gufo"]
    Voice --> Photo["Photo avatar"]
    Voice --> Twin["Video Twin"]
    Photo --> Output["MP4 and optional captions"]
    Twin --> Output
```

## Documentation

| Start here | Find |
| --- | --- |
| [User guide](docs/USER-GUIDE.md) | Install, make a presenter, render video, and find your files |
| [Technical guide](docs/TECHNICAL-GUIDE.md) | Paths, engine settings, local automation, and builds |
| [Architecture](docs/ARCHITECTURE.md) | Voice and video pipelines, Setup, and job states |
| [Setup reference](docs/SETUP.md) | Downloads, integrity checks, and installation paths |
| [API](docs/API.md) · [MCP](docs/MCP.md) | Local integration |
| [Components](docs/COMPONENTS.md) · [Changelog](CHANGELOG.md) | Dependencies and release changes |

CivicAvatar Studio uses the [Apache License 2.0](LICENSE). Downloaded runtimes
and models carry their own terms. See [NOTICE](NOTICE) and the
[component inventory](docs/COMPONENTS.md).
