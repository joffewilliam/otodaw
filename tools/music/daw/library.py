"""Sample library index for the music creator app (docs/daw.md, part `library.py`).

    python tools/music/daw/library.py index [--full] [--workers N]
    python tools/music/daw/library.py find 808 key=F length<2
    python tools/music/daw/library.py find loop type=choir bpm=130-150
    python tools/music/daw/library.py show <id>
    python tools/music/daw/library.py summary

Indexes the EDMProd packs (TOOLS/libs/edmprod/<pack>), every plain-audio library in TOOLS/libs
(one-shots and loops, no SFZ file in the folder) and every sample folder added in the settings
(settings.py, sample_folders: each folder is one pack named after the folder). SFZ instruments
are listed from the instrument catalogue (catalogue.py, instruments.json, instruments.d) as kind
"instrument", not as raw files.

The index is TOOLS/cache/library_index.json, outside the repo. Each file is measured once
(sample_analysis.py, in a process pool) and re-measured only when its size or modified time
changes. Names, types and tags are worked out again on every build from the stored measurements,
so a change to the naming rules never needs a re-read of the audio.

Python API: `find(...)` returns one page of result dicts, best fit first, and `search(...)` returns
them with how many fit in all and the words that fit nothing. Results that fit equally are spread
over the packs and over dark and bright, short and long samples, in an order that never changes.
`get(id)` returns one record.
"""
import bisect
import concurrent.futures as cf
import hashlib
import json
import math
import os
import re
import sys
import time
import unicodedata
from pathlib import Path

os.environ.setdefault("OMP_NUM_THREADS", "1")
os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
os.environ.setdefault("MKL_NUM_THREADS", "1")

HERE = Path(__file__).resolve().parent
MUSIC = HERE.parent                                            # tools/music
for _p in (str(HERE), str(MUSIC)):
    if _p not in sys.path:
        sys.path.insert(0, _p)

from paths import LIBS, CACHE, TOOLS, SAMPLE_FOLDERS           # noqa: E402

INDEX_PATH = CACHE / "library_index.json"
INDEX_VERSION = 1
ANALYSIS_VERSION = 2            # bump when sample_analysis.py changes what it measures
AUDIO_EXT = {".wav", ".aif", ".aiff", ".flac", ".mp3"}

TYPES = ["kick", "snare", "clap", "hat_closed", "hat_open", "ride", "crash", "cymbal", "perc", "tom",
         "808", "sub", "bass", "growl", "lead", "pluck", "chord", "pad", "keys", "guitar", "strings",
         "brass", "choir", "vocal", "vocal_chop", "fx", "riser", "downlifter", "impact", "sweep",
         "noise", "foley", "texture", "drum_loop", "top_loop", "music_loop", "fill"]

# libraries in TOOLS/libs with no .sfz file that are not samples for songs
EXCLUDED_LIBS = {
    "akir": "impulse responses (reverb), not samples",
    "sonic_palimpsest_ir": "impulse responses (reverb), not samples",
    "voxengo_ir": "impulse responses (reverb), not samples",
    "akwf_free": "48,007 single-cycle waveforms (wavetable material), not one-shots",
    "iowa_mis": "instrument note library waiting for an SFZ map, not one-shots",
    "philharmonia": "instrument note library waiting for an SFZ map, not one-shots",
}
# only these top-level folders of a library are indexed (assets.lock.json "use")
ONLY_DIRS = {"mck_drum_machines": {"TR8", "RD6"}}
# a type for a whole library, used when neither the file name nor a folder name says anything
PACK_HINT = {"sampleradar_female_vocal": "vocal", "sampleradar_vocal_adlib": "vocal",
             "sampleradar_noise_hiss_crackle": "noise", "sampleradar_transition_tools": "fx",
             "tinrs_vocalpack": "vocal", "vocalset": "vocal"}

# libraries whose folder and file names are not about sound types (VocalSet folders are singing
# techniques such as "slow_piano"): pack -> (type, name types that may still win)
PACK_FORCE = {"vocalset": ("vocal", set()),
              "sampleradar_female_vocal": ("vocal", {"choir", "vocal_chop"}),
              "sampleradar_noise_hiss_crackle": ("noise", {"riser", "sweep", "impact", "downlifter", "perc", "fx", "texture"})}
FOLDER_FIRST = {"tinrs_vocalpack"}                              # the folder says more than the file name

# ------------------------------------------------------------------------------------ name parsing

NOTE_PC = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}
PC_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]
_KEY_RE = re.compile(r"(?<![A-Za-z0-9#])([A-G])([#b]?)(?:(m)|[ _-]?([Mm]in(?:or)?|[Mm]aj(?:or)?))?(?![A-Za-z])"
                     r"(?:(\d)(?!\d))?")
_KEY_AFTER_BPM = re.compile(r"(?<![\d.])(\d{2,3})[ _-]+$")       # the text before a key letter: "150 - "
_BPM_RES = [re.compile(r"(?<![\d.])(\d{2,3}(?:\.\d+)?)\s*[-_ ]?bpm", re.I),
            re.compile(r"bpm\s*[-_:=]?\s*(\d{2,3}(?:\.\d+)?)", re.I)]
_KEYTOK = r"[A-G][#b]?(?:m|[ _-]?[Mm]in(?:or)?|[ _-]?[Mm]aj(?:or)?)?(?![A-Za-z#])"
_BPM_NUM_KEY = re.compile(r"(?<![\d.])(\d{2,3})(?![\d.])[ _-]+" + _KEYTOK)
_BPM_KEY_NUM = re.compile(_KEYTOK.replace("(?![A-Za-z#])", "") + r"\s*[-_ ]+(\d{2,3})(?![\d.A-Za-z])")
_BPM_PAREN = re.compile(r"\((\d{2,3})\)")
_BPM_LEAD = re.compile(r"^(\d{2,3})[ _-]+(?=[A-Za-z])")
_BARS_RE = re.compile(r"(?<![\d.])(\d{1,2})[ _-]?bars?\b", re.I)


def pc_name(pc):
    return PC_NAMES[pc % 12]


def parse_key(text):
    """Key in a name: {"pc", "mode" (major/minor/None), "octave" (or None), "at", "weak"} or None.

    Understands F#m, Fmin, F_minor, F minor, C Major, Bb, A#2 and a bare capital letter when it
    ends the name, sits in parentheses or is followed by an octave digit or a BPM figure.

    "weak" is true for a bare capital letter that only ends the name: "Clean 808 F" is in F, but
    "Ring Out 02 A" is take A. make_record takes a weak key only for a sound that has a pitch.
    After a BPM figure ("4 - 150 - B") the letter is a key and not weak."""
    found = []
    for m in _KEY_RE.finditer(text):
        letter, acc, small_m, word, octave = m.groups()
        mode = "minor" if small_m or (word and word.lower().startswith("min")) else \
               "major" if word and word.lower().startswith("maj") else None
        rest = text[m.end():]
        before = text[:m.start()].rstrip()
        weak = False
        if not (mode or acc):
            tempo = _KEY_AFTER_BPM.search(text[:m.start()])
            sure = bool(octave is not None or before.endswith("(") or re.match(r"^\d{2,3}\s*bpm", rest, re.I)
                        or (tempo and 40 <= int(tempo.group(1)) <= 220))
            if not (sure or re.match(r"^\s*[)\]]?\s*(?:[-_ ]*dry)?\s*$", rest, re.I)):
                continue
            weak = not sure
        pc = (NOTE_PC[letter] + (1 if acc == "#" else -1 if acc == "b" else 0)) % 12
        found.append({"pc": pc, "mode": mode, "octave": int(octave) if octave else None, "at": m.start(),
                      "weak": weak})
    if not found:
        return None
    for f in found:
        if f["mode"]:
            return f
    # a key that is sure counts before a letter that only ends the name ("F# Bass 01 A" is in F#)
    for f in reversed(found):
        if not f["weak"]:
            return f
    return found[-1]


def parse_bpm(text, loose=False):
    """BPM in a name or None. `loose` also takes a leading number ("150 Tom Fill")."""
    cands = []
    for rx in _BPM_RES:
        cands += [float(m.group(1)) for m in rx.finditer(text)]
    if not cands:
        for rx in (_BPM_NUM_KEY, _BPM_KEY_NUM, _BPM_PAREN):
            cands += [float(m.group(1)) for m in rx.finditer(text)]
    if not cands and loose:
        m = _BPM_LEAD.match(text)
        if m:
            cands.append(float(m.group(1)))
    cands = [c for c in cands if 40 <= c <= 220]
    return cands[0] if cands else None


