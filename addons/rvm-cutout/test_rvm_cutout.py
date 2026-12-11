# SPDX-License-Identifier: GPL-3.0-or-later
"""Pure layout math for the cutout compositor (no GPU, synthetic data only)."""

import json
import os
import tempfile
import unittest

import numpy as np

import pytest

# rvm_cutout imports torch at module level, and CI installs no GPU stack.
# Skip the module there; on the PC (torch installed) every test still runs.
pytest.importorskip("torch")

import torch

from rvm_cutout import (
    crop_window_x,
    harden_alpha,
    load_square,
    square_blend_mask,
    square_edge_feather,
    square_from_meta,
    temporal_median_frames,
)


class SquarePlacementTest(unittest.TestCase):
    def test_json_meta(self):
        self.assertEqual(square_from_meta({"x": 690, "y": 106, "size": 526}), (690, 106, 526))

    def test_no_meta_falls_back_to_centered_1080(self):
        # Old behavior on the 1920x1080 portrait: centered square, full height.
        self.assertEqual(square_from_meta(None), (420, 0, 1080))
        self.assertEqual(square_from_meta({}), (420, 0, 1080))

    def test_malformed_meta_falls_back(self):
        self.assertEqual(square_from_meta({"x": "bad", "y": 1, "size": 2}), (420, 0, 1080))
        self.assertEqual(square_from_meta({"y": 1, "size": 2}), (420, 0, 1080))

    def test_load_square_reads_json_beside_room_bg(self):
        with tempfile.TemporaryDirectory() as d:
            room = os.path.join(d, "portrait_16x9.png")
            with open(room, "wb") as f:
                f.write(b"")  # presence is not needed, only the JSON beside it
            with open(os.path.join(d, "portrait_16x9.json"), "w", encoding="utf-8") as f:
                json.dump({"x": 690, "y": 106, "size": 526}, f)
            self.assertEqual(load_square(room), (690, 106, 526))

    def test_load_square_without_json_falls_back(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(load_square(os.path.join(d, "portrait_16x9.png")), (420, 0, 1080))
        self.assertEqual(load_square(""), (420, 0, 1080))


class CropWindowTest(unittest.TestCase):
    def test_face_at_left_edge_clamps(self):
        self.assertEqual(crop_window_x(100), 0)

    def test_face_centered(self):
        self.assertEqual(crop_window_x(960), 960 - 304)

    def test_face_at_right_edge_clamps(self):
        self.assertEqual(crop_window_x(1800), 1920 - 608)

    def test_stays_inside_canvas(self):
        for cx in (0, 50, 304, 960, 1650, 1920):
            wx = crop_window_x(cx)
            self.assertGreaterEqual(wx, 0)
            self.assertLessEqual(wx + 608, 1920)


class SquareBlendMaskTest(unittest.TestCase):
    S, F = 100, 24

    def mask(self):
        return square_blend_mask(self.S, (self.F, self.F, self.F, self.F))

    def test_interior_is_one(self):
        m = self.mask()
        self.assertTrue(np.all(m[self.F : self.S - self.F, self.F : self.S - self.F] == 1.0))
        self.assertEqual(float(m[self.S // 2, self.S // 2]), 1.0)

    def test_inner_edge_pixel_is_zero(self):
        m = self.mask()
        self.assertEqual(float(m[self.S // 2, 0]), 0.0)      # left
        self.assertEqual(float(m[self.S // 2, self.S - 1]), 0.0)  # right
        self.assertEqual(float(m[0, self.S // 2]), 0.0)      # top
        self.assertEqual(float(m[self.S - 1, self.S // 2]), 0.0)  # bottom

    def test_ramps_over_feather_px(self):
        m = self.mask()
        cy = self.S // 2
        strip = m[cy, : self.F + 1]
        self.assertAlmostEqual(float(strip[self.F // 2]), 0.5, delta=0.06)
        self.assertTrue(np.all(np.diff(strip) >= -1e-6))     # monotonic rise
        self.assertEqual(float(strip[self.F]), 1.0)

    def test_border_edge_stays_opaque(self):
        # Left/right touch the frame border (feather 0), top/bottom feather 24.
        m = square_blend_mask(self.S, (0, 0, self.F, self.F))
        self.assertTrue(np.all(m[self.F : self.S - self.F, 0] == 1.0))
        self.assertTrue(np.all(m[self.F : self.S - self.F, self.S - 1] == 1.0))
        self.assertEqual(float(m[0, self.S // 2]), 0.0)
        self.assertEqual(float(m[self.S - 1, self.S // 2]), 0.0)

    def test_values_within_unit_range(self):
        m = self.mask()
        self.assertGreaterEqual(float(m.min()), 0.0)
        self.assertLessEqual(float(m.max()), 1.0)


class EdgeFeatherTest(unittest.TestCase):
    def test_interior_square_feathers_all_edges(self):
        self.assertEqual(square_edge_feather(690, 106, 526), (24, 24, 24, 24))

    def test_square_on_borders_is_not_feathered_there(self):
        # Old centered 1080 square touches top and bottom of the 1080 canvas.
        self.assertEqual(square_edge_feather(420, 0, 1080), (24, 24, 0, 0))


class TemporalMedianTest(unittest.TestCase):
    @staticmethod
    def frames(values):
        return [torch.full((1, 1, 2, 2), float(v)) for v in values]

    def test_single_spike_frame_is_removed(self):
        values = [0.1, 0.1, 0.1, 0.9, 0.1, 0.1, 0.1]
        out = list(temporal_median_frames(self.frames(values), 5))
        self.assertEqual(len(out), len(values))
        self.assertAlmostEqual(float(out[3].mean()), 0.1, places=6)

    def test_frame_count_matches_input(self):
        for n in (1, 2, 3, 7):
            out = list(temporal_median_frames(self.frames([0.5] * n), 5))
            self.assertEqual(len(out), n, msg=f"n={n}")

    def test_k_one_is_passthrough(self):
        values = [0.2, 0.4, 0.6, 0.8]
        out = list(temporal_median_frames(self.frames(values), 1))
        for got, want in zip(out, values):
            self.assertAlmostEqual(float(got.mean()), want, places=6)

    def test_steady_sequence_unchanged(self):
        out = list(temporal_median_frames(self.frames([0.3] * 6), 5))
        for f in out:
            self.assertAlmostEqual(float(f.mean()), 0.3, places=6)


class HardenAlphaTest(unittest.TestCase):
    def test_smoothstep_endpoints_and_midpoint(self):
        a = torch.tensor([0.1, 0.5, 0.9])
        out = harden_alpha(a, 0.2, 0.8)
        self.assertEqual(float(out[0]), 0.0)
        self.assertAlmostEqual(float(out[1]), 0.5, places=6)
        self.assertEqual(float(out[2]), 1.0)

    def test_monotonic(self):
        a = torch.linspace(0.0, 1.0, 101)
        out = harden_alpha(a, 0.2, 0.8)
        self.assertTrue(bool(torch.all(out[1:] >= out[:-1])))
        self.assertGreaterEqual(float(out.min()), 0.0)
        self.assertLessEqual(float(out.max()), 1.0)


if __name__ == "__main__":
    unittest.main()
