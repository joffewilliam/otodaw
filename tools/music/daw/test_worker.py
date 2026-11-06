"""Fast tests for daw/worker.py, the editor's render worker (generated audio, no plugins, no
downloads). Each test makes its own song and output folder, so tests don't depend on each other.

    python tools/music/daw/test_worker.py            all tests
    python tools/music/daw/test_worker.py pattern    tests whose name contains "pattern"

Covers: the output files sum to Renderer.render bit for bit (groups, returns, sidechain, automation,
a muted group); a one-track change runs only the chains it feeds and rewrites only those files;
the fixed-fader fast path gives the same numbers as the fader curve; the memory limit drops the
least recently used entries and renders stay right; the job order and replacement; the pipe
protocol with a stale result dropped; solo and option jobs; old output files cleaned up; the
plugin pool; the WAV file format.
"""
from __future__ import annotations

import io
import json
import shutil
import sys
import tempfile
import threading
from pathlib import Path

import numpy as np
import soundfile as sf

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from daw import edit as ed  # noqa: E402
from daw import fx as fxm  # noqa: E402
from daw import render as R  # noqa: E402
from daw import worker as W  # noqa: E402
from daw.song import Song  # noqa: E402

SR = 48000

SONG = """
[song]
name = "w"
genre = "riddim"
bpm = 120.0
key = "C minor"
bars = 4

[samples.hit]
from = "{hit}"
edits = ["trim 0 1b"]

[samples.tone]
from = "{tone}"

[[tracks]]
name = "drums"
kind = "group"
sends = { verb = -6.0 }
fx = ["comp threshold=-20dB ratio=4", "clip 6dB"]

[[tracks]]
name = "kick"
group = "drums"
fx = ["eq lowcut 40Hz"]

[[tracks]]
name = "hat"
group = "drums"
volume_db = -4.0
pan = 0.3
fx = ["eq lowcut 3kHz"]

[[tracks]]
name = "pad"
sidechain = { from = "kick", depth_db = 12.0 }
sends = { verb = -3.0 }
volume_db = -2.0
pan = -0.4

[[tracks]]
name = "lead"
volume_db = -6.0

[[tracks]]
name = "spare"
kind = "group"
mute = true

[[tracks]]
name = "low"
group = "spare"

[[tracks]]
name = "verb"
kind = "return"
fx = ["reverb wet=100%"]

[[clips]]
track = "kick"
bars = [1, 4]
sample = "hit"
loop = true

[[clips]]
track = "hat"
bars = [1, 4]
sample = "hit"
beat = 1.5
beats = 14.0
loop = true

[[clips]]
track = "pad"
bars = [1, 4]
sample = "tone"
loop = true

[[clips]]
track = "lead"
bars = [2, 3]
sample = "tone"
loop = true

[[clips]]
track = "low"
bars = [1, 4]
sample = "tone"
loop = true

[[automation]]
track = "lead"
param = "volume_db"
points = [[2.0, -12.0], [3.5, 0.0]]
"""


def tone(midi, secs, decay=0.0, amp=0.5):
    t = np.arange(int(secs * SR)) / SR
    f = 440 * 2 ** ((midi - 69) / 12)
    x = amp * np.sin(2 * np.pi * f * t) * np.exp(-decay * t)
    return np.stack([x, x * 0.9]).astype(np.float32)


