"""Load Surge XT and sfizz headlessly in Pedalboard and set their patch / SFZ from code.

No plugin editor is ever opened. Both plugins take their content through their saved state:

* Pedalboard's ``raw_state`` for a VST3 is JUCE's wrapper: ``b"VC2!" + uint32 xml_len + xml``, where the
  xml is ``<VST3PluginState><IComponent>N.xxxx</IComponent></VST3PluginState>`` and ``N.xxxx`` is JUCE's
  own base64 (alphabet ".A-Za-z0-9+", little-endian bit packing, prefixed with the byte count).
* Surge XT's component state is the patch body that follows the 60-byte fxp header
  (``fxChunkSetCustom``) of any ``.fxp`` patch file. So: state = fxp[60:].
* sfizz's component state is ``int64 version`` then a length-prefixed string (``int32 len incl. NUL``)
  holding the .sfz path, then its settings. We swap that string and keep the rest.
"""
import re
import struct
from pathlib import Path

import pedalboard

from paths import SURGE_VST3, SURGE_PATCHES, SFIZZ_VST3, SFZ_TEMPLATES, CACHE, VSCO, VCSL

_T = ".ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+"
_TI = {c: i for i, c in enumerate(_T)}
BUFFER = 512  # sfizz refuses blocks larger than its internal buffer (1024)

# A long-running process (daw/worker.py) sets this to keep plugins loaded between renders: an object
# with load(path, **kw) -> plugin. Loading a VST3 in Pedalboard on Windows waits 10-40 s.
POOL = None


def load_plugin(path, **kw):
    if POOL is not None:
        return POOL.load(str(path), **kw)
    return pedalboard.load_plugin(str(path), **kw)


def juce_b64_decode(s: str) -> bytes:
    n, _, body = s.partition(".")
    v = 0
    for i, c in enumerate(body):
        v |= _TI[c] << (6 * i)
    return v.to_bytes(int(n) + 8, "little")[: int(n)]


def juce_b64_encode(b: bytes) -> str:
    v = int.from_bytes(b, "little")
    nc = (len(b) * 8 + 5) // 6
    return f"{len(b)}." + "".join(_T[(v >> (6 * i)) & 63] for i in range(nc))


def get_component(raw: bytes) -> bytes:
    xml = raw[8:].rstrip(b"\0").decode("utf-8")
    m = re.search(r"<IComponent>(.*?)</IComponent>", xml)
    return juce_b64_decode(m.group(1))


def make_state(component: bytes) -> bytes:
    xml = ('<?xml version="1.0" encoding="UTF-8"?> <VST3PluginState><IComponent>'
           + juce_b64_encode(component) + "</IComponent></VST3PluginState>").encode("utf-8")
    return b"VC2!" + struct.pack("<I", len(xml)) + xml + b"\0"


# ---------------------------------------------------------------- Surge XT
def surge_patch_path(patch: str) -> Path:
    """'Leads/Saw Lead' -> factory .fxp path. Absolute paths pass through."""
    p = Path(patch)
    if not p.is_absolute():
        p = SURGE_PATCHES / (patch if patch.endswith(".fxp") else patch + ".fxp")
    if not p.exists():
        raise FileNotFoundError(f"Surge patch not found: {p}")
    return p


def load_surge(patch: str | None = None, params: dict | None = None):
    plug = load_plugin(SURGE_VST3)
    if patch:
        fxp = surge_patch_path(patch).read_bytes()
        if fxp[:4] != b"CcnK" or fxp[8:12] != b"FPCh":
            raise ValueError(f"not a Surge chunk patch: {patch}")
        plug.raw_state = make_state(fxp[60:])
    params = dict(params or {})
    # Repeatable renders: reset every oscillator's phase on each note (Surge otherwise starts at a
    # random phase). Patches with noise oscillators still differ run to run; the stem cache keeps
    # repeat renders identical. Pass params={"retrigger": False} to keep the patch's own setting.
    if params.pop("retrigger", True):
        for k in plug.parameters:
            if k.endswith("_retrigger"):
                setattr(plug, k, True)
    for k, v in params.items():
        setattr(plug, k, v)
    return plug


# ---------------------------------------------------------------- sfizz
def resolve_sfz(sfz: str) -> Path:
    """Repo template name ('vcsl_drumkit') or path -> resolved file with $VSCO/$VCSL filled in."""
    p = Path(sfz)
    if not p.is_absolute():
        p = SFZ_TEMPLATES / (sfz if sfz.endswith(".sfz") else sfz + ".sfz")
    text = p.read_text(encoding="utf-8")
    text = text.replace("$VSCO", VSCO.as_posix()).replace("$VCSL", VCSL.as_posix())
    out = CACHE / "sfz" / p.name
    out.parent.mkdir(parents=True, exist_ok=True)
    if not out.exists() or out.read_text(encoding="utf-8") != text:
        out.write_text(text, encoding="utf-8")
    return out


def load_sfizz(sfz: str | Path, params: dict | None = None, resolved: bool = False):
    """resolved=True: sfz is a finished file (a library .sfz or a sfzwrap wrapper), loaded as it is."""
    plug = load_plugin(SFIZZ_VST3, plugin_name="sfizz")
    comp = get_component(plug.raw_state)
    (ln,) = struct.unpack_from("<i", comp, 8)
    rest = comp[12 + ln:]
    path = str(Path(sfz) if resolved else resolve_sfz(sfz)).encode("utf-8") + b"\0"
    plug.raw_state = make_state(comp[:8] + struct.pack("<i", len(path)) + path + rest)
    for k, v in (params or {}).items():
        setattr(plug, k, v)
    return plug


def load_instrument(spec: dict):
    """spec from instruments.json: {'engine': 'surge'|'sfizz', 'source': ..., 'params': {...}}."""
    if spec["engine"] == "surge":
        return load_surge(spec["source"], spec.get("params"))
    if spec["engine"] == "sfizz":
        params = dict(spec.get("params") or {})
        if spec.get("fine_tune_cents"):   # measured sample detune, corrected through A4 reference
            params["tuning_frequency_hz"] = 440.0 * 2 ** (-spec["fine_tune_cents"] / 1200)
        if spec["source"].startswith("libs:"):   # sample library in <tools>/libs, see sfzwrap.py
            import sfzwrap
            return load_sfizz(sfzwrap.build(spec, trims=spec.get("_trims", True)), params, resolved=True)
        return load_sfizz(spec["source"], params)
    raise ValueError(spec["engine"])
