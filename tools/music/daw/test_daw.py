"""Fast tests for daw/song.py, daw/edit.py and daw/render.py on generated audio (no plugins, no
downloads). daw/fx.py has its own measurements in test_fx.py.

    python tools/music/daw/test_daw.py

Covers: song keys and unknown-key errors, save/load round trip and stable output, the edit API
(stretch direction, trim padding, chop, tune measures then shifts, layer), the note-clip
instrument (re-pitch from the root, glide is a pitch slide, choke), and the renderer (clip
placement, sidechain, groups, post-fader sends, a bar range equal to the same bars of a full render).
"""
from __future__ import annotations

import math
import sys
import tempfile
from pathlib import Path

import numpy as np
import soundfile as sf

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from daw import edit as ed  # noqa: E402
from daw import render as R  # noqa: E402
from daw.song import Song, SongError  # noqa: E402

SR = 48000
TMP = Path(tempfile.mkdtemp(prefix="daw_test_"))
ed.CACHE_DIR = TMP / "edits"
ed.CACHE_DIR.mkdir()


def tone(midi, secs, decay=0.0, amp=0.5):
    t = np.arange(int(secs * SR)) / SR
    f = 440 * 2 ** ((midi - 69) / 12)
    x = amp * np.sin(2 * np.pi * f * t) * np.exp(-decay * t)
    return np.stack([x, x]).astype(np.float32)


def wav(name, x):
    p = TMP / f"{name}.wav"
    sf.write(str(p), x.T, SR, subtype="FLOAT")
    return p.as_posix()


def pitch_of(x, a, b):
    import analysis
    f = analysis.yin_pitch(x[:, a:b], SR, start=0.0, length=(b - a) / SR - 0.01)
    return 69 + 12 * math.log2(f / 440)


BASE = """
[song]
name = "t"
genre = "riddim"
bpm = 120.0
key = "C minor"
bars = 8
sections = [ { name = "a", bars = [1, 4] }, { name = "b", bars = [5, 8] } ]

[samples.hit]
from = "{hit}"
edits = ["trim 0 1b"]

[samples.tone]
from = "{tone}"
edits = []

[[tracks]]
name = "kick"
group = "drums"

[[tracks]]
name = "drums"
kind = "group"
sends = { verb = -6.0 }

[[tracks]]
name = "pad"
sidechain = { from = "kick", depth_db = 12.0 }

[[tracks]]
name = "verb"
kind = "return"
fx = ["reverb wet=100%"]

[[clips]]
track = "kick"
bars = [1, 8]
sample = "hit"
loop = true

[[clips]]
track = "pad"
bars = [1, 8]
sample = "tone"
loop = true
"""


def make_song():
    hit = tone(45, 0.1, decay=30, amp=0.9)
    pad = tone(60, 2.0, amp=0.2)
    text = BASE.replace("{hit}", wav("hit", hit)).replace("{tone}", wav("tone", pad))
    p = TMP / "t.song.toml"
    p.write_text(text, encoding="utf-8")
    return Song.load(p)


def raises(fn, match):
    try:
        fn()
    except (SongError, ed.EditError) as e:
        assert match in str(e), f"error '{e}' lacks '{match}'"
        return
    raise AssertionError(f"no error (expected '{match}')")


def test_song_keys():
    s = make_song()
    raises(lambda: Song.loads(s.dumps().replace('bpm = 120.0', 'bpm = 120.0\ntempo = 3')), "unknown key tempo")
    raises(lambda: Song.loads(s.dumps().replace('loop = true', 'loop = true\nwarp = 1', 1)), "unknown key warp")
    raises(lambda: s.add_track("x", group="pad"), "not a group track")
    raises(lambda: s.add_clip("pad", [7, 9], "tone"), "run past")
    raises(lambda: s.add_track("y", fx=["eq bell 1kHz 9dB"]), "outside")
    raises(lambda: s.set_sample("bad", "x.wav", ["stretch fast"]), "not a number")
    raises(lambda: s.set_automation("pad", "cutoff", [[1, 1]], fx=1), "fx 1")
    raises(lambda: s.remove_track("kick"), "clips")
    n = len(s.tracks)
    try:
        s.add_track("z", sends={"pad": -3.0})
    except SongError:
        pass
    assert len(s.tracks) == n, "a failed add must leave the song unchanged"


