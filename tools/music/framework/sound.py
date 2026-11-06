"""Sound design: build one part's instrument spec from a genre recipe (docs/framework.md, step 4).

    build(genre, part, words, rng, bpm) -> spec

Synth parts (growl, sub, lead, pad, fx) start from Surge XT's CC0 "Init Saw" template. The recipe
file (framework/recipes/<genre id>.toml) gives each Surge parameter a fixed value or a range; every
range is drawn with `rng`, so each song gets its own sound. Modulation (LFO -> parameter) is not a
plugin parameter, so the patch XML is edited directly and written as a .fxp under
<tools>/cache/framework_patches/<hash>.fxp. The spec's `source` is that absolute path; plugins.load_surge
loads it like any factory patch, so the engine needs no change.

Drum and acoustic parts return catalogue instruments (instruments.json / instruments.d). `drums` returns
{piece: spec} (kick, snare, clap, hat_closed, hat_open, perc); each piece spec carries `note`, the MIDI
key that plays that piece.

Recipe units (converted to Surge's own units here; see "Surge XT parameters" in docs/framework.md):
  *_cutoff, a_lowcut      Hz
  env attack/decay/release, a_portamento   ms
  a_lfoN_rate             note value ("1/8", "1/8T", "1/4D", "2/1") at the song bpm
  a_volume, a_level_*     dB
  a_ws_drive, a_fm_depth  dB (Surge's own unit)
  discrete parameters     the names Surge shows (OSC_TYPES, FILTER_TYPES, ...)
  everything else         Surge's own value (0-1 for percent knobs, semitones for pitch)
Modulation depth is in the target's recipe unit too, except cutoff depth, which is semitones.
"""
from __future__ import annotations

import hashlib
import json
import math
import random
import re
import struct
import sys
import tomllib
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import analysis  # noqa: E402
from paths import CACHE, SR, SURGE_PATCHES  # noqa: E402

RECIPES = HERE / "recipes"
PATCH_DIR = CACHE / "framework_patches"
INIT_PATCH = SURGE_PATCHES / "Templates" / "Init Saw.fxp"
LICENCE = "Surge XT patch built from code on the CC0 Init Saw template (rendered audio is ours to sell)"
TARGET_PEAK_DB = -12.0   # same rule as catalogue.py: a velocity-100 test note peaks here

# ---------------------------------------------------------------- Surge XT tables
# Value lists in Surge's own order: the XML stores the index. Read from the VST parameter's
# valid_values (Surge XT 1.3, Pedalboard) and checked by reading a built patch back.
OSC_TYPES = ["Classic", "Sine", "Wavetable", "S&H Noise", "Audio In", "FM3", "FM2", "Window",
             "Modern", "String", "Twist", "Alias"]
FILTER_TYPES = ["Off", "LP 12 dB", "LP 24 dB", "LP Legacy Ladder", "HP 12 dB", "HP 24 dB", "BP 12 dB",
                "N 12 dB", "FX Comb +", "FX Sample & Hold", "LP Vintage Ladder", "LP OB-Xd 12 dB",
                "LP OB-Xd 24 dB", "LP K35", "HP K35", "LP Diode Ladder", "LP Cutoff Warp",
                "HP Cutoff Warp", "N Cutoff Warp", "BP Cutoff Warp", "HP OB-Xd 12 dB", "N OB-Xd 12 dB",
                "BP OB-Xd 12 dB", "BP 24 dB", "N 24 dB", "FX Comb -", "FX Allpass", "FX Cutoff Warp AP",
                "LP Res Warp", "HP Res Warp", "N Res Warp", "BP Res Warp", "FX Res Warp AP", "MULTI Tri-pole"]
