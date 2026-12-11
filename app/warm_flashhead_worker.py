"""
Warm persistent SoulX-FlashHead worker for CivicAvatar Studio.
Keeps the selected model (lite or pro) resident on the AMD Radeon 8060S GPU
between renders so clips after the first start in ~1 second instead of reloading 7+ GB.

Protocol (JSON lines on stdin -> JSON lines on stdout):
  stdin:  {"cmd":"render","model_type":"pro","cond_image":"...","audio_path":"...","save_file":"...","audio_encode_mode":"once"}
  stdout: {"event":"loading","model_type":"pro"}
          {"event":"ready","model_type":"pro"}
          {"event":"chunk","current":1,"total":18,"vram":6.42}
          {"event":"done","save_file":"..."}
"""
import gc
import json
import os
import sys
import time
from collections import deque

import librosa
import numpy as np
import torch

# Ensure SoulX-FlashHead-ROCm repo is on sys.path (cwd is set to FLASHHEAD_REPO)
sys.path.insert(0, os.getcwd())
from chunk_math import chunk_count
from preroll import build_preroll, skip_frames_iter
from seam_blend import join_chunks
from generate_video import StreamingVideoWriter, _resolve_output_path
from flash_head.inference import (
    get_audio_embedding,
    get_base_data,
    get_infer_params,
    get_pipeline,
    run_pipeline,
)


# Hidden speech pre-roll: 1.0 s (25 frames); 0.88 s put the first word on a chunk join and broke lip sync.
PREROLL_SEC = 1.0
PREROLL_FADE_SEC = 0.12


