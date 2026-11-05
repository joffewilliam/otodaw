"""Sampler / chopper, breakbeat builder and turntable scratch, all in numpy (deterministic).

Sampler: load any audio (a CC0 sample or one of our own renders), slice it at transients or on a
grid, then trigger slices from notes. Note pitch picks the slice: pitch 36 = slice 0, 37 = slice 1...
Per-note options (Note.opts): rate (speed, 2.0 = octave up and twice as fast, like an old sampler),
semitones (pitch shift without changing length, Rubber Band via pedalboard), stretch (time-stretch
factor without changing pitch), reverse, gate (seconds, else the note length), stutter (number of
retriggers across the note), fade_ms, gain_db.

Scratch: play a sample along a hand-drawn speed curve (baby, chirp, transformer, or your own) with a
crossfader gate. Breakbeat: play a live-feel funk break on the VCSL kit, render it, then chop it.
"""
from __future__ import annotations

import numpy as np
import soundfile as sf
from scipy.signal import resample_poly

from paths import SR


def load_audio(path, sr=SR):
    x, r = sf.read(str(path), always_2d=True, dtype="float32")
    x = x.T
    if x.shape[0] == 1:
        x = np.vstack([x, x])
    if r != sr:
        from math import gcd
        g = gcd(int(sr), int(r))
        x = resample_poly(x, sr // g, r // g, axis=1).astype(np.float32)
    return x[:2]


def onsets(x, sr=SR, threshold=1.5, min_gap_s=0.06):
    """Transient positions (samples) by spectral flux peak picking."""
    m = x.mean(axis=0)
    hop, win = 256, 1024
    frames = np.lib.stride_tricks.sliding_window_view(np.pad(m, (0, win)), win)[::hop]
    mag = np.abs(np.fft.rfft(frames * np.hanning(win), axis=1))
    flux = np.maximum(0, np.diff(np.log1p(mag * 20), axis=0)).sum(axis=1)
    flux = np.concatenate([[0], flux])
    thr = np.median(flux) * threshold + 1e-9
    out, last = [], -10 ** 9
    for i in range(1, len(flux) - 1):
        if flux[i] > thr and flux[i] >= flux[i - 1] and flux[i] >= flux[i + 1] and (i - last) * hop >= min_gap_s * sr:
            out.append(i * hop)
            last = i
    return [0] + [o for o in out if o > 0] if not out or out[0] > 0 else out


class Sampler:
    def __init__(self, audio, sr=SR, base_note=36):
        self.x = audio if isinstance(audio, np.ndarray) else load_audio(audio, sr)
        self.base = base_note
        self.slices = [(0, self.x.shape[1])]

    def slice_grid(self, n):
        L = self.x.shape[1]
        self.slices = [(i * L // n, (i + 1) * L // n) for i in range(n)]
        return self

    def slice_beats(self, bpm, beats_per_slice=0.25):
        step = int(round(60.0 / bpm * beats_per_slice * SR))
        L = self.x.shape[1]
        self.slices = [(a, min(L, a + step)) for a in range(0, L - step // 2, step)]
        return self

    def slice_transients(self, threshold=1.5, min_gap_s=0.06):
        on = onsets(self.x, SR, threshold, min_gap_s)
        L = self.x.shape[1]
        self.slices = [(a, b) for a, b in zip(on, on[1:] + [L]) if b - a > 64]
        return self

    def voice(self, idx, length, opts):
        a, b = self.slices[idx % len(self.slices)]
        seg = self.x[:, a:b]
        if opts.get("reverse"):
            seg = seg[:, ::-1]
        rate = float(opts.get("rate", 1.0))
        if rate != 1.0:                                # varispeed: pitch and speed together
            pos = np.arange(0, seg.shape[1] - 1, rate)
            seg = np.stack([np.interp(pos, np.arange(seg.shape[1]), c) for c in seg]).astype(np.float32)
        if opts.get("semitones") or opts.get("stretch"):
            import pedalboard
            seg = pedalboard.time_stretch(seg, SR, stretch_factor=1.0 / float(opts.get("stretch", 1.0)),
                                          pitch_shift_in_semitones=float(opts.get("semitones", 0.0)))
        seg = seg[:, :length]
        fade = max(1, int(SR * opts.get("fade_ms", 3) / 1000))
        env = np.ones(seg.shape[1], dtype=np.float32)
        f = min(fade, seg.shape[1] // 2)
        if f:
            env[:f] = np.linspace(0, 1, f)
            env[-f:] = np.minimum(env[-f:], np.linspace(1, 0, f))
        return seg * env * 10 ** (opts.get("gain_db", 0.0) / 20) * (1.0 if "vel" in opts else 1.0)

    def render(self, song, notes, dur_s):
        n = int(round(dur_s * SR))
        out = np.zeros((2, n), dtype=np.float32)
        for x in notes:
            o = x.opts
            start = int(round(song.sec(x.start) * SR))
            gate = int(round((o["gate"] if "gate" in o else song.sec(x.dur)) * SR))
            reps = int(o.get("stutter", 1))
            piece = max(1, gate // reps)
            for k in range(reps):
                v = self.voice(x.pitch - self.base, piece, o) * (x.vel / 127.0)
                s0 = start + k * piece
                if s0 >= n:
                    break
                e = min(n, s0 + v.shape[1])
                out[:, s0:e] += v[:, : e - s0]
        return out


# ---------------------------------------------------------------- breakbeat builder
def funk_break(bars=2, seed=1, swing_amt=0.3, start=0.0):
    """Live-feel funk break on the GM kit: syncopated kick, backbeat with ghost notes, 16th hats
    with open-hat lifts. Different seeds give different but repeatable variations."""
    import random
    from compose import Note, humanize, swing, GM
    rng = random.Random(seed)
    kicks = ["x.x.......x..x..", "x..x......x.....", "x.x...x...x..x.."]
    snares = ["....X..g.g..X..g", "....X.g..g..X.g.", "..g.X..g.g.gX..g"]
    hats = ["xgxgxgxgxgxgxgxo", "xgxgxgxoxgxgxgxg", "xxxgxgxxxgxgxgxo"]
    out = []
    for b in range(bars):
        rows = {"kick": rng.choice(kicks), "snare": rng.choice(snares), "hat": rng.choice(hats)}
        for name, row in rows.items():
            for i, c in enumerate(row):
                if c in ".-":
                    continue
                key = GM["open"] if c == "o" else GM[name]
                v = {"x": 100, "X": 120, "g": 42, "o": 95}[c]
                out.append(Note(start + b * 4 + i * 0.25, 0.2, key, v))
    return humanize(swing(out, swing_amt, 0.25), seed, timing_ms=7, vel=8)


def render_break(bars=2, bpm=100, seed=1, swing_amt=0.3, kit="drumkit"):
    """Render funk_break through the VCSL kit and return a Sampler sliced on 16th notes."""
    import json
    import engine
    from compose import Song
    s = Song("break", bpm=bpm, loop_bars=bars, passes=1)
    notes = funk_break(bars, seed, swing_amt)
    cat = engine.load_catalogue()
    dur = s.sec(bars * 4) + 0.5
    x = engine.plugin_render(cat[kit], engine.midi_events(s, notes), dur) * 10 ** (cat[kit]["gain_db"] / 20)
    x = x[:, : int(round(s.sec(bars * 4) * SR))]
    return Sampler(x).slice_beats(bpm, 0.25)


# ---------------------------------------------------------------- scratch
def scratch(sample, speed_points, fader_points=None, bpm=120.0, start_s=0.0, dull=True):
    """Turntable scratch. speed_points: [(beat, speed)] (1 = normal forward, -1 = backward, 0 = held);
    fader_points: [(beat, 0|1)] crossfader gate (steps, 2 ms ramps). Returns audio (2, n)."""
    x = sample.x if isinstance(sample, Sampler) else sample
    end_beat = max(p[0] for p in speed_points)
    n = int(round(end_beat * 60.0 / bpm * SR))
    tb = np.arange(n) / SR * bpm / 60.0
    sp = np.interp(tb, [p[0] for p in speed_points], [p[1] for p in speed_points])
    pos = start_s * SR + np.cumsum(sp)
    pos = np.clip(pos, 0, x.shape[1] - 2)
    y = np.stack([np.interp(pos, np.arange(x.shape[1]), c) for c in x]).astype(np.float32)
    if dull:   # slow record movement loses top end: one-pole low-pass following |speed|
        a = np.clip(np.abs(sp), 0.05, 1.5) * 0.6
        out = np.empty_like(y)
        z = np.zeros(2, dtype=np.float32)
        blk = 32
        for s0 in range(0, n, blk):
            k = float(min(a[s0], 0.99))
            for i in range(s0, min(n, s0 + blk)):
                z = z + k * (y[:, i] - z)
                out[:, i] = z
        y = out
    if fader_points:
        g = np.interp(tb, [p[0] for p in fader_points], [p[1] for p in fader_points])
        g = np.round(g)
        ramp = int(0.002 * SR)
        g = np.convolve(g, np.ones(ramp) / ramp, mode="same")
        y = y * g
    return y


def baby_scratch(beats=1.0, strokes=2, depth=1.6):
    """Forward/back strokes: speed follows a sine, forward then backward."""
    pts = []
    for i in range(strokes * 16 + 1):
        b = beats * i / (strokes * 16)
        pts.append((b, depth * np.sin(2 * np.pi * strokes * b / beats)))
    return pts


def chirp(beats=1.0, strokes=2, depth=1.6):
    """Baby scratch with the fader closed on each back stroke (cut at the turn)."""
    sp = baby_scratch(beats, strokes, depth)
    fd = []
    for i in range(strokes):
        b0 = beats * i / strokes
        fd += [(b0, 1), (b0 + beats / strokes / 2 - 1e-3, 1), (b0 + beats / strokes / 2, 0), (b0 + beats / strokes - 1e-3, 0)]
    return sp, fd


def transformer(beats=1.0, strokes=1, cuts_per_beat=8, depth=0.8):
    """Slow strokes with rapid fader taps."""
    sp = baby_scratch(beats, strokes, depth)
    fd = []
    k = int(beats * cuts_per_beat)
    for i in range(k):
        b0 = beats * i / k
        fd += [(b0, 1), (b0 + beats / k / 2 - 1e-3, 1), (b0 + beats / k / 2, 0), (b0 + beats / k - 1e-3, 0)]
    return sp, fd


class ScratchSampler(Sampler):
    """Trigger scratch moves from notes. Note.opts: move = 'baby' | 'chirp' | 'transformer',
    strokes, depth, start_s (where in the sample the needle sits)."""

    def render(self, song, notes, dur_s):
        n = int(round(dur_s * SR))
        out = np.zeros((2, n), dtype=np.float32)
        for x in notes:
            o = x.opts
            mv = o.get("move", "baby")
            if mv == "baby":
                sp, fd = baby_scratch(x.dur, o.get("strokes", 2), o.get("depth", 1.6)), None
            elif mv == "chirp":
                sp, fd = chirp(x.dur, o.get("strokes", 2), o.get("depth", 1.6))
            else:
                sp, fd = transformer(x.dur, o.get("strokes", 1), o.get("cuts", 8), o.get("depth", 0.8))
            y = scratch(self, sp, fd, song.bpm, o.get("start_s", 0.0)) * (x.vel / 127.0)
            s0 = int(round(song.sec(x.start) * SR))
            e = min(n, s0 + y.shape[1])
            if s0 < n:
                out[:, s0:e] += y[:, : e - s0]
        return out
