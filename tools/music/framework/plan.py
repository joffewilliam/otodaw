"""Load and validate a song plan (docs/framework.md, "Plan format"), and parse note text.

Unknown keys are errors, so typos don't pass silently. Anything left out or set to "roll" is filled
by roll.py from the genre file.

Note text: one bar per `|`. Each bar is split on whitespace into tokens; the token count must divide
the bar evenly on the genre grid (1, 2, 3, 4, 6, 8, 12, 16, 24 or 48 tokens), so "1 . b3 ." is four
quarter-note steps and sixteen tokens are sixteenth notes. A token is a scale degree with optional
`b`/`#` in front and octave marks after (`1'` one octave up, `5,` one octave down, `b3''`), `.`
continues the previous note (or the previous rest), `-` is a rest. A plain degree is the song's own
scale degree (3 in F minor is Ab); a degree written with b or # is measured from the major scale
(b3 is the minor third, b2, b5, #4), so "1 . b3 ." means the same in every mode. Roman numerals
follow the same rule (VI in F minor is Db, bVII is always ten semitones up).

Plan keys beyond docs/framework.md: `swing` (number or "roll") and, per section, `name` (intro,
build, false_drop, drop, break, outro), `drums` and `bass` (a pattern name from the genre file).
"""
from __future__ import annotations

import re
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from compose import Note, Scale, SCALES, NOTE_NAMES  # noqa: E402

PLAN_KEYS = {"genre", "blend", "mood", "seconds", "tempo", "key", "swing", "break_rules", "avoid",
             "sections", "hook", "sounds", "parts"}
BLEND_KEYS = {"with", "amount"}
SECTION_KEYS = {"bars", "energy", "parts", "name", "drums", "bass"}
SECTION_NAMES = {"intro", "build", "false_drop", "drop", "break", "outro"}
HOOK_KEYS = {"part", "register", "notes", "chords"}
PART_KEYS = {"notes", "register"}
REGISTERS = ("low", "mid", "high")
TOKENS_PER_BAR = (1, 2, 3, 4, 6, 8, 12, 16, 24, 48)
# steps a bar of note text can have (patterns keep TOKENS_PER_BAR); each divides 192
NOTE_STEPS = (1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 192)


class PlanError(ValueError):
    pass


# ---------------------------------------------------------------- note text
@dataclass
class NoteEvent:
    """One parsed note: start and length in beats from the start of the text, scale degree (1-based),
    semitone alteration from b/# and octave shift from ' and ,."""
    start: float
    dur: float
    degree: int
    alter: int = 0
    octave: int = 0
    explicit: bool = False      # written with b, # or n: measured from the major scale (b3 = minor third)
    vel: int = 127              # v<1-127>
    pan: int = 0                # p<-100..100>: -100 left, 100 right
    fine: int = 0               # c<-100..100>: fine pitch in cents
    rel: int = 0                # r<1-127>: release velocity (note off velocity); 0 is the default, no mark
    mute: bool = False          # m: kept in the text, not played
    slide: bool = False         # ~: slides into this note from the one before it in its voice
    voice: int = 0              # 0-based; voices are separated by ';'

    def pitch(self, scale: Scale, base_octave: int) -> int:
        return degree_pitch(scale, self.degree, self.alter, self.explicit, base_octave + self.octave)


MAJOR_STEPS = [0, 2, 4, 5, 7, 9, 11]


def degree_pitch(scale: Scale, degree: int, alter: int, explicit: bool, octave: int) -> int:
    """Scale degree -> MIDI. A plain degree is the song's own scale degree (3 in F minor = Ab); a degree
    written with b or # is measured from the major scale (b3 = minor third, b2, b5, #4), so the note
    text means the same in every mode."""
    if not explicit:
        return scale.degree(degree, octave)
    o, k = divmod(degree - 1, 7)
    return 12 * (octave + 1 + o) + scale.root + MAJOR_STEPS[k] + alter


_TOKEN = re.compile(r"([b#]*)(\d+)(['’,]*)")
_NOTE_TOKEN = re.compile(r"(~?)(n|[b#]*)(\d+)(['’,]*)(?:v(\d+))?(?:p([+-]?\d+))?(?:c([+-]?\d+))?(?:r(\d+))?(m?)")


