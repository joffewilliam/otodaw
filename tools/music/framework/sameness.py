"""Sameness check: a song's fingerprint against the fingerprints of earlier songs.

    fp = fingerprint(song, rolls, specs)
    check(rep, fp, store_path)          # store_path: tools/music/songs/fingerprints.json

Flag only. Nothing is re-rolled or changed (user's decision): a song that is too close to an earlier
one gets a WARN in the report that names the closest earlier song and what matched. check() then
adds the new fingerprint to the store, flagged or not. A song with the same name as a stored one
replaces it (a re-render is not "an earlier song"). The store is written atomically (temp file in
the same folder, then os.replace) under a lock file, so two renders at once can't corrupt it or
lose each other's entry. An unreadable store is left alone: WARN, nothing appended.

What the fingerprint holds (all JSON values):
  tempo      song.bpm
  key        song.key ("F minor") -> tonic pitch class and mode
  chords     song.chords symbols in order, repeats collapsed, and the same as degrees from the key's
             tonic ("0:0-3-7" = tonic minor triad), so a transposed progression is the same
  hook       the hook part's first HOOK_NOTES notes (highest note where several start together):
             semitone intervals between notes, and gaps between starts in twelfths of a beat (a
             twelfth holds both 16ths and triplets). The part is rolls["hook"]["part"] if given,
             else the first track with role "melody", else the first track named hook or lead.
  drums      per piece (kick, snare, hat, tom, cymbal, perc) the steps of the bar (12 per beat)
             that are hit in at least DRUM_HIT_ODDS of the bars where that piece plays, as a string
             ("x" = hit). A piece is named by its track name if that has kick, snare, clap, hat,
             tom, cymbal, crash or ride in it, else by the General MIDI pitch of each note.
  sounds     per instrument in specs: every number and text in its spec, flattened
             ("params.cutoff": 0.41), without the description fields in SKIP_KEYS
  register   median, lowest and highest pitch of the hook part

When two songs are "close" per field:
  tempo      within 1 BPM.
  key        same tonic and mode.
  chords     the degree sequences are at least 0.9 alike (difflib ratio). Skipped when either song
             has fewer than 2 different chords (single-note harmony says nothing).
  hook       interval sequences at least 0.8 alike and gap sequences at least 0.8 alike
             (difflib ratio). Skipped when either hook has fewer than 4 notes.
  drums      mean over the pieces either song plays of |steps in both| / |steps in either|
             (a piece only one song plays counts 0) is at least 0.85.
  sounds     a sound matches an earlier song's sound when all its text values are equal and at
             least 80 % of the numbers they share (at least 3) are within 3 % of the larger one
             (or 0.005). The field is close when at least half of the new song's sounds that have
             3 or more numbers match. Skipped when no sound has 3 numbers.
  register   hook median pitch within 3 semitones.

A song is too close to an earlier one when the weights of its close fields add up to TOO_CLOSE (6)
or more. Weights: hook 3, sounds 3, drums 2, chords 2, tempo 1, key 1, register 1 (13 in all).
So tempo + key + register alone (3) never flags: riddim sits in 140-150 BPM and a few minor keys
anyway. The strong fields, hook and sounds, flag a song together (6), or one of them with the
drums or chords. Skipped fields count nothing. The closest earlier song is the one with the highest
weight; ties go to the higher mean field similarity. The report line is a WARN when that weight is
TOO_CLOSE or more, else a PASS that still names the closest song.
"""
from __future__ import annotations

import difflib
import json
import os
import re
import statistics
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

HOOK_NOTES = 16
DRUM_HIT_ODDS = 0.3
TWELFTHS = 12                      # grid steps per beat
WEIGHTS = {"hook": 3, "sounds": 3, "drums": 2, "chords": 2, "tempo": 1, "key": 1, "register": 1}
TOO_CLOSE = 6
TEMPO_BPM = 1.0
CHORDS_RATIO, HOOK_RATIO, DRUMS_JACCARD = 0.9, 0.8, 0.85
SOUND_MATCH_SHARE, SOUND_REL_TOL, SOUND_ABS_TOL, SOUND_MIN_NUMBERS = 0.8, 0.03, 0.005, 3
REGISTER_SEMITONES = 3
SKIP_KEYS = {"licence", "use", "_doc", "tune_cents", "fine_tune_cents", "test_note", "range", "doc", "notes"}
NOTE_PC = {"C": 0, "D": 2, "E": 4, "F": 5, "G": 7, "A": 9, "B": 11}
PIECE_WORDS = [("kick", "kick"), ("snare", "snare"), ("clap", "snare"), ("hat", "hat"), ("tom", "tom"),
               ("cymbal", "cymbal"), ("crash", "cymbal"), ("ride", "cymbal")]


