"""Tests for daw/library.py. Run with plain python:

    python tools/music/daw/test_library.py

Covers name parsing, type mapping from folder names, audio measurement and a query on a tiny
fake library built in a temp folder. Each test builds what it needs. The real libraries are not
touched.
"""
import math
import shutil
import sys
import tempfile
import traceback
from pathlib import Path

import numpy as np
import soundfile as sf

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import library as lib            # noqa: E402
import sample_analysis as sa     # noqa: E402

SR = 44100


# --------------------------------------------------------------------------------- name parsing

def test_parse_key():
    cases = {
        "F#m": (6, "minor"), "Fmin": (5, "minor"), "F_minor": (5, "minor"), "F minor": (5, "minor"),
        "Chorus Wobble Chords 140 G#m": (8, "minor"), "Intro Rhodes 80 F#m": (6, "minor"),
        "Chords Loop (C Major - 150)": (0, "major"), "Chords Loop (C Major - 150) - Dry": (0, "major"),
        "140_Bm_ProphetRev2_AnthemChordsHigh": (11, "minor"), "Gmaj": (7, "major"),
        "808 - A": (9, None), "clean 808 F": (5, None), "punchy space 808 (F#)": (6, None),
        "Chorus Organ 150 A#": (10, None), "Kick (A)": (9, None), "Bb": (10, None),
        "A#140BPM1": (10, None), "5 145 Gm": (7, "minor"), "4 150 B": (11, None),
        "Cowbell - Layer 1 - A": (9, None),
    }
    for text, (pc, mode) in cases.items():
        k = lib.parse_key(text)
        assert k is not None, f"no key in {text!r}"
        assert (k["pc"], k["mode"]) == (pc, mode), f"{text!r}: got {k}"
    assert lib.parse_key("Brass A#2")["octave"] == 2
    # a lone last letter is weak (it may be a take); a key written any other way is not
    for text, weak in {"clean 808 F": True, "Ring Out 02 A": True, "Kick (A)": False, "4 150 B": False,
                       "Brass A2": False, "Bb": False, "F# Bass 01 A": False}.items():
        assert lib.parse_key(text)["weak"] is weak, text
    assert lib.parse_key("F# Bass 01 A")["pc"] == 6
    for text in ["A Bit Not Stable", "Bass Drum", "Deep Bass 3", "Dry Vox", "Hat 10", "Kick 11", "Snare Roll"]:
        assert lib.parse_key(text) is None, f"false key in {text!r}: {lib.parse_key(text)}"


def test_parse_bpm():
    cases = {
        "Drum Loop - 130BPM": 130, "808 (no sidechain) - 130BPM - Am": 130, "Perc Fill 1 - 140bpm": 140,
        "Chorus Wobble Chords 140 G#m": 140, "1 75 F#m": 75, "Chords Loop (C Major - 150)": 150,
        "8080880(100)": 100, "A#140BPM1": 140, "Gate_Filtered_01(130BPM)": 130, "4 150 B": 150,
        "140_Bm_ProphetRev2_GlitchTexture": 140, "bpm 128": 128,
    }
    for text, bpm in cases.items():
        assert lib.parse_bpm(text) == bpm, f"{text!r}: got {lib.parse_bpm(text)}"
    assert lib.parse_bpm("150 Tom FIll-1") is None            # only with loose=True
    assert lib.parse_bpm("150 Tom FIll-1", loose=True) == 150
    for text in ["808 that was a 909", "Kick 11", "909 Beat", "Hat 10 B", "Snare 8", "303_001"]:
        assert lib.parse_bpm(text, loose=True) is None, text


def test_parse_bars_and_ids():
    assert lib._BARS_RE.search("8 Bar Riser").group(1) == "8"
    assert lib.slug("3. 808s") == "808s"
    assert lib.slug("Clap & Snap") == "clap_and_snap"
    assert lib.slug("F#m") == "fsharpm"


# --------------------------------------------------------------------------------- type mapping

def test_type_from_dirs():
    cases = [
        (["1. Samples", "3. 808s"], "808"), (["Drum Kit", "Hats"], "hat_closed"),
        (["Drum Kit", "Clap & Snap"], "clap"), (["Drum Kit", "Kick"], "kick"), (["Drum Kit", "Snare"], "snare"),
        (["Drum Kit", "Fills"], "fill"), (["Drum Kit", "Tom Fills"], "fill"), (["1. Samples", "4. FX"], "fx"),
        (["Basses"], "bass"), (["Samples", "FX", "Risers"], "riser"), (["TR8", "BD"], "kick"),
        (["TR8", "SD"], "snare"), (["TR8", "HATS"], "hat_closed"), (["RD6", "TOMS"], "tom"),
        (["Ad Libs"], "vocal"), (["Rhythmics", "FullTakes"], "vocal_chop"), (["Noise_Hits"], "noise"),
        (["Construction Kits", "5 145 Gm", "One-Shots"], None), (["1. Korg Microkorg"], None),
        (["Drums"], None), (["Synths"], None),
    ]
    for dirs, want in cases:
        got = lib.type_from_dirs(dirs, False)
        assert got == want, f"{dirs}: want {want}, got {got}"
    assert lib.type_from_dirs(["Hits"], True) == "foley"
    assert lib.type_from_dirs(["Atmosphere_Texture"], True) == "texture"


