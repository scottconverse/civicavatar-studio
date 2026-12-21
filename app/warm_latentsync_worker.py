"""Warm LatentSync 1.5 worker for CivicAvatar Studio (Video Twin).

Keeps the LatentSync models resident on the Radeon between twin jobs, so the
second job skips the 2-6 minute load.

Protocol (JSON lines on stdin -> JSON lines on stdout):
  stdin:  {"cmd":"render","video":"...","audio":"...","save_file":"...",
           "steps":10,"guidance":1.5,"deepcache":true}
  stdout: {"event":"worker_started"}
          {"event":"loading"}
          {"event":"ready","warm":false}
          {"event":"done","save_file":"...","wall_seconds":79.7,"peak_gpu_mib":12345.6}
          {"event":"error","message":"..."}

Settings (phase 4 contract): configs/unet/stage2.yaml, 10 steps, DeepCache on,
guidance 1.5. Env: HIP_VISIBLE_DEVICES=0,
TORCH_ROCM_AOTRITON_ENABLE_EXPERIMENTAL=1, CIVICAVATAR_LATENTSYNC_DIR
(the LatentSync source checkout, set by the app), CIVICAVATAR_LATENTSYNC_STEPS
(int 4-30, overrides the request).

Run with the LatentSync venv Python; the working directory is irrelevant
because the worker switches to the source folder itself. The folder may be the
checkout itself (holds `latentsync/` and `checkpoints/`) or an older "halo"
folder that keeps the checkout in `latentsync-src/`.
"""
import json
import os
import sys
import time

HALO = os.environ.get("CIVICAVATAR_LATENTSYNC_DIR", "")
if not HALO:
    # The app always sets this; the fallback keeps a manual run working when
    # the checkout sits next to this script.
    HALO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "LatentSync")
_halo_src = os.path.join(HALO, "latentsync-src")
SRC = _halo_src if os.path.isdir(_halo_src) else HALO
CONFIG = "configs/unet/stage2.yaml"
CKPT = "checkpoints/latentsync_unet.pt"
DEFAULT_STEPS = 10
STEPS_ENV = "CIVICAVATAR_LATENTSYNC_STEPS"
MIN_STEPS = 4
MAX_STEPS = 30
DEFAULT_GUIDANCE = 1.5
DEFAULT_DEEPCACHE = True

# The stock LatentSync mask (latentsync/utils/mask.png) reaches the bottom of
# the 256 px face crop, so some runs paint a patch on the neck under the chin.
# This repo mask is the same black region (rows 95-216) with every row from 217
# down white, so the neck is never regenerated.
MASK_ENV = "CIVICAVATAR_LATENTSYNC_MASK"
DEFAULT_MASK = os.path.join(
    os.path.dirname(os.path.abspath(__file__)), "assets", "latentsync_mask.png"
)


def emit(obj: dict) -> None:
    sys.stdout.write(json.dumps(obj, ensure_ascii=True) + "\n")
    sys.stdout.flush()


class StepsError(ValueError):
    """Raised when CIVICAVATAR_LATENTSYNC_STEPS or a request's steps is invalid."""


def resolve_steps(req=None, env=None) -> int:
    """Steps for the next job: CIVICAVATAR_LATENTSYNC_STEPS, else the request, else 10.

    Phase 4: 6 steps sometimes paints a pink streak at the right mouth corner,
    so the default is 10 (measured clean, LSE-C unchanged).
    """
    environ = os.environ if env is None else env
    raw = (environ.get(STEPS_ENV) or "").strip()
    if raw:
        try:
            value = int(raw)
        except ValueError as exc:
            raise StepsError(
                f"{STEPS_ENV} must be an integer {MIN_STEPS}-{MAX_STEPS}, got {raw!r}"
            ) from exc
        if not MIN_STEPS <= value <= MAX_STEPS:
            raise StepsError(
                f"{STEPS_ENV} must be {MIN_STEPS}-{MAX_STEPS}, got {value}"
            )
        return value
    request = req or {}
    try:
        value = int(request.get("steps", DEFAULT_STEPS))
    except (TypeError, ValueError) as exc:
        raise StepsError(f"request steps must be an integer, got {request.get('steps')!r}") from exc
    if not MIN_STEPS <= value <= MAX_STEPS:
        raise StepsError(f"request steps must be {MIN_STEPS}-{MAX_STEPS}, got {value}")
    return value


