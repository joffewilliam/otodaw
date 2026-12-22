"""Measure every effect in daw/fx.py at its default and extreme settings and assert the level rules.
Covers daw/fx.py.

    python tools/music/daw/test_fx.py          (prints the table, exits 1 on a failed limit)

Signals: a 440 Hz sine burst at -12 dBFS RMS, pink-ish noise at -18 dBFS RMS, and a real drum hit
(Kick 2 from the EDMProd riddim project, or the edm_starter kick from the library). Each has 0.2 s
of silence before it and 3 s after. Measured per run:
  level   RMS change over the input's active blocks (dB)
  peak    sample peak change (dB)
  tail    output energy after the input ends, relative to the input energy (dB)
  thd     THD+N of the sine output (dB re the fitted fundamental); on noise and drum: the noise
          rise, output energy in the silence before the input (dB re input energy)
Limits: level <= +3 dB except drive, clip and gain; delay tail <= wet^2/(1-fb^2) + 1 dB; reverb tail
<= wet^2 + 1 dB; chorus tail <= mix^2/(1-fb^2) + 1 dB;
filter (resonance ring) tail <= -20 dB; other effects tail <= -30 dB; no NaN; noise rise <= -60 dB.
"""
from __future__ import annotations

import math
import sys
from pathlib import Path

import numpy as np
import soundfile as sf

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from daw import fx  # noqa: E402
from paths import LIBS  # noqa: E402

SR = 48000
PRE, POST = int(0.2 * SR), 3 * SR
DRUMS = [Path(__file__).resolve().parents[3] / Path("reference_projects/edmprod_riddim/EDMProd - How To Make Riddim Project/Samples/Processed/Consolidate/Kick 2 [2024-04-15 094352].aif"),
         LIBS / "edmprod" / "edm_starter" / "1. Samples" / "1. Drums" / "big kick.wav"]

# (spec, label) per effect: default first, then extremes that push level, tail and distortion
CASES = {
    "eq": ["eq bell 440Hz 0dB", "eq bell 440Hz 3dB q=10", "eq lowshelf 1kHz 3dB", "eq highshelf 200Hz 3dB",
           "eq bell 440Hz -24dB q=0.1", "eq lowcut 20kHz slope=48", "eq highcut 20Hz slope=12"],
    "comp": ["comp", "comp threshold=-60dB ratio=20x attack=0.1ms release=5ms knee=0dB makeup=3dB",
             "comp threshold=0dB ratio=1 makeup=3dB"],
    "clip": ["clip", "clip 24dB", "clip 24dB soft=100%", "clip 0dB trim=-24dB"],
    "sat": ["sat", "sat 24dB", "sat 0dB", "sat 24dB mix=50%"],
    "drive": ["drive", "drive 24dB", "drive 0dB trim=-24dB"],
    "ott": ["ott", "ott 100% time=0.1", "ott 100% time=4 up=10 down=20 up_threshold=-10dB down_threshold=-40dB"],
    "filter": ["filter lp 1kHz", "filter lp 440Hz res=0.4", "filter hp 440Hz res=0.4", "filter bp 440Hz res=0.4",
               "filter lp12 20kHz res=0.4"],
    "chorus": ["chorus", "chorus rate=5Hz depth=100% delay=30ms feedback=50% mix=50%"],
    "width": ["width", "width 1.5 above=50Hz mono_low=0", "width 0"],
    "delay": ["delay 1/8", "delay 1/16 feedback=60% wet=100% lowcut=20Hz highcut=20kHz", "delay 8 feedback=60% wet=100%"],
    "reverb": ["reverb", "reverb size=85% wet=100% damping=20% predelay=0ms lowcut=80Hz highcut=20kHz",
               "reverb size=5% wet=100%"],
    "gate": ["gate", "gate 0dB", "gate -80dB attack=0.1ms hold=0ms release=1ms floor=0dB"],
    "crush": ["crush", "crush 2 rate=1kHz", "crush 16 rate=48kHz mix=50%"],
    "transient": ["transient", "transient 4dB 3dB", "transient -12dB -12dB"],
    "gain": ["gain 0dB", "gain 12dB", "gain -60dB"],
}


