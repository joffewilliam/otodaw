"""Where the music tools, plugins and sample libraries live.

The folders come from the settings file (settings.py): `tools` holds the large downloads (plugins,
sample libraries, caches), `plugin_folders` are searched for Surge XT and sfizz first, then the
copies setup.py installs inside `tools`. Code, SFZ templates and the catalogue sit here.
"""
import os
from pathlib import Path

import settings

HERE = Path(__file__).resolve().parent                       # <repo>/tools/music
REPO = HERE.parent.parent
SETTINGS = settings.CURRENT
TOOLS = SETTINGS.tools

SURGE_DIR = TOOLS / "surge-xt" / "Surge Synth Team"
_surge = settings.find_bundle("Surge XT.vst3", SETTINGS.plugin_folders + [SURGE_DIR])
_surge_fx = settings.find_bundle("Surge XT Effects.vst3", SETTINGS.plugin_folders + [SURGE_DIR])
_sfizz = settings.find_bundle("sfizz.vst3", SETTINGS.plugin_folders + [TOOLS / "sfizz_x" / "commoncf" / "VST3"])
# Pedalboard on Windows only scans the binary inside the bundle, not the bundle folder.
SURGE_VST3 = (_surge or SURGE_DIR / "Surge XT.vst3") / "Contents" / "x86_64-win" / "Surge XT.vst3"
SURGE_FX_VST3 = (_surge_fx or SURGE_DIR / "Surge XT Effects.vst3") / "Contents" / "x86_64-win" / "Surge XT Effects.vst3"
# Factory patches: beside the bundle (the portable copy in TOOLS) or in an installed Surge's data folder.
_surge_data = [(_surge.parent if _surge else SURGE_DIR) / "SurgeXTData",
               Path(os.environ.get("PROGRAMDATA", "C:/ProgramData")) / "Surge XT"]
SURGE_PATCHES = next((d / "patches_factory" for d in _surge_data if (d / "patches_factory").is_dir()),
                     _surge_data[0] / "patches_factory")
SFIZZ_VST3 = (_sfizz or TOOLS / "sfizz_x" / "commoncf" / "VST3" / "sfizz.vst3") / "Contents" / "x86_64-win" / "sfizz.vst3"
VSCO = TOOLS / "VSCO-2-CE"
VCSL = TOOLS / "VCSL"
LIBS = TOOLS / "libs"                 # sample libraries from assets.lock.json "libraries" (setup.py)
SAMPLE_FOLDERS = list(SETTINGS.sample_folders)   # more sample folders the library indexes (settings)

SFZ_TEMPLATES = HERE / "sfz"          # repo SFZ files; use $VSCO / $VCSL tokens for sample roots
CACHE = TOOLS / "cache"               # resolved SFZ files, impulse responses
REPORTS = REPO / "reports" / "music"  # renders, logs, check reports (git-ignored)

SR = 48000
