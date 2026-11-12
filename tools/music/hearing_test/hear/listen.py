"""Describe one rendered track bar by bar, in terms an agent can act on.

    python listen.py <audio file> --bpm 140 [--bars 17-32] [--name bass] [--beats-per-bar 4]

Everything is measured from the audio. Bar 1 starts at the start of the file."""
import argparse
import sys

import numpy as np
import soundfile as sf
import librosa

NOTE_VALUES = {"1/2": 2.0, "1/4": 1.0, "1/4T": 2 / 3, "1/8": 0.5, "1/8T": 1 / 3,
               "1/16": 0.25, "1/16T": 1 / 6, "1/32": 0.125}
BANDS7 = [("sub", 0, 60), ("bass", 60, 250), ("low mid", 250, 500), ("mid", 500, 2000),
          ("upper mid", 2000, 4000), ("presence", 4000, 8000), ("air", 8000, 24000)]
OCT = [0, 200, 400, 800, 1600, 3200, 6400, 24000]  # tone identity: pitch changes barely move these
N_FFT, HOP = 2048, 256


def db(x):
    return 10 * np.log10(np.maximum(x, 1e-12))


def _fold_explained(x, t, period, hop_s):
    nb = int(max(4, min(32, np.floor(period / hop_s))))
    idx = np.minimum((((t / period) % 1.0) * nb).astype(int), nb - 1)
    total = ((x - x.mean(axis=0)) ** 2).sum()
    if total < 1e-9:
        return 0.0
    resid = 0.0
    for b in range(nb):
        m = idx == b
        if m.any():
            resid += ((x[m] - x[m].mean(axis=0)) ** 2).sum()
    return float(1 - resid / total)


