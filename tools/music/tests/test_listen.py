"""Audio analyzer wrapper and key check tests (tools/music/listen.py, check.check_key). Headless,
about 10 s:

    "D:\\New folder\\tools\\music\\venv\\Scripts\\python.exe" tools/music/tests/test_listen.py

The analyzer test renders a 12 s C major chord to a temp WAV and runs the pinned cli.exe on it; it
is skipped when the analyzer is not installed.
"""
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import soundfile as sf

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import check  # noqa: E402
import listen  # noqa: E402


class KeyNames(unittest.TestCase):
    def test_key_pc(self):
        self.assertEqual(listen.key_pc("E major"), (4, False))
        self.assertEqual(listen.key_pc("c# minor"), (1, True))
        self.assertEqual(listen.key_pc("Bb major"), (10, False))
        self.assertIsNone(listen.key_pc("H major"))
        self.assertIsNone(listen.key_pc("E"))

    def test_keys_agree(self):
        self.assertEqual(listen.keys_agree("E major", "E major"), "same")
        self.assertEqual(listen.keys_agree("Db major", "C# major"), "same")
        self.assertEqual(listen.keys_agree("C# minor", "E major"), "relative")
        self.assertEqual(listen.keys_agree("C major", "A minor"), "relative")
        self.assertIsNone(listen.keys_agree("A major", "E major"))
        self.assertIsNone(listen.keys_agree("E minor", "E major"))


class KeyCheck(unittest.TestCase):
    def run_check(self, declared, heard):
        rep = check.Report()
        check.check_key(rep, SimpleNamespace(key=declared), heard)
        return rep

    def test_agree_passes(self):
        rep = self.run_check("C# minor", {"key": "E major", "key_confidence": 0.7})
        self.assertEqual((rep.fails, rep.warns), (0, 0))
        self.assertIn("relative key", rep.lines[0])

    def test_disagree_warns_never_fails(self):
        rep = self.run_check("A major", {"key": "E major", "key_confidence": 0.7})
        self.assertEqual((rep.fails, rep.warns), (0, 1))

    def test_skipped_without_key_or_analysis(self):
        self.assertEqual(self.run_check("", {"key": "E major", "key_confidence": 0.7}).lines, [])
        self.assertEqual(self.run_check("E major", None).lines, [])


class Analyzer(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="listen_test_"))
        self.old = os.environ.get("MUSIC_ANALYZER")

    def tearDown(self):
        if self.old is None:
            os.environ.pop("MUSIC_ANALYZER", None)
        else:
            os.environ["MUSIC_ANALYZER"] = self.old
        shutil.rmtree(self.dir, ignore_errors=True)

    def test_missing_analyzer_is_one_line(self):
        os.environ["MUSIC_ANALYZER"] = str(self.dir / "nope" / "cli.exe")
        out = self.dir / "analysis.txt"
        text, err = listen.finish(listen.start(self.dir / "x.wav", out), out)
        self.assertIsNone(text)
        self.assertIn("audio analyzer not found", err)
        self.assertNotIn("\n", err)
        self.assertFalse(out.exists())
        text, err = listen.compare(self.dir / "a.wav", self.dir / "b.wav", self.dir / "compare.txt")
        self.assertIn("audio analyzer not found", err)

    def test_chord_report(self):
        if not listen.analyzer_exe().exists():
            self.skipTest(f"analyzer not installed at {listen.analyzer_exe()}")
        sr = 48000
        t = np.arange(12 * sr) / sr
        x = sum(np.sin(2 * np.pi * 440 * 2 ** ((m - 69) / 12) * t) for m in (60, 64, 67, 72)) * 0.1
        wav = self.dir / "chord.wav"
        sf.write(str(wav), np.stack([x, x], axis=1), sr, subtype="PCM_24")
        out = self.dir / "analysis.txt"
        text, err = listen.finish(listen.start(wav, out), out)
        self.assertIsNone(err)
        d = listen.parse(text)
        self.assertIsNotNone(listen.keys_agree("C major", d["key"]), d.get("key"))
        self.assertEqual(sorted(d["bands"]), sorted(listen.BANDS))
        self.assertGreater(d["centroid_hz"], 0)
        self.assertIsNotNone(d["crest_db"])
        lines = listen.summary_lines(d, bar_s=2.0)
        self.assertTrue(lines[0].startswith("key "))
        for line in lines:
            line.encode("ascii")   # the summary prints on any console
        text, err = listen.compare(wav, wav, self.dir / "compare.txt")
        self.assertIsNone(err)
        self.assertEqual(listen.compare_lines(text), [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