def norm(s):
    """Lower-case words: camel case split, separators to spaces."""
    s = unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode()
    s = re.sub(r"(?<=[a-z])(?=[A-Z])", " ", s)
    s = re.sub(r"[_\-.+()\[\],&/\\:;]", " ", s.lower())
    return re.sub(r"\s+", " ", s).strip()


def slug(s):
    s = unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode().lower()
    s = re.sub(r"^\d+\s*[.)]\s*", "", s)                       # "3. 808s" -> "808s"
    s = s.replace("&", " and ").replace("#", "sharp").replace("+", "plus")
    s = re.sub(r"[^a-z0-9]+", "_", s).strip("_")
    return s or "x"


# Type rules, first match wins. Applied to the file name, then to each folder name from the
# nearest outwards. Most specific words come first (a "Sub Riser" is a riser).
TYPE_RULES = [
    ("downlifter", r"\b(down ?lifters?|down ?sweeps?|down ?shifters?|reverse down)\b"),
    ("riser", r"\b(risers?|up ?lifters?|uplift|build ?ups?|rises?|rising|swells?)\b"),
    ("impact", r"\b(impacts?|booms?|slams?|down ?hits?|sub drops?|explosions?)\b"),
    ("sweep", r"\b(sweeps?|whooshe?s?|swooshe?s?|swishe?s?)\b"),
    ("fill", r"\bfills?\b"),
    ("vocal_chop", r"\b(vox|vocals?|voice)\b.*\bchops?\b|\bchops?\b.*\b(vox|vocals?)\b"),
    ("kick", r"\b(kicks?|kck|bass ?drums?)\b"),
    ("snare", r"\b(snares?|rim ?shots?|side ?sticks?)\b"),
    ("clap", r"\b(claps?|snaps?)\b"),
    ("tom", r"\btoms?\b"),
    ("ride", r"\brides?\b"),
    ("crash", r"\bcrash(es)?\b|\bsplash\b|\bchina\b"),
    ("cymbal", r"\bcymbals?\b"),
    ("hat_open", r"\b(open ?(hi ?)?hats?|open hh|hats? open|hi ?hats? open|hh open)\b"),
    ("hat_closed", r"\b(hi ?hats?|hats?|hh|closed hats?)\b"),
    ("perc", r"\b(perc|percs|percussion|congas?|bongos?|cowbells?|shakers?|tambs?|tambourines?|claves?|"
             r"wood ?blocks?|triangles?|maracas|cajon|guiro|djembe)\b"),
    ("808", r"\b808s?\b"),
    ("sub", r"\bsub\b"),
    ("growl", r"\b(growls?|screech|yoy|neuro|wobbles?)\b"),
    ("bass", r"\b(bass(es)?|bassline|reese)\b"),
    ("choir", r"\b(choir|choral|oohs?|aahs?|ahhs?)\b"),
    ("vocal", r"\b(vocals?|vox|voice|voices|singing|sung|vowels?|ad ?libs?|words|lyrics|quotes|spoken)\b"),
    ("strings", r"\b(strings?|violins?|cellos?|violas?|orchestra|orchestral)\b"),
    ("brass", r"\b(brass|trumpets?|trombones?|horns?|tuba)\b"),
    ("guitar", r"\b(guitars?|gtr|ukulele|uke|banjo)\b"),
    ("keys", r"\b(keys|piano|rhodes|organ|wurli(tzer)?|e ?pianos?|clav|harpsichord|casio|accordion)\b"),
    ("chord", r"\b(chords?|stabs?)\b"),
    ("pluck", r"\b(plucks?|pizz|arps?|arpeggios?|marimba|kalimba|harp|mallets?)\b"),
    ("pad", r"\b(pads?|drones?)\b"),
    ("lead", r"\b(leads?|melody|melodies|solo|topline|synths?|bells?|flutes?|sax)\b"),
    ("noise", r"\b(noises?|hiss|crackles?|static|vinyl|tape)\b"),
    ("texture", r"\b(textures?|ambiance|ambience|ambient|atmos|atmosphere|background|scapes?)\b"),
    ("fx", r"\b(fx|sfx|effects?|glitch(es)?|lasers?|zaps?|rewinds?|reverse[ds]?|stutters?|transitions?)\b"),
    ("foley", r"\b(foley|footsteps?|knocks?|stick drop)\b"),
]
_TYPE_RX = [(t, re.compile(rx)) for t, rx in TYPE_RULES]
# Drum machine short forms ("909 AttackSD 1"). They count only in a short name, one with at most
# SHORT_NAME_WORDS words besides numbers: in a long name SD and BD stand for other things ("EFX SD
# Wind Soft Whistling Gusts 04" is sound design). Tried at the place of the type's own rule.
SHORT_NAME_RULES = [("kick", r"\bbd\b"), ("snare", r"\bsd\b")]
SHORT_NAME_WORDS = 3
_SHORT_RX = {t: re.compile(rx) for t, rx in SHORT_NAME_RULES}
# folder names that only mean something in the folder pass
FOLDER_RULES = [
    ("kick", r"^(bd)$"), ("snare", r"^(sd)$"), ("hat_closed", r"^hats$"), ("tom", r"^toms$"),
    ("clap", r"^clap$"), ("perc", r"^(perc|percussion)$"), ("vocal", r"^(boom|exclamations|effects)$"),
    ("vocal_chop", r"^rhythmics\b"), ("fx", r"^(skipped stuff|misc fx)$"),
]
_FOLDER_RX = [(t, re.compile(rx)) for t, rx in FOLDER_RULES]
_LOOP_RX = re.compile(r"\b(loops?|drum ?loops?|construction kits?)\b")
_GENERIC_DIRS = {"samples", "sample", "one shots", "one shot", "oneshots", "main guide samples presets",
                 "other samples presets", "project file", "my samples", "imported", "processed", "drums",
                 "drum kit", "synths", "presets", "construction kits", "loops"}
LOOP_AS_DRUM = {"kick", "snare", "clap", "tom"}
LOOP_AS_TOP = {"hat_closed", "hat_open", "ride", "crash", "cymbal", "perc"}
NO_LOOP_TYPES = {"fill", "riser", "downlifter", "impact", "sweep", "crash"}
LOOP_GUESS_TYPES = {None, "bass", "lead", "chord", "keys", "pluck", "guitar", "strings", "brass"}
KEY_TYPES = {"808", "sub", "bass", "growl", "lead", "pluck", "chord", "pad", "keys", "guitar",
             "strings", "brass", "choir", "vocal", "vocal_chop", "kick", "tom"}
NO_KEY_LOOPS = {"drum_loop", "top_loop", "noise", "fx", "texture", "foley"}   # loops with no key
STOP_TAGS = {"the", "and", "for", "with", "sample", "samples", "loop", "loops", "one", "shot", "shots",
             "pack", "kit", "kits", "construction", "musicradar", "layer", "copy", "new", "old", "bpm", "min", "maj", "minor", "major"}
DESCRIPTORS = {"dirty", "punchy", "dark", "bright", "wide", "clean", "soft", "hard", "heavy", "thick",
               "fat", "tight", "deep", "warm", "lofi", "lo", "fi", "vinyl", "analog", "digital", "gritty",
               "distorted", "dist", "saturated", "airy", "glitchy", "metallic", "wet", "dry", "short",
               "long", "high", "low", "mid", "reverse", "reversed", "filtered", "layered"}


def type_from_text(text):
    n = norm(text)
    short = sum(1 for w in n.split() if not w.isdigit()) <= SHORT_NAME_WORDS
    for t, rx in _TYPE_RX:
        if short and t in _SHORT_RX and _SHORT_RX[t].search(n):
            return t
        if rx.search(n):
            return t
    return None


_WRAPPER_DIR = re.compile(r"^(musicradar|sonniss|mck ?sample ?packs|edmprod)")


def type_from_dirs(dirs, path_has_foley):
    for d in reversed(dirs):                                   # nearest folder first
        n = norm(d)
        if n in _GENERIC_DIRS or _WRAPPER_DIR.match(n):
            continue
        for t, rx in _FOLDER_RX:
            if rx.search(n):
                return t
        t = type_from_text(d)
        if t:
            return t
        if path_has_foley and n in ("hits", "lofi foley", "indoors", "outdoors"):
            return "foley"
    return None


