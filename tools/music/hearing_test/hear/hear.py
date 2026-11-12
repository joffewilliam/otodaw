"""Look at a sound, and put your own sound next to a real one.

    python hear.py real
    python hear.py look <wav file or real name> [--bpm 140] [--bars 1-4] [--out <folder>]
    python hear.py against <your wav file> <real name> --bpm 140 [--bars 1-4] [--out <folder>]

real     lists the real sounds and drops kept in ../real_audio (hear_admin/make_real.py puts them there).
look     writes a spectrogram picture and prints a description. Open the picture file it names.
against  writes one picture with the real sound on top and yours under it, and prints the differences.

A wav file needs --bpm. Bar 1 starts at the start of the file. A picture shows at most 4 bars."""
import argparse
import json
import os
import sys
import tempfile

import numpy as np
import soundfile as sf
import librosa
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import listen  # noqa: E402
import reference  # noqa: E402

LIB = os.path.join(os.path.dirname(HERE), "real_audio")
N_MELS, FMIN, FMAX = 128, 30.0, 16000.0
NOTES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]


def library():
    p = os.path.join(LIB, "index.json")
    if not os.path.isfile(p):
        return {}
    with open(p, encoding="utf-8") as fh:
        return json.load(fh)


def load(arg, bpm):
    """(audio, sample rate, bpm, label) for a wav file or a real name."""
    lib = library()
    if arg in lib:
        y, sr = sf.read(os.path.join(LIB, lib[arg]["file"]), always_2d=True)
        return y, sr, float(lib[arg]["bpm"]), f'real "{arg}"'
    if not os.path.isfile(arg):
        raise SystemExit(f"{arg} is not a file or a real name. Real names: {', '.join(lib) or 'none'}")
    if bpm is None:
        raise SystemExit("--bpm is needed for a wav file")
    y, sr = sf.read(arg, always_2d=True)
    return y, sr, float(bpm), os.path.basename(arg)


def cut(y, sr, bpm, bars):
    """The bars asked for, or the bars that sound from the first one on."""
    bar = 4 * 60.0 / bpm * sr
    n = max(1, int(np.ceil(len(y) / bar - 0.01)))        # a sliver of a bar at the end isn't a bar
    if bars:
        a, b = max(1, bars[0]), min(n, bars[1])
    else:
        lv = [10 * np.log10(np.mean(y[int(i * bar):int((i + 1) * bar)] ** 2) + 1e-12) for i in range(n)]
        live = [i + 1 for i, v in enumerate(lv) if v > max(lv) - 30]
        a, b = (live[0], n) if live else (1, n)
    return y[int(round((a - 1) * bar)):int(round(b * bar))], a, b


def mel_db(mono, sr):
    S = librosa.feature.melspectrogram(y=mono.astype(np.float32), sr=sr, n_fft=2048, hop_length=256, n_mels=N_MELS,
                                       fmin=FMIN, fmax=min(FMAX, sr / 2))
    return 10 * np.log10(S + 1e-10)


def _mel_pos(hz):
    m = librosa.hz_to_mel(np.asarray(hz, float)); lo, hi = librosa.hz_to_mel(FMIN), librosa.hz_to_mel(FMAX)
    return (m - lo) / (hi - lo) * N_MELS


def beats_of(y, sr, bpm):
    return min(16.0, round(len(y) / sr * bpm / 60.0, 2))


def draw(ax, y, sr, bpm, title, top=None, width=None):
    """Spectrogram of up to 4 bars on a beat axis. Returns the top level used, so two pictures can share it."""
    beats = beats_of(y, sr, bpm)
    seg = y[: int(round(beats * 60.0 / bpm * sr))].mean(axis=1)
    seg = seg / (np.sqrt(np.mean(seg ** 2)) + 1e-12) * 0.1          # same loudness for every picture
    D = mel_db(seg, sr)
    top = D.max() if top is None else top
    ax.imshow(D, origin="lower", aspect="auto", extent=[0, beats, 0, N_MELS], vmin=top - 70, vmax=top, cmap="magma")
    for b in range(int(np.ceil(beats)) + 1):
        ax.axvline(b, color="w", lw=0.9 if b % 4 == 0 else 0.3, alpha=0.7 if b % 4 == 0 else 0.4)
    ticks = [100, 500, 1000, 2000, 5000, 10000]
    ax.set_yticks(_mel_pos(ticks)); ax.set_yticklabels([str(t) if t < 1000 else f"{t // 1000}k" for t in ticks])
    ax.axhline(float(_mel_pos(2000)), color="c", lw=0.7, ls="--")
    width = width or beats
    ax.set_facecolor("black")
    ax.set_xticks(range(0, int(np.ceil(width)) + 1)); ax.set_xlim(0, width)
    ax.set_ylabel("Hz"); ax.set_title(title, fontsize=10, loc="left")
    return top


