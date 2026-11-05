"""Auto-tamer: read a song's spike report and propose mix-file changes that fix each spike.

    D:\\New folder\\tools\\music\\venv\\Scripts\\python.exe tools/music/tamer.py theme_b_lobby
    ... tamer.py theme_b_lobby --write             # also write tools/music/mixes/<song>.json
    ... tamer.py theme_b_lobby --rounds 3          # write, remix (--mix-only, with stems), check, repeat

It reads reports/music/<song>/<song>_spikes.json, which needs a render with MUSIC_STEMS=1 (the
culprit tracks come from the stems). For each flagged window it proposes, for the loudest track:

- presence band (2-6 kHz) and momentary loudness: a volume ride on that track over the bar of
  the spike, deep enough to bring the window 1 dB under the WARN line (worked out from the
  track's share of the band or of the loudness), at most 6 dB per round;
- presence band: the track's presence tamer (a dynamic EQ cut on 2-6 kHz), once per track. In
  the round that adds it, rides are half depth, because the tamer does part of the work;
- sudden entrances: a short fade-in where the track comes in (from -9 dB over 2 beats).

It only writes the mix file; the song file and its notes are never touched. Rides it wrote before
are deepened instead of stacked. Every change carries a "why" note naming the spike.
"""
from __future__ import annotations

import json
import math
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check  # noqa: E402
import mix as mixm  # noqa: E402
from paths import REPORTS  # noqa: E402

TAME = {"above_db": 3, "ratio": 3, "max_cut_db": 6}
MAX_RIDE_DB = 6.0       # deepest ride added in one round
MAX_TOTAL_DB = 12.0     # deepest a ride may become over several rounds
MARGIN = 1.0            # aim this far under the WARN line
MIN_SHARE = 0.4         # the top track must carry this share of the spike, or the tamer leaves it


def _cut_for(reduction_db, share):
    """dB to turn one track down so a window whose energy is `share` that track drops by reduction_db."""
    rest = 1.0 - share
    target = 10 ** (-reduction_db / 10)
    if target <= rest + 1e-9:
        return MAX_RIDE_DB
    return -10 * math.log10((target - rest) / share)


def _bar_range(e, bpb, bpm):
    """(part, first bar, end bar) covering the bar(s) of the spike's loudest 400 ms window."""
    bar = e["bar"]
    end_beat = (e["beat"] - 1) + 0.2 * bpm / 60.0       # the window runs 0.2 s past its centre
    return ("intro" if e["where"] == "intro" else "loop"), bar, bar + 1 + (1 if end_beat >= bpb else 0)


def _pos(part, bar):
    return f"{'intro ' if part == 'intro' else ''}{bar}:1"


def _parse_range(r):
    """["intro 3:1", "5:1"] -> (part, 3, 5), or None for rides that don't start and end on bar lines."""
    try:
        (pa, a), (pb, b) = [(("intro", x.split()[1]) if x.startswith("intro ") else ("loop", x)) for x in r]
        if pa != pb or not a.endswith(":1") or not b.endswith(":1"):
            return None
        return pa, int(a[:-2]), int(b[:-2])
    except (ValueError, IndexError, AttributeError):
        return None


def _merge(ranges):
    """[(part, a, b, cut, why)] -> overlapping or touching ranges merged (deepest cut kept)."""
    out = []
    for r in sorted(ranges):
        if out and out[-1][0] == r[0] and r[1] <= out[-1][2]:
            p, a, b, cut, why = out[-1]
            out[-1] = (p, a, max(b, r[2]), max(cut, r[3]), why if cut >= r[3] else r[4])
        else:
            out.append(r)
    return out


