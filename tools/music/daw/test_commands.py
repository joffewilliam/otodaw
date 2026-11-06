"""Tests for daw/commands.py (the daw.py command line) and daw/measure.py.

    python tools/music/daw/test_commands.py            all tests
    python tools/music/daw/test_commands.py pattern    tests whose name contains "pattern"

Each test makes its own song in a new temp folder (generated audio, no downloads), so tests don't
depend on each other or on their order. Edit and track caches go to the temp folder.

Two tests use real files and caches:
  test_measure_test_song   measures songs/daw_test_riddim.song.toml (needs the EDMProd reference
                           project and the starter-kit bass on disk) and checks the hot mix is flagged.
  test_synth               builds a Surge XT growl through framework/sound.py. The first run on a
                           machine takes about 2 minutes (Surge loads and calibrates the patch); after
                           that the plugin render is cached and it takes about a second.

Covers: tokenizing, every command on a temp song, the stdin batch stopping at a failing line with the
song as it was before that line, undo and the 50-version history, show, render files, measure flags
(hot mix, loudest bus, few layers, missing fill, out of key, clip peaks), and the resample paths
(synth, track, group).
"""
from __future__ import annotations

import io
import math
import shutil
import sys
import tempfile
import time
from pathlib import Path

import numpy as np
import soundfile as sf

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from daw import commands as C  # noqa: E402
from daw import edit as ed  # noqa: E402
from daw.song import Song  # noqa: E402

SR = 48000
ROOT = Path(tempfile.mkdtemp(prefix="daw_cmd_test_"))
TEST_SONG = Path(__file__).resolve().parents[1] / "songs" / "daw_test_riddim.song.toml"


def tone(midi, secs, decay=0.0, amp=0.5, harmonics=1):
    t = np.arange(int(secs * SR)) / SR
    f = 440 * 2 ** ((midi - 69) / 12)
    x = sum(amp / k * np.sin(2 * np.pi * f * k * t) for k in range(1, harmonics + 1)) * np.exp(-decay * t)
    return np.stack([x, x]).astype(np.float32)


class Env:
    """A temp folder with generated samples and a Session on <dir>/t.song.toml."""

    def __init__(self, name):
        self.dir = ROOT / name
        self.dir.mkdir(parents=True)
        ed.CACHE_DIR = self.dir / "edits"
        ed.CACHE_DIR.mkdir()
        C.REPORTS = self.dir / "reports"
        C.Session.DISK_CACHE = False
        self.files = {}
        for n, x in (("hit", tone(45, 0.12, decay=35, amp=0.9)), ("bass", tone(36, 4.0, amp=0.5, harmonics=4)),
                     ("pad", tone(60, 3.0, amp=0.1)), ("off", tone(37, 1.0, amp=0.95))):   # off = C#2, not in C minor
            p = self.dir / f"{n}.wav"
            sf.write(str(p), x.T, SR, subtype="FLOAT")
            self.files[n] = p.as_posix()
        self.path = self.dir / "t.song.toml"
        self.s = C.Session(self.path)

    def run(self, line):
        return self.s.run(C.tokenize(line))

    def fails(self, line, match):
        before = self.path.read_text(encoding="utf-8") if self.path.exists() else None
        try:
            self.run(line)
        except C.CommandError as e:
            assert match in str(e), f"'{line}': error '{e}' lacks '{match}'"
            after = self.path.read_text(encoding="utf-8") if self.path.exists() else None
            assert after == before, f"'{line}' failed but changed the song file"
            return str(e)
        raise AssertionError(f"'{line}' did not fail (expected '{match}')")

    def basic(self, bars=8):
        self.run(f'new key="C minor" bpm=120 bars={bars}')
        self.run(f'sample hit "{self.files["hit"]}"')
        self.run(f'sample bass "{self.files["bass"]}" chop beats 0.5')
        self.run(f'sample pad "{self.files["pad"]}"')
        self.run("track add kick")
        self.run("track add bass_a")
        self.run("track add pad")
        return self