# ---------------------------------------------------------------- fingerprint
def _pc(name):
    m = re.fullmatch(r"\s*([A-Ga-g])([#b]*)", name or "")
    return None if not m else (NOTE_PC[m.group(1).upper()] + m.group(2).count("#") - m.group(2).count("b")) % 12


def parse_key(text):
    """'F minor' -> {'name', 'tonic': 5, 'mode': 'minor'}; unparseable -> tonic None."""
    parts = (text or "").split()
    tonic = _pc(parts[0]) if parts else None
    mode = parts[1].lower() if len(parts) > 1 else ""
    return {"name": text or "", "tonic": tonic, "mode": mode}


def _chord_degree(sym, tonic):
    try:
        from compose import parse_chord
        root, iv, _ = parse_chord(sym)
        rel = (root - (tonic or 0)) % 12
        return f"{rel}:{'-'.join(str(i) for i in iv)}"
    except Exception:
        return "?" + str(sym)


def _flat(obj, prefix=""):
    out = {}
    if isinstance(obj, dict):
        for k, v in obj.items():
            if k in SKIP_KEYS:
                continue
            out.update(_flat(v, f"{prefix}{k}."))
    elif isinstance(obj, (list, tuple)):
        for i, v in enumerate(obj):
            out.update(_flat(v, f"{prefix}{i}."))
    elif obj is not None:
        out[prefix[:-1]] = obj if isinstance(obj, str) else (obj if isinstance(obj, bool) else float(obj))
    return out


def _piece_of_pitch(p):
    if p in (35, 36):
        return "kick"
    if p in (37, 38, 39, 40):
        return "snare"
    if p in (42, 44, 46):
        return "hat"
    if p in (41, 43, 45, 47, 48, 50):
        return "tom"
    if p in (49, 51, 52, 53, 55, 57, 59):
        return "cymbal"
    return "perc"


def _drum_pieces(song):
    pieces = {}
    for t in song.tracks:
        if t.role != "drums":
            continue
        word = next((piece for w, piece in PIECE_WORDS if w in t.name.lower()), None)
        for x in t.notes:
            pieces.setdefault(word or _piece_of_pitch(x.pitch), []).append(x)
    return pieces


