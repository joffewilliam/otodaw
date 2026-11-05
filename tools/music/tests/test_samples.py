"""Sample library plumbing tests: catalogue merge, wrapper SFZ (trims, keep_keys, overrides),
vel_range clamp, the instrument level check and recorded IR loading. Headless, no plugin loads,
about 2 s:

    "D:\\New folder\\tools\\music\\venv\\Scripts\\python.exe" tools/music/tests/test_samples.py

Covers catalogue.load_catalogue, sfzwrap.py, engine.midi_events (vel_range), measure_instrument.evaluate,
check.check_instrument_levels, fx.load_ir and credits.py. Every test builds its own files in a temp folder.
"""
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import soundfile as sf

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import catalogue  # noqa: E402
import check  # noqa: E402
import engine  # noqa: E402
import fx  # noqa: E402
import measure_instrument as mi  # noqa: E402
import paths  # noqa: E402
import sfzwrap  # noqa: E402
from compose import Note, Song  # noqa: E402

BASE = {"engine": "sfizz", "source": "libs:x/a.sfz", "licence": "CC0", "use": "test", "test_note": 60,
        "pitched": True, "gain_db": 0.0, "key_range": [58, 62]}


class Temp(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="music_samples_test_"))

    def tearDown(self):
        shutil.rmtree(self.dir, ignore_errors=True)


class CatalogueMerge(Temp):
    def write(self, name, entries):
        d = self.dir / "instruments.d"
        d.mkdir(exist_ok=True)
        (d / name).write_text(json.dumps({"instruments": entries}), encoding="utf-8")

    def main(self):
        p = self.dir / "instruments.json"
        p.write_text(json.dumps({"instruments": {"old": {"engine": "surge", "range": [0, 127]}}}), encoding="utf-8")
        return p

    def test_merge_and_defaults(self):
        self.write("drums.json", {"new_kit": BASE})
        cat = catalogue.load_catalogue(self.main(), self.dir / "instruments.d")
        self.assertEqual(set(cat), {"old", "new_kit"})
        self.assertEqual(cat["new_kit"]["range"], [58, 62])   # key_range doubles as range
        self.assertEqual(cat["new_kit"]["group_file"], "drums.json")
        self.assertNotIn("group_file", cat["old"])

    def test_duplicate_names_fail(self):
        self.write("drums.json", {"kit": BASE})
        self.write("vox_fx.json", {"kit": BASE})
        with self.assertRaisesRegex(ValueError, "'kit' is in both instruments.d/drums.json and instruments.d/vox_fx.json"):
            catalogue.load_catalogue(self.main(), self.dir / "instruments.d")

    def test_duplicate_of_main_fails(self):
        self.write("drums.json", {"old": BASE})
        with self.assertRaisesRegex(ValueError, "'old' is in both instruments.json"):
            catalogue.load_catalogue(self.main(), self.dir / "instruments.d")

    def test_bad_fields_fail(self):
        self.write("drums.json", {"kit": dict(BASE, vel_range=[0, 127])})
        with self.assertRaisesRegex(ValueError, "vel_range starts at 1"):
            catalogue.load_catalogue(self.main(), self.dir / "instruments.d")

    def test_empty_group_files_load(self):
        self.write("keys_orch.json", {})
        self.assertEqual(set(catalogue.load_catalogue(self.main(), self.dir / "instruments.d")), {"old"})

    def test_repo_catalogue_loads(self):
        cat = catalogue.load_catalogue()
        self.assertIn("big_rusty_kit", cat)
        self.assertIn("drumkit", cat)


SFZ = """<control>
#define $K 60
<global> amp_velcurve_1=0.4
<group> volume=-6 key=$K
<region> sample=a b.wav
<group> lokey=61 hikey=62 pitch_keycenter=61
<region> sample=c.wav lovel=1 hivel=63
<region> sample=d.wav lovel=64 hivel=127 volume=2
#include "inc.sfz"
"""
INC = "<group> key=70\n<region> sample=e.wav // comment\n"


