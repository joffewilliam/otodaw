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
import os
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
from daw import layout  # noqa: E402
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
    """A temp folder with generated samples and a Session on <dir>/t.song.toml (who = claude unless
    given)."""

    def __init__(self, name, who="claude"):
        self.dir = ROOT / name
        self.dir.mkdir(parents=True)
        ed.CACHE_DIR = self.dir / "edits"
        ed.CACHE_DIR.mkdir()
        C.REPORTS = self.dir / "reports"
        C.Session.DISK_CACHE = False
        C.Session.LOCK_TIMEOUT = 600.0
        self.files = {}
        for n, x in (("hit", tone(45, 0.12, decay=35, amp=0.9)), ("bass", tone(36, 4.0, amp=0.5, harmonics=4)),
                     ("pad", tone(60, 3.0, amp=0.1)), ("off", tone(37, 1.0, amp=0.95))):   # off = C#2, not in C minor
            p = self.dir / f"{n}.wav"
            sf.write(str(p), x.T, SR, subtype="FLOAT")
            self.files[n] = p.as_posix()
        self.path = self.dir / "t.song.toml"
        self.s = C.Session(self.path, who=who)

    def run(self, line):
        return self.s.run(C.tokenize(line))

    def other(self, who="user"):
        """Another session on the same song (the editor, or a second agent)."""
        return C.Session(self.path, who=who)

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
        self.run(f'new key="C minor" bpm=120 bars={bars} genre=riddim')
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
    e.run("track mute pad")                                     # the natural form
    assert Song.load(e.path).track("pad").mute
    e.run("track unmute pad")
    assert not Song.load(e.path).track("pad").mute
    e.fails("track mute", "track mute <track>")
    e.fails("track unmute nosuch", "no track 'nosuch'")
    e.fails("track add kick", "already exists")
    e.fails("track set pad vol=20", "outside")
    e.fails("send pad nowhere -3", "no such track")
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
    e.fails("fx bass_a add eq bell 1kHz 20dB", "outside")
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
    out = e.run("clip kick 5 hit stretch=1.5")                  # the Rust editor plays it
    assert Song.load(e.path).clips[5].stretch == 1.5 and "stretched 1.5x" in out[0], out
    e.run("undo")
    e.fails("clip kick 5 hit stretch=5", "stretch")
    out = e.run("clip kick 6 hit transpose=-3.5 warp=128 warp_markers=0.05:1,0.1:2")   # the Rust editor plays it
    c = Song.load(e.path).clips[-1]
    assert (c.transpose, c.warp, c.warp_bpm, c.warp_markers) == (-3.5, True, 128.0, [[0.05, 1.0], [0.1, 2.0]]), c
    assert "transposed -3.5 st" in out[0] and "warped at 128 bpm" in out[0], out
    e.run("clip set kick 6 transpose=2")
    assert [x for x in Song.load(e.path).clips if x.track == "kick" and x.bars[0] == 6][0].transpose == 2.0
    e.fails("clip kick 7 hit transpose=25", "transpose")
    e.fails("clip kick 7 hit warp_markers=0.05", "warp_markers '0.05'")
    e.run("clip remove kick 6")
    e.fails('clip pad 1-2 bass notes "1 2 3" stretch=2', "for audio clips")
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
    e.fails("undo 999", "outside 1 .. 500")
    e.fails(f"undo {len(e.s.history()) + 1}", "can be undone")
    for i in range(C.HISTORY_KEEP + 5):
        e.run(f"song bars={10 + i}")
    assert len(e.s.history()) == C.HISTORY_KEEP
    assert e.s.history_dir.parent.name == ".history" and e.s.history_dir.parent.parent == e.dir
    e.run("show")                                                # read-only: no new version
    assert len(e.s.history()) == C.HISTORY_KEEP
    e2 = Env("undo_new")
    e2.run('new key="C minor"')
    e2.run("undo")
    assert not e2.path.exists(), "undo of new removes the file"