class Env:
    """A temp folder with the song, its samples, an edit cache and an output folder."""

    def __init__(self):
        self.dir = Path(tempfile.mkdtemp(prefix="daw_worker_test_"))
        ed.CACHE_DIR = self.dir / "edits"
        ed.CACHE_DIR.mkdir()
        files = {}
        for n, x in (("hit", tone(45, 0.1, decay=30, amp=0.9)), ("tone", tone(60, 2.0, amp=0.2))):
            p = self.dir / f"{n}.wav"
            sf.write(str(p), x.T, SR, subtype="FLOAT")
            files[n] = p.as_posix()
        self.text = SONG.replace("{hit}", files["hit"]).replace("{tone}", files["tone"])
        self.path = self.dir / "w.song.toml"
        self.path.write_text(self.text, encoding="utf-8")
        self.out = self.dir / "outputs"

    def song(self, text=None) -> Song:
        return Song.loads(text or self.text, self.path)

    def worker(self, **kw) -> W.Worker:
        w = W.Worker(out_dir=self.out, disk_cache=False, keep_plugins=False, **kw)
        w.open(self.path)
        return w

    def close(self):
        shutil.rmtree(self.dir, ignore_errors=True)


def reference(song: Song):
    return R.Renderer(Song.loads(song.dumps(), song.path), disk_cache=False).render(stems=True, master=False, levels=False)


def summed(res) -> np.ndarray:
    mix = None
    for o in res["outputs"]:
        if o["mute"]:
            continue
        y = np.array(W.read_wav_f32(Path(o["file"])))
        mix = y if mix is None else mix + y
    return mix


# ---------------------------------------------------------------- tests
def test_outputs_sum_to_render(e: Env):
    w = e.worker()
    s = e.song()
    res = w.render_outputs(s)
    names = [o["name"] for o in res["outputs"]]
    assert names == ["drums", "pad", "lead", "spare", "verb"], names
    ref = reference(s)
    for o in res["outputs"]:
        y = W.read_wav_f32(Path(o["file"]))
        assert y.shape == ref.audio.shape, (o["name"], y.shape, ref.audio.shape)
        if not o["mute"]:
            assert np.array_equal(y, ref.stems[o["name"]]), f"{o['name']} differs from Renderer.render's stem"
    spare = [o for o in res["outputs"] if o["name"] == "spare"][0]
    assert spare["mute"] and np.abs(W.read_wav_f32(Path(spare["file"]))).max() > 1e-3, \
        "a muted group is written as if not muted, so the player can unmute it"
    assert np.array_equal(summed(res), ref.audio), "the sum of the files must be Renderer.render's mix"
    assert res["target_lufs"] == R.genre_target_lufs("riddim") and res["ceiling_dbtp"] == -1.0, res
    lead = [o for o in res["outputs"] if o["name"] == "lead"][0]
    assert lead["automated"] and not [o for o in res["outputs"] if o["name"] == "pad"][0]["automated"]


def test_one_track_change(e: Env):
    w = e.worker()
    first = w.render_outputs(e.song())
    calls = []
    real = R.fxm.run_chain

    def spy(specs, x, ctx_for):
        calls.append(list(specs))
        return real(specs, x, ctx_for)
    R.fxm.run_chain = spy
    try:
        s = e.song()
        s.set_track("hat", volume_db=-7.0)
        res = w.render_outputs(s)
    finally:
        R.fxm.run_chain = real
    changed = sorted(o["name"] for o in res["outputs"] if o["changed"])
    assert changed == ["drums", "verb"], f"a hat change rewrites its group and the return the group feeds, got {changed}"
    assert sorted(map(tuple, calls)) == sorted([tuple(e.song().track("drums").fx), tuple(e.song().track("verb").fx)]), \
        f"only the drums and verb chains run again, ran {calls}"
    old = {o["name"]: o["file"] for o in first["outputs"]}
    for o in res["outputs"]:
        assert (o["file"] != old[o["name"]]) == o["changed"]
    assert np.array_equal(summed(res), reference(s).audio), "after the change the sum must match a fresh render"
    again = w.render_outputs(s)
    assert not any(o["changed"] for o in again["outputs"]), "nothing changed: no file is written"