def guess_type(m, kind):
    """A rough type from measurements, used only when no name or folder helps."""
    c, ln = m.get("centroid_hz", 0), m.get("length_s", 0)
    low, hi, flat = m.get("low_frac", 0), m.get("hi_frac", 0), m.get("flatness", 0)
    f0c = m.get("f0_conf", 0) or 0
    f0 = m.get("f0_midi")
    tail = m.get("tail_s", 0)
    tonal = (m.get("chroma_conf", 0) or 0) >= 0.6
    if kind == "loop":
        if tonal and flat < 0.2:
            return "music_loop"
        return "top_loop" if c > 4000 and low < 0.2 else "drum_loop"
    pitched = f0c >= 0.6 and f0 is not None
    if m.get("rise", 1) > 6 and ln > 1.5:
        return "riser"
    if ln < 0.6 and not pitched:
        if hi > 0.35 or c > 5500:
            return "hat_closed" if tail < 0.25 else "hat_open"
        if low > 0.5:
            return "kick"
        return "snare" if c < 6000 else "clap"
    if pitched and f0 < 52 and low > 0.4 and ln <= 4:          # below about G#2, mostly sub energy
        return "808" if tail > 0.4 else "kick"
    if pitched and f0 < 60 and low > 0.25 and ln <= 4:
        return "bass"
    if ln > 4:                                                  # a long phrase, not a single note
        if flat > 0.3:
            return "texture"
        return "lead" if (m.get("bpm_conf", 0) or 0) >= 0.25 else "pad"
    if pitched:
        return "pad" if ln > 2.0 else "pluck" if tail < 0.8 else "lead"
    if tonal:
        return "chord"
    return "fx"


# ------------------------------------------------------------------------------------- discovery

def _walk_audio(root, only=None):
    """(audio files, has_sfz) under root. Skips hidden and __MACOSX."""
    files, sfz = [], False
    for d, dirs, fs in os.walk(root):
        dirs[:] = sorted(x for x in dirs if not x.startswith(".") and x != "__MACOSX")
        for f in sorted(fs):
            e = os.path.splitext(f)[1].lower()
            if e == ".sfz":
                sfz = True
            elif e in AUDIO_EXT and not f.startswith("."):
                p = Path(d) / f
                if only and not (only & set(p.relative_to(root).parts[:-1])):
                    continue
                files.append(p)
    return files, sfz


def discover():
    """List of (pack, pack_root, file) for every sample file, plus skipped libraries."""
    out, skipped = [], {}
    ed = LIBS / "edmprod"
    if ed.is_dir():
        for sub in sorted(p for p in ed.iterdir() if p.is_dir()):
            files, _ = _walk_audio(sub)
            out += [(f"edmprod_{sub.name}", sub, f) for f in files]
    for lib in sorted(p for p in LIBS.iterdir() if p.is_dir() and p.name != "edmprod"):
        if lib.name in EXCLUDED_LIBS:
            skipped[lib.name] = EXCLUDED_LIBS[lib.name]
            continue
        files, sfz = _walk_audio(lib, ONLY_DIRS.get(lib.name))
        if sfz:
            skipped[lib.name] = "SFZ instrument (played through the catalogue)"
            continue
        out += [(lib.name, lib, f) for f in files]
    # sample folders from the settings: every audio file, one pack per folder named after it
    taken = {p for p, _, _ in out} | set(skipped)
    for folder in SAMPLE_FOLDERS:
        folder = Path(folder)
        if not folder.is_dir():
            skipped[folder.as_posix()] = "sample folder from the settings is not there"
            continue
        name, k = slug(folder.name) or "samples", 2
        while name in taken:
            name, k = f"{slug(folder.name) or 'samples'}_{k}", k + 1
        taken.add(name)
        files, _ = _walk_audio(folder)
        out += [(name, folder, f) for f in files]
    return out, skipped


def lock_flags():
    """{library: {ai_ok, redistribute, licence}} from assets.lock.json."""
    try:
        d = json.loads((MUSIC / "assets.lock.json").read_text(encoding="utf-8"))
        return {l["name"]: {"ai_ok": l.get("ai_ok", True), "redistribute": l.get("redistribute"),
                            "licence": l.get("licence")} for l in d.get("libraries", [])}
    except Exception:
        return {}


def file_hash(path):
    h = hashlib.blake2b(digest_size=16)
    with open(path, "rb") as f:
        while True:
            b = f.read(1 << 20)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


# ----------------------------------------------------------------------------------- annotation

