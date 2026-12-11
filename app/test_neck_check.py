"""neck_check reports 0 changed frames for identical videos and catches a patch."""

import json
import subprocess
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import neck_check as nc  # noqa: E402

SIZE = 32
BOX = (0, 0, 16, 16)


def _make_video(path, extra_filter=None, frames=5):
    vf = "format=gray"
    if extra_filter:
        vf = f"{extra_filter},{vf}"
    cmd = [
        "ffmpeg", "-y", "-v", "error",
        "-f", "lavfi", "-i", f"color=c=gray:s={SIZE}x{SIZE}:r=25",
        "-vf", vf, "-frames:v", str(frames),
        "-c:v", "ffv1", str(path),
    ]
    subprocess.run(cmd, check=True, capture_output=True)


@pytest.fixture
def videos(tmp_path):
    a = tmp_path / "a.mkv"
    b = tmp_path / "b.mkv"
    c = tmp_path / "c.mkv"
    _make_video(a)
    _make_video(b)
    # Frame 2 only: a white square over most of the neck box.
    _make_video(
        c,
        "drawbox=x=0:y=0:w=15:h=15:color=white:t=fill:enable='eq(n,2)'",
    )
    return a, b, c


def test_identical_videos_change_nothing(videos):
    a, b, _ = videos
    result = nc.compare(str(a), str(b), BOX)
    assert result["frames"] == 5
    assert result["frames_over_5"] == 0
    assert result["max"] == 0.0


def test_patched_frame_is_caught(videos):
    _, b, c = videos
    result = nc.compare(str(c), str(b), BOX)
    assert result["frames_over_5"] > 0
    assert result["max_frame"] == 2
    assert result["max"] > 5.0


def _make_solid(path, color, frames=5):
    cmd = [
        "ffmpeg", "-y", "-v", "error",
        "-f", "lavfi", "-i", f"color=c={color}:s={SIZE}x{SIZE}:r=25",
        "-frames:v", str(frames), "-pix_fmt", "yuv444p",
        "-c:v", "ffv1", str(path),
    ]
    subprocess.run(cmd, check=True, capture_output=True)


@pytest.fixture
def pink_videos(tmp_path):
    skin = tmp_path / "skin.mkv"
    pink = tmp_path / "pink.mkv"
    _make_solid(skin, "0xE8B49A")
    _make_solid(pink, "0xFF00FF")
    return skin, pink


def test_pink_blob_is_counted(pink_videos):
    skin, pink = pink_videos
    result = nc.compare_pink(str(pink), str(skin), BOX)
    assert result["pink_frames_over_30"] == 5
    assert result["pink_max"] == 16 * 16


def test_plain_skin_tone_has_no_pink(pink_videos):
    skin, _ = pink_videos
    result = nc.compare_pink(str(skin), str(skin), BOX)
    assert result["pink_frames_over_30"] == 0
    assert result["pink_max"] == 0


def test_cli_prints_pink_json(pink_videos):
    skin, pink = pink_videos
    out = subprocess.run(
        [sys.executable, str(Path(nc.__file__)), str(pink), str(skin),
         "--box", ",".join(str(v) for v in BOX),
         "--pink", ",".join(str(v) for v in BOX)],
        check=True, capture_output=True, text=True,
    )
    result = json.loads(out.stdout)
    assert result["pink_frames_over_30"] == 5
    assert result["frames_over_5"] >= 0


def test_cli_prints_json(videos):
    _, b, c = videos
    out = subprocess.run(
        [sys.executable, str(Path(nc.__file__)), str(c), str(b),
         "--box", ",".join(str(v) for v in BOX)],
        check=True, capture_output=True, text=True,
    )
    result = json.loads(out.stdout)
    assert result["frames_over_5"] > 0
