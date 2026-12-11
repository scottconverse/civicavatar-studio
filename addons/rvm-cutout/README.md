# RVM cutout add-on for CivicAvatar Studio

Turn a talking-head clip into a broadcast frame by cutting the presenter out
and placing them on a studio backdrop, a blurred room, or a custom image or
video (center or picture-in-picture).

`rvm_cutout.py` runs RobustVideoMatting (RVM) locally on the GPU, cleans and
stabilises the alpha matte, and composites the result with FFmpeg. No cloud
service is used.

## Licence

This add-on is **GPL-3.0-or-later** (see `LICENSE`). It uses
[RobustVideoMatting](https://github.com/PeterL1n/RobustVideoMatting) at commit
`53d74c6826735f01f4406b5ca9075eee27bec094`, whose code and weights are
GPL-3.0.

CivicAvatar (Apache-2.0) does not import any code from this add-on. It starts
`rvm_cutout.py` as a **separate program** and passes it file paths as command
line arguments and environment variables. The two packages stay separate.

## Layout

The add-on folder holds:

- `rvm_cutout.py` - the cutout program (this package)
- `RobustVideoMatting/` - the upstream RVM checkout (the `model` package)
- `rvm_resnet50.pth` (preferred) or `rvm_mobilenetv3.pth` (fallback) - weights

`CIVICAVATAR_MATTING_DIR` can point at another folder that uses the same
layout. CivicAvatar sets it to this add-on folder.

## Usage

```
python rvm_cutout.py --fg <input.mp4> --out <output.mp4> \
  --aspect 16:9 --bg_mode custom --bg_file <background> \
  --room_bg <portrait_16x9.png> --layout center
```

Run it with a Python that has PyTorch and numpy installed (CivicAvatar uses its
sealed FlashHead environment). `CIVICAVATAR_FFMPEG` and `CIVICAVATAR_FFPROBE`
may name the FFmpeg executables by full path.
