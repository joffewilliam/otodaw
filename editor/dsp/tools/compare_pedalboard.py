"""Compare the Rust effects (editor/dsp) with the Python effects in tools/music/daw/fx.py, which run on
Pedalboard (JUCE), on a drum loop and a bass note from the sample libraries.

For each setting the same spec string goes through `fx.parse(spec).process(...)` and through the
Rust `render` example. Latency of the Rust effect is taken out, both get a 3 s tail. Measured:

  level   RMS difference over the whole file (ours - reference, dB)
  lufs    integrated loudness difference (BS.1770, pyloudnorm), dB
  peak    sample peak difference, dB
  band    octave band levels (31 Hz - 16 kHz, Welch spectrum of the mono sum): the largest and the
          mean absolute difference over the bands that are within 50 dB of the loudest band, dB
  null    RMS of (ours - reference) relative to the reference RMS, dB (-60 and below: same waveform;
          around 0 or above: the waveforms are unrelated, as for filters with a different phase)

Run (from the repo root, with the project's Python that has pedalboard installed):

    cargo build --release -p music-dsp --example render          (in editor/)
    python editor/dsp/tools/compare_pedalboard.py [out.md] [--only=filter]
"""
from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
import pyloudnorm as pyln
import soundfile as sf
from scipy.signal import resample_poly, welch

HERE = Path(__file__).resolve()
REPO = HERE.parents[3]
sys.path.insert(0, str(REPO / "tools" / "music"))
from daw import fx  # noqa: E402

SR = 48000
LIBS = Path(r"D:/New folder/tools/music/libs")
RENDER = REPO / "editor" / "target" / "release" / "examples" / "render.exe"
SOURCES = {
    "drums": (LIBS / "edmprod" / "edm_starter" / "1. Samples" / "1. Drums" / "Lofi Drum Loop 150.wav", 150.0),
    "bass": (LIBS / "big_little_bass" / "karoryfer.big-little-bass-main" / "Samples" / "big_little_pluck_a2_f_rr1.wav", 120.0),
}

# one entry per setting; "|" chains effects
SETTINGS = [
    "eq lowcut 80Hz slope=24",
    "eq highcut 8kHz slope=12",
    "eq bell 3kHz 3dB q=2",
    "eq bell 200Hz -6dB q=1",
    "eq lowshelf 120Hz 3dB",
    "eq highshelf 8kHz -6dB",
    "comp",
    "comp threshold=-30dB ratio=10x attack=1ms release=50ms knee=0dB makeup=3dB",
    "comp threshold=-12dB ratio=2x attack=20ms release=300ms knee=12dB",
    "clip 6dB",
    "sat 6dB",
    "sat 18dB mix=50%",
    "drive 12dB",
    "ott 50%",
    "ott 100%",
    "filter lp 1kHz",
    "filter lp 1kHz res=0.3",
    "filter lp 300Hz res=0.4",
    "filter lp 4kHz res=0.2",
    "filter lp 8kHz",
    "filter hp 200Hz",
    "filter hp 800Hz res=0.3",
    "filter hp12 150Hz",
    "filter bp 800Hz",
    "filter bp 2kHz res=0.2",
    "filter bp12 500Hz",
    "filter lp12 2kHz res=0.2",
    "filter lp12 800Hz res=0.4",
    "filter hp12 3kHz res=0.1",
    "chorus",
    "chorus rate=2Hz depth=60% delay=12ms mix=40%",
    "width 1.3",
    "width 0",
    "delay 1/8",
    "delay 1/4 feedback=50% wet=40%",
    "reverb",
    "reverb size=80% wet=40% damping=30%",
    "gate -35dB",
    "crush 8",
    "crush 12 rate=12kHz",
    "gain 6dB",
    "transient 4dB",
    "transient -8dB 3dB",
    "transient sustain=-10dB",
    "transient 3dB -6dB",
    "eq lowcut 30Hz | comp | sat 3dB | width 1.2 | clip 2dB",
]