def test_plugin_song_commands():
    """A song with hosted plugins (made by the Rust model) opens, lists, shows and saves from Python;
    Python can't add plugins or render them, and removing a plugin's last use drops its table."""
    e = Env("plugins").basic()
    text = e.path.read_text(encoding="utf-8")
    plug = ('[plugins.a1b2c3d4]\nname = "Surge XT Effects"\nid = "vst3:ABCDEF0123456789"\nformat = "vst3"\n'
            'params = [\n  { id = 12, name = "Mix", value = 0.5 },\n]\n\n'
            '[plugins.lead-1]\nname = "Vital"\nid = "clap:audio.vital.synth"\nformat = "clap"\n\n')
    text = text.replace("[[tracks]]", plug + "[[tracks]]", 1)
    text = text.replace('name = "kick"\n', 'name = "kick"\nfx = [\n  "plugin a1b2c3d4",\n]\n', 1)
    text = text.replace('name = "pad"\n', 'name = "pad"\ninstrument = "lead-1"\n', 1)
    text += '\n[[clips]]\ntrack = "pad"\nbars = [1, 2]\nsample = ""\nnotes = "1 . 5 ."\n'
    e.path.write_text(text, encoding="utf-8")
    assert "kick fx: 1. plugin a1b2c3d4 (Surge XT Effects, vst3)" in e.run("fx kick")[0]
    assert any('instrument: plugin "Vital"' in ln for ln in e.run("track"))
    e.run("show")
    e.run("clip pad")
    # no commands add plugins
    msg = "plugin effects are added with the Rust command line (daw-rs-rust) or the editor"
    e.fails("fx bass_a add plugin Surge", msg)
    e.fails("fx bass_a add plugin a1b2c3d4", msg)
    e.fails("fx bass_a plugin a1b2c3d4", msg)
    e.fails("fx kick set 1 plugin lead-1", msg)
    e.fails("return verb plugin a1b2c3d4", msg)
    # rendering is refused with one line, and the song is as it was
    want = ('track kick uses plugin "Surge XT Effects" (vst3); the Python renderer can\'t host plugins: '
            "render with --engine rust (daw-rs-rust) or the editor")
    e.fails("render all", want)
    e.fails("measure all", want)
    # other edits keep the plugins; removing the last use drops the table
    e.run("track set bass_a vol=-3")
    assert "[plugins.a1b2c3d4]" in e.path.read_text(encoding="utf-8")
    e.run("fx kick remove 1")
    t = e.path.read_text(encoding="utf-8")
    assert "[plugins.a1b2c3d4]" not in t and "[plugins.lead-1]" in t and 'instrument = "lead-1"' in t, t
    e.run("clip remove pad")
    e.run("track remove pad")
    assert "[plugins" not in e.path.read_text(encoding="utf-8")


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
    # the bus is hot, but at the -14 LUFS cap the master clipper never has to work
    assert rep.data["premaster_peak"] > 0.5 and rep.data["clipped_pct"] == 0, (rep.data["premaster_peak"], rep.data["clipped_pct"])
    assert "hot_premaster" in codes and "master_clipper" not in codes, text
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
    e.run('new key="D# minor" bpm=140 bars=4 genre=riddim')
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


# ---------------------------------------------------------------- editor step 1 (docs/editor.md)
def u(s, line):
    """Run a line on another session."""
    return s.run(C.tokenize(line))


def test_join_tokens_round_trip():
    for line in ['new key="D# minor" bpm=140', "clip sub 9-16 sub notes \"1 . 5' . | 1 . 5, .\"",
                 'note add "it\'s \\"loud\\" here"', "fx bass add eq lowcut 120Hz", 'sample x "a b#c.wav"']:
        toks = C.tokenize(line)
        assert C.tokenize(C.join_tokens(toks)) == toks, (line, C.join_tokens(toks))


def test_log_who_column():
    e = Env("who").basic()
    user = e.other("user")
    u(user, "track set kick vol=-3")
    e.fails("track set kick vol=99", "outside")
    log = (e.dir / "reports" / "t" / "commands.log").read_text(encoding="utf-8").splitlines()
    rows = [ln.split("\t") for ln in log]
    assert all(len(r) == 4 for r in rows), rows[:2]
    assert rows[0][1] == "claude" and rows[0][2] == "ok" and rows[0][3].startswith("new key=")
    assert rows[-2][1:] == ["user", "ok", "track set kick vol=-3"], rows[-2]
    assert rows[-1][1] == "claude" and rows[-1][2].startswith("error: ") and "outside" in rows[-1][2], rows[-1]
    try:
        C.Session(e.path, who="bad name")
    except C.SongError as ex:
        assert "who" in str(ex)
    else:
        raise AssertionError("a who with a space must fail")
    u(e.other("agent:codex"), "track set kick vol=-4")           # the editor's MCP server runs agents as agent:<name>
    last = (e.dir / "reports" / "t" / "commands.log").read_text(encoding="utf-8").splitlines()[-1].split("\t")
    assert last[1:] == ["agent:codex", "ok", "track set kick vol=-4"], last
    for bad in ("agent:", ":codex", "agent:co:dex"):
        try:
            C.Session(e.path, who=bad)
        except C.SongError:
            pass
        else:
            raise AssertionError(f"who '{bad}' must fail")
    import os
    old = {k: os.environ.pop(k) for k in list(os.environ) if k in ("DAW_WHO", "CLAUDECODE") or k.startswith("CODEX_")}
    try:
        assert C.default_who() == "agent"
        os.environ["CLAUDECODE"] = "1"
        assert C.default_who() == "claude"
        os.environ["DAW_WHO"] = "codex"
        assert C.default_who() == "codex"
    finally:
        os.environ.pop("DAW_WHO", None)
        os.environ.pop("CLAUDECODE", None)
        os.environ.update(old)