def signals():
    t = np.arange(SR) / SR
    sine = np.sqrt(2) * 10 ** (-12 / 20) * np.sin(2 * np.pi * 440 * t)
    sine = np.stack([sine, sine])
    rng = np.random.default_rng(3)
    w = rng.standard_normal((2, SR))
    pink = np.cumsum(w, axis=1)
    pink -= np.linspace(0, 1, SR)[None] * pink[:, -1:]
    pink = 0.6 * pink / np.abs(pink).std() + 0.4 * w / w.std()
    pink *= 10 ** (-18 / 20) / np.sqrt((pink ** 2).mean())
    out = {"sine": sine, "noise": pink}
    for p in DRUMS:
        if p.exists():
            x, sr = sf.read(str(p), always_2d=True, dtype="float32")
            x = x.T
            if x.shape[0] == 1:
                x = np.vstack([x, x])
            if sr != SR:
                from scipy.signal import resample_poly
                x = resample_poly(x, SR, sr, axis=1)
            out["drum"] = x[:2] * (10 ** (-1 / 20) / np.abs(x).max())
            break
    pad = {}
    for k, x in out.items():
        pad[k] = (np.concatenate([np.zeros((2, PRE)), x, np.zeros((2, POST))], axis=1).astype(np.float32), x.shape[1])
    return pad


def thd(y):
    seg = y[0, PRE + int(0.4 * SR):PRE + int(0.9 * SR)].astype(np.float64)
    tt = np.arange(len(seg)) / SR
    A = np.stack([np.sin(2 * np.pi * 440 * tt), np.cos(2 * np.pi * 440 * tt), np.ones_like(tt)], 1)
    c, *_ = np.linalg.lstsq(A, seg, rcond=None)
    fit = A[:, :2] @ c[:2]
    res = seg - A @ c
    return 20 * math.log10(max(np.sqrt((res ** 2).mean()), 1e-12) / max(np.sqrt((fit ** 2).mean()), 1e-12))


def measure(e, x, n_in):
    y = e.process(x, fx.Ctx(SR, 140.0))
    assert y.shape == x.shape, f"{e.spec()}: shape {y.shape}"
    assert np.isfinite(y).all(), f"{e.spec()}: NaN or inf"
    xi, yi = x[:, PRE:PRE + n_in].astype(np.float64), y[:, PRE:PRE + n_in].astype(np.float64)
    blk = 480
    px = (xi ** 2).mean(axis=0)
    px = np.pad(px, (0, (-len(px)) % blk)).reshape(-1, blk).mean(axis=1)
    act = np.repeat(px > px.max() * 1e-4, blk)[:n_in]
    ein = float((xi[:, act] ** 2).sum())
    level = 10 * math.log10(max(float((yi[:, act] ** 2).sum()), 1e-24) / ein)
    peak = 20 * math.log10(max(float(np.abs(y).max()), 1e-12) / float(np.abs(x).max()))
    tail = 10 * math.log10(max(float((y[:, PRE + n_in:].astype(np.float64) ** 2).sum()), 1e-24) / ein)
    # the silence before the input, minus the last 20 ms where linear-phase filters (oversampling,
    # band splits) pre-ring by design
    pre = 10 * math.log10(max(float((y[:, :PRE - int(0.02 * SR)].astype(np.float64) ** 2).sum()), 1e-24) / ein)
    return level, peak, tail, pre, y


def tail_limit(e):
    if e.NAME in ("delay", "chorus"):
        w, f = (e.v["wet"], e.v["feedback"]) if e.NAME == "delay" else (e.v["mix"], e.v["feedback"])
        return 10 * math.log10(max(w * w / (1 - f * f), 1e-12)) + 1.0
    if e.NAME == "reverb":
        return 10 * math.log10(max(e.v["wet"] ** 2, 1e-12)) + 1.0
    if e.NAME == "filter":
        return -20.0          # a resonant filter rings for a few ms after a hard stop; not an echo
    return -30.0


