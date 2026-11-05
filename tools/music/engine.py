"""Render a compose.Song to mastered, loudness-matched, seamlessly looping audio.

Chain: per-track instrument render (Surge XT / sfizz / sampler) -> track fx + filter automation ->
level/pan -> sidechain ducks -> sends to reverb buses (synthetic-IR convolution) -> mix bus
(HPF, EQ, glue compression) -> master (EQ, true-peak limiter) -> loudness to -16 LUFS integrated,
true peak <= -1 dBTP -> WAV 48 kHz 24-bit + OGG Vorbis (q 0.6).

Looping: notes in the loop region are played `song.passes` times; the kept loop is pass 2, so
reverb and delay tails from the end of pass 1 are already inside the loop start.
"""
from __future__ import annotations

import hashlib
import os
import json
import time
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
import pedalboard as pb
import soundfile as sf
from scipy.ndimage import minimum_filter1d, uniform_filter1d
from scipy.signal import resample_poly

import analysis
import fx as fxm
import plugins
from compose import Note, Song, Track
from paths import CACHE, HERE, SR, TOOLS

CATALOGUE = HERE / "instruments.json"
STEM_VERSION = 2   # bump when plugin loading changes, so cached stems are rendered again
MASTER_DEFAULTS = {
    "target_lufs": -16.0, "ceiling_dbtp": -1.0, "hpf_hz": 28.0,
    "low_shelf_db": 0.0, "low_shelf_hz": 120.0, "high_shelf_db": 0.0, "high_shelf_hz": 9000.0,
    "glue_threshold_db": -18.0, "glue_ratio": 2.0, "glue_attack_ms": 15.0, "glue_release_ms": 200.0,
    "ogg_quality": 0.6, "tail_s": 4.0,
}


def load_catalogue():
    return json.loads(CATALOGUE.read_text(encoding="utf-8"))["instruments"]


# ---------------------------------------------------------------- note expansion
LOOP_WRAP_MS = 50.0   # a note this close before the loop start still belongs to the loop


def timeline_notes(song: Song, notes):
    """Intro notes once, loop notes song.passes times.

    A note that sits up to LOOP_WRAP_MS before the loop start (humanize moved a first-downbeat note
    early) belongs to the loop. It still plays once where it is, so the first pass has its downbeat
    hit. It also gets a copy one loop later, so it plays at the end of every pass, just before the
    seam. The loop file keeps the hit and the seam stays clean (its tail is already inside the next
    pass). Songs without an intro have no notes before the loop start, so nothing changes there."""
    ib, lb = song.intro_beats, song.loop_beats
    wrap = song.bpm / 60000.0 * LOOP_WRAP_MS   # ms -> beats
    out = []
    for x in notes:
        if x.start < ib - 1e-9:
            out.append(x)
            if ib > 0 and x.start >= ib - wrap:
                x = Note(x.start + lb, x.dur, x.pitch, x.vel, x.opts)   # wrapped copy: first pass starts at k=0
            else:
                continue
        for k in range(song.passes):
            out.append(Note(x.start + k * lb, x.dur, x.pitch, x.vel, x.opts))
    return out


def total_seconds(song: Song):
    return song.sec(song.intro_beats + song.passes * song.loop_beats) + MASTER_DEFAULTS["tail_s"]


def midi_events(song: Song, notes, cc=(), transpose=0):
    """Notes -> [(midi bytes, seconds)]. transpose: the catalogue's octave fix for patches that
    sound an octave off their written note."""
    ev = []
    for x in notes:
        x = Note(x.start, x.dur, x.pitch + transpose, x.vel)
        t0 = song.sec(x.start)
        t1 = song.sec(x.start + max(x.dur, 0.01))
        ev.append((t0, 1, bytes([0x90, x.pitch & 127, max(1, min(127, int(x.vel)))])))
        ev.append((t1, 0, bytes([0x80, x.pitch & 127, 0])))
    for beat, ctl, val in cc:
        ev.append((song.sec(beat), 0, bytes([0xB0, ctl & 127, int(val) & 127])))
    ev.sort(key=lambda e: (e[0], e[1]))
    return [(b, t) for t, _, b in ev]


