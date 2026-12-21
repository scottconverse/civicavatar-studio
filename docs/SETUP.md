# Setup: what CivicAvatar downloads

CivicAvatar does not ship the engines, models or FFmpeg inside the installer. The
Setup page downloads them from their public sources, checks each file, and puts it
where the app expects it. Everything is local: the page only makes outbound GET
requests for the files below.

The source of truth is [`setup/manifest.json`](../setup/manifest.json). It is
compiled into the app, so the page and the manifest cannot disagree.

## OmniVoice voice cloning

**Engines → Voice → Automatic** tries OmniVoice first, then Gufo if OmniVoice
is unavailable or fails to generate speech. Selecting either engine explicitly
uses that engine. Gufo also handles transcription.

**Start download** installs OmniVoice alongside Gufo. Setup checks the package
and weight downloads against pinned SHA-256 hashes. It extracts the native
server and DLLs to `<tools>/omnivoice` and saves the two Q8_0 weights to
`<models>/omnivoice`. Setup reads the VoiceStudio package as an archive and
only copies the runtime files. The portable 7-Zip extractor lives under
`<tools>/omnivoice-extractor`. [VoiceStudio v0.6.1](https://github.com/debpalash/VoiceStudio/releases/tag/v0.6.1) ·
[Pinned Q8_0 files](https://huggingface.co/Serveurperso/OmniVoice-GGUF/tree/361609388ae572a820d085185bbbe2a2aac4b30e)

For an existing runtime or model cache, set `CIVICAVATAR_OMNIVOICE_BIN` to the
server executable and `CIVICAVATAR_OMNIVOICE_MODELS_DIR` to the folder with both
weights before starting CivicAvatar. The optional
`CIVICAVATAR_OMNIVOICE_BACKEND` selects the native backend, such as `Vulkan0`
or `CPU`. Use the Engines page's OmniVoice test to confirm availability and
play a sample.

## Where files go

Paths are relative to three folders from the settings file:

| Root key | Default | Holds |
|---|---|---|
| `models` | `<data folder>/models` | model weights, the face detector, the aligner |
| `tools` | `<data folder>/tools` | FFmpeg, Gufo, the engine source checkouts, the RVM add-on |
| `envs` | `<data folder>/envs` | the base Python and the three sealed engine environments |

Each manifest item names its `root` and `dest`. Items marked
`"host": "civicavatar-release"` use the `{release_base}` template:
`https://github.com/scottconverse/civicavatar-studio/releases/download/v{version}`.
`{version}` is the app's own version. When a release asset does not exist yet the
item is skipped with "Not published yet." instead of failing the whole setup.

## Items

Sizes are the download sizes in the manifest. Installed sizes are larger for the
zip items (FFmpeg and Gufo) and for the Python environments.

| Item | Kind | Download size | Licence | Source |
|---|---|---|---|---|
| `omnivoice-extractor` | 7zip-sfx | 1.66 MB | See package licence | https://github.com/ip7z/7zip/releases/tag/26.06 |
| `omnivoice-runtime` | voicestudio-runtime | 174.58 MB | See upstream notices | https://github.com/debpalash/VoiceStudio/releases/tag/v0.6.1 |
| `omnivoice-base-q8` | file | 656.40 MB | CC-BY-NC-4.0 | https://huggingface.co/Serveurperso/OmniVoice-GGUF/tree/361609388ae572a820d085185bbbe2a2aac4b30e |
| `omnivoice-tokenizer-q8` | file | 288.89 MB | CC-BY-NC-4.0 | https://huggingface.co/Serveurperso/OmniVoice-GGUF/tree/361609388ae572a820d085185bbbe2a2aac4b30e |
| `gufo-windows` | zip | 359.8 MB | MIT | https://github.com/gufo-org/gufo/releases/download/v0.40.0/gufo-v0.40.0-windows-x86_64.zip |
| `ffmpeg-windows` | zip | 264.3 MB | GPL-3.0-or-later | https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-full_build.zip |
| `ollama-windows` | external | - | MIT | https://ollama.com/download/windows |
| `ollama-inkling-2-mini` | external | 19.02 GB | Apache-2.0 | https://ollama.com/library/inkling-2-mini |
| `soulx-flashhead-rocm-code` | git-archive | 5.3 MB | Apache-2.0 | https://github.com/atfa/SoulX-FlashHead-ROCm/archive/32b98ccf4f27e4d2e6baed6235b29ef5960f1579.zip |
| `latentsync-code` | git-archive | 8.6 MB | Apache-2.0 | https://github.com/bytedance/LatentSync/archive/a229c3948406bc2cf6eaf4873e662e70c6a04746.zip |
| `rvm-code` | git-archive | 4.6 MB | GPL-3.0 | https://github.com/PeterL1n/RobustVideoMatting/archive/53d74c6826735f01f4406b5ca9075eee27bec094.zip |
| `flashhead-model-pro` | file | 6.03 GB | Apache-2.0 | https://huggingface.co/Soul-AILab/SoulX-FlashHead-1_3B/resolve/74d81686a7bd750b276ec1ade295bc4077c5868a/Model_Pro/diffusion_pytorch_model.safetensors |
| `flashhead-vae-wan` | file | 507.6 MB | Apache-2.0 | https://huggingface.co/Soul-AILab/SoulX-FlashHead-1_3B/resolve/74d81686a7bd750b276ec1ade295bc4077c5868a/VAE_Wan/Wan2.1_VAE.pth |
| `flashhead-model-lite` | file | 6.11 GB | Apache-2.0 | https://huggingface.co/Soul-AILab/SoulX-FlashHead-1_3B/resolve/74d81686a7bd750b276ec1ade295bc4077c5868a/Model_Lite/diffusion_pytorch_model.safetensors |
| `flashhead-vae-ltx` | file | 1.68 GB | OpenRAIL-M | https://huggingface.co/Soul-AILab/SoulX-FlashHead-1_3B/resolve/74d81686a7bd750b276ec1ade295bc4077c5868a/VAE_LTX/diffusion_pytorch_model.safetensors |
| `wav2vec2-base-960h` | file | 377.6 MB | Apache-2.0 | https://huggingface.co/facebook/wav2vec2-base-960h/resolve/22aad52d435eb6dbaf354bdad9b0da84ce7d6156/model.safetensors |
| `latentsync-unet` | file | 5.07 GB | OpenRAIL++ | https://huggingface.co/ByteDance/LatentSync-1.5/resolve/32a20d29aead0498e3e885e90dbbe8027da1b61b/latentsync_unet.pt |
| `latentsync-whisper-tiny` | file | 75.6 MB | MIT | https://huggingface.co/ByteDance/LatentSync-1.5/resolve/32a20d29aead0498e3e885e90dbbe8027da1b61b/whisper/tiny.pt |
| `sd-vae-ft-mse` | file | 334.6 MB | MIT | https://huggingface.co/stabilityai/sd-vae-ft-mse/resolve/31f26fdeee1355a5c34592e401dd41e45d25a493/diffusion_pytorch_model.safetensors |
| `insightface-buffalo-l` | zip | 288.6 MB | InsightFace model zoo: non-commercial research only | https://github.com/deepinsight/insightface/releases/download/v0.7/buffalo_l.zip |
| `rvm-resnet50` | file | 107.9 MB | GPL-3.0 | https://github.com/PeterL1n/RobustVideoMatting/releases/download/v1.0.0/rvm_resnet50.pth |
| `rvm-mobilenetv3` | file | 15.2 MB | GPL-3.0 | https://github.com/PeterL1n/RobustVideoMatting/releases/download/v1.0.0/rvm_mobilenetv3.pth |
| `rvm-cutout-addon` | zip | 20.5 KB | GPL-3.0-or-later | `{release_base}/rvm-cutout-addon-{version}.zip` |
| `yunet-face-detection` | file | 0.2 MB | MIT | https://github.com/opencv/opencv_zoo/raw/f12e12798e8314f7c074a6656816c048dcc95b7a/models/face_detection_yunet/face_detection_yunet_2023mar.onnx |
| `qwen3-forcedaligner-0.6b` | file | 1.84 GB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ForcedAligner-0.6B-hf/resolve/c07281df297b9905d24a508279258cccf987a064/model.safetensors |
| `aligner-config.json` | file | 248 KB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ForcedAligner-0.6B-hf/resolve/c07281df297b9905d24a508279258cccf987a064/config.json |
| `aligner-processor-config` | file | 487 B | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ForcedAligner-0.6B-hf/resolve/c07281df297b9905d24a508279258cccf987a064/processor_config.json |
| `aligner-tokenizer` | file | 11.4 MB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ForcedAligner-0.6B-hf/resolve/c07281df297b9905d24a508279258cccf987a064/tokenizer.json |
| `aligner-tokenizer-config` | file | 998 B | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ForcedAligner-0.6B-hf/resolve/c07281df297b9905d24a508279258cccf987a064/tokenizer_config.json |
| `aligner-chat-template` | file | 551 B | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ForcedAligner-0.6B-hf/resolve/c07281df297b9905d24a508279258cccf987a064/chat_template.jinja |
| `qwen3-tts-model` | file | 3.86 GB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base/resolve/fd4b254389122332181a7c3db7f27e918eec64e3/model.safetensors |
| `qwen3-tts-speech-tokenizer` | file | 682.3 MB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base/resolve/fd4b254389122332181a7c3db7f27e918eec64e3/speech_tokenizer/model.safetensors |
| `qwen3-asr-model-1` | file | 4.22 GB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/model-00001-of-00002.safetensors |
| `qwen3-asr-model-2` | file | 478.2 MB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/model-00002-of-00002.safetensors |
| `tts-config` | file | 4.5 KB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base/resolve/fd4b254389122332181a7c3db7f27e918eec64e3/config.json |
| `tts-merges` | file | 1.67 MB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base/resolve/fd4b254389122332181a7c3db7f27e918eec64e3/merges.txt |
| `tts-tokenizer-config` | file | 7.3 KB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base/resolve/fd4b254389122332181a7c3db7f27e918eec64e3/tokenizer_config.json |
| `tts-vocab` | file | 2.78 MB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base/resolve/fd4b254389122332181a7c3db7f27e918eec64e3/vocab.json |
| `tts-speech-tokenizer-config` | file | 2.3 KB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-Base/resolve/fd4b254389122332181a7c3db7f27e918eec64e3/speech_tokenizer/config.json |
| `asr-config` | file | 6.2 KB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/config.json |
| `asr-generation-config` | file | 142 B | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/generation_config.json |
| `asr-merges` | file | 1.67 MB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/merges.txt |
| `asr-preprocessor-config` | file | 330 B | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/preprocessor_config.json |
| `asr-tokenizer-config` | file | 12.5 KB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/tokenizer_config.json |
| `asr-vocab` | file | 2.78 MB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/vocab.json |
| `asr-index` | file | 64.8 KB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/model.safetensors.index.json |
| `asr-chat-template` | file | 1.2 KB | Apache-2.0 | https://huggingface.co/Qwen/Qwen3-ASR-1.7B/resolve/7278e1e70fe206f11671096ffdd38061171dd6e5/chat_template.json |
| `insightface-wheel` | file | 0.9 MB | MIT | `{release_base}/insightface-0.7.3-cp313-cp313-win_amd64.whl` |
| `latentsync-extra-configs` | file | 2.5 KB | Apache-2.0 | `{release_base}/stage2_mask3.yaml` |
| `latentsync-extra-config5` | file | 2.6 KB | Apache-2.0 | `{release_base}/stage2_mask5.yaml` |
| `latentsync-extra-mask5` | file | 1.7 KB | Apache-2.0 | `{release_base}/mask5_civicavatar.png` |
| `base-python-3135` | python | 14.3 MB | PSF-2.0 | https://www.nuget.org/api/v2/package/python/3.13.5 |
| `env-flashhead` | env | 4.90 GB installed | mixed, per package | https://stable.repo.amd.com/rocm/pytorch/whl-next/ |
| `env-latentsync` | env | 5.10 GB installed | mixed, per package | https://stable.repo.amd.com/rocm/pytorch/whl-next/ |
| `env-aligner` | env | 1.30 GB installed | mixed, per package | https://download.pytorch.org/whl/cpu |

`kind` means:

- `file`: one file, downloaded to `dest`.
- `zip`: a zip whose contents go to `dest`; a single top folder is stripped.
- `git-archive`: a GitHub archive zip at a pinned commit; same handling as `zip`.
- `7zip-sfx` and `voicestudio-runtime`: extract the needed files from pinned
  Windows packages without launching the installers.
- `python`: the base CPython package (a `.nupkg`, which is a zip).
- `env`: runs `setup/build_envs.ps1 -Engine <engine>`. The script installs the
  base Python, then that engine's packages with pip `--no-deps --require-hashes`
  from `setup/locks/<engine>-amd.txt`.
- `external`: detected only. Ollama and its model are a separate user install;
  the page links to ollama.com and never installs them.

The three `latentsync-extra-*` items and the RVM add-on are optional. The app
runs without them; the RVM add-on enables background cutout.

The RVM add-on folder (`<tools>/addons/rvm-cutout`) is filled by four items:
`rvm-code` (the upstream checkout), `rvm-resnet50` / `rvm-mobilenetv3` (weights)
and `rvm-cutout-addon` (the `rvm_cutout.py` program, its GPL-3.0 `LICENSE` and
`README.md`). Folder items merge into a folder that already has files, so the
order they are downloaded in does not matter.

## The generated release manifest

`installer/build-release.ps1` writes `manifest.release.json`: a copy of this
manifest with the `rvm-cutout-addon` SHA-256 and size that the build actually
produced. The add-on zip is written with fixed timestamps and entry order, so
its SHA-256 is stable and is pinned in `setup/manifest.json` too (the Rust
build compiles that file in). If the add-on files change, the build script
stops and asks for the new values rather than publishing a mismatched hash.
The release publishes `manifest.release.json` and stages it as
`setup\manifest.release.json` in the installed program folder.

## Pre-checks

`GET /api/setup/checks` reports four plain checks:

- Windows 11 (build 22000 or later).
- The graphics card and its driver version. Setup is supported on AMD
  Radeon 8060S-class graphics.
- Free space on the data folder's drive, against the selected parts' space estimate plus 10%.
- Whether Ollama is installed.

Each check is `ok`, `warn` or `fail` with one sentence.

## Resume and checks

- One item downloads at a time, to `<dest>.part`.
- If a `.part` file exists, the download continues with an HTTP `Range` request
  from the bytes already on disk.
- A dropped connection is retried three times with a growing delay.
- The SHA-256 is computed while writing. On a mismatch the `.part` file is
  deleted and the item fails with a plain sentence.
- A verified file is renamed into place. Zip and archive items are
  extracted to a temporary folder and moved into place.
- For verified downloads that land as individual files, a `<dest>.sha256ok` marker records the size and modified
  time. The Setup page trusts that marker on later loads so it does not re-hash
  large files; if the file changes, it is hashed again.
- Cancel keeps the `.part` file, so pressing Start again resumes.

## API

| Route | What it does |
|---|---|
| `GET /api/setup/checks` | the four pre-checks |
| `GET /api/setup/plan` | items for this PC's hardware and their present state |
| `POST /api/setup/start` | start with `{}` for the complete plan, or limit it with `{"only": ["id", ...]}`; an OmniVoice runtime download also selects the extraction tool |
| `POST /api/setup/cancel` | stop after the current chunk |
| `GET /api/setup/status` | progress for every item plus the log tail |

Item states: `missing`, `present-ok`, `present-bad-hash`, `downloading`, `done`,
`failed`, `cancelled`, `skipped`, `external`.
