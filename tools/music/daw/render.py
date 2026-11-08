"""Render a song, or a bar range of it, to audio (docs/daw.md, render.py). Clip placement, mixer,
groups, returns, sidechain and master follow docs/music_research/tools/play_als.py.

    r = Renderer(song).render(bars=(9, 24), stems=True)
    r.write("out.wav")          r.lufs, r.true_peak, r.master, r.bars (per-bar levels), r.stems

Signal flow per track: clips -> fx chain (with automation) -> sidechain duck -> fader (volume_db,
pan, both automatable; mute) -> its group or the master. Sends are post-fader into return tracks.
A group sums its children, then runs its own chain, duck and fader. Returns feed the master.
The master is engine.py's bus clipper (0.5 dB over the limiter ceiling) and tp_limit, at the
genre file's [mix] loudness_lufs common value; master gain, limiter reduction and clipped amount
are reported, so a mix that needs a lot of master work shows it.

Bar ranges: rendering starts `preroll_bars` (default 4) before the range so reverb and delay tails,
compressors and clips that started earlier flow in; then the range is cut out. The song's last bar
gets `tail_s` of tail. Track chains are cached in memory and on disk by a hash of everything they
depend on (clips, samples and their edits, fx, automation, the render window), so changing one
track re-renders only that track and what it feeds.
"""
from __future__ import annotations

import contextlib
import hashlib
import json
import math
import tomllib
from dataclasses import asdict, dataclass, field
from pathlib import Path

import numpy as np
import soundfile as sf

from . import MUSIC
from . import edit as ed
from . import fx as fxm
from .song import SIDECHAIN_DEFAULTS, Song, SongError, auto_key, clip_fields, key_root_mode

SR = 48000
RENDER_VERSION = 1
GENRES = MUSIC.parents[1] / "docs" / "music_research" / "genres"


def curve_k(x, shape):
    """How far along a segment the value is at x (0..1 of the way through it). shape is the point's
    third element: 0 (a straight line), a tension -1..1, "hold" or "smooth" (half a cosine; only an
    LFO's points have it). The same shapes as the Rust
    engine (editor/engine/src/automation.rs Shape): a tension t is x ** (8 ** t)."""
    if shape == "hold":
        return np.zeros_like(x)
    if shape == "smooth":
        return 0.5 - 0.5 * np.cos(np.pi * x)
    if shape == 0:
        return x
    return np.power(x, 8.0 ** float(shape))


def curve_values(t, tb, vals, shapes):
    """Automation values at times t (seconds) for points at times tb with values vals; shapes[i] is
    the shape of the segment from point i to the next. The first value holds before the first
    point and the last after the last; at a point the value is that point's (the last of several
    at one time)."""
    out = np.empty_like(t)
    i = np.searchsorted(tb, t, side="right")          # points at or before each time
    out[i == 0] = vals[0]
    out[i == len(tb)] = vals[-1]
    for j in range(len(tb) - 1):
        m = i == j + 1
        if not m.any():
            continue
        length = tb[j + 1] - tb[j]
        if length <= 0:
            out[m] = vals[j + 1]
            continue
        x = np.clip((t[m] - tb[j]) / length, 0.0, 1.0)
        out[m] = vals[j] + (vals[j + 1] - vals[j]) * curve_k(x, shapes[j])
    return out


@dataclass
class Result:
    audio: np.ndarray                 # (2, n) the range (mastered unless master=False)
    sr: int
    first_bar: int
    last_bar: int
    premaster: np.ndarray | None = None
    lufs: float = float("nan")
    true_peak: float = float("nan")
    premaster_lufs: float = float("nan")
    premaster_peak: float = float("nan")
    master: dict = field(default_factory=dict)      # gain_db, limiter_gr_db, clip_over_db, target_lufs, steps
    bars: list = field(default_factory=list)        # [{bar, rms_db, peak_db}]
    stems: dict = field(default_factory=dict)       # name -> (2, n) post-fader, pre-master
    seconds: float = 0.0

    def write(self, path, mp3=False):
        path = Path(path)
        path.parent.mkdir(parents=True, exist_ok=True)
        sf.write(str(path), self.audio.T, self.sr, subtype="PCM_24")
        if mp3:
            return write_mp3(path, path.with_suffix(".mp3"))
        return path

    def bar_lines(self) -> list[str]:
        return [f"bar {b['bar']:3d}  rms {b['rms_db']:6.1f} dB  peak {b['peak_db']:6.1f} dB" for b in self.bars]