# ---------------------------------------------------------------- per track
def stem_path(spec: dict, events, dur_s: float) -> Path:
    key = hashlib.sha256(json.dumps([STEM_VERSION, spec["engine"], spec["source"], spec.get("params"),
                                     spec.get("fine_tune_cents"), dur_s, SR,
                                     [(b.hex(), round(t, 6)) for b, t in events]]).encode()).hexdigest()[:24]
    return CACHE / "stems" / f"{key}.npy"


def _render_to_cache(spec: dict, events, dur_s: float) -> str:
    plug = plugins.load_instrument(spec)
    plug([], duration=0.5, sample_rate=SR, num_channels=2, buffer_size=plugins.BUFFER, reset=False)  # loads patch
    y = np.asarray(plug(events, duration=dur_s, sample_rate=SR, num_channels=2,
                        buffer_size=plugins.BUFFER, reset=False), dtype=np.float32)
    path = stem_path(spec, events, dur_s)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(f".{os.getpid()}.tmp.npy")
    np.save(tmp, y)
    os.replace(tmp, path)
    return str(path)


def _cached(spec, events, dur_s):
    p = stem_path(spec, events, dur_s)
    return p if p.exists() and not os.environ.get("MUSIC_NO_CACHE") else None


def plugin_render(spec: dict, events, dur_s: float):
    """Render MIDI events [(bytes, seconds)] through one plugin, in this process. Cached by content
    hash, because loading a VST3 in Pedalboard on Windows waits 10-40 s (waits, not CPU)."""
    p = _cached(spec, events, dur_s)
    if p is None:
        with plugin_lock():
            p = _render_to_cache(spec, events, dur_s)
    return np.load(p)


def worker_limit(default=8):
    """Most worker processes one render may start. MUSIC_WORKERS overrides the default of 8, so
    several renders running at once can each use fewer."""
    raw = os.environ.get("MUSIC_WORKERS", "").strip()
    if not raw:
        return default
    try:
        n = int(raw)
    except ValueError:
        raise ValueError(f"MUSIC_WORKERS must be a whole number of 1 or more, got '{raw}'") from None
    if n < 1:
        raise ValueError(f"MUSIC_WORKERS must be a whole number of 1 or more, got '{raw}'")
    return n


def render_plugins_parallel(jobs, workers=None):
    """jobs: {name: (spec, events, dur)} -> {name: audio}. Cache hits load here; misses render in
    worker processes (one plugin load each) and hand back a file path, not the audio.
    workers: at most this many processes; default is worker_limit() (8, or MUSIC_WORKERS)."""
    workers = workers or worker_limit()
    out, todo = {}, {}
    for name, args in jobs.items():
        p = _cached(*args)
        if p is not None:
            out[name] = np.load(p)
        else:
            todo[name] = args
    if todo:
        with plugin_lock():
            with ProcessPoolExecutor(max_workers=min(workers, len(todo))) as ex:
                futs = {name: ex.submit(_render_to_cache, *args) for name, args in todo.items()}
                for name, f in futs.items():
                    out[name] = np.load(f.result())
    return out