def test_fixed_fader_same_numbers(e: Env):
    rng = np.random.default_rng(5)
    x = (rng.standard_normal((2, 50_000)) * 0.3).astype(np.float32)
    s = e.song()
    r = R.Renderer(s, disk_cache=False)
    win = (0, x.shape[1])
    for vol, pan in ((-4.0, 0.3), (0.0, 0.0), (-17.3, -1.0), (6.0, 1.0)):
        s.set_track("hat", volume_db=vol, pan=pan)
        r.mem = {"x": None}
        r._chain_out = lambda name, w_: x
        y = r._final("hat", win)
        v = np.full(x.shape[1], vol, np.float32)
        p = np.full(x.shape[1], pan, np.float32)
        g = fxm.db2a(v).astype(np.float32)
        old = (x * np.stack([g * np.minimum(1, 1 - p), g * np.minimum(1, 1 + p)])).astype(np.float32)
        assert np.array_equal(y, old), f"fixed fader {vol} dB pan {pan} differs from the curve formula"


def test_memory_limit(e: Env):
    c = W.MemCache(3000)
    a, b = c.view("render"), c.view("edit")
    a["1"] = np.zeros(250, np.float32)          # 1000 bytes
    b["1"] = np.zeros(250, np.float32)
    a["2"] = np.zeros(250, np.float32)
    _ = a["1"]                                   # touch: "1" is now the newest render entry
    a["3"] = np.zeros(250, np.float32)           # over the limit: the least recently used (edit 1) goes
    assert "1" not in b and "1" in a and "2" in a and "3" in a and c.used == 3000 and c.dropped == 1
    a["big"] = np.zeros(10_000, np.float32)      # bigger than the limit: everything else goes, it stays
    assert list(a) == ["big"] and len(b) == 0
    w = e.worker(mem_limit=3 * 2 ** 20)          # a few track outputs only
    s = e.song()
    res = w.render_outputs(s)
    assert w.cache.dropped > 0 and w.cache.used <= 3 * 2 ** 20 + max(_sz(v) for v, _ in w.cache._d.values())
    s.set_track("kick", volume_db=-3.0)
    res = w.render_outputs(s)
    assert np.array_equal(summed(res), reference(s).audio), "renders stay right when the cache drops entries"


def _sz(v):
    return W._nbytes(v)


def test_job_order(e: Env):
    q = W.JobQueue()
    q.put({"id": 1, "op": "final"})
    q.put({"id": 2, "op": "audition", "sample": "hit"})
    q.put({"id": 3, "op": "option", "offer": "b", "option": 1})
    q.put({"id": 4, "op": "option", "offer": "b", "option": 2, "playing": True})
    q.put({"id": 5, "op": "render", "version": 1})
    _, old = q.put({"id": 6, "op": "render", "version": 2})
    assert old.id == 5, "a new render replaces the queued one"
    _, old = q.put({"id": 7, "op": "solo", "track": "hat"})
    assert old is None
    order = [q.get(timeout=0).id for _ in range(6)]
    assert order == [6, 7, 4, 3, 2, 1], order
    assert q.get(timeout=0) is None


def test_pipe_protocol(e: Env):
    """open, render v1, then render v2 while v1 runs: v1 finishes, its result is dropped, v2 lands."""
    w = e.worker()
    started, release = threading.Event(), threading.Event()
    real = w.render_outputs
    n = {"calls": 0}

    def gated(song):
        n["calls"] += 1
        if n["calls"] == 1:
            started.set()
            assert release.wait(20), "test gate timed out"
        return real(song)
    w.render_outputs = gated
    v2 = e.song()
    v2.set_track("pad", volume_db=-9.0)

    def lines():
        yield json.dumps({"id": 1, "op": "open", "song": str(e.path)})
        yield json.dumps({"id": 2, "op": "render", "version": 1})
        assert started.wait(20), "v1 never started"
        yield json.dumps({"id": 3, "op": "render", "version": 2, "text": v2.dumps()})
        yield json.dumps({"id": 4, "op": "status"})
        release.set()
        yield "not json"
        yield json.dumps({"id": 5, "op": "solo", "track": "nope"})
    out = io.StringIO()
    W.serve(lines(), out, worker=w, warm=False)
    msgs = [json.loads(l) for l in out.getvalue().splitlines()]
    by = {}
    for m in msgs:
        by.setdefault(m["id"], []).append(m)
    assert by[1][0]["event"] == "done" and by[1][0]["song"] == "w"
    assert [m["event"] for m in by[2]] == ["dropped"], by[2]
    assert by[3][0]["event"] == "done" and by[3][0]["version"] == 2
    assert np.array_equal(summed(by[3][0]), reference(v2).audio)
    assert by[4][0]["event"] == "status" and "mem_used_mb" in by[4][0]
    assert by[None][0]["event"] == "error" and "bad request" in by[None][0]["error"]
    assert by[5][0]["event"] == "error" and "no track 'nope'" in by[5][0]["error"]