def test_reload_and_lock():
    import threading
    e = Env("lock").basic()
    user = e.other("user")
    u(user, "track set kick vol=-5")                         # the editor changes the file
    e.run("track set pad vol=-2")                            # the agent reloads first: the editor's edit stays
    sg = Song.load(e.path)
    assert sg.track("kick").volume_db == -5 and sg.track("pad").volume_db == -2
    lock = e.path.with_name(e.path.name + ".lock")
    assert not lock.exists(), "the lock goes after each command"
    # two sessions in two threads, each adding tracks: every change lands (no lost update)
    a, b = e.other("user"), e.other("codex")

    def add(s, p):
        for i in range(15):
            u(s, f"track add {p}{i}")
    ts = [threading.Thread(target=add, args=(a, "a")), threading.Thread(target=add, args=(b, "b"))]
    [t.start() for t in ts]
    [t.join() for t in ts]
    names = {t.name for t in Song.load(e.path).tracks}
    assert all(f"a{i}" in names and f"b{i}" in names for i in range(15)), sorted(names)
    # a lock held by a live process makes a command wait, then fail with who holds it
    import json
    import os
    lock.write_text(json.dumps({"pid": os.getpid(), "who": "codex", "command": "synth g1 growl", "since": "now"}))
    C.Session.LOCK_TIMEOUT = 0.3
    s2 = e.other("claude")
    for line in ("track add z", "show"):                     # reading commands wait too: they reload under the lock
        err = None
        try:
            u(s2, line)
        except C.CommandError as ex:
            err = str(ex)
        assert err and "busy" in err and "codex" in err and "synth g1 growl" in err, (line, err)
    assert not Song.load(e.path).has_track("z")
    # a stale lock (its process ended) is taken over
    import subprocess
    p = subprocess.Popen([sys.executable, "-c", "pass"])
    p.wait()
    lock.write_text(json.dumps({"pid": p.pid, "who": "codex", "command": "x", "since": "then"}))
    s2.lock.timeout = 5.0
    u(s2, "track add z")
    assert Song.load(e.path).has_track("z") and not lock.exists()
    # an empty lock (a process killed between making and filling it) is taken over once it is old
    lock.write_text("")
    old = time.time() - 60
    os.utime(lock, (old, old))
    s2.lock.timeout = 1.0
    u(s2, "track add empty_lock")
    assert Song.load(e.path).has_track("empty_lock") and not lock.exists()
    s2.lock.timeout = 5.0
    # a lock released while waiting: the command runs after it
    from daw.songlock import SongLock
    held = SongLock(e.path, "user").acquire()
    threading.Timer(0.4, held.release).start()
    t0 = time.time()
    u(s2, "track add z2")
    assert time.time() - t0 >= 0.35 and Song.load(e.path).has_track("z2")


def test_redo():
    e = Env("redo").basic()
    e.run("track add extra")
    e.run("track set extra vol=-6")
    out = e.run("undo 2")
    assert not Song.load(e.path).has_track("extra") and "2 can be redone" in out[0], out
    e.run("redo")
    assert Song.load(e.path).track("extra").volume_db == 0.0
    e.run("redo")
    assert Song.load(e.path).track("extra").volume_db == -6.0
    e.fails("redo", "nothing to redo")
    e.run("undo")
    e.run("track add other")                                  # a new change ends redo
    e.fails("redo", "nothing to redo")
    assert Song.load(e.path).track("extra").volume_db == 0.0
    e2 = Env("redo_new")
    e2.run('new key="C minor"')
    e2.run("undo")
    assert not e2.path.exists()
    e2.run("redo")
    assert e2.path.exists() and Song.load(e2.path).info.key == "C minor"
    e2.run("undo")                                            # undo and redo show in changes for the other side
    rows = C.ChangesLog(e2.dir / "reports" / "t").entries()
    assert [r["command"] for r in rows if "mark" not in r][-3:] == ["undo", "redo", "undo"], rows


def _clips(path, track):
    return [c for _, c in Song.load(path).clips_on(track)]


def _beat_pos_of(c):
    return (c.bars[0] - 1) * 4.0 + (c.beat - 1.0)


def test_clip_move_copy():
    e = Env("move").basic(bars=16)
    e.run("track add k2")
    e.run("clip kick 2 hit")                                  # bar 2 to its end
    e.run("clip kick 3:2.5 hit beats=0.5")
    e.run("clip pad 5-6 pad")
    out = e.run("clip move kick 2-3 to 6")
    k = _clips(e.path, "kick")
    assert [(c.bars, c.beat, c.beats) for c in k] == [([6, 6], 1.0, None), ([7, 7], 2.5, 0.5)], k
    assert "moved 2 kick clips: now bars 6-7" in out[0], out
    e.run("clip move kick 6 to 6:3")                          # half a bar: the clip keeps its length
    c = _clips(e.path, "kick")[0]
    assert (c.bars, c.beat, c.beats) == ([6, 7], 3.0, 4.0), c
    e.run("clip move kick 7:2.5 to 8:1")                      # from a beat: only the clip from beat 2.5 on
    k = _clips(e.path, "kick")
    assert [(c.bars[0], c.beat) for c in k] == [(6, 3.0), (8, 1.0)], k
    out = e.run("clip copy pad 5 to 9 track=k2")
    assert len(_clips(e.path, "pad")) == 1 and _clips(e.path, "k2")[0].bars == [9, 10], out
    assert "copied 1 pad clip to k2: the copies play bars 9-10" in out[0], out
    e.run("clip copy pad 5-6 to 13")
    assert [c.bars for c in _clips(e.path, "pad")] == [[5, 6], [13, 14]]
    assert len(out := e.run("clip copy pad 5-6 to 13")) == 2 and "1 of them land on an identical clip" in out[1], out
    assert len(_clips(e.path, "pad")) == 3                     # doubled, as asked, with the warning
    e.run("undo")
    e.fails("clip move pad 13 to 16", "run past")
    e.fails("clip move kick 1-16 to 1", "already at")
    e.fails("clip move kick 1 to 2", "no clips on kick start in bars 1-1")
    e.fails("clip move kick 6 to 9 track=nobody", "no track")
    e.fails("clip move kick 6 to 0", "bars start at 1")
    e.fails("clip move kick 6 to 7:5", "beats run 1 to 4.99")
    e.fails("clip move kick 6 9", "clip move <track> <bars> to")


