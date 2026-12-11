"""Frame a portrait so the face fills about half the square the video model sees.

Detects the largest face with YuNet, picks a square crop sized to ~2.2x the face
width, centers it on the face horizontally and puts the face center at 0.55*S
from the top. Writes the 760x760 square PNG and the {x, y, size} JSON.

If no face is found, falls back to the centered crop.
"""

import argparse
import json
import os
import sys

FACE_MULT = 2.2
FACE_Y_FRAC = 0.55
MIN_S = 512
OUT_SIZE = 760
ONNX_ENV = "CIVICAVATAR_FACEDET_ONNX"


def square_for_face(img_w, img_h, fx, fy, fw, fh):
    """Pure math (no OpenCV): return (x0, y0, S) for the framed square."""
    max_s = min(img_h, img_w)
    s = int(round(fw * FACE_MULT))
    s = max(MIN_S, min(s, max_s))
    cx = fx + fw / 2.0
    cy = fy + fh / 2.0
    x0 = int(round(cx - s / 2.0))
    y0 = int(round(cy - FACE_Y_FRAC * s))
    x0 = max(0, min(x0, img_w - s))
    y0 = max(0, min(y0, img_h - s))
    return x0, y0, s


def center_fallback(img_w, img_h):
    """Old behavior: centered 1080 square for 1920x1080, else largest centered square."""
    max_s = min(img_h, img_w)
    s = 1080 if max_s >= 1080 else max_s
    x0 = (img_w - s) // 2
    y0 = (img_h - s) // 2
    return x0, y0, s


def _largest_face(onnx, img):
    import cv2

    h, w = img.shape[:2]
    det = cv2.FaceDetectorYN_create(onnx, "", (w, h), 0.6)
    det.setInputSize((w, h))
    _, faces = det.detect(img)
    if faces is None or len(faces) == 0:
        return None
    best = max(faces, key=lambda f: f[2] * f[3])
    return float(best[0]), float(best[1]), float(best[2]), float(best[3])


def frame(in_path, out_square, out_json, onnx):
    import cv2

    img = cv2.imread(in_path)
    if img is None:
        raise SystemExit(f"cannot read {in_path}")
    h, w = img.shape[:2]
    face = _largest_face(onnx, img) if onnx else None
    if face is None:
        x0, y0, s = center_fallback(w, h)
        print("FALLBACK center crop")
    else:
        x0, y0, s = square_for_face(w, h, *face)
    crop = img[y0 : y0 + s, x0 : x0 + s]
    if crop.shape[0] != s or crop.shape[1] != s:
        raise SystemExit(f"crop {crop.shape} does not match size {s}")
    square = cv2.resize(crop, (OUT_SIZE, OUT_SIZE), interpolation=cv2.INTER_LANCZOS4)
    if not cv2.imwrite(out_square, square):
        raise SystemExit(f"cannot write {out_square}")
    with open(out_json, "w", encoding="utf-8") as f:
        json.dump({"x": int(x0), "y": int(y0), "size": int(s)}, f)
    print(f"FRAMED x={x0} y={y0} size={s}")


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--in", dest="in_path", required=True)
    ap.add_argument("--out-square", required=True)
    ap.add_argument("--out-json", required=True)
    ap.add_argument(
        "--onnx",
        default=os.environ.get(ONNX_ENV, ""),
        help="YuNet ONNX model path (default: $CIVICAVATAR_FACEDET_ONNX)",
    )
    a = ap.parse_args(argv)
    if not a.onnx:
        ap.error(f"no face detector set: pass --onnx or set {ONNX_ENV}")
    frame(a.in_path, a.out_square, a.out_json, a.onnx)


if __name__ == "__main__":
    main(sys.argv[1:])