def write_mp3(wav, mp3, kbps=320):
    import subprocess
    import imageio_ffmpeg
    mp3 = Path(mp3)
    mp3.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run([imageio_ffmpeg.get_ffmpeg_exe(), "-y", "-loglevel", "error", "-i", str(wav), "-b:a", f"{kbps}k", str(mp3)],
                   check=True)
    return mp3


DEFAULT_LUFS = -14.0     # master target of a song with no genre yet (the usual streaming level)
MAX_LUFS = -14.0         # loudest master target: YouTube plays uploads at -14, and louder masters clip audibly


def genre_target_lufs(genre_id: str) -> float:
    if not genre_id:
        return DEFAULT_LUFS
    g = tomllib.loads((GENRES / f"{genre_id}.toml").read_text(encoding="utf-8"))
    return min(float(g["mix"]["loudness_lufs"]["common"]), MAX_LUFS)


def _hash(obj) -> str:
    return hashlib.sha256(json.dumps(obj, sort_keys=True, default=str).encode()).hexdigest()[:24]


class Renderer:
    def __init__(self, song: Song, sr=SR, preroll_bars=4, tail_s=4.0, disk_cache=True):
        song.need_tempo()
        self.song, self.sr = song, sr
        self.preroll_bars, self.tail_s = preroll_bars, tail_s
        self.editor = ed.Editor(song, render_track=self._resample_track, sr=sr)
        self.mem: dict[str, np.ndarray] = {}
        self.disk = disk_cache
        self._win = None
        self._keys: dict | None = None       # cache keys, kept only inside keys_pass()

    @staticmethod
    def check_plugins(song: Song):
        """Hosted plugins (VST3, CLAP) run in the Rust engine only: stop before any audio is made."""
        msg = song.plugin_refusal()
        if msg:
            raise SongError(msg)

    @contextlib.contextmanager
    def keys_pass(self):
        """Compute each cache key once while the song stays as it is (render() runs inside one).
        Without it a key is worked out again for every track that depends on it, which on a big
        song costs seconds. Nested passes share the outer one."""
        if self._keys is not None:
            yield
            return
        self._keys, self.editor._keys = {}, {}
        try:
            yield
        finally:
            self._keys, self.editor._keys = None, None

    # ------------------------------------------------ window and curves
    def _window(self, first, last):
        s = self.song
        t_out = s.bar_time(first)
        t0 = max(0.0, t_out - self.preroll_bars * s.bar_s)
        t1 = s.bar_time(last + 1) + (self.tail_s if last == s.info.bars else 0.0)
        a0 = int(round(t0 * self.sr))
        return a0, int(round(t_out * self.sr)), int(round(t1 * self.sr))

    def _curve(self, points, n, a0):
        t = (a0 + np.arange(n, dtype=np.float64)) / self.sr
        tb = np.array([self.song.bar_time(p[0]) for p in points])
        vals = np.array([p[1] for p in points], np.float64)
        if all(len(p) == 2 for p in points):
            return np.interp(t, tb, vals).astype(np.float32)
        return curve_values(t, tb, vals, [p[2] if len(p) == 3 else 0 for p in points]).astype(np.float32)

    # ------------------------------------------------ keys
    def _sample_key(self, name):
        return self.editor.chain_key(name.split(".")[0]) + ("." + name.split(".", 1)[1] if "." in name else "")

    def _chain_key(self, name, win):
        """Everything a track's chain output depends on."""
        if self._keys is None:
            return self._chain_key_of(name, win)
        k = ("chain", name, win)
        if k not in self._keys:
            self._keys[k] = self._chain_key_of(name, win)
        return self._keys[k]

    def _final_key(self, name, win, play_muted=False):
        if self._keys is None:
            return self._final_key_of(name, win, play_muted)
        k = ("final", name, win, play_muted)
        if k not in self._keys:
            self._keys[k] = self._final_key_of(name, win, play_muted)
        return self._keys[k]

    def _chain_key_of(self, name, win):
        t = self.song.track(name)
        parts = {"v": RENDER_VERSION, "win": win, "sr": self.sr, "bpm": self.song.info.bpm, "key": self.song.info.key,
                 "kind": t.kind, "fx": t.fx,
                 "auto": [auto_key(a) for a in self.song.automation_for(name) if a.fx is not None]}
        if t.kind == "track":
            # muted clips don't sound, so they stay out of the key (and keys of songs without
            # muted clips stay as they were before clips had a mute)
            cl = [{k: v for k, v in clip_fields(c).items() if k != "mute"} for _, c in self.song.clips_on(name) if not c.mute]
            parts["clips"] = cl
            parts["samples"] = sorted({self._sample_key(c["sample"]) for c in cl})
        elif t.kind == "group":
            parts["in"] = [self._final_key(c.name, win) for c in self.song.children(name)]
        else:
            parts["in"] = [(o.name, o.sends[name], self._final_key(o.name, win)) for o in self.song.tracks if name in o.sends]
        return _hash(parts)

    def _final_key_of(self, name, win, play_muted=False):
        """play_muted: the key of the track's output as if it were not muted (the worker writes
        muted top-level outputs that way, so the player can unmute at once)."""
        t = self.song.track(name)
        sc = t.sidechain
        mute = t.mute and not play_muted
        return _hash({"chain": self._chain_key(name, win), "vol": t.volume_db, "pan": t.pan, "mute": mute,
                      "sc": sc, "sck": self._chain_key(sc["from"], win) if sc else None,
                      "auto": [auto_key(a) for a in self.song.automation_for(name) if a.fx is None]})

    # ------------------------------------------------ clips
    def _clips(self, name, a0, n):
        y = np.zeros((2, n), np.float32)
        s, sr = self.song, self.sr
        for _, c in s.clips_on(name):
            if c.mute:
                continue
            cs, ce = s.clip_span(c)
            c0, c1 = int(round(cs * sr)), int(round(ce * sr))
            if c.is_note:
                part = self._note_clip(c, c1 - c0)
            else:
                part = self._audio_clip(c, c1 - c0)
            L = part.shape[1]
            lo, hi = max(c0, a0), min(c0 + L, a0 + n)
            if hi > lo:
                y[:, lo - a0:hi - a0] += part[:, lo - c0:hi - c0]
        return y

    def _audio_clip(self, c, L):
        smp = self.editor.get(c.sample).x
        if c.reverse:
            smp = smp[:, ::-1]
        sr = self.sr
        st = int(round(c.start * sr))
        m = smp.shape[1]
        k = np.arange(L, dtype=np.int64)
        if c.loop:
            span = m - st
            if span <= 0:
                raise SongError(f"clip on {c.track}: start {c.start} s is past the sample end ({m / sr:.2f} s)")
            idx = st + np.mod(k, span)
            seg = smp[:, idx]
        else:
            seg = np.zeros((2, L), np.float32)
            take = max(0, min(L, m - st))
            seg[:, :take] = smp[:, st:st + take]
        env = np.ones(L, np.float32)
        fi, fo = int(c.fade_in_ms / 1000 * sr), int(c.fade_out_ms / 1000 * sr)
        if fi > 0:
            q = min(fi, L); env[:q] = np.linspace(0, 1, q, endpoint=False)
        if fo > 0:
            q = min(fo, L); env[L - q:] *= np.linspace(1, 0, q)
        return seg * env[None] * np.float32(fxm.db2a(c.gain_db))

    def _note_clip(self, c, L):
        from compose import Scale
        from framework import plan
        s, sr = self.song, self.sr
        root_name, mode = key_root_mode(s.info.key)
        scale = Scale(root_name, mode)
        evs, nbars = plan.parse_note_text(c.notes)
        clip_beats = L / sr / s.beat_s
        pat = nbars * 4.0
        root = self.editor.root(c.sample)
        if root is None:
            raise SongError(f"note clip on {c.track}: sample '{c.sample}' has no measurable pitch")
        smp = self.editor.get(c.sample)
        n = L + int(c.release_ms / 1000 * sr)
        y = None
        # each voice (';' in the note text) is its own mono line; a note's gain is the clip's
        # velocity times its own (v<1-127>, 127 without a mark); muted notes don't play. A note's
        # fine pitch (c<cents>) adds to its MIDI pitch and its pan (p<-100..100>) is a balance
        for v in sorted({e.voice for e in evs}):
            events, rep = [], 0
            line = [e for e in evs if e.voice == v]
            while rep * pat < clip_beats - 1e-9:
                for e in line:
                    b0 = rep * pat + e.start
                    if b0 >= clip_beats - 1e-9:
                        break
                    if e.mute:
                        continue
                    d = min(e.dur, clip_beats - b0)
                    events.append((b0 * s.beat_s, d * s.beat_s, e.pitch(scale, c.octave) + e.fine / 100.0,
                                   c.velocity / 127.0 * e.vel / 127.0, e.slide, e.pan / 100.0))
                rep += 1
            yv = ed.play_notes(smp, root, events, sr, c.glide_ms, c.release_ms, length=n)
            y = yv if y is None else y + yv
        if y is None:
            y = np.zeros((2, n), np.float32)
        return y * np.float32(fxm.db2a(c.gain_db))

    # ------------------------------------------------ tracks
    def _chain_out(self, name, win):
        self.check_plugins(self.song)
        key = self._chain_key(name, win)
        if key in self.mem:
            return self.mem[key]
        f = None
        if self.disk:
            from paths import CACHE
            d = CACHE / "daw_tracks"
            d.mkdir(parents=True, exist_ok=True)
            f = d / f"{name}_{key}.npy"
            if f.exists():
                x = np.load(f)
                self.mem[key] = x
                return x
        a0, n = win
        t = self.song.track(name)
        if t.kind == "track":
            x = self._clips(name, a0, n)
        elif t.kind == "group":
            x = np.zeros((2, n), np.float32)
            for ch in self.song.children(name):
                x += self._final(ch.name, win)
        else:
            x = np.zeros((2, n), np.float32)
            for o in self.song.tracks:
                if name in o.sends:
                    x += self._final(o.name, win) * np.float32(fxm.db2a(o.sends[name]))
        autos = [a for a in self.song.automation_for(name) if a.fx is not None]

        def ctx_for(i, e):
            curves = {}
            for a in autos:
                j = a.fx - 1 if isinstance(a.fx, int) else [k for k, sp in enumerate(t.fx) if sp.split()[0] == a.fx][0]
                if j == i:
                    curves[a.param] = self._curve(self.song.lane_points(a), n, a0)
            return fxm.Ctx(self.sr, self.song.tempo, curves)
        x = fxm.run_chain(t.fx, x, ctx_for)
        self.mem[key] = x
        if f is not None:
            np.save(f.with_suffix(".tmp.npy"), x)
            f.with_suffix(".tmp.npy").replace(f)
        return x

    def _final(self, name, win, play_muted=False):
        key = "final:" + self._final_key(name, win, play_muted)
        if key in self.mem:
            return self.mem[key]
        t = self.song.track(name)
        a0, n = win
        x = self._chain_out(name, win)
        if t.sidechain:
            x = x * self._duck(t.sidechain, win)[None]
        autos = [a for a in self.song.automation_for(name) if a.fx is None]
        if t.mute and not play_muted:
            y = np.zeros_like(x)
        elif not autos:
            # A fixed fader: the same float32 numbers as the curve below, worked out once. db2a runs on
            # a short array, so it takes the same (vectorised) path as on the full curve.
            g = fxm.db2a(np.full(64, t.volume_db, np.float32)).astype(np.float32)[0]
            pan = np.float32(t.pan)
            one = np.float32(1)
            gl, gr = g * np.minimum(one, one - pan), g * np.minimum(one, one + pan)
            y = x * np.array([[gl], [gr]], np.float32)
        else:
            vol = np.full(n, t.volume_db, np.float32)
            pan = np.full(n, t.pan, np.float32)
            for a in autos:
                c = self._curve(self.song.lane_points(a), n, a0)
                if a.param == "volume_db":
                    vol = c
                else:
                    pan = c
            g = fxm.db2a(vol).astype(np.float32)
            y = x * np.stack([g * np.minimum(1, 1 - pan), g * np.minimum(1, 1 + pan)])
        self.mem[key] = y.astype(np.float32, copy=False)
        return self.mem[key]

    def _duck(self, sc, win):
        """Gain curve: the key track's post-fx peak level through an attack/release follower; full
        depth when the key is at -6 dBFS or above, none below -40 dBFS, linear in dB between."""
        sc = {**SIDECHAIN_DEFAULTS, **sc}
        key = self._chain_out(sc["from"], win)
        blk = 32
        lv = fxm.block_peak(key, blk)
        env = fxm.smooth_ar(lv, sc["attack_ms"], sc["release_ms"], blk, self.sr, down_is_attack=False)
        amt = np.clip((fxm.a2db(env) + 40.0) / 34.0, 0, 1)
        return fxm.gain_of_db(-sc["depth_db"] * amt, key.shape[1], blk)

    def _resample_track(self, kind, name, first, last, key_only=False):
        self.check_plugins(self.song)         # the song may have changed since the renderer was made
        t = self.song.track(name)
        if t.kind != kind:
            raise ed.EditError(f"resample {kind} {name}: '{name}' is a {t.kind} track")
        a0, aout, a1 = self._window(first, last)
        win = (a0, a1 - a0)
        with self.keys_pass():
            if key_only:
                return self._chain_key(name, win)
            return self._chain_out(name, win)[:, aout - a0:]

    # ------------------------------------------------ render
    def render(self, bars=None, stems=False, master=True, levels=True) -> Result:
        with self.keys_pass():
            return self._render(bars, stems, master, levels)

    def _render(self, bars, stems, master, levels) -> Result:
        import time
        self.check_plugins(self.song)
        t_start = time.time()
        s = self.song
        if bars is None:
            first, last = 1, s.info.bars
        elif isinstance(bars, str):
            sec = s.section(bars)
            first, last = sec.bars
        else:
            first, last = bars
        if not 1 <= first <= last <= s.info.bars:
            raise SongError(f"bars {first}-{last}: the song has bars 1-{s.info.bars}")
        a0, aout, a1 = self._window(first, last)
        win = (a0, a1 - a0)
        mix = np.zeros((2, win[1]), np.float32)
        outs = {}
        for t in s.tracks:
            if t.kind == "return" or not t.group:
                y = self._final(t.name, win)
                mix += y
                outs[t.name] = y
        if stems:
            for t in s.tracks:
                outs.setdefault(t.name, self._final(t.name, win))
        cut = slice(aout - a0, None)
        mix = np.ascontiguousarray(mix[:, cut])
        import analysis
        res = Result(mix, self.sr, first, last, premaster=mix)
        res.premaster_lufs = float(analysis.lufs(mix, self.sr))
        res.premaster_peak = float(fxm.a2db(np.abs(mix).max()))
        if master:
            y, info = master_stage(mix, genre_target_lufs(s.info.genre), self.sr)
            res.audio, res.master = y, info
        res.lufs = float(analysis.lufs(res.audio, self.sr))
        res.true_peak = float(analysis.true_peak_db(res.audio))
        if levels:
            res.bars = bar_levels(res.audio, self.sr, s.bar_s, first)
        if stems:
            res.stems = {k: np.ascontiguousarray(v[:, cut]) for k, v in outs.items()}
        res.seconds = time.time() - t_start
        return res


