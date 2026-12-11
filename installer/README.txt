CivicAvatar Studio
==================

CivicAvatar Studio makes talking-presenter videos on this PC. Everything runs
locally: your presenter photos, voices and clips stay on this computer.

First run
---------
After installing, start CivicAvatar Studio from the Start menu. It opens in
your browser at http://127.0.0.1:8787/app/ and shows the Setup page until the
engines and models are downloaded. Setup checks your Windows version, graphics
card and free disk space, then downloads each part from its public source and
checks its SHA-256.

The installer does not include the engine models, FFmpeg, Python environments
or the optional RVM cutout add-on. Setup downloads them into
%LOCALAPPDATA%\CivicAvatar. The download is large (about 25 GB) and can be
paused and resumed.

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