def resolve_mask_path(env=None, default=DEFAULT_MASK) -> str:
    """The LatentSync mask to use: CIVICAVATAR_LATENTSYNC_MASK or the repo asset."""
    environ = os.environ if env is None else env
    override = (environ.get(MASK_ENV) or "").strip()
    return override or default


def pick_dtype(torch):
    fp16_ok = torch.cuda.is_available() and torch.cuda.get_device_capability()[0] > 7
    return torch.float16 if fp16_ok else torch.float32


def _paste_surrounding_pixels_back_feathered(
    decoded_latents, pixel_values, masks, device, weight_dtype
):
    """Blend decoded pixels into a mouth mask with an inward feather."""
    import torch
    import torch.nn.functional as F

    pixel_values = pixel_values.to(device=device, dtype=weight_dtype)
    masks_f32 = masks.to(device=device, dtype=torch.float32)
    height, width = masks_f32.shape[-2:]
    radius = min(round(height / 16), (min(height, width) - 1) // 2)
    kernel_size = 2 * radius + 1
    pooled = F.avg_pool2d(
        masks_f32,
        kernel_size=(1, kernel_size),
        stride=1,
        padding=(0, radius),
        count_include_pad=False,
    )
    pooled = F.avg_pool2d(
        pooled,
        kernel_size=(kernel_size, 1),
        stride=1,
        padding=(radius, 0),
        count_include_pad=False,
    )

    alpha = ((pooled - 0.5) * 2.0).clamp(0.0, 1.0)
    alpha = alpha * alpha * (3.0 - 2.0 * alpha)
    alpha = (alpha * masks_f32).to(dtype=weight_dtype)
    return torch.lerp(pixel_values, decoded_latents, alpha)


def build_pipeline(config, ckpt, dtype):
    from diffusers import AutoencoderKL, DDIMScheduler
    from latentsync.models.unet import UNet3DConditionModel
    from latentsync.pipelines.lipsync_pipeline import LipsyncPipeline
    from latentsync.whisper.audio2feature import Audio2Feature
    from omegaconf import OmegaConf

    class _FeatheredLipsyncPipeline(LipsyncPipeline):
        @staticmethod
        def paste_surrounding_pixels_back(
            decoded_latents, pixel_values, masks, device, weight_dtype
        ):
            return _paste_surrounding_pixels_back_feathered(
                decoded_latents, pixel_values, masks, device, weight_dtype
            )

    scheduler = DDIMScheduler.from_pretrained("configs")
    if config.model.cross_attention_dim == 768:
        whisper_model_path = "checkpoints/whisper/small.pt"
    elif config.model.cross_attention_dim == 384:
        whisper_model_path = "checkpoints/whisper/tiny.pt"
    else:
        raise NotImplementedError("cross_attention_dim must be 768 or 384")

    audio_encoder = Audio2Feature(
        model_path=whisper_model_path,
        device="cuda",
        num_frames=config.data.num_frames,
        audio_feat_length=config.data.audio_feat_length,
    )
    vae = AutoencoderKL.from_pretrained("stabilityai/sd-vae-ft-mse", torch_dtype=dtype)
    vae.config.scaling_factor = 0.18215
    vae.config.shift_factor = 0
    unet, _ = UNet3DConditionModel.from_pretrained(
        OmegaConf.to_container(config.model), ckpt, device="cpu"
    )
    unet = unet.to(dtype=dtype)
    return _FeatheredLipsyncPipeline(
        vae=vae, audio_encoder=audio_encoder, unet=unet, scheduler=scheduler
    ).to("cuda")


def main() -> None:
    os.chdir(SRC)
    sys.path.insert(0, SRC)

    import torch
    from accelerate.utils import set_seed
    from DeepCache import DeepCacheSDHelper
    from omegaconf import OmegaConf

    config = OmegaConf.load(CONFIG)
    dtype = pick_dtype(torch)

    mask_path = resolve_mask_path()
    if not os.path.isfile(mask_path):
        message = f"LatentSync mask not found: {mask_path}"
        sys.stderr.write(message + "\n")
        sys.stderr.flush()
        emit({"event": "error", "message": message})
        sys.exit(2)

    try:
        default_steps = resolve_steps()
    except StepsError as exc:
        sys.stderr.write(str(exc) + "\n")
        sys.stderr.flush()
        emit({"event": "error", "message": str(exc)})
        sys.exit(2)
    sys.stderr.write(f"LatentSync default steps: {default_steps}\n")
    sys.stderr.flush()

    pipeline = None
    deepcache = None
    deepcache_on = False

    sys.stderr.write(f"LatentSync mask: {mask_path}\n")
    sys.stderr.flush()
    emit({"event": "worker_started", "mask": mask_path})

    for raw_line in sys.stdin:
        line = raw_line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except Exception as exc:  # noqa: BLE001 - report and keep the worker alive
            emit({"event": "error", "message": f"Invalid JSON: {exc}"})
            continue

        cmd = req.get("cmd")
        if cmd == "quit":
            break
        if cmd != "render":
            emit({"event": "error", "message": f"Unknown cmd: {cmd}"})
            continue

        video = req["video"]
        audio = req["audio"]
        save_file = req["save_file"]
        try:
            steps = resolve_steps(req)
        except StepsError as exc:
            emit({"event": "error", "message": str(exc)})
            continue
        guidance = float(req.get("guidance", DEFAULT_GUIDANCE))
        want_deepcache = bool(req.get("deepcache", DEFAULT_DEEPCACHE))
        sys.stderr.write(f"LatentSync steps: {steps}\n")
        sys.stderr.flush()

        try:
            warm = pipeline is not None
            if pipeline is None:
                emit({"event": "loading"})
                pipeline = build_pipeline(config, CKPT, dtype)
            if want_deepcache and not deepcache_on:
                deepcache = DeepCacheSDHelper(pipe=pipeline)
                deepcache.set_params(cache_interval=3, cache_branch_id=0)
                deepcache.enable()
                deepcache_on = True
            elif not want_deepcache and deepcache_on and deepcache is not None:
                deepcache.disable()
                deepcache_on = False
            emit({"event": "ready", "warm": warm, "steps": steps})

            tmp_dir = os.path.join(os.path.dirname(os.path.abspath(save_file)), "lstmp")
            os.makedirs(tmp_dir, exist_ok=True)

            set_seed(1247)
            torch.cuda.synchronize()
            torch.cuda.empty_cache()
            torch.cuda.reset_peak_memory_stats()
            t0 = time.time()
            pipeline(
                video_path=video,
                audio_path=audio,
                video_out_path=save_file,
                num_frames=config.data.num_frames,
                num_inference_steps=steps,
                guidance_scale=guidance,
                weight_dtype=dtype,
                width=config.data.resolution,
                height=config.data.resolution,
                mask_image_path=mask_path,
                temp_dir=tmp_dir,
            )
            torch.cuda.synchronize()
            wall = time.time() - t0
            peak = torch.cuda.max_memory_allocated() / 2 ** 20
            emit({
                "event": "done",
                "save_file": save_file,
                "wall_seconds": round(wall, 1),
                "peak_gpu_mib": round(peak, 1),
                "steps": steps,
                "guidance": guidance,
                "deepcache": want_deepcache,
            })
        except Exception as exc:  # noqa: BLE001 - report, keep the worker warm
            emit({"event": "error", "message": str(exc)})


if __name__ == "__main__":
    main()