class Wrapper(Temp):
    def regions(self, **kw):
        (self.dir / "inc.sfz").write_text(INC)
        (self.dir / "root.sfz").write_text(SFZ)
        text = sfzwrap.transform(sfzwrap.parse(sfzwrap.flatten(self.dir / "root.sfz")), self.dir, **kw)
        out, cur = [], None
        for h, ops in sfzwrap.parse(text):
            if h == "region":
                out.append(dict(ops))
        return text, out

    def test_flatten_defines_includes_paths(self):
        text, regs = self.regions()
        self.assertEqual([r["sample"] for r in regs], ["a b.wav", "c.wav", "d.wav", "e.wav"])
        self.assertIn(f"default_path={self.dir.as_posix()}/", text)
        self.assertIn("key=60", text)
        self.assertNotIn("$K", text)

    def test_trim_adds_to_inherited_volume(self):
        _, regs = self.regions(trim_db={"60": 1.5})
        self.assertEqual(regs[0]["volume"], "-4.5")          # group -6 + 1.5
        self.assertNotIn("volume", regs[1])                    # other keys untouched

    def test_trim_splits_multi_key_region(self):
        _, regs = self.regions(trim_db={"62": -3})
        c = [r for r in regs if r["sample"] == "c.wav"]
        self.assertEqual([(r["lokey"], r["hikey"], r.get("volume")) for r in c], [("61", "61", None), ("62", "62", "-3")])
        d = [r for r in regs if r["sample"] == "d.wav"]
        self.assertEqual(d[1]["volume"], "-1")                # region's own volume 2 - 3

    def test_keep_keys_drops_regions(self):
        _, regs = self.regions(keep_keys=[60, 70])
        self.assertEqual([r["sample"] for r in regs], ["a b.wav", "e.wav"])

    def test_overrides_match_keys_and_layers(self):
        rule = [{"keys": [61, 62], "vel": [64, 127], "opcodes": {"amp_velcurve_64": 0.5}}]
        _, regs = self.regions(overrides=rule)
        self.assertEqual([r.get("amp_velcurve_64") for r in regs], [None, None, "0.5", None])

    def test_note_names(self):
        self.assertEqual(sfzwrap.key_number("c4"), 60)
        self.assertEqual(sfzwrap.key_number("C#4"), 61)
        self.assertEqual(sfzwrap.key_number("eb3"), 51)


class VelRange(unittest.TestCase):
    def test_clamp(self):
        s = Song("t", bpm=120, loop_bars=1)
        notes = [Note(0, 1, 60, 5), Note(1, 1, 60, 80), Note(2, 1, 60, 127)]
        ev = engine.midi_events(s, notes, vel_range=[20, 110])
        self.assertEqual([b[2] for b, _ in ev if b[0] == 0x90], [20, 80, 110])
        ev = engine.midi_events(s, notes)
        self.assertEqual([b[2] for b, _ in ev if b[0] == 0x90], [5, 80, 127])

    def test_stem_key_unchanged_without_wrapper_fields(self):
        spec = {"engine": "sfizz", "source": "vcsl_drumkit", "params": None, "fine_tune_cents": 0.0}
        a = engine.stem_path(spec, [], 1.0)
        b = engine.stem_path(dict(spec, trim_db={"36": 1}), [], 1.0)
        self.assertNotEqual(a, b)
        import hashlib
        old = hashlib.sha256(json.dumps([engine.STEM_VERSION, "sfizz", "vcsl_drumkit", None, 0.0, 1.0, paths.SR, []]).encode()).hexdigest()[:24]
        self.assertEqual(a.stem, old)


def fake_meas(spec, levels, pitched=True, sweep=None):
    return {"instrument": "x", "settings": mi.settings_hash(spec), "source": spec["source"], "pitched": pitched,
            "grid": {"keys": sorted(int(k) for k in levels), "sweep_keys": sweep or sorted(int(k) for k in levels),
                     "vels": sorted({int(v) for r in levels.values() for v in r}), "repeats": 1},
            "levels": {str(k): {str(v): L for v, L in row.items()} for k, row in levels.items()},
            "rr_spread": {}, "test_note_peak_dbfs": -12.0, "gain_db_suggested": 0.0, "tune_cents": 0.0}


def even(keys, vels, base=-30.0, per_vel=0.1):
    return {k: {v: base + per_vel * v for v in vels} for k in keys}


