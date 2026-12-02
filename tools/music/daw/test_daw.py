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
from daw import fx  # noqa: E402
from daw import render as R  # noqa: E402
from daw.song import Song, SongError, clip_fields  # noqa: E402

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
    raises(lambda: Song.loads(s.dumps().replace('loop = true', 'loop = true\nwobble = 1', 1)), "unknown key wobble")
    raises(lambda: s.add_track("x", group="pad"), "not a group track")
    raises(lambda: s.add_clip("pad", [7, 9], "tone"), "run past")
    raises(lambda: s.add_track("y", fx=["eq bell 1kHz 20dB"]), "outside")
    raises(lambda: s.set_sample("bad", "x.wav", ["stretch fast"]), "not a number")
    raises(lambda: s.set_automation("pad", "cutoff", [[1, 1]], fx=1), "fx 1")
    raises(lambda: s.remove_track("kick"), "clips")
    n = len(s.tracks)
    try:
        s.add_track("z", sends={"nowhere": -3.0})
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
    # stored slice points: seconds, ms and beats, out of order, one twice, one past the end
    s.set_sample("cat", s.samples["tone"].from_, ["chop at 1.5 250ms 2b 0.25 9s"])
    assert e.get("cat").slices == [(0, SR // 4), (SR // 4, SR), (SR, SR * 3 // 2), (SR * 3 // 2, 2 * SR)], e.get("cat").slices
    assert (e.get("cat.2").x == e.get("cat").x[:, SR:SR * 3 // 2]).all()
    for bad, msg in (("chop at", "needs 2 values"), ("chop at 0", "a time after 0"), ("chop at end", "a time after 0"),
                     ("chop x", "chop at <time>")):
        try:
            ed.parse_edit(bad)
            raise AssertionError(f"{bad} must fail")
        except ed.EditError as x:
            assert msg in str(x), f"{bad}: {x}"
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


def test_automation_curves():
    s = make_song()
    # plain points stay two elements; a curve or hold is a third element and round-trips as written
    s.set_automation("pad", "volume_db", [[1.0, 0.0, 0.5], [3.0, -12.0, "hold"], [5.0, -6.0], [7.0, 0.0, 0.0]])
    a = s.dumps()
    assert 'points = [[1.0, 0.0, 0.5], [3.0, -12.0, "hold"], [5.0, -6.0], [7.0, 0.0, 0.0]]' in a, a
    assert Song.loads(a, s.path).dumps() == a
    raises(lambda: s.set_automation("pad", "volume_db", [[1.0, 0.0, 1.5], [3.0, -12.0]]), "curve: 1.5 is outside -1 .. 1")
    raises(lambda: s.set_automation("pad", "volume_db", [[1.0, 0.0, "step"], [3.0, -12.0]]), "curve: must be a number, got 'step'")
    # the values: x ** (8 ** t) of the way along a segment (editor/engine/src/automation.rs), hold keeps
    # the start value, the ends are the points' values, and plain points are straight lines
    r = R.Renderer(s, disk_cache=False)
    bar = s.bar_s * SR
    pts = [[1.0, 0.0, 0.5], [3.0, -12.0, "hold"], [5.0, -6.0], [7.0, 0.0, -1]]
    c = r._curve(pts, int(8 * bar), 0)
    at = lambda b: float(c[int(round((b - 1) * bar))])
    assert at(1.0) == 0.0 and abs(at(3.0) - -12.0) < 1e-6
    assert abs(at(2.0) - (-12.0 * 0.5 ** (8 ** 0.5))) < 1e-4, at(2.0)
    assert at(3.5) == -12.0 and at(4.99) == -12.0 and at(5.0) == -6.0
    assert abs(at(6.0) - -3.0) < 1e-4, "a point without a curve is a straight line"
    assert abs(at(7.5) - 0.0) < 1e-6, "after the last point its value holds"
    x = np.array([0.0, 0.25, 0.5, 1.0])
    assert np.allclose(R.curve_k(x, -1), x ** 0.125) and np.array_equal(R.curve_k(x, 0), x)
    # a lane without curves is the same as before (np.interp)
    plain = [[1.0, 0.0], [5.0, -6.0]]
    tb = np.array([s.bar_time(p[0]) for p in plain])
    t = np.arange(int(8 * bar)) / SR
    assert np.array_equal(r._curve(plain, len(t), 0), np.interp(t, tb, [0.0, -6.0]).astype(np.float32))
    # the render follows the curve: a hold to -120 dB keeps the pad silent until the next point
    s.set_automation("pad", "volume_db", [[1.0, -120.0, "hold"], [5.0, 0.0]])
    full = R.Renderer(s, disk_cache=False).render(master=False, stems=True).stems["pad"]
    assert np.abs(full[:, int(0.5 * bar):int(3.9 * bar)]).max() < 1e-4
    assert np.abs(full[:, int(4.1 * bar):int(4.9 * bar)]).max() > 1e-3


# The same tables and messages as editor/model/src/song.rs LFO_ERRORS.
LFO_ERRORS = [
    ('lfo = { shape = "wobble", rate = "1/4", depth = 3, center = -6 }', " lfo: shape 'wobble': use sine, triangle, saw, square, random, smooth"),
    ('lfo = { shape = "sine", depth = 3, center = -6 }', ' lfo: give rate (bars a cycle, like "1/4") or hz, one of them'),
    ('lfo = { shape = "sine", rate = "1/5", depth = 3, center = -6 }', " lfo: rate '1/5': use 1/16, 1/12, 1/8, 1/6, 1/4, 1/3, 1/2, 1, 2, 4"),
    ('lfo = { shape = "sine", hz = 30, depth = 3, center = -6 }', " lfo hz: 30 is outside 0.01 .. 20"),
    ('lfo = { shape = "sine", rate = "1", depth = -1, center = -6 }', " lfo depth: -1 is outside 0 .. None"),
    ('lfo = { shape = "sine", rate = "1", depth = 10, center = 6 }', " value: 16 is outside -120 .. 12"),
    ('lfo = { shape = "sine", rate = "1", center = 6 }', " lfo: missing depth"),
    ('lfo = { shape = "sine", rate = "1", depth = 1, center = 0, wobble = 1 }',
     " lfo: unknown key wobble; allowed: shape, rate, hz, depth, center, phase, seed"),
    ('lfo = { shape = "random", rate = "1", depth = 1, center = 0, seed = 1.5 }', " lfo seed: must be a whole number, got 1.5"),
    ('lfo = { shape = "sine", rate = "1", depth = 1, center = 0 }\npoints = [[1.0, 0.0]]', ": an LFO lane has no points"),
]


def test_lfo_lanes():
    from daw.song import lfo_points, lfo_random, lfo_value
    s = make_song()
    s.automation = []
    s.set_automation("pad", "volume_db", [], lfo={"center": -6.0, "depth": 6.0, "rate": "1/4", "shape": "sine"})
    a = s.dumps()
    line = 'lfo = { shape = "sine", rate = "1/4", depth = 6.0, center = -6.0 }'
    assert f'[[automation]]\ntrack = "pad"\nparam = "volume_db"\n{line}\n' in a, a
    assert "points = " not in a.split("[[automation]]")[1]
    assert Song.loads(a, s.path).dumps() == a
    # a song without an LFO writes as before: no lfo key, and the render keys have none
    s.set_automation("pad", "volume_db", [[1.0, 0.0], [3.0, -6.0]])
    b = s.dumps()
    assert "lfo" not in b and Song.loads(b, s.path).dumps() == b
    from daw.song import auto_key
    assert list(auto_key(s.automation[0])) == ["track", "param", "points", "fx"]
    # errors, word for word as the Rust model's
    for t, m in LFO_ERRORS:
        try:
            Song.loads(a.replace(line, t), s.path)
        except SongError as e:
            assert str(e) == f"automation[0] (pad volume_db){m}", (t, str(e))
        else:
            raise AssertionError(f"{t} did not fail")
    # values: the same numbers as editor/model/tests/commands.rs lfo_values_and_points
    lf = lambda shape, **k: {"shape": shape, "depth": 6.0, "center": -6.0, **k}
    near = lambda x, y: abs(x - y) < 1e-9
    sn = lf("sine", rate="1/4")
    assert near(lfo_value(sn, 1.0, 2.0), -6.0) and near(lfo_value(sn, 1.0625, 2.0), 0.0)
    assert near(lfo_value(sn, 1.1875, 2.0), -12.0)
    assert near(lfo_value(lf("sine", rate="1/4", phase=90), 1.0, 2.0), 0.0)
    h = lf("saw", hz=0.5)
    assert near(lfo_value(h, 1.5, 2.0), -6.0) and near(lfo_value(h, 1.5, 4.0), -12.0)
    assert [p[:2] for p in lfo_points(lf("triangle", rate="1"), 2, 2.0)[:4]] == [[1.0, -6.0], [1.25, 0.0], [1.75, -12.0], [2.0, -6.0]]
    assert [p[:2] for p in lfo_points(lf("saw", rate="1"), 1, 2.0)] == [[1.0, -12.0], [2.0, 0.0], [2.0, -12.0], [3.0, 0.0], [3.0, -12.0]]
    sp = lfo_points(sn, 4, 2.0)
    assert len(sp) == 17 * 32 + 1 and all(near(p[1], lfo_value(sn, p[0], 2.0)) for p in sp)
    assert lfo_random(0, 0) == 0.7666216164272852 and lfo_random(7, 3) == 0.9780946116157556
    # smooth: a random value each cycle start, half a cosine to the next (as the Rust test)
    sm = lf("smooth", rate="1/2")
    rv = [-6.0 + 6.0 * lfo_random(0, k) for k in range(6)]
    mp = lfo_points(sm, 2, 2.0)
    assert mp == [[1.0 + k * 0.5, rv[k], "smooth"] for k in range(6)], mp
    assert near(lfo_value(sm, 1.25, 2.0), (rv[0] + rv[1]) / 2)
    assert near(lfo_value(sm, 1.125, 2.0), rv[0] + (rv[1] - rv[0]) * (0.5 - 0.5 * math.cos(math.pi * 0.25)))
    tb = np.array([0.0, 1.0])
    assert near(float(R.curve_values(np.array([0.25]), tb, np.array([0.0, 2.0]), ["smooth", 0])[0]), 1.0 - math.cos(math.pi * 0.25))
    # the render follows an LFO lane: a held square from -120 dB to 0 dB, half a bar each
    s.set_automation("pad", "volume_db", [], lfo={"shape": "square", "rate": "1", "depth": 60.0, "center": -60.0, "phase": 180})
    full = R.Renderer(s, disk_cache=False).render(master=False, stems=True).stems["pad"]
    bar = s.bar_s * SR
    assert np.abs(full[:, int(0.05 * bar):int(0.45 * bar)]).max() < 1e-4, "the first half bar is at -120 dB"
    assert np.abs(full[:, int(0.55 * bar):int(0.95 * bar)]).max() > 1e-3, "the second half is at 0 dB"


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


# A song with hosted plugins, written as Rust's Song::dumps writes it (editor/model/src/song.rs):
# [plugins.*] after [samples.*], `instrument` after `color`, `plugin <key>` effects, a sample-less
# note clip, and plugin automation lanes whose param is the parameter id.
PLUGIN_SONG = """[song]
name = "t"
bpm = 120.0
key = "C minor"
bars = 8

[samples.hit]
from = "hit.wav"
edits = []

[plugins.a1b2c3d4]
name = "Surge XT Effects"
id = "vst3:ABCDEF0123456789"
format = "vst3"
vendor = "Surge Synth Team"
version = "1.3.1"
state = "a1b2c3d4.0123abcd.state"
params = [
  { id = 12, name = "Mix", value = 0.5 },
  { id = 7, name = "Drive", value = 1.0 },
  { id = 4294967295, name = "", value = -0.25 },
]

[plugins.lead-1]
name = "Vital"
id = "clap:audio.vital.synth"
format = "clap"

[[tracks]]
name = "drums"
fx = [
  "eq lowcut 30Hz",
  "plugin a1b2c3d4",
]

[[tracks]]
name = "lead"
volume_db = -3.0
color = "#aabbcc"
instrument = "lead-1"
sends = { verb = -6.0 }

[[tracks]]
name = "verb"
kind = "return"
fx = [
  "reverb wet=100%",
]

[[clips]]
track = "drums"
bars = [1, 4]
sample = "hit"
loop = true

[[clips]]
track = "lead"
bars = [1, 4]
sample = ""
notes = "1 . 5 ."

[[automation]]
track = "lead"
param = "12"
fx = "instrument"
points = [[1.0, 0.0], [5.0, 1.0]]

[[automation]]
track = "drums"
param = "7"
fx = 2
points = [[1.0, 0.25], [5.0, 0.75]]

[[automation]]
track = "drums"
param = "12"
fx = "plugin"
points = [[2.0, 0.0], [3.0, 1.0]]
"""


def test_plugins_round_trip():
    s = Song.loads(PLUGIN_SONG)
    assert s.dumps() == PLUGIN_SONG, "a plugin song must be written back byte for byte"
    assert list(s.plugins) == ["a1b2c3d4", "lead-1"]
    p = s.plugins["a1b2c3d4"]
    assert (p.name, p.id, p.format, p.vendor, p.version, p.state) == (
        "Surge XT Effects", "vst3:ABCDEF0123456789", "vst3", "Surge Synth Team", "1.3.1", "a1b2c3d4.0123abcd.state")
    assert [(q.id, q.name, q.value) for q in p.params] == [(12, "Mix", 0.5), (7, "Drive", 1.0), (4294967295, "", -0.25)]
    assert s.track("lead").instrument == "lead-1" and s.track("drums").instrument == ""
    e = fx.parse("plugin a1b2c3d4 bypass")
    assert e.is_plugin and e.plugin == "a1b2c3d4" and e.bypass and e.spec() == "plugin a1b2c3d4 bypass" and not e.PARAMS
    assert fx.parse("plugin a1b2c3d4").spec() == "plugin a1b2c3d4"
    assert not fx.parse("gain 3dB").is_plugin
    # a plugin that has only the required keys
    mini = PLUGIN_SONG.replace('vendor = "Surge Synth Team"\nversion = "1.3.1"\nstate = "a1b2c3d4.0123abcd.state"\n', "")
    assert Song.loads(mini).dumps() == mini
    # a whole number value reads back as a float, whatever it was written as
    assert Song.loads(PLUGIN_SONG.replace("value = 1.0", "value = 1")).dumps() == PLUGIN_SONG
    # reading and listing work on a plugin song
    assert Song.loads(PLUGIN_SONG).plugin_uses() == [("a1b2c3d4", "drums", 1), ("lead-1", "lead", None)]


def test_plugin_errors():
    def bad(old, new, match):
        raises(lambda: Song.loads(PLUGIN_SONG.replace(old, new, 1)), match)

    bad("[plugins.lead-1]", "[plugins.lead-1]\ncolour = 1", "plugins.lead-1: unknown key colour; allowed: name, id, format, vendor, version, state, preset, samples, params")
    bad('name = "Vital"\n', "", "plugins.lead-1: missing name")
    bad('id = "clap:audio.vital.synth"\n', "", "plugins.lead-1: missing id")
    bad('format = "clap"\n', "", "plugins.lead-1: missing format")
    bad('format = "clap"', 'format = 3', "plugins.lead-1 format: must be text, got 3")
    bad('format = "clap"', 'format = "au"', "plugins.lead-1 format: 'au': use one of vst3, clap")
    bad('id = "clap:audio.vital.synth"', 'id = "vst3:audio"', "plugins.lead-1 id: 'vst3:audio': a clap plugin id is clap:<id>")
    bad('id = "clap:audio.vital.synth"', 'id = "clap:"', "plugins.lead-1 id: 'clap:': a clap plugin id is clap:<id>")
    bad('name = "Vital"', 'name = ""', "plugins.lead-1 name: must be a non-empty string")
    for st in ("x.wav", "../a.state", ".hidden.state", "a b.state", ".state"):
        bad("a1b2c3d4.0123abcd.state", st, "plugins.a1b2c3d4 state: ")
    bad("{ id = 7, name", "{ id = 12, name", "plugins.a1b2c3d4 params: id 12 appears twice")
    bad("{ id = 7,", "{ id = -1,", "plugins.a1b2c3d4 params: id -1: a parameter id is a whole number 0..4294967295")
    bad("{ id = 7,", "{ id = 4294967296,", "a parameter id is a whole number 0..4294967295")
    bad("{ id = 7,", "{ id = 7.5,", "id 7.5: a parameter id is a whole number")
    bad("{ id = 7, name", "{ nme = 1, name", "plugins.a1b2c3d4 params: unknown key nme; allowed: id, name, value")
    bad('name = "Drive", value = 1.0', 'name = 5, value = 1.0', "id 7: name must be text, got 5")
    bad('name = "Drive", value = 1.0', 'name = "Drive"', "id 7: missing value")
    bad('value = 1.0', 'value = "loud"', "plugins.a1b2c3d4 params id 7: must be a number, got 'loud'")
    bad("params = [", "params = 4\nxparams = [", "unknown key xparams")
    raises(lambda: Song.loads(PLUGIN_SONG.replace("[plugins.lead-1]", "[plugins.lead.1]")), "plugins.lead")
    raises(lambda: Song.loads(PLUGIN_SONG.replace("[plugins.lead-1]", '[plugins."lead 1"]').replace('"lead-1"', '"lead 1"')),
           "a plugin key is letters, digits, '_' and '-'")
    # uses
    bad('instrument = "lead-1"\n', "", "plugins.lead-1: no track uses it; remove the table or add plugin lead-1 to a chain")
    bad('instrument = "lead-1"', 'instrument = "nope"', "track lead instrument: 'nope': no [plugins.nope] table")
    bad('instrument = "lead-1"', 'instrument = 3', "track lead instrument: must be the key of a [plugins] table, got 3")
    bad('"plugin a1b2c3d4"', '"plugin zzz"', "track drums fx[2]: plugin zzz: no [plugins.zzz] table")
    bad('"plugin a1b2c3d4"', '"plugin"', "track drums fx[2]: plugin: name the plugin, like: fx lead add plugin")
    bad('"plugin a1b2c3d4"', '"plugin a b"', "track drums fx[2]: plugin: the song file writes a plugin effect as 'plugin <key>', got 'a b'")
    bad('"plugin a1b2c3d4"', '"plugin a1b2c3d4", "plugin a1b2c3d4 bypass"',
        "plugins.a1b2c3d4: is used in more than one place; each plugin is one instance, in one chain or as one instrument")
    bad('"plugin a1b2c3d4",', '"plugin a1b2c3d4",\n  "plugin lead-1",', "plugins.lead-1: is used in more than one place")
    bad('name = "drums"\n', 'name = "drums"\ninstrument = "a1b2c3d4"\n', "is used in more than one place")
    bad('instrument = "lead-1"\nsends = { verb = -6.0 }\n\n[[tracks]]\nname = "verb"\nkind = "return"\n',
        'sends = { verb = -6.0 }\n\n[[tracks]]\nname = "verb"\nkind = "return"\ninstrument = "lead-1"\n',
        "track verb: a return track has no instrument; note clips go on plain tracks")
    # note clips and the instrument
    bad('sample = ""\nnotes', 'sample = "hit"\nnotes',
        "clips[1]: lead plays its plugin instrument; its note clips have no sample (sample = \"\")")
    no_inst = PLUGIN_SONG.replace('instrument = "lead-1"\n', "").replace("[plugins.lead-1]\nname = \"Vital\"\nid = \"clap:audio.vital.synth\"\nformat = \"clap\"\n\n", "")
    no_inst = no_inst.replace('[[automation]]\ntrack = "lead"\nparam = "12"\nfx = "instrument"\npoints = [[1.0, 0.0], [5.0, 1.0]]\n\n', "")
    raises(lambda: Song.loads(no_inst), "clips[1]: a note clip needs a sample, or a plugin instrument on lead "
                                         "(track set lead instrument=plugin:\"<name>\")")
    # automation lanes
    bad('param = "12"\nfx = "instrument"', 'param = "volume_db"\nfx = "instrument"',
        "automation[0] (lead volume_db): a plugin lane's param is the plugin's parameter id, got 'volume_db'")
    bad('param = "12"\nfx = "instrument"', 'param = "4294967296"\nfx = "instrument"', "a plugin lane's param is the plugin's parameter id")
    bad('param = "7"\nfx = 2', 'param = "-7"\nfx = 2', "a plugin lane's param is the plugin's parameter id, got '-7'")
    bad('param = "7"\nfx = 2', 'param = "mix"\nfx = 2', "a plugin lane's param is the plugin's parameter id, got 'mix'")
    bad('param = "7"\nfx = 2', 'param = ""\nfx = 2', "got ''")
    bad('track = "lead"\nparam = "12"\nfx = "instrument"', 'track = "drums"\nparam = "12"\nfx = "instrument"',
        "automation[0] (drums 12): fx 'instrument': drums has no plugin instrument")
    # values of a plugin lane have no range
    ok = PLUGIN_SONG.replace("[5.0, 1.0]]", "[5.0, 1000.0]]", 1)
    assert Song.loads(ok).dumps() == ok
    raises(lambda: Song.loads(PLUGIN_SONG.replace("[plugins.lead-1]", "[plugins]\nx = 1\n[plugins.lead-1]")), "plugins.x: must be a table")
    raises(lambda: Song.loads(PLUGIN_SONG.replace('params = [\n  { id = 12, name = "Mix", value = 0.5 },\n', 'params = [\n  { id = 12, name = "Mix", value = nan },\n')),
           "is not a number")


def test_plugin_edits():
    """Removing the last use of a plugin drops its table; a failed edit keeps everything."""
    s = Song.loads(PLUGIN_SONG)
    s.remove_fx("drums", 2)
    assert "a1b2c3d4" not in s.plugins and "lead-1" in s.plugins
    assert all(a.fx != 2 and a.fx != "plugin" for a in s.automation if a.track == "drums"), "its lanes go with the effect"
    assert [a.track for a in s.automation] == ["lead"], "the instrument lane stays"
    assert "[plugins.a1b2c3d4]" not in s.dumps() and Song.loads(s.dumps()).dumps() == s.dumps()
    # removing an effect before the plugin keeps the plugin lane pointing at it
    t = Song.loads(PLUGIN_SONG)
    t.remove_fx("drums", 1)
    assert [a.fx for a in t.automation if a.track == "drums"] == [1, "plugin"]
    assert t.track("drums").fx == ["plugin a1b2c3d4"]
    t.add_fx("drums", "gain 1dB", at=1)
    assert [a.fx for a in t.automation if a.track == "drums"] == [2, "plugin"]
    # a track with an instrument goes: its table goes with it
    u = Song.loads(PLUGIN_SONG)
    u.remove_track("lead", with_clips=True)
    assert list(u.plugins) == ["a1b2c3d4"] and u.automation[0].track == "drums"
    u.remove_track("drums", with_clips=True)
    assert u.plugins == {}
    # set_fx([]) drops the chain's plugin
    v = Song.loads(PLUGIN_SONG)
    v.automation = [a for a in v.automation if a.track != "drums"]     # (the command layer's `fx clear` does this)
    v.set_fx("drums", [])
    assert list(v.plugins) == ["lead-1"]
    # a failed edit puts the table back
    w = Song.loads(PLUGIN_SONG)
    raises(lambda: w.set_fx("drums", ["gain 99dB"]), "outside")
    assert list(w.plugins) == ["a1b2c3d4", "lead-1"] and w.track("drums").fx == ["eq lowcut 30Hz", "plugin a1b2c3d4"]
    # a song that was never edited keeps an unused plugin as an error on load, not a silent drop
    raises(lambda: Song.loads(PLUGIN_SONG.replace('  "plugin a1b2c3d4",\n', "")), "plugins.a1b2c3d4: no track uses it")


def test_plugin_render_refusal():
    """The Python renderer stops before rendering a song that uses a plugin; reading still works."""
    s = Song.loads(PLUGIN_SONG)
    want = ('track lead uses plugin "Vital" (clap); the Python renderer can\'t host plugins: '
            "render with --engine rust (daw-rs-rust) or the editor")
    # the first use in track order names the track: drums (an effect) comes first
    want_drums = ('track drums uses plugin "Surge XT Effects" (vst3); the Python renderer can\'t host plugins: '
                  "render with --engine rust (daw-rs-rust) or the editor")
    assert s.plugin_refusal() == want_drums
    r = R.Renderer(s, disk_cache=False)            # making the renderer is fine (sample builds don't render)
    for call in (lambda: r.render(), lambda: r.render((1, 2), stems=True, master=False), lambda: r._chain_out("lead", (0, 100)),
                 lambda: r._resample_track("track", "drums", 1, 2)):
        raises(call, want_drums)
    # an instrument alone
    inst_only = PLUGIN_SONG.replace('  "plugin a1b2c3d4",\n', "").replace("[plugins.a1b2c3d4]", "[plugins.zzz]")
    inst_only = inst_only[:inst_only.index("[plugins.zzz]")] + inst_only[inst_only.index("[plugins.lead-1]"):]
    inst_only = inst_only.replace('[[automation]]\ntrack = "drums"\nparam = "7"\nfx = 2\npoints = [[1.0, 0.25], [5.0, 0.75]]\n\n', "")
    inst_only = inst_only.replace('[[automation]]\ntrack = "drums"\nparam = "12"\nfx = "plugin"\npoints = [[2.0, 0.0], [3.0, 1.0]]\n', "")
    s2 = Song.loads(inst_only)
    assert s2.plugin_refusal() == want, s2.plugin_refusal()
    raises(lambda: R.Renderer(s2, disk_cache=False).render(), want)
    # a frozen track: read and written back byte for byte, and the renderer refuses it
    frozen = make_song().dumps().replace('name = "kick"\ngroup = "drums"\n', 'name = "kick"\ngroup = "drums"\nfrozen = "hit"\n', 1)
    sf = Song.loads(frozen)
    sf.validate()
    assert sf.dumps() == frozen, "frozen key round trip"
    assert sf.plugin_refusal() == ("track kick is frozen; the Python renderer doesn't play frozen tracks: "
                                   "render with --engine rust (daw-rs-rust) or the editor"), sf.plugin_refusal()
    raises(lambda: R.Renderer(sf, disk_cache=False).render(), sf.plugin_refusal())
    # layer and arp keys: read and written back byte for byte, a rename follows, the renderer refuses them
    lay = ('[[tracks]]\nname = "lead"\ninstrument = "s"\narp = { mode = "random", rate = "1/8t", gate = 0.5, octaves = 2, seed = 3 }\n\n'
           '[[tracks]]\nname = "keys"\nlayer = [{ track = "lead", db = -3.0, high = 59 }, { track = "lead2", low = 60, vel_low = 20 }]\n')
    base = ('[song]\nname = "t"\nbpm = 120.0\nkey = "C minor"\nbars = 2\n\n'
            '[plugins.s]\nname = "Synth"\nid = "builtin:synth"\nformat = "builtin"\n\n'
            '[plugins.s2]\nname = "Synth"\nid = "builtin:synth"\nformat = "builtin"\n\n')
    lay = base + lay.replace('[[tracks]]\nname = "keys"', '[[tracks]]\nname = "lead2"\ninstrument = "s2"\n\n[[tracks]]\nname = "keys"')
    sl = Song.loads(lay)
    sl.validate()
    assert sl.dumps() == lay, "layer and arp round trip"
    assert "arpeggiator" in sl.plugin_refusal() or "layer" in sl.plugin_refusal(), sl.plugin_refusal()
    sl.rename_track("lead2", "pad")
    assert 'track = "pad", low = 60' in sl.dumps(), sl.dumps()
    for bad in (lay.replace('{ track = "lead", db', '{ trak = "lead", db'), lay.replace('mode = "random"', 'speed = 3, mode = "random"'),
                lay.replace('{ track = "lead", db', '{ track = "nobody", db')):
        raises(lambda b=bad: Song.loads(b).validate(), "")
    # a song with no plugin renders as before
    assert make_song().plugin_refusal() is None
    # the command line prints it as a normal error (no traceback)
    from daw import render as render_mod
    import io
    import contextlib
    p = TMP / "plug.song.toml"
    p.write_text(PLUGIN_SONG, encoding="utf-8")
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        assert render_mod.main([str(p)]) == 1
    assert buf.getvalue().strip() == "error: " + want_drums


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
    # pan (p) is a balance: p50 keeps the right side and halves the left; p-100 leaves only the left
    pan = play("1 1p50 1p-100 1p0c0")
    lr = lambda k: np.abs(pan[0, k * beat + 2000:(k + 1) * beat - 2000]).max() / np.abs(pan[1, k * beat + 2000:(k + 1) * beat - 2000]).max()
    assert abs(lr(1) / lr(0) - 0.5) < 0.01, f"p50 plays L/R {lr(1) / lr(0):.3f} of centre"
    assert np.abs(pan[1, 2 * beat + 2000:3 * beat - 2000]).max() < 1e-6, "p-100 leaves the right side silent"
    assert np.array_equal(pan[:, 3 * beat:], play("1 1p50 1p-100 1")[:, 3 * beat:])
    # fine pitch (c) in cents: c50 is half a semitone up
    assert abs(pitch_of(play("1c50 . . ."), 2000, 4 * beat - 2000) - 60.5) < 0.05
    # release velocity (r) is the note off velocity of a plugin or a MIDI file: the built-in
    # instruments ignore it, so the render is the same sample for sample
    assert np.array_equal(play("1 1r64 1c0r127 1"), play("1 1 1 1"))
    from framework import plan
    ev, _ = plan.parse_note_text("~b3'v90p-40c15r64m 5r127 1")
    assert [e.rel for e in ev] == [64, 127, 0], ev
    for bad, why in (("1r0", "release velocity runs 1 to 127"), ("1r128", "release velocity runs 1 to 127"), ("1mr5", "bad note token"), ("1r5c5", "bad note token")):
        try:
            plan.parse_note_text(bad)
        except plan.PlanError as e:
            assert why in str(e), e
        else:
            raise AssertionError(f"{bad} was accepted")
    # the song file keeps the mark and reads back byte for byte
    t = text.replace('notes = "1"', 'notes = "1r64 3 5v90p20c-5r1m -"')
    song = Song.loads(t, s.path)
    song.validate()
    assert song.dumps() == t


def test_tempo_marks():
    """[[tempo]] and [[signature]] read, check and write back as the Rust model writes them; the
    renderer refuses them; a song without them writes as before."""
    s = make_song()
    plain = s.dumps()
    assert "[[tempo]]" not in plain and "[[signature]]" not in plain
    marks = "\n[[tempo]]\nbar = 5\nbpm = 150.0\n\n[[tempo]]\nbar = 7\nbpm = 90\n\n[[signature]]\nbar = 3\nnum = 7\nden = 8\n"
    at = plain.index("\n[samples.")
    text = plain[:at] + marks + plain[at:]
    t = Song.loads(text)
    assert t.tempos == [{"bar": 5, "bpm": 150.0}, {"bar": 7, "bpm": 90}] and t.signatures == [{"bar": 3, "num": 7, "den": 8}]
    assert t.dumps() == text, t.dumps()
    assert "tempo changes or time signatures" in t.plugin_refusal()
    raises(lambda: R.Renderer(t, disk_cache=False).render(), "tempo changes or time signatures")
    raises(lambda: Song.loads(text.replace("bar = 5\n", "bar = 1\n")), "bar 1 plays at the song BPM")
    raises(lambda: Song.loads(text.replace("bar = 7\n", "bar = 4\n")), "in bar order")
    raises(lambda: Song.loads(text.replace("bar = 7\n", "bar = 99\n")), "outside the song's bars")
    raises(lambda: Song.loads(text.replace("bpm = 150.0", "bpm = 500")), "500 is outside 40 .. 300")
    raises(lambda: Song.loads(text.replace("den = 8", "den = 3")), "7/3 is not a time signature")
    raises(lambda: Song.loads(text.replace("den = 8", "den = 8\nfoo = 1")), "unknown key foo")
    t.info.sections = []
    raises(lambda: t.set_song(bars=6), "outside the song's bars")
    # a ramp: ramp = true reads and writes back byte for byte; the renderer refuses it
    ramped = text.replace("bar = 7\nbpm = 90\n", "bar = 7\nbpm = 90\nramp = true\n")
    r = Song.loads(ramped)
    assert r.tempos[1] == {"bar": 7, "bpm": 90, "ramp": True}
    assert r.dumps() == ramped, r.dumps()
    assert r.plugin_refusal().endswith("render with --engine rust (daw-rs-rust) or the editor")
    assert "tempo ramp" in r.plugin_refusal()
    raises(lambda: R.Renderer(r, disk_cache=False).render(), "the song has a tempo ramp")
    raises(lambda: Song.loads(ramped.replace("ramp = true", "ramp = 1")), "ramp: must be true or false")
    # ramp = false is read and not written back (as the Rust model)
    assert "ramp" not in Song.loads(ramped.replace("ramp = true", "ramp = false")).dumps()


def test_note_text_follows_the_time_signature():
    """With [[signature]], each bar of a note clip's text spans the song bar it lands on, in every
    pass (the Rust model's roll::Meter): 9 steps load in a 3/4 bar, not in a 4/4 one."""
    s = make_song()
    plain = s.dumps()
    at = plain.index("\n[samples.")
    # bar 3 is 3/4, the others 4/4
    text = plain[:at] + "\n[[signature]]\nbar = 3\nnum = 3\nden = 4\n\n[[signature]]\nbar = 4\nnum = 4\nden = 4\n" + plain[at:]
    clip = '\n[[clips]]\ntrack = "pad"\nbars = [%d, %d]\nsample = "tone"\nnotes = "%s"\n'
    Song.loads(text + clip % (2, 3, "1 . . . | 1 2 3 4 5 6 7 8 9"), s.path).validate()
    Song.loads(text + clip % (3, 3, "1 2 3 4 5 6 7 8 9"), s.path).validate()
    raises(lambda: Song.loads(text + clip % (2, 3, "1 . . . | 1 2 3 4 5"), s.path).validate(), "bar 2 has 5 steps")
    # the second pass lands on bar 4 (4/4), which 9 steps don't fit
    raises(lambda: Song.loads(text + clip % (3, 4, "1 2 3 4 5 6 7 8 9"), s.path).validate(), "bar 1 has 9 steps; it lands on a bar of 4 beats")


def test_note_clip_bend():
    """A note clip's bend and bend_range read, check and write back as the Rust model writes them;
    the renderer refuses a song with bend; a clip without bend writes as before."""
    s = make_song()
    plain = s.dumps() + '\n[[clips]]\ntrack = "pad"\nbars = [1, 1]\nsample = "tone"\nnotes = "1"\noctave = 4\n'
    assert Song.loads(plain, s.path).dumps() == plain
    text = plain + 'bend = [[0.0, 0.0], [1.5, 2.0, -0.5], [2.0, -1.25, "hold"]]\nbend_range = 12\n'
    t = Song.loads(text, s.path)
    c = t.clips[-1]
    assert c.bend == [[0.0, 0.0], [1.5, 2.0, -0.5], [2.0, -1.25, "hold"]] and c.bend_range == 12
    assert t.dumps() == text, t.dumps()
    assert "has pitch bend" in t.plugin_refusal()
    raises(lambda: R.Renderer(t, disk_cache=False).render(), "has pitch bend")
    raises(lambda: Song.loads(plain + "bend = [[0.0, 3.0]]\n", s.path), "bend semitones: 3.0 is outside -2 .. 2")
    raises(lambda: Song.loads(plain + "bend = [[0.0, 0.0]]\nbend_range = 49\n", s.path), "bend_range: 49 is outside 1 .. 48")
    raises(lambda: Song.loads(plain + "bend = [[-1.0, 0.0]]\n", s.path), "bend beat: -1.0 is outside 0 .. None")
    raises(lambda: Song.loads(plain + "bend = [[2.0, 0.0], [1.0, 0.0]]\n", s.path), "bend points must be in beat order")
    raises(lambda: Song.loads(plain + "bend = [[0.0, 0.0, 2]]\n", s.path), "bend curve: 2 is outside -1 .. 1")
    raises(lambda: Song.loads(plain + "bend = [[0.0]]\n", s.path), "bend point [0.0]: use [beat, semitones]")


def test_note_clip_lanes():
    """A note clip's controllers and bend_loop read, check and write back as the Rust model writes
    them; the renderer refuses a song with lanes; a clip without them writes as before."""
    s = make_song()
    plain = s.dumps() + '\n[[clips]]\ntrack = "pad"\nbars = [1, 1]\nsample = "tone"\nnotes = "1"\noctave = 4\n'
    assert Song.loads(plain, s.path).dumps() == plain
    text = plain + ('bend_loop = true\n'
                    'controllers = [{ lane = "cc1", points = [[0.0, 0.0], [1.5, 64.5, -0.5], [2.0, 127.0, "hold"]] }, '
                    '{ lane = "pressure:60", points = [[0.0, 10.0]] }]\n')
    t = Song.loads(text, s.path)
    c = t.clips[-1]
    assert c.bend_loop is True and c.controllers[0]["lane"] == "cc1" and c.controllers[1]["points"] == [[0.0, 10.0]]
    assert t.dumps() == text, t.dumps()
    assert "has controller lanes" in t.plugin_refusal()
    assert "render with --engine rust (daw-rs-rust) or the editor" in t.plugin_refusal()
    raises(lambda: R.Renderer(t, disk_cache=False).render(), "has controller lanes")
    bad = lambda lanes: Song.loads(plain + f"controllers = {lanes}\n", s.path)
    raises(lambda: bad('[{ lane = "cc128", points = [[0.0, 0.0]] }]'), "lane must be cc0-cc127")
    raises(lambda: bad('[{ lane = "pressure:200", points = [[0.0, 0.0]] }]'), "lane must be cc0-cc127")
    raises(lambda: bad('[{ lane = "wheel", points = [[0.0, 0.0]] }]'), "lane must be cc0-cc127")
    raises(lambda: bad('[{ lane = "cc1", points = [] }]'), "a lane needs a point")
    raises(lambda: bad('[{ lane = "cc1", points = [[0.0, 128.0]] }]'), "value: 128.0 is outside 0 .. 127")
    raises(lambda: bad('[{ lane = "cc1", points = [[2.0, 0.0], [1.0, 0.0]] }]'), "points must be in beat order")
    raises(lambda: bad('[{ lane = "cc1", points = [[0.0, 0.0]] }, { lane = "cc1", points = [[0.0, 1.0]] }]'), "a clip has one lane of each kind")


def test_clip_limits_follow_the_bar():
    """A clip's beat and length limits use the real bar length (7/8 = 3.5 beats, 5/4 = 5, 12/8 = 6)."""
    plain = make_song().dumps()
    at = plain.index("\n[samples.")
    sigs = ("\n[[signature]]\nbar = 3\nnum = 7\nden = 8\n\n[[signature]]\nbar = 5\nnum = 5\nden = 4\n"
            "\n[[signature]]\nbar = 7\nnum = 12\nden = 8\n")
    text = plain[:at] + sigs + plain[at:]

    def check(bars, beat, beats=None, song_text=text):
        t = Song.loads(song_text)
        c = t.clips[0]
        c.bars, c.beat, c.beats = bars, beat, beats
        t.validate()

    check([3, 3], 4.49)
    raises(lambda: check([3, 3], 4.5), "clips[0] beat: 4.5 is outside 1 .. 4.499999")
    check([5, 5], 5.5)
    raises(lambda: check([5, 5], 6.0), "clips[0] beat: 6.0 is outside 1 .. 5.999999")
    check([7, 7], 6.99)
    raises(lambda: check([7, 7], 7.0), "clips[0] beat: 7.0 is outside 1 .. 6.999999")
    check([1, 1], 4.99)
    raises(lambda: check([1, 1], 5.0), "clips[0] beat: 5.0 is outside 1 .. 4.999999")
    check([3, 3], 1.0, 3.5)
    raises(lambda: check([3, 3], 1.0, 3.6), "clips[0] beats: 3.6 is outside 0.015625 .. 3.5")
    check([3, 5], 1.0, 12.0)
    raises(lambda: check([3, 5], 1.0, 12.5), "clips[0] beats: 12.5 is outside 0.015625 .. 12")
    check([7, 8], 1.0, 12.0)
    raises(lambda: check([7, 8], 1.0, 12.5), "clips[0] beats: 12.5 is outside 0.015625 .. 12")
    # no signatures: the old numbers and texts
    check([1, 1], 4.99, 4.0, plain)
    raises(lambda: check([1, 1], 5.0, None, plain), "clips[0] beat: 5.0 is outside 1 .. 4.999999")
    raises(lambda: check([1, 1], 1.0, 4.5, plain), "clips[0] beats: 4.5 is outside 0.015625 .. 4")


def test_markers():
    """[[marker]] reads, checks and writes back as the Rust model writes it; a song without markers
    writes as before; the renderer plays a song that has them."""
    s = make_song()
    plain = s.dumps()
    assert "[[marker]]" not in plain
    marks = '\n[[marker]]\nbar = 1\nname = "Intro"\n\n[[marker]]\nbar = 5\nname = "Big \\"Drop\\""\n'
    at = plain.index("\n[samples.")
    text = plain[:at] + marks + plain[at:]
    t = Song.loads(text)
    assert t.markers == [{"bar": 1, "name": "Intro"}, {"bar": 5, "name": 'Big "Drop"'}]
    assert t.dumps() == text, t.dumps()
    assert t.plugin_refusal() is None
    sig = "\n[[signature]]\nbar = 3\nnum = 7\nden = 8\n"
    both = plain[:at] + sig + marks + plain[at:]
    assert Song.loads(both).dumps() == both
    raises(lambda: Song.loads(text.replace("bar = 1\n", "bar = 0\n")), "is before bar 1")
    raises(lambda: Song.loads(text.replace("bar = 5\n", "bar = 1\n")), "in bar order, one per bar")
    raises(lambda: Song.loads(text.replace('name = "Intro"', 'name = ""')), "non-empty string")
    raises(lambda: Song.loads(text.replace('name = "Intro"', "name = 3")), "must be text")
    raises(lambda: Song.loads(text.replace('name = "Intro"', 'name = "Intro"\nfoo = 1')), "unknown key foo")
    raises(lambda: Song.loads(text.replace('name = "Intro"\n', "")), "needs bar and name")
    raises(lambda: Song.loads(plain.replace("bars = ", 'marker = 3\nbars = ', 1)), "unknown key marker")

def test_clip_name_and_color():
    """A clip name and colour read, check and write back as the Rust model writes them; empty ones
    stay out of the file; they change no sound, so the renderer plays the clip."""
    s = make_song()
    plain = s.dumps()
    assert "color" not in plain.split("[[clips]]", 1)[1]
    i = next(k for k, c in enumerate(s.clips) if not c.is_note)
    s.clips[i].name = "Verse loop"
    s.clips[i].color = "#e0a030"
    text = s.dumps()
    assert 'name = "Verse loop"' in text and 'color = "#e0a030"' in text, text
    t = Song.loads(text)
    assert t.clips[i].name == "Verse loop" and t.dumps() == text
    assert t.plugin_refusal() is None
    assert clip_fields(t.clips[i])["color"] == "#e0a030" and "name" not in clip_fields(make_song().clips[i])
    raises(lambda: Song.loads(text.replace("#e0a030", "red")), "color")
    t2 = Song.loads(text)
    t2.clips[i].name = "a" + chr(10) + "b"
    raises(lambda: t2.validate(), "name")


def test_sample_edits_gain_silence_part():
    """gain, silence and part parse, check and write back as the Rust model writes them; the
    Python renderer refuses a sample that has one instead of playing it wrong."""
    for good in ("gain -6", "silence 0.1s 0.2s", "part 0 0.5s reverse", "part 0.25s end fade out",
                 "part 0 end normalize", "part 0 end normalize -3", "part 1b 2b gain -12"):
        assert ed.parse_edit(good), good
    raises(lambda: ed.parse_edit("gain 40"), "gain is -96..24 dB")
    raises(lambda: ed.parse_edit("part 0 1s wobble"), "part <from> <to> reverse")
    raises(lambda: ed.parse_edit("part 0 1s gain"), "needs a dB value")
    s = make_song()
    name = next(iter(s.samples))
    s.samples[name].edits = ["gain -6", "part 0 0.5s fade in"]
    text = s.dumps()
    t = Song.loads(text)
    assert t.dumps() == text and t.samples[name].edits == ["gain -6", "part 0 0.5s fade in"]
    msg = t.plugin_refusal()
    assert msg and "gain -6" in msg and "--engine rust" in msg, msg
    assert make_song().plugin_refusal() is None


def test_clip_fade_curve():
    """A clip's fade_curve reads, checks and writes back as the Rust model writes it; it stays out
    of the file and the change keys when it is linear; the renderer refuses an equal-power fade."""
    s = make_song()
    plain = s.dumps()
    assert "fade_curve" not in plain
    i = next(k for k, c in enumerate(s.clips) if not c.is_note)
    s.clips[i].fade_curve = "equal_power"
    s.clips[i].fade_out_ms = 500.0
    text = s.dumps()
    assert 'fade_curve = "equal_power"' in text, text
    t = Song.loads(text)
    assert t.clips[i].fade_curve == "equal_power" and t.dumps() == text
    msg = t.plugin_refusal()
    assert "equal-power fade" in msg and "render with --engine rust (daw-rs-rust) or the editor" in msg, msg
    assert "fade_curve" not in clip_fields(make_song().clips[i]) and clip_fields(t.clips[i])["fade_curve"] == "equal_power"
    raises(lambda: Song.loads(text.replace("equal_power", "sine")), "fade_curve")
    assert make_song().plugin_refusal() is None


def test_eq_bands():
    """The eq's bands 2 to 8, its notch and its on switch read, check and write back as the Rust model writes
    them; a song that uses none of them renders as before; the renderer refuses one that does."""
    s = make_song()
    s.add_track("pad2", fx=["eq lowcut 120Hz", "eq bell 400Hz -3dB q=2"])
    assert s.plugin_refusal() is None
    for spec, spec_out in (
            ("eq lowcut 120Hz b2_on=1 b2_mode=notch b2_freq=800Hz b2_q=4",
             "eq lowcut 120Hz b2_mode=notch b2_freq=800Hz b2_q=4 b2_on=1"),
            ("eq notch 1kHz q=3", "eq notch 1kHz 0dB q=3"),
            ("eq bell 1kHz 0dB on=0", "eq bell 1kHz 0dB on=0"),
            ("eq b8_on=1 b8_gain=-3dB", "eq bell 1kHz 0dB b8_gain=-3dB b8_on=1"),
            ("eq bell 1kHz 0dB q=2", "eq bell 1kHz 0dB q=2")):
        assert fx.parse(spec).spec() == spec_out, (spec, fx.parse(spec).spec())
        assert fx.parse(spec_out).spec() == spec_out
    # only the strings with a notch, band 1 off or a band 2 to 8 value need the Rust engine
    assert [fx.parse(x).rust_only() for x in ("eq", "eq lowcut 80Hz slope=48 q=2", "eq bell 1kHz 3dB",
                                              "eq notch 1kHz", "eq on=0", "eq b3_on=1", "eq b5_freq=2kHz")] == \
        [False, False, False, True, True, True, True]
    t = make_song()
    t.add_track("pad2", fx=["eq lowcut 120Hz b2_on=1"])
    text = t.dumps()
    u = Song.loads(text)
    assert u.dumps() == text and u.tracks[-1].fx == ["eq lowcut 120Hz b2_on=1"]
    msg = u.plugin_refusal()
    assert msg and "eq" in msg and "bands 2 to 8" in msg and msg.endswith("render with --engine rust (daw-rs-rust) or the editor"), msg
    raises(lambda: R.Renderer(u, disk_cache=False).render(), "render with --engine rust")
    # automation of a band value is read and checked; the renderer refuses all but freq and gain
    a = make_song()
    a.add_track("pad2", fx=["eq lowcut 120Hz"])
    a.set_automation("pad2", "freq", [[1, 100.0], [2, 200.0]], fx=1)
    a.set_automation("pad2", "gain", [[1, 0.0], [2, -3.0]], fx=1)
    assert a.plugin_refusal() is None
    a.set_automation("pad2", "q", [[1, 0.5], [2, 2.0]], fx=1)
    assert "q automation on an eq" in a.plugin_refusal(), a.plugin_refusal()
    b = make_song()
    b.add_track("pad2", fx=["eq lowcut 120Hz"])
    b.set_automation("pad2", "b4_gain", [[1, 0.0], [2, -3.0]], fx=1)
    assert Song.loads(b.dumps()).dumps() == b.dumps() and "b4_gain automation on an eq" in b.plugin_refusal()
    raises(lambda: b.set_automation("pad2", "mode", [[1, 0], [2, 1]], fx=1), "can't be automated")
    raises(lambda: b.set_automation("pad2", "b2_slope", [[1, 12], [2, 48]], fx=1), "can't be automated")
    raises(lambda: b.set_automation("pad2", "b9_freq", [[1, 100.0], [2, 200.0]], fx=1), "no parameter 'b9_freq'")
    raises(lambda: b.set_automation("pad2", "b2_gain", [[1, 0.0], [2, 20.0]], fx=1), "outside")
    # values are checked like the rest
    for bad, want in (("eq b2_freq=10Hz", "outside"), ("eq b3_gain=20dB", "outside"), ("eq b4_q=0.01", "outside"),
                      ("eq b5_on=2", "outside"), ("eq b5_mode=peak", "use one of"), ("eq b9_on=1", "no parameter 'b9_on'"),
                      ("eq b5_on=1 b5_on=0", "given twice")):
        try:
            fx.parse(bad)
            raise AssertionError(f"'{bad}' was accepted")
        except fx.FxError as err:
            assert want in str(err), (bad, str(err))


def test_eq_boost_range():
    """An eq gain goes from -24 to +18 dB on every band. The Python twin reads and writes the higher values
    byte for byte; it plays at most +3 dB and refuses a song above that."""
    msg_end = "render with --engine rust (daw-rs-rust) or the editor"
    for pre in ("", "b2_", "b8_"):
        e = fx.parse(f"eq {pre}gain=18dB" if pre else "eq bell 1kHz 18dB")
        assert e.v[pre + "gain"] == 18.0
        assert fx.parse(e.spec()).spec() == e.spec()
        assert fx.parse(f"eq {pre}gain=-24dB" if pre else "eq bell 1kHz -24dB").v[pre + "gain"] == -24.0
        for bad in (f"eq {pre}gain=18.5dB", f"eq {pre}gain=-24.5dB"):
            try:
                fx.parse(bad)
                raise AssertionError(f"'{bad}' was accepted")
            except fx.FxError as err:
                assert "outside" in str(err), (bad, str(err))
    assert [fx.parse(x).rust_only() for x in ("eq bell 1kHz 3dB", "eq bell 1kHz 3.5dB", "eq lowshelf 80Hz 18dB", "eq highcut 5kHz")] ==         [False, True, True, False]
    # a song with a +18 dB band 1 and one with a +18 dB band 8: read, written back byte for byte, refused by the renderer
    for spec in ("eq bell 1kHz 18dB", "eq lowcut 120Hz b8_on=1 b8_gain=18dB"):
        t = make_song()
        t.add_track("loud", fx=[spec])
        text = t.dumps()
        u = Song.loads(text)
        assert u.dumps() == text and u.tracks[-1].fx == [spec], u.tracks[-1].fx
        msg = u.plugin_refusal()
        assert msg and msg.endswith(msg_end) and "eq" in msg, msg
        raises(lambda: R.Renderer(u, disk_cache=False).render(), "render with --engine rust")
    # gain automation: up to +18 dB is a valid lane, and above +3 dB the renderer refuses it
    a = make_song()
    a.add_track("pad2", fx=["eq bell 1kHz 0dB"])
    a.set_automation("pad2", "gain", [[1, 0.0], [2, 2.0]], fx=1)
    assert a.plugin_refusal() is None
    a.set_automation("pad2", "gain", [[1, 0.0], [2, 18.0]], fx=1)
    assert Song.loads(a.dumps()).dumps() == a.dumps()
    msg = a.plugin_refusal()
    assert msg and "above +3 dB" in msg and msg.endswith(msg_end), msg
    raises(lambda: a.set_automation("pad2", "gain", [[1, 0.0], [2, 18.5]], fx=1), "outside")
    # a song with no boost over +3 dB is as it was: not refused, same text
    old = make_song()
    old.add_track("quiet", fx=["eq bell 1kHz 3dB", "eq lowshelf 200Hz -24dB"])
    assert old.plugin_refusal() is None and Song.loads(old.dumps()).dumps() == old.dumps()


def test_clip_takes():
    """A clip's take_group and take read, check and write back as the Rust model writes them; they
    stay out of the file and the change keys on a clip that is no take; they change no sound, so the
    renderer plays a song that has them."""
    s = make_song()
    plain = s.dumps()
    assert "take" not in plain
    i = next(k for k, c in enumerate(s.clips) if not c.is_note)
    j = next(k for k, c in enumerate(s.clips) if not c.is_note and k != i)
    for k, n in ((i, 1), (j, 2)):
        s.clips[k].take_group = "vox_rec1"
        s.clips[k].take = n
    text = s.dumps()
    assert text.count('take_group = "vox_rec1"') == 2 and "take = 1\n" in text and "take = 2\n" in text, text
    t = Song.loads(text)
    assert t.dumps() == text and t.clips[i].take_group == "vox_rec1" and t.clips[j].take == 2
    assert clip_fields(t.clips[i])["take"] == 1 and "take" not in clip_fields(make_song().clips[i])
    assert t.plugin_refusal() is None
    raises(lambda: Song.loads(text.replace("take = 1\n", "", 1)), "take")
    raises(lambda: Song.loads(text.replace("take = 1\n", "take = -1\n", 1)), "take")


def test_clip_stretch():
    """An audio clip's stretch reads, checks and writes back as the Rust model writes it; it stays
    out of the render and change keys when it is 1; the renderer refuses a stretched clip."""
    s = make_song()
    plain = s.dumps()
    assert "stretch =" not in plain
    i = next(k for k, c in enumerate(s.clips) if not c.is_note)
    s.clips[i].stretch = 1.5
    text = s.dumps()
    assert "stretch = 1.5" in text, text
    t = Song.loads(text)
    assert t.clips[i].stretch == 1.5 and t.dumps() == text
    assert "is stretched" in t.plugin_refusal()
    assert "stretch" not in clip_fields(make_song().clips[i]) and clip_fields(t.clips[i])["stretch"] == 1.5
    raises(lambda: Song.loads(text.replace("stretch = 1.5", "stretch = 5")), "stretch")
    assert make_song().plugin_refusal() is None



def test_clip_warp():
    """An audio clip's transpose and warp keys read, check and write back as the Rust model writes
    them; they stay out of the file and the change keys at their defaults; the renderer refuses
    them; a song without them writes as before."""
    s = make_song()
    plain = s.dumps()
    for k in ("transpose =", "warp =", "warp_bpm =", "warp_markers ="):
        assert k not in plain, plain
    i = next(k for k, c in enumerate(s.clips) if not c.is_note)
    s.clips[i].transpose = -3.5
    s.clips[i].warp = True
    s.clips[i].warp_bpm = 128.0
    s.clips[i].warp_markers = [[0.5, 2.0], [1.0, 3.5]]
    text = s.dumps()
    assert "transpose = -3.5" in text and "warp = true" in text and "warp_bpm = 128.0" in text, text
    assert "warp_markers = [" in text, text
    t = Song.loads(text)
    c = t.clips[i]
    assert (c.transpose, c.warp, c.warp_bpm, c.warp_markers) == (-3.5, True, 128.0, [[0.5, 2.0], [1.0, 3.5]])
    assert t.dumps() == text
    assert t.plugin_refusal() == (f"a clip on {c.track} is transposed or warped; the Python renderer doesn't play that: "
                                  "render with --engine rust (daw-rs-rust) or the editor")
    assert clip_fields(t.clips[i])["warp_bpm"] == 128.0
    assert not {"transpose", "warp", "warp_bpm", "warp_markers"} & set(clip_fields(make_song().clips[i]))
    assert make_song().dumps() == plain and make_song().plugin_refusal() is None
    # polarity, stereo separation, sends to plain tracks, keyed dynamics: read and written, refused
    for extra, word in (
        ('polarity = true', "polarity"),
        ('stereo_sep = 40.0', "stereo separation"),
    ):
        with_key = plain.replace('name = "kick"', f'name = "kick"\n{extra}', 1)
        u = Song.loads(with_key)
        d = u.dumps()
        assert extra in d and Song.loads(d).dumps() == d, extra
        assert word in u.plugin_refusal() and u.plugin_refusal().endswith("render with --engine rust (daw-rs-rust) or the editor")
    raises(lambda: Song.loads(text.replace("transpose = -3.5", "transpose = 25")), "transpose")
    raises(lambda: Song.loads(text.replace("warp_bpm = 128.0", "warp_bpm = 5.0")), "warp_bpm")
    raises(lambda: Song.loads(text.replace("[1.0, 3.5]", "[0.25, 3.5]")), "rise")
    raises(lambda: Song.loads(text.replace("[1.0, 3.5]", "[1.0, 200.0]")), "more than 16 times")
    raises(lambda: Song.loads(text.replace("warp = true", "warp = true\npitch = 2.0")), "can't also have stretch or pitch")


def test_clip_pan_and_pitch():
    """An audio clip's pan and pitch (a channel rack step's marks) read, check and write back as the
    Rust model writes them; they stay out of the change keys when 0; the renderer refuses them. A
    pattern's step marks pass through the song file untouched."""
    s = make_song()
    plain = s.dumps()
    assert "pan =" not in plain and "pitch =" not in plain
    i = next(k for k, c in enumerate(s.clips) if not c.is_note)
    s.clips[i].pan = -0.4
    s.clips[i].pitch = 7.0
    text = s.dumps()
    assert "pan = -0.4" in text and "pitch = 7.0" in text, text
    t = Song.loads(text)
    assert (t.clips[i].pan, t.clips[i].pitch) == (-0.4, 7.0) and t.dumps() == text
    assert "pan or a pitch" in t.plugin_refusal() and "render with --engine rust (daw-rs-rust) or the editor" in t.plugin_refusal()
    assert "pan" not in clip_fields(make_song().clips[i]) and clip_fields(t.clips[i])["pitch"] == 7.0
    raises(lambda: Song.loads(text.replace("pan = -0.4", "pan = 2")), "pan")
    raises(lambda: Song.loads(text.replace("pitch = 7.0", "pitch = 25")), "pitch")
    assert make_song().plugin_refusal() is None
    # step marks inside a pattern row are kept as they are
    row = "  { track = \"%s\", sample = \"%s\", steps = \"x@80p-40t7 - xt-3.5 xp+40\" }," % (s.tracks[0].name, next(iter(s.samples)))
    rows = "name = \"b\"\nbars = 1\nstep = \"1/4\"\nrows = [\n" + row + "\n]\n"
    u = Song.loads(plain + "\n[[patterns]]\n" + rows)
    assert "x@80p-40t7 - xt-3.5 xp+40" in u.dumps()


def test_clip_filter_and_row_swing():
    """An audio clip's low-pass (a channel rack step's f and q marks) and a pattern row's own swing
    read, check and write back as the Rust model writes them; they stay out of the file at their
    defaults; the renderer refuses a filtered clip. A song with neither saves as it did."""
    s = make_song()
    plain = s.dumps()
    assert "filter_" not in plain and "swing" not in plain
    i = next(k for k, c in enumerate(s.clips) if not c.is_note)
    s.clips[i].filter_hz = 800.0
    text = s.dumps()
    assert "filter_hz = 800.0" in text and "filter_q" not in text, text
    s.clips[i].filter_q = 4.0
    text = s.dumps()
    assert "filter_hz = 800.0" in text and "filter_q = 4.0" in text, text
    t = Song.loads(text)
    assert (t.clips[i].filter_hz, t.clips[i].filter_q) == (800.0, 4.0) and t.dumps() == text
    assert "low-pass filter" in t.plugin_refusal() and "render with --engine rust (daw-rs-rust) or the editor" in t.plugin_refusal()
    assert "filter_hz" not in clip_fields(make_song().clips[i]) and clip_fields(t.clips[i])["filter_hz"] == 800.0
    raises(lambda: Song.loads(text.replace("filter_hz = 800.0", "filter_hz = 19")), "filter_hz")
    raises(lambda: Song.loads(text.replace("filter_hz = 800.0", "filter_hz = 20001")), "filter_hz")
    raises(lambda: Song.loads(text.replace("filter_q = 4.0", "filter_q = 13")), "filter_q")
    raises(lambda: Song.loads(text.replace("filter_hz = 800.0\n", "")), "filter_q needs a filter_hz")
    assert make_song().plugin_refusal() is None
    # a row's own swing is kept as it is
    row = "  { track = \"%s\", sample = \"%s\", steps = \"x@80p-40t7f800q4 - xt-3.5 xf120\", swing = 66.7 }," % (s.tracks[0].name, next(iter(s.samples)))
    rows = "name = \"b\"\nbars = 1\nstep = \"1/4\"\nrows = [\n" + row + "\n]\n"
    u = Song.loads(plain + "\n[[patterns]]\n" + rows)
    assert "steps = \"x@80p-40t7f800q4 - xt-3.5 xf120\", swing = 66.7 }" in u.dumps()


def test_pre_fader_sends_and_look_ahead():
    """The keys of pre-fader sends, sends to groups and a look-ahead on comp and gate (all Rust
    only) read, check and write back byte for byte, and the renderer refuses the song."""
    s = make_song()
    plain = s.dumps()
    assert s.plugin_refusal() is None
    # a pre-fader send is a table
    text = plain.replace("sends = { verb = -6.0 }", "sends = { verb = { db = -6.0, pre = true } }")
    assert text != plain
    t = Song.loads(text)
    assert t.dumps() == text
    assert "before the fader" in t.plugin_refusal()
    # pre = false is the same send, written the short way only by the Rust model; it still reads
    u = Song.loads(plain.replace("sends = { verb = -6.0 }", "sends = { verb = { db = -6.0 } }"))
    assert u.plugin_refusal() is None
    raises(lambda: Song.loads(text.replace("pre = true", "pre = 1")), "pre")
    raises(lambda: Song.loads(text.replace("db = -6.0, ", "")), "missing db")
    raises(lambda: Song.loads(text.replace("pre = true", "pre = true, x = 1")), "unknown key x")
    raises(lambda: Song.loads(text.replace("{ db = -6.0, pre = true }", "{ db = 9.0, pre = true }")), "outside")
    # a send to a group
    g = plain.replace('name = "pad"\n', 'name = "pad"\nsends = { drums = -3.0 }\n')
    t = Song.loads(g)
    assert t.dumps() == g and "sends to the group drums" in t.plugin_refusal()
    raises(lambda: Song.loads(g.replace("sends = { drums = -3.0 }", "sends = { nowhere = -3.0 }")), "no such track")
    # a look-ahead on comp and gate: the default (1 ms) is not written, anything else is
    fxs = plain.replace('name = "pad"\n', 'name = "pad"\nfx = ["comp threshold=-20dB lookahead=4ms", "gate -50dB lookahead=0ms"]\n')
    fxs = Song.loads(fxs).dumps()          # the writer puts the chain one effect to a line
    t = Song.loads(fxs)
    assert t.dumps() == fxs and "look-ahead of 4 ms" in t.plugin_refusal()
    only_gate = Song.loads(fxs.replace("lookahead=4ms", "lookahead=0ms"))
    assert "with a look-ahead of 0 ms" in only_gate.plugin_refusal()
    default = Song.loads(fxs.replace("lookahead=4ms", "lookahead=1ms").replace("lookahead=0ms", "lookahead=1ms"))
    assert default.plugin_refusal() is None          # 1 ms is what the Python renderer plays
    raises(lambda: Song.loads(fxs.replace("lookahead=4ms", "lookahead=2.5ms")), "whole milliseconds")
    raises(lambda: Song.loads(fxs.replace("lookahead=4ms", "lookahead=11ms")), "outside")


def test_slice_settings():
    """Per-slice pitch, gain and reverse: read and written byte for byte, checked on load, defaults
    left out, and the Python renderer refuses a song that plays them."""
    s = make_song()
    name = next(iter(s.samples))
    text = s.dumps()
    assert "slices" not in text
    head = text.index(f"[samples.{name}]")
    end = text.index("\n\n", head)                  # the sample's table ends at the blank line
    add = "\nslices = [\n  { slice = 2, pitch = 3.0, gain_db = -2.5, reverse = true },\n  { slice = 5, pitch = -5 },\n]"
    with_s = text[:end] + add + text[end:]
    t = Song.loads(with_s)
    assert t.samples[name].slices == [{"slice": 2, "pitch": 3.0, "gain_db": -2.5, "reverse": True}, {"slice": 5, "pitch": -5}]
    assert t.dumps() == with_s, "slice settings write back as they were read"
    # default values are not written; an all-default entry drops out; entries come out sorted
    d = with_s.replace("{ slice = 5, pitch = -5 }", "{ slice = 5, pitch = 0, gain_db = 0.0, reverse = false },\n  { slice = 1, gain_db = 4 }")
    u = Song.loads(d)
    assert u.samples[name].slices == [{"slice": 1, "gain_db": 4}, {"slice": 2, "pitch": 3.0, "gain_db": -2.5, "reverse": True}]
    assert "slice = 5" not in u.dumps()
    # ranges and keys are checked on load
    raises(lambda: Song.loads(with_s.replace("pitch = 3.0", "pitch = 25")), "outside")
    raises(lambda: Song.loads(with_s.replace("gain_db = -2.5", "gain_db = 13")), "outside")
    raises(lambda: Song.loads(with_s.replace("slice = 5", "slice = 128")), "outside 0 .. 127")
    raises(lambda: Song.loads(with_s.replace("slice = 5", "slice = 2")), "appears twice")
    raises(lambda: Song.loads(with_s.replace("reverse = true", "reverse = 1")), "true or false")
    raises(lambda: Song.loads(with_s.replace("reverse = true", "loop = true")), "unknown key")
    # the Python renderer stops when a clip plays the sample
    want = (f"sample {name} has slice settings (pitch, gain or reverse); the Python renderer doesn't play them: "
            "render with --engine rust (daw-rs-rust) or the editor")
    assert t.plugin_refusal() == want, t.plugin_refusal()
    raises(lambda: R.Renderer(t, disk_cache=False).render(), want)
    assert make_song().plugin_refusal() is None


def test_master_gain_limit():
    """The master gain stays inside the limit the Rust renderer has (one number on both sides)."""
    import re
    src = (Path(__file__).resolve().parents[3] / "editor" / "engine" / "src" / "loudness.rs").read_text(encoding="utf-8")
    lo = float(re.search(r"MASTER_GAIN_MIN_DB: f64 = (-?[\d.]+);", src)[1])
    hi = float(re.search(r"MASTER_GAIN_MAX_DB: f64 = (-?[\d.]+);", src)[1])
    assert R.MASTER_GAIN_LIMITS_DB == (lo, hi), f"{R.MASTER_GAIN_LIMITS_DB} here, ({lo}, {hi}) in loudness.rs"

    n = 10 * SR
    sine = lambda f, amp: (amp * np.sin(2 * np.pi * f * np.arange(n) / SR)).astype(np.float32)  # noqa: E731
    # the bursts can't be clipped up to the target: this ran away to over +1000 dB
    sparse = np.zeros((2, n), dtype=np.float32)
    burst = (0.1 * np.sin(2 * np.pi * 1000.0 * np.arange(96) / SR)).astype(np.float32)
    for i in range(0, n, SR // 2):
        sparse[:, i:i + len(burst)] = burst
    y, info = R.master_stage(sparse, -14.0)
    assert info["gain_db"] == hi and info["steps"] == 1, info
    assert np.isfinite(y).all()

    # needs +47 dB: stops at the limit, unclipped and under the target
    quiet = np.stack([sine(200.0, 0.001)] * 2)
    y, info = R.master_stage(quiet, -14.0)
    assert info["gain_db"] == hi and info["steps"] == 1 and info["limiter_gr_db"] == 0.0, info
    assert abs(np.abs(y).max() - 0.001 * 10 ** (hi / 20)) < 3e-4, np.abs(y).max()

    # silence stays silent at 0 dB
    y, info = R.master_stage(np.zeros((2, 2 * SR), dtype=np.float32), -14.0)
    assert info["gain_db"] == 0.0 and info["steps"] == 0, info
    assert not y.any()

    # inside the limit the search is as it was: it reaches the target
    y, info = R.master_stage(np.stack([sine(200.0, 0.1)] * 2), -14.0)
    assert lo < info["gain_db"] < hi, info


TESTS = [test_song_keys, test_round_trip_stable, test_automation_curves, test_lfo_lanes, test_edits, test_instrument, test_render, test_note_marks, test_mute_and_color,
         test_plugins_round_trip, test_plugin_errors, test_plugin_edits, test_plugin_render_refusal, test_tempo_marks, test_clip_limits_follow_the_bar, test_note_clip_bend, test_markers, test_clip_stretch, test_clip_warp, test_clip_pan_and_pitch, test_clip_filter_and_row_swing, test_clip_fade_curve, test_clip_name_and_color, test_sample_edits_gain_silence_part, test_pre_fader_sends_and_look_ahead, test_slice_settings, test_clip_takes, test_master_gain_limit, test_eq_bands, test_eq_boost_range, test_note_clip_lanes]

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