class plugin_lock:
    """One plugin render at a time on this PC, across every process and worktree. A render's
    plugin workers peak around 13 GB at MUSIC_WORKERS=3, so two at once can run the PC out of
    RAM. Cache hits don't take the lock. The OS frees it if the holder dies. Re-entrant within one
    process, so a song's own plugin_render() calls and its main render can nest."""

    PATH = TOOLS / "render.lock"
    _depth = 0

    def __enter__(self):
        import msvcrt
        plugin_lock._depth += 1
        if plugin_lock._depth > 1:
            return self
        self.PATH.parent.mkdir(parents=True, exist_ok=True)
        self._f = open(self.PATH, "a+b")
        waited = False
        while True:
            try:
                self._f.seek(0)
                msvcrt.locking(self._f.fileno(), msvcrt.LK_NBLCK, 1)
                return self
            except OSError:
                if not waited:
                    print("waiting for another render to finish its plugin pass", flush=True)
                    waited = True
                time.sleep(2.0)

    def __exit__(self, *exc):
        import msvcrt
        plugin_lock._depth -= 1
        if plugin_lock._depth > 0:
            return
        self._f.seek(0)
        msvcrt.locking(self._f.fileno(), msvcrt.LK_UNLCK, 1)
        self._f.close()


def timeline_cc(song, cc):
    out = []
    for beat, ctl, val in cc:
        if beat < song.intro_beats:
            out.append((beat, ctl, val))
        else:
            out += [(beat + k * song.loop_beats, ctl, val) for k in range(song.passes)]
    return out


def apply_fx(x, chain, song):
    for f in chain:
        if isinstance(f, pb.Plugin):
            x = f(x, SR, reset=True)
        else:
            x = f(x, SR, song)
    return np.asarray(x, dtype=np.float32)


def pan_gain(x, pan, level_db):
    g = 10 ** (level_db / 20)
    th = (pan + 1) * np.pi / 4           # equal-power balance
    return np.stack([x[0] * np.cos(th) * np.sqrt(2) * g, x[1] * np.sin(th) * np.sqrt(2) * g])


# ---------------------------------------------------------------- limiter / mastering
def tp_limit(x, ceiling_db=-1.2, lookahead_ms=1.5, release_ms=60.0):
    """Look-ahead limiter on 4x-oversampled peaks, so true peak stays at the ceiling."""
    c = 10 ** (ceiling_db / 20)
    n = x.shape[1]
    up = np.abs(resample_poly(x, 4, 1, axis=1)).max(axis=0)
    peak = np.maximum(up[: n * 4].reshape(n, 4).max(axis=1), np.abs(x).max(axis=0))
    req = np.minimum(1.0, c / np.maximum(peak, 1e-12))
    blk = 16
    m = np.concatenate([req, np.ones((-n) % blk)]).reshape(-1, blk).min(axis=1)
    a = 1 - np.exp(-blk / (SR * release_ms / 1000))
    g = np.empty_like(m)
    v = 1.0
    for i, r in enumerate(m):
        v = r if r < v else v + (1 - v) * a
        g[i] = v
    g = np.repeat(g, blk)[:n]
    L = max(1, int(SR * lookahead_ms / 1000))
    g = uniform_filter1d(minimum_filter1d(g, 2 * L + 1), 2 * L + 1)
    return (x * g).astype(np.float32), float(20 * np.log10(g.min()))


def master(mix, song, seg):
    """Mix bus + master + loudness. seg = (a, b) samples of the loop used for measuring."""
    cfg = {**MASTER_DEFAULTS, **song.master}
    bus = pb.Pedalboard([
        pb.HighpassFilter(cfg["hpf_hz"]),
        pb.LowShelfFilter(cfg["low_shelf_hz"], cfg["low_shelf_db"], 0.7),
        pb.HighShelfFilter(cfg["high_shelf_hz"], cfg["high_shelf_db"], 0.7),
        pb.Compressor(cfg["glue_threshold_db"], cfg["glue_ratio"], cfg["glue_attack_ms"], cfg["glue_release_ms"]),
    ])
    y = np.asarray(bus(mix, SR), dtype=np.float32)
    a, b = seg
    target = cfg["target_lufs"]
    ceiling = cfg["ceiling_dbtp"] - 0.25
    gain_db = target - analysis.lufs(y[:, a:b], SR)
    log = []
    for it in range(8):
        lim, gr = tp_limit(y * 10 ** (gain_db / 20), ceiling)
        L = analysis.lufs(lim[:, a:b], SR)
        tp = analysis.true_peak_db(lim)
        log.append(dict(iter=it, gain_db=round(gain_db, 2), lufs=round(L, 2), tp=round(tp, 2), max_gr_db=round(gr, 2)))
        if tp > cfg["ceiling_dbtp"]:
            ceiling -= tp - cfg["ceiling_dbtp"] + 0.05
            continue
        if abs(L - target) <= 0.1:
            break
        gain_db += target - L
    return lim, log