def test_round_trip_stable():
    s = make_song()
    a = s.dumps()
    b = Song.loads(a, s.path).dumps()
    assert a == b, "dumps -> loads -> dumps changed the text"
    s.set_track("pad", volume_db=-3.0)
    diff = [l for l in s.dumps().splitlines() if l not in a.splitlines()]
    assert diff == ["volume_db = -3.0"], f"one change gave a diff of {diff}"


def test_edits():
    s = make_song()
    s.set_sample("st", s.samples["tone"].from_, ["stretch 120 60"])
    e = ed.Editor(s)
    assert abs(e.get("st").x.shape[1] / SR - 4.0) < 0.05, "stretch 120 -> 60 bpm must double the length"
    s.set_sample("pad1", s.samples["hit"].from_, ["trim 0 4b"])
    assert e.get("pad1").x.shape[1] == 2 * SR, "trim past the end pads to 4 beats at 120 bpm"
    s.set_sample("ch", s.samples["tone"].from_, ["chop beats 1"])
    assert len(e.get("ch").slices) == 4 and e.get("ch.3").x.shape[1] == SR // 2
    s.set_sample("tu", s.samples["tone"].from_, ["tune D4"])
    r = ed.measure_root(e.get("tu").x)
    assert abs(r - 62) < 0.15, f"tune D4 measured {r:.2f}"
    s.set_sample("ly", s.samples["tone"].from_, ["layer hit -6dB"])
    assert e.get("ly").x.shape[1] == e.get("tone").x.shape[1]
    raises(lambda: e.get("ch.9"), "slice 9")


def test_instrument():
    smp = ed.Sample(tone(48, 3.0, amp=0.5))
    root = ed.measure_root(smp.x)
    # two touching notes with glide: one voice, the pitch slides from 48 to 55
    y = ed.play_notes(smp, root, [(0.0, 0.5, 48, 1.0), (0.5, 0.5, 55, 1.0)], SR, glide_ms=100, release_ms=20)
    p1, p2 = pitch_of(y, int(0.1 * SR), int(0.45 * SR)), pitch_of(y, int(0.7 * SR), int(0.95 * SR))
    assert abs(p1 - 48) < 0.2 and abs(p2 - 55) < 0.2, (p1, p2)
    mid = pitch_of(y, int(0.53 * SR), int(0.58 * SR) + 2400)
    assert 48.5 < mid < 54.9, f"no slide in the glide window: {mid:.2f}"
    # without glide: the second note chokes the first (restart) and the release ends the voice
    y2 = ed.play_notes(smp, root, [(0.0, 0.5, 48, 1.0), (0.5, 0.5, 55, 1.0)], SR, glide_ms=0, release_ms=20, length=int(1.5 * SR))
    assert np.abs(y2[:, int(1.03 * SR):]).max() < 1e-6, "release must end the note"
    assert abs(pitch_of(y2, int(0.6 * SR), int(0.95 * SR)) - 55) < 0.2


def test_render():
    s = make_song()
    r = R.Renderer(s, disk_cache=False)
    full = r.render(master=False, stems=True)
    pad = full.stems["pad"]
    kick_on = slice(int(0.01 * SR), int(0.04 * SR))
    kick_off = slice(int(0.35 * SR), int(0.45 * SR))
    lv_on = np.abs(pad[:, kick_on]).max()
    lv_off = np.abs(pad[:, kick_off]).max()
    assert 20 * math.log10(lv_off / lv_on) > 6, "sidechain from kick must duck the pad"
    assert np.abs(full.stems["verb"]).max() > 1e-4, "drums group sends post-fader to the return"
    s.set_track("drums", volume_db=-120.0)
    v2 = R.Renderer(s, disk_cache=False).render(master=False, stems=True).stems["verb"]
    assert np.abs(v2).max() < np.abs(full.stems["verb"]).max() * 1e-3, "sends are post-fader"
    s.set_track("drums", volume_db=0.0)
    part = R.Renderer(s, disk_cache=False, preroll_bars=4).render((5, 6), master=False)
    bar = int(round(s.bar_s * SR))
    ref = full.audio[:, 4 * bar:6 * bar]
    err = np.abs(part.audio[:, :ref.shape[1]] - ref).max()
    assert err < 1e-3, f"bars 5-6 alone differ from the full render by {err}"


