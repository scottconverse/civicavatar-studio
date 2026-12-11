"""Pure tests for seam_blend (no GPU, no FlashHead import, synthetic arrays)."""

import unittest

import numpy as np

from seam_blend import crossfade, join_chunks


def _fake_chunk(name: int, frames: int = 33, h: int = 4, w: int = 4, c: int = 3):
    return np.full((frames, h, w, c), float(name * 10), dtype=np.float32)


class CrossfadeTest(unittest.TestCase):
    def test_constant_zero_to_constant_hundred_rises_strictly(self):
        m = 5
        tail = np.zeros((m, 2, 2, 3), dtype=np.float32)
        head = np.full((m, 2, 2, 3), 100.0, dtype=np.float32)
        out = crossfade(tail, head)
        self.assertEqual(out.shape, tail.shape)
        self.assertEqual(out.dtype, np.float32)
        values = out[:, 0, 0, 0]
        self.assertTrue(np.all(values > 0.0), values)
        self.assertTrue(np.all(values < 100.0), values)
        self.assertTrue(np.all(np.diff(values) > 0.0), values)

    def test_uint8_rounds_and_preserves_dtype(self):
        m = 3
        tail = np.zeros((m, 1, 1, 1), dtype=np.uint8)
        head = np.full((m, 1, 1, 1), 100, dtype=np.uint8)
        out = crossfade(tail, head)
        self.assertEqual(out.dtype, np.uint8)
        self.assertTrue(np.all(np.diff(out[:, 0, 0, 0]) > 0))


def _old_total(chunks, m, drop_first_head):
    return sum(c.shape[0] - (m if (drop_first_head or i > 0) else 0)
               for i, c in enumerate(chunks))


class JoinChunksTest(unittest.TestCase):
    def _assert_matches_old(self, m, drop_first_head):
        chunks = [_fake_chunk(i) for i in range(4)]
        total = sum(seg.shape[0] for seg in join_chunks(chunks, m, drop_first_head))
        self.assertEqual(total, _old_total(chunks, m, drop_first_head))

    def test_once_path_matches_old_total_m5(self):
        self._assert_matches_old(5, drop_first_head=False)

    def test_once_path_matches_old_total_m9(self):
        self._assert_matches_old(9, drop_first_head=False)

    def test_stream_path_matches_old_total_m5(self):
        self._assert_matches_old(5, drop_first_head=True)

    def test_stream_path_matches_old_total_m9(self):
        self._assert_matches_old(9, drop_first_head=True)

    def test_short_chunk_falls_back(self):
        # Chunk 1 is shorter than 2 * m: write held tail, then vid[m:].
        m = 5
        chunks = [_fake_chunk(0), _fake_chunk(1, frames=6), _fake_chunk(2)]
        total = sum(seg.shape[0] for seg in join_chunks(chunks, m))
        # chunk0: 33 (28 + held 5); chunk1 fallback: 5 (held) + 1 = 6;
        # chunk2: 33 - 5 = 28 (23 + held 5); final held tail: 5.
        self.assertEqual(total, 62)
        self.assertEqual(total, _old_total(chunks, m, drop_first_head=False))

    def test_seam_is_blended(self):
        # The frame written at the join must be a mix of both chunks.
        m = 5
        chunks = [_fake_chunk(0), _fake_chunk(1)]
        segments = list(join_chunks(chunks, m))
        seam = segments[1]  # crossfade(tail of chunk 0, head of chunk 1)
        self.assertEqual(seam.shape[0], m)
        values = seam[:, 0, 0, 0]
        self.assertTrue(np.all(values > 0.0), values)
        self.assertTrue(np.all(values < 10.0), values)


if __name__ == "__main__":
    unittest.main()
