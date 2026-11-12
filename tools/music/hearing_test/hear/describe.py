"""Turn audio into text an agent can compare. Everything here is computed from
the audio alone; nothing reads the synth parameters."""
import numpy as np
import librosa
from scipy.signal import welch, find_peaks, lfilter
from scipy.ndimage import gaussian_filter1d

from synth import SR, BPM, NOTE_VALUES

NOTE_NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]
BANDS7 = [("sub", 0, 60), ("bass", 60, 250), ("low mid", 250, 500), ("mid", 500, 2000),
          ("upper mid", 2000, 4000), ("presence", 4000, 8000), ("air", 8000, 20000)]


def db(x):
    return 10 * np.log10(np.maximum(x, 1e-12))


# ---------- what otodaw's `levels` prints today ----------

def _k_weight(y, sr):
    def biquad(b, a, x):
        return lfilter(np.array(b) / a[0], np.array(a) / a[0], x)
    # high shelf
    f0, G, Q = 1681.974450955533, 3.999843853973347, 0.7071752369554196
    K = np.tan(np.pi * f0 / sr); Vh = 10 ** (G / 20); Vb = Vh ** 0.4996667741545416
    a0 = 1 + K / Q + K * K
    y = biquad([(Vh + Vb * K / Q + K * K) / a0, 2 * (K * K - Vh) / a0, (Vh - Vb * K / Q + K * K) / a0],
               [1.0, 2 * (K * K - 1) / a0, (1 - K / Q + K * K) / a0], y)
    # high pass
    f0, Q = 38.13547087602444, 0.5003270373238773
    K = np.tan(np.pi * f0 / sr)
    a0 = 1 + K / Q + K * K
    return biquad([1.0, -2.0, 1.0], [1.0, 2 * (K * K - 1) / a0, (1 - K / Q + K * K) / a0], y)


def band_shares(y, sr, bands=BANDS7):
    f, p = welch(y, sr, nperseg=4096)
    tot = p.sum() + 1e-20
    return [(name, 100 * p[(f >= lo) & (f < hi)].sum() / tot) for name, lo, hi in bands]


def levels_text(label, y, sr=SR):
    peak = 20 * np.log10(np.max(np.abs(y)) + 1e-12)
    rms = 10 * np.log10(np.mean(y ** 2) + 1e-12)
    lufs = -0.691 + 10 * np.log10(np.mean(_k_weight(y.astype(float), sr) ** 2) + 1e-12)
    bands = ", ".join(f"{n} {s:.0f}" for n, s in band_shares(y, sr))
    return (f"{label}: peak {peak:.1f} dBFS, {lufs:.1f} LUFS, rms {rms:.1f} dB, "
            f"width 0% (correlation 1.00), no clipping\n  energy by band, %: {bands}")


# ---------- the description ----------

def note_name(f):
    m = 69 + 12 * np.log2(f / 440.0)
    r = int(round(m))
    return f"{NOTE_NAMES[r % 12]}{r // 12 - 1}", r, 100 * (m - r)


def _fold(x, times, period, nb):
    """Mean of x per phase bin when time is folded at `period`. x is (frames, dims)."""
    ph = (times / period) % 1.0
    idx = np.minimum((ph * nb).astype(int), nb - 1)
    means = np.zeros((nb, x.shape[1]))
    counts = np.zeros(nb)
    for b in range(nb):
        m = idx == b
        counts[b] = m.sum()
        if counts[b]:
            means[b] = x[m].mean(axis=0)
    return means, idx, counts


def _explained(x, times, period, hop_s):
    nb = int(max(4, min(32, np.floor(period / hop_s))))
    means, idx, counts = _fold(x, times, period, nb)
    total = ((x - x.mean(axis=0)) ** 2).sum()
    if total < 1e-9:
        return 0.0
    resid = ((x - means[idx]) ** 2).sum()
    return float(1 - resid / total)