# ---------------------------------------------------------------- parsing
def test_tokenize():
    assert C.tokenize('new key="D# minor" bpm=140') == ["new", "key=D# minor", "bpm=140"]
    assert C.tokenize("clip sub 9-16 sub notes '1 . . - | 1 . 5, .'  # the sub") == \
        ["clip", "sub", "9-16", "sub", "notes", "1 . . - | 1 . 5, ."]
    assert C.tokenize("   # only a comment") == []
    assert C.tokenize('sample x "a b.wav" tune D#1') == ["sample", "x", "a b.wav", "tune", "D#1"]
    try:
        C.tokenize('new key="F minor')
    except C.CommandError as e:
        assert "quote" in str(e)
    else:
        raise AssertionError("an open quote must fail")
    assert C.split_edits(["tune", "D#1", "trim", "0", "1.8s,", "fade", "out", "40ms"]) == ["tune D#1", "trim 0 1.8s", "fade out 40ms"]


# ---------------------------------------------------------------- commands
def test_new_song_section():
    e = Env("new")
    e.fails("track add kick", "new key=")
    out = e.run('new key="C minor" bpm=120 bars=8')
    assert e.path.exists() and "120 BPM" in out[0]
    e.fails('new key="F minor"', "already exists")
    e.fails("new bpm=120", "")  # exists error comes first
    e.run("song bars=16 bpm=125")
    sg = Song.load(e.path)
    assert sg.info.bars == 16 and sg.info.bpm == 125
    e.run("section intro 1-8 drop 9-16")
    assert [x.name for x in Song.load(e.path).info.sections] == ["intro", "drop"]
    e.fails("section outro 9-20", "run past")
    e.run("section remove intro")
    assert [x.name for x in Song.load(e.path).info.sections] == ["drop"]
    e.fails("frobnicate", "unknown command")
    assert "did you mean" in e.fails("secton a 1-2", "unknown command")


def test_sample_edits():
    e = Env("sample").basic()
    out = e.run(f'sample b2 "{e.files["bass"]}" trim 0 2b, fade out 20ms pitch -12')
    sd = Song.load(e.path).samples["b2"]
    assert sd.edits == ["trim 0 2b", "fade out 20ms", "pitch -12"], sd.edits
    assert "1.00 s" in out[1] and "C1" in out[1], out          # 2 beats at 120 BPM, an octave down
    e.run("sample b2 + normalize -3")
    assert Song.load(e.path).samples["b2"].edits[-1] == "normalize -3"
    e.run("sample b3 bass pitch 12")                              # copy another song sample
    sd3 = Song.load(e.path).samples["b3"]
    assert sd3.edits == ["chop beats 0.5", "pitch 12"] and sd3.from_ == Song.load(e.path).samples["bass"].from_
    out = e.run("sample bass")
    assert "16 slices" in out[0] and "C2" in out[0], out          # 4 s at 120 BPM = 8 beats = 16 halves
    e.fails("sample b2 + stretch fast", "not a number")
    e.fails("sample x nothing_like_this_exists_anywhere", "not a file or a library id")
    e.run("sample remove b3")
    assert "b3" not in Song.load(e.path).samples
    out = e.run("audition bass.3")
    assert (e.dir / "reports" / "t" / "audition" / "bass_3.wav").exists() and "0.25 s" in out[0], out


def test_tracks_groups_returns():
    e = Env("tracks").basic()
    e.run("group drums kick vol=-3")
    e.run("group low bass_a")
    e.run("return verb reverb size=60% wet=100% vol=-3")
    e.run("send pad verb -12")
    e.run("sidechain bass_a pad from kick depth=8dB release=150ms")
    sg = Song.load(e.path)
    assert sg.track("kick").group == "drums" and sg.track("drums").kind == "group" and sg.track("drums").volume_db == -3
    assert sg.track("verb").kind == "return" and sg.track("verb").fx == ["reverb size=60% wet=100%"]
    assert sg.track("pad").sends == {"verb": -12.0}
    assert sg.track("bass_a").sidechain == {"from": "kick", "depth_db": 8.0, "release_ms": 150.0}
    e.run("track set pad vol=-6 pan=0.3 mute")
    t = Song.load(e.path).track("pad")
    assert (t.volume_db, t.pan, t.mute) == (-6.0, 0.3, True)
    e.run("track pad unmute")                                   # forgiving form of track set
    assert not Song.load(e.path).track("pad").mute
    e.fails("track add kick", "already exists")
    e.fails("track set pad vol=20", "outside")
    e.fails("send pad nowhere -3", "not a return")
    e.fails("sidechain pad from nobody", "no such track")
    e.run("sidechain pad off")
    e.run("send pad verb off")
    e.run("track rename pad keys")
    assert Song.load(e.path).has_track("keys")
    e.fails("track remove kick", "")                            # used by sidechain on bass_a
    e.run("track remove keys")
    assert not Song.load(e.path).has_track("keys")


