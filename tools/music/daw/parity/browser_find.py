"""Query parity for the editor's browser (editor/core/src/browser/library.rs).

Runs a list of `find` queries through `library.py` and writes what it answers: the parsed query,
the matching ids, scores, tunes and notes in order, how many samples fit and the words left out.
The Rust test (editor/core/tests/browser_parity.rs) runs the same queries and compares.

    python -I tools/music/daw/parity/browser_find.py fixture            write the small test index
    python -I tools/music/daw/parity/browser_find.py run --index <file> --queries <file> --out <file>
    python -I tools/music/daw/parity/browser_find.py small               rewrite small_expected.json

A query is {"name", "args": [...], "mode": "find" | "command", "song_key": "F minor" or null}.
`find` is `library.search(**library.parse_cli_query(args))`. `command` is the `find` command
(`commands.c_find`), which adds the song's key and the 10-row limit.
"""
import argparse
import json
import random
import sys
import types
from pathlib import Path

HERE = Path(__file__).resolve().parent
MUSIC = HERE.parent.parent                              # tools/music
sys.path.insert(0, str(MUSIC))

from daw import library as L                              # noqa: E402

TESTS = HERE.parent.parent.parent.parent / "editor" / "core" / "tests" / "browser"
KEYS_OUT = ["limit", "bpm", "key", "kind", "pack", "bright", "length_max", "length_min",
            "attack_max", "attack_min", "tail_max", "tail_min", "page"]
TABLE_END = "(* = measured, not from the name)"
UNUSED = "No name and no measurement matched: "


def norm_kw(kw):
    out = {"type": kw.get("type"), "words": list(kw.get("words") or [])}
    for k in KEYS_OUT:
        out[k] = kw.get(k)
    return out


def rows_of(rows):
    return [{"id": r["id"], "score": r["score"], "tune": r["tune"], "note": r["note"]} for r in rows]


def run_find(data, args):
    try:
        kw = L.parse_cli_query(args)
    except Exception as e:
        return {"error": str(e)}
    out = {"kw": norm_kw(kw)}
    try:
        got = L.search(index=data, **kw)
        out.update({"rows": rows_of(got["rows"]), "total": got["total"], "unused": got["unused"]})
    except Exception as e:
        out["error"] = str(e)
    return out


def run_command(data, args, song_key):
    from daw import commands
    L._index = lambda: data                              # c_find calls L.search without an index
    s = types.SimpleNamespace(song=types.SimpleNamespace(info=types.SimpleNamespace(key=song_key)) if song_key else None)
    try:
        lines = commands.c_find(s, args)
    except Exception as e:
        return {"error": str(e)}
    # the table is the lines from its head (the second line) to its last line
    rows = [ln.split()[0] for ln in lines[2:lines.index(TABLE_END)]] if TABLE_END in lines else []
    unused = [ln[len(UNUSED):].rsplit(". Say", 1)[0].split(", ") for ln in lines if ln.startswith(UNUSED)]
    return {"head": lines[0], "ids": rows, "dropped": "none in" in lines[0], "unused": unused[0] if unused else [],
            "more": any(ln.startswith("Next rows: ") for ln in lines)}


def run(index, queries):
    data = json.loads(Path(index).read_text(encoding="utf-8"))
    out = []
    for q in queries["queries"]:
        r = run_find(data, q["args"]) if q.get("mode", "find") == "find" else run_command(data, q["args"], q.get("song_key"))
        r["name"] = q["name"]
        out.append(r)
    return {"results": out}


# --------------------------------------------------------------------------------- the fixture

WORDS = ["dirty", "punchy", "dark", "bright", "wide", "clean", "soft", "heavy", "tight", "deep", "warm", "vinyl",
         "analog", "short", "long", "metal", "glass", "choir", "dub", "rave", "tape", "crunch", "airy", "gritty"]
NAMES = ["boom", "snap", "thud", "zing", "crash", "pulse", "swell", "bloom", "shard", "drift", "hum", "glow"]
PCS = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]