def test_clip_positions_follow_the_bar():
    e = Env("posbar").basic(bars=16)
    e.run("clip kick 2 hit")
    e.s.need().signatures.extend([{"bar": 5, "num": 7, "den": 8}, {"bar": 6, "num": 5, "den": 4},
                                  {"bar": 7, "num": 12, "den": 8}, {"bar": 8, "num": 4, "den": 4}])
    assert "beats run 1 to 4.49 in bar 5 (7/8)" in e.fails("clip split kick 5:4.5", "beats run")
    assert "beats run 1 to 5.99 in bar 6 (5/4)" in e.fails("clip split kick 6:6", "beats run")
    assert "beats run 1 to 6.99 in bar 7 (12/8)" in e.fails("clip split kick 7:7", "beats run")
    e.fails("clip split kick 8:5", "bars start at 1 and beats run 1 to 4.99")
    e.fails("clip split kick 5:4.49", "no kick clip plays across")      # position accepted
    e.fails("clip split kick 6:5.5", "no kick clip plays across")
    e.fails("clip split kick 7:6.99", "no kick clip plays across")


def test_clip_set():
    e = Env("set").basic()
    e.run('pattern bass_a 1 bass "0 1 2 3"')
    e.run('clip pad 2-3 bass notes "1 . . - | 3 . 5, ."')
    out = e.run("clip set bass_a 1:2 gain=-3 sample=bass.5")
    c = _clips(e.path, "bass_a")[1]
    assert (c.gain_db, c.sample, c.beat) == (-3.0, "bass.5", 2.0) and "gain -3 dB" in out[0], (c, out)
    e.run("clip set bass_a 1:4 beats=2.5 fade_out=10ms")
    c = _clips(e.path, "bass_a")[3]
    assert (c.beats, c.bars, c.fade_out_ms) == (2.5, [1, 2], 10.0), c
    e.run('clip set pad 2 notes="1 . 3 ." glide=40ms')        # the only clip in bar 2: no beat needed
    c = _clips(e.path, "pad")[0]
    assert c.notes == "1 . 3 ." and c.glide_ms == 40, c
    e.fails("clip set bass_a 1 gain=-1", "4 bass_a clips start there")
    e.fails("clip set bass_a 1:1.5 gain=-1", "start at beats 1, 2, 3, 4")
    e.fails("clip set pad 2 start=0.5", "for audio clips")
    e.fails("clip set bass_a 1:1 glide=10ms", "for note clips")
    e.fails("clip set bass_a 1:1 sample=bass.99", "slice 99")
    e.fails("clip set bass_a 1:1", "nothing to set")
    e.run("clip bass_a 1 hit beats=1 gain=-6")                # two clips at 1:1 now
    e.fails("clip set bass_a 1:1 gain=0", "clip=<index>")
    idx = [i for i, c in Song.load(e.path).clips_on("bass_a") if c.sample == "hit"][0]
    e.run(f"clip set bass_a 1:1 clip={idx} gain=-1")
    assert Song.load(e.path).clips[idx].gain_db == -1.0


def _stem(e, track, bars):
    r = e.s.renderer().render(bars, stems=True, master=False, levels=False)
    return r.stems[track]


def test_clip_split_loop_to_the_last_bar():
    # a loop that runs to the song's last bar, split at two bars: the last piece starts off the grid
    # (its beat and length are each rounded to a millionth) and must still end at bar 24, not 25.
    # At 91 BPM the first pass left after bar 3 is 0.008 beat: a piece under 1/64 beat is dropped.
    for bpm in (91, 102, 108, 116, 153):
        e = Env(f"split_end{bpm}").basic(24)
        e.run(f"song bpm={bpm}")
        e.run("clip kick 1-24 hit loop")
        e.run("clip split kick 3")
        e.run("clip split kick 7")
        k = _clips(e.path, "kick")
        assert k[-1].bars[1] == 24 and all(c.bars[1] <= 24 for c in k), (bpm, [c.bars for c in k])
        assert all(c.beats is None or c.beats >= 1 / 64 - 1e-9 for c in k), (bpm, [(c.bars, c.beat, c.beats) for c in k])


