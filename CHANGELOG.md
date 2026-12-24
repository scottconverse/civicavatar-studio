# Changelog

User-visible changes to CivicAvatar Studio.

## 1.1.3 - 2026-12-24

- Setup no longer counts the optional Ollama model in the free disk space it
  asks for. Setup does not download that model. The check now asks for about
  48 GB, down from about 67 GB.

## 1.1.2 - 2026-12-21

- The Studio code blends the reconstructed mouth mask inward before compositing,
  softening the mouth seam while leaving model weights and settings alone.

## 1.1.1 - 2026-12-20

- The Windows launcher opens Studio consistently, even while the app is running.
- Studio creates both Photo Avatars and Video Twins. It identifies presenters
  with saved footage and offers an upload when footage is missing.
- Video Twin shows its own caption control and keeps photo-only background
  and render options out of the way.

## 1.1.0 - 2026-12-20

- Automatic voice cloning uses OmniVoice first. Gufo is the voice fallback and
  continues to transcribe presenter recordings. Both voice engines can be
  selected and tested in Engines.
- Setup downloads and verifies the OmniVoice server and both Q8_0 weights.
  Engine readiness refreshes when Setup finishes.
- The installer includes the Video Twin mask and the user, technical, and
  architecture manuals. Silent uninstall runs without a confirmation dialog
  and keeps presenter data.
- The landing page and README describe the current workflows and Windows
  hardware requirements.

## 1.0.0 - 2026-12-11

### Video

- Make a talking-presenter video from a photo, a short voice sample and a
  script, entirely on a local AMD Ryzen AI Max PC.
- Photo avatar: SoulX-FlashHead renders face motion, then a LatentSync pass
  fixes the lip-sync.
- Video Twin: re-drive the mouth in an uploaded clip of the presenter while
  keeping the original footage.
- Nine languages: English, Spanish, French, German, Portuguese, Italian,
  Chinese, Japanese and Korean.
- Aspect ratios: 16:9, 1:1 and 9:16.
- Backgrounds: keep your own room, or place the presenter on a studio backdrop,
  a custom image, a slide or a looping video, in the center or
  picture-in-picture. Cutout uses the optional RVM add-on.
- Captions: burn captions into the video and save `.srt` and `.vtt` files.
- Audio: speaking pace, loudness levelling and breath trimming.
- Several videos queue and render one at a time, with progress and a plain
  status line.

### Presenters and script

- Create a presenter from a name, a photo and an optional voice sample. The
  app frames the face and transcribes the voice sample locally.
- Write a script yourself, or have a Writer draft it from a topic, a web page
  link or your notes at 30 seconds, 1 minute or 2 minutes.
- Translate a script into the other eight languages, and edit each translation
  before rendering.

### Engines and hardware

- Engines page: pick the engine for Writer, Voice, Face and Ears, and run a
  test on each local engine.
- Automatic picks local engines only. Cloud writers, when installed, are
  chosen by hand only.
- Local voice and ears with Gufo (Qwen3-TTS and Qwen3-ASR).
- Optional local Writer with Ollama.

### Setup and operation

- In-app Setup page downloads every engine, model and tool from its public
  source, checks the SHA-256, and resumes an interrupted download.
- Pre-checks for Windows 11, graphics card and driver, free disk space and
  Ollama.
- Per-user installer with no admin prompt. Uninstalling keeps your data.
- Large text sizes, keyboard-friendly controls and status badges.
- Local HTTP API on `127.0.0.1` with a guard against web pages.
- MCP server (`civic-avatar.exe mcp`) so a local AI client can make videos.
- Optional update check, off by default.

### Compatibility

- Windows 11 on AMD Ryzen AI Max (Radeon 8060S class, `gfx1151`) only in this
  release.
- Apache-2.0 licence. The optional RVM cutout add-on is a separate GPL-3.0
  package.

### Known issues

- A silent uninstall (`/VERYSILENT /SUPPRESSMSGBOXES`) still shows the
  "CivicAvatar Studio has been removed" message and waits for OK.
- A `settings.json` that starts with a UTF-8 byte order mark is ignored; the
  app warns and uses its defaults. Save the file as UTF-8 without a BOM.