def main():
    sig = signals()
    if "drum" not in sig:
        print("NOTE: no drum hit found at", ", ".join(map(str, DRUMS)), "- drum column skipped")
    fails = []
    rows = []
    hdr = f"{'effect setting':62s} {'signal':6s} {'level':>6s} {'peak':>6s} {'tail':>7s} {'thd/noise':>9s}"
    rows.append(hdr)
    for name, specs in CASES.items():
        for spec in specs:
            e = fx.parse(spec)
            assert fx.parse(e.spec()).v == e.v, f"spec round trip: {spec} -> {e.spec()}"
            for sname, (x, n_in) in sig.items():
                level, peak, tail, pre, y = measure(e, x, n_in)
                q = thd(y) if sname == "sine" else pre
                rows.append(f"{spec[:62]:62s} {sname:6s} {level:6.1f} {peak:6.1f} {tail:7.1f} {q:9.1f}")
                if not e.ADDS_LEVEL and level > 3.0 + 0.05:
                    fails.append(f"{spec} on {sname}: level +{level:.1f} dB > 3 dB")
                lim = tail_limit(e)
                if tail > lim:
                    fails.append(f"{spec} on {sname}: tail {tail:.1f} dB > limit {lim:.1f} dB")
                if sname != "sine" and pre > -60:
                    fails.append(f"{spec} on {sname}: noise rise {pre:.1f} dB in the silence before the input")
    print("\n".join(rows))
    # range checks: out-of-range values are errors, never clamped
    for bad in ("eq bell 1kHz 20dB", "delay 1/8 feedback=90%", "width 2", "comp makeup=6dB", "reverb size=99%",
                "filter lp 1kHz res=0.5", "nosuch 1", "sat 3dB bogus=1"):
        try:
            fx.parse(bad)
            fails.append(f"'{bad}' was accepted")
        except fx.FxError:
            pass
    # a second filter in one eq says to add another eq
    try:
        fx.parse("eq lowcut 200Hz highcut 5kHz")
        fails.append("'eq lowcut 200Hz highcut 5kHz' was accepted")
    except fx.FxError as e:
        if "'highcut' is a second mode" not in str(e) or "Add another eq for it: eq highcut 5kHz" not in str(e):
            fails.append(f"two eq filters in one: wrong error: {e}")
    # plugin effects: "plugin <key>" [bypass] parses to a plugin with no parameters and writes back as it was
    for spec in ("plugin a1b2c3d4", "plugin a1b2c3d4 bypass", "plugin lead-1", "plugin " + "k" * 64):
        e = fx.parse(spec)
        if not (e.is_plugin and e.spec() == spec and e.bypass == spec.endswith("bypass") and not e.PARAMS):
            fails.append(f"'{spec}' did not parse as a plugin that writes back the same")
    if "plugin" in fx.EFFECTS:
        fails.append("plugin is listed with the built-in effects")
    for spec, want in (("plugin", "plugin: name the plugin"), ("plugin bypass", "plugin: name the plugin"),
                       ("plugin a b", "writes a plugin effect as 'plugin <key>', got 'a b'"),
                       ("plugin a.b", "got 'a.b'"), ("plugin " + "k" * 65, "got '"), ("plugin a b bypass", "got 'a b'")):
        try:
            fx.parse(spec)
            fails.append(f"'{spec}' was accepted")
        except fx.FxError as err:
            if want not in str(err):
                fails.append(f"'{spec}': error '{err}' lacks '{want}'")
    for call in (lambda: fx.parse("plugin a").param("mix"), lambda: fx.parse("plugin a").check_auto("mix", [1.0]),
                 lambda: fx.parse("plugin a").process(sig["noise"][0], fx.Ctx(SR, 140.0))):
        try:
            call()
            fails.append("a plugin effect ran or took a built-in parameter")
        except fx.FxError:
            pass
    # automation: a filter swept fast stays stable
    x = sig["noise"][0]
    n = x.shape[1]
    sweep = (200 * 2 ** (6 * (0.5 + 0.5 * np.sin(2 * np.pi * 8 * np.arange(n) / SR)))).astype(np.float32)
    y = fx.parse("filter lp 1kHz res=0.4").process(x, fx.Ctx(SR, 140.0, {"cutoff": sweep}))
    pk = 20 * math.log10(float(np.abs(y).max()) / float(np.abs(x).max()))
    print(f"filter lp res 0.4 swept 200 Hz-12.8 kHz at 8 Hz on noise: peak change {pk:+.1f} dB")
    if pk > 6 or not np.isfinite(y).all():
        fails.append(f"swept filter peak change {pk:+.1f} dB")
    if fails:
        print("\nFAILED:\n  " + "\n  ".join(fails))
        return 1
    print(f"\nall limits hold ({sum(len(v) for v in CASES.values())} settings x {len(sig)} signals)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
