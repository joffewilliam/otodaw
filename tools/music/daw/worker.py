"""The render worker (docs/editor.md, part 9): one long-running Python process the editor starts and
talks to over its stdin and stdout pipes, one JSON message per line.

    python tools/music/daw/worker.py [--mem-gb 4] [--out <dir>]

It renders the whole song and writes one audio file per top-level output (each group that feeds
the master, each return, each track outside a group) for the player to read and sum. Files are
32-bit float stereo WAV at 48 kHz, named <output>_<key>.wav, where the key is a hash of everything
the output depends on. A file whose key didn't change is not written again, and a render computes
only the outputs whose key changed: the changed tracks, the groups and returns they feed, and from
the cached outputs of every other track.

Files are post-fader, as Renderer.render's stems, so the sum of the files of the outputs that are
not muted is the song's mix before the master stage. A muted top-level output is written as if it
were not muted and reported with mute = true, so the player can unmute it without a render.

Requests (each may carry an "id"; every reply to it echoes the id):
    {"op": "open", "song": "<path or name>"}    open a song (a name finds <name>.song.toml in the song folders)
    {"op": "render", "version": 7}              the song file as it is now; "text": song TOML instead
    {"op": "option", "offer": "bass", "option": 2, "playing": true, "text": "<song TOML>"}
    {"op": "solo", "track": "hat"}              one track's own output (for solo inside a group)
    {"op": "audition", "sample": "bass.3"}      runs the audition command
    {"op": "final"}                             runs "render all" and "measure all"
    {"op": "status"}                            answered at once: queue, memory, plugins
    {"op": "quit"}
Replies:
    {"id": .., "event": "done", "op": "render", "version": 7, "outputs": [...], "seconds": 1.2, ...}
    {"id": .., "event": "dropped", "reason": "..."}     a newer job of the same kind replaced it
    {"id": .., "event": "error", "error": "..."}
    {"id": .., "event": "status", ...}
Each entry of "outputs": name, kind, file, changed (written by this job), volume_db, pan, mute,
automated (volume or pan automation is baked into the file). A render reply also carries sr, frames,
and the master stage's target: target_lufs (the genre's loudness) and ceiling_dbtp (true peak).
A render reply also carries "samples": per song sample, file (the cached edited audio, an .npz), source
(the file it came from) and edits (how many), for the editor's waveforms.

Jobs run one at a time in this order: render and solo (what you hear), the option you're playing,
other options, audition, final. A new job replaces a queued job of the same kind (render; solo of
the same track; the same option). When a job finishes and a newer one of the same kind is queued,
its result is dropped and the newer one runs next. Plugins stay loaded between jobs. Track
outputs are kept in memory up to a limit (4 GB by default); past it the least recently used are
dropped and come back from the disk cache (TOOLS/cache/daw_tracks, daw_edits) or are recomputed.
"""
from __future__ import annotations

import argparse
import heapq
import itertools
import json
import os
import sys
import threading
import time
import traceback
from collections import OrderedDict
from collections.abc import MutableMapping
from pathlib import Path

if __package__ in (None, ""):                       # run as a script: daw/ is a package, not a path
    _here = Path(__file__).resolve().parent
    sys.path[:] = [p for p in sys.path if Path(p or ".").resolve() != _here]
    sys.path.insert(0, str(_here.parent))
    __package__ = "daw"

import numpy as np

from . import edit as ed
from .render import Renderer
from .song import Song, SongError

SR = 48000
GB = 1024 ** 3
PRIORITY = {"render": 0, "solo": 0, "option_playing": 1, "option": 2, "audition": 3, "final": 4}


class WorkerError(ValueError):
    pass


# ---------------------------------------------------------------- memory
def _nbytes(v) -> int:
    if isinstance(v, np.ndarray):
        return v.nbytes
    x = getattr(v, "x", None)                    # edit.Sample
    return x.nbytes if isinstance(x, np.ndarray) else 0