def held_spectrum(y, sr):
    """What sounds between hits: the middle level of each band over time, against its loudest band."""
    D = mel_db(y.mean(axis=1), sr)
    lv = D.max(axis=0)
    med = np.median(D[:, lv > lv.max() - 30], axis=1)
    return librosa.mel_frequencies(n_mels=N_MELS, fmin=FMIN, fmax=min(FMAX, sr / 2)), med - med.max()


def steps(y, sr, bpm):
    """Tone of each sixteenth note: 24 bands with the level taken out. Rows are steps."""
    mono = y.mean(axis=1)
    S = np.abs(librosa.stft(mono.astype(np.float32), n_fft=2048, hop_length=256)) ** 2
    fb = librosa.filters.mel(sr=sr, n_fft=2048, n_mels=24, fmin=FMIN, fmax=min(FMAX, sr / 2))
    t = np.arange(S.shape[1]) * 256 / sr
    step = 60.0 / bpm / 4
    n = int(round(len(mono) / sr / step))
    rows, level = [], []
    for i in range(n):
        m = (t >= i * step) & (t < (i + 1) * step)
        p = (fb @ S[:, m]).mean(axis=1) if m.any() else np.zeros(24)
        d = 10 * np.log10(p + 1e-12)
        level.append(d.max())
        d = np.maximum(d, d.max() - 50)
        rows.append(d - d.mean())
    return np.array(rows), np.array(level)


def pitch_line(y, sr, bpm):
    """The lowest pitch heard in each half beat, as note names. A guess on noisy or distorted sounds."""
    mono = y[: int(8 * 4 * 60.0 / bpm * sr)].mean(axis=1).astype(np.float32)
    if sr > 22050:
        mono, sr = librosa.resample(mono, orig_sr=sr, target_sr=22050), 22050
    f0, voiced, _ = librosa.pyin(mono, fmin=27.5, fmax=440.0, sr=sr, frame_length=4096, hop_length=512)
    t = np.arange(len(f0)) * 512 / sr
    half = 60.0 / bpm / 2
    out = []
    for i in range(int(round(len(mono) / sr / half))):
        v = f0[(t >= i * half) & (t < (i + 1) * half) & voiced]
        v = v[~np.isnan(v)]
        if len(v) < 2:
            out.append("-")
        else:
            midi = int(round(float(librosa.hz_to_midi(np.median(v)))))
            out.append(f"{NOTES[midi % 12]}{midi // 12 - 1}")
    return " ".join(("| " if i and i % 8 == 0 else "") + n for i, n in enumerate(out))


def out_path(folder, name):
    folder = folder or os.path.join(tempfile.gettempdir(), "hear")
    os.makedirs(folder, exist_ok=True)
    return os.path.join(folder, name)


def look(arg, bpm=None, bars=None, out=None):
    y, sr, bpm, label = load(arg, bpm)
    seg, a, b = cut(y, sr, bpm, bars)
    shown = min(b, a + 3)
    fig, (ax, sx) = plt.subplots(1, 2, figsize=(13, 4.2), dpi=90, gridspec_kw={"width_ratios": [4, 1]})
    draw(ax, seg, sr, bpm, f"{label}, bars {a}-{shown}, {bpm:g} BPM. Across: beats. Dashed line: 2 kHz")
    f, h = held_spectrum(seg, sr)
    sx.plot(h, _mel_pos(f), color="k"); sx.set_ylim(0, N_MELS); sx.set_xlim(-70, 3); sx.set_yticks([])
    sx.axhline(float(_mel_pos(2000)), color="c", lw=0.7, ls="--"); sx.set_xlabel("dB"); sx.set_title("held sound", fontsize=10)
    fig.tight_layout()
    p = out_path(out, f"look_{os.path.splitext(os.path.basename(arg))[0].replace(' ', '_')}_{a}-{shown}.png")
    fig.savefig(p); plt.close(fig)
    res = listen.analyse_audio(seg, sr, bpm)
    L = [f"picture: {p}", listen.text(f"{label}, bars {a}-{b}", res, table=(b - a) < 16).replace("(1-", f"(counted from bar {a}: 1-")]
    L.append("  lowest pitch by half beat (a guess on noisy sounds): " + pitch_line(seg, sr, bpm))
    return "\n".join(L)


