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
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from pathlib import Path

import numpy as np
import pedalboard as pb
import soundfile as sf
from scipy.ndimage import minimum_filter1d, uniform_filter1d

import analysis
import fx as fxm
import mix as mixm
import plugins
from renderlock import WorkersStuck, plugin_lock, wait_workers  # noqa: F401 (engine.plugin_lock)
from compose import Note, Song, Track
from paths import CACHE, HERE, SR

CATALOGUE = HERE / "instruments.json"
CACHE_ONLY = False   # render.py --mix-only: never load a plugin; a missing stem is an error
MIX_THREADS = 6      # tracks processed at once after the instrument render (same result as one at a time)
STEM_VERSION = 2   # bump when plugin loading changes, so cached stems are rendered again
MASTER_DEFAULTS = {
    "target_lufs": -16.0, "ceiling_dbtp": -1.0, "hpf_hz": 28.0,
    "low_shelf_db": 0.0, "low_shelf_hz": 120.0, "high_shelf_db": 0.0, "high_shelf_hz": 9000.0,
    "glue_threshold_db": -18.0, "glue_ratio": 2.0, "glue_attack_ms": 15.0, "glue_release_ms": 200.0,
    "ogg_quality": 0.6, "tail_s": 4.0,
}


def load_catalogue():
    """instruments.json plus every tools/music/instruments.d/*.json (catalogue.load_catalogue)."""
    import catalogue
    return catalogue.load_catalogue()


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


def midi_events(song: Song, notes, cc=(), transpose=0, vel_range=None):
    """Notes -> [(midi bytes, seconds)]. transpose: the catalogue's octave fix for patches that
    sound an octave off their written note. vel_range [lo, hi]: the catalogue's usable velocities;
    note velocities are clamped into it."""
    lo, hi = vel_range or (1, 127)
    ev = []
    for x in notes:
        x = Note(x.start, x.dur, x.pitch + transpose, x.vel)
        t0 = song.sec(x.start)
        t1 = song.sec(x.start + max(x.dur, 0.01))
        v = max(1, min(127, int(x.vel)))
        ev.append((t0, 1, bytes([0x90, x.pitch & 127, max(lo, min(hi, v))])))
        ev.append((t1, 0, bytes([0x80, x.pitch & 127, 0])))
    for beat, ctl, val in cc:
        ev.append((song.sec(beat), 0, bytes([0xB0, ctl & 127, int(val) & 127])))
    ev.sort(key=lambda e: (e[0], e[1]))
    return [(b, t) for t, _, b in ev]


# ---------------------------------------------------------------- per track
# Catalogue fields that change a library instrument's sound (sfzwrap.py). They join the stem key only
# when set, so stems of instruments without them keep their old cache keys.
WRAP_FIELDS = ("trim_db", "sfz_overrides", "keep_keys", "_trims")


def stem_path(spec: dict, events, dur_s: float) -> Path:
    parts = [STEM_VERSION, spec["engine"], spec["source"], spec.get("params"),
             spec.get("fine_tune_cents"), dur_s, SR, [(b.hex(), round(t, 6)) for b, t in events]]
    wrap = {k: spec[k] for k in WRAP_FIELDS if spec.get(k) is not None}
    if wrap:
        parts.append(wrap)
    key = hashlib.sha256(json.dumps(parts, sort_keys=False).encode()).hexdigest()[:24]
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
        if CACHE_ONLY:
            raise NotCached([spec.get("source", "?")])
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
    if todo and CACHE_ONLY:
        raise NotCached(sorted(todo))
    if todo:
        with plugin_lock():
            with ProcessPoolExecutor(max_workers=min(workers, len(todo))) as ex:
                futs = {name: ex.submit(_render_to_cache, *args) for name, args in todo.items()}
                wait_workers(list(futs.values()), ex)   # raises WorkersStuck instead of hanging
                for name, f in futs.items():
                    out[name] = np.load(f.result())
    return out


