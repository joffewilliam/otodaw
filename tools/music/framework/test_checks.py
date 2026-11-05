"""Tests for the framework checks: genre_check.py, sameness.py and the target loudness in check.py.

    "D:\\New folder\\tools\\music\\venv\\Scripts\\python.exe" tools/music/framework/test_checks.py

Headless, no plugin renders, about 40 s. Each test builds its own audio, songs and temp files.
The measure.js comparison needs node and is skipped (reported as skipped) without it.
"""
import copy
import json
import math
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

import numpy as np
import soundfile as sf

HERE = Path(__file__).resolve().parent
MUSIC = HERE.parent
REPO = MUSIC.parent.parent
sys.path.insert(0, str(MUSIC))
sys.path.insert(0, str(HERE))
import check  # noqa: E402
import genre_check as gc  # noqa: E402
import sameness  # noqa: E402
import synth_riddim as sy  # noqa: E402
from compose import Song  # noqa: E402

MEASURE_JS = REPO / "docs" / "music_research" / "tools" / "measure.js"
HARNESS_JS = REPO / "docs" / "music_research" / "tools" / "test" / "harness.js"
GENRE = tomllib.loads((REPO / "docs" / "music_research" / "genres" / "riddim.toml").read_text(encoding="utf-8"))
SR = 48000
NODE = shutil.which("node")

_cache = {}


def inside_audio(sr=SR):
    """Riddim-shaped audio mastered to -7 LUFS, peak +3 dBFS (inside every riddim range, with margin)."""
    if sr not in _cache:
        a, _ = sy.riddim_like(sr=sr, bpm=145.0, bars=22, **sy.INSIDE)
        _cache[sr] = sy.master(a, sr, -7.0, 3.0)
    return _cache[sr]


def run_genre(audio, sr=SR, bpm=145.0, genre=GENRE):
    rep = check.Report()
    out = gc.run(rep, audio, sr, genre, bpm)
    return rep, out


def line(rep, name):
    return next(l for l in rep.lines if name in l)


# ---------------------------------------------------------------- the port against measure.js
def _patched_measure_js():
    src = MEASURE_JS.read_text(encoding="utf-8")
    hook = "M.analyse = analyse;"
    assert hook in src
    return src.replace(hook, hook + " M._i = { movement, perBar, onsets };")


INTERNALS_JS = """
const fs = require("fs");
global.window = {}; global.document = { querySelector: () => null };
eval(fs.readFileSync(process.argv[2], "utf8"));
const buf = fs.readFileSync(process.argv[3]);
const all = new Float32Array(buf.buffer, buf.byteOffset, buf.length / 4);
const n = all.length / 2, mono = new Float64Array(n);
for (let i = 0; i < n; i++) mono[i] = (all[2 * i] + all[2 * i + 1]) / 2;
const sr = Number(process.argv[4]), bpm = Number(process.argv[5]);
const barStart = JSON.parse(fs.readFileSync(process.argv[6], "utf8"));
const g = { barStart, bars: barStart.length - 1 };
const I = window.__meas._i;
const pb = I.perBar(I.onsets(mono, sr), g);
console.log(JSON.stringify({ energy: pb.energy_db, movement: I.movement(mono, sr, g, pb.energy_db, bpm) }));
"""