class LevelCheck(unittest.TestCase):
    keys, vels = [58, 59, 60, 61, 62], [20, 22, 24, 26, 28]

    def test_even_instrument_passes(self):
        spec = dict(BASE)
        self.assertEqual(mi.evaluate(fake_meas(spec, even(self.keys, self.vels)), spec)[0], [])

    def test_layer_jump_fails_and_vel_range_excludes_it(self):
        spec = dict(BASE)
        lv = even(self.keys, self.vels)
        lv[60][20] -= 8.0                      # bottom layer 8 dB quiet
        probs = mi.evaluate(fake_meas(spec, lv), spec)[0]
        self.assertTrue(any("key 60" in p and "step into velocity 22" in p for p in probs), probs)
        spec2 = dict(spec, vel_range=[22, 127])
        self.assertEqual(mi.evaluate(fake_meas(spec, lv), spec2)[0], [])

    def test_hot_note_fails_and_trim_fixes_it(self):
        spec = dict(BASE)
        lv = even(self.keys, self.vels)
        for v in self.vels:
            lv[60][v] += 5.0
        probs = mi.evaluate(fake_meas(spec, lv), spec)[0]
        self.assertTrue(any("key 60" in p and "off its neighbours" in p for p in probs), probs)
        spec2 = dict(spec, trim_db={"60": -5.0})
        self.assertEqual(mi.evaluate(fake_meas(spec, lv), spec2)[0], [])

    def test_unpitched_skips_neighbours(self):
        spec = dict(BASE, pitched=False)
        lv = even(self.keys, self.vels)
        for v in self.vels:
            lv[60][v] += 9.0                   # a kit's snare may be louder than its kick
        self.assertEqual(mi.evaluate(fake_meas(spec, lv, pitched=False), spec)[0], [])

    def test_stale_measurement_fails(self):
        spec = dict(BASE)
        meas = fake_meas(spec, even(self.keys, self.vels))
        spec2 = dict(spec, sfz_overrides=[{"opcodes": {"amp_veltrack": 50}}])
        self.assertTrue(any("out of date" in p for p in mi.evaluate(meas, spec2)[0]))

    def test_check_report(self):
        cat = {"old": {"engine": "surge", "source": "x", "range": [0, 127]},
               "new": dict(BASE, group_file="drums.json"), "unmeasured": dict(BASE, group_file="drums.json")}
        rep = check.Report()
        fails = check.check_instrument_levels(rep, cat, {"new": fake_meas(BASE, even(self.keys, self.vels))})
        self.assertEqual(fails, ["unmeasured not measured (run measure_instrument.py unmeasured)"])
        rep = check.Report()
        cat.pop("unmeasured")
        self.assertEqual(check.check_instrument_levels(rep, cat, {"new": fake_meas(BASE, even(self.keys, self.vels))}), [])


class RecordedIR(Temp):
    def setUp(self):
        super().setUp()
        self.libs, self.cache = self.dir / "libs", self.dir / "cache"
        (self.libs / "irlib").mkdir(parents=True)
        self.saved = (paths.LIBS, fx.CACHE)
        paths.LIBS, fx.CACHE = self.libs, self.cache
        sr = 44100
        x = np.zeros(sr)
        x[441] = 1.0                            # 10 ms of silence, then a decaying tail
        x[442:] = 0.2 * np.exp(-np.arange(sr - 442) / 4000.0)
        sf.write(str(self.libs / "irlib" / "mono.wav"), x, sr, subtype="FLOAT")

    def tearDown(self):
        paths.LIBS, fx.CACHE = self.saved
        super().tearDown()

    def test_resample_trim_normalize(self):
        p = fx.load_ir("irlib/mono.wav", 48000, predelay_ms=5.0, tail_s=0.5)
        y, sr = sf.read(str(p), always_2d=True)
        self.assertEqual(sr, 48000)
        self.assertEqual(y.shape[1], 2)
        self.assertEqual(len(y), int(0.005 * 48000) + int(0.5 * 48000))
        self.assertLess(np.argmax(np.abs(y[:, 0])), int(0.005 * 48000) + 100)   # onset silence cut, pre-delay added
        self.assertAlmostEqual(float(np.sum(y[:, 0] ** 2)), 1.0, places=4)
        self.assertEqual(float(abs(y[-1, 0])), 0.0)                             # faded tail

    def test_cutoffs_change_the_file_and_cache(self):
        a = fx.load_ir("irlib/mono.wav", 48000)
        b = fx.load_ir("irlib/mono.wav", 48000, low_cut_hz=300, high_cut_hz=5000)
        self.assertNotEqual(a, b)
        self.assertEqual(a, fx.load_ir("irlib/mono.wav", 48000))

    def test_missing_ir(self):
        with self.assertRaisesRegex(FileNotFoundError, "setup.py --libs nolib"):
            fx.load_ir("nolib/x.wav")

    def test_named_irs_point_into_locked_libraries(self):
        lock = json.loads((Path(catalogue.HERE) / "assets.lock.json").read_text(encoding="utf-8"))
        names = {l["name"] for l in lock["libraries"]}
        for n, rel in fx.IR_FILES.items():
            self.assertIn(rel.split("/")[0], names, n)


class Credits(unittest.TestCase):
    def test_credit_files_match_the_lock(self):
        import credits
        libs = credits.libraries()
        self.assertEqual(credits.OUT.read_text(encoding="utf-8"), credits.music_credits(libs),
                         "run tools/music/credits.py")
        self.assertEqual(credits.GAME.read_text(encoding="utf-8"), credits.game_text(libs), "run tools/music/credits.py")

    def test_cc_by_libraries_have_credit_lines(self):
        import credits
        for l in credits.libraries():
            if "CC BY" in l["licence"]:
                self.assertTrue(l.get("credit"), l["name"])


if __name__ == "__main__":
    unittest.main()