WS_TYPES = ["Off", "Soft", "Hard", "Asymmetric", "Sine", "Digital", "Soft Harmonic 2", "Soft Harmonic 3",
            "Soft Harmonic 4", "Soft Harmonic 5", "Full Wave", "Half Wave Positive", "Half Wave Negative",
            "Soft Rectifier", "Single Fold", "Double Fold", "West Coast Fold", "Additive 1+2",
            "Additive 1+3", "Additive 1+4", "Additive 1+5", "Additive 12345", "Additive Saw 3",
            "Additive Square 3", "Fuzz", "Fuzz Soft Clip", "Heavy Fuzz", "Fuzz Center", "Fuzz Soft Edge",
            "Sin+x", "Sin 2x + x", "Sin 3x + x", "Sin 7x + x", "Sin 10x + x", "2 Cycle", "7 Cycle",
            "10 Cycle", "2 Cycle Bound", "7 Cycle Bound", "10 Cycle Bound", "Medium", "OJD",
            "Soft Single Fold"]
LFO_SHAPES = ["Sine", "Triangle", "Square", "Sawtooth", "Noise", "Sample & Hold", "Envelope",
              "Step Sequencer", "MSEG", "Formula"]
LFO_TRIGGER = ["Freerun", "Keytrigger", "Random"]
FM_ROUTING = ["Off", "2 > 1", "3 > 2 > 1", "2 > 1 < 3"]
PLAY_MODES = ["Poly", "Mono", "Mono (single trigger)", "Mono (fingered portamento)",
              "Mono (single trigger & fingered portamento)", "Latch (monophonic)"]
FILTER_CONFIG = ["Serial 1", "Serial 2", "Serial 3", "Dual 1", "Dual 2", "Stereo", "Ring", "Wide"]
OSC_ROUTE = ["Filter 1", "Both", "Filter 2"]
# Oscillator params stored as whole numbers, per oscillator type index (read from the factory patches).
# Classic: param6 unison voices. Sine: param0 shape, param2, param6. FM2: param1/param3 ratios.
OSC_INT_PARAMS = {0: {6}, 1: {0, 2, 6}, 2: {6}, 6: {1, 3}, 7: {2, 6}, 8: {6}, 9: {0}, 10: {0}}
DISCRETE = [  # (XML name pattern, value list)
    (r"a_osc\d_type$", OSC_TYPES), (r"a_filter\d_type$", FILTER_TYPES), (r"a_ws_type$", WS_TYPES),
    (r"a_lfo\d+_shape$", LFO_SHAPES), (r"a_lfo\d+_trigmode$", LFO_TRIGGER), (r"a_fm_switch$", FM_ROUTING),
    (r"a_polymode$", PLAY_MODES), (r"a_fb_config$", FILTER_CONFIG), (r"a_route_\w+$", OSC_ROUTE),
]
# Modulation sources as stored in <modrouting source="N">. Voice LFO k (1-6) is the XML's a_lfo{k-1};
# scene LFO k (1-6) is a_lfo{k+5}.
MOD_SOURCES = {"velocity": 1, "keytrack": 2, "modwheel": 6, "amp_env": 15, "filter_env": 16,
               **{f"lfo{k}": 16 + k for k in range(1, 7)}, **{f"scene_lfo{k}": 22 + k for k in range(1, 7)}}
ENV_TIME = re.compile(r"a_(env\d_(attack|decay|release)|lfo\d+_(delay|attack|hold|decay|release)|portamento)$")


def note_value_hz(value: str, bpm: float) -> float:
    """'1/8' -> cycles per second at bpm. 'T' = triplet (x1.5 as fast), 'D' = dotted (2/3 as fast).
    '2/1' = one cycle every two bars of 4/4."""
    m = re.fullmatch(r"(\d+)/(\d+)([TD]?)", value.strip())
    if not m:
        raise ValueError(f"note value must look like 1/8, 1/8T or 1/4D, got '{value}'")
    beats = 4.0 * int(m.group(1)) / int(m.group(2))
    beats *= {"": 1.0, "T": 2 / 3, "D": 1.5}[m.group(3)]
    return bpm / 60.0 / beats