class MemCache:
    """One memory budget for the renderer's track outputs and the editor's samples. Past the
    limit the least recently used entries are dropped; the newest entry always stays."""

    def __init__(self, limit_bytes: int):
        self.limit = int(limit_bytes)
        self.used = 0
        self.dropped = 0
        self._d: OrderedDict = OrderedDict()

    def view(self, ns: str) -> "_View":
        return _View(self, ns)

    def _get(self, k):
        v = self._d[k]
        self._d.move_to_end(k)
        return v[0]

    def _put(self, k, v):
        if k in self._d:
            self.used -= self._d[k][1]
        size = _nbytes(v)
        self._d[k] = (v, size)
        self._d.move_to_end(k)
        self.used += size
        while self.used > self.limit and len(self._d) > 1:
            _, (_, s) = self._d.popitem(last=False)
            self.used -= s
            self.dropped += 1

    def _del(self, k):
        self.used -= self._d.pop(k)[1]

    def __len__(self):
        return len(self._d)


class _View(MutableMapping):
    """A dict for Renderer.mem or Editor.mem, backed by a shared MemCache."""

    def __init__(self, store: MemCache, ns: str):
        self.store, self.ns = store, ns

    def __getitem__(self, k):
        return self.store._get((self.ns, k))

    def __setitem__(self, k, v):
        self.store._put((self.ns, k), v)

    def __delitem__(self, k):
        self.store._del((self.ns, k))

    def __contains__(self, k):
        return (self.ns, k) in self.store._d

    def __iter__(self):
        return (k for ns, k in list(self.store._d) if ns == self.ns)

    def __len__(self):
        return sum(1 for ns, _ in self.store._d if ns == self.ns)


# ---------------------------------------------------------------- plugins
class PluginPool:
    """Keeps each loaded plugin (one per file and load options). A reused plugin gets the state
    it had right after loading and a reset, so it starts like a fresh load."""

    def __init__(self):
        self.plugins: dict = {}
        self.loads = 0
        self.reuses = 0

    def load(self, path: str, **kw):
        import pedalboard
        k = (os.path.normcase(os.path.normpath(path)), tuple(sorted(kw.items())))
        if k not in self.plugins:
            p = pedalboard.load_plugin(path, **kw)
            self.plugins[k] = (p, p.raw_state)
            self.loads += 1
            return p
        p, state = self.plugins[k]
        p.raw_state = state
        p.reset()
        self.reuses += 1
        return p


# ---------------------------------------------------------------- output files
def write_wav_f32(path: Path, y: np.ndarray, sr=SR):
    """(2, n) float32 -> a 32-bit float WAV (format 3, with a fact chunk), written through a temp
    file and renamed, so the player never opens a half-written file. Data starts at byte 58."""
    n = y.shape[1]
    data = 8 * n
    hdr = b"".join([b"RIFF", (4 + 26 + 12 + 8 + data).to_bytes(4, "little"), b"WAVE",
                    b"fmt ", (18).to_bytes(4, "little"), (3).to_bytes(2, "little"), (2).to_bytes(2, "little"),
                    sr.to_bytes(4, "little"), (sr * 8).to_bytes(4, "little"), (8).to_bytes(2, "little"),
                    (32).to_bytes(2, "little"), (0).to_bytes(2, "little"),
                    b"fact", (4).to_bytes(4, "little"), n.to_bytes(4, "little"),
                    b"data", data.to_bytes(4, "little")])
    tmp = path.with_name(path.name + ".tmp")
    with open(tmp, "wb") as f:
        f.write(hdr)
        np.ascontiguousarray(y.T, dtype="<f4").tofile(f)
    os.replace(tmp, path)


def read_wav_f32(path: Path) -> np.ndarray:
    """The audio of a file written by write_wav_f32, as (2, n), memory-mapped."""
    m = np.memmap(path, dtype="<f4", mode="r", offset=58)
    return m.reshape(-1, 2).T


