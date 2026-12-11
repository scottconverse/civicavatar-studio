import unittest

from chunk_math import chunk_count

FRAME_NUM = 33
SLICE_LENS = (24, 28)


class ChunkCountTest(unittest.TestCase):
    def test_renders_all_padded_frames(self):
        for slice_len in SLICE_LENS:
            for k in range(0, 201):
                emb_frames = FRAME_NUM + k * slice_len
                count = chunk_count(emb_frames, FRAME_NUM, slice_len)
                rendered = FRAME_NUM + (count - 1) * slice_len
                self.assertGreaterEqual(rendered, emb_frames)
                self.assertEqual(rendered, emb_frames)

    def test_never_exceeds_embedding(self):
        for slice_len in SLICE_LENS:
            for k in range(0, 201):
                emb_frames = FRAME_NUM + k * slice_len
                count = chunk_count(emb_frames, FRAME_NUM, slice_len)
                self.assertLessEqual((count - 1) * slice_len + FRAME_NUM, emb_frames)

    def test_short_audio_still_one_chunk(self):
        self.assertEqual(chunk_count(FRAME_NUM, FRAME_NUM, 24), 1)
        self.assertEqual(chunk_count(10, FRAME_NUM, 24), 1)

    def test_rejects_bad_input(self):
        with self.assertRaises(ValueError):
            chunk_count(0, FRAME_NUM, 24)
        with self.assertRaises(ValueError):
            chunk_count(100, 0, 24)
        with self.assertRaises(ValueError):
            chunk_count(100, FRAME_NUM, 0)


if __name__ == "__main__":
    unittest.main()
