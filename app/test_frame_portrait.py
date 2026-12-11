import unittest

from frame_portrait import center_fallback, square_for_face

# Known YuNet boxes on the 1920x1080 portrait_16x9 photos.
SCOTT = (833, 235, 239, 319)
SCOTT_CURRENT = (808, 254, 320, 423)


class SquareForFaceTest(unittest.TestCase):
    def assert_inside(self, x0, y0, s, w=1920, h=1080):
        self.assertGreaterEqual(x0, 0)
        self.assertGreaterEqual(y0, 0)
        self.assertLessEqual(x0 + s, w)
        self.assertLessEqual(y0 + s, h)

    def test_known_boxes(self):
        for box, expect_s in ((SCOTT, 526), (SCOTT_CURRENT, 704)):
            fx, fy, fw, fh = box
            x0, y0, s = square_for_face(1920, 1080, fx, fy, fw, fh)
            self.assertEqual(s, expect_s)
            self.assert_inside(x0, y0, s)
            # Face center is at 0.55*S from the square top unless an edge shifted it.
            face_cy = fy + fh / 2.0
            wanted_y0 = face_cy - 0.55 * s
            expected_y0 = min(max(round(wanted_y0), 0), 1080 - s)
            self.assertEqual(y0, expected_y0)
            if expected_y0 == round(wanted_y0) and 0 <= wanted_y0 <= 1080 - s:
                self.assertAlmostEqual(face_cy - y0, 0.55 * s, delta=1.0)
            # Horizontally centered on the face unless clamped.
            face_cx = fx + fw / 2.0
            wanted_x0 = face_cx - s / 2.0
            expected_x0 = min(max(round(wanted_x0), 0), 1920 - s)
            self.assertEqual(x0, expected_x0)

    def test_face_at_left_edge(self):
        # Face center would push the square off the left edge -> x0 = 0.
        x0, y0, s = square_for_face(1920, 1080, 0, 400, 300, 380)
        self.assertEqual(x0, 0)
        self.assert_inside(x0, y0, s)

    def test_tiny_face_clamps_to_512(self):
        _, _, s = square_for_face(1920, 1080, 900, 400, 60, 80)
        self.assertEqual(s, 512)

    def test_huge_face_clamps_to_1080(self):
        _, _, s = square_for_face(1920, 1080, 400, 0, 900, 1000)
        self.assertEqual(s, 1080)

    def test_center_fallback(self):
        self.assertEqual(center_fallback(1920, 1080), (420, 0, 1080))
        x0, y0, s = center_fallback(800, 600)
        self.assertEqual(s, 600)
        self.assertEqual((x0, y0), (100, 0))


if __name__ == "__main__":
    unittest.main()