def test_type_from_names():
    cases = {
        "Sub Riser": "riser", "808 Bass Drum 1": "kick", "808 Snare Drum 1": "snare", "808 Open HiHat": "hat_open",
        "Verse Choir Pad 75 F#m": "choir", "Chorus 808": "808", "punchy space 808 (F#)": "808",
        "White Noise Impact": "impact", "Chorus Snare Fill": "fill", "Open Hat 3": "hat_open", "Hat 10": "hat_closed",
        "Trippy Crash": "crash", "Chorus Sub Bass": "sub", "Raw Cutting Bass": "bass", "Clap-12": "clap",
        "Solo Snap 3": "clap", "Ride Uplifter": "riser", "Quick Sweep": "sweep", "Intro Rhodes 80 F#m": "keys",
        "Chorus High Pluck 145 Gm": "pluck", "Chorus Wobble Chords 140 G#m": "growl", "Chorus Brass": "brass",
        "Vinyl Noise 4": "noise", "Metal Perc 13": "perc", "AnthemChordsHigh": "chord", "Dry Vox +12": "vocal",
        "Kick (A)": "kick", "Weird Thing": None,
        # SD and BD are a snare and a kick in a short drum machine name only
        "011_909_AttackSD_1": "snare", "012_909_AttackBD_1": "kick", "SD": "snare",
        "EFX SD Wind Soft Whistling Gusts 04": None, "EFX SD Fire in Metal Stove 03": None,
        "Mini Countryman F60 SD 03 - EXT DRY - start drive away": None, "EFX SD Flash 24 Ride Rivets 02": "ride",
    }
    for name, want in cases.items():
        got = lib.type_from_text(name)
        assert got == want, f"{name!r}: want {want}, got {got}"


def test_make_record_sources():
    root = Path("/lib/pack")
    m = {"sr": 44100, "ch": 1, "frames": 44100, "length_s": 1.0, "peak_db": -1.0, "loudness": -14.0, "rms_db": -18.0,
         "centroid_hz": 120.0, "tail_s": 0.8, "stereo": "mono", "width": 0.0, "f0_midi": 29.1, "f0_conf": 0.9,
         "chroma_root": 5, "chroma_mode": "major", "chroma_conf": 0.7, "bpm": None, "bpm_conf": 0.0}
    r = lib.make_record("p", root, root / "1. Samples" / "3. 808s" / "clean 808 F.wav", m, None)
    assert (r["type"], r["type_source"], r["kind"]) == ("808", "name", "one_shot")
    assert (r["key"], r["key_source"], r["root_note"], r["root_source"]) == ("F", "name", "F1", "name+yin")
    r = lib.make_record("p", root, root / "3. 808s" / "808-11.wav", m, None)
    assert (r["type"], r["type_source"]) == ("808", "name")
    assert (r["key"], r["key_source"], r["root_note"]) == ("F", "measured:yin", "F1")
    r = lib.make_record("p", root, root / "4. Mystery" / "thing.wav", dict(m, f0_midi=55.0, low_frac=0.9), None)
    assert r["type_source"] == "measured" and r["type"] == "bass"
    loop = dict(m, length_s=6.857, bpm=140.0, bpm_bars=4, bpm_conf=0.5, bpm_how="bars+onset")
    r = lib.make_record("p", root, root / "Synths" / "Chorus Choir 145 Gm.wav", loop, None)
    assert (r["kind"], r["type"], r["bpm"], r["bpm_source"], r["key"]) == ("loop", "choir", 145.0, "name", "Gm")
    r = lib.make_record("p", root, root / "Loops" / "Pad Loop.wav", loop, None)
    assert (r["kind"], r["bpm"], r["bpm_source"], r["bars"]) == ("loop", 140.0, "measured", 4)
    r = lib.make_record("p", root, root / "FX" / "8 Bar Riser.wav", dict(m, length_s=13.714), None)
    assert (r["kind"], r["type"], r["bpm_source"], round(r["bpm"])) == ("one_shot", "riser", "name_bars", 140)
    # a lone last letter is a key only for a sound that has a pitch, or when the measured pitch agrees
    quiet = dict(m, f0_midi=None, f0_conf=0.0, chroma_root=None, chroma_conf=0.0, length_s=0.3)
    key = lambda rel, mm=quiet: (lambda r: (r["type"], r["key"], r["key_source"]))(lib.make_record("p", root, root / rel, mm, None))  # noqa: E731
    assert key("Drums/Snare A.wav") == ("snare", None, None)
    assert key("Drums/Snare (A).wav") == ("snare", "A", "name")
    assert key("Drums/Snare F#.wav") == ("snare", "F#", "name")
    assert key("Kit G/Clap 2.wav") == ("clap", None, None)
    assert key("Kit Gm/Clap 2.wav") == ("clap", "Gm", "folder")
    assert key("4 150 B/Chorus Hats.wav")[1:] == ("B", "folder")
    assert key("Cymbal Flash/EFX SD Lfe Pulsing Ring Out 02 A.wav")[1] is None
    assert key("Cymbal Flash/EFX SD Lfe Pulsing Ring Out 02 A.wav")[0] != "snare"
    assert key("One-Shots/Cowbell - Layer 1 - A.wav", dict(quiet, f0_midi=69.2, f0_conf=0.8)) == ("perc", "A", "name")
    assert key("One-Shots/Cowbell - Layer 1 - A.wav", dict(quiet, f0_midi=62.0, f0_conf=0.8)) == ("perc", None, None)