def test_fx_and_automate():
    e = Env("fx").basic()
    e.run("fx bass_a add eq lowcut 120Hz")
    e.run("fx bass_a add filter lp 3kHz res=0.3")
    e.run("fx bass_a ott 35%")                                  # forgiving: fx <track> <effect> = add
    e.run("fx bass_a add sat 6dB at=1")
    assert Song.load(e.path).track("bass_a").fx == ["sat 6dB", "eq lowcut 120Hz", "filter lp 3kHz res=0.3", "ott 35%"]
    e.run("fx bass_a set ott 50%")
    e.run("fx bass_a set filter res=0.2")
    ch = Song.load(e.path).track("bass_a").fx
    assert ch[3] == "ott 50%" and ch[2] == "filter lp 3kHz res=0.2", ch
    e.run("fx bass_a set 1 clip 3dB")
    assert Song.load(e.path).track("bass_a").fx[0] == "clip 3dB"
    e.fails("fx bass_a add eq bell 1kHz 9dB", "outside")
    e.fails("fx bass_a add wobble", "unknown effect")
    e.fails("fx bass_a set ott depth=300%", "outside")
    out = e.run("automate bass_a cutoff 1:250Hz 4.5:1.2kHz 5:3kHz")
    a = Song.load(e.path).automation[0]
    assert a.fx == 3 and a.points == [[1.0, 250.0], [4.5, 1200.0], [5.0, 3000.0]], (a, out)
    e.run("fx bass_a add gain 0dB at=1")                         # automation follows its effect (song.py fix)
    assert Song.load(e.path).automation[0].fx == 4
    e.run("fx bass_a remove 1")
    assert Song.load(e.path).automation[0].fx == 3
    e.run("automate pad volume 1:0 4.9:0 5:-10dB")
    assert Song.load(e.path).automation[1].param == "volume_db"
    e.fails("automate bass_a ratio 1:2", "no effect on bass_a has 'ratio'")
    e.fails("automate bass_a cutoff 1:30kHz", "outside")
    e.run("fx bass_a add filter hp 40Hz")
    e.fails("automate bass_a cutoff 1:300Hz", "add fx=")
    e.run("automate bass_a cutoff 1:300Hz fx=5")
    e.run("automate bass_a cutoff off fx=5")
    e.run("fx bass_a remove 5")
    e.run("fx bass_a remove filter")
    assert all(x.fx is None for x in Song.load(e.path).automation), "removing an effect drops its automation"
    assert "eq:" in "\n".join(e.run("fx list"))


def test_clips():
    e = Env("clips").basic()
    out = e.run("clip kick 1-8 hit loop gain=-3")
    c = Song.load(e.path).clips[0]
    assert c.loop and c.gain_db == -3 and c.bars == [1, 8], c
    e.run("clip bass_a 2:1.5 bass.1 beats=0.5")
    c = Song.load(e.path).clips[1]
    assert (c.bars, c.beat, c.beats, c.sample) == ([2, 2], 1.5, 0.5, "bass.1"), c
    e.run("clip bass_a 3:4 bass.2 beats=2")                     # crosses into bar 4
    assert Song.load(e.path).clips[2].bars == [3, 4]
    e.run('clip pad 1-4 bass notes "1 . . - | 3 . 5, ." glide=60ms')
    c = Song.load(e.path).clips[3]
    assert c.is_note and c.glide_ms == 60 and c.notes == "1 . . - | 3 . 5, ."
    e.run("clip pad 5-8 pad start=0.5")
    assert Song.load(e.path).clips[4].start == 0.5
    e.fails("clip bass_a 1 bass.99", "slice 99")
    e.fails("clip bass_a 1-9 bass", "run past")
    e.fails("clip bass_a 1 nosuch", "no sample")
    e.fails('clip pad 1-2 bass notes "1 2 3" loop', "for audio clips")
    e.fails("clip bass_a 1 bass speed=2", "unknown clip option")
    out = e.run("clip bass_a")
    assert "2 clips" in out[0], out
    e.run("clip remove bass_a 3-4")
    assert len(Song.load(e.path).clips_on("bass_a")) == 1
    e.fails("clip remove bass_a 6-8", "no clips")


