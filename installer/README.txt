CivicAvatar Studio
==================

CivicAvatar Studio makes talking-presenter videos on Windows 11 on supported
AMD Ryzen AI Max systems. Presenter photos, voices and clips are processed
locally.

First run
---------
After installing, start CivicAvatar Studio from the Start menu. It opens in
your browser at http://127.0.0.1:8787/app/ and shows the Setup page until the
engines and models are downloaded. Setup checks your Windows version, graphics
card and free disk space, then downloads each part from its public source and
checks its SHA-256.

Choose Start download to install the engines, models, FFmpeg and Python
environments into %LOCALAPPDATA%\CivicAvatar. Setup shows the total required
space and supports cancellation and resume. Automatic voice cloning starts
with OmniVoice. Gufo is the fallback and transcribes voice samples.

Open docs\MANUAL.md in the program folder for the user, technical and
architecture guides.

Your data
---------
Presenters, clips and downloaded parts live in %LOCALAPPDATA%\CivicAvatar.
Uninstalling the program removes only the program folder; that data stays and
is used again if you reinstall.

Licence
-------
CivicAvatar Studio is Apache-2.0; see LICENSE. Third-party parts and their
licences are listed in NOTICE. The optional RVM cutout add-on is a separate
GPL-3.0 package and is not installed with the program.