# ------------------------------------------------------------------------------- measurement

def sine808(f, dur=1.5):
    t = np.arange(int(SR * dur)) / SR
    return (np.sin(2 * np.pi * f * t) * np.exp(-t / 0.5) * 0.9).astype(np.float32)


def midi_hz(n):
    return 440.0 * 2 ** ((n - 69) / 12)


def test_yin_and_loudness():
    for midi in (29, 33, 41, 60):
        t = np.arange(SR) / SR
        x = (np.sin(2 * np.pi * midi_hz(midi) * t) * np.exp(-t / 0.6)).astype(np.float32)
        got, conf = sa.yin_pitch(x, SR)
        assert got is not None and abs(got - midi) < 0.3 and conf > 0.8, f"midi {midi}: {got} {conf}"
    t = np.arange(SR * 5) / SR
    s = np.sin(2 * np.pi * 997 * t).astype(np.float32)[:, None]
    assert abs(sa.short_term_lufs(s, SR) - (-3.01)) < 0.2         # full-scale mono sine
    try:
        import pyloudnorm as pyln
        y = (0.3 * np.sin(2 * np.pi * 220 * t) + 0.2 * np.sin(2 * np.pi * 5000 * t)).astype(np.float64)
        ref = pyln.Meter(SR).integrated_loudness(np.stack([y, y], 1))
        mine = sa.short_term_lufs(np.stack([y, y], 1).astype(np.float32), SR, window_s=10)
        assert abs(ref - mine) < 0.15, (ref, mine)
    except ImportError:
        pass


def test_tail_and_stereo():
    with tempfile.TemporaryDirectory() as d:
        t = np.arange(SR * 2) / SR
        x = (np.sin(2 * np.pi * 100 * t) * 10 ** (-60 * t / 20)).astype(np.float32)     # -60 dB per second
        sf.write(Path(d) / "a.wav", np.stack([x, x], 1), SR)
        sf.write(Path(d) / "b.wav", np.stack([x, -x * 0.5], 1), SR)
        a, b = sa.measure_file(str(Path(d) / "a.wav")), sa.measure_file(str(Path(d) / "b.wav"))
    assert abs(a["tail_s"] - 40 / 60) < 0.08, a["tail_s"]
    assert a["stereo"] == "mono" and b["stereo"] == "stereo" and b["width"] > 0.5
    assert abs(a["peak_db"]) < 0.5


# --------------------------------------------------------------------- tiny fake library, queries

def hit_kick(n=int(SR * 0.3)):
    t = np.arange(n) / SR
    return (np.sin(2 * np.pi * (50 * t + 100 * (1 - np.exp(-t * 30)) / 30)) * np.exp(-t / 0.08)).astype(np.float32)


def hit_noise(n, decay, seed):
    r = np.random.default_rng(seed)
    t = np.arange(n) / SR
    x = r.standard_normal(n) * np.exp(-t / decay)
    return np.diff(np.concatenate([[0], x])).astype(np.float32)          # high-pass tilt