def test_pattern():
    e = Env("pattern").basic()
    out = e.run('pattern bass_a 1-4 bass "0 1 - 2 . - 8 - | 0 1 - - 12 . - 3" loop')
    sg = Song.load(e.path)
    cl = [c for _, c in sg.clips_on("bass_a")]
    assert len(cl) == 16, len(cl)                               # 4 + 4 hits per 2 bars, 4 bars
    first = [(c.bars, c.beat, c.beats, c.sample, c.loop) for c in cl[:4]]
    assert first == [([1, 1], 1.0, 0.5, "bass.0", True), ([1, 1], 1.5, 0.5, "bass.1", True),
                     ([1, 1], 2.5, 1.0, "bass.2", True), ([1, 1], 4.0, 0.5, "bass.8", True)], first
    assert (cl[6].bars, cl[6].beat, cl[6].sample) == ([2, 2], 3.0, "bass.12")
    assert "4.0 per bar" in out[0], out
    e.run('pattern kick 1-8 hit "x x x x"')
    assert len(Song.load(e.path).clips_on("kick")) == 32
    e.run('pattern kick 1-8 hit "x . . . . . . . | - - - - x . . ."')   # replaces
    k = [c for _, c in Song.load(e.path).clips_on("kick")]
    assert len(k) == 8 and k[0].beats == 4.0 and (k[1].bars, k[1].beat, k[1].beats) == ([2, 2], 3.0, 2.0), k[:2]
    e.run('pattern kick 1-8 hit "x - - -" add')
    assert len(Song.load(e.path).clips_on("kick")) == 16
    e.run('pattern pad 1-2 pad "x . . . . -" step=1/8')       # 6 eighths, repeats every 3 beats
    p = [c for _, c in Song.load(e.path).clips_on("pad")]
    assert [(c.bars[0], c.beat, c.beats) for c in p] == [(1, 1.0, 2.5), (1, 4.0, 2.5), (2, 3.0, 2.0)], p
    e.run('pattern bass_a 1-2 bass "x . . . . . . . . . . ." step=1/8')   # a hold across the bar line
    h = [c for _, c in Song.load(e.path).clips_on("bass_a") if c.bars[0] <= 2]
    assert (h[0].bars, h[0].beats, h[1].bars, h[1].beat, h[1].beats) == ([1, 2], 6.0, [2, 2], 3.0, 2.0), h
    e.fails('pattern kick 1-8 hit "x x x x x"', "5 steps")
    e.fails('pattern bass_a 1-2 bass "0 99 - -"', "slice 99")
    e.fails('pattern kick 1-8 nosuch "x x x x"', "no sample")


def test_batch_stops_at_failing_line():
    e = Env("batch")
    text = "\n".join([
        f'new key="C minor" bpm=120 bars=8',
        f'sample hit "{e.files["hit"]}"   # the kick',
        "",
        "# a comment line",
        "track add kick",
        "clip kick 1-8 hit loop",
        "fx kick add clip 99dB",           # line 7 fails: clip drive is 0..24 dB
        "track add never",
    ])
    lines, ok = C.run_batch(e.s, text)
    assert not ok
    joined = "\n".join(lines)
    assert "line 7 failed: fx kick add clip 99dB" in joined and "outside" in joined, joined
    assert "4 commands before line 7 are saved" in joined, joined
    sg = Song.load(e.path)
    assert sg.has_track("kick") and len(sg.clips) == 1 and not sg.has_track("never") and sg.track("kick").fx == []
    lines, ok = C.run_batch(e.s, "track add never\nshow")
    assert ok and Song.load(e.path).has_track("never") and lines[-1] == "ok: 2 commands"