def test_clip_split_plays_the_same():
    e = Env("split").basic()
    e.run("clip kick 1-2 bass")                               # 4 s sample, no loop: bars 1-2 at 120 BPM
    e.run("clip pad 1-4 pad loop start=0.25")                 # 3 s sample looped from 0.25 s
    e.run("clip bass_a 3-4 hit beats=6 loop")
    before = {t: _stem(e, t, (1, 4)) for t in ("kick", "pad", "bass_a")}
    out = e.run("clip split kick 1:3.5")
    k = _clips(e.path, "kick")
    assert [(c.bars, c.beat, c.beats) for c in k] == [([1, 1], 1.0, 2.5), ([1, 2], 3.5, 5.5)], k
    assert abs(k[1].start - 2.5 * 0.5) < 1e-9 and k[0].fade_out_ms == 0 and k[1].fade_in_ms == 0, k
    out = e.run("clip split pad 2:2")                         # inside a loop pass: three clips
    p = _clips(e.path, "pad")
    assert len(p) == 3 and not p[1].loop and p[2].loop and "3 clips now" in out[0], (p, out)
    e.run("clip split bass_a 4")                              # on a bar line, a loop of a short hit
    for t in ("kick", "pad", "bass_a"):
        after = _stem(e, t, (1, 4))
        err = float(np.abs(after - before[t]).max())
        assert err < 1e-4, f"{t} plays differently after the split: max diff {err}"
    e.fails("clip split kick 1:1", "no kick clip plays across")
    e.fails("clip split kick 9", "no kick clip plays across")
    # note clips: the second part starts with the held note and keeps the pattern
    # note clips: the rest of the held note, then the pattern from the next step, so every note keeps
    # its place and length (degree 1 held 3 beats, rest, 3 at beat 5, 5, at beat 7, repeating)
    e.run('clip pad 5-8 bass notes "1 . . - | 3 . 5, ."')
    e.run("clip split pad 5:2")
    n = [c for c in _clips(e.path, "pad") if c.is_note]
    assert [(c.bars, c.beat, c.beats, c.notes) for c in n] == [
        ([5, 5], 1.0, 1.0, "1 . . - | 3 . 5, ."), ([5, 5], 2.0, 2.0, "1"), ([5, 8], 4.0, 13.0, "- 3 . 5, | . 1 . .")], n
    from framework import plan

    def events(clips):
        out = []
        for c in clips:
            evs, nb = plan.parse_note_text(c.notes)
            t0, L = _beat_pos_of(c), c.beats
            rep = 0
            while rep * nb * 4 < L - 1e-9:
                for x in evs:
                    b = rep * nb * 4 + x.start
                    if b < L - 1e-9:
                        out.append((round(t0 + b, 6), round(min(x.dur, L - b), 6), x.degree, x.octave))
                rep += 1
        return out
    whole = events([C.Clip("pad", [5, 8], "bass", beats=16.0, notes="1 . . - | 3 . 5, .")])
    parts = events(n)
    # the first part's note stops at the split and the second part plays it on: join them for the compare
    joined = [(16.0, 3.0, 1, 0) if (x[0], x[2]) == (16.0, 1) else x for x in parts if (x[0], x[2]) != (17.0, 1)]
    assert joined == whole, (parts, whole)
    e.fails("clip split pad 6:1.1", "1/12-beat grid")


def test_changes_and_hand_edits():
    e = Env("changes").basic()
    e.run('pattern kick 1-2 hit "x - - -"')
    e.run("done \"first pass\"")                             # not in a git repo: says so
    user = e.other("user")
    u(user, "track set kick vol=-6dB")
    u(user, "clip move kick 2 to 3")
    u(user, "clip remove kick 1")
    lines, ok = C.run_batch(e.s, "show")
    assert ok and lines[-1] == "3 hand edits: run changes", lines[-1]
    out = e.run("changes")
    assert len(out) == 3, out
    assert "user" in out[0] and "track set kick vol=-6dB" in out[0] and "kick volume 0 dB -> -6 dB" in out[0], out
    assert "kick clip now bar 3" in out[1] and "removed 1 kick clip in bar 1" in out[2], out
    assert e.run("changes") == ["no changes by others since your last changes"]
    lines, _ = C.run_batch(e.s, "show")
    assert lines[-1].startswith("ok:"), lines[-1]
    out = e.run("track set kick vol=-4")                      # the agent touches what the user changed
    assert any(ln.startswith("you changed kick volume at ") and "(0 dB -> -6 dB)" in ln for ln in out), out
    out = e.run("track set pad vol=-4")
    assert not any("you changed" in ln for ln in out), out
    e.run('done "kick back up a little: the drop needs the punch"')
    out = e.run("track set kick vol=-5")
    assert not any("you changed" in ln for ln in out), "after done, older hand edits are no longer news"
    other = e.other("codex")
    u(other, "fx pad add eq lowcut 200Hz")
    lines, _ = C.run_batch(e.s, "show")
    assert lines[-1] == "1 change by others: run changes", lines[-1]
    out = e.run("changes")
    assert "codex" in out[0] and "pad effects: added eq lowcut 200Hz" in out[0], out
    lines, _ = C.run_batch(user, "show")
    assert lines[-1].startswith("ok:"), "the editor gets no waiting line"


def test_notes():
    e = Env("notes").basic()
    e.run("section drop 5-8")
    user = e.other("user")
    out = u(user, 'note add "hats too loud here" bars=drop tracks=kick,pad')
    u(user, 'note add "more bass"')
    assert out == ["note [1] (bars 5-8; kick, pad): hats too loud here"], out
    u(user, 'note edit 2 "more bass, less pad"')
    lines, _ = C.run_batch(e.s, "show")
    assert lines[-1] == "2 new notes: run notes", lines[-1]
    out = e.run("notes")
    assert out[0] == "2 new notes:" and "[1] (bars 5-8; kick, pad) hats too loud here" in out[1] and "less pad" in out[2], out
    assert e.run("notes") == ["no new notes"]
    e.fails('note edit 1 "x"', "was read")
    e.fails("note remove 2", "was read")
    e.run('note answer 1 "took the kick down 3 dB in the drop"')
    u(user, 'note add "remove me"')
    u(user, "note remove 3")
    text = e.dir.joinpath("t.notes.toml").read_text(encoding="utf-8")
    import tomllib
    d = tomllib.loads(text)
    n1 = d["notes"][0]
    assert n1["bars"] == [5, 8] and n1["tracks"] == ["kick", "pad"] and n1["read"] and n1["answer"].startswith("took"), n1
    assert len(d["notes"]) == 2 and d["notes"][1]["text"] == "more bass, less pad" and "bars" not in d["notes"][1]
    out = e.run("notes all")
    assert out[0].startswith("[2]") and any("answer: took the kick" in ln for ln in out), out
    e.fails("note answer 9 \"x\"", "no note 9")
    e.fails('note add "x" bars=99-100', "the song has bars")
    e.fails('note add "x" tracks=nobody', "no track")