def _drum_grid(notes, bpb):
    steps = int(round(bpb * TWELFTHS))
    per_bar = {}
    for x in notes:
        bar = int(x.start // bpb + 1e-9)
        pos = int(round((x.start - bar * bpb) * TWELFTHS)) % steps
        per_bar.setdefault(bar, set()).add(pos)
    if not per_bar:
        return ""
    odds = [sum(1 for s in per_bar.values() if p in s) / len(per_bar) for p in range(steps)]
    return "".join("x" if o >= DRUM_HIT_ODDS else "." for o in odds)


def hook_track(song, rolls=None):
    hook = (rolls or {}).get("hook")
    name = hook.get("part") if isinstance(hook, dict) else None
    tracks = [t for t in song.tracks if t.notes]
    if name:
        for t in tracks:
            if t.name == name:
                return t
    for t in tracks:
        if t.role == "melody":
            return t
    return next((t for t in tracks if t.name.lower() in ("hook", "lead")), None)


def _hook_line(track):
    top = {}
    for x in track.notes:
        k = round(x.start * TWELFTHS)
        if k not in top or x.pitch > top[k]:
            top[k] = x.pitch
    ks = sorted(top)[:HOOK_NOTES]
    pitches = [top[k] for k in ks]
    return ([b - a for a, b in zip(pitches, pitches[1:])], [b - a for a, b in zip(ks, ks[1:])], pitches)


def fingerprint(song, rolls=None, specs=None):
    """The JSON-able fingerprint of a compose.Song (see the module docstring)."""
    rolls = rolls or {}
    key = parse_key(getattr(song, "key", "") or rolls.get("key", ""))
    syms = []
    for _, sym, _ in song.chords:
        if not syms or syms[-1] != sym:
            syms.append(sym)
    ht = hook_track(song, rolls)
    hook = {"track": None, "intervals": [], "gaps": []}
    register = None
    if ht is not None:
        iv, gaps, pitches = _hook_line(ht)
        hook = {"track": ht.name, "intervals": iv, "gaps": gaps}
        all_p = [x.pitch for x in ht.notes]
        register = {"median": int(statistics.median(all_p)), "low": min(all_p), "high": max(all_p)}
    bpb = song.beats_per_bar
    return {
        "name": song.name,
        "seed": rolls.get("seed", getattr(song, "seed", None)),
        "genre": rolls.get("genre"),
        "tempo": float(song.bpm),
        "key": key,
        "chords": {"symbols": syms, "degrees": [_chord_degree(s, key["tonic"]) for s in syms]},
        "hook": hook,
        "drums": {p: g for p, g in ((p, _drum_grid(ns, bpb)) for p, ns in sorted(_drum_pieces(song).items())) if g},
        "sounds": {name: _flat(spec) for name, spec in sorted((specs or {}).items())},
        "register": register,
    }


# ---------------------------------------------------------------- comparison
def _ratio(a, b):
    return difflib.SequenceMatcher(None, list(a), list(b), autojunk=False).ratio()


def _numbers_close(a, b):
    return abs(a - b) <= max(SOUND_REL_TOL * max(abs(a), abs(b)), SOUND_ABS_TOL)


def sounds_match(a, b):
    """True when two flattened sounds are the same patch (rule in the module docstring)."""
    shared = [k for k in a if k in b]
    for k in shared:
        if isinstance(a[k], (str, bool)) or isinstance(b[k], (str, bool)):
            if a[k] != b[k]:
                return False
    nums = [k for k in shared if not isinstance(a[k], (str, bool)) and not isinstance(b[k], (str, bool))]
    if len(nums) < SOUND_MIN_NUMBERS:
        return False
    return sum(_numbers_close(a[k], b[k]) for k in nums) / len(nums) >= SOUND_MATCH_SHARE


def _n_numbers(s):
    return sum(1 for v in s.values() if not isinstance(v, (str, bool)))


def compare(new, old):
    """Per field: {"close": True/False/None (None = skipped), "score": 0..1, "text": what matched}.
    Plus "weight" (sum over close fields) and "mean_score"."""
    f = {}
    d = abs(new["tempo"] - old["tempo"])
    f["tempo"] = {"close": d <= TEMPO_BPM, "score": max(0.0, 1 - d / 20), "text": f"{new['tempo']:g} vs {old['tempo']:g} BPM"}
    kn, ko = new["key"], old["key"]
    same = kn["tonic"] is not None and kn["tonic"] == ko["tonic"] and kn["mode"] == ko["mode"]
    f["key"] = {"close": bool(same), "score": 1.0 if same else 0.0, "text": f"{kn['name'] or '?'} vs {ko['name'] or '?'}"}
    dn, do = new["chords"]["degrees"], old["chords"]["degrees"]
    if len(set(dn)) < 2 or len(set(do)) < 2:
        f["chords"] = {"close": None, "score": 0.0, "text": "skipped: fewer than 2 different chords"}
    else:
        r = _ratio(dn, do)
        f["chords"] = {"close": r >= CHORDS_RATIO, "score": r,
                       "text": f"{' '.join(new['chords']['symbols'])} vs {' '.join(old['chords']['symbols'])} ({r:.2f} alike)"}
    hn, ho = new["hook"], old["hook"]
    if len(hn["intervals"]) < HOOK_NOTES and len(hn["intervals"]) < 3 or len(ho["intervals"]) < 3 \
            or len(hn["intervals"]) < 3:
        f["hook"] = {"close": None, "score": 0.0, "text": "skipped: a hook has fewer than 4 notes"}
    else:
        ri, rg = _ratio(hn["intervals"], ho["intervals"]), _ratio(hn["gaps"], ho["gaps"])
        f["hook"] = {"close": ri >= HOOK_RATIO and rg >= HOOK_RATIO, "score": min(ri, rg),
                     "text": f"intervals {ri:.2f} alike, rhythm {rg:.2f} alike"}
    pn, po = new["drums"], old["drums"]
    pieces = sorted(set(pn) | set(po))
    if not pieces:
        f["drums"] = {"close": None, "score": 0.0, "text": "skipped: no drums"}
    else:
        js = []
        for p in pieces:
            a = {i for i, c in enumerate(pn.get(p, "")) if c == "x"}
            b = {i for i, c in enumerate(po.get(p, "")) if c == "x"}
            js.append(len(a & b) / len(a | b) if (a or b) else 1.0 if (p in pn and p in po) else 0.0)
        m = sum(js) / len(js)
        f["drums"] = {"close": m >= DRUMS_JACCARD, "score": m,
                      "text": ", ".join(f"{p} {j:.2f}" for p, j in zip(pieces, js)) + f" (mean {m:.2f})"}
    comparable = {k: v for k, v in new["sounds"].items() if _n_numbers(v) >= SOUND_MIN_NUMBERS}
    if not comparable:
        f["sounds"] = {"close": None, "score": 0.0, "text": "skipped: no sound with 3 drawn numbers"}
    else:
        hits = []
        for k, v in comparable.items():
            other = next((k2 for k2, v2 in old["sounds"].items() if sounds_match(v, v2)), None)
            if other:
                hits.append(f"{k}={other}")
        share = len(hits) / len(comparable)
        f["sounds"] = {"close": bool(hits) and share >= 0.5, "score": share,
                       "text": f"{len(hits)} of {len(comparable)} sounds match" + (": " + ", ".join(hits) if hits else "")}
    rn, ro = new.get("register"), old.get("register")
    if not rn or not ro:
        f["register"] = {"close": None, "score": 0.0, "text": "skipped: no hook part"}
    else:
        dm = abs(rn["median"] - ro["median"])
        f["register"] = {"close": dm <= REGISTER_SEMITONES, "score": max(0.0, 1 - dm / 12),
                         "text": f"median pitch {rn['median']} vs {ro['median']}"}
    weight = sum(WEIGHTS[k] for k, v in f.items() if v["close"])
    scored = [v["score"] for v in f.values() if v["close"] is not None]
    return {"fields": f, "weight": weight, "mean_score": sum(scored) / len(scored) if scored else 0.0}


# ---------------------------------------------------------------- store
class _Lock:
    """Lock file next to the store: O_EXCL create, wait up to 15 s, take over one older than 60 s."""

    def __init__(self, path):
        self.path = Path(str(path) + ".lock")

    def __enter__(self):
        end = time.time() + 15
        while True:
            try:
                fd = os.open(self.path, os.O_CREAT | os.O_EXCL | os.O_WRONLY)
                os.close(fd)
                return self
            except FileExistsError:
                try:
                    if time.time() - self.path.stat().st_mtime > 60:
                        self.path.unlink()
                        continue
                except OSError:
                    pass
                if time.time() > end:
                    raise TimeoutError(f"{self.path} is held by another render")
                time.sleep(0.05)

    def __exit__(self, *exc):
        self.path.unlink(missing_ok=True)


def load_store(store_path):
    p = Path(store_path)
    if not p.exists():
        return {"version": 1, "songs": []}
    data = json.loads(p.read_text(encoding="utf-8"))
    if not isinstance(data, dict) or not isinstance(data.get("songs"), list):
        raise ValueError("expected {\"version\": 1, \"songs\": [...]}")
    return data


def write_store(store_path, data):
    p = Path(store_path)
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_name(p.name + f".{os.getpid()}.tmp")
    try:
        tmp.write_text(json.dumps(data, indent=1) + "\n", encoding="utf-8")
        os.replace(tmp, p)
    finally:
        tmp.unlink(missing_ok=True)


def check(rep, fp, store_path):
    """Compare fp with every earlier fingerprint in the store, add the report line, add fp to the
    store. Returns {"flagged": bool, "closest": name or None, "weight": int, "fields": {...}}."""
    try:
        with _Lock(store_path):
            try:
                data = load_store(store_path)
            except (ValueError, OSError) as e:
                rep.add("WARN", "sameness", f"{store_path} is unreadable ({e}); not compared, not appended")
                return {"flagged": False, "closest": None, "weight": 0, "fields": {}}
            earlier = [s for s in data["songs"] if s.get("name") != fp["name"]]
            best = None
            for old in earlier:
                c = compare(fp, old)
                c["name"] = old.get("name", "?")
                if best is None or (c["weight"], c["mean_score"]) > (best["weight"], best["mean_score"]):
                    best = c
            data["songs"] = earlier + [fp]
            write_store(store_path, data)
    except TimeoutError as e:
        rep.add("WARN", "sameness", f"store busy: {e}; not compared, not appended")
        return {"flagged": False, "closest": None, "weight": 0, "fields": {}}
    if best is None:
        rep.add("PASS", "sameness", f"no earlier songs in {Path(store_path).name}; fingerprint stored")
        return {"flagged": False, "closest": None, "weight": 0, "fields": {}}
    close = [k for k, v in best["fields"].items() if v["close"]]
    flagged = best["weight"] >= TOO_CLOSE
    head = (f"closest earlier song {best['name']}: weight {best['weight']} of {sum(WEIGHTS.values())} "
            f"(flag at {TOO_CLOSE}); close in " + (", ".join(close) if close else "nothing"))
    rep.add("WARN" if flagged else "PASS", "sameness", ("TOO CLOSE, " if flagged else "") + head)
    for k in close:
        rep.note(f"{k}: {best['fields'][k]['text']}")
    return {"flagged": flagged, "closest": best["name"], "weight": best["weight"], "fields": best["fields"]}