def test_undo_and_history():
    e = Env("undo").basic()
    n0 = len(e.s.history())
    e.run("track add extra")
    e.run("track set extra vol=-6")
    e.run("undo")
    assert Song.load(e.path).track("extra").volume_db == 0.0
    e.run("undo")
    assert not Song.load(e.path).has_track("extra")
    assert len(e.s.history()) == n0
    e.run("undo 2")
    assert not Song.load(e.path).has_track("pad") and not Song.load(e.path).has_track("bass_a")
    e.fails("undo 999", "outside 1 .. 50")
    e.fails(f"undo {len(e.s.history()) + 1}", "can be undone")
    for i in range(55):
        e.run(f"song bars={10 + i}")
    assert len(e.s.history()) == C.HISTORY_KEEP
    assert e.s.history_dir.parent.name == ".history" and e.s.history_dir.parent.parent == e.dir
    e.run("show")                                                # read-only: no new version
    assert len(e.s.history()) == C.HISTORY_KEEP
    e2 = Env("undo_new")
    e2.run('new key="C minor"')
    e2.run("undo")
    assert not e2.path.exists(), "undo of new removes the file"


def test_show():
    e = Env("show").basic()
    e.run("group low bass_a")
    e.run("section a 1-4 b 5-8")
    e.run("clip kick 1-8 hit loop")
    e.run('pattern bass_a 5-8 bass "0 1 2 3"')
    e.run("track set pad mute")
    e.run("clip pad 1-2 pad")
    out = e.run("show")
    rows = {ln.split()[0]: ln for ln in out if ln.strip()}
    assert rows["kick"].endswith("1======="), rows["kick"]
    assert rows["bass_a"].endswith("....4444"), rows["bass_a"]
    assert "pad M" in rows["pad"] and rows["layers"].endswith("11112222"), rows["layers"]
    assert any(ln.startswith("low (group)") for ln in out)
    out = e.run("show 5-8 sound")
    rows = {ln.split()[0]: ln for ln in out if ln.strip()}
    assert rows["bass_a"].endswith("####") and rows["layers"].endswith("2222"), out
    out = e.run("show sections")
    assert "4/4" in "\n".join(out) and out[-1].split()[0] == "layers", out


def test_render_writes_files():
    e = Env("render").basic()
    e.run("clip kick 1-8 hit loop")
    e.run('pattern bass_a 1-8 bass "0 1 2 3"')
    e.run("section drop 1-8")
    out = e.run("render 1-2")
    wav = e.dir / "reports" / "t" / "t_b1-2.wav"
    assert wav.exists() and wav.with_suffix(".mp3").exists(), out
    assert "before master" in out[1] and "rms dB bars 1-2" in out[3], out
    x, sr = sf.read(str(wav))
    assert abs(len(x) / sr - 4.0) < 0.01, len(x) / sr          # 2 bars at 120 BPM
    e.run("render drop nomp3")
    assert (e.dir / "reports" / "t" / "t_drop.wav").exists()


def test_measure_flags_on_generated_song():
    e = Env("measure").basic()
    e.run(f'sample off "{e.files["off"]}"')
    e.run("section drop 1-8")
    e.run("group low bass_a vol=+12")
    e.run("clip kick 1-8 hit loop")
    e.run('pattern bass_a 1-8 bass "0 1 2 3"')
    e.run("clip pad 1-8 off loop gain=+1")                     # out of key, and over 0 dBFS
    out = e.run("measure drop")
    from daw import measure as M
    rep = M.measure(e.s.song, (1, 8), renderer=e.s.renderer())
    codes = {c for c, _ in rep.flags}
    text = "\n".join(out)
    assert "hot_premaster" in codes and "too hot" in text, text
    assert rep.data["loudest"][0] == "low", rep.data["loudest"]
    assert "few_layers" in codes, codes                         # 3 layers; reference drops 7.5-10
    assert "no_fill" in codes, codes
    assert any(c == "out_of_key" and "off" in t for c, t in rep.flags), rep.flags
    assert any(c == "clip_peak" and "off" in t for c, t in rep.flags), rep.flags
    assert "genre check" in text


