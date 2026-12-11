# CivicAvatar Studio user guide

CivicAvatar Studio makes a video of a presenter speaking a script you write.
It runs on your own Windows PC. Your photos, voices and videos stay on that
computer and are not uploaded anywhere.

## 1. Install

1. Go to the
   [release page](https://github.com/scottconverse/civicavatar-studio/releases/tag/v1.0.0)
   and download `CivicAvatar-Studio-Setup-1.0.0.exe`.
2. Run the file. It installs for the current user and does not ask for an
   administrator password.
3. The installer offers a Start menu shortcut named **CivicAvatar Studio**. A
   desktop shortcut is optional.

Windows may show a "Windows protected your PC" message because the installer is
new. Choose **More info**, then **Run anyway**.

## 2. First run and Setup

Start **CivicAvatar Studio** from the Start menu. It opens a page in your
browser and shows the **Setup** tab until the engines and models are present.

The Setup page shows four checks:

- **Windows 11**.
- **Graphics card** and its driver version. Version 1.0 needs an AMD Ryzen AI
  Max with a Radeon 8060S class card.
- **Free space** on the drive that holds your data.
- **Ollama**, if it is installed. This is only needed for the optional local
  script writer.

Below the checks is the list of parts to download. Press **Start download**.

- The download is large, about 66 GB in all, so give it time. A fast
  connection still needs a while.
- You can press **Cancel** and later **Start download** again. It resumes where
  it stopped.
- Each file is checked after it arrives. A file that fails the check is removed
  and downloaded again.
- When a part is marked **Ready**, it is done.

The download needs internet access. After it finishes, making videos does not.

## 3. Create your presenter

Open the **Make a video** tab. When no presenter exists yet, the page asks for:

- **Name**: the presenter's display name.
- **Photo of the presenter (required)**: a clear photo of the person.
- **Voice sample (optional)**: a short recording of the person talking.

Press **Create presenter**.

### Tips for a good photo

- Face the camera, with your eyes open and a neutral expression.
- Use soft, even light. Avoid strong shadows and backlight.
- Keep the head and shoulders in the frame, with some space around the head.
- Use a plain background.
- Use a sharp, recent photo. A phone photo in good light is fine.
- Do not use sunglasses, a hat that hides the face, or a group photo.

The app finds the face and frames the portrait itself.

### Tips for a good voice sample

- Record in a quiet room with no echo, music or background noise.
- Speak normally for about 10 to 15 seconds.
- Read a paragraph or say a few sentences in the way you want the presenter to
  sound.
- You can use an audio file or a video file; the app keeps the sound.

A voice sample is optional. You can create the presenter without one, but the
presenter then needs a voice before a video can be made.

## 4. Make a video

With a presenter selected, the **Make a video** page has these parts.

### Presenter

**Who is speaking** lists your presenters. Under it, the page says **Video Twin
ready** or **No twin footage yet**.

### Look

- **Photo avatar**: an animated version of the presenter's photo.
- **Video Twin**: re-animates a real clip of the presenter. This needs footage.
  Upload a short video of the presenter talking with **Footage of the
  presenter (MP4)**.

### Background (photo avatar only)

- **My own room (no change)** keeps the room in the photo.
- The studio backdrops and any backgrounds you uploaded place the presenter on
  that background. Cutout needs the optional RVM add-on, which Setup downloads.
- **Upload a background** accepts a photo, an image of a slide, or an MP4 video.

If the add-on is not installed, the page says **Background cutout is not
installed. Install it on the Setup page.**

### Script

Type or paste **What to say**. The page shows the word count and an estimated
length in minutes and seconds at 150 words a minute.

**Write it for me** can draft a script from a topic, a web page link or your
own notes, at 30 seconds, 1 minute or 2 minutes. It uses the Writer chosen on
the **Engines** page. By default that is a local Ollama model; it is optional.

### Languages

Tick the languages you want. English uses your script. Each other language is
translated by the Writer, and you can edit the translation before making the
video. A separate video is made for each ticked language.

### Captions

Tick **Burn captions into the video** to show the words on screen. The app also
writes `.srt` and `.vtt` caption files, which appear as links under the
finished video.

### Make the video

Press **Make video**. The video is made on the graphics card, one video at a
time. The **Your videos** card shows the status: **Waiting**, **Working**,
**Done**, **Failed** or **Cancelled**, with a progress bar and a plain line
saying what it is doing.

A photo video usually takes a few minutes. A Video Twin video takes longer,
because the video is re-rendered frame by frame. The page says about 11 seconds
of work per second of video.

Leave the computer awake while a video renders.

## 5. Where your videos are saved

Finished videos, their caption files and the audio are saved in the data
folder:

```
%LOCALAPPDATA%\CivicAvatar\private-outputs\studio
```

Presenters and their photos and voices are in:

```
%LOCALAPPDATA%\CivicAvatar\profiles
```

Downloaded parts are in the same data folder, under `models`, `tools` and
`envs`. The **Your videos** card lists the videos you started in the current
session. Everything a job wrote is in the folder above.

## 6. Stop, close and recover

- There is no Stop button on the Make a video page in version 1.0. If a render
  has to stop, close the app. A job that was running is marked **Interrupted**
  the next time the app starts.
- If a render stopped after writing part of the video, the part is kept. A
  technical user can save it with the local API (see the
  [technical guide](TECHNICAL-GUIDE.md)).
- Closing the app does not delete your presenters, settings or finished videos.

## 7. Common problems

| What the app shows | What to do |
| --- | --- |
| **Could not load the presenters** | Press **Try again**. If it still fails, restart CivicAvatar Studio. |
| **The presenter could not be created.** | Use a JPG or PNG photo taken in good light. Check that the name is filled in. |
| **Could not decode portrait image or video.** | The photo could not be read. Try a different JPG or PNG file. |
| **This presenter has no twin footage. Upload footage first.** | Choose **Photo avatar**, or upload an MP4 with **Footage of the presenter (MP4)**. |
| **Missing voice reference files** | Create the presenter again with a voice sample. |
| **Background cutout is not installed. Install it on the Setup page.** | Open **Setup**, then **Start download**, to fetch the optional RVM add-on. |
| **Not enough free space: ... Free some space and try again.** | Free space on the drive that holds `%LOCALAPPDATA%`, then start the download again. |
| **The video could not be made.** | Open the job's line under **Your videos** for the plain reason. Restart the app and try again. |
| **Could not check for updates.** | This is only the optional update check. The app still works. Try **Check now** later. |
| A Windows "protected your PC" message when installing | Choose **More info**, then **Run anyway**. |

If a video fails, the error text under the job is the best clue. It is written
in plain words, and the full log for the job is also kept in the data folder
under `logs\studio`.

## 8. Uninstall

1. Open Windows **Settings**, then **Apps**, then **Installed apps**.
2. Find **CivicAvatar Studio** and choose **Uninstall**.

This removes the program only. Your presenters, videos, downloaded models and
settings in `%LOCALAPPDATA%\CivicAvatar` are kept. The uninstaller says so. To
remove that data too, delete the `%LOCALAPPDATA%\CivicAvatar` folder yourself.
