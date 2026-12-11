# Components and licences (Phase 6, draft)

Every part the app loads or starts at run time, found by following the code (not the folder
names). Sizes are the files on the development PC, in decimal GB. Paths in this file use
placeholders: `<models folder>`, `<tools folder>`, `<data folder>`.

Checked on 2026-12-10. Hash values are in `setup/manifest.draft.json`; the final, download-ready manifest is `setup/manifest.json` (Phase 6 wave 4).

## How this list was checked

- Rust: every `Command::new` and every configured executable/Python path in `rust-app/src/`.
- Python: every entry script under `app/` and its model loads (`from_pretrained`, `torch.load`,
  `load_state_dict`, checkpoint paths).
- Upstream trees: `git remote -v`, `git rev-parse HEAD`, `git status --porcelain` in the two
  upstream checkouts and in the RVM checkout.
- Environments: `pyvenv.cfg`; `<env python> -c "import torch; print(torch.__file__)"`; module
  `__file__` for the key packages; `pip list --format=freeze`.
- Weights: file size and SHA-256 on disk; Hugging Face download metadata for revision; model card
  for licence.

## Programs

| Part | Used for | Version / commit | Size | Licence | Source | Download at setup |
|---|---|---|---|---|---|---|
| `civic-avatar.exe` (ours) | Rust server and CLI; starts every other part | 0.3.0 (Cargo) | 8.9 MB | project licence, not chosen yet | this repo | no, ships with app |
| UI build (ours) | React screens served at `/app` | this repo | TODO (not built in this checkout) | project licence | this repo | no, ships with app |
| Gufo | Voice (Qwen3-TTS) and ears (Qwen3-ASR) servers, `gufo serve tts` / `gufo serve asr` (`rust-app/src/tts.rs:127`, `rust-app/src/adapters/ears.rs:48`) | 0.40.0, commit `37f2000f4a46aea9a63e481c1fa26c7b014d4f21` | 1.5 GB installed (exe 177 MB + ROCm DLLs) | MIT | [gufo-org/gufo v0.40.0 Windows asset](https://github.com/gufo-org/gufo/releases/download/v0.40.0/gufo-v0.40.0-windows-x86_64.zip), SHA-256 in the release's `.sha256` file | yes |
| FFmpeg / ffprobe | Muxing, stills, audio, masks, probes (`rust-app/src/avatar.rs:16,52,398,561,602,646`, `rust-app/src/tts.rs:87`, `rust-app/src/worker.rs:843`, `rust-app/src/main.rs:628,683,731`, and the Python helpers listed below) | 9.1 full build (sealed copy); the development PC's PATH copy was `N-129046-g3a78197c4c-20261118` (Scoop folder 9.0.1) | 675 MB installed | GPL-3.0-or-later (build enables `--enable-gpl --enable-version3`) | GyanD/codexffmpeg release 9.1, asset `ffmpeg-9.1-full_build.zip`, SHA-256 in `setup/pins.json` | yes |
| Ollama | Local Writer (`writer.ollama-local`), `rust-app/src/adapters/writer.rs:53,84` | 0.40.21 | per-user program | MIT | ollama.com/download/windows | yes, separate user install (not bundled) |
| Edge (browser window) | Desktop window opened by the launcher | OS browser | n/a | OS/browser licence | OS | no |

OS-provided helpers the code calls and does not ship: `where.exe`, `cmd`, `taskkill` / `kill`,
`explorer.exe` (`rust-app/src/cli_writers.rs:119-372`, `rust-app/src/main.rs:1269`).

The legacy Python server (`app/server.py`, `app/worker.py`, `app/backends/`) is not started by
the current launcher, which starts `civic-avatar.exe --headless`. It uses the same Gufo,
FlashHead, wav2vec2 and model files listed here (`app/backends/avatar.py:10,69-101`,
`app/backends/tts.py:11,68-79`), so it adds no new part to the inventory.

## Python environments

Phase 6 wave 2 replaced the three development environments with sealed ones that
can be rebuilt on a clean PC. `setup/build_envs.ps1` creates the base interpreter
and each environment from `setup/locks/<engine>-amd.txt`: exact versions and a
SHA-256 for every package, installed with the environment's own Python and
`--no-deps --require-hashes`. All three write `include-system-site-packages = false`,
and `PYTHONNOUSERSITE=1` is set while installing, so no package can come from the
system Python or the per-user site. `setup/pins.json` records the download URLs.

Base interpreter: CPython 3.13.5 from the NuGet `python` package (full CPython with
venv and pip; the embeddable zip cannot make a venv). The ROCm torch wheels are
cp313, which is why all three engines share this base.

| Environment | Python | Lock | Packages | Size | Used by |
|---|---|---|---|---|---|
| FlashHead | 3.13.5 | `setup/locks/flashhead-amd.txt` | 74 | 4.9 GB | `rust-app/src/avatar.rs:166` runs `warm_flashhead_worker.py` |
| LatentSync | 3.13.5 | `setup/locks/latentsync-amd.txt` | 114 | 5.1 GB | `rust-app/src/worker.rs:539` runs `warm_latentsync_worker.py` |
| Aligner | 3.13.5 | `setup/locks/aligner-amd.txt` | 65 | 1.3 GB | `rust-app/src/config.rs` runs `twin_core.py align` |

What each lock carries (all hash-pinned):

- FlashHead: torch 2.13.0+rocm10.0.0, torchvision 0.28.0+rocm10.0.0,
  torchaudio 2.11.0.2+rocm10.0.0, the ROCm gfx1151 device wheels and ROCm SDK,
  numpy 2.5.3, scipy 1.18.1, onnxruntime 1.32.0, diffusers 0.36.0,
  transformers 4.57.3, librosa 1.0.1, opencv-python-headless, soundfile,
  accelerate, safetensors, imageio, loguru, pyyaml, pillow, pyloudnorm.
- LatentSync: the same ROCm torch stack, numpy 2.5.3, scipy 1.18.1,
  diffusers 0.32.2, transformers 4.48.0, accelerate 0.26.1, omegaconf 2.3.0,
  lpips, kornia, DeepCache 0.1.1, librosa 0.10.1, ffmpeg-python,
  imageio-ffmpeg, onnxruntime 1.21.0, insightface 0.7.3 (vendored cp313 wheel
  as a CivicAvatar release asset (no public wheel), built from the sdist because PyPI has no Windows cp313
  wheel), decord, scenedetect, albumentations, opencv, scikit-image,
  matplotlib, python_speech_features.
- Aligner: CPU torch 2.15.0+cpu from `https://download.pytorch.org/whl/cpu`,
  transformers 5.28.0.dev0 built from the pinned GitHub archive
  `huggingface/transformers@a1cb35ed6e4f49ff107f37a796857be3d49a94cc`
  (the forced-aligner processor API is not in any released version),
  accelerate 1.16.0, librosa 1.0.1, soundfile 0.14.0, numpy 2.2.6, scipy 1.18.1.

ROCm wheel source: `https://stable.repo.amd.com/rocm/pytorch/whl-next/` for torch,
torchvision, torchaudio and the device wheels; `https://stable.repo.amd.com/rocm/core/whl-next/`
for the `rocm`, `rocm-bootstrap` and `rocm-sdk-*` packages.

## Upstream code

| Part | Used for | Version / commit | Licence | Source | Download at setup |
|---|---|---|---|---|---|
| SoulX-FlashHead-ROCm | FlashHead inference code imported by the warm worker | fork `atfa/SoulX-FlashHead-ROCm` commit `32b98ccf4f27e4d2e6baed6235b29ef5960f1579` (upstream baseline `9bc03de`) | Apache-2.0 | https://github.com/atfa/SoulX-FlashHead-ROCm.git | yes |
| LatentSync source | lip-sync pipeline module and configs | `bytedance/LatentSync` commit `a229c3948406bc2cf6eaf4873e662e70c6a04746` | Apache-2.0 (code) | https://github.com/bytedance/LatentSync.git | yes |
| RVM (RobustVideoMatting) | person cut-out for composite backgrounds; separate GPL-3.0 add-on (`addons/rvm-cutout`), started as a separate program by `addons/rvm-cutout/rvm_cutout.py` | commit `53d74c6826735f01f4406b5ca9075eee27bec094` | GPL-3.0 | https://github.com/PeterL1n/RobustVideoMatting.git | yes (add-on) |
| Aligner scripts | local helpers `align.py`, `align_one.py`, `make_outputs.py`; **not used by the app** (the app calls `twin_core.py align`) | no git repository | TODO | local only | no |

Local changes in the upstream trees:

- SoulX-FlashHead-ROCm: `git status` clean. No local edits.
- LatentSync: `git status` shows three **untracked** files from experiments:
  `configs/unet/stage2_mask3.yaml`, `configs/unet/stage2_mask5.yaml`,
  `latentsync/utils/mask5_civicavatar.png`. No tracked file is modified. The app uses
  `configs/unet/stage2.yaml` and its own mask `app/assets/latentsync_mask.png`, so these three
  files are not needed at run time; they must be moved into this repo or dropped before setup.
- RVM: only `model/__pycache__/` is untracked. No code changes.

## Model weights

`Download at setup` is about a clean install on another PC.

| Part | Used for | Revision | Size | SHA-256 | Licence | Source | Download at setup |
|---|---|---|---|---|---|---|---|
| SoulX-FlashHead-1.3B `Model_Pro` | default photo avatar (`model_type` defaults to pro, `rust-app/src/main.rs:939`) | `74d81686a7bd750b276ec1ade295bc4077c5868a` | 6.03 GB | `e47e61b9…af250` | Apache-2.0 | https://huggingface.co/Soul-AILab/SoulX-FlashHead-1_3B | yes |
| SoulX-FlashHead-1.3B `VAE_Wan` | VAE for the Pro path | same | 0.51 GB | `38071ab5…fd981` | Apache-2.0 | same | yes |
| SoulX-FlashHead-1.3B `Model_Lite` | optional lite photo avatar | same | 6.11 GB | `aaf1cde6…f6e` | Apache-2.0 | same | yes (optional) |
| SoulX-FlashHead-1.3B `VAE_LTX` | VAE for the Lite path | same | 1.68 GB | `265ca87c…2010` | OpenRAIL-M | same | yes (optional) |
| wav2vec2-base-960h | audio encoder for FlashHead | `22aad52d435eb6dbaf354bdad9b0da84ce7d6156` | 0.38 GB | `8aa76ab2…d74a` | Apache-2.0 | https://huggingface.co/facebook/wav2vec2-base-960h | yes |
| LatentSync 1.5 UNet | lip sync (Video Twin and hybrid photo) | `32a20d29aead0498e3e885e90dbbe8027da1b61b` | 5.07 GB | `6440b49a…e23f51` | OpenRAIL++ | https://huggingface.co/ByteDance/LatentSync-1.5 | yes |
| Whisper `tiny.pt` | audio features for LatentSync | same | 0.076 GB | `65147644…ce22b9` | MIT | https://huggingface.co/ByteDance/LatentSync-1.5 | yes |
| sd-vae-ft-mse | VAE for LatentSync | `31f26fdeee1355a5c34592e401dd41e45d25a493` | 0.335 GB | `a1d99348…df5815` | MIT | https://huggingface.co/stabilityai/sd-vae-ft-mse | yes |
| InsightFace `buffalo_l` | face detector and 106 landmarks for LatentSync | not pinned by the code | 0.341 GB | per-file, see manifest | **non-commercial research only** | https://github.com/deepinsight/insightface/tree/master/model_zoo | blocked (licence) |
| LatentSync auxiliary `s3fd`, `sfd_face`, `syncnet_v2` | scoring and training helpers, not loaded by the app's inference path | same as UNet | 0.234 GB | see manifest | see manifest | https://huggingface.co/ByteDance/LatentSync-1.5 | no (not used at run time) |
| RVM `rvm_resnet50.pth` | matting, preferred when present; separate GPL-3.0 add-on (`addons/rvm-cutout`) | release v1.0.0 | 0.108 GB | `c191a807…12ce` | GPL-3.0 | https://github.com/PeterL1n/RobustVideoMatting/releases/download/v1.0.0/rvm_resnet50.pth | yes (add-on) |
| RVM `rvm_mobilenetv3.pth` | matting fallback; separate GPL-3.0 add-on (`addons/rvm-cutout`) | release v1.0.0 | 0.015 GB | `3c7c1d92…4f8` | GPL-3.0 | .../rvm_mobilenetv3.pth | yes (add-on) |
| YuNet face detector | framing the portrait (`app/frame_portrait.py:18`) | file `face_detection_yunet_2023mar.onnx` | 0.23 MB | `8f2383e4…52fa4` | MIT | https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet | yes |
| Qwen3-ForcedAligner-0.6B-hf | word timestamps for captions (`app/twin_core.py:35,300`) | `c07281df297b9905d24a508279258cccf987a064` | 1.84 GB | `00568245…47fb86` | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ForcedAligner-0.6B | yes |
| Qwen3-TTS-12Hz-1.7B-Base | voice clone and speech (`gufo serve tts`, model `qwen3-tts`) | `fd4b254389122332181a7c3db7f27e918eec64e3` | 4.54 GB | per-file, see manifest | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base | yes (Gufo model download) |
| Qwen3-ASR-1.7B | ears (`gufo serve asr`, model `qwen3-asr`) | `7278e1e70fe206f11671096ffdd38061171dd6e5` | 4.70 GB | per-file, see manifest | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B | yes (Gufo model download) |
| Inkling 2 Mini (`inkling-2-mini:latest`) | local Writer model, 26.1B, IQ4_NL | Ollama digest `7a228e6f7e559f9de447e4b5b7d0127b64b5747e18034d64e46e5908027cb8ba` | 19.0 GB | per-layer, see manifest | Apache-2.0 | https://ollama.com/library/inkling-2-mini | yes (separate Ollama pull) |

Hashes shown short here are shortened with `…`; the full values are in
`setup/manifest.draft.json`; `setup/manifest.json` has the same values plus download sizes.

## Our assets

| Asset | Used for | Size | Notes |
|---|---|---|---|
| 4 studio backgrounds (`Studio_Civic_Hall`, `Studio_Modern_Newsroom`, `Studio_Tech_Acoustic`, `Studio_Warm_Bookshelf`, `.jpg`) | photo-avatar backgrounds (the separate RVM cutout add-on), `rust-app/src/avatar.rs` | 0.63–0.73 MB each | AI image tool output (recorded in the project handoff notes); no licence file; rights check still open |
| `app/assets/latentsync_mask.png` | LatentSync mask that keeps the neck from being repainted (`app/warm_latentsync_worker.py:44-47`) | 1,742 bytes | ours |
| `rust-app/assets/test/test_sentence_16k.wav` | voice/ears/face test sentence, embedded with `include_bytes!` (`rust-app/src/adapters/mod.rs:28`) | 92,846 bytes | ours; test voice only |

## Project licence choices (facts, no advice)

- RVM code and weights are GPL-3.0. RVM is a separate GPL-3.0 add-on (`addons/rvm-cutout`, its
  own `LICENSE` and `README.md`). CivicAvatar (Apache-2.0) only starts `rvm_cutout.py` as a
  separate program and passes it file paths; no CivicAvatar code imports RVM code.
- The FFmpeg build in use is GPL-3.0-or-later (it enables GPL and version 3). The app calls
  `ffmpeg`/`ffprobe` as separate executables; Gufo also invokes them as separate executables.
- InsightFace `buffalo_l` is stated by its publisher as "available for non-commercial research
  purposes only". LatentSync creates an InsightFace `FaceAnalysis` detector on the GPU
  (`latentsync/utils/face_detector.py:10-15`), so the Video Twin and hybrid photo paths use it.
- LatentSync 1.5 weights are OpenRAIL++ (use restrictions apply; commercial use is permitted
  under those terms). The LatentSync source code is Apache-2.0.
- The SoulX model card licence field is "other": DiT weights and VAE_Wan are Apache-2.0;
  VAE_LTX is OpenRAIL-M. The Pro path is Apache-2.0 end to end; the Lite path carries
  OpenRAIL-M for the LTX VAE.
- Gufo is MIT. The Qwen3-TTS, Qwen3-ASR, wav2vec2, ForcedAligner and Inkling 2 Mini models are
  Apache-2.0. YuNet and sd-vae-ft-mse are MIT. Whisper is MIT.
- The repository has no top-level `LICENSE` file yet.

## Blockers

1. **InsightFace licence (DECIDED by the owner, Dec 10: keep buffalo_l).** CivicAvatar is local, free, open source (GPL-3.0) research software. A YuNet swap was built and measured (branch `p6-facedet`, not merged): lip-sync about equal, alignment differs by 2.5 px mean, so it is not better. Original note: `buffalo_l` is non-commercial research only, and LatentSync loads it
   for every twin and hybrid photo job. A commercial release cannot ship this detector as is.
2. **GPL-3.0 parts.** The FFmpeg build is GPL-3.0, called as a separate executable. RVM (code
   and weights) is a separate GPL-3.0 add-on (`addons/rvm-cutout`) started as a separate
   program, so it is not part of the Apache-2.0 app.
3. **Gufo 0.40.0 release URL (fixed in wave 4).** The public asset is
   `https://github.com/gufo-org/gufo/releases/download/v0.40.0/gufo-v0.40.0-windows-x86_64.zip`;
   its SHA-256 matches the release's own `.sha256` file. The final `setup/manifest.json` pins it.
4. **Environments are sealed (fixed in wave 2).** `setup/build_envs.ps1` rebuilds all three from
   `setup/locks/*-amd.txt` with hash checks, and the environments no longer read the system
   Python or the per-user site (`include-system-site-packages = false`, `PYTHONNOUSERSITE=1`,
   pip with `--no-deps --require-hashes`). The old development environments described in wave 1
   did borrow packages; they are no longer what the app runs.
5. **Unpinned face detector.** `buffalo_l` is not requested with a revision; InsightFace's
   download is not hash-checked by the app.
6. **Untracked edits in the LatentSync tree.** Two extra YAML configs and one mask exist only on
   this PC. They are not used by the app, but they must not be mistaken for part of the setup.
7. **External Writer stack.** Ollama and its 19 GB model are a separate user install; the app only
   calls `http://127.0.0.1:11434`.
8. **FFmpeg and Python paths (fixed in wave 2).** Rust and the Python helpers the app starts now
   call FFmpeg by full path: `CIVICAVATAR_FFMPEG_DIR`, else `<tools>/ffmpeg/bin`, else bare
   `ffmpeg` on PATH with a warning (`ffmpeg_path_tests` in `config.rs`). The Python paths for all
   three engines have env overrides (`CIVICAVATAR_FLASHHEAD_PYTHON`, `CIVICAVATAR_LATENTSYNC_PYTHON`,
   `CIVICAVATAR_ALIGNER_PYTHON`). The `config.rs` defaults still point at development folders;
   the release setup must set these variables (wave 4).
9. **NVIDIA gap.** FlashHead ran on an NVIDIA card on 2026-12-08; LatentSync and the aligner have
   not run on NVIDIA yet, and the pinned torch wheel above is ROCm-only. Gufo is an AMD gfx1151
   ROCm engine, so the local voice and ears jobs have no NVIDIA engine in this stack.
10. **Backgrounds.** The four studio images were generated on Dec 7 2026 with the Gemini image tools in Antigravity (originals in that tool's artifact folder). Kept by the owner.

## Totals

The weight files the default AMD path needs (Pro + wav2vec2 + LatentSync + Whisper + sd-vae +
buffalo_l + aligner + Gufo TTS/ASR + RVM + YuNet) are about **23.9 GB**. Adding the optional
Lite pair adds 7.78 GB. The Gufo program is 1.5 GB and the FFmpeg build is 1.2 GB installed.
Ollama and its model add 19.0 GB as a separate install, and the Python wheels add about 5.5 GB.
Per-hardware totals are in the report.