def to_surge(name: str, v, bpm: float):
    """Recipe value -> the value Surge stores in the patch XML for `name`."""
    for pat, table in DISCRETE:
        if re.match(pat, name):
            if isinstance(v, str):
                if v not in table:
                    raise ValueError(f"{name}: '{v}' is not one of {table}")
                return table.index(v)
            return int(v)
    if name.endswith("_cutoff") or name == "a_lowcut":
        return 12 * math.log2(float(v) / 440.0)          # semitones from A 440
    if ENV_TIME.match(name):
        ms = 1000.0 / note_value_hz(v, bpm) if isinstance(v, str) else float(v)   # "4/1" = 4 bars
        return math.log2(max(ms, 0.1) / 1000.0)            # log2 seconds
    if re.match(r"a_lfo\d+_rate$", name):
        return math.log2(note_value_hz(v, bpm) if isinstance(v, str) else float(v))   # log2 Hz
    if name == "a_volume" or name.startswith("a_level_"):
        return (10 ** (float(v) / 20)) ** (1 / 3)          # Surge stores amplitude^(1/3)
    if isinstance(v, bool):
        return int(v)
    return v


def depth_to_surge(target: str, depth: float) -> float:
    """Modulation depth in recipe units -> stored depth. Cutoff depth is given in semitones."""
    if target.endswith("_cutoff"):
        return float(depth)
    return float(depth)


# ---------------------------------------------------------------- patch XML
class Patch:
    """Surge XT patch: the chunk after the fxp header is 'sub3', uint32 xml size, six uint32 wavetable
    sizes, the XML, then wavetable data."""

    def __init__(self, fxp: bytes):
        self.header = fxp[:60]
        body = fxp[60:]
        if body[:4] != b"sub3":
            raise ValueError("not a Surge sub3 patch")
        n = struct.unpack_from("<I", body, 4)[0]
        self.wt_sizes = body[8:32]
        self.xml = body[32:32 + n].decode("utf-8")
        self.tail = body[32 + n:]

    def _elem(self, name):
        m = re.search(rf"<{name} type=\"\d\" value=\"[^\"]*\"[^>]*?(/>|>)", self.xml)
        if not m:
            raise KeyError(f"Surge patch has no parameter '{name}'")
        return m

    def set(self, name: str, value):
        """Set a parameter's stored value. Oscillator params take the int/float type of the patch's
        oscillator type (OSC_INT_PARAMS), so set a_oscN_type before its params."""
        m = self._elem(name)
        tag = m.group(0)
        is_int = 'type="0"' in tag
        om = re.match(r"a_osc(\d)_param(\d)$", name)
        if om:
            ot = int(re.search(rf'<a_osc{om.group(1)}_type type="0" value="(\d+)"', self.xml).group(1))
            is_int = int(om.group(2)) in OSC_INT_PARAMS.get(ot, ())
            tag = re.sub(r'type="\d"', f'type="{0 if is_int else 2}"', tag, count=1)
        val = str(int(round(float(value)))) if is_int else f"{float(value):.8f}"
        new = re.sub(r'value="[^"]*"', f'value="{val}"', tag, count=1)
        self.xml = self.xml[:m.start()] + new + self.xml[m.end():]

    def set_attr(self, name: str, attr: str, value):
        m = self._elem(name)
        tag = m.group(0)
        if f' {attr}="' in tag:
            new = re.sub(rf' {attr}="[^"]*"', f' {attr}="{value}"', tag)
        else:
            new = tag[:-2 if tag.endswith("/>") else -1].rstrip() + f' {attr}="{value}" ' + ("/>" if tag.endswith("/>") else ">")
        self.xml = self.xml[:m.start()] + new + self.xml[m.end():]

    def add_mod(self, target: str, source: int, depth: float):
        m = self._elem(target)
        tag = m.group(0)
        route = f'<modrouting source="{source}" depth="{depth:.6f}" muted="0" source_index="0" />'
        if tag.endswith("/>"):
            new = tag[:-2].rstrip() + ">" + route + f"</{target}>"
        else:
            new = tag + route
        self.xml = self.xml[:m.start()] + new + self.xml[m.end():]

    def fxp(self, name="framework") -> bytes:
        x = self.xml.encode("utf-8")
        body = b"sub3" + struct.pack("<I", len(x)) + self.wt_sizes + x + self.tail
        h = bytearray(self.header)
        struct.pack_into(">i", h, 4, len(h) + len(body) - 8)      # fxp byteSize
        h[28:56] = name.encode("ascii", "replace")[:27].ljust(28, b"\0")
        struct.pack_into(">i", h, 56, len(body))                   # chunk size
        return bytes(h) + body