def drum_loop(bpm, bars):
    n = int(SR * 240 / bpm * bars)
    out = np.zeros(n, dtype=np.float32)
    beat = int(SR * 60 / bpm)
    k, h = hit_kick(), hit_noise(int(SR * 0.05), 0.012, 1)
    for i in range(bars * 4):
        s = i * beat
        out[s:s + len(k)] += k[:max(0, min(len(k), n - s))]
        s2 = s + beat // 2
        out[s2:s2 + len(h)] += 0.6 * h[:max(0, min(len(h), n - s2))]
    return out / max(1e-6, np.abs(out).max()) * 0.9


def chord_pad(notes, dur):
    t = np.arange(int(SR * dur)) / SR
    x = sum(np.sin(2 * np.pi * midi_hz(n) * t) for n in notes) / len(notes)
    return (x * np.minimum(1, t / 0.3) * 0.8).astype(np.float32)


def build_fake(root):
    def w(rel, x):
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        sf.write(p, x, SR)
    w("edmprod/testpack/3. 808s/tight 808 F.wav", sine808(midi_hz(29)))
    w("edmprod/testpack/3. 808s/dark 808 C.wav", sine808(midi_hz(24)))
    w("edmprod/testpack/3. 808s/long 808 F.wav", sine808(midi_hz(29), 4.0))
    w("edmprod/testpack/3. 808s/808-7.wav", sine808(midi_hz(31)))                    # no key in the name: G1
    w("edmprod/testpack/1. Drums/Kick 1.wav", hit_kick())
    w("edmprod/testpack/1. Drums/Clap 1.wav", hit_noise(int(SR * 0.3), 0.06, 2))
    w("edmprod/testpack/Loops/Drum Loop - 120BPM.wav", drum_loop(120, 2))
    w("edmprod/testpack/Loops/mystery.wav", drum_loop(140, 4))
    w("edmprod/testpack/Construction Kits/5 145 Gm/Chorus Choir.wav", chord_pad([55, 58, 62], 6.62))
    w("edmprod/testpack/4. FX/8 Bar Riser.wav", hit_noise(int(SR * 13.7), 5.0, 3) * np.linspace(0, 1, int(SR * 13.7)).astype(np.float32))
    w("edmprod/testpack/Demo/Song Demo.wav", sine808(200))
    w("edmprod/testpack/2. Synths/Verse Choir Pad 75 F#m.wav", chord_pad([54, 57, 61], 6.0))
    w("plainlib/Impacts/Big Impact 1.wav", hit_noise(int(SR * 2), 0.5, 4))
    (root / "sfzlib").mkdir()
    (root / "sfzlib" / "inst.sfz").write_text("<region> sample=a.wav")
    sf.write(root / "sfzlib" / "a.wav", sine808(200), SR)
    w("akir/ir.wav", sine808(200))


class FakeLib:
    """Point the module at a temp library and index; restore on exit."""

    def __enter__(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="libtest_"))
        self.saved = (lib.LIBS, lib.INDEX_PATH, lib.CACHE, lib.instrument_records, lib._CACHE.copy(), lib.SAMPLE_FOLDERS)
        build_fake(self.tmp / "libs")
        lib.LIBS, lib.CACHE = self.tmp / "libs", self.tmp / "cache"
        # not this computer's sample folders (the settings): only the invented library
        lib.SAMPLE_FOLDERS = []
        lib.INDEX_PATH = lib.CACHE / "library_index.json"
        lib.instrument_records = lambda: {}
        lib._CACHE.clear()
        self.logs = []
        return self

    def build(self, **kw):
        self.logs.clear()
        out = lib.build_index(workers=2, log=self.logs.append, **kw)
        lib._CACHE.clear()
        return out

    def __exit__(self, *a):
        lib.LIBS, lib.INDEX_PATH, lib.CACHE, lib.instrument_records = self.saved[:4]
        lib.SAMPLE_FOLDERS = self.saved[5]
        lib._CACHE.clear()
        lib._CACHE.update(self.saved[4])
        shutil.rmtree(self.tmp, ignore_errors=True)