def fixture_index():
    """A small invented index with the fields of the real one. Seeded, so it never changes."""
    rnd = random.Random(20261106)
    measures = random.Random(20261110)                   # its own, so the fields above stay as they were
    packs = [("alpha_kit", True), ("beta_loops", True), ("gamma_vox", True), ("delta_restricted", False), ("epsilon_fx", True)]
    recs = {}
    for i in range(420):
        pack, ok = packs[i % len(packs)]
        ty = rnd.choice(L.TYPES)
        loop = ty.endswith("_loop") or rnd.random() < 0.18
        if loop and ty in ("kick", "snare", "clap", "tom"):
            ty = "drum_loop"
        kind = "loop" if loop else "one_shot"
        folder = rnd.choice(["drums", "synths/leads", "fx", "vox", "bass/subs"])
        stem = f"{rnd.choice(NAMES)}_{rnd.choice(WORDS)}_{i:03d}"
        rid = f"{pack}/{folder.replace('/', '/')}/{stem}"
        has_key = rnd.random() < 0.55
        root = rnd.choice(PCS) if has_key else None
        mode = rnd.choice([None, None, "minor", "major"]) if has_key else None
        key = None if root is None else root + ({"minor": "m", "major": ""}.get(mode, ""))
        key_src = rnd.choice(["name", "folder", "measured:yin", "measured:chroma"]) if has_key else None
        has_bpm = loop and rnd.random() < 0.9
        bpm = rnd.choice([70.0, 75.0, 80.0, 87.5, 90.0, 100.0, 120.0, 128.0, 140.0, 150.0, 160.0, 174.0]) if has_bpm else None
        if has_bpm and rnd.random() < 0.2:
            bpm = round(bpm + rnd.random() * 6 - 3, 2)
        length = round(rnd.choice([0.08, 0.15, 0.3, 0.6, 0.9, 1.5, 2.0, 2.5, 4.0, 8.0]) * (1 + rnd.random() * 0.3), 3)
        centroid = round(rnd.uniform(300, 9000), 1)
        tags = rnd.sample(WORDS, rnd.randint(1, 4)) + ([ty.split("_")[0]] if rnd.random() < 0.3 else [])
        # what find reads of the measurements: the attack and the noise (in "m") and the tail.
        # A few samples have no attack or no tail, as an index of an older scan can.
        attack = measures.choice([0.0, 0.005, 0.01, 0.02, 0.03, 0.05, 0.08, 0.1, 0.2, 0.3, 0.5, 1.2])
        flatness = measures.choice([0.0, 0.002, 0.01, 0.03, 0.05, 0.1, 0.2, 0.3, 0.45])
        tail = round(measures.choice([0.03, 0.1, 0.15, 0.2, 0.3, 0.6, 1.0, 1.5, 2.0, 3.5]) * (1 + measures.random() * 0.2), 3)
        m = {"flatness": flatness, "low_frac": 0.5}
        if measures.random() >= 0.08:
            m["attack_s"] = attack
        if measures.random() < 0.05:
            tail = None
        recs[rid] = {
            "pack": pack, "name": stem.replace("_", " "), "id": rid, "kind": kind,
            "kind_source": "name", "type": ty, "type_source": rnd.choice(["name", "name", "folder", "pack", "measured"]),
            "bpm": bpm, "bpm_source": "name" if has_bpm else None, "bpm_conf": 1.0 if has_bpm else 0,
            "bars": (2 if has_bpm else None), "key": key, "key_root": root, "key_mode": mode,
            "key_source": key_src, "key_conf": 1.0 if has_key else 0.0,
            "root_note": None, "root_midi": None, "root_source": None,
            "length_s": length, "peak_db": -1.0, "loudness": -14.0, "rms_db": -18.0, "centroid_hz": centroid,
            "tail_s": tail, "stereo": "stereo", "width": 0.2, "tags": tags,
            "path": f"C:/invented/{pack}/{folder}/{stem}.wav", "m": m, "ai_ok": ok, "redistribute": None, "licence": None,
            "bright_pct": round(rnd.random(), 2),
        }
    # Drum hits for the two type rules of find: some are named for their type and some only by
    # another word (a clap called snap), and a few are far longer than is usual for the type.
    hits = random.Random(20261111)                       # its own, so the records above stay as they were
    for i in range(72):
        pack, ok = packs[i % len(packs)]
        ty, own, other = [("clap", "Clap", "snap"), ("snare", "Snares", "rimshot"), ("kick", "kick", "bd")][i % 3]
        said = hits.choice([own, own, other, other, own + f"{i:02d}"])
        stem = f"{said}_{hits.choice(WORDS)}_{500 + i}"
        folder = hits.choice(["drums", "hits/claps", "field"])
        rid = f"{pack}/{folder}/{stem.lower()}"
        length = round(hits.choice([0.2, 0.3, 0.4, 0.5, 0.6, 0.8, 1.0, 1.2, 4.5, 9.0, 30.0]) * (1 + hits.random() * 0.2), 3)
        recs[rid] = {
            "pack": pack, "name": stem.replace("_", " "), "id": rid, "kind": "one_shot",
            "kind_source": "default", "type": ty, "type_source": hits.choice(["name", "name", "folder"]),
            "bpm": None, "bpm_source": None, "bpm_conf": 0, "bars": None, "key": None, "key_root": None, "key_mode": None,
            "key_source": None, "key_conf": 0.0, "root_note": None, "root_midi": None, "root_source": None,
            "length_s": length, "peak_db": -1.0, "loudness": -14.0, "rms_db": -18.0,
            "centroid_hz": round(hits.uniform(300, 9000), 1), "tail_s": round(hits.choice([0.05, 0.1, 0.2, 0.4, 1.0]), 3),
            "stereo": "stereo", "width": 0.2, "tags": hits.sample(WORDS, hits.randint(1, 3)),
            "path": f"C:/invented/{pack}/{folder}/{stem}.wav",
            "m": {"flatness": hits.choice([0.01, 0.1, 0.3]), "low_frac": 0.5, "attack_s": hits.choice([0.0, 0.01, 0.03, 0.1])},
            "ai_ok": ok, "redistribute": None, "licence": None, "bright_pct": round(hits.random(), 2),
        }
    for name, ty, use in [("organ", "keys", "organ (sfz)"), ("surge_kick", "kick", "drums (electronic kick)"),
                          ("choir_pad", "pad", "pad, choir ooh"), ("drumkit", None, "drums (GM map)")]:
        recs[f"instrument/{name}"] = {
            "id": f"instrument/{name}", "name": name, "pack": "catalogue", "kind": "instrument", "type": ty,
            "type_source": "catalogue", "engine": "sfizz", "pitched": True, "range": [36, 82], "use": use,
            "tags": [w for w in use.replace("(", " ").replace(")", " ").replace(",", " ").split() if len(w) > 2],
            "path": None, "bpm": None, "key": None, "length_s": None, "ai_ok": True}
    return {"version": 1, "analysis_version": 2, "built": "2026-11-06 00:00:00", "libs": "invented",
            "skipped_libs": {}, "demos_skipped": 0, "errors": {}, "files": {}, "samples": recs}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("what", choices=["fixture", "run", "small"])
    ap.add_argument("--index")
    ap.add_argument("--queries", default=str(TESTS / "queries.json"))
    ap.add_argument("--out")
    a = ap.parse_args()
    if a.what == "fixture":
        TESTS.mkdir(parents=True, exist_ok=True)
        (TESTS / "small_index.json").write_text(json.dumps(fixture_index(), separators=(",", ":")), encoding="utf-8")
        print("wrote", TESTS / "small_index.json")
        return
    queries = json.loads(Path(a.queries).read_text(encoding="utf-8"))
    if a.what == "small":
        res = run(TESTS / "small_index.json", queries)
        (TESTS / "small_expected.json").write_text(json.dumps(res, indent=1), encoding="utf-8")
        print("wrote", TESTS / "small_expected.json", len(res["results"]), "queries")
        return
    res = run(a.index, queries)
    Path(a.out).write_text(json.dumps(res), encoding="utf-8")


if __name__ == "__main__":
    main()