def test_offer_and_pick():
    e = Env("offer").basic()
    e.run("section drop 1-4")
    e.run("track add bsrc")
    e.run('pattern bsrc 1 bass "0 1 2 3"')
    e.run('pattern bass_a 1-4 bass "0 1 - 2"')
    batch = "\n".join([
        'offer bass "Bass" drop',
        'option 1 "Low" sample bass2 bass pitch -12',
        'option 1 "Low" pattern bass_a 1-4 bass2 "0 1 - 2"',
        'option 2 "Resampled" sample bres resample track bsrc 1-1 chop beats 1',
        'option 2 pattern bass_a 1-4 bres "0 1 - 2"',
        'option 3 "Both layered" current',
        "offer end",
    ])
    before = e.path.read_text(encoding="utf-8")
    lines, ok = C.run_batch(e.s, batch)
    assert ok, lines
    assert e.path.read_text(encoding="utf-8") == before, "an offer does not change the song"
    import tomllib
    d = tomllib.loads((e.dir / "t.options.toml").read_text(encoding="utf-8"))
    o = d["offers"][0]
    assert (o["name"], o["title"], o["where"], o["bars"], o["state"], o["by"]) == ("bass", "Bass", "drop", [1, 4], "open", "claude"), o
    assert [x["n"] for x in o["options"]] == [1, 2, 3] and o["options"][2]["commands"] == [], o["options"]
    assert o["options"][0]["commands"] == ["sample bass2 bass pitch -12", 'pattern bass_a 1-4 bass2 "0 1 - 2"'], o["options"][0]
    # a failing option: not saved, the output names the option and the batch line
    bad = 'offer hats "Hats" 1-2\noption 1 "A" track set kick vol=-3\noption 2 "B" track set nobody vol=-3\noffer end'
    lines, ok = C.run_batch(e.s, bad)
    text = "\n".join(lines)
    assert not ok and 'option 2 "B", line 3' in text and "no track 'nobody'" in text and "not saved" in text, text
    assert len(tomllib.loads((e.dir / "t.options.toml").read_text(encoding="utf-8"))["offers"]) == 1
    lines, ok = C.run_batch(e.s, 'offer hats "Hats" 1-2\noption 1 "A" current\noffer end')
    assert not ok and "2 to 6 options" in "\n".join(lines), lines
    lines, ok = C.run_batch(e.s, 'offer hats "Hats" 1-2\noption 1 "A" current\noption 2 "B" render')
    assert not ok and "can't be part of an option" in "\n".join(lines), lines
    lines, ok = C.run_batch(e.s, 'offer hats "Hats" 1-2\noption 1 "A" current')
    assert ok and "offer hats was not saved" in lines[-1], lines
    e.fails('option 1 "A" current', "start the offer first")
    # the editor picks option 2: one change, undo takes it back
    user = e.other("user")
    out = u(user, "pick bass 2")
    sg = Song.load(e.path)
    assert "bres" in sg.samples and all(c.sample.startswith("bres") for _, c in sg.clips_on("bass_a")), out
    assert 'picked 2 "Resampled", ran 2 commands' in out[0] and "nothing committed" in out[1], out
    e.fails("pick bass 1", "no open offer 'bass'")
    lines, _ = C.run_batch(e.s, "show")
    assert lines[-1] == "1 pick, 1 hand edit: run picks, changes", lines[-1]
    out = e.run("picks")
    assert out == ['bass (drop): picked 2 "Resampled"'], out
    assert e.run("picks") == ["no new picks"]
    out = e.run("changes")
    assert "pick bass 2" in out[0] and "sample bres added" in out[0], out
    u(user, "undo")
    assert "bres" not in Song.load(e.path).samples
    # none, and offer remove
    lines, ok = C.run_batch(e.s, 'offer hats "Hats" 1-2\noption 1 "A" track set kick vol=-3\noption 2 "B" current\noffer end')
    assert ok, lines
    u(user, "pick hats none")
    assert e.run("picks") == ["hats (bars 1-2): none"]
    lines, ok = C.run_batch(e.s, 'offer pads "Pads" 3-4\noption 1 "A" track set pad vol=-3\noption 2 "B" current\noffer end')
    assert e.run("offer") == ['pads "Pads" (bars 3-4): 2 options, open since ' + tomllib.loads(
        (e.dir / "t.options.toml").read_text(encoding="utf-8"))["offers"][-1]["offered"]]
    e.run("offer remove pads")
    assert e.run("offer") == ["no open offers"]


def test_done_commits_only_the_song_files():
    import subprocess
    e = Env("git").basic()
    def git(*a):
        return subprocess.run(["git", *a], cwd=e.dir, capture_output=True, text=True, check=True).stdout
    git("init", "-q")
    git("config", "user.email", "test@example.com")
    git("config", "user.name", "test")
    (e.dir / "other.txt").write_text("not a song file")
    git("add", "other.txt")                                   # staged, must stay out of the song commit
    e.run('note add "x"')
    out = e.run('done "first version of t"')
    assert out[0].startswith("turn done: committed ") and "t.song.toml" in out[0] and "t.notes.toml" in out[0], out
    assert git("log", "-1", "--format=%s").strip() == "first version of t"
    files = git("show", "--name-only", "--format=", "HEAD").split()
    assert sorted(files) == ["t.notes.toml", "t.song.toml"], files
    assert "other.txt" in git("diff", "--cached", "--name-only"), "the other staged file stays staged"
    assert e.run('done "again"') == ["turn done: nothing to commit: the song files match the last commit"]
    e.run("track set kick vol=-2")
    e.run('done "kick down"')
    assert git("log", "-1", "--format=%s").strip() == "kick down"
    e.fails("done", "needs a summary")