def analyse(path, bpm, beats_per_bar=4, bars=None):
    y, sr = sf.read(path, always_2d=True)
    L = y[:, 0].astype(float)
    R = y[:, 1].astype(float) if y.shape[1] > 1 else L
    mono = 0.5 * (L + R)
    side = 0.5 * (L - R)
    beat = 60.0 / bpm
    bar_s = beat * beats_per_bar
    n_bars = int(np.ceil(len(mono) / sr / bar_s - 1e-6))
    first, last = (1, n_bars) if bars is None else (max(1, bars[0]), min(n_bars, bars[1]))

    S = np.abs(librosa.stft(mono, n_fft=N_FFT, hop_length=HOP)) ** 2
    Ss = np.abs(librosa.stft(side, n_fft=N_FFT, hop_length=HOP)) ** 2
    freqs = librosa.fft_frequencies(sr=sr, n_fft=N_FFT)
    t = np.arange(S.shape[1]) * HOP / sr
    hop_s = HOP / sr
    lvl = db(S.sum(0) / (N_FFT ** 2 / 8))  # close to frame RMS in dBFS for a Hann window
    in_range = (t >= (first - 1) * bar_s) & (t < last * bar_s)
    if not in_range.any():
        raise SystemExit("no audio in that bar range")
    loud = np.percentile(lvl[in_range], 95)
    sounding = lvl > max(loud - 40, -70)

    mel_fb = librosa.filters.mel(sr=sr, n_fft=N_FFT, n_mels=24, fmin=30, fmax=min(16000, sr / 2))
    logmel = db(mel_fb @ S).T                                  # frames x 24
    logmel = np.maximum(logmel, logmel.max(axis=1, keepdims=True) - 60)
    shape = logmel - logmel.mean(axis=1, keepdims=True)        # level removed
    octp = np.stack([S[(freqs >= lo) & (freqs < hi)].sum(0) for lo, hi in zip(OCT[:-1], OCT[1:])], axis=1)
    octs = db(octp); octs = np.maximum(octs, octs.max(axis=1, keepdims=True) - 50)
    octs = octs - octs.mean(axis=1, keepdims=True)

    onset_t = librosa.onset.onset_detect(y=mono.astype(np.float32), sr=sr, hop_length=HOP, units="time", backtrack=False)

    rows = []
    for b in range(first, last + 1):
        t0, t1 = (b - 1) * bar_s, b * bar_s
        m = (t >= t0) & (t < t1)
        ms = m & sounding
        row = {"bar": b, "sounding": float(ms.sum() / max(m.sum(), 1))}
        if ms.sum() < 8:
            row["silent"] = True
            rows.append(row); continue
        P = S[:, ms].mean(axis=1)
        tot = P.sum() + 1e-20
        seg = mono[int(t0 * sr):int(t1 * sr)]
        row.update({
            "silent": False,
            "level": float(db(np.mean(seg ** 2))),
            "crest": float(20 * np.log10((np.max(np.abs(seg)) + 1e-12) / (np.sqrt(np.mean(seg ** 2)) + 1e-12))),
            "bands": [float(100 * P[(freqs >= lo) & (freqs < hi)].sum() / tot) for _, lo, hi in BANDS7],
            "bright": float((freqs * P).sum() / tot),
            "reach": float(freqs[np.where(db(P) >= db(P).max() - 40)[0].max()]),
            "tone_move": float(np.mean(np.std(shape[ms], axis=0))),
            "level_move": float(np.percentile(lvl[m], 90) - np.percentile(np.maximum(lvl[m], loud - 60), 10)),
            "hits": int(((onset_t >= t0) & (onset_t < t1)).sum()),
        })
        hi = freqs >= 250
        row["width"] = float(100 * Ss[:, ms].sum() / (S[:, ms].sum() + Ss[:, ms].sum() + 1e-20))
        row["width_hi"] = float(100 * Ss[hi][:, ms].sum() / (S[hi][:, ms].sum() + Ss[hi][:, ms].sum() + 1e-20))
        # how the movement repeats inside the bar
        if row["tone_move"] >= 1.0 or row["level_move"] >= 6.0:
            x = np.concatenate([shape[m], (np.maximum(lvl[m], loud - 60))[:, None] / 3.0], axis=1)
            sc = {nv: _fold_explained(x, t[m] - t0, beats * beat, hop_s) for nv, beats in NOTE_VALUES.items()
                  if beats * beat * 2 <= bar_s + 1e-9}
            best = max(sc.values())
            if best >= 0.5:
                ok = [nv for nv, s in sc.items() if s >= 0.9 * best]
                row["rate"] = min(ok, key=lambda k: NOTE_VALUES[k])
        # bar fingerprint for repeat detection: 16 time steps x 24 bands, with level
        steps = np.minimum(((t[m] - t0) / bar_s * 16).astype(int), 15)
        fp = np.zeros((16, 24))
        lm = np.maximum(logmel[m], loud - 60 + logmel[m] * 0)
        for s in range(16):
            if (steps == s).any():
                fp[s] = lm[steps == s].mean(axis=0)
        row["fp"] = fp
        # tone of each half beat
        tones = []
        for h in range(beats_per_bar * 2):
            mh = ms & (t >= t0 + h * beat / 2) & (t < t0 + (h + 1) * beat / 2)
            if mh.sum() >= 6:
                tones.append(octs[mh].mean(axis=0))
        row["tones"] = tones
        rows.append(row)

    # distinct tones across the range
    centres, counts = [], []
    for r in rows:
        for v in r.get("tones", []):
            d = [np.mean(np.abs(v - c)) for c in centres]
            if d and min(d) < 3.0:
                counts[int(np.argmin(d))] += 1
            else:
                centres.append(v); counts.append(1)
    total_tones = sum(counts)
    # repeated bars
    live = [r for r in rows if not r.get("silent")]
    repeats = 0
    for i, r in enumerate(live):
        if any(np.mean(np.abs(r["fp"] - q["fp"])) < 1.5 for q in live[:i]):
            repeats += 1
    return {"rows": rows, "live": live, "first": first, "last": last, "sr": sr, "stereo": y.shape[1] > 1,
            "tones": sorted(counts, reverse=True), "tone_segments": total_tones, "repeats": repeats}


def _med(live, key):
    return float(np.median([r[key] for r in live]))