@unittest.skipUnless(NODE, "node is not installed; measure.js comparison skipped")
class PortMatchesMeasureJs(unittest.TestCase):
    """Two comparisons of the numpy port with measure.js on the same synthetic samples.

    1. harness.js (the whole analysis, as the reference tracks were measured). measure.js reads this
       file at 72.5 BPM, half of the real 145, the same half-time reading as MONXX's 75 for 151; the
       port gets the JS's own tempo and first bar time, so both cut the same bars. Numbers that don't
       depend on the bars must agree within measure.js's rounding (loudness, bands, side/mid 0.1;
       correlation 0.01; centroid 1 Hz). Numbers measured in the loud bars also depend on where the
       bars start: measure.js follows the beat in the audio, the port uses a fixed tempo, so bar edges
       differ by a few milliseconds. Those are allowed 1 % on a centroid, 0.002 on timbre change and
       0.03 on the correlation.
    2. measure.js's own movement() and perBar() called with bar starts the test chooses, the same ones
       given to the port: the only difference left is rounding in the JS output (1 Hz, 0.001 timbre
       change, 0.01 correlation, whole dB per bar)."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp(prefix="genre_check_js_"))
        cls.audio = inside_audio()
        cls.raw = cls.tmp / "inside.f32"
        cls.audio.T.astype("float32").tofile(cls.raw)
        p = subprocess.run([NODE, str(HARNESS_JS), str(MEASURE_JS), str(cls.raw), str(SR)], capture_output=True,
                           text=True, timeout=300)
        if p.returncode:
            raise RuntimeError(p.stderr[-2000:])
        cls.js = json.loads(p.stdout)
        # the port reads the same float32 samples the JS read
        cls.f32 = cls.audio.astype("float32").astype("float64")
        cls.py = gc.measure(cls.f32, SR, cls.js["tempo"]["bpm"], cls.js["grid"]["first_bar_s"])

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_js_reads_the_tempo_or_its_half(self):
        bpm = self.js["tempo"]["bpm"]
        self.assertTrue(abs(bpm - 145.0) < 0.2 or abs(bpm - 72.5) < 0.2, self.js["tempo"])

    def test_loudness(self):
        j, p = self.js["loudness"], self.py["loudness"]
        for key in ("integrated_lufs", "short_term_range_lu", "short_term_max_lufs", "momentary_max_lu_over_integrated",
                    "sample_peak_dbfs", "peak_to_loudness_db"):
            self.assertAlmostEqual(p[key], j[key], delta=0.06, msg=key)

    def test_bands_centroid_stereo(self):
        for b, v in self.js["bands_percent"].items():
            self.assertAlmostEqual(self.py["bands_percent"][b], v, delta=0.06, msg=b)
        self.assertLessEqual(abs(self.py["centroid_hz"] - self.js["centroid_hz"]), 1)
        self.assertAlmostEqual(self.py["stereo_correlation"], self.js["stereo_correlation"], delta=0.006)
        for b, v in self.js["stereo_side_to_mid_db"].items():
            self.assertAlmostEqual(self.py["stereo_side_to_mid_db"][b], v, delta=0.06, msg=b)

    def test_movement_in_loud_bars_from_the_whole_analysis(self):
        j, p = self.js["movement_in_loud_bars"], self.py["movement_in_loud_bars"]
        self.assertEqual(p["loud_bars"], j["loud_bars"])
        for band in ("bass", "growl"):
            for q in ("p10", "p50", "p90"):
                jv = j[band]["centroid_hz"][q]
                self.assertLessEqual(abs(p[band]["centroid_hz"][q] - jv), max(2, 0.01 * jv), msg=f"{band} {q}")
            self.assertAlmostEqual(p[band]["timbre_change"], j[band]["timbre_change"], delta=0.002, msg=band)
            self.assertAlmostEqual(p[band]["brightness_level_corr"], j[band]["brightness_level_corr"], delta=0.03, msg=band)

    def test_energy_per_bar_and_movement_with_the_same_bar_starts(self):
        bpm = 145.0
        starts = gc.bar_starts(len(self.f32[0]) / SR, bpm, 0.0)       # true 4/4 bars of the synthetic song
        script, patched = self.tmp / "internals.js", self.tmp / "measure_patched.js"
        patched.write_text(_patched_measure_js(), encoding="utf-8")
        script.write_text(INTERNALS_JS, encoding="utf-8")
        (self.tmp / "starts.json").write_text(json.dumps([float(x) for x in starts]), encoding="utf-8")
        p = subprocess.run([NODE, str(script), str(patched), str(self.raw), str(SR), str(bpm), str(self.tmp / "starts.json")],
                           capture_output=True, text=True, timeout=300)
        self.assertEqual(p.returncode, 0, p.stderr[-2000:])
        js = json.loads(p.stdout)
        mono = (self.f32[0] + self.f32[1]) / 2
        energy = gc.energy_per_bar(mono, SR, starts)
        self.assertEqual(energy, js["energy"])
        mv = gc.movement(mono, SR, starts, energy)
        self.assertEqual(mv["loud_bars"], js["movement"]["loud_bars"])
        self.assertGreater(mv["loud_bars"], 10)
        for band in ("bass", "growl"):
            for q in ("p10", "p50", "p90"):
                self.assertLessEqual(abs(mv[band]["centroid_hz"][q] - js["movement"][band]["centroid_hz"][q]), 1, f"{band} {q}")
            self.assertAlmostEqual(mv[band]["timbre_change"], js["movement"][band]["timbre_change"], delta=0.0006, msg=band)
            self.assertAlmostEqual(mv[band]["brightness_level_corr"], js["movement"][band]["brightness_level_corr"],
                                   delta=0.006, msg=band)


class ScalingAndMargins(unittest.TestCase):
    def test_frame_sizes_scale_with_sample_rate(self):
        self.assertEqual([gc.scale_n(8192, sr) for sr in (44100, 48000, 96000, 192000)], [8192, 8192, 16384, 32768])

    def test_margin_is_range_over_n_minus_1_with_floor_and_limits(self):
        lo, hi, m = gc.allowed_range({"min": -8.2, "max": -6.0}, 3, 0.5, None)
        self.assertAlmostEqual(m, 1.1)
        self.assertAlmostEqual(lo, -9.3)
        self.assertAlmostEqual(hi, -4.9)
        self.assertAlmostEqual(gc.allowed_range({"min": 5.0, "max": 5.0}, 3, 0.5, None)[2], 0.5)       # floor
        self.assertEqual(gc.allowed_range({"min": 0.65, "max": 0.96}, 3, 0.03, (-1, 1))[1], 1.0)       # limit

    def test_pct_matches_measure_js(self):
        # measure.js: sorted, index floor(p / 100 * n)
        self.assertEqual(gc.pct([4, 1, 3, 2], 50), 3)
        self.assertEqual(gc.pct([4, 1, 3, 2], 95), 4)
        self.assertEqual(gc.pct([4, 1, 3, 2], 10), 1)


# ---------------------------------------------------------------- the genre check
class GenreCheck(unittest.TestCase):
    def test_audio_built_inside_the_ranges_passes_every_line(self):
        rep, out = run_genre(inside_audio())
        self.assertEqual(rep.warns, 0, rep.text())
        self.assertEqual(rep.fails, 0)
        names = " ".join(rep.lines)
        for g in ("tempo", "loudness", "peak-to-loudness", "loudness range", "band balance", "stereo width",
                  "bass movement", "mid movement"):
            self.assertIn(f"{g} (genre)", names)
        self.assertTrue(all(r["ok"] for r in out["results"].values()))
        self.assertEqual(len(out["results"]), 3 + 6 + 4 + 3 + 3)      # every number the genre file has a range for

    def test_inside_audio_also_passes_at_44100(self):
        rep, _ = run_genre(inside_audio(44100), 44100)
        self.assertEqual(rep.warns, 0, rep.text())

    def test_audio_built_outside_the_ranges_warns(self):
        rng = np.random.default_rng(3)
        n = SR * 20
        noise = rng.standard_normal((2, n)) * 0.02          # white noise, uncorrelated channels, quiet
        noise = sy.set_lufs(noise, SR, -24.0)
        rep, out = run_genre(noise)
        res = out["results"]
        for key in ("integrated_lufs", "band_sub_percent", "band_air_percent", "stereo_correlation", "centroid_hz"):
            self.assertFalse(res[key]["ok"], key)
        for g in ("loudness", "band balance", "stereo width"):
            self.assertTrue(line(rep, f"{g} (genre)").startswith("WARN"), g)

    def test_one_number_out_gives_one_warn_with_value_range_and_distance(self):
        quiet = inside_audio() * 10 ** (-8 / 20)             # 8 dB down: only the loudness moves
        rep, out = run_genre(quiet)
        bad = [k for k, r in out["results"].items() if not r["ok"]]
        self.assertEqual(bad, ["integrated_lufs"], rep.text())
        text = line(rep, "loudness (genre)")
        self.assertTrue(text.startswith("WARN"))
        self.assertIn("-15.0 LUFS", text)                      # the value
        self.assertIn("-8.2 to -6.0", text)                    # the reference range
        self.assertIn("5.7 LUFS under the allowed min -9.3", text)   # how far out, and the allowed edge
        self.assertEqual(rep.warns, 1)

    def test_inside_the_margin_passes(self):
        # -9.0 LUFS is under the reference min -8.2 but inside the margin (-9.3)
        a = inside_audio() * 10 ** (-2.0 / 20)
        rep, out = run_genre(a)
        self.assertTrue(out["results"]["integrated_lufs"]["ok"])
        self.assertAlmostEqual(out["measured"]["loudness"]["integrated_lufs"], -9.0, delta=0.05)

    def test_without_a_tempo_the_bar_numbers_are_skipped_with_a_warn(self):
        rep, out = run_genre(inside_audio(), bpm=None)
        self.assertTrue(line(rep, "bass movement (genre)").startswith("WARN"))
        self.assertIn("no tempo", line(rep, "bass movement (genre)"))
        self.assertIn("integrated_lufs", out["results"])
        self.assertNotIn("bass_40_250hz_centroid_p50_hz", out["results"])

    def test_tempo_out_of_range_warns(self):
        rep, _ = run_genre(inside_audio(), bpm=100.0)
        self.assertTrue(line(rep, "tempo (genre)").startswith("WARN"))

    def test_genre_without_measured_section_warns(self):
        rep = check.Report()
        gc.run(rep, inside_audio(), SR, {"meta": {}}, 145.0)
        self.assertIn("no [measured]", rep.text())
        self.assertEqual(rep.warns, 1)

    def test_silence_warns_instead_of_crashing(self):
        rep = check.Report()
        gc.run(rep, np.zeros((2, SR * 10)), SR, GENRE, 145.0)
        self.assertEqual(rep.warns, 1)

    def test_mono_and_sample_major_input(self):
        a = inside_audio()
        rep1, o1 = run_genre(a)
        rep2, o2 = run_genre(a.T)                              # (samples, channels)
        self.assertEqual(o1["measured"]["loudness"]["integrated_lufs"], o2["measured"]["loudness"]["integrated_lufs"])


# ---------------------------------------------------------------- sameness
def make_song(name, bpm=145.0, key="F minor", hook=(0, 3, 5, 3, 0, -2, 0, 7), gaps=(3, 3, 6, 3, 3, 6, 3, 6),
              root=53, chords=(("Fm", 4), ("Db", 4), ("Eb", 4), ("Fm", 4)), kick="x.......x.......",
              snare="........x.......", hat="..x...x...x...x."):
    """A Song with a lead hook, a bar-long drum pattern repeated for 8 bars and a chord list."""
    s = Song(name, bpm, key=key, loop_bars=8)
    pitches = [root]
    for iv in hook:
        pitches.append(pitches[-1] + iv)
    lead = s.track("lead", "x", role="melody")
    beat = 0.0
    for p, g in zip(pitches, list(gaps) + [3]):
        lead.note(beat, g / 12 * 0.9, p)
        beat += g / 12
    beat = 0.0
    for sym, dur in chords:
        s.chords.append((beat, sym, dur))
        beat += dur
    drums = s.track("drums", "drumkit", role="drums")
    for bar in range(8):
        for pitch, row in ((36, kick), (38, snare), (42, hat)):
            for i, c in enumerate(row):
                if c == "x":
                    drums.note(bar * 4 + i / 4, 0.2, pitch)
    return s


def make_specs(**over):
    base = {"growl": {"engine": "surge", "params": {"cutoff": 0.41, "res": 0.30, "drive": 0.72, "fm": 0.22, "wt": 0.55}},
            "sub": {"engine": "surge", "params": {"cutoff": 0.10, "drive": 0.20, "detune": 0.0}}}
    base.update(over)
    return base


DIFFERENT = dict(bpm=128.0, key="C# major", hook=(2, 2, -4, 5, -1, 7, -9, 2), gaps=(2, 4, 6, 12, 3, 3, 9, 6), root=76,
                 chords=(("C#maj7", 4), ("G#m7", 4), ("A#m7", 8)), kick="x..x..x...x..x..", snare="....x.......x...",
                 hat="x.x.x.x.x.x.x.x.")
DIFFERENT_SPECS = {"growl": {"engine": "surge", "params": {"cutoff": 0.83, "res": 0.65, "drive": 0.15, "fm": 0.71, "wt": 0.12}},
                   "sub": {"engine": "surge", "params": {"cutoff": 0.55, "drive": 0.90, "detune": 0.4}}}


class Sameness(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="sameness_"))
        self.store = self.tmp / "fingerprints.json"

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def fp(self, name, specs=None, **kw):
        return sameness.fingerprint(make_song(name, **kw), {"seed": 1, "hook": {"part": "lead"}}, specs or make_specs())

    def test_first_song_passes_and_is_stored(self):
        rep = check.Report()
        out = sameness.check(rep, self.fp("a"), self.store)
        self.assertFalse(out["flagged"])
        self.assertEqual(rep.warns, 0)
        self.assertEqual([s["name"] for s in json.loads(self.store.read_text())["songs"]], ["a"])

    def test_identical_fingerprint_is_flagged_naming_the_song_and_fields(self):
        sameness.check(check.Report(), self.fp("a"), self.store)
        rep = check.Report()
        out = sameness.check(rep, self.fp("b"), self.store)
        self.assertTrue(out["flagged"])
        self.assertEqual(out["closest"], "a")
        self.assertEqual(out["weight"], sum(sameness.WEIGHTS.values()))
        self.assertEqual(rep.warns, 1)
        text = rep.text()
        self.assertIn("closest earlier song a", text)
        for field in ("hook", "sounds", "drums", "chords", "tempo", "key", "register"):
            self.assertIn(f"{field}:", text)
        self.assertEqual([s["name"] for s in json.loads(self.store.read_text())["songs"]], ["a", "b"])  # flagged, still stored

    def test_clearly_different_song_passes(self):
        sameness.check(check.Report(), self.fp("a"), self.store)
        rep = check.Report()
        out = sameness.check(rep, self.fp("c", specs=DIFFERENT_SPECS, **DIFFERENT), self.store)
        self.assertFalse(out["flagged"], rep.text())
        self.assertEqual(out["weight"], 0)
        self.assertEqual(rep.warns, 0)
        self.assertIn("closest earlier song a", rep.text())      # still names the closest

    def test_same_tempo_key_and_register_alone_do_not_flag(self):
        sameness.check(check.Report(), self.fp("a"), self.store)
        d = dict(DIFFERENT, bpm=145.0, key="F minor", root=58)     # hook median pitch 62, like the first song's
        out = sameness.check(check.Report(), self.fp("d", specs=DIFFERENT_SPECS, **d), self.store)
        self.assertFalse(out["flagged"])
        close = {k for k, v in out["fields"].items() if v["close"]}
        self.assertEqual(close, {"tempo", "key", "register"})
        self.assertEqual(out["weight"], 3)

    def test_same_hook_and_same_sounds_flag_even_with_other_fields_different(self):
        sameness.check(check.Report(), self.fp("a"), self.store)
        d = dict(DIFFERENT, hook=(0, 3, 5, 3, 0, -2, 0, 7), gaps=(3, 3, 6, 3, 3, 6, 3, 6), root=53)
        out = sameness.check(check.Report(), self.fp("e", specs=make_specs(), **d), self.store)
        self.assertTrue(out["flagged"])
        self.assertEqual({k for k, v in out["fields"].items() if v["close"]} >= {"hook", "sounds"}, True)

    def test_transposed_progression_counts_as_the_same_chords(self):
        a = self.fp("a")
        b = self.fp("b", key="G minor", chords=(("Gm", 4), ("Eb", 4), ("F", 4), ("Gm", 4)))
        self.assertEqual(a["chords"]["degrees"], b["chords"]["degrees"])
        self.assertTrue(sameness.compare(b, a)["fields"]["chords"]["close"])

    def test_nearby_parameter_values_match_far_ones_do_not(self):
        a = sameness._flat(make_specs()["growl"])
        near = copy.deepcopy(make_specs()["growl"])
        near["params"]["cutoff"] = 0.42                      # 2.4 % off
        self.assertTrue(sameness.sounds_match(a, sameness._flat(near)))
        far = copy.deepcopy(make_specs()["growl"])
        for k in far["params"]:
            far["params"][k] = round(far["params"][k] * 1.5 + 0.1, 3)
        self.assertFalse(sameness.sounds_match(a, sameness._flat(far)))
        other = copy.deepcopy(make_specs()["growl"])
        other["engine"] = "sfizz"
        self.assertFalse(sameness.sounds_match(a, sameness._flat(other)))

    def test_rerender_of_the_same_name_replaces_its_entry_and_is_not_compared_with_itself(self):
        sameness.check(check.Report(), self.fp("a"), self.store)
        rep = check.Report()
        out = sameness.check(rep, self.fp("a", bpm=146.0), self.store)
        self.assertIsNone(out["closest"])
        self.assertEqual(len(json.loads(self.store.read_text())["songs"]), 1)
        self.assertEqual(json.loads(self.store.read_text())["songs"][0]["tempo"], 146.0)

    def test_store_is_written_atomically_and_leaves_no_temp_or_lock_files(self):
        sameness.check(check.Report(), self.fp("a"), self.store)
        sameness.check(check.Report(), self.fp("b", specs=DIFFERENT_SPECS, **DIFFERENT), self.store)
        self.assertEqual(sorted(p.name for p in self.tmp.iterdir()), ["fingerprints.json"])
        # the write goes to a temp file and os.replace: a failure while writing keeps the old file
        before = self.store.read_text()
        real = sameness.os.replace

        def boom(*a, **k):
            raise OSError("disk full")
        sameness.os.replace = boom
        try:
            with self.assertRaises(OSError):
                sameness.check(check.Report(), self.fp("c", bpm=100.0), self.store)
        finally:
            sameness.os.replace = real
        self.assertEqual(self.store.read_text(), before)
        self.assertEqual(sorted(p.name for p in self.tmp.iterdir()), ["fingerprints.json"])

    def test_unreadable_store_is_left_alone_with_a_warn(self):
        self.store.write_text("{not json", encoding="utf-8")
        rep = check.Report()
        out = sameness.check(rep, self.fp("a"), self.store)
        self.assertEqual(rep.warns, 1)
        self.assertFalse(out["flagged"])
        self.assertEqual(self.store.read_text(), "{not json")

    def test_fingerprint_is_json_and_repeatable(self):
        a, b = self.fp("a"), self.fp("a")
        self.assertEqual(json.dumps(a, sort_keys=True), json.dumps(b, sort_keys=True))
        self.assertEqual(a["drums"]["kick"].count("x"), 2)
        self.assertEqual(set(a["drums"]), {"kick", "snare", "hat"})
        self.assertEqual(a["hook"]["intervals"], list((0, 3, 5, 3, 0, -2, 0, 7)))
        self.assertEqual(a["register"]["median"], int(np.median([x.pitch for x in make_song("a").tracks[0].notes])))


# ---------------------------------------------------------------- loudness target
class LoudnessTarget(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp(prefix="loudness_"))
        sr = SR
        t = np.arange(sr * 6) / sr
        tone = np.stack([np.sin(2 * np.pi * 220 * t), np.sin(2 * np.pi * 330 * t)]) * 0.3
        cls.audio = {}
        for target in (-16.0, -7.0):
            a = sy.set_lufs(tone, sr, target) * 0.5 / 0.5       # exactly the target
            a = np.clip(a, -0.89, 0.89)                          # keeps the true peak under -1 dBTP
            cls.audio[target] = a
            sf.write(str(cls.tmp / f"l{int(-target)}.wav"), a.T, sr, subtype="FLOAT")
            sf.write(str(cls.tmp / f"l{int(-target)}.ogg"), a.T, sr)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def info(self, n):
        return {"files": {"loop": {"wav": str(self.tmp / f"l{n}.wav"), "ogg": str(self.tmp / f"l{n}.ogg")}}}

    def loud_line(self, rep):
        return next(l for l in rep.lines if "loudness (loop)" in l)

    def test_target_lufs_helper(self):
        self.assertEqual(check.target_lufs(None), -16.0)
        self.assertEqual(check.target_lufs(Song("x", 120)), -16.0)                       # master = {}
        self.assertEqual(check.target_lufs(Song("x", 120, master={"ceiling_dbtp": -1})), -16.0)
        self.assertEqual(check.target_lufs(Song("x", 120, master={"target_lufs": -7.0})), -7.0)

    def test_song_target_is_used_with_the_same_tolerance(self):
        for L, target, status in ((-7.0, -7.0, "PASS"), (-7.4, -7.0, "PASS"), (-7.6, -7.0, "FAIL"), (-6.4, -7.0, "FAIL")):
            rep = check.Report()
            check.check_loudness(rep, L, Song("x", 120, master={"target_lufs": target}))
            self.assertTrue(rep.lines[0].startswith(status), f"{L} vs {target}: {rep.lines[0]}")
            self.assertIn(f"target {target:g}", rep.lines[0])

    def test_default_is_unchanged_for_songs_without_a_target(self):
        for song in (None, Song("x", 120)):
            for L, status in ((-16.0, "PASS"), (-16.5, "PASS"), (-16.6, "FAIL"), (-7.0, "FAIL")):
                rep = check.Report()
                check.check_loudness(rep, L, song)
                self.assertTrue(rep.lines[0].startswith(status), f"{L}: {rep.lines[0]}")
                self.assertIn("target -16", rep.lines[0])

    def test_check_audio_end_to_end(self):
        seven = Song("x", 120, master={"target_lufs": -7.0})
        rep = check.Report()
        check.check_audio(rep, self.info(7), seven)
        self.assertTrue(self.loud_line(rep).startswith("PASS"), self.loud_line(rep))
        self.assertIn("target -7", self.loud_line(rep))
        # the same -7 LUFS file against the default fails, and a -16 file against a -7 song fails
        rep = check.Report()
        check.check_audio(rep, self.info(7))
        self.assertTrue(self.loud_line(rep).startswith("FAIL"))
        rep = check.Report()
        check.check_audio(rep, self.info(16), seven)
        self.assertTrue(self.loud_line(rep).startswith("FAIL"))
        rep = check.Report()
        check.check_audio(rep, self.info(16), Song("x", 120))
        self.assertTrue(self.loud_line(rep).startswith("PASS"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