# ---------------------------------------------------------------- analysis stems
def write_stems(folder: Path, stems, returns, intro_n, a, loop_n, master_gain_db):
    """MUSIC_STEMS=1: write each track's final stem (after fx, level, pan and ducking, before the mix
    bus and master) and each reverb bus return, as 32-bit float WAV laid out like <song>_full.wav
    (the intro, then loop pass 2; just the loop when there is no intro). The stems are not mastered:
    stems.json holds the master gain, so a stem level plus that gain is roughly its level in the
    finished file (the mix-bus compressor and the limiter are not applied)."""
    import shutil
    if folder.exists():
        shutil.rmtree(folder)
    folder.mkdir(parents=True)
    listing = []
    parts = [("track", k, v) for k, v in stems.items()] + [("bus", k, w * g) for k, (w, g) in returns.items()]
    for kind, name, x in parts:
        y = np.concatenate([x[:, :intro_n], x[:, a:a + loop_n]], axis=1)
        f = f"{kind}_{name}.wav"
        sf.write(str(folder / f), y.T, SR, subtype="FLOAT")
        listing.append({"name": name if kind == "track" else f"{name} reverb", "kind": kind, "file": f})
    (folder / "stems.json").write_text(json.dumps({
        "layout": "intro then loop pass 2, like _full.wav", "intro_samples": intro_n, "loop_samples": loop_n,
        "master_gain_db": master_gain_db, "stems": listing}, indent=2), encoding="utf-8")
    return str(folder)


