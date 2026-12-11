import os
from pathlib import Path

APP_ROOT = Path(__file__).resolve().parent
PROJECT_ROOT = APP_ROOT.parent
_LOCAL = Path(
    os.environ.get("LOCALAPPDATA") or os.environ.get("TEMP") or Path.home()
)
DATA_ROOT = Path(os.environ.get("CIVICAVATAR_DATA_ROOT", _LOCAL / "CivicAvatar"))

STATE_DIR = DATA_ROOT / "state"
DB_PATH = STATE_DIR / "civicavatar.db"
PROFILES_DIR = DATA_ROOT / "profiles"
OUTPUTS_DIR = DATA_ROOT / "private-outputs" / "studio"
LOGS_DIR = DATA_ROOT / "logs" / "studio"

GUFO_EXE = DATA_ROOT / "gufo" / "gufo.exe"
GUFO_MODELS_DIR = DATA_ROOT / "models" / "gufo"
GUFO_TTS_PORT = 18891

FLASHHEAD_REPO = PROJECT_ROOT / "repos" / "SoulX-FlashHead-ROCm"
FLASHHEAD_PYTHON = DATA_ROOT / "venv-flashhead" / "Scripts" / "python.exe"
FLASHHEAD_CKPT_DIR = DATA_ROOT / "models" / "SoulX-FlashHead-1_3B"
WAV2VEC_DIR = DATA_ROOT / "models" / "wav2vec2-base-960h"

for d in (STATE_DIR, PROFILES_DIR, OUTPUTS_DIR, LOGS_DIR):
    d.mkdir(parents=True, exist_ok=True)