# ---------------------------------------------------------------- the worker
def master_target(song: Song) -> dict:
    """What the master stage aims for (render.master_stage): the genre's loudness and the true-peak
    ceiling. The player's live master uses them."""
    import engine
    from .render import genre_target_lufs
    try:
        target = genre_target_lufs(song.info.genre)
    except (OSError, KeyError, ValueError):
        target = engine.MASTER_DEFAULTS["target_lufs"]
    return {"target_lufs": target, "ceiling_dbtp": engine.MASTER_DEFAULTS["ceiling_dbtp"]}


def song_path_of(name_or_path: str) -> Path:
    """A song path, or a name looked up in the song folders from the settings (commands.song_path)."""
    p = Path(name_or_path)
    if p.suffix == ".toml" or p.exists():
        return p
    from .commands import song_path
    return song_path(name_or_path)


class Worker:
    """Renders songs to top-level output files with shared caches. Use it directly (tests, scripts)
    or through serve() over pipes."""

    def __init__(self, mem_limit=4 * GB, out_dir=None, disk_cache=True, keep_plugins=True):
        self.cache = MemCache(mem_limit)
        self.mem, self.emem = self.cache.view("render"), self.cache.view("edit")
        self.out_root = Path(out_dir) if out_dir else None
        self.disk_cache = disk_cache
        self.path: Path | None = None
        self.name = ""
        self.live: dict = {}               # job slot -> [files of the latest result, files of the one before]
        self.pool = None
        if keep_plugins:
            import plugins
            if plugins.POOL is None:
                plugins.POOL = PluginPool()
            self.pool = plugins.POOL

    # ------------------------------------------------ song
    def open(self, song) -> dict:
        p = song_path_of(str(song)).resolve()
        if not p.exists():
            raise WorkerError(f"no song file {p}")
        self.path = p
        self.name = p.name[:-len(".song.toml")] if p.name.endswith(".song.toml") else p.stem
        self.live = {}
        return {"song": self.name, "path": str(p), "outputs_dir": str(self.out_dir)}

    @property
    def out_dir(self) -> Path:
        if self.out_root is not None:
            d = self.out_root
        else:
            from .commands import CACHE, REPORTS
            from .layout import of
            d = of(self.path, reports=REPORTS, cache=CACHE).outputs
        d.mkdir(parents=True, exist_ok=True)
        return d

    def need(self) -> Path:
        if self.path is None:
            raise WorkerError("no song open; send {\"op\": \"open\", \"song\": \"<name>\"} first")
        return self.path

    def load(self, text=None) -> Song:
        p = self.need()
        try:
            return Song.loads(text, p) if text is not None else Song.load(p)
        except SongError as e:
            raise WorkerError(str(e)) from None

    def renderer(self, song: Song) -> Renderer:
        """A renderer for the render, solo and warm jobs. A song that uses a plugin is refused here."""
        try:
            r = Renderer(song, disk_cache=self.disk_cache)
            r.check_plugins(song)            # every caller makes audio; plugins run in the Rust engine only
        except SongError as e:               # clips but no bpm yet, or a plugin in the song
            raise WorkerError(str(e)) from None
        r.mem, r.editor.mem = self.mem, self.emem
        return r

    # ------------------------------------------------ renders
    def render_outputs(self, song: Song) -> dict:
        """Write the file of every top-level output whose key changed. -> result dict."""
        t0 = time.time()
        r = self.renderer(song)
        first, last = 1, song.info.bars
        a0, aout, a1 = r._window(first, last)
        win = (a0, a1 - a0)
        cut = aout - a0
        d = self.out_dir
        outs = []
        with r.keys_pass():
            for t in song.tracks:
                if not (t.kind == "return" or not t.group):
                    continue
                outs.append(self._output(r, t, win, cut, d, play_muted=True))
            samples = self.sample_files(r, song)
        return {"outputs": outs, "sr": r.sr, "frames": win[1] - cut, **master_target(song),
                "samples": samples, "seconds": round(time.time() - t0, 3)}

    def sample_files(self, r: Renderer, song: Song) -> dict:
        """Where the audio of each song sample is, for the editor's waveforms: the edited sample the
        renderer cached ("file", an .npz with x (2, n) and the chop slices, absent until built) and
        the source file ("source", None for a resample), with the number of edits. A sample whose
        file is gone or unreadable is left out."""
        out = {}
        for name, sd in song.samples.items():
            try:
                f = ed._cache_dir() / f"{name}_{r.editor.chain_key(name)}.npz"
                src = None
                if sd.from_ != "resample":
                    src = str(ed.resolve_source(sd.from_, song.path))
                out[name] = {"file": str(f) if f.exists() else None, "source": src, "edits": len(sd.edits)}
            except (ed.EditError, OSError, SongError):
                continue
        return out

    def solo(self, song: Song, track: str) -> dict:
        t0 = time.time()
        r = self.renderer(song)
        try:
            t = song.track(track)
        except SongError as e:
            raise WorkerError(str(e)) from None
        a0, aout, a1 = r._window(1, song.info.bars)
        win = (a0, a1 - a0)
        with r.keys_pass():
            o = self._output(r, t, win, aout - a0, self.out_dir, play_muted=True)
        return {"outputs": [o], "sr": r.sr, "frames": win[1] - (aout - a0), "seconds": round(time.time() - t0, 3)}

    def _output(self, r: Renderer, t, win, cut, d: Path, play_muted: bool) -> dict:
        key = r._final_key(t.name, win, play_muted)
        f = d / f"{t.name}_{key}.wav"
        changed = not f.exists()
        if changed:
            y = r._final(t.name, win, play_muted)
            write_wav_f32(f, y[:, cut:], r.sr)
        auto = any(a.fx is None for a in r.song.automation_for(t.name))
        return {"name": t.name, "kind": t.kind, "file": str(f), "changed": changed, "volume_db": t.volume_db,
                "pan": t.pan, "mute": t.mute, "automated": auto}

    def warm(self, song: Song, stop=lambda: False) -> int:
        """Fill the memory cache with the output of every track inside a group, so the first change
        to one of them doesn't wait on the disk. Stops when stop() is true or memory is 90 % full.
        -> number of tracks warmed."""
        r = self.renderer(song)
        a0, aout, a1 = r._window(1, song.info.bars)
        win = (a0, a1 - a0)
        n = 0
        with r.keys_pass():
            for t in song.tracks:
                if stop() or self.cache.used > 0.9 * self.cache.limit:
                    break
                if t.group and t.kind != "return":
                    if "final:" + r._final_key(t.name, win) not in self.mem:
                        r._final(t.name, win)
                        n += 1
        return n

    def command(self, toks: list[str]) -> list[str]:
        """Run a command through the command layer (audition, render, measure) with this worker's
        caches."""
        from .commands import CommandError, Session
        s = Session(self.need())
        s.disk_cache = self.disk_cache
        s._mem, s._emem = self.mem, self.emem
        try:
            return s.run(toks)
        except CommandError as e:
            raise WorkerError(str(e)) from None

    # ------------------------------------------------ cleanup
    def keep(self, slot, result: dict):
        """Remember the files of a result (and of the one before, which the player may still be
        playing until the next bar), then delete output files no live result uses."""
        files = {o["file"] for o in result.get("outputs", [])}
        prev = self.live.get(slot, [set()])[0]
        self.live[slot] = [files, prev]
        self.prune()

    def prune(self):
        keep = set()
        for cur, prev in self.live.values():
            keep |= cur | prev
        for f in self.out_dir.glob("*.wav"):
            if str(f) not in keep:
                try:
                    f.unlink()
                except OSError:
                    pass                    # the player still has it open; next time

    def status(self) -> dict:
        p = self.pool
        return {"song": self.name, "mem_used_mb": round(self.cache.used / 2 ** 20), "mem_limit_mb": round(self.cache.limit / 2 ** 20),
                "mem_entries": len(self.cache), "mem_dropped": self.cache.dropped,
                "plugins_loaded": len(p.plugins) if p else 0, "plugin_loads": p.loads if p else 0,
                "plugin_reuses": p.reuses if p else 0}


