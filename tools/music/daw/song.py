"""The song file: load, check and save `songs/<name>.song.toml` (docs/daw.md, "Song file").

    s = Song.load(path); s.add_track("808", group="bass"); s.save(path)

Every key is listed below. Unknown keys are errors. Saving writes the keys in a fixed order and
leaves out keys at their default, so a small edit makes a small diff. Bars are 1-based and
inclusive: bars = [9, 24] is bar 9 start to bar 24 end.

[song]           name, bars (song length), sections, and optional genre, bpm and key ("F minor").
                 A new project starts without genre, bpm and key; the agent or you set them.
                 Until bpm is set, timing uses 120 BPM and clips don't render; note clips need
                 the key.
                 sections = [ { name = "drop", bars = [9, 24] }, ... ]
[[tempo]]        bar (2 or later), bpm (40-300): the tempo from the start of that bar on; bar 1
                 plays at the song bpm. In bar order, one per bar. ramp = true (written only
                 when set): the tempo ramps to bpm from the start of the previous change's bar
                 (bar 1 for the first), linear in BPM over beats.
[[signature]]    bar, num (1-64), den (1, 2, 4, 8, 16 or 32): the time signature from the start of
                 that bar on; 4/4 until the first. A beat stays a quarter note. The Rust editor
                 plays both; this Python code reads, checks and writes them and its renderer
                 refuses a song that has them (Song.plugin_refusal).
[[marker]]       bar (1 or later), name (text): a named bar of the song. In bar order, one per
                 bar. Markers only mark places; they change nothing in the sound or the timing.
[samples.<name>] from   a file path (absolute, or relative to the song file or the repo) or a
                        library id (resolved through daw.library when it can be imported)
                 edits  list of edit strings, applied in order at render time (daw/edit.py)
                 slices list of { slice = <n>, pitch = <semitones, -24..24>, gain_db = <-60..12>, reverse = true }
                        per-slice settings, sorted by slice, default values left out (Rust only: the
                        Python renderer refuses a song that plays them)
[[tracks]]       name, kind ("track", "group" or "return"; default "track"),
                 group     the group track this one feeds (default: the master),
                 volume_db (default 0), pan (-1 left .. 1 right, default 0), mute (default false),
                 color     "#rrggbb" the editor draws the track in (default: the editor's own),
                 frozen    the song sample a frozen track plays instead of its clips, instrument and
                           effects (track freeze; Rust only: the Python renderer refuses those songs),
                 instrument the key of a [plugins.<key>] table that plays the track's note clips,
                 layer     [{ track = <instrument track>, db, low, high, vel_low, vel_high }, ...]: the track
                           plays no sound of its own; its note clips play on those tracks, each with its
                           own level, key range and velocity range (Rust only: the Python renderer refuses
                           a song that has one),
                 arp       { mode, rate, gate, octaves, seed }: the instrument track's arpeggiator, off
                           when absent (Rust only: the Python renderer refuses a song that has one),
                 sends     { <return name> = <dB> }, post-fader (Rust only: <dB> can be { db = <dB>, pre = true },
                           and the name can be a group; the Python renderer refuses those songs),
                 sidechain { from = <track>, depth_db = 6, attack_ms = 1, release_ms = 120 },
                 fx        list of effect strings (daw/fx.py), in chain order; "plugin <key>" (and
                           "plugin <key> bypass") is a hosted plugin from a [plugins.<key>] table;
                           limiter, flanger, phaser, pitch, plate, convolution, vocoder, spectrum, tremolo, autopan, midside, stepgate, tape, multiband, splitter and pitchfix are Rust only (this code reads,
                           checks and writes them; the Python renderer refuses a song that has one)
[plugins.<key>]  a hosted VST3 or CLAP plugin, used once: as one effect in a chain or as one track's
                 instrument; or a built-in instrument of the Rust editor (format "builtin", id
                 "builtin:synth", "builtin:drums" or "builtin:sampler"), only as a track's instrument.
                 The Rust editor and daw-rs-rust play them; this Python code reads, checks and writes
                 them as the Rust model does and refuses to render a song that uses one.
                 name, id ("vst3:<id>", "clap:<id>" or "builtin:<kind>"), format ("vst3", "clap" or
                 "builtin"), vendor, version, state (a file name ending .state in the song's .plugins
                 folder), preset (a built-in synth's factory preset), samples (a built-in sampler's
                 sample, or a drum sampler's pads in order, "" = empty pad), and
                 params = [ { id = <number>, name = "<text>", value = <number> }, ... ]
[[clips]]        audio clip: track, bars, sample, beat (1-based start beat in the first bar,
                 default 1), beats (length in beats; default: to the end of the last bar),
                 start (seconds into the sample, default 0), loop (default false),
                 gain_db (default 0), fade_in_ms / fade_out_ms (default 2, a declick),
                 reverse (default false), mute (default false: a muted clip doesn't play),
                 take_group and take (default "" and 0: a clip that is a take of a loop recording
                 names the pass, take_group, and its number, take, 1 or more; takes of one group
                 play the same range and all but one are muted; no sound changes, so the Python
                 renderer plays them as they are; the Rust editor's `clip take` picks and comps),
                 stretch (default 1: the clip plays its sample this many times as long, pitch kept,
                 0.25 to 4; start counts seconds of the stretched sample; the Rust editor plays it,
                 the Python renderer refuses a song that has one),
                 name and color ("" by default: the name the timeline shows and the colour it draws the
                 clip in, "#rrggbb"; the sample's name and the track's colour when empty; they change
                 no sound, so the Python renderer plays the clip as it is),
                 fade_curve ("linear" by default, or "equal_power": the fades follow a quarter sine,
                 so a fade out and a fade in over the same frames keep the power, a crossfade; the
                 Rust editor plays it, the Python renderer refuses a song that has one),
                 pan (-1 to 1, default 0: a balance like a track's) and pitch (-24 to 24 semitones,
                 default 0: speed and pitch change together); a channel rack step writes them
                 (docs/guide/named_patterns.md); the Rust editor plays them, the Python
                 renderer refuses a song that has one,
                 transpose (-24 to 24 semitones, default 0: the pitch moves and the length stays;
                 0.25 is 25 cents; `pitch` above changes the speed as well) and warp (default false:
                 the clip keeps its length in beats through tempo changes) with warp_bpm (20 to 999,
                 the tempo of the sample) and warp_markers ([ [sample seconds, beat], ... ], both
                 rising: beat 0 is the sample's first frame; docs/model.md "Clip warp"); the Rust
                 editor plays them, the Python renderer refuses a song that has one
                 (a note clip on a track with an instrument has sample = "")
                 note clip (has `notes`): track, bars, beat, beats, sample, notes (note text,
                 framework/plan.py syntax: scale degrees of the song key, one bar per '|'),
                 octave (octave of degree 1, default 1), glide_ms (default 0), velocity (1-127,
                 default 127), release_ms (default 30), gain_db (default 0), mute,
                 bend = [ [beat, semitones], ... ] (pitch bend: beats from the clip start, held
                 outside the points, a third element shapes the segment as on automation points;
                 plays on instrument tracks; bend_loop = true repeats it with the note text), controllers = [ { lane = "cc1", points = [[beat, value]] }, ... ] (controller lanes, the Rust editor plays them), bend_range (1-48 semitones at full bend, default 2; a hosted
                 plugin's own bend range must match, the built-in synth and sampler play the
                 semitones as written)
[[automation]]   track, param, fx (optional: 1-based index or name of the effect in the track's
                 chain, or "instrument" for the track's plugin instrument; without it param is a
                 track param: volume_db or pan; a plugin lane's param is the plugin's parameter id),
                 points = [ [bar, value], ... ] with bar a position (9.0 = start of bar 9,
                 9.5 = half way through bar 9), linear between points, held outside them;
                 a third element shapes the segment to the next point: a curve -1..1
                 ([9.0, -10.0, 0.5]; above 0 starts slow, below 0 fast; render.py curve_k) or
                 "hold" (the value stays until the next point, then jumps);
                 or, instead of points, lfo = { shape, rate or hz, depth, center, phase, seed }:
                 the value is center + depth * a wave -1..1 (shape sine, triangle, saw, square,
                 random: held, a new value each cycle from seed, or smooth: half a cosine from each
                 cycle's random value to the next), rate = bars a cycle ("1/16" ..
                 "4") or hz = cycles a second, phase = where in its cycle the wave is at bar 1
                 (degrees 0..360, default 0), seed a whole number (default 0); lfo_points
[[automation_clips]]
                 track, param and fx as on [[automation]]; start (bar position), len (bars it
                 plays), offset (optional, bars into its points where it starts playing), points =
                 [ [bars from the clip's point 0, value], ... ]; read and written here, played only by the Rust model
A sample name may carry a slice: "bass.3" is slice 3 of a sample with a `chop` edit.
"""
from __future__ import annotations

import copy
import json
import math
import re
import tomllib
from dataclasses import asdict, dataclass, field, fields
from pathlib import Path


class SongError(ValueError):
    pass


KINDS = ("track", "group", "return")
DEFAULT_BPM = 120.0            # timing of a song whose bpm is not set yet
TRACK_PARAMS = ("volume_db", "pan", "polarity", "stereo_sep")
INSTRUMENT_FX = "instrument"   # what fx = "instrument" on an automation lane means
LFO_SHAPES = ("sine", "triangle", "saw", "square", "random", "smooth")
LFO_RATES = ("1/16", "1/12", "1/8", "1/6", "1/4", "1/3", "1/2", "1", "2", "4")   # bars a cycle
LFO_KEYS = ("shape", "rate", "hz", "depth", "center", "phase", "seed")
PLUGIN_KEYS = ("name", "id", "format", "vendor", "version", "state", "preset", "samples", "params", "key_from", "multi_out")
PLUGIN_FORMATS = ("vst3", "clap", "builtin")
BUILTIN_IDS = ("builtin:synth", "builtin:drums", "builtin:sampler")   # the Rust editor's instruments
NAME_RE = re.compile(r"[A-Za-z0-9_\-]+")
COLOR_RE = re.compile(r"#[0-9a-fA-F]{6}")


# ---------------------------------------------------------------- parts
@dataclass
class Section:
    name: str
    bars: list


@dataclass
class SongInfo:
    name: str
    genre: str                     # "" = not set
    bpm: float | None              # None = not set
    key: str                       # "" = not set
    bars: int
    sections: list = field(default_factory=list)