def test_settings_and_song_folders():
    import settings as S
    d = ROOT / "settings"
    (d / "songsA").mkdir(parents=True)
    (d / "songsB").mkdir()
    f = d / "settings.toml"
    f.write_text('tools = "tools"\nsample_folders = ["E:/s"]\nsong_folders = ["songsA", "songsB"]\n', encoding="utf-8")
    st = S.load(f)
    assert st.tools == (d / "tools").resolve() and st.song_folders == [(d / "songsA").resolve(), (d / "songsB").resolve()]
    assert st.sample_folders == [Path("E:/s")] and st.plugin_folders == [] and st.file == f
    assert st.reports == S.CODE / "reports" / "daw"
    assert st.mcp_port == 7391 and "# mcp_port = 7391" in st.dumps()
    f.write_text('mcp_port = 7400\n', encoding="utf-8")
    assert S.load(f).mcp_port == 7400 and "\nmcp_port = 7400" in S.load(f).dumps()
    # the tables the editor's settings window writes (docs/app_shell.md, part 8) are not unknown
    f.write_text('[audio]\noutput = "Speakers"\n[agent]\nuse = "claude"\n[agent.claude]\nauth = "key"\n[versions]\ngit = true\n', encoding="utf-8")
    assert S.load(f).mcp_port == 7391
    for bad in ("0", "70000", '"7391"', "true"):
        f.write_text(f"mcp_port = {bad}\n", encoding="utf-8")
        try:
            S.load(f)
        except S.SettingsError as ex:
            assert "mcp_port" in str(ex)
        else:
            raise AssertionError(f"mcp_port = {bad} must fail")
    # the editor's own settings (docs/app_shell.md, part 8) are not unknown
    f.write_text('playback = "rust"\n[audio]\noutput = "Speakers"\n[agent]\nuse = "claude"\n[versions]\ngit = true\n', encoding="utf-8")
    S.load(f)
    f.write_text('tools = "x"\nsongs = "y"\n', encoding="utf-8")
    try:
        S.load(f)
    except S.SettingsError as ex:
        assert "unknown setting songs" in str(ex)
    else:
        raise AssertionError("an unknown setting must fail")
    none = S.load(d / "missing.toml")
    assert none.file is None and none.song_folders == [S.HERE / "songs"]
    saved = (C.SONG_FOLDERS, C.SONGS)
    try:
        C.SONG_FOLDERS = [d / "songsA", d / "songsB"]
        C.SONGS = d / "songsA"
        (d / "songsB" / "x.song.toml").write_text("")
        assert C.song_path("x") == d / "songsB" / "x.song.toml"
        assert C.song_path("y") == d / "songsA" / "y.song.toml"
    finally:
        C.SONG_FOLDERS, C.SONGS = saved
    # the library indexes the sample folders from the settings, one pack per folder
    from daw import library as L
    lib = d / "My Kicks"
    lib.mkdir()
    sf.write(str(lib / "kick 1.wav"), tone(40, 0.2, decay=20).T, SR)
    saved = (L.SAMPLE_FOLDERS, L.LIBS)
    (d / "libs").mkdir()
    try:
        L.SAMPLE_FOLDERS, L.LIBS = [lib, d / "nowhere"], d / "libs"
        found, skipped = L.discover()
        mine = [(p, f.name) for p, r, f in found if r == lib]
        assert mine == [("my_kicks", "kick 1.wav")], mine
        assert any("nowhere" in k for k in skipped), skipped
    finally:
        L.SAMPLE_FOLDERS, L.LIBS = saved


def test_new_without_key_or_genre():
    """A name-only project: new with no key, bpm or genre; song sets them later (app_shell part 4)."""
    e = Env("bare")
    out = e.run("new bars=64")
    assert "no genre yet, no BPM yet, no key yet, 64 bars" in out[0], out
    text = e.path.read_text(encoding="utf-8")
    assert "bpm" not in text and "key" not in text and "genre" not in text, text
    sg = Song.load(e.path)
    assert sg.info.bpm is None and sg.info.key == "" and sg.info.genre == "" and sg.tempo == 120.0
    assert "no BPM yet" in e.run("song")[0]
    e.run('song bpm=140 key="F minor"')
    sg = Song.load(e.path)
    assert (sg.info.bpm, sg.info.key) == (140, "F minor")
    e.run("song bpm= key=")                                      # cleared again: no clips yet
    assert (Song.load(e.path).info.bpm, Song.load(e.path).info.key) == (None, "")
    e.fails("song genre=nosuchgenre", "no genre file")
    e.fails("song bpm=500", "outside")
    # samples and tracks can come first; clips ask for the bpm, note clips for the key
    e.run(f'sample hit "{e.files["hit"]}"')
    e.run("track add kick")
    e.fails("clip kick 1-2 hit", "no BPM yet")
    e.run("song bpm=120")
    e.run("clip kick 1-2 hit")
    e.fails("song bpm=", "keeps a BPM")
    e.fails('clip kick 3-4 hit notes "1 . . ."', "need the song key")
    assert "rendered bars 1-2" in e.run("render 1-2 nomp3")[0]
    # a hand-made file with clips and no bpm: rendering asks for the bpm
    bare = Song.load(e.path)
    bare.info.bpm = None
    try:
        from daw.render import Renderer
        Renderer(bare, disk_cache=False)
    except C.SongError as ex:
        assert "no BPM yet" in str(ex), ex
    else:
        raise AssertionError("rendering clips with no bpm must ask for the bpm")
    # no genre: render masters to the default level, measure skips the genre checks
    text = "\n".join(e.run("measure 1-2"))
    assert "genre check: skipped" in text and "key: not checked" in text, text