def against(mine, real, bpm=None, bars=None, out=None):
    lib = library()
    if real not in lib:
        raise SystemExit(f"{real} is not a real name. Real names: {', '.join(lib) or 'none'}")
    ry, rsr, rbpm, rlabel = load(real, None)
    my, msr, mbpm, mlabel = load(mine, bpm)
    mseg, a, b = cut(my, msr, mbpm, bars)
    rseg, ra, rb = cut(ry, rsr, rbpm, None)
    n = min(b - a + 1, rb - ra + 1)                                  # the same number of bars from each
    rseg = rseg[: int(round(n * 4 * 60.0 / rbpm * rsr))]
    mseg = mseg[: int(round(n * 4 * 60.0 / mbpm * msr))]
    fig = plt.figure(figsize=(13, 7.4), dpi=90)
    gs = fig.add_gridspec(2, 2, width_ratios=[4, 1.3])
    width = max(beats_of(rseg, rsr, rbpm), beats_of(mseg, msr, mbpm))     # one beat is as wide in both
    top = draw(fig.add_subplot(gs[0, 0]), rseg, rsr, rbpm, f"{rlabel}, {rbpm:g} BPM. Across: beats. Dashed line: 2 kHz", None, width)
    draw(fig.add_subplot(gs[1, 0]), mseg, msr, mbpm, f"yours: {mlabel}, bars {a}-{min(b, a + 3)}, {mbpm:g} BPM", top, width)
    sx = fig.add_subplot(gs[:, 1])
    rf, rh = held_spectrum(rseg, rsr); mf, mh = held_spectrum(mseg, msr)
    sx.plot(rf, rh, color="tab:green", label="real"); sx.plot(mf, mh, color="tab:red", label="yours")
    sx.set_xscale("log"); sx.set_xlim(FMIN, FMAX); sx.set_ylim(-80, 3); sx.axvline(2000, color="c", lw=0.7, ls="--")
    sx.set_xlabel("Hz"); sx.set_ylabel("dB under the loudest band"); sx.set_title("held sound", fontsize=10); sx.legend()
    fig.tight_layout()
    p = out_path(out, f"against_{real.replace(' ', '_')}_{os.path.splitext(os.path.basename(mine))[0].replace(' ', '_')}_{a}-{b}.png")
    fig.savefig(p); plt.close(fig)

    rs, _ = steps(rseg, rsr, rbpm); ms, _ = steps(mseg, msr, mbpm)
    k = min(len(rs), len(ms))
    tone = float(np.mean(np.abs(rs[:k].mean(axis=0) - ms[:k].mean(axis=0))))
    over_time = float(np.mean(np.abs(rs[:k] - ms[:k])))
    R = reference.flat(listen.summary(listen.analyse_audio(rseg, rsr, rbpm)))
    M = reference.flat(listen.summary(listen.analyse_audio(mseg, msr, mbpm)))
    rows = []
    for key, name, unit, floor in reference.MEASURES:
        if key in R and key in M and abs(M[key] - R[key]) > floor:
            rows.append((abs(M[key] - R[key]) / floor, f"  {name}: yours {reference._num(M[key], unit)}; real {reference._num(R[key], unit)}"))
    rows.sort(reverse=True)
    L = [f"picture: {p}",
         f"compared: {n} {'bar' if n == 1 else 'bars'} of each (yours from bar {a})",
         f"average tone difference: {tone:.1f} dB (0 = the same tone on average)",
         f"difference over time: {over_time:.1f} dB (sixteenth note by sixteenth note; only means something when both play the same rhythm)",
         "differences, largest first:" if rows else "no measured difference stands out"]
    L += [r for _, r in rows]
    L.append("  lowest pitch by half beat, real:  " + pitch_line(rseg, rsr, rbpm))
    L.append("  lowest pitch by half beat, yours: " + pitch_line(mseg, msr, mbpm))
    return "\n".join(L)


def real_list():
    lib = library()
    if not lib:
        return "no real sounds are set up"
    L = ["real sounds and drops (use the name with look or against):"]
    for name, e in lib.items():
        L.append(f"  {name}: {e['kind']}, {e['bpm']:g} BPM, {e['bars']} {'bar' if e['bars'] == 1 else 'bars'}. {e.get('note', '')}".rstrip())
    return "\n".join(L)


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("real")
    for name in ("look", "against"):
        p = sub.add_parser(name)
        p.add_argument("audio")
        if name == "against":
            p.add_argument("real")
        p.add_argument("--bpm", type=float)
        p.add_argument("--bars")
        p.add_argument("--out")
    a = ap.parse_args()
    if a.cmd == "real":
        print(real_list()); return
    bars = tuple(int(v) for v in a.bars.split("-")) if a.bars else None
    if bars and len(bars) == 1:
        bars = (bars[0], bars[0])
    print(look(a.audio, a.bpm, bars, a.out) if a.cmd == "look" else against(a.audio, a.real, a.bpm, bars, a.out))


if __name__ == "__main__":
    sys.exit(main())
