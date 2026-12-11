"""The warm LatentSync worker uses the repo mask, not the stock crop mask."""

import sys
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))

import warm_latentsync_worker as wl  # noqa: E402

APP_DIR = Path(__file__).resolve().parent
REPO_MASK = APP_DIR / "assets" / "latentsync_mask.png"


def test_default_mask_is_the_repo_asset():
    assert Path(wl.DEFAULT_MASK) == REPO_MASK
    assert REPO_MASK.is_file()
    assert wl.resolve_mask_path(env={}) == str(REPO_MASK)


def test_env_override_wins():
    override = r"Z:\media\custom_mask.png"
    got = wl.resolve_mask_path(env={wl.MASK_ENV: override})
    assert got == override


def test_blank_env_override_falls_back_to_repo_mask():
    assert wl.resolve_mask_path(env={wl.MASK_ENV: "  "}) == str(REPO_MASK)


def test_repo_mask_is_256_and_black_rows_stop_above_the_neck():
    image = Image.open(REPO_MASK).convert("L")
    assert image.size == (256, 256)
    rows = np.array(image)
    black_rows = np.where((rows < 128).any(axis=1))[0]
    assert len(black_rows) > 0
    # The stock mask regenerates rows down to 242 (the neck). Ours ends at 216.
    assert int(black_rows.max()) < 217