def parse_token(tok: str):
    """'b3' -> (3, -1, 0); "1'" -> (1, 0, 1); '5,' -> (5, 0, -1). Raises PlanError on anything else.
    An accidental marks the degree as measured from the major scale (NoteEvent.explicit)."""
    m = _TOKEN.fullmatch(tok)
    if not m:
        raise PlanError(f"bad note token '{tok}': use a scale degree like 1, b3, #4, 5' or 1, or '.' or '-'")
    deg = int(m.group(2))
    if deg < 1:
        raise PlanError(f"bad note token '{tok}': scale degrees start at 1")
    alter = m.group(1).count("#") - m.group(1).count("b")
    octave = sum(1 if c in "'’" else -1 for c in m.group(3))
    return deg, alter, octave


def parse_note_token(tok: str):
    """A note token with its marks -> (degree, alter, octave, explicit, vel, mute, slide, pan, fine, rel).
    "~b3'v90p-40c15m" slides in, flat 3rd an octave up, velocity 90, pan 40% left, 15 cents sharp,
    muted; 'n3' is the major scale's 3rd. The marks come in the order v, p, c, r, m."""
    m = _NOTE_TOKEN.fullmatch(tok)
    if not m:
        raise PlanError(f"bad note token '{tok}': use a scale degree like 1, b3, #4, 5' or 1, or '.' or '-'")
    deg = int(m.group(3))
    if deg < 1:
        raise PlanError(f"bad note token '{tok}': scale degrees start at 1")
    acc = m.group(2)
    alter = acc.count("#") - acc.count("b")
    octave = sum(1 if c in "'’" else -1 for c in m.group(4))
    vel = 127
    if m.group(5) is not None:
        vel = int(m.group(5))
        if not 1 <= vel <= 127:
            raise PlanError(f"bad note token '{tok}': velocity runs 1 to 127 (v1 to v127)")
    pan = int(m.group(6)) if m.group(6) is not None else 0
    if not -100 <= pan <= 100:
        raise PlanError(f"bad note token '{tok}': pan runs -100 to 100 (p-100 left to p100 right)")
    fine = int(m.group(7)) if m.group(7) is not None else 0
    if not -100 <= fine <= 100:
        raise PlanError(f"bad note token '{tok}': fine pitch runs -100 to 100 cents (c-100 to c100)")
    rel = 0
    if m.group(8) is not None:
        rel = int(m.group(8))
        if not 1 <= rel <= 127:
            raise PlanError(f"bad note token '{tok}': release velocity runs 1 to 127 (r1 to r127)")
    return deg, alter, octave, bool(acc), vel, bool(m.group(9)), bool(m.group(1)), pan, fine, rel