def test_mute_and_color():
    s = make_song()
    s.track("pad").color = "#3a8fe0"
    k = next(i for i, c in enumerate(s.clips) if c.track == "kick")
    s.clips[k].mute = True
    text = s.dumps()
    assert 'name = "pad"\ncolor = "#3a8fe0"' in text, text
    assert text.count("mute = true") == 1 + sum(t.mute for t in s.tracks)
    assert Song.loads(text, s.path).dumps() == text, "mute and color must read back the same"
    raises(lambda: Song.loads(text.replace('"#3a8fe0"', '"blue"')), "use #rrggbb")
    raises(lambda: Song.loads(text.replace("mute = true", "mute = 1", 1)), "mute")
    kick = R.Renderer(Song.loads(text, s.path), disk_cache=False).render(master=False, stems=True).stems["kick"]
    assert np.abs(kick).max() == 0.0, "a muted clip must not play"


def test_note_marks():
    """Velocity (v), mute (m), slide (~) and voices (;) in note text reach the audio."""
    s = make_song()
    text = s.dumps() + '\n[[clips]]\ntrack = "pad"\nbars = [1, 1]\nsample = "tone"\nnotes = "1"\noctave = 4\n'

    def play(notes, vel=127):
        t = text.replace('notes = "1"', f'notes = "{notes}"\nvelocity = {vel}' if vel != 127 else f'notes = "{notes}"')
        song = Song.loads(t, s.path)
        r = R.Renderer(song, disk_cache=False)
        c = song.clips[-1]
        return r._note_clip(c, int(round(song.bar_s * SR)))

    beat = int(round(0.5 * SR))
    pk = lambda y, k: np.abs(y[:, k * beat + 2000:(k + 1) * beat - 2000]).max()
    y = play("1 1v64 1m 1")
    full, half, muted, last = pk(y, 0), pk(y, 1), pk(y, 2), pk(y, 3)
    assert abs(half / full - 64 / 127) < 0.02, f"v64 plays at {half / full:.3f} of full"
    assert muted < 1e-6, "a muted note must not play"
    assert abs(last / full - 1) < 0.02
    # the clip's velocity scales every note's own
    y2 = play("1 1v64 1m 1", vel=64)
    assert abs(pk(y2, 1) / full - (64 / 127) ** 2) < 0.02
    # voices play at once: the sum of each voice alone
    both = play("1 . . . ; 5 . . .")
    err = np.abs(both - (play("1 . . .") + play("5 . . ."))).max()
    assert err < 1e-5, f"two voices differ from their sum by {err}"
    # a slide note keeps the sound going and slides the pitch (no glide= on the clip)
    sl = play("1 - ~5 .")
    assert pk(sl, 1) > 0.05, "a slide note holds the sound across the gap before it"
    assert abs(pitch_of(sl, 3 * beat, 4 * beat - 2000) - 67) < 0.3
    # old text renders the same as before: one voice, no marks
    assert np.array_equal(play("1 . 5 ."), play("1 . 5v127 ."))


TESTS = [test_song_keys, test_round_trip_stable, test_edits, test_instrument, test_render, test_note_marks, test_mute_and_color]

if __name__ == "__main__":
    bad = 0
    for t in TESTS:
        try:
            t()
            print(f"PASS {t.__name__}")
        except Exception as e:  # report every test, then fail
            bad += 1
            import traceback
            print(f"FAIL {t.__name__}: {e!r}")
            traceback.print_exc()
    sys.exit(1 if bad else 0)