def summary(a):
    """Numbers for the whole range, used for the text and for comparing tracks."""
    live = a["live"]
    if not live:
        return None
    rates = {}
    for r in live:
        rates[r.get("rate", "none")] = rates.get(r.get("rate", "none"), 0) + 1
    tones = [c for c in a["tones"] if c >= max(2, 0.02 * a["tone_segments"])]
    return {
        "bars": a["last"] - a["first"] + 1, "sounding_bars": len(live),
        "level": _med(live, "level"), "crest": _med(live, "crest"),
        "bands": [float(np.mean([r["bands"][i] for r in live])) for i in range(7)],
        "bright": _med(live, "bright"), "reach": _med(live, "reach"),
        "tone_move": _med(live, "tone_move"),
        "tone_move_lo": float(np.percentile([r["tone_move"] for r in live], 10)),
        "tone_move_hi": float(np.percentile([r["tone_move"] for r in live], 90)),
        "static_bars": int(sum(r["tone_move"] < 1.0 for r in live)),
        "level_move": _med(live, "level_move"), "hits": _med(live, "hits"),
        "width": _med(live, "width"), "width_hi": _med(live, "width_hi"),
        "rates": sorted(rates.items(), key=lambda kv: -kv[1]),
        "tones": len(tones), "top_tone_share": 100.0 * a["tones"][0] / max(a["tone_segments"], 1) if a["tones"] else 0.0,
        "tone_segments": a["tone_segments"], "repeats": a["repeats"],
    }


def text(name, a, table=True):
    s = summary(a)
    if s is None:
        return f"{name}: silent in bars {a['first']}-{a['last']}"
    L = [f"{name}: sounds in {s['sounding_bars']} of {s['bars']} bars ({a['first']}-{a['last']})"]
    L.append(f"  level {s['level']:.1f} dBFS, crest factor {s['crest']:.1f} dB")
    L.append("  energy by band, %: " + ", ".join(f"{n} {v:.0f}" for (n, _, _), v in zip(BANDS7, s["bands"]))
             + f"; brightness {s['bright']:.0f} Hz; harmonics reach {s['reach']:.0f} Hz")
    L.append(f"  tone movement inside a bar: {s['tone_move']:.1f} dB typical ({s['tone_move_lo']:.1f} to {s['tone_move_hi']:.1f}); "
             f"{s['static_bars']} of {s['sounding_bars']} bars have a tone that doesn't move")
    L.append("  movement repeats every: " + ", ".join(f"{k} ({v} bars)" for k, v in s["rates"]))
    L.append(f"  level movement inside a bar: {s['level_move']:.1f} dB; notes or hits per bar: {s['hits']:.0f}")
    L.append(f"  different tones: {s['tones']} across {s['tone_segments']} half beats; the most used tone fills {s['top_tone_share']:.0f}% of them")
    L.append(f"  bars that repeat an earlier bar exactly: {s['repeats']} of {s['sounding_bars']}")
    if a["stereo"]:
        L.append(f"  width: {s['width']:.0f}% side; above 250 Hz: {s['width_hi']:.0f}% side")
    if table:
        L.append("  bar | level | crest | tone move | level move | repeats every | hits | brightness | reach")
        for r in a["rows"]:
            if r.get("silent"):
                L.append(f"  {r['bar']:>3} | silent")
            else:
                L.append(f"  {r['bar']:>3} | {r['level']:5.1f} | {r['crest']:4.1f} | {r['tone_move']:4.1f} | {r['level_move']:4.1f} | "
                         f"{r.get('rate', '-'):>5} | {r['hits']:>2} | {r['bright']:5.0f} | {r['reach']:5.0f}")
    return "\n".join(L)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("audio")
    ap.add_argument("--bpm", type=float, required=True)
    ap.add_argument("--bars")
    ap.add_argument("--name")
    ap.add_argument("--beats-per-bar", type=int, default=4)
    ap.add_argument("--no-table", action="store_true")
    a = ap.parse_args()
    bars = tuple(int(v) for v in a.bars.split("-")) if a.bars else None
    res = analyse(a.audio, a.bpm, a.beats_per_bar, bars)
    print(text(a.name or a.audio, res, table=not a.no_table))


if __name__ == "__main__":
    sys.exit(main())