@dataclass
class SampleDef:
    name: str
    from_: str
    edits: list = field(default_factory=list)
    slices: list = field(default_factory=list)   # [{ slice, pitch?, gain_db?, reverse? }], Rust plays them


@dataclass
class Track:
    name: str
    kind: str = "track"
    group: str = ""
    volume_db: float = 0.0
    pan: float = 0.0
    mute: bool = False
    color: str = ""                # "#rrggbb"; "" = the editor's default
    frozen: str = ""               # the song sample a frozen track plays instead (Rust only)
    polarity: bool = False         # flipped polarity (Rust only)
    stereo_sep: float = 0.0        # stereo separation in percent, -100 to 100 (Rust only)
    job: str = ""                  # what the track does in the song, as stated (Rust only)
    raw: str = ""                  # why the track has no effects on purpose (Rust only)
    output_of: dict = field(default_factory=dict)   # { plugin, bus }: plays a plugin's extra output (Rust only)
    instrument: str = ""           # key of the [plugins] table that plays the note clips; "" = their samples
    layer: list = field(default_factory=list)   # [{ track, db, low, high, vel_low, vel_high }]: plays its notes on those tracks (Rust only)
    arp: dict = field(default_factory=dict)     # { mode, rate, gate, octaves, seed }: the arpeggiator (Rust only)
    sends: dict = field(default_factory=dict)
    sidechain: dict = field(default_factory=dict)
    fx: list = field(default_factory=list)


@dataclass
class PluginParam:
    """One parameter value set on a plugin, by the plugin's parameter id."""
    id: int
    name: str
    value: float


@dataclass
class PluginInst:
    """A hosted plugin in the song ([plugins.<key>]). Python never hosts it; it only keeps it."""
    key: str
    name: str
    id: str                        # "vst3:<class id>" or "clap:<plugin id>"
    format: str                    # "vst3" or "clap"
    vendor: str = ""
    version: str = ""
    state: str = ""                # state file in the song's .plugins folder; "" = the plugin's defaults
    params: list = field(default_factory=list)
    preset: str = ""               # a built-in synth's preset; "" = its defaults
    samples: list = field(default_factory=list)   # a built-in sampler's sample or drum pads
    key_from: str = ""             # the track that feeds the plugin's aux input (Rust only)
    multi_out: bool = False        # the plugin's extra output buses are on (Rust only)


def plugin_key_of(spec) -> str | None:
    """The key of a "plugin <key>" or "plugin <key> bypass" effect string, else None."""
    t = spec.split() if isinstance(spec, str) else []
    if len(t) == 2 and t[0] == "plugin":
        return t[1]
    if len(t) == 3 and t[0] == "plugin" and t[2] == "bypass":
        return t[1]
    return None


STATE_RE = re.compile(r"[A-Za-z0-9_.\-]+")


def state_name_ok(s) -> bool:
    return isinstance(s, str) and s.endswith(".state") and len(s) > 6 and bool(STATE_RE.fullmatch(s)) and not s.startswith(".")


SIDECHAIN_DEFAULTS = {"depth_db": 6.0, "attack_ms": 1.0, "release_ms": 120.0}


@dataclass
class Clip:
    track: str
    bars: list
    sample: str
    beat: float = 1.0
    beats: float | None = None
    gain_db: float = 0.0
    # audio clip
    start: float = 0.0
    loop: bool = False
    fade_in_ms: float = 2.0
    fade_out_ms: float = 2.0
    reverse: bool = False
    # note clip
    notes: str | None = None
    octave: int = 1
    glide_ms: float = 0.0
    velocity: int = 127
    release_ms: float = 30.0
    mute: bool = False             # a muted clip stays in the song and doesn't play
    stretch: float = 1.0           # audio clip: plays its sample this many times as long, pitch kept
    fade_curve: str = "linear"     # audio clip: "linear" or "equal_power" fades (a crossfade is two of the latter)
    pan: float = 0.0               # audio clip: balance, -1 (left) to 1 (right); the Rust editor plays it
    pitch: float = 0.0             # audio clip: semitones, speed and pitch together; the Rust editor plays it
    transpose: float = 0.0         # audio clip: semitones, length kept; the Rust editor plays it
    filter_hz: float = 0.0         # audio clip: low-pass cutoff in Hz on this clip alone (0: none); the Rust editor plays it
    filter_q: float = 0.7          # audio clip: that low-pass's resonance; only with a filter_hz
    warp: bool = False             # audio clip: keeps its length in beats through tempo changes; the Rust editor plays it
    warp_bpm: float = 0.0          # audio clip: the tempo of its sample (0: never warped)
    warp_markers: list = field(default_factory=list)   # audio clip: [sample seconds, beat], both rising
    take_group: str = ""           # the recording pass this clip is a take of ("" for none); changes no sound
    take: int = 0                  # which take of its group (1 or more; 0 when take_group is empty)
    name: str = ""                 # audio clip: the name the timeline shows ("" for the sample's); changes no sound
    color: str = ""                # audio clip: "#rrggbb" the timeline draws it in ("" for the track's); changes no sound
    bend: list = field(default_factory=list)   # note clip pitch bend: [beat, semitones(, shape)]
    bend_range: int = 2            # semitones at full bend
    bend_loop: bool = False        # the bend curve repeats with the note text (a curve made by the Rust editor)
    controllers: list = field(default_factory=list)  # note clip controller lanes: { lane, points }; the Rust editor plays them
    pattern: str = ""              # pattern clip: the [[patterns]] entry it plays as one block; the Rust editor plays it
    pattern_start: float = 0.0     # pattern clip: the beat of the pattern it starts at

    @property
    def is_note(self) -> bool:
        return self.notes is not None

    @property
    def is_pattern(self) -> bool:
        return bool(self.pattern)


AUDIO_CLIP_KEYS = ("track", "bars", "sample", "beat", "beats", "start", "loop", "gain_db", "fade_in_ms",
                   "fade_out_ms", "reverse", "mute", "stretch", "fade_curve", "pan", "pitch", "transpose", "warp", "warp_bpm",
                   "warp_markers", "take_group", "take", "name", "color", "filter_hz", "filter_q")


PATTERN_CLIP_KEYS = ("track", "bars", "pattern", "beat", "beats", "pattern_start", "loop", "mute")


def clip_fields(c: Clip) -> dict:
    """asdict(c) for keys and the changes log: stretch only on a stretched clip, so the keys of
    other clips stay as they were (the Rust model does the same)."""
    d = asdict(c)
    if d.get("stretch") == 1.0:
        d.pop("stretch")
    if d.get("fade_curve") == "linear":
        d.pop("fade_curve")
    for k in ("pan", "pitch", "transpose", "warp_bpm", "filter_hz"):
        if d.get(k) == 0.0:
            d.pop(k)
    if d.get("filter_q") == 0.7:
        d.pop("filter_q")
    if not d.get("warp"):
        d.pop("warp", None)
    if not d.get("warp_markers"):
        d.pop("warp_markers", None)
    if not d.get("bend_loop"):
        d.pop("bend_loop", None)
    if not d.get("controllers"):
        d.pop("controllers", None)
    if not d.get("take"):
        d.pop("take_group", None)
        d.pop("take", None)
    if not d.get("pattern"):
        d.pop("pattern", None)
        d.pop("pattern_start", None)
    elif d.get("pattern_start") == 0.0:
        d.pop("pattern_start")
    for k in ("name", "color"):
        if d.get(k) == "":
            d.pop(k)
    return d
CTL_LANE_RE = re.compile(r"cc\d{1,3}|pressure|(pressure|expression|brightness|vibrato):\d{1,3}")
NOTE_CLIP_KEYS = ("track", "bars", "sample", "beat", "beats", "notes", "octave", "glide_ms", "velocity",
                  "release_ms", "gain_db", "mute", "bend", "bend_range", "bend_loop", "controllers", "take_group", "take")


@dataclass
class Automation:
    track: str
    param: str
    points: list                     # empty on an LFO lane
    fx: int | str | None = None
    lfo: dict | None = None          # set: the lane is an LFO (keys in LFO_KEYS order)


def auto_key(a: Automation) -> dict:
    """asdict(a) for the render keys; lfo only when set, so lanes of points keep their keys."""
    d = asdict(a)
    if d["lfo"] is None:
        del d["lfo"]
    return d


def _lfo_cycle_bars(lfo, bar_s):
    if "rate" in lfo:
        a, _, b = lfo["rate"].partition("/")
        return float(a) / float(b) if b else float(a)
    return 1.0 / (lfo["hz"] * bar_s)


def lfo_random(seed: int, k: int) -> float:
    """The random shape's value for cycle k: splitmix64 of the seed and the cycle, -1..1
    (the Rust model's lfo_random)."""
    m = (1 << 64) - 1
    z = (((seed << 32) ^ k) + 0x9E3779B97F4A7C15) & m
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & m
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & m
    z ^= z >> 31
    return (z >> 11) / float(1 << 53) * 2.0 - 1.0


def lfo_wave(lfo, k: int, x: float) -> float:
    """The wave (-1..1) x (0..1) of the way through cycle k."""
    sh = lfo["shape"]
    if sh == "sine":
        return math.sin(2.0 * math.pi * x)
    if sh == "triangle":
        return 4.0 * x if x < 0.25 else (2.0 - 4.0 * x if x < 0.75 else 4.0 * x - 4.0)
    if sh == "saw":
        return 2.0 * x - 1.0
    if sh == "square":
        return 1.0 if x < 0.5 else -1.0
    if sh == "smooth":
        a = lfo_random(int(lfo.get("seed", 0)), k)
        return a + (lfo_random(int(lfo.get("seed", 0)), k + 1) - a) * (0.5 - 0.5 * math.cos(math.pi * x))
    return lfo_random(int(lfo.get("seed", 0)), k)


def lfo_value(lfo, bar: float, bar_s: float) -> float:
    """The exact value of an LFO lane at a bar position."""
    c = (bar - 1.0) / _lfo_cycle_bars(lfo, bar_s) + lfo.get("phase", 0) / 360.0
    k = math.floor(c)
    return lfo["center"] + lfo["depth"] * lfo_wave(lfo, k, c - k)