# why the effect differs from the Pedalboard one, shown next to the numbers
REASONS = {
    "eq": "Matched biquads (they follow the analog curve to the top of the band, biquad::matched) in f64 against JUCE's RBJ IIR filters, which squash the curve towards Nyquist; cuts are Butterworth cascades in both. Bell, shelf and cut curves are within 1 dB of the analog design up to 20 kHz in tests/eq.rs. Above about 10 kHz the curves differ by design; where the null is not very low the phase differs.",
    "comp": "The Python compressor reads each 32-sample block (0.7 ms) and applies the gain to the same block, so it behaves as a 32-sample look-ahead. Ours defaults to 1 ms look-ahead with a peak follower to match that. Peak differences come from the attack in the first ms. Band differences far below the loudest band (below about -90 dBFS) are step noise from the Python block gain, which ours does not have.",
    "clip": "Oversampled 16x in ours (8x at 96 kHz), the hard part in antiderivative form; the Python clip is oversampled 2x with a hard clamp and different halfband filters. The difference is mostly above 20 kHz.",
    "sat": "Ours is oversampled 16x (8x at 96 kHz) with a level match that follows the input and output power over 300 ms, both delayed by the oversampler latency so they start in step; matches Python to within 0.01 dB here.",
    "drive": "Ours is saturation with the level match off, the same tanh curve; ours is oversampled 16x against the Python 2x, and the filters differ (mostly above 20 kHz).",
    "ott": "Causal Linkwitz-Riley crossovers and per-sample follower against the Python zero-phase split with 32-sample blocks; the bands match in level, not in waveform. The final level match uses the same 400 ms follower. On a single bass note the peak is up to 6 dB higher; the likely cause is that the causal crossover delays each band, so the follower catches the onset later than the zero-phase Python split does (not isolated by a separate test).",
    "filter": "Ours is a zero-delay-feedback ladder fitted to the Python filter (JUCE's ladder in Pedalboard): same cutoff corner (about -8 dB for 24 dB), same resonance and passband drop, tanh at the input and in the feedback. The differences are the fit (about 0.3 dB at low cutoffs, more above 4 kHz) and the response near Nyquist. Large differences in an octave band of the bass note are at -90 dBFS or lower, which is the noise floor of that sample.",
    "chorus": "Same LFO (sine from phase 0, depth x 10 ms swing, f32 phase) and negative feedback as Pedalboard's Chorus, measured from its output. The delay read differs on purpose: ours is 6-point Lagrange, Pedalboard's is linear, which dulls the wet signal (-2 dB at 10 kHz, -12 dB at 20 kHz at a half-frame position). So the waveforms no longer null to -100 dB; the difference is in the highs of the wet signal. The delays still match Pedalboard's within 0.35 frames (tests/misc_fx.rs).",
    "width": "Ours splits at the mono-low crossover and sends both mid and side through the crossover, so the image keeps its balance and the whole signal gets a common allpass phase shift; the Python version uses zero-phase filters (sosfiltfilt).",
    "delay": "Same structure as the Python delay: a whole-frame delay (cut down as Pedalboard's Delay does) with an unfiltered feedback loop, and the wet filtered once by 6 dB/oct low-cut and high-cut filters. Ours also cross-fades on time changes, which the Python render never has.",
    "reverb": "Freeverb in both, with the same input filters, pre-delay and wet gain (see compare_reverb.py for impulse and noise burst numbers).",
    "gate": "Ours is sample-by-sample; the Python gate decides per 32-sample block of peaks.",
    "crush": "Bit depth: the same steps (2^-bits). Rate: sample and hold in both; ours holds from the first sample of each period, the Python one indexes by floor(n / step) * step, so they are identical for integer steps.",
    "gain": "No difference expected.",
    "transient": "Python reads 16-sample block peaks and moves its follower and the gain once per block (the gain steps every 0.33 ms); ours holds the peak of the last 16 samples and moves everything per sample with the same time constants, so the gain is smooth.",
}


