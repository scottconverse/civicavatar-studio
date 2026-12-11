"""Crossfade blending for FlashHead chunk seams (pure, no FlashHead import).

A rendered chunk's first ``m`` frames cover the same span of time as the
previous chunk's last ``m`` frames.  The old worker dropped those frames with
a hard cut, which shows up as a visible jump at every join.  Instead we hold
the previous chunk's last ``m`` frames back and blend them into the next
chunk's first ``m`` frames, then write the blended frames plus everything in
between.

``join_chunks`` keeps the same total frame count as the old hard-cut method:

* once path (``drop_first_head=False``): chunk 0 writes all frames, every later
  chunk drops ``m``.
* stream path (``drop_first_head=True``): every chunk, including the first,
  drops ``m``.

The module works on numpy arrays or torch tensors with the time axis first.
"""

import numpy as np


def _is_torch(x) -> bool:
    mod = type(x).__module__
    return mod == "torch" or mod.startswith("torch.")


def _weights(m: int) -> np.ndarray:
    """w_k = (k + 1) / (m + 1) for k = 0..m-1."""
    return np.arange(1, m + 1, dtype=np.float64) / (m + 1)


def _crossfade_torch(tail, head):
    import torch

    m = tail.shape[0]
    w = torch.as_tensor(_weights(m), dtype=torch.float32, device=tail.device)
    w = w.reshape((m,) + (1,) * (tail.dim() - 1))
    out = (1.0 - w) * tail.to(torch.float32) + w * head.to(torch.float32)
    if tail.dtype.is_floating_point:
        return out.to(tail.dtype)
    return out.round().clamp(0, 255).to(tail.dtype)


def _crossfade_numpy(tail, head):
    m = tail.shape[0]
    w = _weights(m).reshape((m,) + (1,) * (tail.ndim - 1))
    out = (1.0 - w) * tail.astype(np.float64) + w * head.astype(np.float64)
    if np.issubdtype(tail.dtype, np.floating):
        return out.astype(tail.dtype)
    return np.clip(np.round(out), 0, 255).astype(tail.dtype)


def crossfade(tail, head):
    """Blend two equal-length frame batches with rising weights on ``head``.

    Returns frame k = (1 - w_k) * tail[k] + w_k * head[k], with
    w_k = (k + 1) / (m + 1).  Shape and dtype match the inputs.
    """
    if tail.shape != head.shape:
        raise ValueError(f"crossfade inputs differ: {tuple(tail.shape)} vs {tuple(head.shape)}")
    if tail.shape[0] == 0:
        return tail
    if _is_torch(tail):
        return _crossfade_torch(tail, head)
    return _crossfade_numpy(tail, head)


def join_chunks(chunks, m: int, drop_first_head: bool = False):
    """Yield frame batches for ``chunks``, crossfading at every join.

    ``chunks`` is an iterable of frame batches (time axis first).  ``m`` is the
    overlap between consecutive chunks.  With ``drop_first_head`` the first
    chunk's head is dropped too (stream path), matching the old hard cut.

    Total frames yielded equals the old method; a chunk shorter than ``2 * m``
    falls back to writing the held tail plus ``vid[m:]``.
    """
    if m < 0:
        raise ValueError("m must be non-negative")
    tail = None
    first = True
    for vid in chunks:
        n = int(vid.shape[0])
        if m == 0:
            yield vid
            first = False
            continue
        if n < 2 * m:
            if tail is not None:
                yield tail
            yield vid[m:]
            tail = None
            first = False
            continue
        if first:
            yield vid[m:-m] if drop_first_head else vid[:-m]
            first = False
        elif tail is None:
            # Previous chunk fell back, so there is nothing to blend with.
            yield vid[m:-m]
        else:
            yield crossfade(tail, vid[:m])
            yield vid[m:-m]
        tail = vid[-m:].clone() if _is_torch(vid) else vid[-m:].copy()
    if tail is not None:
        yield tail