class NotCached(RuntimeError):
    """--mix-only found a track whose instrument stem is not in the cache."""

    def __init__(self, names):
        self.names = names
        super().__init__("not in the stem cache: " + ", ".join(names) +
                         ". Run a full render (render.py <song> without --mix-only) first.")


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
    """Equal-power balance and level. Works in time slices into one output array (no big
    temporaries); the arithmetic per sample is x * cos(th) * sqrt(2) * g, in that order."""
    g = 10 ** (level_db / 20)
    th = (pan + 1) * np.pi / 4           # equal-power balance
    k = (np.cos(th), np.sin(th))
    r2 = np.sqrt(2)
    out = np.empty((2, x.shape[1]), dtype=np.result_type(x.dtype, k[0], r2, g))
    step = 1 << 18
    for s0 in range(0, x.shape[1], step):
        for ch in (0, 1):
            o = out[ch, s0:s0 + step]
            np.multiply(x[ch, s0:s0 + step], k[ch], out=o)
            o *= r2
            o *= g
    return out


# ---------------------------------------------------------------- limiter / mastering
def tp_limit(x, ceiling_db=-1.2, lookahead_ms=1.5, release_ms=60.0):
    """Look-ahead limiter on 4x-oversampled peaks, so true peak stays at the ceiling."""
    c = 10 ** (ceiling_db / 20)
    n = x.shape[1]
    peak = np.maximum(analysis.oversampled_peaks(x, 4), np.abs(x).max(axis=0))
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


def master(mix, song, seg, cfg=None, post=None):
    """Mix bus + master + loudness. seg = (a, b) samples of the loop used for measuring.
    cfg: the master settings (default MASTER_DEFAULTS + song.master); post: a callable run on the
    bus output before the limiter (the mix file's master EQ)."""
    cfg = cfg or {**MASTER_DEFAULTS, **song.master}
    bus = pb.Pedalboard([
        pb.HighpassFilter(cfg["hpf_hz"]),
        pb.LowShelfFilter(cfg["low_shelf_hz"], cfg["low_shelf_db"], 0.7),
        pb.HighShelfFilter(cfg["high_shelf_hz"], cfg["high_shelf_db"], 0.7),
        pb.Compressor(cfg["glue_threshold_db"], cfg["glue_ratio"], cfg["glue_attack_ms"], cfg["glue_release_ms"]),
    ])
    y = np.asarray(bus(mix, SR), dtype=np.float32)
    if post is not None:
        y = np.asarray(post(y), dtype=np.float32)
    a, b = seg
    target = cfg["target_lufs"]
    ceiling = cfg["ceiling_dbtp"] - 0.25
    gain_db = target - analysis.lufs(y[:, a:b], SR)
    if cfg.get("bus_clip_db") is not None:
        return _master_clipped(y, seg, cfg, gain_db)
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


