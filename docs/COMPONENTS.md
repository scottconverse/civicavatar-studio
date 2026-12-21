# CivicAvatar Studio component inventory

The source of truth for Setup is [the download manifest](../setup/manifest.json).
It lists every required or optional download, destination, SHA-256, size and
upstream licence. The [Setup reference](SETUP.md) describes installation and
verification.

## Speech

| Component | Use | Distribution |
| --- | --- | --- |
| OmniVoice native server and DLLs | First provider for Automatic voice cloning | Extracted from the Windows x64 package for [VoiceStudio v0.6.1](https://github.com/debpalash/VoiceStudio/releases/tag/v0.6.1) |
| OmniVoice Q8_0 base and tokenizer | Speech generation and audio codec | Downloaded from a [pinned OmniVoice-GGUF revision](https://huggingface.co/Serveurperso/OmniVoice-GGUF/tree/361609388ae572a820d085185bbbe2a2aac4b30e), CC-BY-NC-4.0 as recorded in the manifest |
| 7-Zip 26.06 | Reads the VoiceStudio package during Setup | Portable console tool and DLL extracted from the [official 7-Zip package](https://github.com/ip7z/7zip/releases/tag/26.06), licence included with the tool |
| Gufo 0.40.0 | Fallback voice cloning and local transcription | [Gufo Windows build](https://github.com/gufo-org/gufo/releases/tag/v0.40.0), MIT |
| Qwen3-TTS and Qwen3-ASR | Gufo speech and recognition models | Separate downloads from [Qwen](https://huggingface.co/Qwen), Apache-2.0 |

Setup installs the speech extractor, runtime and models with about 1.12 GB of
additional downloads. The two OmniVoice weight files account for about
945 MB. Gufo and its models are retained so the fallback and transcription
paths can run locally.

## Photo motion, lip-sync and finishing

| Component | Use | Source and terms |
| --- | --- | --- |
| SoulX-FlashHead ROCm fork and weights | Motion from a photo | [Source](https://github.com/atfa/SoulX-FlashHead-ROCm) and [weights](https://huggingface.co/Soul-AILab/SoulX-FlashHead-1_3B). DiT and Wan VAE weights use Apache-2.0. The Lite path's LTX VAE uses OpenRAIL-M. |
| wav2vec2-base-960h | Audio features for FlashHead | [Model source](https://huggingface.co/facebook/wav2vec2-base-960h), Apache-2.0 |
| LatentSync 1.5 | Lip-sync for hybrid photos and Video Twin | [Source](https://github.com/bytedance/LatentSync) is Apache-2.0 and [weights](https://huggingface.co/ByteDance/LatentSync-1.5) are OpenRAIL++. Supporting Whisper and VAE files are pinned separately. |
| InsightFace buffalo_l | Face detection and landmarks in LatentSync | [InsightFace model zoo](https://github.com/deepinsight/insightface/tree/master/model_zoo), publisher lists non-commercial research terms for the weights |
| YuNet | Finds a face when framing a portrait | [OpenCV Zoo](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet), MIT |
| Qwen3 ForcedAligner | Timestamps for captions | [Model source](https://huggingface.co/Qwen/Qwen3-ForcedAligner-0.6B), Apache-2.0 |
| FFmpeg and ffprobe | Probe inputs, master audio, and write video | [Pinned Windows build](https://github.com/GyanD/codexffmpeg), GPL-3.0-or-later |
| RobustVideoMatting | Optional photo-avatar background replacement | [Source and weights](https://github.com/PeterL1n/RobustVideoMatting), separate GPL-3.0 add-on |

The app launches FFmpeg and the RVM add-on as separate programs. The bundled
studio backgrounds and the LatentSync mouth mask are app assets.

## Support tools

- The three sealed [Python environments](../setup/locks/) use CPython 3.13.5
  from NuGet. FlashHead and LatentSync use ROCm Torch, and the forced aligner
  uses CPU Torch. The lock files pin package versions and hashes.
- Optional drafting and translation use a selected Writer. The local
  Ollama install and Inkling 2 Mini model are separate from the app download.
- The browser UI is bundled with the Windows installer. The program serves the
  UI on its local HTTP listener.

CivicAvatar Studio itself is [Apache-2.0](../LICENSE). The
[third-party notice](../NOTICE) records the upstream sources.