def lfo_points(lfo, bars: int, bar_s: float) -> list:
    """An LFO lane as points [bar, value, shape] from bar 1 to past the end of bar `bars`, the
    same as the Rust model's Lfo::points: exact corners for triangle, saw (a jump is two points at
    one bar), square and random (held), smooth (a random value each cycle, "smooth" to the next:
    half a cosine), 32 straight pieces a cycle for sine (fewer when that
    would pass 65536 points)."""
    ln = _lfo_cycle_bars(lfo, bar_s)
    p = lfo.get("phase", 0) / 360.0
    k0 = math.floor(p)
    k1 = math.floor(bars / ln + p) + 1
    sh = lfo["shape"]
    if sh == "sine":
        n = 32
        while (k1 - k0) * n > 65536 and n > 4:
            n //= 2
        marks = [(j / n, math.sin(2.0 * math.pi * j / n), 0) for j in range(n)]
    elif sh == "triangle":
        marks = [(0.0, 0.0, 0), (0.25, 1.0, 0), (0.75, -1.0, 0)]
    elif sh == "saw":
        marks = [(0.0, -1.0, 0), (1.0, 1.0, 0)]
    elif sh == "square":
        marks = [(0.0, 1.0, "hold"), (0.5, -1.0, "hold")]
    elif sh == "smooth":
        marks = [(0.0, 0.0, "smooth")]
    else:
        marks = [(0.0, 0.0, "hold")]
    c, d, seed = float(lfo["center"]), float(lfo["depth"]), int(lfo.get("seed", 0))
    out = []
    for k in range(k0, k1 + 1):
        for x, w, b in marks:
            if k == k1 and x > 0.0:
                break
            if sh in ("random", "smooth"):
                w = lfo_random(seed, k)
            out.append([1.0 + (k + x - p) * ln, c + d * w, b])
    return out


def _check_lfo(lfo, w):
    """The lfo table of an automation lane; returns its lowest and highest value."""
    if not isinstance(lfo, dict):
        _fail(w, 'must be a table like { shape = "sine", rate = "1/4", depth = 6.0, center = -6.0 }')
    _keys(lfo, LFO_KEYS, w)
    for k in ("shape", "depth", "center"):
        if k not in lfo:
            _fail(w, f"missing {k}")
    if not isinstance(lfo["shape"], str) or lfo["shape"] not in LFO_SHAPES:
        _fail(w, f"shape {lfo['shape']!r}: use {', '.join(LFO_SHAPES)}")
    if ("rate" in lfo) == ("hz" in lfo):
        _fail(w, 'give rate (bars a cycle, like "1/4") or hz, one of them')
    if "rate" in lfo and (not isinstance(lfo["rate"], str) or lfo["rate"] not in LFO_RATES):
        _fail(w, f"rate {lfo['rate']!r}: use {', '.join(LFO_RATES)}")
    if "hz" in lfo:
        _num(lfo["hz"], f"{w} hz", 0.01, 20)
    _num(lfo["depth"], f"{w} depth", 0)
    _num(lfo["center"], f"{w} center")
    if "phase" in lfo:
        _num(lfo["phase"], f"{w} phase", 0, 360)
    if "seed" in lfo:
        _num(lfo["seed"], f"{w} seed", 0, 2147483647, integer=True)
    return [lfo["center"] - lfo["depth"], lfo["center"] + lfo["depth"]]


# ---------------------------------------------------------------- checks
def _fail(where, msg):
    raise SongError(f"{where}: {msg}")


def _keys(d, allowed, where):
    if not isinstance(d, dict):
        _fail(where, "must be a table")
    bad = sorted(set(d) - set(allowed))
    if bad:
        _fail(where, f"unknown key{'s' if len(bad) > 1 else ''} {', '.join(bad)}; allowed: {', '.join(allowed)}")


def _num(v, where, lo=None, hi=None, integer=False):
    if isinstance(v, bool) or not isinstance(v, (int, float)) or (integer and not isinstance(v, int)):
        _fail(where, f"must be {'a whole number' if integer else 'a number'}, got {v!r}")
    if not math.isfinite(v) or (lo is not None and v < lo) or (hi is not None and v > hi):
        _fail(where, f"{v} is outside {lo} .. {hi}")
    return v


def _str(v, where, name=False):
    if not isinstance(v, str) or not v:
        _fail(where, f"must be a non-empty string, got {v!r}")
    if name and not NAME_RE.fullmatch(v):
        _fail(where, f"'{v}': use letters, digits, '_' and '-' only")
    return v


def _bool(v, where):
    if not isinstance(v, bool):
        _fail(where, f"must be true or false, got {v!r}")
    return v


def _bars(v, where, nbars=None):
    if not (isinstance(v, list) and len(v) == 2 and all(isinstance(b, int) and not isinstance(b, bool) for b in v)):
        _fail(where, f"bars must be [first, last] whole bar numbers, got {v!r}")
    if v[0] < 1 or v[1] < v[0]:
        _fail(where, f"bars {v}: first >= 1 and last >= first")
    if nbars is not None and v[1] > nbars:
        _fail(where, f"bars {v} run past the song's {nbars} bars")
    return list(v)