# ---------------------------------------------------------------- jobs
class Job:
    def __init__(self, msg: dict, seq: int):
        self.msg, self.seq = msg, seq
        self.id = msg.get("id")
        op = msg.get("op")
        self.op = op
        if op == "render":
            self.slot, self.kind = ("render",), "render"
        elif op == "solo":
            self.slot, self.kind = ("solo", msg.get("track")), "solo"
        elif op == "option":
            self.slot = ("option", msg.get("offer"), msg.get("option"))
            self.kind = "option_playing" if msg.get("playing") else "option"
        elif op == "audition":
            self.slot, self.kind = ("audition", seq), "audition"
        elif op == "final":
            self.slot, self.kind = ("final",), "final"
        else:
            raise WorkerError(f"unknown op '{op}'")
        self.prio = PRIORITY[self.kind]


class JobQueue:
    """Jobs by priority, then arrival. A job replaces a queued job with the same slot."""

    def __init__(self):
        self._heap: list = []
        self._by_slot: dict = {}
        self._cv = threading.Condition()
        self._seq = itertools.count()
        self.closed = False

    def put(self, msg) -> tuple[Job, Job | None]:
        with self._cv:
            job = Job(msg, next(self._seq))
            old = self._by_slot.get(job.slot)
            self._by_slot[job.slot] = job
            heapq.heappush(self._heap, (job.prio, job.seq, job))
            self._cv.notify()
            return job, old

    def get(self, timeout=None) -> Job | None:
        with self._cv:
            end = None if timeout is None else time.time() + timeout
            while True:
                while self._heap:
                    _, _, job = heapq.heappop(self._heap)
                    if self._by_slot.get(job.slot) is job:
                        del self._by_slot[job.slot]
                        return job
                if self.closed:
                    return None
                left = None if end is None else end - time.time()
                if left is not None and left <= 0:
                    return None
                self._cv.wait(left)

    def newer(self, job: Job) -> Job | None:
        with self._cv:
            return self._by_slot.get(job.slot)

    def empty(self) -> bool:
        with self._cv:
            return not self._by_slot

    def pending(self) -> list:
        with self._cv:
            return [j.kind for _, _, j in sorted(self._heap) if self._by_slot.get(j.slot) is j]

    def close(self, drop=True):
        """Stop taking jobs. drop: queued jobs are dropped (the running one finishes); else they run first."""
        with self._cv:
            self.closed = True
            if drop:
                self._heap.clear()
                self._by_slot.clear()
            self._cv.notify_all()