def test_solo_and_option(e: Env):
    w = e.worker()
    s = e.song()
    solo = w.solo(s, "hat")
    ref = reference(s)
    assert np.array_equal(W.read_wav_f32(Path(solo["outputs"][0]["file"])), ref.stems["hat"]), "solo = the track's own output"
    opt = e.song()
    opt.set_track("lead", volume_db=-1.0)
    out = io.StringIO()

    def lines():
        yield json.dumps({"id": 1, "op": "option", "offer": "lead", "option": 2, "playing": True, "text": opt.dumps()})
        yield json.dumps({"id": 2, "op": "option", "offer": "lead", "option": 3})
    W.serve(lines(), out, worker=w, warm=False)
    msgs = {m["id"]: m for m in map(json.loads, out.getvalue().splitlines())}
    assert msgs[1]["event"] == "done" and msgs[1]["option"] == 2
    assert np.array_equal(summed(msgs[1]), reference(opt).audio)
    assert msgs[2]["event"] == "error" and "song text" in msgs[2]["error"]


def test_prune(e: Env):
    w = e.worker()
    s = e.song()
    a = w.render_outputs(s)
    w.keep(("render",), a)
    s.set_track("lead", volume_db=-8.0)
    b = w.render_outputs(s)
    w.keep(("render",), b)
    s.set_track("lead", volume_db=-9.0)
    c = w.render_outputs(s)
    w.keep(("render",), c)
    have = {str(p) for p in e.out.glob("*.wav")}
    want = {o["file"] for o in b["outputs"]} | {o["file"] for o in c["outputs"]}
    assert have == want, "files of the latest and the one-before result stay; older ones go"


def test_plugin_pool(e: Env):
    import pedalboard
    import plugins

    class Fake:
        def __init__(self):
            self.raw_state, self.resets = b"fresh", 0

        def reset(self):
            self.resets += 1
    loads = []
    real_load, real_pool = pedalboard.load_plugin, plugins.POOL
    pedalboard.load_plugin = lambda path, **kw: loads.append(path) or Fake()
    try:
        plugins.POOL = W.PluginPool()
        p1 = plugins.load_plugin(Path("C:/x/Surge XT.vst3"))
        p1.raw_state = b"patch A"
        p2 = plugins.load_plugin("C:/x/Surge XT.vst3")
        assert p2 is p1 and len(loads) == 1, "the second load (same file, other spelling) reuses the plugin"
        assert p2.raw_state == b"fresh" and p2.resets == 1, "a reused plugin starts from its loaded state"
        plugins.load_plugin("C:/x/sfizz.vst3", plugin_name="sfizz")
        assert len(loads) == 2 and plugins.POOL.loads == 2 and plugins.POOL.reuses == 1
        plugins.POOL = None
        plugins.load_plugin("C:/x/Surge XT.vst3")
        assert len(loads) == 3, "without a pool every load is a new plugin"
    finally:
        pedalboard.load_plugin, plugins.POOL = real_load, real_pool