def emit(obj: dict) -> None:
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def main() -> None:
    ckpt_dir = os.environ["CIVICAVATAR_CKPT_DIR"]
    wav2vec_dir = os.environ["CIVICAVATAR_WAV2VEC_DIR"]

    pipeline = None
    loaded_model_type = None

    emit({"event": "worker_started"})

    for raw_line in sys.stdin:
        line = raw_line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except Exception as e:
            emit({"event": "error", "message": f"Invalid JSON: {e}"})
            continue

        if req.get("cmd") == "quit":
            break

        if req.get("cmd") != "render":
            emit({"event": "error", "message": f"Unknown cmd: {req.get('cmd')}"})
            continue

        model_type = req.get("model_type", "lite")
        cond_image = req["cond_image"]
        audio_path = req["audio_path"]
        save_file = _resolve_output_path(req["save_file"])
        audio_mode = req.get("audio_encode_mode", "once")
        base_seed = int(req.get("base_seed", 42))

        try:
            if pipeline is None or loaded_model_type != model_type:
                if pipeline is not None:
                    del pipeline
                    pipeline = None
                    gc.collect()
                    torch.cuda.empty_cache()
                emit({"event": "loading", "model_type": model_type})
                torch.manual_seed(base_seed)
                np.random.seed(base_seed)
                pipeline = get_pipeline(
                    world_size=1,
                    ckpt_dir=ckpt_dir,
                    wav2vec_dir=wav2vec_dir,
                    model_type=model_type,
                    dtype="bfloat16" if model_type == "pro" else "float16",
                    attention_backend="sdpa",
                    compile_model=False,
                    compile_vae=False,
                    compile_strategy="regional",
                    detailed_timing=False,
                    rope_implementation="legacy",
                    motion_cache_mode="reencode",
                )
                loaded_model_type = model_type
                emit({"event": "ready", "model_type": model_type})
            else:
                emit({"event": "ready", "model_type": model_type, "warm": True})

            torch.manual_seed(base_seed)
            np.random.seed(base_seed)
            get_base_data(
                pipeline,
                cond_image_path_or_dir=cond_image,
                base_seed=base_seed,
                use_face_crop=False,
            )
            infer_params = get_infer_params()
            sample_rate = infer_params["sample_rate"]
            tgt_fps = infer_params["tgt_fps"]
            cached_audio_duration = infer_params["cached_audio_duration"]
            frame_num = infer_params["frame_num"]
            motion_frames_num = infer_params["motion_frames_num"]
            slice_len = frame_num - motion_frames_num

            speech, _ = librosa.load(audio_path, sr=sample_rate, mono=True)
            # Hidden pre-roll so the still photo is already in motion at the first word;
            # the prepended frames are rendered, then dropped below.
            speech, preroll_skip = build_preroll(
                speech, sample_rate, tgt_fps, PREROLL_SEC, PREROLL_FADE_SEC
            )
            dur_sec = len(speech) / float(sample_rate)
            # Auto-use 'once' for <= 180s for smoother lip co-articulation; 'stream' for long videos
            effective_mode = "stream" if dur_sec > 180.0 else audio_mode

            slice_samples = slice_len * sample_rate // tgt_fps
            frame_samples = frame_num * sample_rate // tgt_fps

            writer = StreamingVideoWriter(save_file, fps=tgt_fps, async_write=True)
            try:
                if effective_mode == "once":
                    rem = (len(speech) - frame_samples) % slice_samples
                    if len(speech) < frame_samples:
                        speech = np.concatenate([speech, np.zeros(frame_samples - len(speech) + slice_samples, dtype=speech.dtype)])
                    elif rem > 0:
                        speech = np.concatenate([speech, np.zeros(slice_samples - rem, dtype=speech.dtype)])
                    emb_all = get_audio_embedding(pipeline, speech)
                    # Render one more window than the old (emb - frame) // slice, which was one
                    # chunk short and let finalize's -shortest cut real speech off the end.
                    n_chunks = chunk_count(emb_all.shape[1], frame_num, slice_len)

                    def render_chunks():
                        for idx in range(n_chunks):
                            emb_chunk = emb_all[
                                :, idx * slice_len : idx * slice_len + frame_num
                            ].contiguous()
                            t0 = time.time()
                            vid = run_pipeline(pipeline, emb_chunk)
                            sec = round(time.time() - t0, 2)
                            vram = round(torch.cuda.max_memory_allocated() / (1024 ** 3), 2)
                            emit({
                                "event": "chunk",
                                "current": idx + 1,
                                "total": n_chunks,
                                "vram": vram,
                                "sec": sec,
                            })
                            yield vid
                            del vid

                    # Crossfade each seam; frame total matches the old hard cut.
                    for seg in skip_frames_iter(
                        join_chunks(render_chunks(), motion_frames_num), preroll_skip
                    ):
                        writer.append(seg)
                else:
                    cached_sum = sample_rate * cached_audio_duration
                    end_idx = cached_audio_duration * tgt_fps
                    start_idx = end_idx - frame_num
                    dq = deque([0.0] * cached_sum, maxlen=cached_sum)
                    rem = len(speech) % slice_samples
                    if rem > 0:
                        speech = np.concatenate([speech, np.zeros(slice_samples - rem, dtype=speech.dtype)])
                    slices = speech.reshape(-1, slice_samples)
                    total = len(slices)

                    def render_stream():
                        for idx, sl in enumerate(slices):
                            t0 = time.time()
                            dq.extend(sl.tolist())
                            emb = get_audio_embedding(pipeline, np.array(dq), start_idx, end_idx)
                            vid = run_pipeline(pipeline, emb)
                            sec = round(time.time() - t0, 2)
                            vram = round(torch.cuda.max_memory_allocated() / (1024 ** 3), 2)
                            emit({
                                "event": "chunk",
                                "current": idx + 1,
                                "total": total,
                                "vram": vram,
                                "sec": sec,
                            })
                            yield vid
                            del vid

                    # The stream path drops every chunk's head, including the first.
                    for seg in skip_frames_iter(
                        join_chunks(
                            render_stream(), motion_frames_num, drop_first_head=True
                        ),
                        preroll_skip,
                    ):
                        writer.append(seg)

                writer.finalize(audio_path)
                emit({"event": "done", "save_file": save_file})
            except BaseException:
                writer.abort()
                raise
        except Exception as e:
            emit({"event": "error", "message": str(e)})


if __name__ == "__main__":
    main()