SHAPES = {
    "sine": lambda p: 0.5 - 0.5 * np.cos(2 * np.pi * p),
    "tri": lambda p: 1 - np.abs(2 * p - 1),
    "saw_up": lambda p: p,
    "saw_down": lambda p: 1 - p,
    "square": lambda p: (p < 0.5).astype(float),
}


def _shape_match(cycle):
    n = len(cycle)
    c = (cycle - cycle.min()) / (np.ptp(cycle) + 1e-12)
    p = (np.arange(n) + 0.5) / n
    out = []
    for name, fn in SHAPES.items():
        t = fn(p)
        best = max(np.corrcoef(c, np.roll(t, s))[0, 1] for s in range(n))
        out.append((best, name))
    out.sort(reverse=True)
    return out


def _harm_env(P, freqs, f0, fmax=14000.0):
    """Level of each harmonic, with every harmonic lifted to its upper neighbour
    so a spectrum with only odd harmonics still gives a smooth outline."""
    K = int(fmax // f0)
    hf = np.arange(1, K + 1) * f0
    H = np.empty(K)
    for k in range(1, K + 1):
        m = (freqs > (k - 0.5) * f0) & (freqs < (k + 0.5) * f0)
        H[k - 1] = P[m].max() if m.any() else 1e-14
    Hd = db(H)
    return hf, np.maximum(Hd, np.r_[Hd[1:], Hd[-1]])


def _knee(hf, env):
    """Frequency where the outline starts to fall steeply (a low-pass cutoff), or None."""
    m = (env > env.max() - 70) & (hf > hf[0] * 1.5)
    x = np.log2(hf[m]); yv = env[m]; n = len(x)
    if n < 14:
        return None
    best = None
    for j in range(3, n - 6):
        c1 = np.polyfit(x[:j], yv[:j], 1); c2 = np.polyfit(x[j:], yv[j:], 1)
        sse = ((np.polyval(c1, x[:j]) - yv[:j]) ** 2).sum() + ((np.polyval(c2, x[j:]) - yv[j:]) ** 2).sum()
        if best is None or sse < best[0]:
            best = (sse, 2 ** x[j], c1[0], c2[0])
    if best is None or best[3] > best[2] - 5 or best[3] > -10:
        return None
    return float(best[1])


def _reach(hf, env, drop=40.0):
    return float(hf[np.where(env >= env.max() - drop)[0].max()])


def _outline_peaks(hf, env, lo=150.0, hi=7000.0, max_peaks=3):
    idx, props = find_peaks(env, prominence=4.0)
    keep = [(props["prominences"][i], hf[j]) for i, j in enumerate(idx) if lo <= hf[j] <= hi]
    keep.sort(reverse=True)
    return [(f, pr) for pr, f in keep[:max_peaks]]


def describe(y, sr=SR, bpm=BPM):
    y = y.astype(float)
    d = {}

    # pitch
    f0s = librosa.yin(y, fmin=25, fmax=250, sr=sr, frame_length=4096)
    f0 = float(np.median(f0s))
    f, p = welch(y, sr, nperseg=32768, noverlap=32768 - 4096)
    # refine f0 on the long spectrum using the first strong harmonics
    cands = []
    for k in range(1, 9):
        m = (f > k * f0 * 0.96) & (f < k * f0 * 1.04)
        if m.any():
            j = np.argmax(p[m]); cands.append((p[m][j], f[m][j] / k))
    if cands:
        w = np.array([c[0] for c in cands]); v = np.array([c[1] for c in cands])
        f0 = float((w * v).sum() / w.sum())
    name, midi, cents = note_name(f0)
    d["pitch"] = (f0, name, midi, cents)

    # harmonics on the long-term spectrum
    K = int(min(48, 14000 // f0))
    A = np.zeros(K)
    harm_mask = np.zeros_like(f, bool)
    for k in range(1, K + 1):
        m = (f > k * f0 * 0.97) & (f < k * f0 * 1.03)
        harm_mask |= m
        A[k - 1] = p[m].sum() if m.any() else 1e-20
    Adb = db(A)
    total = p.sum()
    d["fundamental_db"] = float(db(A[0] / total))
    strong = Adb > Adb.max() - 60
    ks = np.arange(1, K + 1)
    odd = Adb[(ks % 2 == 1) & (ks >= 3) & (ks <= 15)]
    even = Adb[(ks % 2 == 0) & (ks >= 2) & (ks <= 14)]
    d["odd_minus_even_db"] = float(odd.mean() - even.mean())
    sel = strong & (ks <= 32)
    if sel.sum() >= 4:
        coef = np.polyfit(np.log2(ks[sel]), Adb[sel], 1)
        d["slope_db_per_oct"] = float(coef[0])
        d["irregularity_db"] = float(np.std(Adb[sel] - np.polyval(coef, np.log2(ks[sel]))))
    else:
        d["slope_db_per_oct"] = float("nan"); d["irregularity_db"] = float("nan")
    rng = (f > 1.5 * f0) & (f < 6000)
    d["between_harmonics_db"] = float(db(p[rng & ~harm_mask].sum() / (p[rng].sum() + 1e-20)))
    # trajectories
    n_fft, hop = 2048, 256
    S = np.abs(librosa.stft(y, n_fft=n_fft, hop_length=hop)) ** 2
    freqs = librosa.fft_frequencies(sr=sr, n_fft=n_fft)
    times = librosa.frames_to_time(np.arange(S.shape[1]), sr=sr, hop_length=hop)
    edge = (times > 0.03) & (times < times[-1] - 0.03)
    S = S[:, edge]; times = times[edge]
    above = freqs > 1.5 * f0
    cent = (freqs[above, None] * S[above]).sum(0) / (S[above].sum(0) + 1e-20)
    cum = np.cumsum(S, axis=0) / (S.sum(0) + 1e-20)
    roll = freqs[np.argmax(cum >= 0.85, axis=0)]
    lvl = db(S.sum(0)); lvl = lvl - lvl.mean()
    mel = librosa.feature.melspectrogram(S=S, sr=sr, n_mels=48, fmin=30, fmax=12000)
    logmel = db(mel).T  # frames x bands
    d["brightness_hz"] = (float(np.percentile(cent, 5)), float(np.percentile(cent, 95)))
    d["rolloff_hz"] = (float(np.percentile(roll, 5)), float(np.percentile(roll, 95)))
    d["level_swing_db"] = float(np.percentile(lvl, 95) - np.percentile(lvl, 5))
    d["crest_db"] = float(20 * np.log10(np.max(np.abs(y)) / np.sqrt(np.mean(y ** 2))))
    d["bands"] = band_shares(y, sr)

    # tempo-synced movement: fold the spectrum over time at each note value
    hop_s = hop / sr
    beat = 60.0 / bpm
    scores = {nv: _explained(logmel, times, beats * beat, hop_s) for nv, beats in NOTE_VALUES.items()}
    best = max(scores.values())
    moving = float(np.mean(np.std(logmel, axis=0)))
    d["movement_db"] = moving
    if moving < 0.5 or best < 0.3:
        d["rate"] = None
        period = 2.0 * beat
    else:
        ok = [nv for nv, s in scores.items() if s >= 0.92 * best]
        nv = min(ok, key=lambda k: NOTE_VALUES[k])
        d["rate"] = (nv, scores[nv])
        period = NOTE_VALUES[nv] * beat
    d["rate_scores"] = scores
    # movement that does not repeat with the cycle (beating between detuned voices)
    means, idx, _ = _fold(logmel, times, period, int(max(4, min(32, period // hop_s))))
    d["unsynced_db"] = float(np.sqrt(np.mean((logmel - means[idx]) ** 2)))

    # one average cycle in 8 steps
    nb = 8
    table = []
    ph = (times / period) % 1.0
    bidx = np.minimum((ph * nb).astype(int), nb - 1)
    cyc_bright = np.zeros(nb)
    for b in range(nb):
        m = bidx == b
        if not m.any():
            table.append(None); continue
        P = S[:, m].mean(axis=1)
        c = float((freqs[above] * P[above]).sum() / (P[above].sum() + 1e-20))
        hf, env = _harm_env(P, freqs, f0)
        cyc_bright[b] = np.log(c)
        table.append({"level": float(lvl[m].mean()), "bright": c, "knee": _knee(hf, env),
                      "reach": _reach(hf, env), "peaks": _outline_peaks(hf, env)})
    d["cycle"] = table
    fine, _, cnt = _fold(np.log(cent)[:, None], times, period, int(max(8, min(32, period // hop_s))))
    fine = fine[:, 0]
    if d["rate"] is not None and np.ptp(fine) > 0.05:
        d["shape"] = _shape_match(fine)
        d["cycle_starts"] = "bright" if fine[0] > (fine.max() + fine.min()) / 2 else "dark"
    else:
        d["shape"] = None; d["cycle_starts"] = None
    return d


def _fmt_hz(x):
    return f"{x:.0f} Hz"


def _peaks(pk):
    return ", ".join(f"{f:.0f} ({pr:.0f} dB)" for f, pr in pk) if pk else "none"


def describe_text(d):
    f0, name, midi, cents = d["pitch"]
    L = []
    L.append(f"pitch: {name} (MIDI {midi}, {cents:+.0f} cents), fundamental {f0:.1f} Hz, fundamental holds {d['fundamental_db']:.1f} dB of the total level")
    L.append(f"harmonics (long average): odd minus even {d['odd_minus_even_db']:+.1f} dB, slope {d['slope_db_per_oct']:.1f} dB per octave, "
             f"unevenness {d['irregularity_db']:.1f} dB, energy between harmonics {d['between_harmonics_db']:.1f} dB")
    if d["rate"] is None:
        L.append(f"movement: none that repeats with the tempo (spectrum moves {d['movement_db']:.1f} dB over time)")
    else:
        nv, sc = d["rate"]
        sh = d["shape"]
        shape = f"; shape closest to {sh[0][1]} ({sh[0][0]:.2f}), then {sh[1][1]} ({sh[1][0]:.2f}); each cycle starts {d['cycle_starts']}" if sh else ""
        L.append(f"movement: repeats every {nv} note ({sc * 100:.0f}% of the movement repeats at that length); spectrum moves {d['movement_db']:.1f} dB over time{shape}")
    L.append(f"movement that doesn't repeat with the cycle: {d['unsynced_db']:.2f} dB")
    L.append(f"brightness (centroid of everything above the fundamental): {d['brightness_hz'][0]:.0f} to {d['brightness_hz'][1]:.0f} Hz")
    ks = [r["knee"] for r in d["cycle"] if r and r["knee"]]
    rs = [r["reach"] for r in d["cycle"] if r]
    L.append((f"steep falloff starts (estimated low-pass cutoff): {min(ks):.0f} to {max(ks):.0f} Hz across the cycle" if ks else
              "steep falloff: no clear cutoff found") + f"; harmonics reach (within 40 dB of the strongest): {min(rs):.0f} to {max(rs):.0f} Hz")
    L.append(f"level swing {d['level_swing_db']:.1f} dB, crest factor {d['crest_db']:.1f} dB")
    L.append("energy by band, %: " + ", ".join(f"{n} {s:.0f}" for n, s in d["bands"]))
    L.append("one average cycle in 8 steps (level dB | centroid Hz | falloff starts Hz | reach Hz | peaks in the harmonic outline, Hz with height):")
    for i, row in enumerate(d["cycle"]):
        if row:
            kn = f"{row['knee']:5.0f}" if row["knee"] else "    -"
            L.append(f"  {i + 1}: {row['level']:+5.1f} | {row['bright']:5.0f} | {kn} | {row['reach']:5.0f} | {_peaks(row['peaks'])}")
    return "\n".join(L)


def diff_text(t, a):
    """Rank the measured differences between target t and attempt a, biggest first."""
    rows = []

    def add(label, tv, av, scale, fmt="{:.1f}", unit="", log=False):
        if tv is None or av is None or np.isnan(tv) or np.isnan(av):
            return
        size = abs(np.log2(av / tv)) / scale if log else abs(av - tv) / scale
        if log:
            delta = f"yours is {abs(np.log2(av / tv)):.2f} octaves {'higher' if av > tv else 'lower'}"
        else:
            delta = f"yours is {fmt.format(abs(av - tv))}{unit} {'higher' if av > tv else 'lower'}"
        rows.append((size, f"{label}: target {fmt.format(tv)}{unit}, yours {fmt.format(av)}{unit} ({delta})"))

    add("pitch (MIDI note)", t["pitch"][2] + t["pitch"][3] / 100, a["pitch"][2] + a["pitch"][3] / 100, 0.3, "{:.2f}")
    add("fundamental share of level", t["fundamental_db"], a["fundamental_db"], 3.0, unit=" dB")
    add("odd minus even harmonics", t["odd_minus_even_db"], a["odd_minus_even_db"], 4.0, unit=" dB")
    add("harmonic slope", t["slope_db_per_oct"], a["slope_db_per_oct"], 3.0, unit=" dB/oct")
    add("harmonic unevenness", t["irregularity_db"], a["irregularity_db"], 3.0, unit=" dB")
    add("energy between harmonics", t["between_harmonics_db"], a["between_harmonics_db"], 5.0, unit=" dB")
    add("movement that doesn't repeat", t["unsynced_db"], a["unsynced_db"], 0.5, "{:.2f}", " dB")
    add("amount of movement", t["movement_db"], a["movement_db"], 1.5, unit=" dB")
    add("darkest brightness", t["brightness_hz"][0], a["brightness_hz"][0], 0.25, "{:.0f}", " Hz", log=True)
    add("brightest brightness", t["brightness_hz"][1], a["brightness_hz"][1], 0.25, "{:.0f}", " Hz", log=True)
    def rng(d, key):
        v = [r[key] for r in d["cycle"] if r and r[key]]
        return (min(v), max(v)) if v else (None, None)
    for key, lab in (("knee", "falloff start"), ("reach", "harmonic reach")):
        (tl, th), (al, ah) = rng(t, key), rng(a, key)
        if tl and al:
            add(f"lowest {lab}", tl, al, 0.3, "{:.0f}", " Hz", log=True)
            add(f"highest {lab}", th, ah, 0.3, "{:.0f}", " Hz", log=True)
        elif bool(tl) != bool(al):
            rows.append((2.5, f"{lab}: target {'has' if tl else 'has no'} clear value, yours {'has' if al else 'has none'}"))
    add("level swing", t["level_swing_db"], a["level_swing_db"], 2.0, unit=" dB")
    add("crest factor", t["crest_db"], a["crest_db"], 1.5, unit=" dB")
    for (n, ts), (_, as_) in zip(t["bands"], a["bands"]):
        add(f"{n} band share", ts, as_, 8.0, "{:.0f}", "%")
    tr = t["rate"][0] if t["rate"] else "none"
    ar = a["rate"][0] if a["rate"] else "none"
    if tr != ar:
        rows.append((9.0, f"movement rate: target repeats every {tr}, yours every {ar}"))
    if t["shape"] and a["shape"]:
        if t["shape"][0][1] != a["shape"][0][1]:
            rows.append((2.0, f"movement shape: target closest to {t['shape'][0][1]}, yours closest to {a['shape'][0][1]}"))
        if t["cycle_starts"] != a["cycle_starts"]:
            rows.append((3.0, f"cycle start: target starts {t['cycle_starts']}, yours starts {a['cycle_starts']}"))
    rows.sort(reverse=True)
    out = ["differences, biggest first:"]
    out += [f"  {i + 1}. {r[1]}" for i, r in enumerate(rows) if r[0] >= 0.5][:14]
    if len(out) == 1:
        out.append("  none above the reporting limit")
    return "\n".join(out)