def test_wav_file(e: Env):
    rng = np.random.default_rng(2)
    y = (rng.standard_normal((2, 12_345)) * 0.5).astype(np.float32)
    f = e.dir / "x.wav"
    W.write_wav_f32(f, y)
    back, sr = sf.read(str(f), dtype="float32", always_2d=True)
    assert sr == SR and np.array_equal(back.T, y), "a standard reader gets the same samples"
    assert np.array_equal(W.read_wav_f32(f), y), "the memory-mapped read gets the same samples"
    assert f.stat().st_size == 58 + y.size * 4


def test_render_names_each_samples_audio(e: Env):
    """The render reply says where each sample's edited audio is cached, for the editor's waveforms."""
    w = e.worker()
    res = w.render_outputs(e.song())
    smp = res["samples"]
    assert sorted(smp) == ["hit", "tone"], smp
    hit = smp["hit"]
    assert hit["edits"] == 1 and hit["source"].endswith("hit.wav"), hit
    f = Path(hit["file"])
    assert f.exists() and f.parent == ed._cache_dir() and f.name.startswith("hit_") and f.suffix == ".npz", hit
    d = np.load(f)
    assert d["x"].shape == (2, 24000) and d["x"].dtype == np.float32, "trim 0 1b at 120 bpm is 0.5 s"
    assert np.array_equal(d["x"], ed.Editor(e.song()).get("hit").x), "the file holds the sample the renderer plays"
    # a sample whose file is gone has none until it is built again
    for g in ed._cache_dir().glob("tone_*.npz"):
        g.unlink()
    again = w.sample_files(R.Renderer(e.song(), disk_cache=False), e.song())
    assert again["tone"]["file"] is None and again["tone"]["source"].endswith("tone.wav"), again["tone"]


def test_plugin_song_refused(e: Env):
    """A song that uses a hosted plugin is refused with one message, before anything renders."""
    plug = '[plugins.lead-1]\nname = "Vital"\nid = "clap:audio.vital.synth"\nformat = "clap"\n\n'
    text = e.text.replace("[[tracks]]", plug + "[[tracks]]", 1).replace('name = "lead"\n', 'name = "lead"\ninstrument = "lead-1"\n', 1)
    text += '\n[[clips]]\ntrack = "lead"\nbars = [1, 2]\nsample = ""\nnotes = "1 . 5 ."\n'
    want = ('track lead uses plugin "Vital" (clap); the Python renderer can\'t host plugins: '
            "render with --engine rust (daw-rs-rust) or the editor")
    w = e.worker()
    song = e.song(text)
    for call in (lambda: w.render_outputs(song), lambda: w.solo(song, "kick")):
        try:
            call()
        except W.WorkerError as ex:
            assert str(ex) == want, str(ex)
        else:
            raise AssertionError("a plugin song rendered")
    assert not e.out.exists() or not list(e.out.glob("*.wav")), "nothing was rendered"
    out = io.StringIO()
    W.serve(iter([json.dumps({"id": 1, "op": "render", "text": text})]), out, worker=w, warm=False)
    msg = json.loads(out.getvalue().splitlines()[-1])
    assert msg["event"] == "error" and msg["error"] == want, msg


TESTS = [test_render_names_each_samples_audio, test_outputs_sum_to_render, test_one_track_change, test_fixed_fader_same_numbers, test_memory_limit,
         test_job_order, test_pipe_protocol, test_solo_and_option, test_prune, test_plugin_pool, test_wav_file,
         test_plugin_song_refused]

if __name__ == "__main__":
    import time
    import traceback
    pick = sys.argv[1:]
    bad = 0
    for t in TESTS:
        if pick and not any(p in t.__name__ for p in pick):
            continue
        env = Env()
        t0 = time.time()
        try:
            t(env)
            print(f"PASS {t.__name__} ({time.time() - t0:.1f} s)")
        except Exception as ex:  # report every test, then fail
            bad += 1
            print(f"FAIL {t.__name__}: {ex!r}")
            traceback.print_exc()
        finally:
            env.close()
    sys.exit(1 if bad else 0)