def parse_note_text(text: str, beats_per_bar: float = 4.0, bar_beats=None) -> tuple[list[NoteEvent], int]:
    """Note text -> (events, bars). Times are in beats from the start of the text. Voices (';') come
    one after the other in the list, each in time order; every voice has the same bars.

    `bar_beats(k)`, when given, is the length in beats of the song bar that bar k (from 0) of the
    text lands on (a song with time signatures; the Rust model's roll::Meter). A bar then takes any
    step count that divides its 48-a-beat ticks, or one of NOTE_STEPS, which a text saved before
    bars followed the signature can have; such a step starts on the nearest tick."""
    if not isinstance(text, str) or not text.strip():
        raise PlanError("note text is empty")
    voices = text.split(";")
    many = len(voices) > 1
    events: list[NoteEvent] = []
    bars0 = 0
    for vi, voice in enumerate(voices):
        pre = f"voice {vi + 1}: " if many else ""
        if not voice.strip():
            raise PlanError(f"voice {vi + 1} of the note text is empty (use '-' for a rest bar)")
        bars = [b for b in voice.split("|")]
        if bars and not bars[-1].strip():          # a trailing '|' closes the last bar
            bars = bars[:-1]
        cur: NoteEvent | None = None               # the note a '.' extends (None after a rest)
        b0 = 0                                     # ticks (48 a beat) to the bar's start
        for bi, bar in enumerate(bars):
            toks = bar.split()
            if not toks:
                raise PlanError(f"{pre}bar {bi + 1} of the note text is empty (use '-' for a rest bar)")
            n = len(toks)
            if bar_beats is None:
                if n not in NOTE_STEPS:
                    raise PlanError(f"{pre}bar {bi + 1} has {n} steps; a bar needs one of {', '.join(map(str, NOTE_STEPS))} "
                                    "steps so they fall on the grid")
                place = None
            else:
                ln = round(bar_beats(bi) * 48)
                if ln % n and n not in NOTE_STEPS:
                    fits = ", ".join(str(k) for k in range(1, ln + 1) if ln % k == 0)
                    raise PlanError(f"{pre}bar {bi + 1} has {n} steps; it lands on a bar of {bar_beats(bi):g} beats, "
                                    f"which takes {fits} steps")
                place = lambda s, b0=b0, ln=ln, n=n: (b0 + (s * ln // n if ln % n == 0 else (2 * s * ln + n) // (2 * n))) / 48  # noqa: E731
                b0 += ln
            for si, tok in enumerate(toks):
                if place is None:
                    step = beats_per_bar / n
                    t = bi * beats_per_bar + si * step
                else:
                    t = place(si)
                    step = place(si + 1) - t
                if tok == ".":
                    if cur is not None:
                        cur.dur += step
                    continue
                if tok == "-":
                    cur = None
                    continue
                try:
                    deg, alter, octave, explicit, vel, mute, slide, pan, fine, rel = parse_note_token(tok)
                except PlanError as e:
                    raise PlanError(f"{pre}{e}") from None
                cur = NoteEvent(t, step, deg, alter, octave, explicit=explicit, vel=vel, pan=pan, fine=fine, rel=rel, mute=mute,
                                slide=slide, voice=vi)
                events.append(cur)
        if vi == 0:
            bars0 = len(bars)
        elif len(bars) != bars0:
            raise PlanError(f"voice {vi + 1} has {len(bars)} bar{'' if len(bars) == 1 else 's'}; voice 1 has {bars0}")
    return events, bars0


def notes_from_text(text: str, scale: Scale, base_octave: int, start: float = 0.0, vel: int = 96,
                    beats_per_bar: float = 4.0, gate: float = 0.95) -> list[Note]:
    """Note text -> compose Notes placed from `start`. gate shortens each note a little so repeated
    notes re-articulate."""
    events, _ = parse_note_text(text, beats_per_bar)
    return [Note(start + e.start, e.dur * gate, e.pitch(scale, base_octave), vel) for e in events]


def notes_from_list(items, part: str) -> list[Note]:
    """compose.py-style list: [[start_beats, dur_beats, pitch, vel?], ...]; pitch is a MIDI number or
    a note name like 'F2'."""
    from compose import n as note_number
    out = []
    for i, it in enumerate(items):
        if not isinstance(it, (list, tuple)) or len(it) not in (3, 4):
            raise PlanError(f"parts.{part}.notes[{i}]: use [start_beats, dur_beats, pitch, vel]")
        start, dur, pitch = it[0], it[1], it[2]
        vel = it[3] if len(it) == 4 else 96
        if isinstance(pitch, str):
            try:
                pitch = note_number(pitch)
            except Exception:
                raise PlanError(f"parts.{part}.notes[{i}]: bad note name '{pitch}'") from None
        if not all(isinstance(v, (int, float)) for v in (start, dur, pitch, vel)) or dur <= 0 or start < 0:
            raise PlanError(f"parts.{part}.notes[{i}]: start >= 0, dur > 0, pitch and vel are numbers")
        out.append(Note(float(start), float(dur), int(pitch), int(vel)))
    return out


# ---------------------------------------------------------------- key text
def parse_key(text: str):
    """'F minor' -> ('F', 'minor'); 'F# phrygian', 'Eb harmonic minor'. Raises PlanError."""
    m = re.fullmatch(r"\s*([A-G])([#b]?)\s+([a-z_ ]+?)\s*", text or "")
    if not m:
        raise PlanError(f"key '{text}': write a root and a mode, like 'F minor' or 'F# phrygian'")
    mode = m.group(3).replace(" ", "_")
    if mode not in SCALES:
        raise PlanError(f"key '{text}': unknown mode '{mode}'; known: {', '.join(sorted(SCALES))}")
    return m.group(1) + m.group(2), mode


ROMAN = {"i": 1, "ii": 2, "iii": 3, "iv": 4, "v": 5, "vi": 6, "vii": 7}
_ROMAN_RE = re.compile(r"([b#]?)(vii|vi|v|iv|iii|ii|i|VII|VI|V|IV|III|II|I)(°|o|dim|\+|7|m7|maj7|sus2|sus4)?")


def parse_roman(sym: str):
    """'bVII' -> (degree 7, alter -1, quality 'maj'); 'iv' -> (4, 0, 'm'). With an accidental the root is
    measured from the major scale (bVII = 10 semitones); without one it is the song's own scale degree."""
    m = _ROMAN_RE.fullmatch(sym.strip())
    if not m:
        raise PlanError(f"bad chord numeral '{sym}': use roman numerals like i, iv, bVI, VII, V7")
    acc, num, suf = m.group(1), m.group(2), m.group(3) or ""
    deg = ROMAN[num.lower()]
    minor = num.islower()
    if suf in ("°", "o", "dim"):
        q = "dim"
    elif suf == "+":
        q = "aug"
    elif suf == "7":
        q = "m7" if minor else "7"
    elif suf in ("m7", "maj7", "sus2", "sus4"):
        q = suf
    else:
        q = "m" if minor else ""
    return deg, (1 if acc == "#" else -1 if acc == "b" else 0), q, bool(acc)


PC_NAMES = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"]


def roman_to_symbol(sym: str, scale: Scale) -> str:
    """Roman numeral -> chord symbol in the song's key ('bVI' in F minor -> 'Db')."""
    deg, alter, q, explicit = parse_roman(sym)
    if explicit:
        pc = (scale.root + MAJOR_STEPS[deg - 1] + alter) % 12
    else:
        pc = (scale.root + scale.steps[(deg - 1) % len(scale.steps)]) % 12
    return PC_NAMES[pc] + q


def parse_chords_text(text: str) -> list[str]:
    toks = [t for t in re.split(r"[\s\-|]+", text or "") if t]
    if not toks:
        raise PlanError("hook.chords is empty")
    for t in toks:
        parse_roman(t)
    return toks


# ---------------------------------------------------------------- plan
def _fail(path: str, msg: str):
    raise PlanError(f"{path}: {msg}")


def _check_keys(d: dict, allowed: set, where: str):
    bad = sorted(set(d) - allowed)
    if bad:
        _fail(where, f"unknown key{'s' if len(bad) > 1 else ''} {', '.join(bad)}; allowed: {', '.join(sorted(allowed))}")


def _num(v, where, lo=None, hi=None, integer=False):
    if isinstance(v, bool) or not isinstance(v, (int, float)) or (integer and not isinstance(v, int)):
        _fail(where, f"must be a{'n integer' if integer else ' number'}, got {v!r}")
    if (lo is not None and v < lo) or (hi is not None and v > hi):
        _fail(where, f"{v} is outside {lo} to {hi}")
    return v


def _roll_or_num(v, where, lo, hi):
    if v == "roll":
        return v
    return _num(v, where, lo, hi)


def validate(plan: dict) -> dict:
    """Check a parsed plan dict. Returns a normalised copy: missing fields become "roll" or empty."""
    if not isinstance(plan, dict):
        raise PlanError("plan must be a TOML table")
    _check_keys(plan, PLAN_KEYS, "plan")
    p = dict(plan)
    if not isinstance(p.get("genre"), str) or not p["genre"]:
        _fail("genre", "required, the genre file id (for example \"riddim\")")
    if "blend" in p:
        b = p["blend"]
        if not isinstance(b, dict):
            _fail("blend", "use { with = \"<genre>\", amount = 0.2 }")
        _check_keys(b, BLEND_KEYS, "blend")
        if not isinstance(b.get("with"), str):
            _fail("blend.with", "required, a genre id")
        _num(b.get("amount"), "blend.amount", 0.0, 1.0)
    p.setdefault("mood", "")
    if not isinstance(p["mood"], str):
        _fail("mood", "must be text")
    p["seconds"] = _num(p.get("seconds", 30), "seconds", 5, 900)
    p["tempo"] = _roll_or_num(p.get("tempo", "roll"), "tempo", 40, 220)
    p["swing"] = _roll_or_num(p.get("swing", "roll"), "swing", 0.0, 1.0)
    p["key"] = p.get("key", "roll")
    if p["key"] != "roll":
        if not isinstance(p["key"], str):
            _fail("key", "use \"roll\" or a key like \"F minor\"")
        parse_key(p["key"])
    for k in ("break_rules", "avoid"):
        v = p.setdefault(k, [])
        if not isinstance(v, list) or not all(isinstance(x, str) for x in v):
            _fail(k, "must be a list of text")
    hand = p.setdefault("parts", {})
    if not isinstance(hand, dict):
        _fail("parts", "use [parts.<name>] tables")
    for name, part in hand.items():
        if not isinstance(part, dict):
            _fail(f"parts.{name}", "must be a table with notes = ...")
        _check_keys(part, PART_KEYS, f"parts.{name}")
        if "notes" not in part:
            _fail(f"parts.{name}", "needs notes = \"...\" (note text) or a list of [start, dur, pitch, vel]")
        if isinstance(part["notes"], str):
            try:
                parse_note_text(part["notes"])
            except PlanError as e:
                _fail(f"parts.{name}.notes", str(e))
        elif isinstance(part["notes"], list):
            notes_from_list(part["notes"], name)
        else:
            _fail(f"parts.{name}.notes", "note text or a list of [start, dur, pitch, vel]")
        if "register" in part and part["register"] not in REGISTERS:
            _fail(f"parts.{name}.register", f"one of {', '.join(REGISTERS)}")
    if "sections" in p:
        secs = p["sections"]
        if not isinstance(secs, list) or not secs:
            _fail("sections", "must be a non-empty list of { bars, energy, parts }")
        out = []
        for i, s in enumerate(secs):
            w = f"sections[{i}]"
            if not isinstance(s, dict):
                _fail(w, "must be a table { bars = 4, energy = 0.5, parts = [...] }")
            _check_keys(s, SECTION_KEYS, w)
            for req in ("bars", "energy", "parts"):
                if req not in s:
                    _fail(w, f"missing {req}")
            _num(s["bars"], f"{w}.bars", 1, 256, integer=True)
            _num(s["energy"], f"{w}.energy", 0.0, 1.0)
            if not isinstance(s["parts"], list) or not all(isinstance(x, str) for x in s["parts"]):
                _fail(f"{w}.parts", "must be a list of part names")
            if "name" in s and s["name"] not in SECTION_NAMES:
                _fail(f"{w}.name", f"one of {', '.join(sorted(SECTION_NAMES))}")
            for k in ("drums", "bass"):
                if k in s and not isinstance(s[k], str):
                    _fail(f"{w}.{k}", "a pattern name from the genre file, or \"roll\"")
            out.append(dict(s))
        p["sections"] = out
    if "hook" in p:
        h = p["hook"]
        if not isinstance(h, dict):
            _fail("hook", "must be a table")
        _check_keys(h, HOOK_KEYS, "hook")
        h = dict(h)
        h.setdefault("part", "lead")
        if not isinstance(h["part"], str):
            _fail("hook.part", "a part name")
        h.setdefault("register", "mid")
        if h["register"] not in REGISTERS:
            _fail("hook.register", f"one of {', '.join(REGISTERS)}")
        if "notes" in h:
            try:
                parse_note_text(h["notes"])
            except PlanError as e:
                _fail("hook.notes", str(e))
        if "chords" in h:
            try:
                parse_chords_text(h["chords"])
            except PlanError as e:
                _fail("hook.chords", str(e))
        p["hook"] = h
    sounds = p.setdefault("sounds", {})
    if not isinstance(sounds, dict) or not all(isinstance(v, str) for v in sounds.values()):
        _fail("sounds", "a table of part = \"plain words\"")
    return p


def load(path) -> dict:
    path = Path(path)
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
    except tomllib.TOMLDecodeError as e:
        raise PlanError(f"{path.name}: not valid TOML: {e}") from None
    p = validate(data)
    p["_path"] = str(path)
    p["_name"] = path.name.removesuffix(".toml").removesuffix(".plan")
    return p