# ---------------------------------------------------------------- song render
def render(song: Song, out_dir: Path, log=print):
    t0 = time.time()
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    cat = load_catalogue()
    dur = total_seconds(song)
    n = int(round(dur * SR))
    stems = {}
    jobs = {}
    for t in song.tracks:
        if t.instrument == "sampler":
            continue
        if t.instrument not in cat:
            raise KeyError(f"track {t.name}: instrument '{t.instrument}' is not in instruments.json")
        jobs[t.name] = (cat[t.instrument], midi_events(song, timeline_notes(song, t.notes), timeline_cc(song, t.cc),
                                                     cat[t.instrument].get("transpose", 0)), dur)
    raw = render_plugins_parallel(jobs)
    for t in song.tracks:
        if t.instrument == "sampler":
            x = t.sampler.render(song, timeline_notes(song, t.notes), dur)
        else:
            x = raw[t.name] * 10 ** (cat[t.instrument].get("gain_db", 0.0) / 20)
        x = np.pad(x, ((0, 0), (0, max(0, n - x.shape[1]))))[:, :n]
        chain = list(t.fx)
        for kind, cur in t.automation.items():
            chain.append(fxm.auto_filter(kind, cur, t.automation.get("q", 0.707)) if kind != "q" else None)
        x = apply_fx(x, [c for c in chain if c is not None], song)
        x = np.pad(x, ((0, 0), (0, max(0, n - x.shape[1]))))[:, :n]
        stems[t.name] = pan_gain(x, t.pan, t.level_db)
        log(f"  track {t.name:12s} {t.instrument:24s} peak {20*np.log10(np.abs(stems[t.name]).max()+1e-12):6.1f} dBFS")
    for t in song.tracks:
        if t.duck:
            src = stems[t.duck["source"]]
            g = fxm.duck_envelope(src, SR, t.duck.get("depth_db", 6), t.duck.get("attack_ms", 5),
                                  t.duck.get("release_ms", 120), t.duck.get("threshold", 0.05))
            stems[t.name] = stems[t.name] * g
    mix = np.zeros((2, n), dtype=np.float32)
    for name, x in stems.items():
        mix += x
    returns = {}   # reverb bus returns (wet audio, gain), kept for the MUSIC_STEMS files
    for bus_name, cfg in song.sends.items():
        send = np.zeros((2, n), dtype=np.float32)
        used = False
        for t in song.tracks:
            s = t.sends.get(bus_name, 0.0)
            if s:
                send += stems[t.name] * s
                used = True
        if not used:
            continue
        ir = fxm.make_ir(cfg.get("kind", "plate"), cfg.get("decay", 2.0), cfg.get("predelay_ms", 20), SR,
                         width=cfg.get("width", 1.0))
        ret = pb.Pedalboard([pb.HighpassFilter(cfg.get("hpf_hz", 180)), pb.LowpassFilter(cfg.get("lpf_hz", 9000)),
                             pb.Convolution(str(ir), 1.0)])
        wet = np.asarray(ret(send, SR), dtype=np.float32)[:, :n]
        mix += wet * 10 ** (cfg.get("return_db", 0.0) / 20)
        returns[bus_name] = (wet, 10 ** (cfg.get("return_db", 0.0) / 20))
    loop_n = int(round(song.sec(song.loop_beats) * SR))
    intro_n = int(round(song.sec(song.intro_beats) * SR))
    a = intro_n + loop_n                      # pass 2
    full, mlog = master(mix, song, (a, a + loop_n))
    loop = full[:, a:a + loop_n]
    intro = full[:, :intro_n]
    paths = {}

    def write(tag, x):
        cfg = {**MASTER_DEFAULTS, **song.master}
        w = out_dir / f"{song.name}_{tag}.wav"
        o = out_dir / f"{song.name}_{tag}.ogg"
        sf.write(str(w), x.T, SR, subtype="PCM_24")
        # libsndfile's Vorbis encoder overflows the stack on large writes on Windows: write in blocks
        with sf.SoundFile(str(o), "w", SR, 2, format="OGG", subtype="VORBIS",
                          compression_level=1.0 - cfg["ogg_quality"]) as f:
            xt = np.ascontiguousarray(x.T)
            for s0 in range(0, xt.shape[0], 4096):
                f.write(xt[s0:s0 + 4096])
        paths[tag] = {"wav": str(w), "ogg": str(o)}

    write("loop", loop)
    stem_dir = None
    if os.environ.get("MUSIC_STEMS", "").strip() not in ("", "0"):
        stem_dir = write_stems(out_dir / "stems", stems, returns, intro_n, a, loop_n, mlog[-1]["gain_db"])
    elif (out_dir / "stems").exists():   # stems from an older render no longer match this one
        import shutil
        shutil.rmtree(out_dir / "stems")
    if intro_n:
        write("intro", intro)
        write("full", np.concatenate([intro, loop], axis=1))   # Godot: loop_offset = intro seconds
    midi = out_dir / f"{song.name}.mid"
    song.export_midi(midi)
    for t in song.tracks:   # one MIDI per track as well
        s1 = Song(song.name, song.bpm, song.meter, song.intro_bars, song.loop_bars, [t])
        s1.export_midi(out_dir / f"{song.name}_{t.name}.mid")
    info = {"song": song.name, "bpm": song.bpm, "beats_per_bar": song.beats_per_bar, "sr": SR,
            "intro_s": intro_n / SR, "loop_s": loop_n / SR,
            "loop_offset_s": intro_n / SR, "files": paths, "stems": stem_dir, "midi": str(midi), "master_log": mlog,
            "render_s": round(time.time() - t0, 1)}
    (out_dir / f"{song.name}_render.json").write_text(json.dumps(info, indent=2), encoding="utf-8")
    return info, {"full": full, "loop": loop, "intro": intro, "stems": stems}
