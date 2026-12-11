"""Hidden speech pre-roll for FlashHead on the still photo (pure, numpy only).

FlashHead starts from a still photo; the first word makes it squint and pull
its head back over ~3 frames while it "wakes up". Rendering the first ~0.9 s
of speech twice (a faded copy prepended to the audio) and then dropping those
frames puts the model in motion before frame 0, so the clip opens already
talking. The dropped frames keep the worker's frame count in step with the
original WAV, which finalize muxes with -shortest.
"""

import numpy as np

DEFAULT_PREROLL_SEC = 1.0
DEFAULT_FADE_SEC = 0.12


def _rms_windows(speech, win):
    """10 ms RMS per window (the tail partial window is included)."""
    x = np.asarray(speech, dtype=np.float64)
    if x.size == 0:
        return np.zeros(0, dtype=np.float64)
    n_full = x.size // win
    parts = []
    if n_full:
        parts.append(np.sqrt(np.mean(x[: n_full * win].reshape(n_full, win) ** 2, axis=1)))
    if x.size % win:
        parts.append(np.sqrt(np.mean(x[n_full * win:] ** 2, keepdims=True)))
    return np.concatenate(parts)


def speech_onset(speech, sr, thresh=0.01, win_sec=0.01):
    """First sample index whose ``win_sec`` RMS >= ``thresh``; 0 if none."""
    win = max(1, int(round(win_sec * sr)))
    rms = _rms_windows(speech, win)
    idx = np.flatnonzero(rms >= thresh)
    if idx.size == 0:
        return 0
    return int(idx[0] * win)


def build_preroll(
    speech,
    sr,
    fps,
    preroll_sec=DEFAULT_PREROLL_SEC,
    fade_sec=DEFAULT_FADE_SEC,
):
    """Prepend ``preroll_sec`` of speech to itself and return the skip count.

    Returns ``(padded_speech, skip_frames)``. ``skip_frames`` frames of video
    (``round(preroll_sec * fps)``) cover the prepended audio, so the caller
    drops that many rendered frames to line the video back up with the
    original WAV. The prepended copy starts at the speech onset and fades out
    over ``fade_sec`` so the join back into the real speech is inaudible.
    Silently returns ``(speech, 0)`` when the audio has no onset.
    """
    speech = np.asarray(speech)
    skip_frames = int(round(preroll_sec * fps))
    preroll_len = skip_frames * sr // fps
    if skip_frames <= 0 or preroll_len <= 0 or speech.size == 0:
        return speech, 0

    win = max(1, int(round(0.01 * sr)))
    if not np.any(_rms_windows(speech, win) >= 0.01):
        return speech, 0

    onset = speech_onset(speech, sr)
    src = speech[onset : onset + preroll_len]
    preroll = np.zeros(preroll_len, dtype=speech.dtype)
    preroll[: len(src)] = src

    n_fade = min(int(round(fade_sec * sr)), preroll_len)
    if n_fade > 0:
        preroll[-n_fade:] *= np.linspace(1.0, 0.0, n_fade, dtype=np.float64)

    return np.concatenate([preroll, speech]), skip_frames


def skip_frames_iter(segments, n):
    """Yield ``segments`` unchanged after dropping the first ``n`` frames total.

    Frame batches may be numpy arrays or torch tensors with time on axis 0.
    Batches are passed through lazily; only the batches that hold the first
    ``n`` frames are trimmed.
    """
    remaining = int(n)
    if remaining < 0:
        raise ValueError("n must be non-negative")
    for seg in segments:
        if remaining <= 0:
            yield seg
            continue
        count = int(seg.shape[0])
        if count <= remaining:
            remaining -= count
            continue
        start = remaining
        remaining = 0
        yield seg[start:]
