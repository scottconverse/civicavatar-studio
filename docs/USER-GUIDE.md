# CivicAvatar Studio user guide

CivicAvatar Studio makes videos of a presenter speaking a script you supply.
It runs the voice and video engines on your Windows PC. Use presenter material
and a voice you have permission to use.

## Install and download the engines

You need Windows 11 x64 and an AMD Ryzen AI Max system with Radeon 8060S-class
graphics (`gfx1151`). Download `CivicAvatar-Studio-Setup-1.1.2.exe` from the
[release page](https://github.com/scottconverse/civicavatar-studio/releases/tag/v1.1.2).
Run the installer for your Windows account, then open **CivicAvatar Studio**
from the Start menu.

The app opens in Studio. Choose **Setup & engines** to check the graphics card and disk
space shown, then choose **Start download**. Setup retrieves the voice and
video engines, models, and tools and verifies the downloaded files. It installs
OmniVoice and Gufo together. The **Ready** label identifies installed parts.
If you stop a download, choose **Start download** later to resume a partial
file. Setup downloads about 45 GB and asks for about 68 GB of free disk space
before it starts. The disk space figure includes spare room and space for the
optional local Writer model, which Setup does not download.
Internet access is needed to download them. Voice cloning and rendering run
locally once their inputs are in place.

## Create a presenter

Open **Presenters & Capture** from Studio. Choose **Create New Presenter**,
enter the name, then record or import a portrait and voice sample. Save the profile. A sharp front-facing photo with even lighting and
visible eyes works well. Give the head some room and keep other faces out of
the shot.

A presenter needs a voice reference before it can speak. Add a short, clean
recording with the photo. Speak at a natural pace and record in a quiet room
without music or echo. A few complete sentences are a useful starting point.
The app extracts the audio when you supply a video file.

Under **Engines**, leave **Voice** on **Automatic** to use OmniVoice first.
Gufo takes over if OmniVoice is unavailable or fails to generate speech. You
can also select one provider explicitly and use its **Test** button. Gufo is
the separate **Ears** engine for transcription.

## Make the video

1. Select the presenter in **Studio**. The presenter list marks profiles with
   saved footage as **footage ready**.
2. Choose **Photo avatar** to animate a portrait or **Video Twin** to give a
   video clip a new script. Studio reuses the footage saved with the presenter.
   For a presenter who has none, use **Add presenter footage** to import an MP4.
3. Enter the script and choose the language. In Video Twin, use
   **Include captions** to burn in captions and export SRT and VTT files.
4. Use **Preview Voice** to hear the read or **Make Video** to start the render.
   The monitor and **Media Library** show the result and its status.
5. Photo avatar keeps the original room by default. When the optional RVM add-on
   is available, supported output sizes also offer background replacement.

For Writer drafts and multi-language batches, open **Setup & engines** and
choose **Make a video**. Automatic Writer uses local Ollama. A selected
cloud Writer uses its provider for the draft or translation.

## Find, recover, or remove your work

| What you need | Default location |
| --- | --- |
| Finished videos, audio, and captions | `%LOCALAPPDATA%\CivicAvatar\private-outputs\studio` |
| Presenter photos, voice references, and footage | `%LOCALAPPDATA%\CivicAvatar\profiles` |
| Job and engine diagnostics | `%LOCALAPPDATA%\CivicAvatar\logs\studio` |
| Downloaded weights, tools, and Python environments | `models`, `tools`, and `envs` under the data folder |

If a job fails, open its status in **Media Library** to see the stage and
error. If the render left usable frames, **Studio** shows **Recover Partial** for
that job. Choose it to save a partial clip. Scripts can do the same through the
[local API](API.md#post-apijobsidrecover).

To stop a queued or running job, select it in **Media Library**. It opens in
**Studio**, where you can choose **Cancel**.

If Setup reports insufficient space, free space on the data drive before
retrying. If **Video Twin** is unavailable, upload the presenter footage or
choose **Photo avatar**. If the voice engine cannot start, check its readiness
and run its sample under **Engines**.

Uninstall through **Windows Settings → Apps → Installed apps**. Uninstalling
removes the program. Your data, including presenter media, downloads and
outputs, remains in the data folder. Copy anything you want to keep before
removing that folder yourself.

[Manual contents](MANUAL.md) · [Technical guide](TECHNICAL-GUIDE.md)