def propose(song, spikes, mix):
    """-> (new mix dict, [(track, text)] lines, [notes]). mix: the current mix file (or {})."""
    new = json.loads(json.dumps(mix or {}))
    tracks = new.setdefault("tracks", {})
    lines, notes = {}, []
    bpb, bpm = song.beats_per_bar, song.bpm
    tamed_now = set()
    rides = {}   # track -> [(part, first bar, end bar, cut, why)]
    if not spikes.get("stems"):
        notes.append("the spike report has no culprit tracks: render with MUSIC_STEMS=1 first")
        return new, lines, notes
    plan = (("presence", check.PRESENCE_WARN_DB, "band_share", "presence"),
            ("momentary", check.MOMENTARY_WARN_LU, "loudness_share", "momentary"))
    for key, warn, share_key, label in plan:
        for e in spikes.get(key, {}).get("events", []):
            if e["status"] == "PASS" or not e.get("culprits"):
                continue
            c = e["culprits"][0]
            if c[share_key] < MIN_SHARE:
                notes.append(f"{label} {e['status']} {e['excess']:+.1f} at {e['label']}: no single track carries it "
                             f"({c['track']} {c[share_key]:.0%}); left alone")
                continue
            name = c["track"]
            if name not in [t.name for t in song.tracks]:
                notes.append(f"{label} at {e['label']}: top part is '{name}' (a reverb return); left alone")
                continue
            ts = tracks.setdefault(name, {})
            if key == "presence" and "tame" not in ts:
                ts["tame"] = dict(TAME, why="auto-tamer: presence spikes")
                tamed_now.add(name)
                lines.setdefault(name, []).append((f"add presence tamer: 2-6 kHz, {TAME['above_db']} dB over the part's typical level, "
                                    f"ratio {TAME['ratio']}, at most {TAME['max_cut_db']} dB"))
            cut = _cut_for(e["excess"] - (warn - MARGIN), c[share_key])
            if name in tamed_now:
                cut /= 2
            cut = min(MAX_RIDE_DB, max(0.5, round(cut * 2) / 2))
            part, a, b = _bar_range(e, bpb, bpm)
            why = f"auto-tamer: {label} {e['status']} {e['excess']:+.1f} at {e['label'].split(',')[0]} ({name} {c[share_key]:.0%})"
            rides.setdefault(name, []).append((part, a, b, cut, why))
    for e in spikes.get("entrances", {}).get("events", []):
        if e["status"] == "PASS" or not e.get("culprits"):
            continue
        c = max(e["culprits"], key=lambda q: q.get("rise_share", 0))
        name = c["track"]
        if name not in [t.name for t in song.tracks]:
            continue
        pre = "intro " if e["where"] == "intro" else ""
        at = f"{pre}{e['bar']}:{max(1, math.floor(e['beat']))}"
        vol = tracks.setdefault(name, {}).setdefault("volume", [])
        if not any(v.get("fade_in") == at for v in vol):
            vol.append({"fade_in": at, "len": "2 beats", "from_db": -9,
                        "why": f"auto-tamer: entrance {e['status']} {e['excess']:+.1f} at {e['label'].split(',')[0]}"})
            lines.setdefault(name, []).append((f"fade in at {at} from -9 dB over 2 beats   (entrance {e['excess']:+.1f} LU at {e['label']})"))
    for name, rs in sorted(rides.items()):
        vol = tracks.setdefault(name, {}).setdefault("volume", [])
        for part, a, b, cut, why in _merge(rs):
            old = None
            for v in vol:   # a ride this tool wrote before that overlaps: widen and deepen it
                r = _parse_range(v.get("ride", [])) if str(v.get("why", "")).startswith("auto-tamer") else None
                if r and r[0] == part and r[1] <= b and a <= r[2]:
                    old, a, b = v, min(a, r[1]), max(b, r[2])
                    break
            rng = [_pos(part, a), _pos(part, b)]
            if old is not None:
                total = max(-MAX_TOTAL_DB, old["db"] - cut)
                if total == old["db"]:
                    notes.append(f"{name} {rng[0]} to {rng[1]}: ride already at -{MAX_TOTAL_DB:g} dB; left alone")
                    continue
                lines.setdefault(name, []).append(f"deepen ride {rng[0]} to {rng[1]}: {old['db']:g} -> {total:g} dB   ({why[12:]})")
                old.update(ride=rng, db=total, why=why)
            else:
                vol.append({"ride": rng, "db": -cut, "ramp": "1 beat", "why": why})
                lines.setdefault(name, []).append(f"ride -{cut:g} dB from {rng[0]} to {rng[1]} (1-beat ramps)   ({why[12:]})")
    for name in list(tracks):
        if not tracks[name]:
            del tracks[name]
    return new, lines, notes


def dump(m):
    """Mix file JSON: one automation item or EQ band per line."""
    def compact(v):
        return json.dumps(v, ensure_ascii=False)

    out = ["{"]
    keys = list(m)
    for i, k in enumerate(keys):
        end = "," if i < len(keys) - 1 else ""
        v = m[k]
        if k == "tracks" and isinstance(v, dict):
            out.append(f'  "tracks": {{')
            names = list(v)
            for j, name in enumerate(names):
                out.append(f"    {compact(name)}: {{")
                items = list(v[name].items())
                for q, (tk, tv) in enumerate(items):
                    e2 = "," if q < len(items) - 1 else ""
                    if isinstance(tv, list) and tv and isinstance(tv[0], dict):
                        out.append(f"      {compact(tk)}: [")
                        out += [f"        {compact(it)}" + ("," if r < len(tv) - 1 else "") for r, it in enumerate(tv)]
                        out.append(f"      ]{e2}")
                    else:
                        out.append(f"      {compact(tk)}: {compact(tv)}{e2}")
                out.append("    }" + ("," if j < len(names) - 1 else ""))
            out.append("  }" + end)
        else:
            out.append(f"  {compact(k)}: {compact(v)}{end}")
    out.append("}")
    return "\n".join(out) + "\n"


def run_once(name, write):
    import render
    song = render.load_song(name)
    sp_path = REPORTS / song.name / f"{song.name}_spikes.json"
    if not sp_path.exists():
        print(f"no spike report at {sp_path}: render the song with MUSIC_STEMS=1 first")
        return None
    spikes = json.loads(sp_path.read_text(encoding="utf-8"))
    counts = {"FAIL": 0, "WARN": 0}
    for key in ("momentary", "presence", "entrances"):
        for e in spikes.get(key, {}).get("events", []):
            counts[e["status"]] = counts.get(e["status"], 0) + 1
    cur = mixm.load(song.name) or {}
    new, lines, notes = propose(song, spikes, cur)
    print(f"{song.name}: {counts['FAIL']} FAIL, {counts['WARN']} WARN spike events in {sp_path.name}")
    for track, texts in lines.items():
        print(track)
        for text in texts:
            print(f"  {text}")
    for n in notes:
        print(f"note: {n}")
    if not lines:
        print("no changes to propose")
    if write and lines:
        mixm.MIXES.mkdir(parents=True, exist_ok=True)
        mixm.mix_path(song.name).write_text(dump(new), encoding="utf-8")
        print(f"wrote {mixm.mix_path(song.name)}")
    return len(lines)


def main():
    args = sys.argv[1:]
    if not args or args[0].startswith("-"):
        print(__doc__)
        return 2
    name = args[0]
    rounds = int(args[args.index("--rounds") + 1]) if "--rounds" in args else 0
    if not rounds:
        run_once(name, "--write" in args)
        return 0
    import render
    os.environ["MUSIC_STEMS"] = "1"
    for r in range(1, rounds + 1):
        print(f"--- round {r}")
        changed = run_once(name, True)
        if not changed:
            break
        render.render_one(name, mix_only=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
