# SPDX-License-Identifier: GPL-3.0-or-later
"""Local RobustVideoMatting (RVM) person-cutout compositor, a separate add-on.

This program is part of the RVM cutout add-on, not of CivicAvatar itself.
CivicAvatar (Apache-2.0) starts it as a separate process and passes file paths;
no CivicAvatar code imports this module.

100% local, zero cloud APIs. Runs RVM MobileNetV3/ResNet50 (PyTorch) to extract
a temporally-consistent, flicker-free alpha matte of the presenter, then
composites onto a broadcast studio backdrop, bokeh-blurred room, or any custom
image/slide/video background (full center or Picture-in-Picture).
"""
import argparse
import json
from collections import deque
import os
import subprocess
import sys
import time
import numpy as np
import torch

# The add-on folder holds the RobustVideoMatting checkout and the weights.
# CIVICAVATAR_MATTING_DIR overrides it (the app sets it to the add-on folder;
# a developer may point it at a shared model folder).
ADDON_DIR = os.path.dirname(os.path.abspath(__file__))
MATTING_DIR = os.environ.get("CIVICAVATAR_MATTING_DIR") or ADDON_DIR
RVM_REPO = (
    os.path.join(MATTING_DIR, "RobustVideoMatting")
    if os.path.isdir(os.path.join(MATTING_DIR, "RobustVideoMatting"))
    else MATTING_DIR
)
RVM_RESNET = os.path.join(MATTING_DIR, "rvm_resnet50.pth")
RVM_MOBILE = os.path.join(MATTING_DIR, "rvm_mobilenetv3.pth")

# FFmpeg is called by full path when the app supplies one (sealed tools folder).
FFMPEG = os.environ.get("CIVICAVATAR_FFMPEG") or "ffmpeg"
FFPROBE = os.environ.get("CIVICAVATAR_FFPROBE") or "ffprobe"

CANVAS_W, CANVAS_H = 1920, 1080
CROP_W_916 = 608
STILL_FEATHER = 24

# Full-frame cutout edge stability (center + static fill path).
ALPHA_WARMUP = 10       # RVM rec warm-up passes on frame 0 (outputs discarded)
ALPHA_TEMPORAL_MEDIAN = 5
ALPHA_HARDEN = (0.2, 0.8)


def center_fallback(img_w, img_h):
    """Centered square: 1080 for a 1080+ canvas, else the largest one.

    Copied from the Apache-2.0 CivicAvatar helper `app/frame_portrait.py` so
    this add-on stays a self-contained package (Apache-2.0 is GPL-3.0
    compatible).
    """
    max_s = min(img_h, img_w)
    s = 1080 if max_s >= 1080 else max_s
    x0 = (img_w - s) // 2
    y0 = (img_h - s) // 2
    return x0, y0, s


def square_from_meta(meta, canvas_w=CANVAS_W, canvas_h=CANVAS_H):
    """Return (x, y, size) for the face square from a portrait_16x9.json dict.

    Falls back to the old centered placement (420, 0, 1080 on 1920x1080)
    when the metadata is missing or malformed.
    """
    if meta:
        try:
            return int(meta["x"]), int(meta["y"]), int(meta["size"])
        except (KeyError, TypeError, ValueError):
            pass
    return center_fallback(canvas_w, canvas_h)


def square_meta_path(room_bg):
    """Path of portrait_16x9.json that sits next to the room still, or None."""
    if not room_bg:
        return None
    return os.path.join(os.path.dirname(os.path.abspath(room_bg)), "portrait_16x9.json")


def load_square(room_bg, canvas_w=CANVAS_W, canvas_h=CANVAS_H):
    """Read the face square from the JSON beside room_bg (fallback: centered)."""
    meta = None
    path = square_meta_path(room_bg)
    if path:
        try:
            with open(path, "r", encoding="utf-8") as f:
                meta = json.load(f)
        except (OSError, ValueError):
            meta = None
    return square_from_meta(meta, canvas_w, canvas_h)


def crop_window_x(face_cx, canvas_w=CANVAS_W, crop_w=CROP_W_916):
    """Left edge of a 9:16 crop window centred on the face, clamped inside the canvas."""
    wx = int(round(face_cx)) - crop_w // 2
    return max(0, min(canvas_w - crop_w, wx))