def test_fake_library_index_and_find():
    with FakeLib() as fl:
        data = fl.build()
        ids = set(data["samples"])
        assert "edmprod_testpack/808s/tight_808_f" in ids, sorted(ids)
        assert not any("song_demo" in i for i in ids), "demo file indexed"
        assert not any(i.startswith(("sfzlib", "akir")) for i in ids), "SFZ or IR folder indexed"
        assert "plainlib/impacts/big_impact_1" in ids
        s = data["samples"]

        # types, kinds and keys
        assert s["edmprod_testpack/808s/tight_808_f"]["type"] == "808"
        assert s["edmprod_testpack/808s/tight_808_f"]["root_note"] == "F1"
        g = s["edmprod_testpack/808s/808_7"]
        assert (g["key"], g["key_source"], g["root_note"]) == ("G", "measured:yin", "G1"), g
        assert s["edmprod_testpack/drums/kick_1"]["type"] == "kick"
        assert s["edmprod_testpack/drums/clap_1"]["type"] == "clap"
        assert s["edmprod_testpack/fx/8_bar_riser"]["type"] == "riser"
        assert round(s["edmprod_testpack/fx/8_bar_riser"]["bpm"]) == 140 and s["edmprod_testpack/fx/8_bar_riser"]["bpm_source"] == "name_bars"
        assert s["plainlib/impacts/big_impact_1"]["type"] == "impact"

        # loops: bpm from the name, bpm measured
        a = s["edmprod_testpack/loops/drum_loop_120bpm"]
        assert (a["kind"], a["type"], a["bpm"], a["bpm_source"], a["bars"]) == ("loop", "drum_loop", 120.0, "name", 2), a
        b = s["edmprod_testpack/loops/mystery"]
        assert b["kind"] == "loop" and b["bpm_source"] == "measured" and abs(b["bpm"] - 140) < 1.5, b
        assert b["bars"] == 4 and b["type_source"] == "measured" and b["type"] in ("drum_loop", "top_loop", "music_loop")  # no words, so a rough guess
        c = s["edmprod_testpack/construction_kits/5_145_gm/chorus_choir"]
        assert (c["kind"], c["type"], c["bpm"], c["bpm_source"], c["key"], c["key_source"]) == \
            ("loop", "choir", 145.0, "folder", "Gm", "folder"), c

        # find: key
        r = lib.find(type="808", key="F")
        assert r[0]["id"].endswith("808s/tight_808_f") or r[0]["id"].endswith("808s/long_808_f"), r[0]["id"]
        assert [x["tune"] for x in r[:2]] == [0, 0]
        by = {x["id"].split("/")[-1]: x for x in r}
        assert by["dark_808_c"]["tune"] == 5 and by["808_7"]["tune"] == -2, (by["dark_808_c"]["tune"], by["808_7"]["tune"])
        assert lib.find(type="808", key="F", length_max=2.0)[0]["length_s"] <= 2.0
        assert all(x["length_s"] <= 2.0 for x in lib.find(type="808", length_max=2.0))
        # find: loops need a compatible key
        assert [x["id"] for x in lib.find(kind="loop", type="choir", key="Gm")] == [c["id"]]
        assert [x["id"] for x in lib.find(kind="loop", type="choir", key="Bb")] == [c["id"]]       # relative major
        assert lib.find(kind="loop", type="choir", key="C#") == []
        # find: bpm range, half and double time
        assert {x["id"] for x in lib.find(kind="loop", bpm="115-125")} == {a["id"]}
        half = lib.find(kind="loop", bpm="58-62")
        assert [x["id"] for x in half] == [a["id"]] and half[0]["note"] == "half-time"
        dbl = lib.find(kind="loop", bpm=(235, 245))
        assert dbl and dbl[0]["note"] == "double-time"
        assert lib.find(kind="loop", bpm=(70, 80))[0]["id"] == lib.find(kind="loop", bpm=(70, 80))[0]["id"]
        # find: pack, words, aliases, tags
        assert {x["pack"] for x in lib.find(pack="plainlib", limit=0)} == {"plainlib"}
        assert lib.find(words="impact")[0]["id"].endswith("big_impact_1")
        assert lib.find(type="hat") == []
        # find: a describing word is read from the measurements; the word in a name counts too
        tight = lib.find(words="tight", limit=0)
        assert any(x["id"].endswith("tight_808_f") for x in tight), [x["id"] for x in tight]
        assert all(x["tail_s"] <= 0.3 or "tight" in x["tags"] for x in tight), [(x["id"], x["tail_s"]) for x in tight]
        assert any(x["id"].endswith("kick_1") for x in tight), [x["id"] for x in tight]
        assert lib.find(type="808", words="long")[0]["id"].endswith("long_808_f")
        assert all(x["attack_s"] <= 0.08 for x in lib.find(words="punchy", limit=0))
        # find: how many fit, the next rows, the words left out
        every = [x["id"] for x in lib.find(type="808", limit=0)]
        got = lib.search(type="808", limit=3)
        assert (got["total"], [x["id"] for x in got["rows"]], got["unused"]) == (4, every[:3], []), got
        assert [x["id"] for x in lib.search(type="808", limit=3, page=2)["rows"]] == every[3:]
        assert lib.search(type="808", limit=3, page=3)["rows"] == []
        got = lib.search(type="808", words="glassy long")
        assert got["unused"] == ["glassy"] and got["rows"][0]["id"].endswith("long_808_f"), got
        assert lib.search(words="glassy") == {"rows": [], "total": 0, "unused": ["glassy"]}
        assert lib.search(type="808", words="slow attack")["unused"] == ["slow attack"]
        # find: attack and tail
        fast = lib.find(attack_max=0.02, limit=0)
        assert fast and all(x["attack_s"] <= 0.02 for x in fast)
        assert all(x["tail_s"] >= 1.0 for x in lib.find(tail_min=1.0, limit=0))
        assert not any(x["id"].endswith("kick_1") for x in lib.find(tail_min=1.0, limit=0))
        assert lib.find(type="drums", limit=0)
        try:
            lib.find(type="nonsense")
            raise AssertionError("unknown type accepted")
        except ValueError:
            pass
        # CLI query parser
        kw = lib.parse_cli_query(["808", "key=F", "length<2"])
        assert kw["type"] == "808" and kw["key"] == "F" and kw["length_max"] == 2.0
        kw = lib.parse_cli_query(["loop", "type=choir", "bpm=130-150"])
        assert kw["kind"] == "loop" and kw["type"] == "choir" and kw["bpm"] == "130-150"
        kw = lib.parse_cli_query(["kick", "attack<0.02", "tail>=1.5s", "page=2", "attack>0.001", "tail=3"])
        assert (kw["attack_max"], kw["tail_min"], kw["page"], kw["attack_min"], kw["tail_max"]) == (0.02, 1.5, 2, 0.001, 3.0), kw
        for bad in ("page=0", "page=two", "page=-1"):
            try:
                lib.parse_cli_query([bad])
                raise AssertionError(f"{bad} accepted")
            except ValueError as e:
                assert str(e) == f"{bad}: use a number from 1", e
        assert "(no match)" == lib.table([])
        assert lib.table(lib.find(type="808", key="F", limit=3), show_tune=True).count("\n") >= 3
        assert lib.table(lib.find(type="808", limit=1)).split("\n")[0].split() == \
            ["id", "kind", "type", "bpm", "key", "len", "attack", "tail", "peak", "hz", "tags"]