def save_patch(p: Patch, label: str) -> Path:
    data = p.fxp(label)
    path = PATCH_DIR / f"{label}_{hashlib.sha256(data).hexdigest()[:16]}.fxp"
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.exists():
        tmp = path.with_suffix(".tmp")
        tmp.write_bytes(data)
        tmp.replace(path)
    return path


# ---------------------------------------------------------------- recipes
def load_recipes(genre_id: str) -> dict:
    path = RECIPES / f"{genre_id}.toml"
    if not path.exists():
        raise FileNotFoundError(f"no sound recipes for genre '{genre_id}' ({path})")
    return tomllib.loads(path.read_text(encoding="utf-8"))


def _draw(v, rng: random.Random, key: str, drawn: dict):
    """[lo, hi] numbers -> uniform draw; a list of strings -> one of them; else the value as is.
    Integer bounds give an integer. Every draw is logged in `drawn`."""
    if isinstance(v, list) and len(v) == 2 and all(isinstance(a, (int, float)) and not isinstance(a, bool) for a in v):
        lo, hi = v
        x = rng.randint(lo, hi) if isinstance(lo, int) and isinstance(hi, int) else rng.uniform(lo, hi)
        x = x if isinstance(x, int) else round(x, 4)
        drawn[key] = x
        return x
    if isinstance(v, list) and v and all(isinstance(a, str) for a in v):
        x = rng.choice(v)
        drawn[key] = x
        return x
    return v


def pick_recipe(recipes: dict, part: str, words: str, rng: random.Random):
    """Weighted choice; each recipe word found in `words` multiplies its weight by 4."""
    table = recipes.get(part)
    if not table:
        raise KeyError(f"no '{part}' recipes; known parts: {sorted(k for k in recipes if isinstance(recipes[k], dict))}")
    ws = set(re.findall(r"[a-z]+", (words or "").lower()))
    names = sorted(table)
    weights = []
    for n in names:
        hits = len(ws & set(table[n].get("words", [])))
        weights.append(table[n].get("weight", 1.0) * (4.0 ** hits))
    return rng.choices(names, weights=weights, k=1)[0]


def patch_from_recipe(r: dict, rng: random.Random, bpm: float, label: str):
    """-> (fxp path, drawn values). Recipe keys: set (fixed), draw (ranges), lfo (list), mod (list)."""
    drawn = {}
    p = Patch(INIT_PATCH.read_bytes())
    values = {}
    for k, v in (r.get("set") or {}).items():
        values[k] = v
    for k, v in (r.get("draw") or {}).items():
        values[k] = _draw(v, rng, k, drawn)
    for i, lfo in enumerate(r.get("lfo") or []):
        slot = lfo.get("slot", i)          # XML a_lfo{slot}; 0-5 voice LFOs, 6-11 scene LFOs
        pre = f"a_lfo{slot}_"
        for k in ("shape", "rate", "trigmode", "phase", "deform", "unipolar", "magnitude", "attack", "decay", "sustain", "release"):
            if k in lfo:
                values[pre + k] = _draw(lfo[k], rng, pre + k, drawn)
        values.setdefault(pre + "trigmode", "Keytrigger")
    for k in sorted(values, key=lambda k: not k.endswith("_type")):   # osc types before their params
        p.set(k, to_surge(k, values[k], bpm))
    for i, lfo in enumerate(r.get("lfo") or []):
        slot = lfo.get("slot", i)
        src = 17 + slot if slot < 6 else 23 + slot - 6
        for tgt, d in (lfo.get("to") or {}).items():
            dv = _draw(d, rng, f"lfo{slot}->{tgt}", drawn)
            p.add_mod(tgt, src, depth_to_surge(tgt, dv))
    for m in r.get("mod") or []:
        dv = _draw(m["depth"], rng, f"{m['source']}->{m['target']}", drawn)
        p.add_mod(m["target"], MOD_SOURCES[m["source"]], depth_to_surge(m["target"], dv))
    return save_patch(p, label), drawn


