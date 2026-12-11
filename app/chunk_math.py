"""Pure chunk-count math for the SoulX-FlashHead warm worker (no torch import)."""


def chunk_count(emb_frames: int, frame_num: int, slice_len: int) -> int:
    """Number of windows to render for an audio embedding of ``emb_frames`` frames.

    Each window after the first advances the start by ``slice_len`` and emits
    ``slice_len`` new frames, so rendering ``k + 1`` windows covers all
    ``frame_num + k * slice_len`` frames.  Never more windows than the
    embedding can hold a full ``frame_num``-frame window for.
    """
    if frame_num <= 0 or slice_len <= 0:
        raise ValueError("frame_num and slice_len must be positive")
    if emb_frames <= 0:
        raise ValueError("emb_frames must be positive")
    if emb_frames <= frame_num:
        return 1
    max_windows = (emb_frames - frame_num) // slice_len + 1
    return max(1, max_windows)