def to_48k(x: np.ndarray, sr: int) -> np.ndarray:
    if sr != SR:
        g = np.gcd(sr, SR)
        x = resample_poly(x, SR // g, sr // g, axis=0)
    return x


def load(path: Path) -> np.ndarray:
    x, sr = sf.read(str(path), always_2d=True, dtype="float32")
    x = to_48k(x, sr)
    if x.shape[1] == 1:
        x = np.repeat(x, 2, axis=1)
    x = x[:, :2].T.copy()
    # peak -1 dBFS so the sources are loud and similar
    return (x * (10 ** (-1 / 20) / np.abs(x).max())).astype(np.float32)


def band_levels(x: np.ndarray):
    mono = x.mean(axis=0)
    f, p = welch(mono, SR, nperseg=8192)
    centres = [31.5 * 2 ** k for k in range(10)]
    out = []
    for c in centres:
        m = (f >= c / 2 ** 0.5) & (f < c * 2 ** 0.5)
        out.append(10 * np.log10(max(p[m].sum(), 1e-20)))
    return centres, np.array(out)


def lufs(x: np.ndarray) -> float:
    m = pyln.Meter(SR)
    try:
        v = m.integrated_loudness(x.T.astype(np.float64))
    except Exception:
        return float("nan")
    return float(v) if np.isfinite(v) else float("nan")


def rms_db(x: np.ndarray) -> float:
    return 10 * np.log10(max(float((x.astype(np.float64) ** 2).mean()), 1e-20))


def run_python(specs: list[str], x: np.ndarray, bpm: float) -> np.ndarray:
    y = x
    for s in specs:
        y = fx.parse(s).process(y, fx.Ctx(SR, bpm))
    return y


def run_rust(specs: list[str], x: np.ndarray, bpm: float, tmp: Path) -> np.ndarray:
    a, b = tmp / "in.wav", tmp / "out.wav"
    sf.write(str(a), x.T, SR, subtype="FLOAT")
    r = subprocess.run([str(RENDER), str(a), str(b), str(bpm), "3"] + specs, capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"render failed for {specs}: {r.stderr.strip()}")
    y, _ = sf.read(str(b), always_2d=True, dtype="float32")
    return y.T.copy()


def compare(ref: np.ndarray, ours: np.ndarray):
    n = min(ref.shape[1], ours.shape[1])
    ref, ours = ref[:, :n], ours[:, :n]
    lvl = rms_db(ours) - rms_db(ref)
    l_ref, l_ours = lufs(ref), lufs(ours)
    pk = 20 * np.log10(max(np.abs(ours).max(), 1e-9) / max(np.abs(ref).max(), 1e-9))
    _, bo = band_levels(ours)
    _, br = band_levels(ref)
    valid = br > br.max() - 50
    d = (bo - br)[valid]
    null = 10 * np.log10(max(float(((ours.astype(np.float64) - ref) ** 2).mean()), 1e-20) / max(float((ref.astype(np.float64) ** 2).mean()), 1e-20))
    return lvl, l_ours - l_ref, pk, float(np.abs(d).max()), float(np.abs(d).mean()), null


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    only = next((a.split("=", 1)[1] for a in sys.argv[1:] if a.startswith("--only=")), None)
    out_path = Path(args[0]) if args else None
    if not RENDER.exists():
        sys.exit(f"build the render example first: {RENDER}")
    srcs = {k: (load(p), bpm) for k, (p, bpm) in SOURCES.items()}
    # both library files are mono (copied to two channels), so width has nothing to widen in them:
    # a stereo version of the drum loop (right channel 23 samples later) is used for width only
    d, dbpm = srcs["drums"]
    wide = d.copy()
    wide[1] = np.roll(d[1], 23)
    wide_srcs = {"wide": (wide, dbpm)}
    rows = []
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        for setting in SETTINGS:
            if only and setting.split()[0] != only:
                continue
            specs = [s.strip() for s in setting.split("|")]
            name = specs[0].split()[0]
            for sname, (x, bpm) in {**srcs, **(wide_srcs if name == "width" else {})}.items():
                xp = np.concatenate([x, np.zeros((2, 3 * SR), np.float32)], axis=1)
                ref = run_python(specs, xp, bpm)
                ours = run_rust(specs, x, bpm, tmp)
                rows.append((setting, sname, name, *compare(ref, ours)))
    lines = []
    hdr = f"{'setting':<62} {'src':<5} {'level':>6} {'lufs':>6} {'peak':>6} {'band max':>8} {'band avg':>8} {'null':>6}"
    lines.append(hdr)
    for r in rows:
        setting, sname, name, lvl, dl, pk, bmax, bavg, null = r
        lines.append(f"{setting[:62]:<62} {sname:<5} {lvl:6.2f} {dl:6.2f} {pk:6.2f} {bmax:8.2f} {bavg:8.2f} {null:6.1f}")
    lines.append("")
    big = [r for r in rows if abs(r[3]) > 1.0 or abs(r[4]) > 1.0 or r[6] > 3.0]
    seen = set()
    lines.append("Differences over 1 dB in level or loudness, or over 3 dB in an octave band:")
    for r in big:
        lines.append(f"  {r[0]} ({r[1]}): level {r[3]:+.1f}, loudness {r[4]:+.1f}, band max {r[6]:.1f} dB")
        if r[2] not in seen:
            seen.add(r[2])
            lines.append(f"    reason ({r[2]}): {REASONS.get(r[2], '')}")
    text = "\n".join(lines)
    print(text)
    if out_path:
        out_path.write_text(text + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