# The range of the master gain: editor/engine/src/loudness.rs (MASTER_GAIN_MIN_DB, MASTER_GAIN_MAX_DB).
MASTER_GAIN_LIMITS_DB = (-60.0, 24.0)


def master_stage(mix, target, sr=SR, bus_clip_db=0.5):
    """engine.py's bus clipper + tp_limit loudness loop. Returns (audio, info) with the master gain,
    limiter reduction and how far the gained mix went over the clip threshold."""
    import analysis
    import engine
    cfg = {**engine.MASTER_DEFAULTS, "target_lufs": target, "bus_clip_db": bus_clip_db, "bus_clip_shape": "hard",
           "loudness_tol_lu": 0.2, "gain_limits_db": MASTER_GAIN_LIMITS_DB}
    loud = analysis.lufs(mix, sr)
    if not np.isfinite(loud):
        # silence (a new, empty project): nothing to gain or limit
        return mix.astype(np.float32), {"target_lufs": target, "gain_db": 0.0, "limiter_gr_db": 0.0, "clip_over_db": 0.0,
                                        "clipped_samples_pct": 0.0, "clip_dbfs": 0.0, "steps": 0}
    gain_db = target - loud
    y, mlog = engine._master_clipped(mix.astype(np.float32), (0, mix.shape[1]), cfg, gain_db)
    last = mlog[-1]
    over = float(fxm.a2db(np.abs(mix).max())) + last["gain_db"] - last["bus_clip_dbfs"]
    gained = mix * np.float32(fxm.db2a(last["gain_db"]))
    thr = float(fxm.db2a(last["bus_clip_dbfs"]))
    clipped_pct = float((np.abs(gained) > thr).mean() * 100)
    return y, {"target_lufs": target, "gain_db": last["gain_db"], "limiter_gr_db": last["max_gr_db"],
               "clip_over_db": round(max(0.0, over), 2), "clipped_samples_pct": round(clipped_pct, 3),
               "clip_dbfs": last["bus_clip_dbfs"], "steps": len(mlog)}


