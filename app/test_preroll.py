import unittest

import numpy as np

from preroll import build_preroll, skip_frames_iter, speech_onset

SR = 16000
FPS = 25
SAMPLES_PER_FRAME = SR // FPS  # 640


class SpeechOnsetTest(unittest.TestCase):
    def test_onset_after_silence(self):
        speech = np.zeros(int(0.4 * SR), dtype=np.float32)
        t = np.arange(int(0.3 * SR)) / SR
        speech = np.concatenate([speech, 0.5 * np.sin(2 * np.pi * 220 * t).astype(np.float32)])
        self.assertEqual(speech_onset(speech, SR), int(0.4 * SR))

    def test_onset_at_start(self):
        speech = np.full(SR, 0.5, dtype=np.float32)
        self.assertEqual(speech_onset(speech, SR), 0)

    def test_no_onset(self):
        self.assertEqual(speech_onset(np.zeros(SR, dtype=np.float32), SR), 0)


class BuildPrerollTest(unittest.TestCase):
    def setUp(self):
        self.onset = int(0.4 * SR)
        t = np.arange(SR) / SR
        self.speech = np.concatenate([
            np.zeros(self.onset, dtype=np.float32),
            0.5 * np.sin(2 * np.pi * 220 * t).astype(np.float32),
        ])

    def test_skip_and_length(self):
        padded, skip = build_preroll(self.speech, SR, FPS)
        self.assertEqual(skip, 25)
        self.assertEqual(len(padded), len(self.speech) + 25 * SAMPLES_PER_FRAME)

    def test_preroll_content_and_fade(self):
        padded, skip = build_preroll(self.speech, SR, FPS)
        n = skip * SAMPLES_PER_FRAME
        prepended = padded[:n]
        expected = self.speech[self.onset : self.onset + n]
        self.assertEqual(len(prepended), len(expected))
        fade = int(round(0.12 * SR))
        np.testing.assert_allclose(prepended[:-fade], expected[:-fade])
        self.assertAlmostEqual(float(prepended[-1]), 0.0, places=6)
        # The real speech follows untouched.
        np.testing.assert_array_equal(padded[n:], self.speech)

    def test_silent_returns_unchanged(self):
        speech = np.zeros(SR, dtype=np.float32)
        padded, skip = build_preroll(speech, SR, FPS)
        self.assertEqual(skip, 0)
        self.assertIs(padded, speech)

    def test_short_speech_zero_padded(self):
        speech = np.zeros(self.onset, dtype=np.float32)
        speech = np.concatenate([speech, np.full(100, 0.5, dtype=np.float32)])
        padded, skip = build_preroll(speech, SR, FPS)
        self.assertEqual(skip, 25)
        self.assertEqual(len(padded), len(speech) + 25 * SAMPLES_PER_FRAME)
        self.assertAlmostEqual(float(padded[25 * SAMPLES_PER_FRAME - 1]), 0.0, places=6)


class SkipFramesIterTest(unittest.TestCase):
    def _batches(self):
        return [
            np.arange(0, 5)[:, None],
            np.arange(5, 35)[:, None],
            np.arange(35, 63)[:, None],
        ]

    def test_drops_across_batches(self):
        out = list(skip_frames_iter(self._batches(), 22))
        frames = np.concatenate(out, axis=0)
        self.assertEqual(frames.shape[0], 41)
        self.assertEqual(int(frames[0, 0]), 22)
        self.assertEqual(int(frames[-1, 0]), 62)

    def test_n_zero_yields_all(self):
        batches = self._batches()
        out = list(skip_frames_iter(batches, 0))
        self.assertEqual(len(out), len(batches))
        for got, want in zip(out, batches):
            np.testing.assert_array_equal(got, want)


if __name__ == "__main__":
    unittest.main()