def test_spread_order():
    # the packs take turns, the biggest first; inside a pack the sounds take turns
    items = [("a", 0, "a1"), ("a", 0, "a2"), ("a", 0, "a3"), ("b", 0, "b1"), ("c", 0, "c1"), ("c", 0, "c2")]
    assert [items[i][2] for i in lib.spread_order(items, 9)] == ["a1", "c1", "b1", "a2", "c2", "a3"]
    items = [("a", 0, "a-dark-1"), ("a", 0, "a-dark-2"), ("a", 1, "a-bright"), ("b", 0, "b-dark"), ("b", 1, "b-bright")]
    assert [items[i][2] for i in lib.spread_order(items, 9)] == ["a-dark-1", "b-bright", "a-bright", "b-dark", "a-dark-2"]
    # the order given doesn't matter
    items = [("a", 2, "x"), ("b", 1, "y"), ("a", 1, "z"), ("b", 2, "w"), ("c", 0, "v")]
    first = [items[i][2] for i in lib.spread_order(items, 9)]
    items.reverse()
    assert [items[i][2] for i in lib.spread_order(items, 9)] == first
    assert lib.thirds([5.0, 1.0, None, 3.0, 1.0, 9.0, 7.0]) == [1, 0, 1, 1, 0, 2, 2]
    assert lib.thirds([2.0, 2.0, 2.0, 2.0, 40.0, 300.0]) == [0, 0, 0, 0, 2, 2]
    assert sorted(lib.place_of(a, b) for a in range(3) for b in range(3)) == list(range(9))


def test_search_order_is_fit_then_spread():
    """An invented index: what a describing word does to the order, and equal fits spread."""
    def rec(i, pack, hz, pct, length, attack, tail, tags=()):
        rid = f"{pack}/clap_{i:02d}"
        return rid, {"id": rid, "name": f"clap {i:02d}", "pack": pack, "kind": "one_shot", "type": "clap",
                     "type_source": "name", "length_s": length, "centroid_hz": hz, "bright_pct": pct, "tail_s": tail,
                     "tags": list(tags), "m": {"attack_s": attack, "flatness": 0.2}, "ai_ok": True}
    recs = {}
    for pack, n in (("a_pack", 20), ("b_pack", 8), ("c_pack", 2)):
        for i in range(n):
            part = i / n
            rid, r = rec(i, pack, 1000 + 8000 * part, part, 0.1 + part, 0.01, 0.1)
            recs[rid] = r
    index = {"samples": recs}
    ids = [r["id"] for r in lib.find(type="clap", limit=9, index=index)]
    assert [i.split("/")[0] for i in ids] == ["a_pack", "b_pack", "c_pack", "a_pack", "b_pack", "c_pack", "a_pack", "b_pack", "a_pack"]
    assert [i for i in ids if i.startswith("a_pack")] == ["a_pack/clap_00", "a_pack/clap_06", "a_pack/clap_13", "a_pack/clap_01"]
    assert ids == [r["id"] for r in lib.find(type="clap", limit=9, index={"samples": dict(reversed(list(recs.items())))})]
    # a describing word: the samples that measure bright, the brightest third first with the full score
    bright = lib.find(type="clap", words="bright", limit=0, index=index)
    assert all(r["bright_pct"] >= 0.5 for r in bright) and len(bright) == 15
    scores = [r["score"] for r in bright]
    assert scores == sorted(scores, reverse=True) and scores[0] == 1.63 and scores[-1] == 1.48
    assert all(r["bright_pct"] >= 0.67 for r in bright if r["score"] == 1.63)
    # a dark sample called bright fits partly, by its name
    rid, r = rec(99, "a_pack", 800, 0.02, 0.4, 0.01, 0.1, tags=("bright",))
    named = lib.find(type="clap", words="bright", limit=0, index={"samples": {**recs, rid: r}})
    assert [x["score"] for x in named if x["id"] == rid] == [1.48]
    assert named[0]["id"] != rid