def bus_clip(x, threshold_db, shape="hard", oversample=4, parts=8):
    """Clip the bus at threshold_db (dBFS) at oversample x the rate, in time slices with overlap so
    the resampling filters see their neighbours (one slice at a time keeps memory down)."""
    from scipy.signal import resample_poly
    thr = 10 ** (threshold_db / 20)
    n = x.shape[1]
    out = np.empty_like(x, dtype=np.float32)
    step, pad = -(-n // parts), 1024
    for s0 in range(0, n, step):
        s1 = min(n, s0 + step)
        p0, p1 = max(0, s0 - pad), min(n, s1 + pad)
        up = resample_poly(x[:, p0:p1], oversample, 1, axis=1)
        if shape == "soft":
            up = thr * np.tanh(up / thr)
        else:
            np.clip(up, -thr, thr, out=up)
        dn = resample_poly(up, 1, oversample, axis=1)[:, :p1 - p0]
        out[:, s0:s1] = dn[:, s0 - p0:s0 - p0 + (s1 - s0)]
    return out


def _master_clipped(y, seg, cfg, gain_db):
    """Loudness loop with the bus clipper (cfg bus_clip_db, dB over the limiter ceiling) before the
    limiter. The clipper makes loudness grow slower than the gain, so each step divides the error by
    the measured slope of loudness against gain (secant), clamped to 0.15..1. cfg gain_limits_db
    (low, high) holds the gain in that range; a song that can't reach the target inside it ends at
    the limit. The DAW's renderer sets it (render.master_stage); without it the gain is free."""
    a, b = seg
    lo, hi = cfg.get("gain_limits_db", (-float("inf"), float("inf")))

    def limit(g):
        return 0.0 if g != g else min(hi, max(lo, g))

    gain_db = limit(gain_db)
    target = cfg["target_lufs"]
    tol = cfg.get("loudness_tol_lu", 0.1)
    ceiling = cfg["ceiling_dbtp"] - 0.25
    log, prev = [], None
    lim = y
    for it in range(20):
        g = y * 10 ** (gain_db / 20)
        clipped = bus_clip(g, ceiling + cfg["bus_clip_db"], cfg.get("bus_clip_shape", "hard"),
                           int(cfg.get("bus_clip_oversample", 4)))
        lim, gr = tp_limit(clipped, ceiling)
        L = analysis.lufs(lim[:, a:b], SR)
        tp = analysis.true_peak_db(lim)
        log.append(dict(iter=it, gain_db=round(gain_db, 2), lufs=round(L, 2), tp=round(tp, 2), max_gr_db=round(gr, 2),
                        bus_clip_dbfs=round(ceiling + cfg["bus_clip_db"], 2)))
        if tp > cfg["ceiling_dbtp"]:
            ceiling -= tp - cfg["ceiling_dbtp"] + 0.05
            prev = None
            continue
        if abs(L - target) <= tol:
            break
        slope = 1.0
        if prev is not None and abs(gain_db - prev[0]) > 1e-3:
            slope = min(1.0, max(0.15, (L - prev[1]) / (gain_db - prev[0])))
        prev = (gain_db, L)
        next_gain = limit(gain_db + (target - L) / slope)
        if next_gain == gain_db:
            break                                 # at the limit and short of the target
        gain_db = next_gain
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
def _sliced(n, fn, parts=8):
    """Run fn(slice) over parts time slices of 0..n on threads (numpy frees the GIL)."""
    step = -(-n // parts)
    with ThreadPoolExecutor(max_workers=parts) as ex:
        list(ex.map(fn, [slice(i, min(n, i + step)) for i in range(0, n, step)]))


def _shared_plugins(song):
    """True when one Pedalboard plugin object sits in more than one track's fx (then the tracks are
    processed one at a time, because a plugin keeps state while it runs)."""
    seen = set()
    for t in song.tracks:
        ids = {id(f) for f in t.fx if isinstance(f, pb.Plugin)}
        if ids & seen:
            return True
        seen |= ids
    return False


def render(song: Song, out_dir: Path, log=print, mix=None, write_midi=True):
    """mix: the song's mix file as a dict (mix.load), applied after each track's own chain, or None.
    write_midi=False skips the MIDI files (--mix-only: the notes did not change)."""
    t0 = time.time()
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    cat = {**load_catalogue(), **getattr(song, "instruments", {})}
    dur = total_seconds(song)
    n = int(round(dur * SR))
    jobs = {}
    for t in song.tracks:
        if t.instrument == "sampler":
            continue
        if t.instrument not in cat:
            raise KeyError(f"track {t.name}: instrument '{t.instrument}' is not in instruments.json, instruments.d or song.instruments")
        jobs[t.name] = (cat[t.instrument], midi_events(song, timeline_notes(song, t.notes), timeline_cc(song, t.cc),
                                                     cat[t.instrument].get("transpose", 0),
                                                     cat[t.instrument].get("vel_range")), dur)
    raw = render_plugins_parallel(jobs)
    phase = {"instrument stems": time.time() - t0}
    mixer = mixm.Mixer(mix, song, n) if mix else None

    def track_stage(t):
        if t.instrument == "sampler":
            x = t.sampler.render(song, timeline_notes(song, t.notes), dur)
        else:
            x = raw.pop(t.name) * 10 ** (cat[t.instrument].get("gain_db", 0.0) / 20)
        x = np.pad(x, ((0, 0), (0, max(0, n - x.shape[1]))))[:, :n]
        chain = list(t.fx)
        for kind, cur in t.automation.items():
            chain.append(fxm.auto_filter(kind, cur, t.automation.get("q", 0.707)) if kind != "q" else None)
        x = apply_fx(x, [c for c in chain if c is not None], song)
        x = np.pad(x, ((0, 0), (0, max(0, n - x.shape[1]))))[:, :n]
        if mixer is None:
            return pan_gain(x, t.pan, t.level_db)
        x = mixer.pre(t, x)
        return mixer.post(t, pan_gain(x, *mixer.pan_level(t)))

    threads = 1 if _shared_plugins(song) else MIX_THREADS

    def stage_and_peak(t):
        x = track_stage(t)
        return x, float(20 * np.log10(np.abs(x).max() + 1e-12))

    tp = time.time()
    with ThreadPoolExecutor(max_workers=threads) as ex:
        done = list(ex.map(stage_and_peak, song.tracks))
    phase["tracks"] = time.time() - tp
    tp = time.time()
    stems = {}
    for t, (x, peak) in zip(song.tracks, done):
        stems[t.name] = x
        log(f"  track {t.name:12s} {t.instrument:24s} peak {peak:6.1f} dBFS")
    del done
    for t in song.tracks:
        duck = mixer.duck(t) if mixer else t.duck
        if duck and duck.get("depth_db", 6):
            src = stems[duck["source"]]
            g = fxm.duck_envelope(src, SR, duck.get("depth_db", 6), duck.get("attack_ms", 5),
                                  duck.get("release_ms", 120), duck.get("threshold", 0.05))
            stems[t.name] = stems[t.name] * g
    # Sums run in time slices on threads. Every sample is still summed in the same order, so the
    # result is bit-identical to one plain loop.
    mix_sum = np.zeros((2, n), dtype=np.float32)
    _sliced(n, lambda c: [mix_sum[:, c].__iadd__(x[:, c]) for x in stems.values()])
    returns = {}   # reverb bus returns (wet audio, gain), kept for the MUSIC_STEMS files
    buses = mixer.buses(song.sends) if mixer else song.sends

    def bus_return(item):
        bus_name, cfg = item
        parts = []
        for t in song.tracks:
            if mixer is None:
                s, env = t.sends.get(bus_name, 0.0), None
            else:
                s, env = mixer.send(t, bus_name)
            if s:
                parts.append((stems[t.name], s, env))
        if not parts:
            return None
        send = np.zeros((2, n), dtype=np.float32)

        def add(c):
            for x, s, env in parts:
                send[:, c] += x[:, c] * (s if env is None else s * env[c])
        _sliced(n, add)
        if cfg.get("kind") == "delay":   # tempo delay bus (mix files): beats, feedback
            fxchain = [pb.Delay(delay_seconds=song.sec(cfg.get("beats", 0.75)), feedback=cfg.get("feedback", 0.3), mix=1.0)]
        elif cfg.get("kind") == "ir":   # recorded IR from the sample libraries (fx.IR_FILES name or libs path)
            ir = fxm.load_ir(cfg["ir"], SR, cfg.get("predelay_ms", 0.0), cfg.get("low_cut_hz"), cfg.get("high_cut_hz"),
                             cfg.get("tail_s"))
            fxchain = [pb.Convolution(str(ir), 1.0)]
        else:
            ir = fxm.make_ir(cfg.get("kind", "plate"), cfg.get("decay", 2.0), cfg.get("predelay_ms", 20), SR,
                             width=cfg.get("width", 1.0))
            fxchain = [pb.Convolution(str(ir), 1.0)]
        ret = pb.Pedalboard([pb.HighpassFilter(cfg.get("hpf_hz", 180)), pb.LowpassFilter(cfg.get("lpf_hz", 9000))]
                            + fxchain)
        return np.asarray(ret(send, SR), dtype=np.float32)[:, :n]

    with ThreadPoolExecutor(max_workers=max(1, len(buses))) as ex:
        wets = list(ex.map(bus_return, buses.items()))
    for (bus_name, cfg), wet in zip(buses.items(), wets):
        if wet is None:
            continue
        g = 10 ** (cfg.get("return_db", 0.0) / 20)
        _sliced(n, lambda c: mix_sum[:, c].__iadd__(wet[:, c] * g))
        returns[bus_name] = (wet, g)
    del wets
    phase["ducks, sums, sends, reverbs"] = time.time() - tp
    tp = time.time()
    loop_n = int(round(song.sec(song.loop_beats) * SR))
    intro_n = int(round(song.sec(song.intro_beats) * SR))
    a = intro_n + (loop_n if song.passes > 1 else 0)   # pass 2; a one-shot song (passes == 1) keeps pass 1
    mcfg = {**MASTER_DEFAULTS, **song.master}
    if mixer is None:
        full, mlog = master(mix_sum, song, (a, a + loop_n))
    else:
        mix_sum = mixer.bus(mix_sum)
        mcfg = mixer.master_cfg(mcfg)
        full, mlog = master(mix_sum, song, (a, a + loop_n), mcfg, mixer.master_eq())
    del mix_sum
    phase["mix bus, master, loudness"] = time.time() - tp
    tp = time.time()
    loop = full[:, a:a + loop_n]
    intro = full[:, :intro_n]
    paths = {}

    def write(tag, x):
        w = out_dir / f"{song.name}_{tag}.wav"
        o = out_dir / f"{song.name}_{tag}.ogg"
        sf.write(str(w), x.T, SR, subtype="PCM_24")
        # libsndfile's Vorbis encoder overflows the stack on large writes on Windows: write in blocks
        with sf.SoundFile(str(o), "w", SR, 2, format="OGG", subtype="VORBIS",
                          compression_level=1.0 - mcfg["ogg_quality"]) as f:
            xt = np.ascontiguousarray(x.T)
            for s0 in range(0, xt.shape[0], 4096):
                f.write(xt[s0:s0 + 4096])
        return tag, {"wav": str(w), "ogg": str(o)}

    files = [("loop", loop)]
    if intro_n:
        files += [("intro", intro), ("full", np.concatenate([intro, loop], axis=1))]   # Godot: loop_offset = intro s
    with ThreadPoolExecutor(max_workers=3) as ex:
        for tag, pth in ex.map(lambda f: write(*f), files):
            paths[tag] = pth
    stem_dir = None
    if os.environ.get("MUSIC_STEMS", "").strip() not in ("", "0"):
        stem_dir = write_stems(out_dir / "stems", stems, returns, intro_n, a, loop_n, mlog[-1]["gain_db"])
    elif (out_dir / "stems").exists():   # stems from an older render no longer match this one
        import shutil
        shutil.rmtree(out_dir / "stems")
    phase["write audio and stems"] = time.time() - tp
    midi = out_dir / f"{song.name}.mid"
    if write_midi:
        song.export_midi(midi)
        for t in song.tracks:   # one MIDI per track as well
            s1 = Song(song.name, song.bpm, song.meter, song.intro_bars, song.loop_bars, [t])
            s1.export_midi(out_dir / f"{song.name}_{t.name}.mid")
    info = {"song": song.name, "bpm": song.bpm, "beats_per_bar": song.beats_per_bar, "sr": SR,
            "intro_s": intro_n / SR, "loop_s": loop_n / SR, "one_shot": song.passes == 1,
            "target_lufs": mcfg["target_lufs"],
            "loop_offset_s": intro_n / SR, "files": paths, "stems": stem_dir, "midi": str(midi), "master_log": mlog,
            "mix": str(mixm.mix_path(song.name)) if mix else None, "mix_log": mixer.log if mixer else [],
            "render_s": round(time.time() - t0, 1), "phase_s": {k: round(v, 1) for k, v in phase.items()}}
    (out_dir / f"{song.name}_render.json").write_text(json.dumps(info, indent=2), encoding="utf-8")
    return info, {"full": full, "loop": loop, "intro": intro, "stems": stems}
