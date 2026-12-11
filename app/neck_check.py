"""Measure how much the neck region changed between two videos, on CPU.

For each frame pair, the neck box is cropped from both videos, converted to
grayscale, and the mean absolute difference (0-255) is the frame score. A
LatentSync run with the stock mask paints a patch on the neck; this tool says
how many frames changed there.

Usage: neck_check.py <out.mp4> <in.mp4> [--box x,y,w,h] [--pink x,y,w,h]
Prints one JSON object: {"frames", "mean", "max", "max_frame", "frames_over_5"}
`max_frame` is the 0-based frame index of the worst frame.
The default box (840,560,220,90) is the neck under the chin in a 1920x1080
frame.

`--pink` adds a pink/magenta meter: in the given box, a pixel is pink when
R-G>35 and B-G>20; each frame's count has the input video's count subtracted.
The JSON then also has "pink_frames_over_30" (frames with more than 30 extra
pink pixels) and "pink_max" (the largest extra count). LatentSync at 6 steps
sometimes paints a pink streak at the right mouth corner.
"""

import argparse
import json
import os
import subprocess
import sys

# FFmpeg is called by full path when the app supplies one (sealed tools folder).
FFMPEG = os.environ.get("CIVICAVATAR_FFMPEG") or "ffmpeg"
FFPROBE = os.environ.get("CIVICAVATAR_FFPROBE") or "ffprobe"

DEFAULT_BOX = (840, 560, 220, 90)


def _run(cmd, **kwargs):
    try:
        return subprocess.run(cmd, check=True, capture_output=True, **kwargs)
    except FileNotFoundError as exc:
        raise SystemExit(f"ffmpeg/ffprobe not found: {exc}") from exc
    except subprocess.CalledProcessError as exc:
        tail = (exc.stderr or b"").decode("utf-8", "replace").strip()[-400:]
        raise SystemExit(f"{cmd[0]} failed ({exc.returncode}): {tail}") from exc


def probe_size(video):
    out = _run([
        FFPROBE, "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=width,height", "-of", "json", video,
    ]).stdout
    try:
        stream = json.loads(out.decode("utf-8", "replace"))["streams"][0]
    except (KeyError, IndexError, ValueError) as exc:
        raise SystemExit(f"no video stream in {video}") from exc
    return int(stream["width"]), int(stream["height"])


def read_gray_box(video, box):
    """Yield each frame's neck box as one bytes object of w*h gray pixels."""
    x, y, w, h = box
    proc = subprocess.Popen(
        [
            FFMPEG, "-v", "error", "-i", video,
            "-vf", f"crop={w}:{h}:{x}:{y},format=gray",
            "-f", "rawvideo", "-pix_fmt", "gray", "-",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    size = w * h
    try:
        while True:
            frame = proc.stdout.read(size)
            if len(frame) < size:
                break
            yield frame
    finally:
        proc.stdout.close()
        proc.wait()


def compare(out_video, in_video, box):
    for name, video in (("out", out_video), ("in", in_video)):
        width, height = probe_size(video)
        x, y, w, h = box
        if x < 0 or y < 0 or x + w > width or y + h > height:
            raise SystemExit(
                f"box {x},{y},{w},{h} does not fit {name} video {width}x{height}"
            )

    out_frames = read_gray_box(out_video, box)
    in_frames = read_gray_box(in_video, box)
    import numpy as np

    sums = []
    for a, b in zip(out_frames, in_frames):
        diff = np.frombuffer(a, dtype=np.uint8).astype(np.int16)
        base = np.frombuffer(b, dtype=np.uint8).astype(np.int16)
        sums.append(float(np.abs(diff - base).mean()))

    frames = len(sums)
    if frames == 0:
        raise SystemExit("no frame pairs to compare (empty or unreadable videos)")
    worst_i = max(range(frames), key=lambda i: sums[i])
    return {
        "frames": frames,
        "mean": round(sum(sums) / frames, 3),
        "max": round(sums[worst_i], 3),
        "max_frame": worst_i,
        "frames_over_5": sum(1 for s in sums if s > 5.0),
    }


def read_bgr_box(video, box):
    """Yield each frame's box as one bytes object of w*h*3 BGR pixels."""
    x, y, w, h = box
    proc = subprocess.Popen(
        [
            FFMPEG, "-v", "error", "-i", video,
            "-vf", f"crop={w}:{h}:{x}:{y},format=bgr24",
            "-f", "rawvideo", "-pix_fmt", "bgr24", "-",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    size = w * h * 3
    try:
        while True:
            frame = proc.stdout.read(size)
            if len(frame) < size:
                break
            yield frame
    finally:
        proc.stdout.close()
        proc.wait()


def pink_counts(video, box):
    """Pink pixel count in each frame's box (R-G>35 and B-G>20)."""
    import numpy as np

    counts = []
    for frame in read_bgr_box(video, box):
        flat = np.frombuffer(frame, dtype=np.uint8).reshape(-1, 3).astype(np.int16)
        b, g, r = flat[:, 0], flat[:, 1], flat[:, 2]
        counts.append(int(((r - g > 35) & (b - g > 20)).sum()))
    return counts


def compare_pink(out_video, in_video, box):
    for name, video in (("out", out_video), ("in", in_video)):
        width, height = probe_size(video)
        x, y, w, h = box
        if x < 0 or y < 0 or x + w > width or y + h > height:
            raise SystemExit(
                f"pink box {x},{y},{w},{h} does not fit {name} video {width}x{height}"
            )

    out_counts = pink_counts(out_video, box)
    in_counts = pink_counts(in_video, box)
    extra = [a - b for a, b in zip(out_counts, in_counts)]
    if not extra:
        raise SystemExit("no pink frame pairs to compare (empty or unreadable videos)")
    worst_i = max(range(len(extra)), key=lambda i: extra[i])
    return {
        "pink_frames_over_30": sum(1 for v in extra if v > 30),
        "pink_max": max(extra),
        "pink_worst_frame": worst_i,
    }


def parse_box(text):
    parts = [p.strip() for p in text.split(",")]
    if len(parts) != 4:
        raise argparse.ArgumentTypeError("--box wants x,y,w,h")
    try:
        box = tuple(int(p) for p in parts)
    except ValueError as exc:
        raise argparse.ArgumentTypeError(f"--box wants integers: {exc}") from exc
    if box[2] <= 0 or box[3] <= 0:
        raise argparse.ArgumentTypeError("--box width and height must be positive")
    return box


def main(argv=None):
    parser = argparse.ArgumentParser(
        description="Per-frame neck-region difference between two videos."
    )
    parser.add_argument("out_video", help="new video (e.g. LatentSync output)")
    parser.add_argument("in_video", help="source video the same job started from")
    parser.add_argument(
        "--box", type=parse_box, default=DEFAULT_BOX,
        help="neck box x,y,w,h (default 840,560,220,90 for 1920x1080)",
    )
    parser.add_argument(
        "--pink", type=parse_box, default=None,
        help="also count pink pixels in this box x,y,w,h (mouth corner)",
    )
    args = parser.parse_args(argv)
    result = compare(args.out_video, args.in_video, args.box)
    if args.pink is not None:
        result.update(compare_pink(args.out_video, args.in_video, args.pink))
    sys.stdout.write(json.dumps(result) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