def bar_levels(y, sr, bar_s, first_bar):
    n = int(round(bar_s * sr))
    out = []
    for i in range(0, y.shape[1], n):
        seg = y[:, i:i + n].astype(np.float64)
        if seg.shape[1] < n // 4:
            break
        out.append({"bar": first_bar + i // n, "rms_db": round(float(10 * np.log10(max((seg ** 2).mean(), 1e-24))), 2),
                    "peak_db": round(float(fxm.a2db(np.abs(seg).max())), 2)})
    return out


def report_lines(song: Song, r: Result, genre_check=True) -> list[str]:
    m = r.master
    out = [f"bars {r.first_bar}-{r.last_bar}: {r.audio.shape[1] / r.sr:.1f} s rendered in {r.seconds:.1f} s",
           f"before master: {r.premaster_lufs:.2f} LUFS, peak {r.premaster_peak:.2f} dBFS"]
    if m:
        out.append(f"master: target {m['target_lufs']:g} LUFS, gain {m['gain_db']:+.2f} dB, limiter reduction "
                   f"{m['limiter_gr_db']:.2f} dB, clipper {m['clip_over_db']:.2f} dB over its threshold on "
                   f"{m['clipped_samples_pct']:.3f}% of samples, {m['steps']} steps")
    out.append(f"final: {r.lufs:.2f} LUFS, true peak {r.true_peak:.2f} dBTP")
    out += r.bar_lines()
    if genre_check and not song.info.genre:
        out.append("genre check: skipped, the song has no genre")
    elif genre_check:
        import genre_check as gc
        from check import Report
        g = tomllib.loads((GENRES / f"{song.info.genre}.toml").read_text(encoding="utf-8"))
        rep = Report()
        gc.run(rep, r.audio, r.sr, g, bpm=song.info.bpm)
        out.append("genre check:")
        out.append(rep.text())
    return out


def main(argv=None):
    """python -m daw.render <song.toml> [--bars 9-24|<section>] [--out file.wav] [--mp3 file.mp3]"""
    import argparse
    ap = argparse.ArgumentParser(description="Render a song file or a bar range of it.")
    ap.add_argument("song")
    ap.add_argument("--bars")
    ap.add_argument("--out")
    ap.add_argument("--mp3")
    a = ap.parse_args(argv)
    song = Song.load(a.song)
    if song.plugin_refusal():
        print(f"error: {song.plugin_refusal()}")
        return 1
    bars = None
    if a.bars:
        bars = tuple(int(v) for v in a.bars.split("-")) if "-" in a.bars else a.bars
    r = Renderer(song).render(bars)
    print("\n".join(report_lines(song, r)))
    if a.out:
        r.write(a.out)
        print(f"wrote {a.out}")
        if a.mp3:
            print(f"wrote {write_mp3(a.out, a.mp3)}")
    return 0


if __name__ == "__main__":
    import sys
    sys.exit(main())
