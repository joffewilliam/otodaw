"""Where the music tools, plugins and sample libraries live.

Large downloads sit outside the repo in TOOLS (default D:/New folder/tools/music, override with
the PAPERWING_MUSIC_TOOLS environment variable). Code, SFZ templates and the catalogue sit here.
"""
import os
from pathlib import Path

HERE = Path(__file__).resolve().parent                       # <repo>/tools/music
REPO = HERE.parent.parent
TOOLS = Path(os.environ.get("PAPERWING_MUSIC_TOOLS", r"D:\New folder\tools\music"))

SURGE_DIR = TOOLS / "surge-xt" / "Surge Synth Team"
# Pedalboard on Windows only scans the binary inside the bundle, not the bundle folder.
SURGE_VST3 = SURGE_DIR / "Surge XT.vst3" / "Contents" / "x86_64-win" / "Surge XT.vst3"
SURGE_FX_VST3 = SURGE_DIR / "Surge XT Effects.vst3" / "Contents" / "x86_64-win" / "Surge XT Effects.vst3"
SURGE_PATCHES = SURGE_DIR / "SurgeXTData" / "patches_factory"
SFIZZ_VST3 = TOOLS / "sfizz_x" / "commoncf" / "VST3" / "sfizz.vst3" / "Contents" / "x86_64-win" / "sfizz.vst3"
VSCO = TOOLS / "VSCO-2-CE"
VCSL = TOOLS / "VCSL"
LIBS = TOOLS / "libs"                 # sample libraries from assets.lock.json "libraries" (setup.py)

SFZ_TEMPLATES = HERE / "sfz"          # repo SFZ files; use $VSCO / $VCSL tokens for sample roots
CACHE = TOOLS / "cache"               # resolved SFZ files, impulse responses
REPORTS = REPO / "reports" / "music"  # renders, logs, check reports (git-ignored)

SR = 48000