def square_edge_feather(x, y, size, canvas_w=CANVAS_W, canvas_h=CANVAS_H, px=STILL_FEATHER):
    """Feather width per edge (left, right, top, bottom) for the moving square.

    Edges that sit on the frame border are not feathered.
    """
    return (
        px if x > 0 else 0,
        px if x + size < canvas_w else 0,
        px if y > 0 else 0,
        px if y + size < canvas_h else 0,
    )


def square_blend_mask(size, feather=(0, 0, 0, 0)):
    """Feather mask (float32, `size` x `size`) for the moving square over the still.

    1 in the interior; on each edge that carries a feather width the outermost
    pixel is 0 and the mask ramps back to 1 over `feather` px. An edge with
    feather 0 (it sits on the frame border) stays fully opaque up to the edge.
    """
    size = int(size)
    fl, fr, ft, fb = (max(0, min(int(v), size // 2)) for v in feather)

    def axis(n, a, b):
        r = np.ones(n, dtype=np.float32)
        if a:
            r[:a] = np.linspace(0.0, 1.0, a, dtype=np.float32)
        if b:
            r[n - b:] = np.linspace(1.0, 0.0, b, dtype=np.float32)
        return r

    rx = axis(size, fl, fr)
    ry = axis(size, ft, fb)
    return np.minimum(ry[:, None], rx[None, :])


def build_room_frame_video(
    room_bg, fg_mp4, out_room_mp4, ox, oy, fg_size, feather, fps,
    canvas_w=CANVAS_W, canvas_h=CANVAS_H,
):
    """Step 1: still room photo + feathered moving square -> full-room video.

    The presenter square is blended into the still photo with the mask from
    `square_blend_mask`, so RVM later sees one continuous person in the room
    instead of a person cut off at the square edge.
    """
    mask = square_blend_mask(fg_size, feather)
    mask_png = out_room_mp4 + ".mask.png"
    write_gray_png(mask, mask_png)
    fc = (
        f"[0:v]scale={canvas_w}:{canvas_h}:force_original_aspect_ratio=increase,"
        f"crop={canvas_w}:{canvas_h},setsar=1[still];"
        f"[1:v]scale={fg_size}:{fg_size}:flags=lanczos,format=yuva420p[fg];"
        f"[2:v]format=gray[mk];[fg][mk]alphamerge[fg_a];"
        f"[still][fg_a]overlay={ox}:{oy}:shortest=1[v]"
    )
    cmd = [
        FFMPEG, "-y", "-v", "error",
        "-loop", "1", "-framerate", f"{fps:.4f}", "-i", room_bg,
        "-i", fg_mp4,
        "-i", mask_png,
        "-filter_complex", fc, "-map", "[v]",
        "-an", "-r", f"{fps:.4f}",
        "-c:v", "libx264", "-preset", "fast", "-crf", "14", "-pix_fmt", "yuv420p",
        out_room_mp4,
    ]
    try:
        subprocess.check_call(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    finally:
        if os.path.exists(mask_png):
            os.remove(mask_png)


def is_looping_video_bg(bg_mode, bg_file):
    return bool(bg_mode == "custom" and bg_file and os.path.exists(bg_file) and is_video_file(bg_file))


def static_fill_enabled(layout, bg_mode, bg_file, room_bg):
    return (
        layout != "pip_br"
        and bool(room_bg)
        and os.path.exists(room_bg)
        and not is_looping_video_bg(bg_mode, bg_file)
    )


def _device():
    return torch.device("cuda" if torch.cuda.is_available() else "cpu")


def _load_matting_model(device):
    if not (os.path.exists(RVM_RESNET) or os.path.exists(RVM_MOBILE)):
        raise SystemExit(
            "RVM weights not found. Install the cutout add-on or set "
            f"CIVICAVATAR_MATTING_DIR (looked in {MATTING_DIR})."
        )
    if RVM_REPO not in sys.path:
        sys.path.insert(0, RVM_REPO)
    try:
        from model import MattingNetwork
    except ImportError as exc:
        raise SystemExit(
            "RobustVideoMatting code not found. Install the cutout add-on or set "
            f"CIVICAVATAR_MATTING_DIR (looked in {RVM_REPO})."
        ) from exc

    if os.path.exists(RVM_RESNET):
        backbone, weights = "resnet50", RVM_RESNET
    else:
        backbone, weights = "mobilenetv3", RVM_MOBILE
    model = MattingNetwork(backbone).eval().to(device)
    model.load_state_dict(torch.load(weights, map_location=device, weights_only=True))
    return model, backbone


def _clean_alpha(pha):
    # Clean alpha floor: drop faint <18% chair/shadow ghosts while keeping soft hair edges
    return ((pha - 0.18) / 0.82).clamp(0.0, 1.0)


def _median_of_window(window):
    """Per-pixel median of a list of same-shaped torch tensors (odd or even count).

    The middle element of the sorted stack is used for even counts too, so the
    result is always one of the input values (no averaging of neighbours).
    """
    window = list(window)
    stacked = torch.stack(window, dim=0)
    return stacked.sort(dim=0).values[len(window) // 2]


def temporal_median_frames(frames, k):
    """Streaming per-pixel temporal median over a k-frame window (k odd).

    Yields exactly one frame per input frame. At the ends the window shrinks
    (clamped to the available frames), keeping the count in == out.
    """
    if k <= 1:
        for f in frames:
            yield f
        return
    h = k // 2
    buf = deque()  # frames buf_start .. buf_start + len(buf) - 1
    buf_start = 0
    it = iter(frames)
    exhausted = False
    out_i = 0
    while True:
        while not exhausted and buf_start + len(buf) - 1 < out_i + h:
            try:
                buf.append(next(it))
            except StopIteration:
                exhausted = True
        if out_i > buf_start + len(buf) - 1:
            break
        lo = max(0, out_i - h)
        hi = min(buf_start + len(buf) - 1, out_i + h)
        yield _median_of_window(buf[j - buf_start] for j in range(lo, hi + 1))
        drop_before = max(0, out_i + 1 - h)
        while buf_start < drop_before and buf:
            buf.popleft()
            buf_start += 1
        out_i += 1


def harden_alpha(alpha, lo, hi):
    """Smoothstep edge harden: alpha <= lo -> 0, alpha >= hi -> 1, monotonic between."""
    y = ((alpha - lo) / (hi - lo)).clamp(0.0, 1.0)
    return y * y * (3.0 - 2.0 * y)


def write_gray_png(alpha, path):
    """Write a float alpha array (0..1) as an 8-bit gray PNG via ffmpeg."""
    h, w = alpha.shape
    u8 = np.clip(alpha * 255.0, 0, 255).astype(np.uint8)
    p = subprocess.Popen(
        [
            FFMPEG, "-y", "-v", "error",
            "-f", "rawvideo", "-pix_fmt", "gray", "-s", f"{w}x{h}",
            "-i", "-", "-frames:v", "1", path,
        ],
        stdin=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    p.communicate(u8.tobytes())
    if p.returncode != 0:
        raise RuntimeError(f"write_gray_png failed ({p.returncode}) for {path}")


def probe_video(path: str):
    cmd = [
        FFPROBE, "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=width,height,r_frame_rate",
        "-of", "default=noprint_wrappers=1:nokey=1", path,
    ]
    out = subprocess.check_output(cmd, text=True).strip().splitlines()
    w, h = int(out[0]), int(out[1])
    fps_str = out[2] if len(out) > 2 else "25/1"
    if "/" in fps_str:
        num, den = fps_str.split("/")
        fps = float(num) / max(1.0, float(den))
    else:
        fps = float(fps_str)
    return w, h, fps


def generate_alpha_matte(
    fg_mp4: str,
    alpha_mp4: str,
    w: int,
    h: int,
    fps: float,
    feather=(48, 48, 0, 0),
    downsample=1.0,
    warmup=0,
    temporal_median=1,
    harden=None,
):
    device = _device()
    model, backbone = _load_matting_model(device)
    fl, fr, ft, fb = (max(0, int(v)) for v in feather)
    fl, fr = min(fl, w // 2), min(fr, w // 2)
    ft, fb = min(ft, h // 2), min(fb, h // 2)

    reader = subprocess.Popen(
        [
            FFMPEG, "-v", "error", "-i", fg_mp4,
            "-f", "rawvideo", "-pix_fmt", "rgb24", "-",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    writer = subprocess.Popen(
        [
            FFMPEG, "-y", "-v", "error",
            "-f", "rawvideo", "-pix_fmt", "gray", "-s", f"{w}x{h}", "-r", f"{fps:.4f}",
            "-i", "-",
            "-c:v", "libx264", "-preset", "ultrafast", "-crf", "12", "-pix_fmt", "yuv420p",
            alpha_mp4,
        ],
        stdin=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )

    frame_bytes = w * h * 3
    rec = [None, None, None, None]
    frames = 0
    t0 = time.time()

    def to_src(raw):
        arr = np.frombuffer(raw, dtype=np.uint8).reshape(h, w, 3)
        return (
            torch.from_numpy(arr.copy())
            .permute(2, 0, 1).unsqueeze(0).float().div_(255.0).to(device)
        )

    def raw_frames():
        # The first frame may already be consumed by the rec warm-up below.
        first = reader.stdout.read(frame_bytes)
        if len(first) == frame_bytes:
            yield first
        while True:
            raw = reader.stdout.read(frame_bytes)
            if len(raw) < frame_bytes:
                break
            yield raw

    def clean_alphas():
        # RVM keeps recurrent state (rec); running frame 0 warmup times first,
        # discarding the outputs, lets the matte settle before the real start.
        warmed = False
        for raw in raw_frames():
            src = to_src(raw)
            if not warmed:
                for _ in range(max(0, int(warmup))):
                    _, _, *new_rec = model(src, *rec, downsample_ratio=downsample)
                    rec[:] = new_rec
                warmed = True
            _, pha, *new_rec = model(src, *rec, downsample_ratio=downsample)
            rec[:] = new_rec
            yield _clean_alpha(pha)

    def finished_alphas():
        for pha_clean in temporal_median_frames(clean_alphas(), int(temporal_median)):
            if harden:
                pha_clean = harden_alpha(pha_clean, harden[0], harden[1])
            # Per-edge feather: the moving square blends into the still body (24 px
            # on edges inside the frame) or, for PiP, gets the old 48 px L/R soften.
            if fl:
                pha_clean[..., :fl] *= torch.linspace(
                    0.0, 1.0, fl, device=device, dtype=pha_clean.dtype
                )
            if fr:
                pha_clean[..., -fr:] *= torch.linspace(
                    0.0, 1.0, fr, device=device, dtype=pha_clean.dtype
                ).flip(0)
            if ft:
                pha_clean[:, :, :ft, :] *= torch.linspace(
                    0.0, 1.0, ft, device=device, dtype=pha_clean.dtype
                ).view(1, 1, -1, 1)
            if fb:
                pha_clean[:, :, -fb:, :] *= torch.linspace(
                    0.0, 1.0, fb, device=device, dtype=pha_clean.dtype
                ).flip(0).view(1, 1, -1, 1)
            yield pha_clean

    with torch.no_grad():
        for pha_clean in finished_alphas():
            pha_u8 = (pha_clean.squeeze(0).squeeze(0) * 255.0).byte().cpu().numpy()
            writer.stdin.write(pha_u8.tobytes())
            frames += 1

    reader.stdout.close()
    reader.wait()
    writer.stdin.close()
    writer.wait()
    dt = max(0.01, time.time() - t0)
    print(f"RVM ({backbone}) matted {frames} frames in {dt:.2f}s ({frames / dt:.1f} FPS) on {device}", flush=True)


def is_video_file(path: str) -> bool:
    ext = os.path.splitext(path)[1].lower()
    return ext in {".mp4", ".webm", ".mov", ".mkv", ".avi", ".m4v"}


def composite_cutout(
    fg_mp4: str,
    alpha_mp4: str,
    out_mp4: str,
    aspect: str,
    bg_mode: str,
    bg_file: str,
    room_bg: str,
    layout: str,
    room_mp4: str = "",
):
    pip = layout == "pip_br"
    if pip:
        tw, th = (1920, 1080) if aspect == "16:9" else (1080, 1920)
    else:
        # Center layout is always built on the 1920x1080 portrait canvas; 9:16 is
        # a crop of that frame around the face (step 3).
        tw, th = CANVAS_W, CANVAS_H
    inputs = []
    bg_filter = ""

    if bg_mode == "custom" and bg_file and os.path.exists(bg_file):
        if is_video_file(bg_file):
            inputs += ["-stream_loop", "-1", "-i", bg_file]
        else:
            inputs += ["-i", bg_file]
        bg_filter = f"[0:v]scale={tw}:{th}:force_original_aspect_ratio=increase,crop={tw}:{th},setsar=1[bg]"
    elif bg_mode == "blur_room" and room_bg and os.path.exists(room_bg):
        inputs += ["-i", room_bg]
        bg_filter = f"[0:v]scale={tw}:{th}:force_original_aspect_ratio=increase,crop={tw}:{th},gblur=sigma=24,eq=brightness=-0.06:saturation=0.92,setsar=1[bg]"
    elif bg_mode == "studio_news":
        inputs += ["-f", "lavfi", "-i", f"color=c=#0f1d36:s={tw}x{th}:r=25"]
        bg_filter = (
            f"[0:v]geq=r='clip(14+30*(1-hypot(X-W/2,Y-H*0.35)/(W*0.7)),0,255)':"
            f"g='clip(32+58*(1-hypot(X-W/2,Y-H*0.35)/(W*0.7)),0,255)':"
            f"b='clip(62+85*(1-hypot(X-W/2,Y-H*0.35)/(W*0.7)),0,255)',"
            f"setsar=1[bg]"
        )
    elif bg_mode == "studio_emerald":
        inputs += ["-f", "lavfi", "-i", f"color=c=#0b2422:s={tw}x{th}:r=25"]
        bg_filter = (
            f"[0:v]geq=r='clip(10+22*(1-hypot(X-W/2,Y-H*0.35)/(W*0.68)),0,255)':"
            f"g='clip(36+64*(1-hypot(X-W/2,Y-H*0.35)/(W*0.68)),0,255)':"
            f"b='clip(38+54*(1-hypot(X-W/2,Y-H*0.35)/(W*0.68)),0,255)',"
            f"setsar=1[bg]"
        )
    elif bg_mode == "studio_warm":
        inputs += ["-f", "lavfi", "-i", f"color=c=#241811:s={tw}x{th}:r=25"]
        bg_filter = (
            f"[0:v]geq=r='clip(36+68*(1-hypot(X-W/2,Y-H*0.32)/(W*0.7)),0,255)':"
            f"g='clip(24+44*(1-hypot(X-W/2,Y-H*0.32)/(W*0.7)),0,255)':"
            f"b='clip(16+22*(1-hypot(X-W/2,Y-H*0.32)/(W*0.7)),0,255)',"
            f"setsar=1[bg]"
        )
    elif bg_mode == "studio_light":
        inputs += ["-f", "lavfi", "-i", f"color=c=#dde3ec:s={tw}x{th}:r=25"]
        bg_filter = (
            f"[0:v]geq=r='clip(212+34*(1-hypot(X-W/2,Y-H*0.35)/(W*0.75)),0,255)':"
            f"g='clip(218+30*(1-hypot(X-W/2,Y-H*0.35)/(W*0.75)),0,255)':"
            f"b='clip(226+24*(1-hypot(X-W/2,Y-H*0.35)/(W*0.75)),0,255)',"
            f"setsar=1[bg]"
        )
    elif bg_mode == "studio_editorial":
        inputs += ["-f", "lavfi", "-i", f"color=c=#1c1528:s={tw}x{th}:r=25"]
        bg_filter = (
            f"[0:v]geq=r='clip(28+58*(1-hypot(X-W*0.5,Y-H*0.35)/(W*0.72)),0,255)':"
            f"g='clip(20+32*(1-hypot(X-W*0.5,Y-H*0.35)/(W*0.72)),0,255)':"
            f"b='clip(46+58*(1-hypot(X-W*0.5,Y-H*0.35)/(W*0.72)),0,255)',"
            f"setsar=1[bg]"
        )
    else:
        # studio_dark: sleek modern dark slate studio gradient
        inputs += ["-f", "lavfi", "-i", f"color=c=#0e1628:s={tw}x{th}:r=25"]
        bg_filter = (
            f"[0:v]geq=r='clip(16+24*(1-hypot(X-W/2,Y-H*0.3)/(W*0.65)),0,255)':"
            f"g='clip(24+34*(1-hypot(X-W/2,Y-H*0.3)/(W*0.65)),0,255)':"
            f"b='clip(40+54*(1-hypot(X-W/2,Y-H*0.3)/(W*0.65)),0,255)',"
            f"setsar=1[bg]"
        )

    # Note: for generated lavfi gradients, bake 1 frame to avoid per-frame geq cost!
    tmp_bg_png = None
    if bg_mode in {"studio_dark", "studio_news", "studio_emerald", "studio_warm", "studio_light", "studio_editorial"}:
        tmp_bg_png = out_mp4 + ".bg.png"
        subprocess.check_call(
            [FFMPEG, "-y", "-v", "error"] + inputs + ["-vf", bg_filter.replace("[0:v]", "").replace("[bg]", ""), "-frames:v", "1", tmp_bg_png],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        inputs = ["-i", tmp_bg_png]
        bg_filter = "[0:v]setsar=1[bg]"

    if pip:
        fg_size = 500 if aspect == "16:9" else 420
        ox = tw - fg_size - 40
        oy = th - fg_size
    else:
        # Real place and size of the moving face square (portrait_16x9.json).
        ox, oy, fg_size = load_square(room_bg, tw, th)

    is_looping_bg = is_looping_video_bg(bg_mode, bg_file)
    overlay_opts = f"{ox}:{oy}:shortest=1" if is_looping_bg else f"{ox}:{oy}"
    fg_chain = (
        f"[1:v]scale={fg_size}:{fg_size}:flags=lanczos,unsharp=5:5:0.45:3:3:0.0,format=yuva420p[fg];"
        f"[2:v]scale={fg_size}:{fg_size}:flags=bilinear,format=gray[mask];"
        f"[fg][mask]alphamerge[fg_a];"
    )

    if room_mp4:
        # Full real-room frame already carries the presenter blended into the
        # still photo; RVM matted that whole frame, so no hole/underlay at all.
        fc = (
            f"{bg_filter};"
            f"[3:v]format=rgb24[room];"
            f"[2:v]format=gray[room_a];"
            f"[room][room_a]alphamerge[room_p];"
            f"[bg][room_p]overlay=0:0[v]"
        )
    else:
        fc = f"{bg_filter};{fg_chain}[bg][fg_a]overlay={overlay_opts}[v]"

    map_out = "[v]"
    if not pip and aspect != "16:9":
        face_cx = ox + fg_size / 2.0
        wx = crop_window_x(face_cx, tw, CROP_W_916)
        fc += f";[v]crop={CROP_W_916}:{th}:{wx}:0,scale=1080:1920:flags=lanczos,unsharp=5:5:0.6:5:5:0.0[vout]"
        map_out = "[vout]"

    cmd = [FFMPEG, "-y", "-v", "error"] + inputs + ["-i", fg_mp4, "-i", alpha_mp4]
    if room_mp4:
        cmd += ["-i", room_mp4]
    cmd += [
        "-filter_complex", fc,
        "-map", map_out, "-map", "1:a:0",
        "-c:v", "libx264", "-preset", "fast", "-crf", "18",
        "-pix_fmt", "yuv420p", "-c:a", "copy", "-movflags", "+faststart",
        out_mp4,
    ]
    try:
        subprocess.check_call(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    finally:
        if tmp_bg_png and os.path.exists(tmp_bg_png):
            os.remove(tmp_bg_png)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--fg", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--aspect", default="16:9")
    ap.add_argument("--bg_mode", default="studio_dark")
    ap.add_argument("--bg_file", default="")
    ap.add_argument("--room_bg", default="")
    ap.add_argument("--layout", default="center")
    args = ap.parse_args()

    w, h, fps = probe_video(args.fg)
    alpha_mp4 = args.out + ".alpha.mp4"
    # PiP keeps the old 48 px left/right soften and mats only the 512 square.
    feather = (48, 48, 0, 0)
    # Center layout with a still room behind the presenter: build the full
    # real-room frame (still photo + feathered moving square) and matte that,
    # so the jacket/body stay solid and no line shows at the square edge.
    full_frame = args.layout != "pip_br" and static_fill_enabled(
        args.layout, args.bg_mode, args.bg_file, args.room_bg
    )
    room_mp4 = args.out + ".room.mp4" if full_frame else ""
    try:
        if full_frame:
            sx, sy, ssize = load_square(args.room_bg)
            build_room_frame_video(
                args.room_bg, args.fg, room_mp4, sx, sy, ssize,
                square_edge_feather(sx, sy, ssize), fps,
            )
            generate_alpha_matte(
                room_mp4, alpha_mp4, CANVAS_W, CANVAS_H, fps,
                feather=(0, 0, 0, 0), downsample=0.25,
                warmup=ALPHA_WARMUP,
                temporal_median=ALPHA_TEMPORAL_MEDIAN,
                harden=ALPHA_HARDEN,
            )
            composite_cutout(
                args.fg, alpha_mp4, args.out,
                args.aspect, args.bg_mode, args.bg_file, args.room_bg, args.layout,
                room_mp4=room_mp4,
            )
        else:
            if args.layout != "pip_br":
                sx, sy, ssize = load_square(args.room_bg)
                feather = square_edge_feather(sx, sy, ssize)
            generate_alpha_matte(args.fg, alpha_mp4, w, h, fps, feather)
            composite_cutout(
                args.fg, alpha_mp4, args.out,
                args.aspect, args.bg_mode, args.bg_file, args.room_bg, args.layout,
            )
    finally:
        for tmp in (alpha_mp4, room_mp4):
            if tmp and os.path.exists(tmp):
                os.remove(tmp)


if __name__ == "__main__":
    main()