# ---------------------------------------------------------------- the song
class Song:
    """A song file in memory. Edit it with the add_/set_/remove_ methods (each checks its input),
    then save(). path is where it was loaded from (relative sample paths resolve against it)."""

    def __init__(self, info: SongInfo, samples=None, tracks=None, clips=None, automation=None, path=None, plugins=None):
        self.info = info
        self.plugins: dict[str, PluginInst] = plugins or {}
        self.samples: dict[str, SampleDef] = samples or {}
        self.tracks: list[Track] = tracks or []
        self.clips: list[Clip] = clips or []
        self.automation: list[Automation] = automation or []
        # [[patterns]] belong to the Rust model (editor/model/src/pattern.rs); the Python tools keep
        # them as they are so a song with patterns still opens, renders and saves
        self.patterns: list[dict] = []
        self.automation_clips: list[dict] = []   # [[automation_clips]]: read and written as they are
        # [[tempo]] and [[signature]] (tempo changes and time signatures) are read, checked and
        # written as the Rust model does; the Python renderer refuses a song that has them
        self.tempos: list[dict] = []
        self.signatures: list[dict] = []
        # [[marker]] (named bars) are read, checked and written as the Rust model does; they change
        # nothing in the sound, so the Python renderer plays a song that has them
        self.markers: list[dict] = []
        self.path = Path(path) if path else None

    # ------------------------------------------------ timing
    @property
    def tempo(self) -> float:
        """The bpm, or DEFAULT_BPM while it is not set."""
        return float(self.info.bpm) if self.info.bpm else DEFAULT_BPM

    def need_tempo(self):
        """Rendering clips needs the song's own tempo."""
        if not self.info.bpm and self.clips:
            raise SongError("the song has no BPM yet; set it first: song bpm=140")

    @property
    def beat_s(self) -> float:
        return 60.0 / self.tempo

    @property
    def bar_s(self) -> float:
        return 4 * self.beat_s

    def bar_time(self, bar: float) -> float:
        """Seconds from the song start to bar position `bar` (1.0 = song start)."""
        return (bar - 1.0) * self.bar_s

    def clip_span(self, c: Clip) -> tuple[float, float]:
        """(start, end) of a clip in seconds from the song start."""
        t0 = self.bar_time(c.bars[0]) + (c.beat - 1.0) * self.beat_s
        t1 = t0 + c.beats * self.beat_s if c.beats is not None else self.bar_time(c.bars[1] + 1)
        return t0, t1

    def section(self, name: str) -> Section:
        for s in self.info.sections:
            if s.name == name:
                return s
        raise SongError(f"no section '{name}'; sections: {', '.join(s.name for s in self.info.sections) or 'none'}")

    # ------------------------------------------------ lookups
    def track(self, name: str) -> Track:
        for t in self.tracks:
            if t.name == name:
                return t
        raise SongError(f"no track '{name}'; tracks: {', '.join(t.name for t in self.tracks) or 'none'}")

    def has_track(self, name: str) -> bool:
        return any(t.name == name for t in self.tracks)

    def sample(self, name: str) -> SampleDef:
        base = name.split(".")[0]
        if base not in self.samples:
            raise SongError(f"no sample '{base}'; samples: {', '.join(sorted(self.samples)) or 'none'}")
        return self.samples[base]

    def clips_on(self, track: str) -> list[tuple[int, Clip]]:
        return [(i, c) for i, c in enumerate(self.clips) if c.track == track]

    def automation_for(self, track: str, fx=None) -> list[Automation]:
        return [a for a in self.automation if a.track == track and (fx is None or a.fx == fx)]

    def children(self, group: str) -> list[Track]:
        return [t for t in self.tracks if t.group == group]

    # ------------------------------------------------ plugins
    def plugin_uses(self) -> list[tuple[str, str, int | None]]:
        """Where each plugin is used: (key, track, chain index 0-based, or None for the instrument)."""
        out = []
        for t in self.tracks:
            if t.instrument:
                out.append((t.instrument, t.name, None))
            for j, spec in enumerate(t.fx if isinstance(t.fx, list) else []):
                k = plugin_key_of(spec)
                if k is not None:
                    out.append((k, t.name, j))
        return out

    def drop_unused_plugins(self):
        """Drop the [plugins] tables no chain or instrument uses any more (after an effect, an
        instrument or a track goes)."""
        used = {u[0] for u in self.plugin_uses()}
        self.plugins = {k: p for k, p in self.plugins.items() if k in used}

    def plugin_refusal(self) -> str | None:
        """The message that stops the Python renderer when the song uses a plugin or has tempo
        changes or time signatures, else None."""
        if any(c.pattern for c in self.clips):
            return ("the song has pattern clips; the Python renderer doesn't play them: "
                    "render with --engine rust (daw-rs-rust) or the editor")
        for a in self.automation:
            if a.fx is None and a.param in ("polarity", "stereo_sep"):
                return (f"track {a.track} has {a.param} automation; the Python renderer doesn't play it: "
                        "render with --engine rust (daw-rs-rust) or the editor")
        for a in self.automation:
            if a.fx is None or a.fx == INSTRUMENT_FX:
                continue
            try:
                chain = self.track(a.track).fx
                spec = chain[_fx_index(chain, a.fx, "")]
            except Exception:
                continue
            if spec.split()[:1] == ["eq"] and a.param == "gain":
                top = max(a.lfo["center"] + a.lfo["depth"] if a.lfo else float("-inf"),
                          *(p[1] for p in a.points if isinstance(p, list) and len(p) > 1), float("-inf"))
                if top > 3.0:
                    return (f"track {a.track} has an eq gain automation above +3 dB; the Python renderer plays at most +3 dB: "
                            "render with --engine rust (daw-rs-rust) or the editor")
            if a.param in ("freq", "gain"):
                continue
            if spec.split()[:1] == ["eq"]:
                return (f"track {a.track} has {a.param} automation on an eq; the Python renderer automates only "
                        "an eq's freq and gain: render with --engine rust (daw-rs-rust) or the editor")
        if self.automation_clips:
            return ("the song has automation clips; the Python renderer doesn't play them: "
                    "render with --engine rust (daw-rs-rust) or the editor")
        if any(t.get("ramp") for t in self.tempos):
            return ("the song has a tempo ramp; the Python renderer plays one tempo in 4/4: "
                    "render with --engine rust (daw-rs-rust) or the editor")
        if self.tempos or self.signatures:
            return ("the song has tempo changes or time signatures; the Python renderer plays one tempo in 4/4: "
                    "render with --engine rust (daw-rs-rust) or the editor")
        from .edit import RUST_ONLY_OPS
        for sname, sd in self.samples.items():
            for etext in sd.edits:
                if isinstance(etext, str) and etext.split()[:1] and etext.split()[0] in RUST_ONLY_OPS:
                    return (f"sample {sname} has the edit '{etext}'; the Python renderer doesn't build it: "
                            "render with --engine rust (daw-rs-rust) or the editor")
        from . import fx
        kinds = {t.name: t.kind for t in self.tracks}
        for t in self.tracks:
            if t.layer:
                return (f"track {t.name} is a layer track; the Python renderer doesn't play layers: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if t.polarity:
                return (f"track {t.name} has its polarity flipped; the Python renderer doesn't play that: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if t.stereo_sep:
                return (f"track {t.name} has a stereo separation; the Python renderer doesn't play it: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if t.output_of:
                return (f"track {t.name} plays a plugin output; the Python renderer doesn't play that: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if t.arp:
                return (f"track {t.name} has an arpeggiator; the Python renderer doesn't play it: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if t.frozen:
                return (f"track {t.name} is frozen; the Python renderer doesn't play frozen tracks: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            for r, db in t.sends.items():
                if isinstance(db, dict) and db.get("pre"):
                    return (f"track {t.name} sends to {r} before the fader; the Python renderer sends after the fader: "
                            "render with --engine rust (daw-rs-rust) or the editor")
                if kinds.get(r) == "group":
                    return (f"track {t.name} sends to the group {r}; the Python renderer sends only to returns: "
                            "render with --engine rust (daw-rs-rust) or the editor")
                if kinds.get(r) == "track":
                    return (f"track {t.name} sends to the plain track {r}; the Python renderer sends only to returns: "
                            "render with --engine rust (daw-rs-rust) or the editor")
                if t.kind == "return":
                    return (f"return {t.name} sends to {r}; the Python renderer sends only from tracks: "
                            "render with --engine rust (daw-rs-rust) or the editor")
            for j, spec in enumerate(t.fx if isinstance(t.fx, list) else []):
                try:
                    eff = fx.parse(spec)
                except fx.FxError:
                    continue
                if eff.plugin is None and eff.v.get("key"):
                    return (f"track {t.name} has {eff.NAME} keyed by {eff.v['key']}; the Python renderer has no key input on it: "
                            "render with --engine rust (daw-rs-rust) or the editor")
                if getattr(eff, "RUST_ONLY", False):
                    return (f"track {t.name} has {eff.NAME}; the Python renderer has no {eff.NAME} effect: "
                            "render with --engine rust (daw-rs-rust) or the editor")
                if eff.plugin is None and eff.NAME == "eq" and eff.rust_only():
                    return (f"track {t.name} has an eq with a notch, an off band 1, bands 2 to 8 or a boost over +3 dB; the Python renderer plays one band up to +3 dB: "
                            "render with --engine rust (daw-rs-rust) or the editor")
                if eff.plugin is None and eff.v.get("lookahead", 1.0) != 1.0:
                    return (f"track {t.name} has {eff.NAME} with a look-ahead of {eff.v['lookahead']:g} ms; the Python renderer "
                            "plays the default (1 ms): render with --engine rust (daw-rs-rust) or the editor")
        for c in self.clips:
            if not c.is_note and c.stretch != 1.0:
                return (f"a clip on {c.track} is stretched; the Python renderer can't stretch clips: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if not c.is_note and (c.pan != 0.0 or c.pitch != 0.0):
                return (f"a clip on {c.track} has a pan or a pitch (a channel rack step mark); the Python renderer doesn't play them: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if not c.is_note and c.filter_hz != 0.0:
                return (f"a clip on {c.track} has a low-pass filter (a channel rack step mark); the Python renderer doesn't play it: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if not c.is_note and (c.transpose != 0.0 or c.warp):
                return (f"a clip on {c.track} is transposed or warped; the Python renderer doesn't play that: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if not c.is_note and c.fade_curve != "linear":
                return (f"a clip on {c.track} has an equal-power fade (a crossfade); the Python renderer fades in a straight line: "
                        "render with --engine rust (daw-rs-rust) or the editor")
            if c.bend and not c.mute:
                return (f"a note clip on {c.track} has pitch bend; the Python renderer doesn't play it: "
                        f"render with --engine rust (daw-rs-rust) or the editor")
            if c.controllers and not c.mute:
                return (f"a note clip on {c.track} has controller lanes; the Python renderer doesn't play them: "
                        f"render with --engine rust (daw-rs-rust) or the editor")
        played = {c.sample.split(".")[0] for c in self.clips if c.sample}
        for p in self.plugins.values():
            played.update(n.split(".")[0] for n in p.samples if n)
        for n, sd in self.samples.items():
            if sd.slices and n in played:
                return (f"sample {n} has slice settings (pitch, gain or reverse); the Python renderer doesn't play them: "
                        f"render with --engine rust (daw-rs-rust) or the editor")
        for key, track, _ in self.plugin_uses():
            p = self.plugins.get(key)
            if p is None:
                continue
            return (f'track {track} uses plugin "{p.name}" ({p.format}); the Python renderer can\'t host plugins: '
                    f"render with --engine rust (daw-rs-rust) or the editor")
        return None

    # ------------------------------------------------ edits: song and sections
    def set_song(self, **kw):
        new = copy.deepcopy(self)
        for k, v in kw.items():
            if k not in ("name", "genre", "bpm", "key", "bars"):
                _fail("song", f"unknown key {k}")
            setattr(new.info, k, v)
        new.validate()
        self.__dict__.update(new.__dict__)

    def set_section(self, name: str, bars):
        _str(name, "section name", name=True)
        _bars(list(bars), f"section {name}", self.info.bars)
        for s in self.info.sections:
            if s.name == name:
                s.bars = list(bars)
                break
        else:
            self.info.sections.append(Section(name, list(bars)))
        self.info.sections.sort(key=lambda s: s.bars[0])

    def remove_section(self, name: str):
        self.section(name)
        self.info.sections = [s for s in self.info.sections if s.name != name]

    # ------------------------------------------------ edits: samples
    def set_sample(self, name: str, from_: str, edits=()):
        """Add or replace a song sample."""
        _str(name, "sample name", name=True)
        old = self.samples.get(name)
        sd = SampleDef(name, from_, list(edits), list(old.slices) if old and old.from_ == from_ else [])
        _check_sample(sd, f"samples.{name}")
        self.samples[name] = sd

    add_sample = set_sample

    def remove_sample(self, name: str):
        self.sample(name)
        used = [i for i, c in enumerate(self.clips) if c.sample.split(".")[0] == name]
        if used:
            _fail(f"samples.{name}", f"still used by clips {used}; remove them first")
        del self.samples[name]

    # ------------------------------------------------ edits: tracks
    def add_track(self, name: str, **kw) -> Track:
        if self.has_track(name):
            _fail(f"track {name}", "already exists")
        t = Track(name, **kw)
        self.tracks.append(t)
        self._recheck(lambda: self.tracks.remove(t))
        return t

    def set_track(self, name: str, **kw) -> Track:
        t = self.track(name)
        old = copy.deepcopy(t)
        for k, v in kw.items():
            if k not in {f.name for f in fields(Track)} or k == "name":
                _fail(f"track {name}", f"unknown key {k}")
            setattr(t, k, v)
        self._recheck(lambda: t.__dict__.update(old.__dict__))
        return t

    def rename_track(self, name: str, new: str):
        t = self.track(name)
        if self.has_track(new):
            _fail(f"track {new}", "already exists")
        t.name = new
        for o in self.tracks:
            if o.group == name:
                o.group = new
            if name in o.sends:
                o.sends = {(new if k == name else k): v for k, v in o.sends.items()}
            if o.sidechain.get("from") == name:
                o.sidechain["from"] = new
            o.fx = [" ".join(f"key={new}" if w == f"key={name}" else w for w in s.split()) if f"key={name}" in s.split() else s for s in o.fx]
            for l in o.layer:
                if isinstance(l, dict) and l.get("track") == name:
                    l["track"] = new
        for c in self.clips:
            if c.track == name:
                c.track = new
        for a in self.automation:
            if a.track == name:
                a.track = new
        for c in self.automation_clips:
            if c.get("track") == name:
                c["track"] = new
        self.validate()

    def remove_track(self, name: str, with_clips=False):
        """Remove a track. Its clips and automation go too when with_clips is true; otherwise a track
        with clips is an error."""
        self.track(name)
        if self.clips_on(name) and not with_clips:
            _fail(f"track {name}", f"has {len(self.clips_on(name))} clips; remove them or pass with_clips")
        users = [t.name for t in self.tracks if t.group == name or name in t.sends or t.sidechain.get("from") == name]
        if users:
            _fail(f"track {name}", f"used by {', '.join(users)} (group, send or sidechain)")
        self.tracks = [t for t in self.tracks if t.name != name]
        self.clips = [c for c in self.clips if c.track != name]
        self.automation = [a for a in self.automation if a.track != name]
        self.automation_clips = [c for c in self.automation_clips if c.get("track") != name]
        self.drop_unused_plugins()

    def set_fx(self, track: str, chain: list[str]):
        self.set_track(track, fx=list(chain))

    def add_fx(self, track: str, spec: str, at: int | None = None):
        """Insert an effect (at = 1-based place, default the end). Automation that points at a later
        effect by number moves with it."""
        ch = list(self.track(track).fx)
        pos = len(ch) if at is None else max(0, min(len(ch), at - 1))
        ch.insert(pos, spec)
        old = copy.deepcopy(self.automation)
        old_clips = copy.deepcopy(self.automation_clips)
        for a in self.automation:
            if a.track == track and isinstance(a.fx, int) and not isinstance(a.fx, bool) and a.fx - 1 >= pos:
                a.fx += 1
        for c in self.automation_clips:
            f = c.get("fx")
            if c.get("track") == track and isinstance(f, int) and not isinstance(f, bool) and f - 1 >= pos:
                c["fx"] = f + 1
        try:
            self.set_fx(track, ch)
        except SongError:
            self.automation = old
            self.automation_clips = old_clips
            raise

    def remove_fx(self, track: str, which: int | str):
        """Remove an effect and its automation. Automation that points at a later effect by number
        moves with it."""
        ch = list(self.track(track).fx)
        i = _fx_index(ch, which, f"track {track}")
        old = copy.deepcopy(self.automation)
        keep = []
        for a in self.automation:
            if a.track == track and a.fx is not None and a.fx != INSTRUMENT_FX:
                j = _fx_index(ch, a.fx, "")
                if j == i:
                    continue
                if isinstance(a.fx, int) and not isinstance(a.fx, bool) and j > i:
                    a.fx -= 1
            keep.append(a)
        self.automation = keep
        old_clips = copy.deepcopy(self.automation_clips)
        keep_clips = []
        for c in self.automation_clips:
            f = c.get("fx")
            if c.get("track") == track and f is not None and f != INSTRUMENT_FX:
                j = _fx_index(ch, f, "")
                if j == i:
                    continue
                if isinstance(f, int) and not isinstance(f, bool) and j > i:
                    c["fx"] = f - 1
            keep_clips.append(c)
        self.automation_clips = keep_clips
        del ch[i]
        try:
            self.set_fx(track, ch)
        except SongError:
            self.automation = old
            self.automation_clips = old_clips
            raise

    # ------------------------------------------------ edits: clips
    def add_clip(self, track: str, bars, sample: str, **kw) -> int:
        """Add a clip; returns its index. Pass notes="..." for a note clip."""
        c = Clip(track, list(bars), sample, **kw)
        self.clips.append(c)
        self._recheck(lambda: self.clips.remove(c))
        return len(self.clips) - 1

    def set_clip(self, index: int, **kw) -> Clip:
        c = self.clips[index]
        old = copy.deepcopy(c)
        for k, v in kw.items():
            if k not in {f.name for f in fields(Clip)}:
                _fail(f"clips[{index}]", f"unknown key {k}")
            setattr(c, k, v)
        self._recheck(lambda: c.__dict__.update(old.__dict__))
        return c

    def remove_clip(self, index: int):
        if not 0 <= index < len(self.clips):
            _fail("clips", f"no clip {index}")
        del self.clips[index]

    # ------------------------------------------------ edits: automation
    def lane_points(self, a: Automation) -> list:
        """A lane's points; an LFO lane's made from the LFO over the song (lfo_points)."""
        return a.points if a.lfo is None else lfo_points(a.lfo, self.info.bars, self.bar_s)

    def set_automation(self, track: str, param: str, points, fx=None, lfo=None) -> Automation:
        """Add or replace one automation lane (an LFO lane when lfo is given; points is then [])."""
        a = Automation(track, param, [list(p) for p in points], fx,
                       None if lfo is None else {k: lfo[k] for k in LFO_KEYS if k in lfo})
        old = list(self.automation)
        self.automation = [o for o in self.automation if not (o.track == track and o.param == param and o.fx == fx)]
        self.automation.append(a)
        self._recheck(lambda: setattr(self, "automation", old))
        return a

    def remove_automation(self, track: str, param: str, fx=None):
        n = len(self.automation)
        self.automation = [o for o in self.automation if not (o.track == track and o.param == param and o.fx == fx)]
        if len(self.automation) == n:
            _fail(f"automation {track} {param}", "no such lane")

    def _recheck(self, undo):
        """Drop the plugin tables nothing uses now, then check the song; a failed check undoes the edit."""
        plugins = dict(self.plugins)
        try:
            self.drop_unused_plugins()
            self.validate()
        except SongError:
            self.plugins = plugins
            undo()
            raise

    # ------------------------------------------------ load, check, save
    @classmethod
    def load(cls, path) -> "Song":
        path = Path(path)
        try:
            d = tomllib.loads(path.read_text(encoding="utf-8"))
        except tomllib.TOMLDecodeError as e:
            raise SongError(f"{path.name}: not valid TOML: {e}") from None
        return cls.from_dict(d, path)

    @classmethod
    def loads(cls, text: str, path=None) -> "Song":
        return cls.from_dict(tomllib.loads(text), path)

    @classmethod
    def from_dict(cls, d: dict, path=None) -> "Song":
        _keys(d, ("song", "tempo", "signature", "marker", "samples", "plugins", "tracks", "clips", "automation", "automation_clips", "patterns"), "file")
        if "song" not in d:
            _fail("file", "needs a [song] table")
        sd = d["song"]
        _keys(sd, ("name", "genre", "bpm", "key", "bars", "sections"), "song")
        for k in ("name", "bars"):
            if k not in sd:
                _fail("song", f"missing {k}")
        secs = []
        for i, s in enumerate(sd.get("sections", [])):
            _keys(s, ("name", "bars"), f"song.sections[{i}]")
            if "name" not in s or "bars" not in s:
                _fail(f"song.sections[{i}]", "needs name and bars")
            secs.append(Section(s["name"], s["bars"]))
        info = SongInfo(sd["name"], sd.get("genre", ""), sd.get("bpm"), sd.get("key", ""), sd["bars"], secs)
        samples = {}
        for name, s in (d.get("samples") or {}).items():
            _keys(s, ("from", "edits", "slices"), f"samples.{name}")
            if "from" not in s:
                _fail(f"samples.{name}", "missing from")
            samples[name] = SampleDef(name, s["from"], list(s.get("edits", [])), _read_slices(s.get("slices", []), f"samples.{name}"))
        plugins = {}
        pl = d.get("plugins")
        if pl is not None and not isinstance(pl, dict):
            _fail("plugins", "must be tables [plugins.<key>]")
        for key, p in (pl or {}).items():
            plugins[key] = _read_plugin(key, p)
        tracks = []
        tkeys = [f.name for f in fields(Track)]
        for i, t in enumerate(d.get("tracks") or []):
            _keys(t, tkeys, f"tracks[{i}]")
            if "name" not in t:
                _fail(f"tracks[{i}]", "missing name")
            tracks.append(Track(**t))
        clips = []
        for i, c in enumerate(d.get("clips") or []):
            pat = "pattern" in c
            allowed = PATTERN_CLIP_KEYS if pat else NOTE_CLIP_KEYS if "notes" in c else AUDIO_CLIP_KEYS
            _keys(c, allowed, f"clips[{i}] ({'pattern' if pat else 'note' if 'notes' in c else 'audio'} clip)")
            for k in ("track", "bars") if pat else ("track", "bars", "sample"):
                if k not in c:
                    _fail(f"clips[{i}]", f"missing {k}")
            clips.append(Clip(**({"sample": ""} | c if pat else c)))
        autos = []
        for i, a in enumerate(d.get("automation") or []):
            _keys(a, ("track", "param", "fx", "points", "lfo"), f"automation[{i}]")
            for k in ("track", "param", "points"):
                if k not in a and not (k == "points" and "lfo" in a):
                    _fail(f"automation[{i}]", f"missing {k}")
            lfo = a.get("lfo")
            if lfo is not None:
                if "points" in a:
                    _fail(f"automation[{i}] ({a['track']} {a['param']})", "an LFO lane has no points")
                if isinstance(lfo, dict):
                    lfo = {k: lfo[k] for k in LFO_KEYS if k in lfo} | {k: v for k, v in lfo.items() if k not in LFO_KEYS}
            autos.append(Automation(a["track"], a["param"], a.get("points", []), a.get("fx"), lfo))
        s = cls(info, samples, tracks, clips, autos, path, plugins)
        s.patterns = [dict(p) for p in d.get("patterns") or []]
        s.automation_clips = [dict(c) for c in d.get("automation_clips") or []]
        for k, need in (("tempo", ("bar", "bpm")), ("signature", ("bar", "num", "den"))):
            rows = d.get(k) or []
            if not isinstance(rows, list) or not all(isinstance(r, dict) for r in rows):
                _fail(k, f"must be [[{k}]] tables")
            for i, r in enumerate(rows):
                _keys(r, need + (("ramp",) if k == "tempo" else ()), f"{k}[{i}]")
                if any(n not in r for n in need):
                    _fail(f"{k}[{i}]", f"needs {', '.join(need[:-1])} and {need[-1]}")
                for n in need:
                    _num(r[n], f"{k}[{i}] {n}", integer=n != "bpm")
                if "ramp" in r and not isinstance(r["ramp"], bool):
                    _fail(f"{k}[{i}] ramp", f"must be true or false, not {r['ramp']!r}")
            (s.tempos if k == "tempo" else s.signatures).extend(dict(r) for r in rows)
        rows = d.get("marker") or []
        if not isinstance(rows, list) or not all(isinstance(r, dict) for r in rows):
            _fail("marker", "must be [[marker]] tables")
        for i, r in enumerate(rows):
            _keys(r, ("bar", "name"), f"marker[{i}]")
            if "bar" not in r or "name" not in r:
                _fail(f"marker[{i}]", "needs bar and name")
            _num(r["bar"], f"marker[{i}] bar", integer=True)
            if not isinstance(r["name"], str):
                _fail(f"marker[{i}] name", f"must be text, got {r['name']!r}")
        s.markers.extend(dict(r) for r in rows)
        s.validate()
        return s

    def bar_beats(self, bar: int) -> float:
        """Quarter-note beats in bar `bar` (1-based); 4 until the first [[signature]]."""
        num, den = 4, 4
        for s in self.signatures:
            if s["bar"] <= bar:
                num, den = s["num"], s["den"]
        return num * 4 / den

    def span_beats(self, first: int, last: int) -> float:
        """Quarter-note beats in bars first .. last."""
        total, bar = 0.0, first
        marks = [s for s in self.signatures if first < s["bar"] <= last]
        for s in marks + [{"bar": last + 1}]:
            total += (s["bar"] - bar) * self.bar_beats(bar)
            bar = s["bar"]
        return total

    def _check_tempo_marks(self):
        """Check [[tempo]] and [[signature]] (the Rust model's Song::check_tempo_marks)."""
        bars = self.info.bars
        if self.tempos and not self.info.bpm:
            _fail("tempo", "tempo changes need the song BPM; set it first: song bpm=140")
        last = 1
        for t in self.tempos:
            w = f"tempo at bar {t['bar']}"
            if t["bar"] == 1:
                _fail(w, "bar 1 plays at the song BPM; set it with song bpm=")
            if not 1 <= t["bar"] <= bars:
                _fail(w, f"bar {t['bar']} is outside the song's bars 1 .. {bars}")
            if t["bar"] <= last:
                _fail(w, "tempo changes go in bar order, one per bar")
            last = t["bar"]
            _num(t["bpm"], f"{w} bpm", 40, 300)
        last = 0
        for s in self.signatures:
            w = f"signature at bar {s['bar']}"
            if not 1 <= s["bar"] <= bars:
                _fail(w, f"bar {s['bar']} is outside the song's bars 1 .. {bars}")
            if s["bar"] <= last:
                _fail(w, "time signatures go in bar order, one per bar")
            last = s["bar"]
            if not 1 <= s["num"] <= 64 or s["den"] not in (1, 2, 4, 8, 16, 32):
                _fail(w, f"{s['num']}/{s['den']} is not a time signature; use 1 .. 64 beats over 1, 2, 4, 8, 16 or 32")
        last = 0
        for m in self.markers:
            w = f"marker at bar {m['bar']}"
            if m["bar"] < 1:
                _fail(w, f"bar {m['bar']} is before bar 1")
            if m["bar"] <= last:
                _fail(w, "markers go in bar order, one per bar")
            last = m["bar"]
            _str(m["name"], f"{w} name")

    def validate(self):
        """Check every value and every cross-reference. Raises SongError with the place and the fix."""
        from . import edit, fx
        i = self.info
        _str(i.name, "song.name", name=True)
        if i.genre != "":
            _str(i.genre, "song.genre", name=True)
        if i.bpm is not None:
            _num(i.bpm, "song.bpm", 40, 300)
        _num(i.bars, "song.bars", 1, 2000, integer=True)
        if not isinstance(i.key, str):
            _fail("song.key", f"must be a key like 'F minor', got {i.key!r}")
        if i.key:
            key_root_mode(i.key)
        elif any(c.is_note for c in self.clips):
            _fail("song.key", "note clips need the song key; set it first: song key=\"F minor\"")
        seen = set()
        for s in i.sections:
            _str(s.name, "section name", name=True)
            if s.name in seen:
                _fail(f"section {s.name}", "appears twice")
            seen.add(s.name)
            _bars(s.bars, f"section {s.name}", i.bars)
        self._check_tempo_marks()
        for name, sd in self.samples.items():
            _str(name, f"samples.{name}", name=True)
            _check_sample(sd, f"samples.{name}")
        names = set()
        for t in self.tracks:
            w = f"track {t.name}"
            _str(t.name, w, name=True)
            if t.name in names:
                _fail(w, "appears twice")
            names.add(t.name)
            if t.kind not in KINDS:
                _fail(w, f"kind '{t.kind}': use one of {', '.join(KINDS)}")
            _num(t.volume_db, f"{w} volume_db", -120, 12)
            _num(t.pan, f"{w} pan", -1, 1)
            _bool(t.mute, f"{w} mute")
            _bool(t.polarity, f"{w} polarity")
            _num(t.stereo_sep, f"{w} stereo_sep", -100, 100)
            if not isinstance(t.output_of, dict):
                _fail(f"{w} output_of", "must be a table { plugin = <key>, bus = <n> }")
            if not isinstance(t.color, str) or (t.color and not COLOR_RE.fullmatch(t.color)):
                _fail(f"{w} color", f"{t.color!r}: use #rrggbb")
            if not isinstance(t.fx, list):
                _fail(w, "fx must be a list of effect strings")
            for j, spec in enumerate(t.fx):
                try:
                    eff = fx.parse(spec)
                except fx.FxError as e:
                    _fail(f"{w} fx[{j + 1}]", str(e))
                if eff.plugin is not None and eff.plugin not in self.plugins:
                    _fail(f"{w} fx[{j + 1}]", f"plugin {eff.plugin}: no [plugins.{eff.plugin}] table")
            if t.frozen:
                if not isinstance(t.frozen, str):
                    _fail(f"{w} frozen", f"must be the name of a song sample, got {t.frozen!r}")
                if t.kind != "track":
                    _fail(w, f"a {t.kind} track can't be frozen; only plain tracks can")
                if t.frozen not in self.samples:
                    _fail(f"{w} frozen", f"unknown sample '{t.frozen}'")
            if not isinstance(t.instrument, str):
                _fail(f"{w} instrument", f"must be the key of a [plugins] table, got {t.instrument!r}")
            if t.instrument:
                if t.kind != "track":
                    _fail(w, f"a {t.kind} track has no instrument; note clips go on plain tracks")
                if t.instrument not in self.plugins:
                    _fail(f"{w} instrument", f"'{t.instrument}': no [plugins.{t.instrument}] table")
            if not isinstance(t.layer, list):
                _fail(f"{w} layer", "must be a list of tables [{ track = <name> }, ...]")
            for j, l in enumerate(t.layer):
                if not isinstance(l, dict):
                    _fail(f"{w} layer[{j + 1}]", "must be a table { track = <name> }")
                _keys(l, ("track", "db", "low", "high", "vel_low", "vel_high"), f"{w} layer[{j + 1}]")
                if l.get("track") not in {x.name for x in self.tracks}:
                    _fail(f"{w} layer[{j + 1}]", f"no track '{l.get('track')}'")
            if t.layer and t.kind != "track":
                _fail(w, f"a {t.kind} track can't be a layer; only plain tracks can")
            if not isinstance(t.arp, dict):
                _fail(f"{w} arp", "must be a table { mode = \"up\", rate = \"1/16\" }")
            _keys(t.arp, ("mode", "rate", "gate", "octaves", "seed"), f"{w} arp")
            if t.arp and (t.kind != "track" or not t.instrument):
                _fail(w, "the arpeggiator is for instrument tracks (track set <name> instrument=synth)")
        for p in self.plugins.values():
            _check_plugin(p)
        used = {}
        for key, _, _ in self.plugin_uses():
            used[key] = used.get(key, 0) + 1
        for key in self.plugins:
            n = used.get(key, 0)
            if n == 0:
                _fail(f"plugins.{key}", f"no track uses it; remove the table or add plugin {key} to a chain")
            if n > 1:
                _fail(f"plugins.{key}", "is used in more than one place; each plugin is one instance, "
                                         "in one chain or as one instrument")
        kinds ={t.name: t.kind for t in self.tracks}
        for t in self.tracks:
            w = f"track {t.name}"
            if t.group:
                if kinds.get(t.group) != "group":
                    _fail(w, f"group '{t.group}' is not a group track")
                if t.kind == "return":
                    _fail(w, "a return track feeds the master, not a group")
            if not isinstance(t.sends, dict):
                _fail(w, "sends must be a table { <track> = <dB> }")
            for r, db in t.sends.items():
                if r not in kinds:
                    _fail(w, f"send to '{r}': no such track")
                if isinstance(db, dict):             # { db = -12.0, pre = true }: a pre-fader send (Rust only)
                    _keys(db, ("db", "pre"), f"{w} sends.{r}")
                    if "db" not in db:
                        _fail(f"{w} sends.{r}", "missing db")
                    if "pre" in db:
                        _bool(db["pre"], f"{w} sends.{r} pre")
                    db = db["db"]
                _num(db, f"{w} sends.{r}", -120, 6)
            if t.sidechain:
                _keys(t.sidechain, ("from", "depth_db", "attack_ms", "release_ms"), f"{w} sidechain")
                src = t.sidechain.get("from")
                if src not in kinds:
                    _fail(w, f"sidechain from '{src}': no such track")
                if src == t.name:
                    _fail(w, "can't sidechain from itself")
                sc = {**SIDECHAIN_DEFAULTS, **t.sidechain}
                _num(sc["depth_db"], f"{w} sidechain depth_db", 0, 48)
                _num(sc["attack_ms"], f"{w} sidechain attack_ms", 0.1, 100)
                _num(sc["release_ms"], f"{w} sidechain release_ms", 5, 2000)
        # group loops
        for t in self.tracks:
            g, hops = t.group, 0
            while g:
                hops += 1
                if hops > len(self.tracks):
                    _fail(f"track {t.name}", "groups feed each other in a loop")
                g = self.track(g).group
        for k, c in enumerate(self.clips):
            w = f"clips[{k}]"
            if kinds.get(c.track) is None:
                _fail(w, f"no track '{c.track}'")
            if kinds[c.track] != "track":
                _fail(w, f"'{c.track}' is a {kinds[c.track]} track; clips go on plain tracks")
            _bars(c.bars, w, i.bars)
            if c.is_pattern:
                if not any(p.get("name") == c.pattern for p in self.patterns):
                    _fail(w, f"no pattern '{c.pattern}'")
                continue
            if c.is_note and any(t.name == c.track and (t.instrument or t.layer) for t in self.tracks):
                if c.sample:
                    layered = any(t.name == c.track and not t.instrument for t in self.tracks)
                    _fail(w, f"{c.track} plays {'its layer' if layered else 'its plugin instrument'}; its note clips have no sample (sample = \"\")")
            elif c.sample == "" and c.is_note:
                _fail(w, f"a note clip needs a sample, or a plugin instrument on {c.track} "
                         f"(track set {c.track} instrument=plugin:\"<name>\")")
            else:
                self.sample(c.sample)
            if "." in c.sample and not c.sample.split(".", 1)[1].isdigit():
                _fail(w, f"sample '{c.sample}': a slice is <sample>.<number>")
            _num(c.beat, f"{w} beat", 1, round(self.bar_beats(c.bars[0]) + 1 - 1e-6, 6))
            if c.beats is not None:
                span = self.span_beats(c.bars[0], c.bars[1])
                _num(c.beats, f"{w} beats", 1 / 64, int(span) if span == int(span) else span)
            _num(c.gain_db, f"{w} gain_db", -60, 12)
            _bool(c.mute, f"{w} mute")
            if not isinstance(c.take_group, str):
                _fail(f"{w} take_group", f"must be a string, got {c.take_group!r}")
            _num(c.take, f"{w} take", integer=True)
            if (c.take_group == "") != (c.take == 0) or c.take < 0:
                _fail(f"{w} take", "take_group and take (1 or more) go together")
            if c.is_note:
                from framework import plan
                try:
                    if not self.signatures:
                        plan.parse_note_text(c.notes)
                    else:
                        # each bar of the text spans the song bar it lands on, in every pass
                        off = 0
                        while c.bars[0] + off <= c.bars[1]:
                            _, nb = plan.parse_note_text(c.notes, bar_beats=lambda k, b=c.bars[0] + off: self.bar_beats(b + k))
                            off += nb
                except plan.PlanError as e:
                    _fail(w, f"notes: {e}")
                _num(c.octave, f"{w} octave", -1, 8, integer=True)
                _num(c.glide_ms, f"{w} glide_ms", 0, 2000)
                _num(c.velocity, f"{w} velocity", 1, 127, integer=True)
                _num(c.release_ms, f"{w} release_ms", 1, 5000)
                _num(c.bend_range, f"{w} bend_range", 1, 48, integer=True)
                if not isinstance(c.bend, list):
                    _fail(w, "bend must be a list of [beat, semitones]")
                last = 0.0
                for p in c.bend:
                    if not isinstance(p, list) or len(p) not in (2, 3):
                        _fail(w, f"bend point {p!r}: use [beat, semitones]")
                    _num(p[0], f"{w} bend beat", 0, None)
                    _num(p[1], f"{w} bend semitones", -c.bend_range, c.bend_range)
                    if len(p) == 3 and p[2] != "hold":
                        _num(p[2], f"{w} bend curve", -1, 1)
                    if p[0] < last:
                        _fail(w, "bend points must be in beat order")
                    last = p[0]
                _bool(c.bend_loop, f"{w} bend_loop")
                if not isinstance(c.controllers, list):
                    _fail(w, "controllers must be a list of { lane, points }")
                seen_lanes = set()
                for li, l in enumerate(c.controllers):
                    wl = f"{w} controllers"
                    if not isinstance(l, dict) or set(l) - {"lane", "points"} or "lane" not in l:
                        _fail(wl, 'each entry is { lane = "cc1", points = [[beat, value], ...] }')
                    name = l["lane"]
                    wli = f"{wl}[{li}] ({name})"
                    if not isinstance(name, str) or not CTL_LANE_RE.fullmatch(name):
                        _fail(wli, "lane must be cc0-cc127, pressure, or pressure:<key>, expression:<key>, brightness:<key>, vibrato:<key>")
                    tail = name.split(":")[1] if ":" in name else name[2:] if name.startswith("cc") else None
                    if tail is not None and int(tail) > 127:
                        _fail(wli, "lane must be cc0-cc127, pressure, or pressure:<key>, expression:<key>, brightness:<key>, vibrato:<key>")
                    if name in seen_lanes:
                        _fail(wli, "a clip has one lane of each kind")
                    seen_lanes.add(name)
                    pts = l.get("points")
                    if not isinstance(pts, list) or not pts:
                        _fail(wli, "a lane needs a point")
                    last = 0.0
                    for p in pts:
                        if not isinstance(p, list) or len(p) not in (2, 3):
                            _fail(wli, f"point {p!r}: use [beat, value]")
                        _num(p[0], f"{wli} beat", 0, None)
                        _num(p[1], f"{wli} value", 0, 127)
                        if len(p) == 3 and p[2] != "hold":
                            _num(p[2], f"{wli} curve", -1, 1)
                        if p[0] < last:
                            _fail(wli, "points must be in beat order")
                        last = p[0]
            else:
                _num(c.start, f"{w} start", 0, 36000)
                _bool(c.loop, f"{w} loop")
                _bool(c.reverse, f"{w} reverse")
                _num(c.fade_in_ms, f"{w} fade_in_ms", 0, 60000)
                _num(c.fade_out_ms, f"{w} fade_out_ms", 0, 60000)
                _num(c.stretch, f"{w} stretch", 0.25, 4)
                _num(c.pan, f"{w} pan", -1, 1)
                _num(c.pitch, f"{w} pitch", -24, 24)
                _num(c.transpose, f"{w} transpose", -24, 24)
                if c.filter_hz != 0.0:
                    _num(c.filter_hz, f"{w} filter_hz", 20, 20000)
                _num(c.filter_q, f"{w} filter_q", 0.5, 12)
                if c.filter_hz == 0.0 and c.filter_q != 0.7:
                    _fail(w, "filter_q needs a filter_hz")
                _bool(c.warp, f"{w} warp")
                if c.warp_bpm != 0.0 or c.warp:
                    _num(c.warp_bpm, f"{w} warp_bpm", 20, 999)
                if c.warp and (c.stretch != 1.0 or c.pitch != 0.0):
                    _fail(w, "a warped clip can't also have stretch or pitch: use warp_bpm, markers and transpose")
                if not isinstance(c.warp_markers, list):
                    _fail(w, "warp_markers must be a list of [sample seconds, beat]")
                ls, lb = 0.0, 0.0
                for p in c.warp_markers:
                    if not isinstance(p, list) or len(p) != 2:
                        _fail(w, f"warp marker {p!r}: use [sample seconds, beat]")
                    _num(p[0], f"{w} warp marker seconds", 0, 36000)
                    _num(p[1], f"{w} warp marker beat", 0, 100000)
                    if p[0] <= ls or p[1] <= lb:
                        _fail(w, "warp markers must rise in both sample seconds and beats")
                    if c.warp_bpm != 0.0 and not 1 / 16 <= (p[0] - ls) / (p[1] - lb) * c.warp_bpm / 60 <= 16:
                        _fail(w, "a warp marker stretches the sample more than 16 times from its tempo")
                    ls, lb = p[0], p[1]
                if c.fade_curve not in ("linear", "equal_power"):
                    _fail(f"{w} fade_curve", f"{c.fade_curve!r} is not one of linear, equal_power")
                if not isinstance(c.name, str) or len(c.name) > 64 or any(ord(ch) < 32 or 127 <= ord(ch) < 160 for ch in c.name):
                    _fail(f"{w} name", "use one line of up to 64 characters")
                if not isinstance(c.color, str) or (c.color and not COLOR_RE.fullmatch(c.color)):
                    _fail(f"{w} color", f"{c.color!r}: use #rrggbb")
        for k, a in enumerate(self.automation):
            w = f"automation[{k}] ({a.track} {a.param})"
            if a.track not in kinds:
                _fail(w, f"no track '{a.track}'")
            vals = None if a.lfo is None else _check_lfo(a.lfo, f"{w} lfo")
            if not isinstance(a.points, list) or (not a.points and a.lfo is None):
                _fail(w, "points must be a list of [bar, value]")
            if vals is None:
                vals = [p[1] for p in a.points if isinstance(p, list) and len(p) > 1]
            last = -1.0
            for p in a.points:
                if not (isinstance(p, list) and len(p) in (2, 3)):
                    _fail(w, f"point {p!r}: use [bar, value]")
                _num(p[0], f"{w} bar", 1, i.bars + 1)
                _num(p[1], f"{w} value")
                if len(p) == 3 and p[2] != "hold":
                    _num(p[2], f"{w} curve", -1, 1)
                if p[0] < last:
                    _fail(w, "points must be in bar order")
                last = p[0]
            if a.fx is None:
                if a.param not in TRACK_PARAMS:
                    _fail(w, f"track param '{a.param}': use {', '.join(TRACK_PARAMS)}, or set fx")
                lo, hi = {"volume_db": (-120, 12), "polarity": (0, 1), "stereo_sep": (-100, 100)}.get(a.param, (-1, 1))
                for v in vals:
                    _num(v, f"{w} value", lo, hi)
            else:
                def id_param():
                    if not (isinstance(a.param, str) and a.param.isascii() and a.param.isdigit() and int(a.param) <= 0xFFFFFFFF):
                        _fail(w, f"a plugin lane's param is the plugin's parameter id, got '{a.param}'")
                if a.fx == INSTRUMENT_FX:
                    if not self.track(a.track).instrument:
                        _fail(w, f"fx 'instrument': {a.track} has no plugin instrument")
                    id_param()
                    continue
                chain = self.track(a.track).fx
                j = _fx_index(chain, a.fx, w)
                eff = fx.parse(chain[j])
                if eff.plugin is not None:
                    id_param()
                    continue
                try:
                    eff.check_auto(a.param, vals)
                except fx.FxError as e:
                    _fail(w, str(e))
        return self

    # ------------------------------------------------ writing
    def to_dict(self) -> dict:
        i = self.info
        d = {"song": {"name": i.name, "genre": i.genre, "bpm": i.bpm, "key": i.key, "bars": i.bars,
                      "sections": [{"name": s.name, "bars": s.bars} for s in i.sections]}}
        d["samples"] = {n: {"from": s.from_, "edits": list(s.edits), **({"slices": [dict(x) for x in s.slices]} if s.slices else {})}
                        for n, s in self.samples.items()}
        d["tracks"] = [_nondefault(t, Track) for t in self.tracks]
        d["clips"] = [_nondefault(c, Clip, PATTERN_CLIP_KEYS if c.is_pattern else NOTE_CLIP_KEYS if c.is_note else AUDIO_CLIP_KEYS) for c in self.clips]
        d["automation"] = [{k: v for k, v in (("track", a.track), ("param", a.param), ("fx", a.fx),
                                              ("points", a.points if a.lfo is None else None), ("lfo", a.lfo))
                            if v is not None} for a in self.automation]
        return d

    def dumps(self) -> str:
        d = self.to_dict()
        out = ["[song]"]
        for k in ("name", "genre", "bpm", "key", "bars"):
            if d["song"][k] not in (None, ""):          # genre, bpm and key stay out until set
                out.append(f"{k} = {_val(d['song'][k])}")
        if d["song"]["sections"]:
            out.append("sections = [")
            out += [f"  {_val(s)}," for s in d["song"]["sections"]]
            out.append("]")
        for t in self.tempos:                    # as the Rust model writes them
            out += ["", "[[tempo]]", f"bar = {_val(t['bar'])}", f"bpm = {_val(t['bpm'])}"]
            if t.get("ramp"):
                out.append("ramp = true")
        for s in self.signatures:
            out += ["", "[[signature]]"] + [f"{k} = {_val(s[k])}" for k in ("bar", "num", "den")]
        for m in self.markers:
            out += ["", "[[marker]]", f"bar = {_val(m['bar'])}", f"name = {_val(m['name'])}"]
        for n, s in d["samples"].items():
            out += ["", f"[samples.{n}]", f"from = {_val(s['from'])}"]
            out.append(_list_lines("edits", s["edits"]))
            if s.get("slices"):
                out += ["slices = ["] + [f"  {_val(x)}," for x in s["slices"]] + ["]"]
        for k, p in self.plugins.items():
            out += ["", f"[plugins.{k}]", f"name = {_val(p.name)}", f"id = {_val(p.id)}", f"format = {_val(p.format)}"]
            out += [f"{n} = {_val(v)}" for n, v in (("vendor", p.vendor), ("version", p.version), ("state", p.state),
                                                   ("preset", p.preset)) if v]
            if p.samples:
                out.append(f"samples = {_val(list(p.samples))}")
            if p.key_from:
                out.append(f"key_from = {_val(p.key_from)}")
            if p.multi_out:
                out.append("multi_out = true")
            if p.params:
                out.append("params = [")
                out += [f"  {_val({'id': q.id, 'name': q.name, 'value': float(q.value)})}," for q in p.params]
                out.append("]")
        for t in d["tracks"]:
            out += ["", "[[tracks]]"]
            for k, v in t.items():
                out.append(_list_lines(k, v) if k == "fx" else f"{k} = {_val(v)}")
        for c in d["clips"]:
            out += ["", "[[clips]]"]
            out += [f"{k} = {_val(v)}" for k, v in c.items()]
        for a in d["automation"]:
            out += ["", "[[automation]]"]
            out += [f"{k} = {_val(v)}" for k, v in a.items()]
        for c in self.automation_clips:          # as the Rust model writes them
            out += ["", "[[automation_clips]]"]
            out += [f"{k} = {_val(c[k])}" for k in ("track", "param", "fx", "start", "len", "offset", "points") if k in c]
        for p in self.patterns:                  # as the Rust model writes them
            out += ["", "[[patterns]]"]
            for k in ("name", "bars", "step", "swing", "sig", "placed"):
                if k in p:
                    out.append(f"{k} = {_val(p[k])}")
            if p.get("rows"):
                out.append("rows = [")
                out += [f"  {_val(r)}," for r in p["rows"]]
                out.append("]")
            if p.get("notes"):
                out.append("notes = [")
                out += [f"  {_val(r)}," for r in p["notes"]]
                out.append("]")
        return "\n".join(out) + "\n"

    def save(self, path=None):
        path = Path(path or self.path)
        self.validate()
        text = self.dumps()
        Song.loads(text)                     # what we write must read back
        tmp = path.with_suffix(".tmp")
        tmp.write_text(text, encoding="utf-8", newline="\n")
        tmp.replace(path)
        self.path = path
        return path


# ---------------------------------------------------------------- helpers
def key_root_mode(text: str):
    """'D# minor' -> ('D#', 'minor'), checked with framework/plan.py's key reader."""
    from framework import plan
    try:
        return plan.parse_key(text)
    except plan.PlanError as e:
        raise SongError(f"song.key: {e}") from None


def _read_plugin(key, p) -> PluginInst:
    """A [plugins.<key>] table -> PluginInst (the types are checked here, the values in _check_plugin)."""
    w = f"plugins.{key}"
    _keys(p, PLUGIN_KEYS, w)

    def text(k, need):
        if k not in p:
            if need:
                _fail(w, f"missing {k}")
            return ""
        if not isinstance(p[k], str):
            _fail(f"{w} {k}", f"must be text, got {p[k]!r}")
        return p[k]

    params = []
    if "params" in p:
        if not isinstance(p["params"], list):
            _fail(w, "params must be a list of { id, name, value }")
        for q in p["params"]:
            _keys(q, ("id", "name", "value"), f"{w} params")
            pid = q.get("id")
            if isinstance(pid, bool) or not isinstance(pid, int) or not 0 <= pid <= 0xFFFFFFFF:
                shown = repr(pid) if "id" in q else "missing"
                _fail(f"{w} params", f"id {shown}: a parameter id is a whole number 0..4294967295")
            name = q.get("name", "")
            if not isinstance(name, str):
                _fail(f"{w} params", f"id {pid}: name must be text, got {name!r}")
            if "value" not in q:
                _fail(f"{w} params", f"id {pid}: missing value")
            v = q["value"]
            if isinstance(v, bool) or not isinstance(v, (int, float)):
                _fail(f"{w} params id {pid}", f"must be a number, got {v!r}")
            params.append(PluginParam(pid, name, float(v)))
    samples = p.get("samples", [])
    if not isinstance(samples, list) or not all(isinstance(x, str) for x in samples):
        _fail(f"{w} samples", f"must be a list of sample names, got {samples!r}")
    multi_out = p.get("multi_out", False)
    _bool(multi_out, f"{w} multi_out")
    return PluginInst(key, text("name", True), text("id", True), text("format", True), text("vendor", False),
                      text("version", False), text("state", False), params, text("preset", False), list(samples),
                      text("key_from", False), multi_out)


def _check_plugin(p: PluginInst):
    from . import fx
    w = f"plugins.{p.key}"
    if not fx.plugin_key_ok(p.key):
        _fail(w, "a plugin key is letters, digits, '_' and '-'")
    _str(p.name, f"{w} name")
    if p.format not in PLUGIN_FORMATS:
        _fail(f"{w} format", f"'{p.format}': use one of {', '.join(PLUGIN_FORMATS)}")
    if not p.id.startswith(p.format + ":") or len(p.id) <= len(p.format) + 1:
        _fail(f"{w} id", f"'{p.id}': a {p.format} plugin id is {p.format}:<id>")
    if p.state and not state_name_ok(p.state):
        _fail(f"{w} state", f"'{p.state}': a state file name in the song's .plugins folder, like {p.key}.0123abcd.state")
    if p.format == "builtin":
        # the Rust model checks presets, samples and values against the instruments themselves
        if p.id not in BUILTIN_IDS:
            _fail(f"{w} id", f"'{p.id}': a built-in instrument is {', '.join(BUILTIN_IDS)}")
    elif p.preset or p.samples:
        _fail(w, "preset and samples are for built-in instruments; a hosted plugin keeps them in its state")
    seen = set()
    for q in p.params:
        if q.id in seen:
            _fail(f"{w} params", f"id {q.id} appears twice")
        seen.add(q.id)
        if not math.isfinite(q.value):
            _fail(f"{w} params", f"id {q.id}: value {q.value!r} is not a number")


MAX_SLICES = 128
SLICE_PITCH = (-24, 24)
SLICE_GAIN = (-60, 12)


def _read_slices(v, where) -> list:
    """A sample's `slices` list: checked, all-default entries dropped, sorted by slice. Values keep
    their int or float form, so the file reads and writes back as it was."""
    if not isinstance(v, list):
        _fail(where, "slices must be a list of tables")
    out = []
    for j, e in enumerate(v):
        w = f"{where} slices[{j + 1}]"
        if not isinstance(e, dict):
            _fail(w, "must be a table")
        _keys(e, ("slice", "pitch", "gain_db", "reverse"), w)
        if "slice" not in e:
            _fail(w, "missing slice")
        x = {"slice": _num(e["slice"], f"{w} slice", integer=True)}
        for k, (lo, hi) in (("pitch", SLICE_PITCH), ("gain_db", SLICE_GAIN)):
            if k in e:
                _num(e[k], f"{w} {k}", lo, hi)
                if e[k] != 0:
                    x[k] = e[k]
        if "reverse" in e:
            if _bool(e["reverse"], f"{w} reverse"):
                x["reverse"] = True
        if len(x) > 1:
            out.append(x)
    out.sort(key=lambda x: x["slice"])
    _check_slices(out, where)
    return out


def _check_slices(slices, where):
    last = -1
    for x in slices:
        w = f"{where} slices[{x['slice']}]"
        if not 0 <= x["slice"] < MAX_SLICES:
            _fail(w, f"slice {x['slice']} is outside 0 .. {MAX_SLICES - 1}")
        if x["slice"] <= last:
            _fail(where, f"slice {x['slice']} appears twice or out of order")
        last = x["slice"]
        if len(x) == 1:
            _fail(w, "all default: leave the entry out")


def _check_sample(sd: SampleDef, where):
    from . import edit
    _str(sd.from_, f"{where} from")
    if not isinstance(sd.edits, list):
        _fail(where, "edits must be a list of strings")
    for j, e in enumerate(sd.edits):
        try:
            edit.parse_edit(e)
        except edit.EditError as err:
            _fail(f"{where} edits[{j + 1}]", str(err))
    _check_slices(sd.slices, where)


def _fx_index(chain, which, where) -> int:
    if isinstance(which, int) and not isinstance(which, bool):
        if not 1 <= which <= len(chain):
            _fail(where, f"fx {which}: the chain has {len(chain)} effects")
        return which - 1
    hits = [k for k, s in enumerate(chain) if s.split()[0] == which]
    if len(hits) != 1:
        _fail(where, f"fx '{which}': {'not in the chain' if not hits else 'appears more than once; use its number'}")
    return hits[0]


def _nondefault(obj, cls, order=None) -> dict:
    out = {}
    defaults = {f.name: (f.default if f.default_factory is _MISSING else f.default_factory()) for f in fields(cls)}
    names = order or [f.name for f in fields(cls)]
    always = ("track", "bars", "sample") if cls is Clip else ("track", "bars", "sample", "name")
    for k in names:
        v = getattr(obj, k)
        if k in defaults and defaults[k] is not _MISSING and v == defaults[k] and k not in always:
            continue
        if v is None:
            continue
        out[k] = v
    return out


from dataclasses import MISSING as _MISSING  # noqa: E402


def _val(v) -> str:
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, float):
        if v == int(v) and abs(v) < 1e15:
            return f"{v:.1f}"
        return repr(round(v, 6))
    if isinstance(v, str):
        return json.dumps(v, ensure_ascii=False)
    if isinstance(v, list):
        return "[" + ", ".join(_val(x) for x in v) + "]"
    if isinstance(v, dict):
        return "{ " + ", ".join(f"{_key(k)} = {_val(x)}" for k, x in v.items()) + " }" if v else "{}"
    raise TypeError(f"can't write {v!r}")


def _key(k: str) -> str:
    return k if NAME_RE.fullmatch(k) else json.dumps(k)


def _list_lines(k, items) -> str:
    """A list of strings, one per line (so adding an edit or an effect is a one-line diff)."""
    if not items:
        return f"{k} = []"
    return f"{k} = [\n" + "".join(f"  {_val(x)},\n" for x in items) + "]"