# ---------------------------------------------------------------- level and tuning
def default_render(spec, events, dur):
    import engine
    return engine.plugin_render(spec, events, dur)


# Oscillator 1 alone: both filters, the waveshaper, oscillators 2 and 3 and the noise switched off.
DRY_OFF = {"a_filter1_type": 0, "a_filter2_type": 0, "a_ws_type": 0, "a_mute_o2": 1, "a_mute_o3": 1,
           "a_mute_noise": 1}


def dry_patch(source: str) -> Path:
    """The patch with only oscillator 1 sounding, unfiltered and unshaped, for the pitch measurement.
    Comb, allpass, band-pass and folding effects colour the harmonics (YIN then finds no pitch, or an
    octave harmonic); the oscillator pitch underneath is what the tuning is about. Pitch modulation
    (a_pitch) is kept."""
    p = Patch(Path(source).read_bytes())
    for k, v in DRY_OFF.items():
        p.set(k, v)
    return save_patch(p, Path(source).stem.rsplit("_", 1)[0] + "_dry")


def _notes_events(keys, hold):
    return ([(bytes([0x90, k, 100]), 0.0) for k in keys] +
            [(bytes([0x80, k, 0]), hold) for k in keys])


def calibrate(spec: dict, render=default_render, note=None, hold=1.0, total=None):
    """gain_db so a velocity-100 test peaks at TARGET_PEAK_DB, and tune_cents by YIN.
    Level: the test note, or the chord spec["test_chord"] (intervals above the test note) for parts
    that play chords. hold: long enough for the attack to finish (build passes attack + 0.5 s).
    Tuning: oscillator 1 alone (dry_patch), one test note. A pitched spec whose oscillator has no
    measurable pitch is an error."""
    k = note if note is not None else spec["test_note"]
    total = total if total is not None else hold + 1.0
    keys = [k + i for i in spec.get("test_chord") or [0]]
    x = render(spec, _notes_events(keys, hold), total)
    peak = float(np.abs(x).max())
    if peak < 1e-5:
        raise RuntimeError(f"{spec.get('recipe')}: test notes {keys} are silent")
    spec["gain_db"] = round(TARGET_PEAK_DB - 20 * math.log10(peak), 1)
    spec["tune_cents"] = None
    if spec["pitched"]:
        dry = dict(spec, source=str(dry_patch(spec["source"])))
        y = render(dry, _notes_events([k], max(hold, 0.6)), max(hold, 0.6) + 0.5)
        f = analysis.yin_pitch(y, SR, start=0.05, length=0.4)
        if f is None:
            raise RuntimeError(f"{spec.get('recipe')}: no pitch found on oscillator 1 for test note {k}")
        c = float(analysis.cents(f, k))
        octs = int(round(c / 1200))
        if octs:
            spec["transpose"] = -12 * octs
        spec["tune_cents"] = round(c - 1200 * octs, 1)
    return spec


def attack_seconds(r: dict, drawn: dict, bpm: float) -> float:
    """The amp envelope attack the recipe sets or drew, in seconds."""
    v = drawn.get("a_env1_attack", (r.get("set") or {}).get("a_env1_attack", 1.0))
    return 1.0 / note_value_hz(v, bpm) if isinstance(v, str) else float(v) / 1000.0


# ---------------------------------------------------------------- catalogue parts
def _catalogue():
    import catalogue
    return catalogue.load_catalogue()


