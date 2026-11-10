"""Builds names_expected.json: Python reference output for editor/library/src/names.rs.

Run with the music venv python:
    "D:/New folder/tools/music/venv/Scripts/python.exe" editor/library/tests/make_names_fixture.py

Reads the real index (read-only), re-runs library.make_record on a deterministic sample of its files,
and records the Python output of slug, norm, parse_key, parse_bpm, type_from_text, finish_tags and the
module constants. Prints any difference between the stored index records and the re-run.
"""
import copy
import hashlib
import json
import random
import re
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "music" / "daw"))
sys.path.insert(0, str(ROOT / "tools" / "music"))
import library as L  # noqa: E402

OUT = Path(__file__).resolve().parent / "names_expected.json"
INDEX = L.INDEX_PATH
BUILD_FIELDS = {"path", "m", "ai_ok", "redistribute", "licence", "also_at", "bright_pct"}
FINISH_WORDS = {"bright", "dark", "wide", "mono", "short", "long"}


def h(s):
    return hashlib.sha1(s.encode("utf-8")).hexdigest()


def main():
    data = json.loads(INDEX.read_text(encoding="utf-8"))
    samples = data["samples"]
    found, _ = L.discover()
    where = {f.as_posix(): (pack, root) for pack, root, f in found}

    # ---- re-run every real record and compare with the stored one
    diffs = []
    rerun = {}
    n_checked = 0
    for sid, rec in samples.items():
        if rec.get("kind") == "instrument":
            continue
        pack, root = where[rec["path"]]
        r = L.make_record(pack, root, Path(rec["path"]), rec["m"], None)
        rerun[sid] = (pack, root, r)
        n_checked += 1
        stored = {k: v for k, v in rec.items() if k not in BUILD_FIELDS}
        mine = dict(r)
        if stored.get("id") != mine["id"]:
            if not (stored["id"].startswith(mine["id"] + "_") and len(stored["id"]) == len(mine["id"]) + 5):
                diffs.append((sid, "id", stored["id"], mine["id"]))
            stored["id"] = mine["id"]
        st = stored.pop("tags", [])
        mt = mine.pop("tags")
        if st[:len(mt)] != mt or any(t not in FINISH_WORDS for t in st[len(mt):]):
            diffs.append((sid, "tags", st, mt))
        if list(stored.keys()) != list(mine.keys()) or stored != mine:
            diffs.append((sid, "fields", {k: (stored.get(k), mine.get(k)) for k in set(stored) | set(mine)
                                          if stored.get(k) != mine.get(k)}, None))
    print(f"re-run {n_checked} sample records; differences from the stored index: {len(diffs)}")
    for d in diffs[:10]:
        print("  ", d)

    # ---- pick cases
    items = []
    for sid, (pack, root, r) in rerun.items():
        rec = samples[sid]
        items.append((sid, rec, pack, root, r))
    items.sort(key=lambda it: h(it[0]))

    def sig(it):
        r = it[4]
        return (it[2], r.get("kind"), r.get("type"), r.get("kind_source"), r.get("type_source"), r.get("key_source"),
                r.get("root_source"), r.get("bpm_source"), r.get("stereo"))

    groups = defaultdict(list)
    for it in items:
        groups[sig(it)].append(it)
    picked, seen = [], set()

    def take(it):
        if it[0] not in seen:
            seen.add(it[0])
            picked.append(it)

    # every signature once, then second and third rounds up to a cap
    for rnd in range(3):
        for k in sorted(groups, key=lambda x: h(repr(x))):
            if rnd < len(groups[k]) and len(picked) < 300 + 40 * rnd:
                take(groups[k][rnd])
    # special cases
    special = {
        "name key": lambda it: it[4].get("key_source") == "name",
        "folder key": lambda it: it[4].get("key_source") == "folder",
        "name octave": lambda it: it[4].get("root_source") == "name",
        "name bpm": lambda it: it[4].get("bpm_source") == "name",
        "folder bpm": lambda it: it[4].get("bpm_source") == "folder",
        "name bars": lambda it: it[4].get("bpm_source") == "name_bars",
        "measured bpm": lambda it: it[4].get("bpm_source") == "measured",
        "measured kind": lambda it: it[4].get("kind_source") == "measured",
        "chroma key": lambda it: it[4].get("key_source") == "measured:chroma",
        "yin key": lambda it: it[4].get("key_source") == "measured:yin",
        "name+yin": lambda it: it[4].get("root_source") == "name+yin",
        "non-ascii": lambda it: not it[1]["path"].isascii(),
        "also_at": lambda it: "also_at" in it[1],
        "collision": lambda it: it[1]["id"] != it[4]["id"],
        "foley": lambda it: it[4].get("type_source") == "folder" and it[4].get("type") == "foley",
        "pack hint": lambda it: it[4].get("type_source") == "pack",
        "12 tags": lambda it: len(it[4]["tags"]) == 12,
        "minor": lambda it: it[4].get("key_mode") == "minor",
        "major": lambda it: it[4].get("key_mode") == "major",
        "float bars": lambda it: isinstance(it[4].get("bars"), float),
        "loop": lambda it: it[4].get("kind") == "loop",
    }
    counts = {}
    for name, fn in special.items():
        n = 0
        for it in items:
            if fn(it):
                take(it)
                n += 1
                if n >= (40 if name in ("collision", "non-ascii", "name key", "name bpm") else 12):
                    break
        counts[name] = n
    print("special cases:", counts)

    def case_of(it, m=None, label=None):
        sid, rec, pack, root, r = it
        p = Path(rec["path"])
        rel = p.relative_to(root).as_posix()
        c = {"pack": pack, "root": root.as_posix(), "rel": rel, "m": rec["m"] if m is None else m}
        return c

    cases = []
    for it in picked:
        c = case_of(it)
        c["rec"] = it[4]
        if it[1]["id"] != it[4]["id"]:
            c["final_id"] = it[1]["id"]
        cases.append(c)

    # ---- perturbed measurements on real names: other branches of the same code
    rng = random.Random(20261107)
    base = [it for it in items if it[0] not in seen]
    rng.shuffle(base)
    n_pert = n_skip = 0
    pert_kinds = ["tonal", "loop", "ints", "nulls", "error", "quiet", "bars", "rise", "pitched"]
    for it in base[:400]:
        sid, rec, pack, root, r = it
        m = copy.deepcopy(rec["m"])
        k = pert_kinds[n_pert % len(pert_kinds)]
        if k == "tonal":
            m.update({"chroma_root": rng.randrange(12), "chroma_mode": rng.choice(["major", "minor"]),
                      "chroma_conf": rng.choice([0.55, 0.9, 0.61, 1]), "f0_midi": None})
        elif k == "loop":
            m.update({"bpm_conf": rng.choice([0.35, 0.8, 1]), "length_s": rng.choice([2.5, 7.9, 3, 16]),
                      "bpm_how": "bars+onset", "bpm": rng.choice([90, 120.0, 128.37, 174.5]),
                      "bpm_bars": rng.choice([None, 4, 2.0, 8, 1.5])})
        elif k == "ints":
            m.update({"bpm": rng.choice([100, 140]), "bpm_conf": rng.choice([0, 1, 0.0]), "length_s": rng.choice([3, 5, 11]),
                      "peak_db": rng.choice([-3, 0]), "width": 0, "f0_conf": rng.choice([1, 0, 0.62]),
                      "f0_midi": rng.choice([60, 36.5, 71.49, 48.5, 0.5, 100.5, 52.6])})
        elif k == "nulls":
            for key in rng.sample(sorted(m), min(5, len(m))):
                if key not in ("length_s", "peak_db"):
                    m[key] = None
        elif k == "error":
            m = {"error": rng.choice(["could not decode", "empty file", "bad header"])}
        elif k == "quiet":
            m.update({"length_s": rng.choice([0.05, 0.29, 0.3, 0.31, 4.0, 4.01]), "flatness": rng.choice([0.0, 0.5]),
                      "tail_s": rng.choice([0.1, 0.5, 1.0]), "centroid_hz": rng.choice([1500.0, 5000.0, 7000.0]),
                      "low_frac": rng.choice([0.1, 0.3, 0.6]), "hi_frac": rng.choice([0.0, 0.4]),
                      "f0_conf": rng.choice([0.0, 0.7]), "f0_midi": rng.choice([None, 40.2, 55.5]),
                      "chroma_conf": rng.choice([0.0, 0.7]), "rise": rng.choice([1, 7.5])})
        elif k == "bars":
            m.update({"length_s": rng.choice([0.4, 0.5, 0.51, 8.0, 12.34567]), "bpm": None})
        elif k == "rise":
            m.update({"rise": 8.0, "length_s": rng.choice([1.2, 1.6, 3.0]), "f0_conf": 0.1, "f0_midi": None})
        elif k == "pitched":
            m.update({"f0_conf": rng.choice([0.5, 0.6, 0.95]), "f0_midi": rng.choice([33.0, 47.9, 51.99, 59.5, 66.25, 70.0, -1.5, 127.4]),
                      "low_frac": rng.choice([0.2, 0.3, 0.45]), "length_s": rng.choice([0.2, 1.0, 2.2, 3.9]),
                      "tail_s": rng.choice([0.2, 0.5, 0.9])})
        try:
            out = L.make_record(pack, root, Path(rec["path"]), m, None)
        except Exception as e:  # a Python crash is not a case to port
            n_skip += 1
            n_pert += 1
            continue
        c = case_of(it, m)
        c["rec"] = out
        c["perturbed"] = k
        cases.append(c)
        n_pert += 1
        if sum(1 for c in cases if "perturbed" in c) >= 160:
            break
    print(f"cases: {len(cases)} ({sum(1 for c in cases if 'perturbed' in c)} perturbed, {n_skip} perturbed skipped)")

    # ---- name-only cases built from hand-written paths
    synthetic = [
        ("edmprod_analog", "/lib/edmprod/analog", "808 Bass F#m 140bpm.wav"),
        ("edmprod_analog", "/lib/edmprod/analog", "Loops/Drum Loop 128 BPM.wav"),
        ("edmprod_analog", "/lib/edmprod/analog", "One Shots/Kicks/Kick_C2.wav"),
        ("edmprod_analog", "/lib/edmprod/analog", "pack 120/Lead A#2.wav"),
        ("edmprod_analog", "/lib/edmprod/analog", "pack 120/Pad Ab_Minor_90.wav"),
        ("edmprod_analog", "/lib/edmprod/analog", "Pad (G) 4 bars.wav"),
        ("edmprod_analog", "/lib/edmprod/analog", "150 Tom Fill.wav"),
        ("edmprod_analog", "/lib/edmprod/analog", "Big Demo Song.wav"),
        ("vocalset", "/lib/vocalset", "female1/slow_piano/f1_scales_slow_piano_a.wav"),
        ("vocalset", "/lib/vocalset", "female1/Choir/f1_ooh.wav"),
        ("tinrs_vocalpack", "/lib/tinrs_vocalpack", "Vocal Chops/Hats/Word_01.wav"),
        ("tinrs_vocalpack", "/lib/tinrs_vocalpack", "Snare/Snare 3.wav"),
        ("sampleradar_noise_hiss_crackle", "/lib/sr", "Noise/Riser Hiss 04.wav"),
        ("sampleradar_female_vocal", "/lib/sr", "Vox/Chop 120 Fm.wav"),
        ("sonniss_gdc2019", "/lib/sonniss", "Sonniss GDC/Foley/Hits/Door Knock.wav"),
        ("edmprod_foley", "/lib/foley", "Indoors/Hits/thing.wav"),
        ("edmprod_edm_starter", "/lib/edm", "MusicRadar/Construction Kits/Kit 1/Beat 100 Cm.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Drums/Hi-Hat Open.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Cafe\u0301 \u00c9toile/Pi\u00f1ata \u2013 Kick.wav"),
        ("edmprod_edm_starter", "/lib/edm", "&&&/###.wav"),
        ("edmprod_edm_starter", "/lib/edm", "3. 808s/12) Sub Drop+.wav"),
        ("edmprod_edm_starter", "/lib/edm", "a/B/.hidden.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Loops/Riser 8 Bars 130.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Bass Loop - Em - 174.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Keys 90 C.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Chords (Dm).wav"),
        ("edmprod_edm_starter", "/lib/edm", "One Shot/Bell F#.wav"),
        ("mck_drum_machines", "/lib/mck", "TR8/BD/Kick 1.wav"),
        ("mck_drum_machines", "/lib/mck", "RD6/hats/CH.wav"),
        # SD and BD are a snare and a kick only in a short name; a lone last letter is a key only
        # for a sound that has a pitch
        ("mck_drum_machines", "/lib/mck", "TR8/x/011_909_AttackSD_1.wav"),
        ("mck_drum_machines", "/lib/mck", "TR8/x/012_909_AttackBD_1.wav"),
        ("sound_library", "/lib/sl", "Sonniss/Cymbal Flash/EFX SD Lfe Pulsing Ring Out 02 A.wav"),
        ("sound_library", "/lib/sl", "Sonniss/Gentle Wind/EFX SD Wind Soft Whistling Gusts 04.wav"),
        ("sound_library", "/lib/sl", "Sonniss/Mini Countryman F60 SD/idle 03.wav"),
        ("edmprod_edm_starter", "/lib/edm", "808s/Clean 808 F.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Drums/Snare A.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Drums/Snare (A).wav"),
        ("edmprod_edm_starter", "/lib/edm", "Kit G/Clap 2.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Kit Gm/Clap 2.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Loops/Hat Loop 120 B.wav"),
        ("edmprod_edm_starter", "/lib/edm", "Loops/Bass Loop 120 B.wav"),
        ("edmprod_edm_starter", "/lib/edm", "F# Bass 01 A.wav"),
    ]
    syn_m = [
        {"length_s": 2.0, "peak_db": -1.0, "f0_midi": 44.2, "f0_conf": 0.8, "centroid_hz": 900.0, "stereo": "mono", "width": 0.0},
        {"length_s": 8.0, "peak_db": -3.5, "bpm": 126.0, "bpm_conf": 0.7, "bpm_bars": 4, "chroma_root": 2, "chroma_mode": "minor",
         "chroma_conf": 0.8, "bpm_how": "bars+onset", "loudness": -12.0},
        {"length_s": 0.2, "peak_db": -0.1, "low_frac": 0.7, "centroid_hz": 200.0, "stereo": "stereo", "width": 0.5, "tail_s": 0.1},
        {"length_s": 3.3, "peak_db": -9.0, "f0_midi": 64.4, "f0_conf": 0.55, "chroma_root": 5, "chroma_mode": "major", "chroma_conf": 0.9},
    ]
    syn_cases = []
    for i, (pack, root, rel) in enumerate(synthetic):
        for j in (i % 4, (i + 1) % 4):
            m = syn_m[j]
            out = L.make_record(pack, Path(root), Path(root) / rel, m, None)
            syn_cases.append({"pack": pack, "root": root, "rel": rel, "m": m, "rec": out, "synthetic": True})
    cases += syn_cases
    # error record for a few real files
    for it in items[:6]:
        c = case_of(it, {"error": "decode failed"})
        c["rec"] = L.make_record(it[2], it[3], Path(it[1]["path"]), c["m"], None)
        c["perturbed"] = "error"
        cases.append(c)

    # ---- id collisions: every stored id with a hash suffix
    collisions = []
    for sid, (pack, root, r) in rerun.items():
        rec = samples[sid]
        if rec["id"] != r["id"]:
            expect = r["id"] + "_" + hashlib.sha1(rec["path"].encode()).hexdigest()[:4]
            assert expect == rec["id"], (expect, rec["id"])
            collisions.append({"id": r["id"], "path": rec["path"], "final": rec["id"]})
    collisions.sort(key=lambda c: h(c["path"]))
    collisions = collisions[:60]
    # the stored index has no colliding ids today: also check the rule on real ids and paths
    for it in items[:: max(1, len(items) // 50)]:
        i, rec, pack, root, r = it
        collisions.append({"id": r["id"], "path": rec["path"],
                           "final": r["id"] + "_" + hashlib.sha1(rec["path"].encode()).hexdigest()[:4]})
    collisions += [{"id": "a/b", "path": "D:/x/\u00e9.wav", "final": "a/b_" + hashlib.sha1("D:/x/\u00e9.wav".encode()).hexdigest()[:4]},
                   {"id": "", "path": "", "final": "_" + hashlib.sha1(b"").hexdigest()[:4]}]

    # ---- text functions
    texts = set()
    for it in items:
        p = Path(it[1]["path"])
        rel = p.relative_to(it[3])
        texts.add(p.stem)
        texts.update(rel.parts[:-1])
    texts = sorted(texts, key=h)
    chosen = []
    seen_t = set()

    def add(t):
        if t not in seen_t:
            seen_t.add(t)
            chosen.append(t)

    for t in texts:
        if L.parse_key(t) or L.parse_bpm(t, True) is not None:
            add(t)
            if len(chosen) >= 260:
                break
    n = len(chosen)
    for t in texts:
        if len(chosen) >= n + 120:
            break
        add(t)
    for t in texts:
        if not t.isascii() and len(chosen) < n + 160:
            add(t)
    hand = ["F#m", "Fmin", "C Major", "Bb", "A#2", "150 Tom Fill", "128bpm", "bpm 140", "(120)", "Ab_Minor_90", "",
            "C", "(C)", "C)", "C dry", "C_dry", "G -dry", "Cm", "Cmaj", "C maj", "C-Maj7", "Gmin7", "Em 120", "Em-120",
            "120 Em", "120_Em", "120 - Em", "Bass E2 120bpm", "Bass E 120 bpm", "E 120bpm", "Kick A", "kick a", "A", "a",
            "Dm", "D#min 128", "Db Minor 90", "F Sharp", "Fm7", "F#", "F#2", "F#m2", "F# m", "C#maj 3", "Ab", "Abm 100",
            "AbMaj 100", "G#_Minor", "A Min", "A  Min", "ADSR", "Bad", "Bb4 Pad", "Bb44 Pad", "C 5 6", "text (E)",
            "text ( E )", "x E-", "x E_", "E_A", "E A", "96bpm", "96 bpm", "96-bpm", "96_bpm", "96BPM", "BPM 96", "bpm:96", "bpm=96",
            "bpm_96.5", "128.5bpm", "1280bpm", "20bpm", "39 bpm", "40bpm", "220bpm", "221bpm", "90 bpm 120 bpm", "x 140", "x 140 Em",
            "140 Em", "140 E", "Dm 100", "Dm 100x", "Dm 1000", "Dm 100.5", "(40)", "(39)", "(220)", "(221)", "(100) (120)",
            "100 Fill", "100_Fill", "100-Fill", "100 1 Fill", "1000 Fill", "99.5 Fill", "Drum 8 Bars 120", "2 Bar Loop",
            "16bars", "Kick 808 Sub", "Hi-Hat Open", "HiHat", "OpenHat", "closedHat", "Snare", "SnareDrum", "snare\x1fx",
            "line\nbreak", "tab\tsep", "CamelCaseWord", "ALLCAPS", "mixedUPPERlower", "A_B-C.D+E(F)G[H]I,J&K/L\\M:N;O",
            "3. 808s", "03) Kick", "03 ) Kick", "  3 .  x", "1.", "12", "&", "#", "+", "___", "\u00e9\u00e8", "\u0661\u0662\u0660 bpm",
            "\u0661\u0662\u0660bpm", "\uff11\uff12\uff10bpm", "Fm\u0663", "F\u0663", "Caf\u00e9", "Na\u00efve Kick", "\u30ad\u30c3\u30af",
            "Fullwidth \uff21", "\u2460 kick", "ligature \ufb01 fill", "Down Lifter", "uplifter", "Build Up", "Sub Drop", "Reverse Down",
            "Vocal Chop", "chop vox", "Vox Phrase Chop", "demo", "Demo Song", "song demo", "DEMO", "demos", "mydemo", "my.demo.wav",
            "Stick Drop", "Foley Footsteps", "Hats", "Bongo", "WoodBlock", "e piano", "E Piano", "Rhodes Chord", "Wurlitzer", "Pizz", "Synth Lead",
            "Atmos", "Glitch FX", "Reverse", "Reversed Cymbal", "China", "Splash", "Crash", "Ride", "Rim Shot", "Sidestick", "Bass Drum",
            "BD", "SD", "kck", "909 AttackSD 1", "012_909_AttackBD_1", "BD Long Tail 2", "SD one two three",
            "EFX SD Wind Soft Whistling Gusts 04", "Mini Countryman F60 SD 03", "Neumann KMR 81+SD 702", "SD Snare BD",
            "Ring Out 02 A", "Clean 808 F", "F# Bass 01 A", "Bb Pad A", "Pad (C) A", "Lead C3 A", "Take B dry", "Reese Bass", "Basses", "Screech", "ooh", "Aah", "ahhs", "Adlib", "ad lib", "Words", "Orchestral Strings"]
    for t in hand:
        add(t)
    text_cases = []
    for t in chosen:
        k = L.parse_key(t)
        text_cases.append({
            "t": t, "slug": L.slug(t), "norm": L.norm(t), "key": k,
            "bpm": L.parse_bpm(t, False), "bpm_loose": L.parse_bpm(t, True),
            "type": L.type_from_text(t), "demo": bool(re.search(r"\bdemo\b", L.norm(t))),
        })

    # type_from_dirs
    dir_cases = []
    dir_inputs = [[], ["Samples"], ["MusicRadar", "Kicks"], ["Kicks", "Samples"], ["BD"], ["a", "hats"], ["x", "Toms"],
                  ["Rhythmics 1"], ["Misc FX"], ["Skipped Stuff"], ["Boom"], ["Exclamations", "Effects"], ["Hits"], ["Lofi Foley", "x"],
                  ["Indoors"], ["EDMProd", "Loops"], ["Sonniss", "Hits"], ["MCK Sample Packs", "Perc"], ["Drum Kit", "Synths"]]
    for fo in (False, True):
        for d in dir_inputs:
            dir_cases.append({"dirs": d, "foley": fo, "type": L.type_from_dirs(d, fo)})

    # ---- finish_tags
    by_group = defaultdict(list)
    for it in items:
        by_group[(it[4]["type"], it[4]["kind"])].append(it)
    big = max(by_group.values(), key=len)
    mid = sorted((v for v in by_group.values() if 12 <= len(v) < len(big)), key=len, reverse=True)
    pick = big[:70] + (mid[0][:20] if mid else []) + (mid[1][:11] if len(mid) > 1 else [])
    ft_in = {}
    for it in pick:
        ft_in[samples[it[0]]["id"]] = copy.deepcopy(it[4])
    # records with no centroid, an instrument, a tie group and special lengths
    extra = [it for it in items if it[4].get("kind") == "one_shot"][:8]
    for i, it in enumerate(extra):
        r = copy.deepcopy(it[4])
        r["centroid_hz"] = None if i % 2 == 0 else 1000
        r["length_s"] = [0.1, 0.3, 4.0, 4.5, 2.0, 0.29, 0.31, 3.0][i]
        r["stereo"] = ["stereo", "mono", "stereo", None, "stereo", "mono", "stereo", "stereo"][i]
        r["width"] = [0.3, 0.9, None, 0.5, 0.29, 0.0, 0.31, 0][i]
        ft_in["extra/" + str(i)] = r
    for sid, rec in samples.items():
        if rec.get("kind") == "instrument":
            ft_in[rec["id"]] = copy.deepcopy(rec)
            if len([k for k in ft_in if k.startswith("instrument/")]) >= 3:
                break
    for i in range(14):  # a group of tied centroids
        r = copy.deepcopy(big[0][4])
        r["type"], r["kind"] = "tie_type", "one_shot"
        r["centroid_hz"] = [1000, 1000.0, 1000, 2000, 2000, 500, 500.5, 1000, 1000, 3000, 3000, 3000, 100, 100][i]
        ft_in[f"tie/{i}"] = r
    ft_out = copy.deepcopy(ft_in)
    L.finish_tags(ft_out)
    finish = {"input": [[k, v] for k, v in ft_in.items()], "output": [[k, v] for k, v in ft_out.items()]}
    print("finish_tags records:", len(ft_in), "group sizes:", len(big), [len(v) for v in mid[:2]])

    constants = {
        "TYPES": L.TYPES, "EXCLUDED_LIBS": L.EXCLUDED_LIBS, "ONLY_DIRS": {k: sorted(v) for k, v in L.ONLY_DIRS.items()},
        "PACK_HINT": L.PACK_HINT, "PACK_FORCE": {k: [v[0], sorted(v[1])] for k, v in L.PACK_FORCE.items()},
        "FOLDER_FIRST": sorted(L.FOLDER_FIRST), "NOTE_PC": L.NOTE_PC, "PC_NAMES": L.PC_NAMES,
        "TYPE_RULES": L.TYPE_RULES, "SHORT_NAME_RULES": L.SHORT_NAME_RULES, "SHORT_NAME_WORDS": L.SHORT_NAME_WORDS,
        "NO_KEY_LOOPS": sorted(L.NO_KEY_LOOPS), "FOLDER_RULES": L.FOLDER_RULES, "GENERIC_DIRS": sorted(L._GENERIC_DIRS),
        "LOOP_AS_DRUM": sorted(L.LOOP_AS_DRUM), "LOOP_AS_TOP": sorted(L.LOOP_AS_TOP), "NO_LOOP_TYPES": sorted(L.NO_LOOP_TYPES),
        "LOOP_GUESS_TYPES": sorted(t for t in L.LOOP_GUESS_TYPES if t is not None), "LOOP_GUESS_HAS_NONE": None in L.LOOP_GUESS_TYPES,
        "KEY_TYPES": sorted(L.KEY_TYPES), "STOP_TAGS": sorted(L.STOP_TAGS), "DESCRIPTORS": sorted(L.DESCRIPTORS),
    }
    # guess_type on measurements
    guess = []
    grng = random.Random(7)
    for i in range(160):
        m = {}
        for key, choices in (("centroid_hz", [500, 2000.0, 4500, 6500]), ("length_s", [0.2, 0.7, 1.0, 1.8, 2.5, 5.0]),
                             ("low_frac", [0.0, 0.3, 0.6]), ("hi_frac", [0.0, 0.4]), ("flatness", [0.0, 0.25, 0.4]),
                             ("f0_conf", [0, 0.7, None]), ("f0_midi", [None, 40, 55.5, 70]), ("tail_s", [0.1, 0.5]),
                             ("chroma_conf", [0.0, 0.7, None]), ("rise", [1, 8]), ("bpm_conf", [0.1, 0.5, None])):
            if grng.random() < 0.9:
                m[key] = grng.choice(choices)
        kind = grng.choice(["loop", "one_shot", "one_shot"])
        try:
            guess.append({"m": m, "kind": kind, "type": L.guess_type(m, kind)})
        except Exception:
            pass

    out = {"constants": constants, "cases": cases, "collisions": collisions, "texts": text_cases, "dirs": dir_cases,
           "finish_tags": finish, "guess": guess}
    OUT.write_text(json.dumps(out, separators=(",", ":")) + "\n", encoding="utf-8")
    print(f"wrote {OUT} ({OUT.stat().st_size} bytes): {len(cases)} cases, {len(text_cases)} texts, {len(collisions)} collisions")


if __name__ == "__main__":
    main()