def run_job(w: Worker, job: Job) -> dict:
    m = job.msg
    if job.op == "render":
        res = w.render_outputs(w.load(m.get("text")))
        res["version"] = m.get("version")
    elif job.op == "option":
        if m.get("text") is None:
            raise WorkerError("option needs the song text with the option applied")
        res = w.render_outputs(w.load(m["text"]))
        res.update(offer=m.get("offer"), option=m.get("option"))
    elif job.op == "solo":
        if not m.get("track"):
            raise WorkerError("solo needs a track")
        res = w.solo(w.load(m.get("text")), m["track"])
        res["version"] = m.get("version")
    elif job.op == "audition":
        if not m.get("sample"):
            raise WorkerError("audition needs a sample")
        res = {"lines": w.command(["audition", str(m["sample"])])}
    else:   # final
        t0 = time.time()
        lines = w.command(["render", "all"]) + w.command(["measure", "all"])
        res = {"lines": lines, "seconds": round(time.time() - t0, 3)}
    return res


def serve(inp=None, out=None, mem_limit=4 * GB, out_dir=None, disk_cache=True, keep_plugins=True, warm=True, worker=None):
    """Read requests from inp, one JSON object per line, until quit or end of input; write replies
    to out. Jobs run on a second thread; status and open answer at once. quit drops queued jobs;
    end of input lets them finish. worker: a Worker to use instead of a new one (tests)."""
    inp = inp or sys.stdin
    out = out or sys.stdout
    w = worker or Worker(mem_limit, out_dir, disk_cache, keep_plugins)
    q = JobQueue()
    lock = threading.Lock()

    def send(obj):
        with lock:
            out.write(json.dumps(obj) + "\n")
            out.flush()

    state = {"warm_song": None}

    def loop():
        while True:
            job = q.get(timeout=0.2 if state["warm_song"] is not None else None)
            if job is None:
                if q.closed:
                    return
                song, state["warm_song"] = state["warm_song"], None
                try:
                    w.warm(song, stop=lambda: not q.empty() or q.closed)
                except Exception:                   # warming is only a speed-up
                    traceback.print_exc(file=sys.stderr)
                continue
            try:
                res = run_job(w, job)
            except (WorkerError, SongError) as e:
                send({"id": job.id, "event": "error", "op": job.op, "error": str(e)})
                continue
            except Exception as e:
                traceback.print_exc(file=sys.stderr)
                send({"id": job.id, "event": "error", "op": job.op, "error": f"{type(e).__name__}: {e}"})
                continue
            newer = q.newer(job)
            if newer is not None:
                send({"id": job.id, "event": "dropped", "op": job.op,
                      "reason": f"newer request {newer.id} of the same kind is queued"})
                continue
            if "outputs" in res:
                w.keep(job.slot, res)
                if job.op == "render" and warm:
                    state["warm_song"] = w.load(job.msg.get("text"))
            send({"id": job.id, "event": "done", "op": job.op, **res})

    th = threading.Thread(target=loop, name="render-jobs", daemon=True)
    th.start()
    drop = False
    for line in inp:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
            if not isinstance(msg, dict):
                raise ValueError("a request is a JSON object")
        except ValueError as e:
            send({"id": None, "event": "error", "error": f"bad request: {e}"})
            continue
        op, mid = msg.get("op"), msg.get("id")
        try:
            if op == "quit":
                drop = True
                break
            if op == "status":
                send({"id": mid, "event": "status", "queue": q.pending(), **w.status()})
            elif op == "open":
                if not q.empty():
                    raise WorkerError("open a song when no jobs are queued")
                send({"id": mid, "event": "done", "op": "open", **w.open(msg.get("song", ""))})
            else:
                w.need()
                job, old = q.put(msg)
                if old is not None:
                    send({"id": old.id, "event": "dropped", "op": old.op,
                          "reason": f"replaced by request {job.id}"})
        except (WorkerError, SongError) as e:
            send({"id": mid, "event": "error", "op": op, "error": str(e)})
    q.close(drop)
    th.join()
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description="The editor's render worker: JSON requests on stdin, replies on stdout.")
    ap.add_argument("--mem-gb", type=float, default=4.0, help="memory for cached track outputs (default 4)")
    ap.add_argument("--out", help="folder for output files (default reports/daw/<song>/outputs)")
    ap.add_argument("--song", help="open this song at start")
    a = ap.parse_args(argv)
    if a.song:
        pre = json.dumps({"id": 0, "op": "open", "song": a.song}) + "\n"
        import io
        inp = itertools.chain(io.StringIO(pre), sys.stdin)
    else:
        inp = sys.stdin
    proto = sys.stdout
    proto.reconfigure(encoding="utf-8", newline="\n")
    sys.stdout = sys.stderr                  # anything else printed must not land in the pipe
    return serve(inp, proto, mem_limit=int(a.mem_gb * GB), out_dir=a.out)


if __name__ == "__main__":
    sys.exit(main())