def test_project_layout():
    """A song in a folder of its own name is a project: history, logs and renders stay inside it,
    samples/... is relative to it, player output goes to the cache (app_shell part 2)."""
    d = ROOT / "projects_home"
    proj = d / "lofi_rain"
    (proj / "samples").mkdir(parents=True)
    sf.write(str(proj / "samples" / "rain.wav"), tone(48, 0.5, decay=4).T, SR)
    ed.CACHE_DIR = d / "edits"
    ed.CACHE_DIR.mkdir()
    C.REPORTS = d / "reports"
    C.Session.DISK_CACHE = False
    saved_cache, saved_projects = C.CACHE, C.PROJECTS
    C.CACHE, C.PROJECTS = d / "cache", d
    try:
        s = C.Session(proj / "lofi_rain.song.toml", who="user")
        lay = s.layout
        assert lay.project and lay.history == proj / ".history" and lay.logs == proj
        assert lay.renders == proj / "renders" and lay.outputs == d / "cache" / layout.cache_name("lofi_rain", proj)
        # cache names: one per folder, the same as editor/core/src/project.rs makes
        assert layout.cache_name("lofi_rain", proj) == layout.cache_name("lofi_rain", str(proj).upper() + "/")
        assert layout.cache_name("lofi_rain", proj) != layout.cache_name("lofi_rain", d / "x" / "lofi_rain")
        if os.name == "nt":
            assert layout.cache_name("riddim_01", "D:/Music editor/riddim_01") == "riddim_01-4361b332"
        s.run(C.tokenize("new bars=64"))
        assert (proj / "commands.log").exists() and (proj / ".history").is_dir()
        assert not (d / "reports").exists(), "a project writes nothing to the reports folder"
        s.run(C.tokenize("song bpm=90"))
        s.run(C.tokenize("sample rain samples/rain.wav"))
        assert Song.load(proj / "lofi_rain.song.toml").samples["rain"].from_ == "samples/rain.wav"
        s.run(C.tokenize("track add keys"))
        s.run(C.tokenize("clip keys 1-2 rain"))
        out = s.run(C.tokenize("render 1-2 nomp3"))
        assert (proj / "renders" / "lofi_rain_b1-2.wav").exists(), out
        s.run(C.tokenize("undo"))
        assert len(Song.load(proj / "lofi_rain.song.toml").clips) == 0
        # the project still plays after the folder moves
        moved = d / "moved" / "lofi_rain"
        moved.parent.mkdir()
        shutil.move(str(proj), str(moved))
        # a command for the old place fails and doesn't make the folder again
        try:
            C.Session(proj / "lofi_rain.song.toml", who="user").run(C.tokenize("song bpm=100"))
            raise AssertionError("a command for a moved project must fail")
        except C.CommandError:
            pass
        assert not proj.exists(), "the old project folder came back"
        s2 = C.Session(moved / "lofi_rain.song.toml", who="user")
        s2.run(C.tokenize("redo"))
        assert "rendered" in s2.run(C.tokenize("render 1-2 nomp3"))[0]
        # a name finds the project in the projects folder
        (d / "other").mkdir()
        (d / "other" / "other.song.toml").write_text('[song]\nname = "other"\nbars = 4\n', encoding="utf-8")
        assert C.song_path("other") == d / "other" / "other.song.toml"
        # a flat song keeps the old places
        flat = C.Session(d / "flat" / "f.song.toml", who="user")
        assert not flat.layout.project and flat.layout.logs == d / "reports" / "f"
        assert flat.layout.history == d / "flat" / ".history" / "f"
        # the worker writes a project's player output to the cache folder
        from daw.worker import Worker
        w = Worker(mem_limit=64 * 2 ** 20, disk_cache=False, keep_plugins=False)
        res = w.open(moved / "lofi_rain.song.toml")
        assert Path(res["outputs_dir"]) == d / "cache" / layout.cache_name("lofi_rain", moved), res
    finally:
        C.CACHE, C.PROJECTS = saved_cache, saved_projects


TESTS = [test_tokenize, test_new_song_section, test_new_without_key_or_genre, test_project_layout, test_sample_edits, test_tracks_groups_returns, test_fx_and_automate,
         test_plugin_song_commands, test_clips, test_pattern, test_batch_stops_at_failing_line, test_undo_and_history, test_show,
         test_render_writes_files, test_measure_flags_on_generated_song, test_measure_test_song,
         test_resample_track_and_group, test_synth,
         test_join_tokens_round_trip, test_log_who_column, test_reload_and_lock, test_redo, test_clip_move_copy,
         test_clip_positions_follow_the_bar, test_clip_set, test_clip_split_plays_the_same, test_clip_split_loop_to_the_last_bar, test_changes_and_hand_edits, test_notes, test_offer_and_pick,
         test_done_commits_only_the_song_files, test_settings_and_song_folders]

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