def make_record(pack, root, path, m, ctx):
    """Combine the file's name and folders with its measurements into an index record."""
    rel = path.relative_to(root)
    stem = path.stem
    dirs = list(rel.parts[:-1])
    pack_l = pack.lower()
    foley_ctx = "foley" in pack_l or any("foley" in d.lower() for d in dirs)
    rec = {"pack": pack, "name": stem}
    rec["id"] = f"{pack}/" + "/".join(slug(p) for p in list(dirs) + [stem])

    # kind
    loop_stem = bool(_LOOP_RX.search(norm(stem)))
    loop_dir = any(_LOOP_RX.search(norm(d)) for d in dirs)
    in_oneshot_dir = any(norm(d) in ("one shots", "one shot", "oneshots") for d in dirs)
    texts = [stem] + list(reversed(dirs))                      # nearest first
    name_bpm = None
    bpm_from = None
    for i, t in enumerate(texts):
        b = parse_bpm(t, loose=(i == 0 and (loop_stem or loop_dir or type_from_text(t) in ("fill", "lead", "chord", "pluck", "pad"))))
        if b:
            name_bpm, bpm_from = b, "name" if i == 0 else "folder"
            break
    bars_name = None
    mb = _BARS_RE.search(stem)
    if mb:
        bars_name = int(mb.group(1))

    # type
    if pack in PACK_FORCE:
        t0 = type_from_text(stem)
        ty, ty_src = (t0, "name") if t0 in PACK_FORCE[pack][1] else (PACK_FORCE[pack][0], "pack")
    elif pack in FOLDER_FIRST:
        ty, ty_src = type_from_dirs(dirs, foley_ctx), "folder"
        if ty is None:
            ty, ty_src = type_from_text(stem), "name"
    else:
        ty, ty_src = type_from_text(stem), "name"
        if ty is None:
            ty, ty_src = type_from_dirs(dirs, foley_ctx), "folder"
    if ty is None and pack in PACK_HINT:
        ty, ty_src = PACK_HINT[pack], "pack"
    if ty is None and foley_ctx:
        ty, ty_src = "foley", "folder"

    if in_oneshot_dir:
        kind, kind_src = "one_shot", "folder"
    elif loop_stem or (loop_dir and ty not in NO_LOOP_TYPES):
        kind, kind_src = "loop", "name"
    elif name_bpm and ty not in NO_LOOP_TYPES:
        kind, kind_src = "loop", bpm_from
    else:
        kind, kind_src = "one_shot", "default"
        # nothing in the names says loop: a phrase with a clear beat, cut to whole bars, is one
        if (ty in LOOP_GUESS_TYPES and pack not in PACK_FORCE and not name_bpm and not m.get("error") and m.get("bpm_conf", 0) >= 0.35
                and m.get("length_s", 0) >= 2.5 and m.get("bpm_how") == "bars+onset"):
            kind, kind_src = "loop", "measured"
    if m.get("error"):
        rec.update({"kind": kind, "type": ty, "error": m["error"]})
        return rec
    if ty is None and kind == "loop":
        for t in texts:
            if re.search(r"\b(drums?|beats?|breaks?|drum ?loops?)\b", norm(t)):
                ty, ty_src = "drum_loop", "name"
                break
    if ty is None:
        ty, ty_src = guess_type(m, kind), "measured"
    if kind == "loop":
        if ty in LOOP_AS_DRUM:
            ty = "drum_loop"
        elif ty in LOOP_AS_TOP:
            ty = "top_loop"
        elif ty is None:
            ty = "music_loop"
    rec.update({"kind": kind, "kind_source": kind_src, "type": ty, "type_source": ty_src})

    # bpm
    length = m["length_s"]
    bpm = bpm_src = bars = None
    bpm_conf = None
    if name_bpm:
        bpm, bpm_src, bpm_conf = name_bpm, bpm_from, 1.0
    elif bars_name and length > 0.5:
        bpm, bpm_src, bpm_conf = round(240.0 * bars_name / length, 2), "name_bars", 0.9
    elif kind == "loop" and m.get("bpm"):
        bpm, bpm_src, bpm_conf = m["bpm"], "measured", m.get("bpm_conf", 0)
        bars = m.get("bpm_bars")
    if bpm:
        if bars is None:
            b = length * bpm / 240.0
            bars = round(b * 4) / 4 if abs(b - round(b)) > 0.03 * max(1, b) else float(round(b))
            bars = int(bars) if float(bars).is_integer() else bars
        rec.update({"bpm": round(bpm, 2), "bpm_source": bpm_src, "bpm_conf": round(bpm_conf or 0, 2), "bars": bars})
    else:
        rec.update({"bpm": None, "bpm_source": None, "bpm_conf": 0, "bars": None})

    # key and root note
    nk = None
    f0, f0c = m.get("f0_midi"), m.get("f0_conf", 0) or 0
    chroma_ok = (m.get("chroma_root") is not None) and m.get("chroma_conf", 0) >= 0.55
    has_pitch = ty in KEY_TYPES if kind == "one_shot" else ty not in NO_KEY_LOOPS
    for i, t in enumerate(texts):
        k = parse_key(t)
        # a lone letter at the end of a name is a take as often as a key: it counts only for a
        # sound that has a pitch, or when the measured pitch is the same note
        if k and k["weak"] and not has_pitch:
            heard = (f0 is not None and f0c >= 0.5 and int(round(f0)) % 12 == k["pc"]) or \
                    (chroma_ok and m["chroma_root"] == k["pc"])
            if not heard:
                k = None
        if k:
            nk, nk_from = k, "name" if i == 0 else "folder"
            break
    key_pc = key_mode = None
    key_src, key_conf = None, 0.0
    root_midi = None
    root_src = None
    if nk:
        key_pc, key_mode, key_src, key_conf = nk["pc"], nk["mode"], nk_from, 1.0
    elif kind == "one_shot" and ty in KEY_TYPES and f0 is not None and f0c >= 0.6:
        key_pc, key_src, key_conf = int(round(f0)) % 12, "measured:yin", round(f0c, 2)
    elif kind == "one_shot" and ty in KEY_TYPES and chroma_ok and ty in ("chord", "pad", "keys", "strings", "brass", "choir", "lead", "guitar"):
        key_pc, key_mode = m["chroma_root"], m["chroma_mode"]
        key_src, key_conf = "measured:chroma", round(m["chroma_conf"], 2)
    elif kind == "loop" and chroma_ok and ty not in NO_KEY_LOOPS:
        key_pc, key_mode = m["chroma_root"], m["chroma_mode"]
        key_src, key_conf = "measured:chroma", round(m["chroma_conf"], 2)
    if kind == "one_shot" and key_pc is not None and f0 is not None and f0c >= 0.5:
        # octave from the measured pitch; the name gives the pitch class
        root_midi = int(round(key_pc + 12 * round((f0 - key_pc) / 12.0)))
        root_src = "name+yin" if nk else "measured:yin"
    elif kind == "one_shot" and nk and nk["octave"] is not None:
        root_midi = 12 * (nk["octave"] + 1) + nk["pc"]
        root_src = "name"
    rec["key"] = None if key_pc is None else pc_name(key_pc) + ({"minor": "m", "major": ""}.get(key_mode, ""))
    rec["key_root"] = None if key_pc is None else pc_name(key_pc)
    rec["key_mode"] = key_mode
    rec["key_source"], rec["key_conf"] = key_src, key_conf
    rec["root_note"] = None if root_midi is None else f"{pc_name(root_midi)}{root_midi // 12 - 1}"
    rec["root_midi"] = root_midi
    rec["root_source"] = root_src

    # numbers
    rec.update({"length_s": round(length, 3), "peak_db": m["peak_db"], "loudness": m.get("loudness"),
                "rms_db": m.get("rms_db"), "centroid_hz": m.get("centroid_hz"), "tail_s": m.get("tail_s"),
                "stereo": m.get("stereo"), "width": m.get("width")})

    # tags: words from the name and the two nearest folders
    used = set()
    toks = []
    for t in [stem] + list(reversed(dirs))[:2]:
        for w in norm(t).split():
            if w in used:
                continue
            used.add(w)
            toks.append(w)
    tags = []
    for w in toks:
        if (len(w) < 3 and w not in ("lo", "hi")) or w.isdigit() or w in STOP_TAGS or re.fullmatch(r"[a-g][#b]?m?\d*", w):
            continue
        if re.fullmatch(r"\d+(bpm|hz|db|k)?", w) or w in _GENERIC_DIRS or w == ty or w in ("kick", "snare") and w == ty:
            continue
        tags.append(w)
    rec["tags"] = tags[:12]
    return rec