def shot(rid, ty, length=0.5, kind="one_shot", tags=()):
    """An invented record with the fields `search` reads. Its type is read from the name."""
    return {"id": rid, "name": rid.split("/")[-1].replace("_", " "), "pack": rid.split("/")[0], "kind": kind, "type": ty,
            "type_source": "name", "length_s": length, "centroid_hz": 4000.0, "bright_pct": 0.5, "tail_s": 0.1,
            "tags": list(tags), "m": {"attack_s": 0.01, "flatness": 0.2}, "ai_ok": True}


def index_of(*recs):
    return {"samples": {r["id"]: r for r in recs}}


def scores_of(index, **kw):
    return {r["id"]: r["score"] for r in lib.find(limit=0, index=index, **kw)}


def test_search_a_sample_named_for_the_asked_type_fits_better():
    index = index_of(shot("kit/clap_a", "clap"), shot("kit/Claps03", "clap"), shot("kit/snap_a", "clap"),
                     shot("foley/umbrella_fold_snap", "clap"), shot("kit/hat01", "hat_closed"), shot("kit/hh_tight", "hat_closed"),
                     shot("kit/kick_1", "kick"), shot("kit/bd_1", "kick"), shot("ui/keypad_press", "pad"),
                     shot("synth/warm_pad", "pad"), shot("basses/reese", "bass"))
    # the clap called clap comes before the clap that is only called snap
    assert scores_of(index, type="clap") == {"kit/clap_a": 1.33, "kit/Claps03": 1.33, "kit/snap_a": 1.03, "foley/umbrella_fold_snap": 1.03}
    assert [r["id"] for r in lib.find(type="clap", index=index)][2:] == ["foley/umbrella_fold_snap", "kit/snap_a"]
    assert scores_of(index, type="claps") == scores_of(index, type="clap")
    # an alias: the word that was typed counts, and so does a word of the sample's own type
    assert scores_of(index, type="hats") == {"kit/hat01": 1.33, "kit/hh_tight": 1.03}
    assert scores_of(index, type="drums") == {"kit/clap_a": 1.33, "kit/Claps03": 1.33, "kit/snap_a": 1.03, "foley/umbrella_fold_snap": 1.03,
                                               "kit/hat01": 1.33, "kit/hh_tight": 1.03, "kit/kick_1": 1.33, "kit/bd_1": 1.03}
    # a whole word, not a part of one; a folder name counts
    assert scores_of(index, type="pad") == {"synth/warm_pad": 1.33, "ui/keypad_press": 1.03}
    assert scores_of(index, type="bass") == {"basses/reese": 1.33}
    # with a name word, the type is one of two things to be named for
    index = index_of(shot("kit/clap_a", "clap", tags=["dirty"]), shot("kit/snap_dirty", "clap", tags=["dirty"]), shot("kit/clap_dirty_b", "clap"))
    assert scores_of(index, type="clap", words="dirty") == {"kit/clap_a": 1.33, "kit/snap_dirty": 1.18, "kit/clap_dirty_b": 1.18}
    # no type asked: nothing changes
    assert scores_of(index, words="dirty") == {"kit/clap_a": 1.33, "kit/snap_dirty": 1.33, "kit/clap_dirty_b": 1.03}
    assert lib.typed_types("Claps, open-hat 808s") == ["clap", "open", "hat", "808"]
    assert [lib.singular(w) for w in ("basses", "bass", "crashes", "fx", "keys", "hats")] == ["bass", "bass", "crash", "fx", "key", "hat"]