def drum_specs(recipes: dict, rng: random.Random, cat=None) -> dict:
    """{piece: catalogue spec + 'note'} from the recipe file's [drums.<piece>] choices."""
    cat = cat or _catalogue()
    out = {}
    for piece, opts in (recipes.get("drums") or {}).items():
        choice = rng.choice(opts["choices"])
        name, note = choice["instrument"], choice["note"]
        if name not in cat:
            raise KeyError(f"drums.{piece}: '{name}' is not in the catalogue")
        spec = {k: v for k, v in cat[name].items() if k != "group_file"}
        spec.update(note=note, recipe=f"catalogue:{name}", drawn={"instrument": name, "note": note},
                    catalogue_name=name)
        out[piece] = spec
    return out


def catalogue_spec(part: str, words: str, recipes: dict, rng: random.Random, cat=None) -> dict:
    """Acoustic / sample parts: [catalogue] maps a part name to catalogue instrument names."""
    cat = cat or _catalogue()
    names = (recipes.get("catalogue") or {}).get(part)
    if not names:
        raise KeyError(f"no recipe or catalogue entry for part '{part}'")
    name = rng.choice(names)
    spec = {k: v for k, v in cat[name].items() if k != "group_file"}
    spec.update(recipe=f"catalogue:{name}", drawn={"instrument": name}, catalogue_name=name)
    return spec


# ---------------------------------------------------------------- build
SYNTH_PARTS = ("growl", "sub", "lead", "pad", "fx")
ALIASES = {"bass": "growl", "mid_bass": "growl", "riser": "fx", "impact": "fx", "melody": "lead", "hook": "lead"}


def build(genre: dict, part: str, words: str, rng: random.Random, bpm: float, *, render=default_render,
          calibrate_level=True, recipe: str | None = None) -> dict:
    """Instrument spec for one part. `drums` returns {piece: spec}. render(spec, events, dur) -> audio
    is used for the test note (default: engine.plugin_render, cached, under the render lock).
    recipe: force one recipe by name (tests); otherwise picked by weight and words."""
    gid = genre["meta"]["id"]
    recipes = load_recipes(gid)
    part_key = ALIASES.get(part, part)
    if part_key == "drums":
        return drum_specs(recipes, rng)
    if part_key not in SYNTH_PARTS:
        return catalogue_spec(part_key, words, recipes, rng)
    name = recipe or pick_recipe(recipes, part_key, words, rng)
    r = recipes[part_key][name]
    label = f"{gid}_{part_key}_{name}"
    path, drawn = patch_from_recipe(r, rng, bpm, label)
    spec = {
        "engine": "surge", "source": str(path), "params": {}, "licence": LICENCE,
        "use": r.get("use", f"{gid} {part_key}"), "range": list(r["range"]),
        "test_note": int(r["test_note"]), "pitched": bool(r.get("pitched", True)),
        "gain_db": 0.0, "transpose": 0, "fine_tune_cents": 0.0, "tune_cents": None,
        "recipe": name, "drawn": drawn, "bpm": bpm,
    }
    if r.get("test_chord"):
        spec["test_chord"] = [int(i) for i in r["test_chord"]]
    if calibrate_level:
        calibrate(spec, render, hold=max(1.0, attack_seconds(r, drawn, bpm) + 0.5))
    return spec


def song_instruments(genre: dict, parts: dict, seed: int, bpm: float, **kw) -> dict:
    """{part: words} -> {instrument name: spec} for Song.instruments. Drum pieces are named
    '<part>_<piece>'. One rng per song, drawn in sorted part order so a seed repeats."""
    rng = random.Random(seed)
    out = {}
    for part in sorted(parts):
        s = build(genre, part, parts[part], rng, bpm, **kw)
        if part == "drums":
            out.update({f"drums_{k}": v for k, v in s.items()})
        else:
            out[part] = s
    return out


if __name__ == "__main__":
    g = tomllib.loads((HERE.parent.parent.parent / "docs" / "music_research" / "genres" / "riddim.toml").read_text(encoding="utf-8"))
    print(json.dumps(build(g, sys.argv[1] if len(sys.argv) > 1 else "growl", "", random.Random(1), 150.0,
                           calibrate_level=False), indent=1))