def finish_tags(records):
    """Add measured words (bright, dark, wide, mono, short, long) once every record is known."""
    by_type = {}
    for r in records.values():
        if r.get("centroid_hz") is not None and r["kind"] != "instrument":
            by_type.setdefault((r["type"], r["kind"]), []).append(r["centroid_hz"])
    cuts = {}
    for k, v in by_type.items():
        if len(v) >= 12:
            s = sorted(v)
            cuts[k] = (s[len(s) // 4], s[(3 * len(s)) // 4], s)
    for r in records.values():
        if r["kind"] == "instrument":
            continue
        c = cuts.get((r["type"], r["kind"]))
        extra = []
        if c and r.get("centroid_hz") is not None:
            s = c[2]
            r["bright_pct"] = round(sum(1 for x in s if x <= r["centroid_hz"]) / len(s), 2)
            if r["centroid_hz"] >= c[1]:
                extra.append("bright")
            elif r["centroid_hz"] <= c[0]:
                extra.append("dark")
        if r.get("stereo") == "stereo" and (r.get("width") or 0) >= 0.3:
            extra.append("wide")
        elif r.get("stereo") == "mono":
            extra.append("mono")
        if r["kind"] == "one_shot":
            if r["length_s"] < 0.3:
                extra.append("short")
            elif r["length_s"] > 4:
                extra.append("long")
        for e in extra:
            if e not in r["tags"]:
                r["tags"].append(e)


def instrument_records():
    """Catalogue instruments as index records (kind "instrument")."""
    try:
        import catalogue
        cat = catalogue.load_catalogue()
    except Exception as e:
        print(f"warning: instrument catalogue not read ({type(e).__name__}: {e})", file=sys.stderr)
        return {}
    out = {}
    for name, s in cat.items():
        use = s.get("use", "")
        ty = type_from_text(use.split("(")[0] + " " + name)
        rng = s.get("range") or s.get("key_range")
        out[f"instrument/{name}"] = {
            "id": f"instrument/{name}", "name": name, "pack": s.get("library") or "catalogue",
            "kind": "instrument", "type": ty, "type_source": "catalogue", "engine": s.get("engine"),
            "pitched": s.get("pitched"), "range": rng, "use": use,
            "tags": [w for w in norm(use + " " + name).split() if len(w) > 2 and not w.isdigit()][:12],
            "path": None, "bpm": None, "key": None, "length_s": None, "ai_ok": True}
    return out


# ------------------------------------------------------------------------------------- the build

def load_index():
    if not INDEX_PATH.exists():
        raise FileNotFoundError(f"{INDEX_PATH} not found; run: python tools/music/daw/library.py index")
    return json.loads(INDEX_PATH.read_text(encoding="utf-8"))


def build_index(workers=None, full=False, log=print):
    t0 = time.time()
    old = {}
    if INDEX_PATH.exists() and not full:
        try:
            d = json.loads(INDEX_PATH.read_text(encoding="utf-8"))
            if d.get("version") == INDEX_VERSION and d.get("analysis_version") == ANALYSIS_VERSION:
                old = d.get("files", {})
        except Exception:
            old = {}
    found, skipped = discover()
    flags = lock_flags()
    log(f"found {len(found)} audio files in {len({p for p, _, _ in found})} packs; "
        f"skipped libraries: {', '.join(sorted(skipped)) or 'none'}")

    # drop name matches that are not samples
    keep = []
    n_demo = 0
    for pack, root, f in found:
        if re.search(r"\bdemo\b", norm(f.stem)):
            n_demo += 1
            continue
        keep.append((pack, root, f))
    found = keep

    stat = {}
    for pack, root, f in found:
        st = f.stat()
        stat[f.as_posix()] = (st.st_size, st.st_mtime_ns)

    # identical files (the Foley pack is also inside the EDM Starter Kit): keep one copy
    by_size = {}
    for pack, root, f in found:
        by_size.setdefault(stat[f.as_posix()][0], []).append((pack, root, f))
    pack_count = {}
    for pack, _, _ in found:
        pack_count[pack] = pack_count.get(pack, 0) + 1
    hashes = {}
    todo = [(p, r, f) for g in by_size.values() if len(g) > 1 for p, r, f in g]

    def hash_job(item):
        f = item[2]
        k = f.as_posix()
        o = old.get(k)
        if o and o.get("hash") and (o["size"], o["mtime_ns"]) == stat[k]:
            return k, o["hash"]
        return k, file_hash(f)
    with cf.ThreadPoolExecutor(8) as ex:
        for k, h in ex.map(hash_job, todo):
            hashes[k] = h
    groups = {}
    for pack, root, f in found:
        k = f.as_posix()
        if k in hashes:
            groups.setdefault((stat[k][0], hashes[k]), []).append((pack, root, f))
    dupes = {}                                                  # kept path -> [dropped paths]
    drop = set()
    for g in groups.values():
        if len(g) < 2:
            continue
        g.sort(key=lambda it: (pack_count[it[0]], len(it[2].as_posix()), it[2].as_posix()))
        for _, _, f in g[1:]:
            drop.add(f.as_posix())
            dupes.setdefault(g[0][2].as_posix(), []).append(f.as_posix())
    found = [it for it in found if it[2].as_posix() not in drop]

    # measure what changed
    meas = {}
    need = []
    for pack, root, f in found:
        k = f.as_posix()
        o = old.get(k)
        if o and (o["size"], o["mtime_ns"]) == stat[k] and "m" in o:
            meas[k] = o["m"]
        else:
            need.append(f)
    log(f"unchanged: {len(meas)}, to measure: {len(need)}, identical copies dropped: {len(drop)}, demos skipped: {n_demo}")
    if need:
        import sample_analysis
        workers = workers or max(1, min(14, (os.cpu_count() or 4) - 4))
        need.sort(key=lambda f: -stat[f.as_posix()][0])         # big files first balances the pool
        done, tick = 0, time.time()
        with cf.ProcessPoolExecutor(workers, initializer=sample_analysis.lower_priority) as ex:
            for path, m in ex.map(sample_analysis.measure_worker, [str(f) for f in need], chunksize=4):
                meas[Path(path).as_posix()] = m
                done += 1
                if time.time() - tick > 20:
                    log(f"  measured {done}/{len(need)} ({time.time() - t0:.0f} s)")
                    tick = time.time()

    records, errors = {}, {}
    files_out = {}
    collide = {}
    prepared = []
    for pack, root, f in found:
        k = f.as_posix()
        m = meas[k]
        rec = make_record(pack, root, f, m, None)
        rec["path"] = k
        rec["m"] = m
        fl = flags.get(pack, {})
        rec["ai_ok"] = fl.get("ai_ok", True)
        rec["redistribute"] = fl.get("redistribute")
        rec["licence"] = fl.get("licence")
        if k in dupes:
            rec["also_at"] = dupes[k]
        files_out[k] = {"size": stat[k][0], "mtime_ns": stat[k][1], "m": m}
        if k in hashes:
            files_out[k]["hash"] = hashes[k]
        prepared.append(rec)
        collide[rec["id"]] = collide.get(rec["id"], 0) + 1
    for rec in prepared:
        if collide[rec["id"]] > 1:                              # same readable id: add a short hash of the path
            rec["id"] += "_" + hashlib.sha1(rec["path"].encode()).hexdigest()[:4]
        if rec.get("error"):
            errors[rec["path"]] = rec["error"]
        else:
            records[rec["id"]] = rec
    finish_tags(records)
    records.update(instrument_records())
    out = {"version": INDEX_VERSION, "analysis_version": ANALYSIS_VERSION,
           "built": time.strftime("%Y-%m-%d %H:%M:%S"), "libs": str(LIBS),
           "skipped_libs": skipped, "demos_skipped": n_demo, "errors": errors,
           "files": files_out, "samples": records}
    CACHE.mkdir(parents=True, exist_ok=True)
    tmp = INDEX_PATH.with_suffix(".tmp")
    tmp.write_text(json.dumps(out, separators=(",", ":")), encoding="utf-8")
    os.replace(tmp, INDEX_PATH)
    log(f"index written: {len(records)} entries, {len(errors)} unreadable files, {time.time() - t0:.0f} s -> {INDEX_PATH}")
    return out


# ------------------------------------------------------------------------------------------ query

TYPE_ALIASES = {
    "hat": ["hat_closed", "hat_open"], "hats": ["hat_closed", "hat_open"], "hihat": ["hat_closed", "hat_open"],
    "closed_hat": ["hat_closed"], "open_hat": ["hat_open"],
    "cymbals": ["cymbal", "crash", "ride"], "vox": ["vocal", "vocal_chop"], "vocals": ["vocal", "vocal_chop"],
    "voice": ["vocal"], "drums": ["kick", "snare", "clap", "hat_closed", "hat_open", "ride", "crash", "cymbal",
                                   "perc", "tom"],
    "808s": ["808"], "kicks": ["kick"], "snares": ["snare"], "claps": ["clap"], "risers": ["riser"],
    "impacts": ["impact"], "sweeps": ["sweep"], "fills": ["fill"], "pads": ["pad"], "leads": ["lead"],
    "plucks": ["pluck"], "chords": ["chord"], "textures": ["texture"], "hits": ["impact"],
    "drumloop": ["drum_loop"], "toploop": ["top_loop"], "musicloop": ["music_loop"],
}
KIND_WORDS = {"loop": "loop", "loops": "loop", "oneshot": "one_shot", "one_shot": "one_shot",
              "oneshots": "one_shot", "shot": "one_shot", "instrument": "instrument", "instruments": "instrument"}


def resolve_types(t):
    """A type argument (name, alias, comma list or list) as a set of type names; None if empty."""
    if t is None:
        return None
    items = t if isinstance(t, (list, tuple, set)) else re.split(r"[,\s]+", str(t))
    out = set()
    for x in items:
        x = x.strip().lower().replace("-", "_").replace(" ", "_")
        if not x:
            continue
        if x in TYPES:
            out.add(x)
        elif x in TYPE_ALIASES:
            out.update(TYPE_ALIASES[x])
        else:
            raise ValueError(f"unknown type '{x}'. Types: {', '.join(TYPES)}")
    return out or None


def parse_key_query(k):
    """'F', 'Fm', 'F#min', 'F minor', 'Bb major' -> (pc, mode or None)."""
    if isinstance(k, (tuple, list)):
        return k[0], k[1]
    s = str(k).strip()
    m = re.fullmatch(r"([A-Ga-g])([#b]?)\s*(m|min(?:or)?|maj(?:or)?|M)?", s)
    if not m:
        raise ValueError(f"cannot read key '{k}' (examples: F, F#m, Bb major)")
    letter, acc, mode = m.groups()
    pc = (NOTE_PC[letter.upper()] + (1 if acc == "#" else -1 if acc == "b" else 0)) % 12
    if mode:
        mode = "major" if mode == "M" or mode.startswith("maj") else "minor"
    return pc, mode


def parse_bpm_query(b):
    if b is None:
        return None
    if isinstance(b, (tuple, list)):
        return float(b[0]), float(b[1])
    s = str(b)
    m = re.fullmatch(r"\s*([\d.]+)\s*-\s*([\d.]+)\s*", s)
    if m:
        return float(m.group(1)), float(m.group(2))
    v = float(s)
    return v * 0.97, v * 1.03


def _rel_root(pc, mode):
    return (pc + 3) % 12 if mode == "minor" else (pc + 9) % 12


def key_score(rec, qpc, qmode):
    """(score 0..1, tune semitones or None, note). Score 0 means: not usable for this key."""
    pc_name_ = rec.get("key_root")
    if rec["kind"] == "instrument":
        return 0.35, None, "instrument"
    if pc_name_ is None:
        if rec["kind"] == "loop":
            return (0.0, None, "") if rec["type"] in ("music_loop", "bass", "lead", "chord", "pad", "keys", "choir", "pluck",
                                                       "strings", "brass", "guitar", "vocal", "vocal_chop", "808", "sub") else (0.3, None, "no key")
        return (0.25, None, "key unknown") if rec["type"] in KEY_TYPES else (0.3, None, "unpitched")
    spc = PC_NAMES.index(pc_name_)
    smode = rec.get("key_mode")
    qmodes = [qmode] if qmode else ["major", "minor"]
    best = 0.0
    note = ""
    for qm in qmodes:
        if spc == qpc and (smode == qm or smode is None):
            s, n = (1.0, "exact") if smode else (1.0, "same root")
        elif smode and spc == qpc:
            s, n = 0.7, "same root, other mode"
        elif spc == _rel_root(qpc, qm) and (smode is None or smode != qm):
            s, n = (0.95, "relative") if smode else (0.8, "relative root")
        else:
            s, n = 0.0, ""
        if s > best:
            best, note = s, n
    if best > 0:
        return best, 0, note
    if rec["kind"] == "one_shot":                               # can be tuned
        shift = ((qpc - spc + 6) % 12) - 6
        return max(0.1, 0.5 - 0.03 * abs(shift)), shift, f"tune {shift:+d}"
    return 0.0, None, ""


def bpm_score(rec, lo, hi):
    b = rec.get("bpm")
    if not b:
        return 0.0, ""
    mid = (lo + hi) / 2
    if lo <= b <= hi:
        return 1.0 - 0.1 * abs(b - mid) / max(1.0, (hi - lo) / 2 + 1), ""
    if lo <= b * 2 <= hi:
        return 0.6, "double-time"
    if lo <= b / 2 <= hi:
        return 0.6, "half-time"
    return 0.0, ""


def bright_filter(rec, spec):
    """spec: bright | dark | mid | 'lo-hi' Hz | number (minimum Hz)."""
    if spec is None:
        return True
    c = rec.get("centroid_hz")
    if c is None:
        return False
    s = str(spec).strip().lower()
    if s in ("bright", "dark", "mid"):
        p = rec.get("bright_pct")
        if p is None:
            return s == "mid"
        return p >= 0.67 if s == "bright" else p <= 0.33 if s == "dark" else 0.33 < p < 0.67
    m = re.fullmatch(r"([\d.]+)\s*-\s*([\d.]+)", s)
    if m:
        return float(m.group(1)) <= c <= float(m.group(2))
    return c >= float(s)


_CACHE = {}


def _index():
    st = INDEX_PATH.stat() if INDEX_PATH.exists() else None
    key = (st.st_mtime_ns, st.st_size) if st else None
    if _CACHE.get("key") != key or key is None:
        _CACHE["key"], _CACHE["data"] = key, load_index()
    return _CACHE["data"]


def get(sample_id):
    return _index()["samples"].get(sample_id)


# Words that describe a sound, and what each asks of a sample's measurements. Small on purpose:
# only words that say one clear thing about brightness, length, attack, tail or noise.
DESCRIBING = {
    "bright": "bright", "brilliant": "bright", "crisp": "bright",
    "dark": "dark", "dull": "dark", "muffled": "dark",
    "warm": "warm", "mellow": "warm", "round": "warm",
    "short": "short", "staccato": "short",
    "long": "long",
    "punchy": "punchy", "snappy": "punchy", "sharp": "punchy", "hard": "punchy",
    "soft": "soft", "gentle": "soft",
    "tight": "tight",
    "noisy": "noisy", "airy": "noisy", "breathy": "noisy",
    "clean": "clean", "pure": "clean",
}
# Two words that describe together: "slow attack", "long tail", "short release".
SLOW_WORDS = ("slow", "long", "soft", "gentle")
FAST_WORDS = ("fast", "quick", "short", "sharp", "hard")
TAIL_WORDS = ("tail", "decay", "release", "fade")
# What each asks: the measurement, whether it is a least ("min") or a most ("max"), the value from
# which a sample fits and the value from which it partly fits. bright_pct is the place of the
# sample's brightness among the samples of its type (0 darkest, 1 brightest); the rest are seconds
# but flatness (0 a pure tone, 1 noise).
ASK_RULES = {
    "bright": ("bright_pct", "min", 0.67, 0.5),
    "dark": ("bright_pct", "max", 0.33, 0.5),
    "warm": ("bright_pct", "max", 0.5, 0.67),
    "short": ("length_s", "max", 0.3, 0.8),
    "long": ("length_s", "min", 4.0, 2.0),
    "punchy": ("attack_s", "max", 0.03, 0.08),
    "soft": ("attack_s", "min", 0.3, 0.1),
    "tight": ("tail_s", "max", 0.15, 0.3),
    "long_tail": ("tail_s", "min", 2.0, 1.0),
    "noisy": ("flatness", "min", 0.3, 0.1),
    "clean": ("flatness", "max", 0.01, 0.05),
}
# A type read from the file name is a little surer than one from a folder, the pack or a guess.
TYPE_SOURCE_BONUS = {"name": 0.03, "folder": 0.02, "pack": 0.01, "catalogue": 0.02}
KEY_FROM_NAME_BONUS = 0.02          # when a key is asked: a key written in the name is surer than a measured one
# When a type is asked and nothing in the search is about length: a sample far longer than is
# usual for its type fits less. Over LONG_TIMES the middle length of the samples of its type and
# kind it loses LONG_LESS, over FAR_TIMES it loses FAR_LESS. A type and kind with fewer than
# USUAL_LENGTH_MIN samples is not judged.
LONG_TIMES, FAR_TIMES = 6.0, 12.0
LONG_LESS, FAR_LESS = 0.15, 0.45
USUAL_LENGTH_MIN = 5


def singular(w):
    """`claps` -> `clap`, `808s` -> `808`, `basses` -> `bass`; `bass` and short words stay."""
    if len(w) > 4 and w.endswith(("sses", "shes", "ches", "xes")):
        return w[:-2]
    return w[:-1] if len(w) > 3 and w.endswith("s") and not w.endswith("ss") else w


def typed_types(t):
    """The words of a type argument as they were typed, each without its plural ending:
    `claps, open-hat` -> clap, open, hat."""
    if t is None:
        return []
    items = t if isinstance(t, (list, tuple, set)) else re.split(r"[,\s]+", str(t))
    return [singular(p) for x in items for p in re.split(r"[_\-\s]+", x.strip().lower()) if p]


def named_for_type(rec, typed):
    """The sample's own id or name says the type that was asked: one of its words is a type word
    of the search, or a word of the sample's own type. A clap that is only called `snap` got its
    type from another word, so it doesn't. Words are runs of letters or of digits (`Kick01` is
    `kick` and `01`), each without its plural ending."""
    words = {singular(w) for w in re.findall(r"[a-z]+|[0-9]+", rec["id"].lower() + " " + rec["name"].lower())}
    if any(w in words for w in typed):
        return True
    return any(singular(p) in words for p in str(rec.get("type") or "").split("_") if p)


def usual_lengths(data, types):
    """{(type, kind): the middle length in seconds} of the samples of these types in the whole
    index. A type and kind with too few samples to judge by is left out."""
    by = {}
    for rec in data["samples"].values():
        if rec["kind"] != "instrument" and rec["type"] in types:
            by.setdefault((rec["type"], rec["kind"]), []).append(measured(rec, "length_s") or 0.0)
    out = {}
    for k, v in by.items():
        if len(v) >= USUAL_LENGTH_MIN:
            v.sort()
            n = len(v)
            out[k] = v[n // 2] if n % 2 else (v[n // 2 - 1] + v[n // 2]) / 2
    return out


def length_level(rec, usual):
    """0: a usual length for its type, 1: long, 2: far too long."""
    med = usual.get((rec["type"], rec["kind"]))
    if not med or med <= 0:
        return 0
    ln = measured(rec, "length_s") or 0.0
    return 2 if ln > FAR_TIMES * med else 1 if ln > LONG_TIMES * med else 0


def read_words(words):
    """Search words, in order, as terms: ("name", word) is looked for in names and tags;
    ("ask", text, what it asks, word) is compared with the measurements. `word` is the describing
    word itself, or None for two words that describe together."""
    terms = []
    i = 0
    while i < len(words):
        w = words[i]
        nxt = words[i + 1] if i + 1 < len(words) else None
        pair = None
        if nxt == "attack":
            pair = "soft" if w in SLOW_WORDS else "punchy" if w in FAST_WORDS else None
        elif nxt in TAIL_WORDS:
            pair = "long_tail" if w in SLOW_WORDS else "tight" if w in FAST_WORDS else None
        if pair:
            terms.append(("ask", f"{w} {nxt}", pair, None))
            i += 2
            continue
        terms.append(("ask", w, DESCRIBING[w], w) if w in DESCRIBING else ("name", w))
        i += 1
    return terms


def measured(rec, field):
    """One measurement of a record, or None when it has none."""
    m = rec.get("m")
    v = (m.get(field) if isinstance(m, dict) else None) if field in ("attack_s", "flatness") else rec.get(field)
    if isinstance(v, bool) or not isinstance(v, (int, float)) or v != v:
        return None
    return v


def describe_level(rec, ask):
    """How a sample's measurements fit what a describing word asks: 1 they do, 0.5 partly,
    0 they don't. None when the sample has no such measurement."""
    field, way, full, part = ASK_RULES[ask]
    v = measured(rec, field)
    if v is None:
        return None
    if way == "min":
        return 1.0 if v >= full else 0.5 if v >= part else 0.0
    return 1.0 if v <= full else 0.5 if v <= part else 0.0


def in_range(v, lo, hi):
    """A measurement is inside the asked range. A sample with no measurement is outside any."""
    if lo is None and hi is None:
        return True
    return v is not None and (lo is None or v >= lo) and (hi is None or v <= hi)


def term_level(rec, hay, term):
    """How a record fits one search term, 0 to 1. A name word is in the names or it isn't. A
    describing word is read from the measurement; the word in the sample's own tags counts for
    half when the measurement says no, and fully when there is no measurement."""
    if term[0] == "name":
        return 1.0 if term[1] in hay else 0.0
    _, _, ask, word = term
    lv = describe_level(rec, ask)
    named = word is not None and word in rec["tags"]
    if lv is None:
        return 1.0 if named else 0.0
    return 0.5 if lv == 0.0 and named else lv


def thirds(values):
    """Which third of the values each one is in: 0 the lowest third, 2 the highest. Equal values
    are in the same third. A missing value (None) counts as the middle third."""
    known = sorted(v for v in values if v is not None)
    return [1 if v is None else bisect.bisect_left(known, v) * 3 // len(known) for v in values]


def place_of(a, b):
    """The place in a round of nine for a result in third `a` of one measurement and third `b` of
    another. Neighbours in the round differ in both."""
    return a + 3 * ((b + 3 - a) % 3)


def spread_order(items, places):
    """The order to show results that fit equally, as indexes into `items` ((group, place, id)).
    Groups take turns, the biggest first, then by name. Inside a group the sounds (`place`, 0 to
    `places` - 1) take turns, and each group starts at a different one. Nothing is random.
    editor/model/src/spread.rs has the same rules."""
    groups = {}
    for i, it in enumerate(items):
        groups.setdefault(it[0], []).append(i)
    out = []
    for j, (_, members) in enumerate(sorted(groups.items(), key=lambda kv: (-len(kv[1]), kv[0]))):
        members.sort(key=lambda i: (items[i][1], items[i][2]))
        turns = []
        before = 0
        for n, i in enumerate(members):
            before = before + 1 if n > 0 and items[members[n - 1]][1] == items[i][1] else 0
            turns.append((before, (items[i][1] % places + places - j % places) % places, i))
        turns.sort()
        out += [(turn, j, i) for turn, (_, _, i) in enumerate(turns)]
    out.sort()
    return [i for _, _, i in out]


def spread_rows(rows):
    """Rows with the same score, in the order to show them: the packs take turns, and so do dark
    and bright, short and long samples."""
    if len(rows) < 3:
        return rows
    hz = thirds([measured(r, "centroid_hz") for r in rows])
    ln = thirds([measured(r, "length_s") for r in rows])
    items = [(r["pack"], place_of(hz[i], ln[i]), r["id"]) for i, r in enumerate(rows)]
    return [rows[i] for i in spread_order(items, 9)]


def search(type=None, key=None, bpm=None, length_max=None, kind=None, pack=None, bright=None, words=None,
           limit=20, length_min=None, index=None, include_restricted=False, attack_max=None, attack_min=None,
           tail_max=None, tail_min=None, page=1):
    """Samples that fit: {"rows": one page of them, "total": how many fit, "unused": the words
    left out}. Each row is a copy of the record plus `attack_s`, `score`, `tune` (semitones to move
    a one-shot to the asked key) and `note`.

    type    a type name, alias (hat, vox, drums) or a list
    key     F, Fm, "F minor". Same root, the relative major or minor, or (one-shots) any note to tune
    bpm     120, "130-150" or (130, 150). Half and double time count and rank lower
    kind    loop | one_shot | instrument
    pack    part of a pack name
    bright  bright | dark | mid, "lo-hi" Hz or a minimum Hz
    length_max, length_min, attack_max, attack_min, tail_max, tail_min   seconds
    words   words that must appear in the tags, name or id. A describing word (DESCRIBING) is
            compared with the measurements instead. A word that fits no sample is left out and
            returned in "unused"
    limit   rows of a page (0: all); page   the page, from 1

    The order: the best fit first (key, tempo, the described sound, words that are tags). When a
    type is asked, a sample whose own name says the type fits better than one that got the type
    from another word, and a sample far longer than is usual for its type fits less (not when the
    search has a length filter or a length word). Rows that fit equally are spread, so the packs
    take turns and so do dark and bright, short and long samples. The same search always gives the
    same order. Libraries marked ai_ok=false in assets.lock.json are left out unless `pack` names
    them."""
    data = index or _index()
    types = resolve_types(type)
    kind = KIND_WORDS.get(str(kind).lower(), kind) if kind else None
    q = parse_key_query(key) if key else None
    br = parse_bpm_query(bpm)
    wl = [w.lower() for w in (words.split() if isinstance(words, str) else (words or []))]
    terms = read_words(wl)
    typed = typed_types(type) if types is not None else []
    about_length = (length_max is not None or length_min is not None
                    or any(t[0] == "ask" and ASK_RULES[t[2]][0] == "length_s" for t in terms))
    usual = usual_lengths(data, types) if types is not None and not about_length else {}
    base = []
    for rec in data["samples"].values():
        if kind and rec["kind"] != kind:
            continue
        if types is not None and rec["type"] not in types:
            continue
        if pack and pack.lower() not in rec["pack"].lower():
            continue
        if not rec.get("ai_ok", True) and not include_restricted and not (pack and pack.lower() in rec["pack"].lower()):
            continue
        if rec["kind"] != "instrument":
            if length_max is not None and rec["length_s"] > length_max:
                continue
            if length_min is not None and rec["length_s"] < length_min:
                continue
            if not bright_filter(rec, bright):
                continue
            if not (in_range(measured(rec, "attack_s"), attack_min, attack_max)
                    and in_range(measured(rec, "tail_s"), tail_min, tail_max)):
                continue
        elif any(x is not None for x in (length_max, length_min, bright, attack_max, attack_min, tail_max, tail_min)):
            continue
        hay = ""
        if terms:
            hay = " ".join(rec["tags"]) + " " + rec["name"].lower() + " " + rec["id"].lower() + " " + (rec.get("use") or "").lower()
        base.append((rec, hay))
    # a word that fits no sample is left out and reported
    used = [t for t in terms if any(term_level(rec, hay, t) > 0 for rec, hay in base)]
    unused = [t[1] for t in terms if t not in used]
    if unused and not used and types is None:
        return {"rows": [], "total": 0, "unused": unused}
    names = [t[1] for t in used if t[0] == "name"]
    out = []
    for rec, hay in base:
        levels = []
        for t in used:
            lv = term_level(rec, hay, t)
            if lv <= 0:
                break
            if t[0] == "ask":
                levels.append(lv)
        else:
            score = 1.0
            tune, notes = None, []
            if rec["kind"] == "instrument":
                score -= 0.6
            if q:
                ks, tune, kn = key_score(rec, *q)
                if ks <= 0:
                    continue
                score += ks * 1.5
                if kn:
                    notes.append(kn)
            if br:
                bs, bn = bpm_score(rec, *br)
                if bs <= 0:
                    continue
                score += bs * 1.5
                if bn:
                    notes.append(bn)
            score += TYPE_SOURCE_BONUS.get(rec.get("type_source"), 0.0)
            if q and rec.get("key_source") in ("name", "folder"):
                score += KEY_FROM_NAME_BONUS
            # the words that are its tags, and the asked type when its own name says it
            n_named = len(names) + (1 if types is not None else 0)
            if n_named:
                hits = sum(1 for w in names if w in rec["tags"])
                if types is not None and named_for_type(rec, typed):
                    hits += 1
                score += 0.3 * hits / n_named
            if levels:
                score += 0.3 * sum(levels) / len(levels)
            far = length_level(rec, usual)
            if far:
                score -= FAR_LESS if far == 2 else LONG_LESS
            r = dict(rec)
            r.pop("m", None)
            r.update({"attack_s": measured(rec, "attack_s"), "score": round(score, 3), "tune": tune, "note": ", ".join(notes)})
            out.append(r)
    out.sort(key=lambda r: (-r["score"], r["id"]))
    rows = []
    i = 0
    while i < len(out):
        j = i
        while j < len(out) and out[j]["score"] == out[i]["score"]:
            j += 1
        rows += spread_rows(out[i:j])
        i = j
    total = len(rows)
    if limit and limit > 0:
        rows = rows[(page - 1) * limit:page * limit]
    return {"rows": rows, "total": total, "unused": unused}


def find(type=None, key=None, bpm=None, length_max=None, kind=None, pack=None, bright=None, words=None,
         limit=20, length_min=None, index=None, include_restricted=False, attack_max=None, attack_min=None,
         tail_max=None, tail_min=None, page=1):
    """One page of the samples that fit, best fit first: the rows of `search`, which says what
    each argument is and how the rows are ordered."""
    return search(type=type, key=key, bpm=bpm, length_max=length_max, kind=kind, pack=pack, bright=bright, words=words,
                  limit=limit, length_min=length_min, index=index, include_restricted=include_restricted,
                  attack_max=attack_max, attack_min=attack_min, tail_max=tail_max, tail_min=tail_min, page=page)["rows"]


# -------------------------------------------------------------------------------------------- CLI

def table(rows, show_tune=False):
    if not rows:
        return "(no match)"
    head = ["id", "kind", "type", "bpm", "key", "len", "attack", "tail", "peak", "hz", "tags"]
    if show_tune:
        head.insert(5, "tune")
    lines = []
    for r in rows:
        if r["kind"] == "instrument":
            vals = [r["id"], "instr", r.get("type") or "-", "-", "-", "-", "-", "-", "-", "-",
                    f'{r.get("engine")} {r.get("range")} {" ".join(r["tags"][:3])}']
            if show_tune:
                vals.insert(5, "-")
        else:
            bpm = "-" if not r.get("bpm") else f'{r["bpm"]:g}' + ("*" if r.get("bpm_source") == "measured" else "")
            key = "-" if not r.get("key") else r["key"] + ("*" if str(r.get("key_source", "")).startswith("measured") else "")
            if r.get("root_note") and r["kind"] == "one_shot":
                key += f'({r["root_note"]})'
            attack, tail = r.get("attack_s"), r.get("tail_s")
            vals = [r["id"], "loop" if r["kind"] == "loop" else "shot", r["type"], bpm, key,
                    f'{r["length_s"]:.2f}', "-" if attack is None else f"{attack:.3f}", "-" if tail is None else f"{tail:.2f}",
                    f'{r["peak_db"] + 0:.1f}'.replace("-0.0", "0.0"), f'{r.get("centroid_hz") or 0:.0f}',
                    " ".join(r["tags"][:4])]
            if show_tune:
                vals.insert(5, "-" if r.get("tune") is None else f'{r["tune"]:+d}')
        lines.append(vals)
    w = [max(len(str(x)) for x in col) for col in zip(head, *lines)]
    fmt = "  ".join(f"{{:<{x}}}" for x in w)
    return "\n".join([fmt.format(*head)] + [fmt.format(*[str(v) for v in ln]) for ln in lines]) + \
        "\n(* = measured, not from the name)"


def parse_cli_query(args):
    """['808', 'key=F', 'length<2', 'attack<0.02', 'tail>1', 'loop', 'type=choir', 'page=2'] -> kwargs
    for find() and search()."""
    kw = {"type": None, "words": []}
    types = []
    for a in args:
        m = re.fullmatch(r"(length|len|attack|tail)\s*([<>])=?\s*([\d.]+)s?", a)
        if m:
            what = "length" if m.group(1) == "len" else m.group(1)
            kw[what + ("_max" if m.group(2) == "<" else "_min")] = float(m.group(3))
            continue
        m = re.fullmatch(r"(\w+)=(.*)", a)
        if m:
            k, v = m.group(1).lower(), m.group(2)
            if k in ("type", "t"):
                types.append(v)
            elif k in ("key", "bpm", "pack", "kind", "bright"):
                kw[k] = v
            elif k in ("limit", "n"):
                kw["limit"] = int(v)
            elif k == "page":
                if not re.fullmatch(r"[0-9]{1,9}", v) or int(v) < 1:
                    raise ValueError(f"page={v}: use a number from 1")
                kw["page"] = int(v)
            elif k in ("length", "len", "attack", "tail"):
                kw[("length" if k == "len" else k) + "_max"] = float(v.rstrip("s"))
            elif k in ("words", "word"):
                kw["words"] += v.replace(",", " ").split()
            else:
                raise ValueError(f"unknown option '{k}'")
            continue
        low = a.lower()
        if low in KIND_WORDS and "kind" not in kw:
            kw["kind"] = KIND_WORDS[low]
        elif low.replace("-", "_") in TYPES or low in TYPE_ALIASES:
            types.append(low)
        else:
            kw["words"].append(a)
    if types:
        kw["type"] = ",".join(types)
    return kw


def summary(data=None, out=print):
    data = data or _index()
    recs = list(data["samples"].values())
    smp = [r for r in recs if r["kind"] != "instrument"]
    out(f"index built {data['built']}: {len(smp)} samples, {len(recs) - len(smp)} instruments, "
        f"{len(data.get('errors', {}))} unreadable, {data.get('demos_skipped', 0)} demo files skipped")
    for title, field in (("per pack", "pack"), ("per type", "type"), ("per kind", "kind")):
        c = {}
        for r in recs:
            c[r.get(field)] = c.get(r.get(field), 0) + 1
        out(f"{title}: " + ", ".join(f"{k}={v}" for k, v in sorted(c.items(), key=lambda kv: (-kv[1], str(kv[0])))))
    for field, srcf, label in (("bpm", "bpm_source", "bpm"), ("key", "key_source", "key")):
        have = [r for r in smp if r.get(field)]
        c = {}
        for r in have:
            c[r.get(srcf)] = c.get(r.get(srcf), 0) + 1
        out(f"{label}: {len(have)} of {len(smp)} have one; by source: " + ", ".join(f"{k}={v}" for k, v in sorted(c.items(), key=lambda kv: -kv[1])))
    c = {}
    for r in smp:
        c[r.get("type_source")] = c.get(r.get("type_source"), 0) + 1
    out("type source: " + ", ".join(f"{k}={v}" for k, v in sorted(c.items(), key=lambda kv: -kv[1])))
    out("skipped libraries: " + "; ".join(f"{k} ({v})" for k, v in data.get("skipped_libs", {}).items()))


def main(argv):
    if not argv or argv[0] in ("-h", "--help", "help"):
        print(__doc__)
        return 0
    cmd, rest = argv[0], argv[1:]
    if cmd == "index":
        w = None
        if "--workers" in rest:
            w = int(rest[rest.index("--workers") + 1])
        build_index(workers=w, full="--full" in rest)
        return 0
    if cmd == "find":
        try:
            kw = parse_cli_query(rest)
            got = search(**kw)
        except (ValueError, FileNotFoundError) as e:
            print(f"error: {e}")
            return 2
        print(table(got["rows"], show_tune=bool(kw.get("key"))))
        print(f'{len(got["rows"])} of {got["total"]} that fit')
        if got["unused"]:
            print("No name and no measurement matched: " + ", ".join(got["unused"]))
        return 0
    if cmd == "show":
        r = get(rest[0]) if rest else None
        if not r:
            print("no such id")
            return 2
        r = {k: v for k, v in r.items() if k != "m"}
        for k, v in r.items():
            print(f"{k}: {v}")
        return 0
    if cmd == "summary":
        summary()
        return 0
    print(f"unknown command '{cmd}'")
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