def test_search_a_sample_far_longer_than_usual_for_its_type_fits_less():
    claps = [shot(f"kit/clap_{i}", "clap", n) for i, n in enumerate((0.4, 0.5, 0.5, 0.6, 0.7))]
    long_clap, far_clap = shot("foley/clap_of_hands", "clap", 4.0), shot("field/thunder_clap", "clap", 30.0)
    index = index_of(*claps, long_clap, far_clap)
    # the middle length is 0.6 s: over 6 times it a sample loses a little, over 12 times a lot
    assert lib.usual_lengths(index, {"clap"}) == {("clap", "one_shot"): 0.6}
    got = scores_of(index, type="clap")
    assert got["foley/clap_of_hands"] == 1.18 and got["field/thunder_clap"] == 0.88
    # the samples of a usual length still fit equally
    assert [got[r["id"]] for r in claps] == [1.33] * 5
    assert [r["id"] for r in lib.find(type="clap", index=index)][5:] == ["foley/clap_of_hands", "field/thunder_clap"]
    # a search that says something about length is taken at its word
    assert scores_of(index, type="clap", length_min=1.0) == {"foley/clap_of_hands": 1.33, "field/thunder_clap": 1.33}
    assert scores_of(index, type="clap", length_max=60.0)["field/thunder_clap"] == 1.33
    assert scores_of(index, type="clap", words="long") == {"foley/clap_of_hands": 1.63, "field/thunder_clap": 1.63}
    assert scores_of(index, type="clap", words="short") == {r["id"]: 1.48 for r in claps}
    # another describing word leaves the rule on
    assert scores_of(index, type="clap", words="punchy")["field/thunder_clap"] == 1.18
    # no type asked: length isn't judged
    assert scores_of(index, words="clap")["field/thunder_clap"] == 1.0 + 0.03
    # too few samples of a type to say what is usual
    few = index_of(*claps[:3], far_clap)
    assert lib.usual_lengths(few, {"clap"}) == {} and scores_of(few, type="clap")["field/thunder_clap"] == 1.33
    # a type that is long by nature is judged by its own lengths, and a loop by the loops
    pads = [shot(f"synth/pad_{i}", "pad", n) for i, n in enumerate((20.0, 30.0, 40.0, 50.0, 100.0, 230.0))]
    assert set(scores_of(index_of(*pads), type="pad").values()) == {1.33}
    subs = [shot(f"kit/808_{i}", "808", 1.0) for i in range(5)] + [shot(f"kit/808_loop_{i}", "808", 14.0, kind="loop") for i in range(5)]
    assert lib.usual_lengths(index_of(*subs), {"808"}) == {("808", "one_shot"): 1.0, ("808", "loop"): 14.0}
    assert set(scores_of(index_of(*subs), type="808").values()) == {1.33}


def test_incremental():
    with FakeLib() as fl:
        fl.build()
        first = [l for l in fl.logs if "to measure" in l][0]
        assert "to measure: 0" not in first
        fl.build()
        assert "to measure: 0" in [l for l in fl.logs if "to measure" in l][0], fl.logs
        # touch one file (new content): only it is measured again
        p = fl.tmp / "libs" / "plainlib" / "Impacts" / "Big Impact 1.wav"
        sf.write(p, hit_noise(int(SR * 1.5), 0.4, 9), SR)
        fl.build()
        assert "to measure: 1" in [l for l in fl.logs if "to measure" in l][0], fl.logs
        assert abs(lib.get("plainlib/impacts/big_impact_1")["length_s"] - 1.5) < 0.01
        fl.build(full=True)
        assert "unchanged: 0" in [l for l in fl.logs if "to measure" in l][0]


def test_duplicate_files_dropped():
    with FakeLib() as fl:
        src = fl.tmp / "libs" / "edmprod" / "testpack" / "1. Drums" / "Kick 1.wav"
        other = fl.tmp / "libs" / "edmprod" / "copypack" / "Hits" / "Kick Copy.wav"
        other.parent.mkdir(parents=True)
        shutil.copy2(src, other)
        data = fl.build()
        kicks = [i for i in data["samples"] if i.endswith("kick_1") or i.endswith("kick_copy")]
        assert len(kicks) == 1, kicks                       # the smaller pack keeps its copy
        assert data["samples"][kicks[0]]["also_at"]


def run():
    tests = [(n, f) for n, f in sorted(globals().items()) if n.startswith("test_") and callable(f)]
    failed = 0
    for name, fn in tests:
        try:
            fn()
            print(f"ok    {name}")
        except Exception:
            failed += 1
            print(f"FAIL  {name}")
            traceback.print_exc()
    print(f"\n{len(tests) - failed} of {len(tests)} tests passed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(run())