def test_measure_test_song():
    """The core agent's test song arrived hot: measure must say so and name the bass group."""
    if not TEST_SONG.exists():
        raise AssertionError(f"missing {TEST_SONG}")
    d = ROOT / "real"
    d.mkdir()
    p = d / TEST_SONG.name
    shutil.copy(TEST_SONG, p)
    ed.CACHE_DIR = None                                          # the real edit cache (the samples are real)
    C.Session.DISK_CACHE = True
    C.REPORTS = d / "reports"
    s = C.Session(p)
    from daw import measure as M
    rep = M.measure(s.song, (1, 24), renderer=s.renderer())
    codes = {c for c, _ in rep.flags}
    text = "\n".join(rep.lines())
    assert rep.data["premaster_peak"] > 0.5 and rep.data["clipped_pct"] > 10, (rep.data["premaster_peak"], rep.data["clipped_pct"])
    assert "hot_premaster" in codes and "master_clipper" in codes, text
    assert rep.data["loudest"][0] == "bass", rep.data["loudest"]
    assert "loudest is bass (group)" in text and "in bass: sub" in text, text


def test_resample_track_and_group():
    e = Env("resample").basic()
    e.run("group low bass_a")
    e.run("fx bass_a add filter lp 400Hz")
    e.run('pattern bass_a 1-2 bass "0 1 2 3"')
    e.run("clip pad 1-2 pad")
    out = e.run("sample trk resample track bass_a 1-2 chop beats 1")
    sg = Song.load(e.path)
    assert sg.samples["trk"].from_ == "resample" and sg.samples["trk"].edits == ["resample track bass_a 1-2", "chop beats 1"]
    assert "4.00 s" in out[1] and "8 slices" in out[1] and "C2" in out[1], out
    e.run("sample grp resample group low 1-2")
    smp = e.s.renderer().editor.get("grp")
    assert smp.x.shape[1] == 4 * SR and np.abs(smp.x).max() > 0.05
    # the resample follows the track: change the filter and the sample changes
    a = e.s.renderer().editor.get("trk").x.copy()
    e.run("fx bass_a set filter cutoff=2kHz")
    b = e.s.renderer().editor.get("trk").x
    assert np.abs(a - b).max() > 1e-3, "resample track must follow edits to the track"
    e.run("track add re")
    e.run('pattern re 3-4 trk "0 1 2 3"')
    out = e.run("render 3-4 nomp3")
    assert "rendered bars 3-4" in out[0]
    e.fails("sample bad resample group bass_a 1-2", "is a track track")


def test_synth():
    e = Env("synth")
    ed.CACHE_DIR = None                                          # the plugin render cache makes repeats fast
    e.run('new key="D# minor" bpm=140 bars=4')
    t0 = time.time()
    out = e.run("synth g1 growl seed=3 chop beats 1")
    sg = Song.load(e.path)
    assert sg.samples["g1"].edits == ["resample synth growl seed=3", "chop beats 1"], sg.samples["g1"].edits
    assert "D#2" in out[1] and "slices" in out[1], out          # the song key root in octave 2
    e.run("track add growl")
    e.run('pattern growl 1-4 g1 "0 1 - 2"')
    out = e.run("render 1-4 nomp3")
    assert "rendered" in out[0]
    lines = e.run("synth")
    assert any(ln.startswith("growl:") for ln in lines)
    print(f"  synth build {time.time() - t0:.1f} s")


TESTS = [test_tokenize, test_new_song_section, test_sample_edits, test_tracks_groups_returns, test_fx_and_automate,
         test_clips, test_pattern, test_batch_stops_at_failing_line, test_undo_and_history, test_show,
         test_render_writes_files, test_measure_flags_on_generated_song, test_measure_test_song,
         test_resample_track_and_group, test_synth]

if __name__ == "__main__":
    pick = sys.argv[1:]
    bad = 0
    for t in TESTS:
        if pick and not any(p in t.__name__ for p in pick):
            continue
        t0 = time.time()
        try:
            t()
            print(f"PASS {t.__name__} ({time.time() - t0:.1f} s)")
        except Exception as ex:  # report every test, then fail
            bad += 1
            import traceback
            print(f"FAIL {t.__name__}: {ex!r}")
            traceback.print_exc()
    shutil.rmtree(ROOT, ignore_errors=True)
    sys.exit(1 if bad else 0)
