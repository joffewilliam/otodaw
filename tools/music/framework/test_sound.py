"""Check framework/sound.py: every riddim recipe, 3 seeds, a 2-bar 150 BPM phrase each.

    python tools/music/framework/test_sound.py [--seeds 1 2 3] [--only growl sub/clean_sine_sub ...]

--only limits the run to parts or part/recipe names (results.json then holds only those rows).

Measures the growl band (250-3000 Hz) or the sub band (40-250 Hz) the same way as
docs/music_research/tools/measure.js movement(): Hann frames of 4096 at 48 kHz, hop 512, centroid
p10/p50/p90, brightness-to-level correlation (centroid vs band level in dB) and timbre change
(1 - normalised overlap of consecutive frame spectra). One difference: frames whose band level is more
than 40 dB under the phrase's loudest frame are skipped, because an isolated part has true silence
between notes (a full mix, which measure.js reads, does not).

Targets are the genre's [measured] ranges. The reference sub band is a full mix's, so it holds the kick
too: each sub is also measured summed with the riddim kick the drums module picks for that seed
(halftime_core: kick on beat 1 of each bar, rendered through engine.plugin_render), and that sum is what
is judged. The isolated sub is reported beside it.

Writes one WAV per recipe and seed (plus sub_<recipe>_kick_seed<n>.wav) and results.json to
reports/sound_test/. One Surge XT instance is loaded and each patch is swapped in through its state, all
under the render lock. Exit code 1 when a build or render fails, when two seeds sound the same, when a
pitched spec has no tune_cents, when a pad's test chord peaks over -6 dBFS, or when a growl seed or a
sub + kick seed is outside any of the three ranges.
"""
from __future__ import annotations

import json
import random
import sys
import tomllib
from pathlib import Path

import numpy as np
import soundfile as sf

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))
import engine  # noqa: E402
import plugins  # noqa: E402
import sound  # noqa: E402
from paths import SR  # noqa: E402
from renderlock import plugin_lock  # noqa: E402

REPO = HERE.parent.parent.parent
GENRE = REPO / "docs" / "music_research" / "genres" / "riddim.toml"
OUT = REPO / "reports" / "sound_test"
BPM = 150.0
BANDS = {"growl": (250.0, 3000.0), "sub": (40.0, 250.0), "lead": (250.0, 3000.0)}
# 2-bar phrases on a 16-step grid: (step, length in steps, MIDI note)
PHRASES = {
    "growl": [(0, 6, 41), (8, 4, 41), (12, 3, 53), (16, 6, 41), (24, 3, 44), (28, 4, 41)],
    "sub": [(0, 7, 29), (8, 7, 29), (16, 7, 29), (24, 7, 32)],
    "lead": [(0, 8, 60), (8, 4, 63), (12, 4, 58), (16, 12, 56), (28, 4, 58)],
    "pad": [(0, 32, 53), (0, 32, 56), (0, 32, 60)],
    "fx": [(0, 32, 60)],
}
KICK_STEPS = [0, 16]      # genre drums.patterns halftime_core: kick on beat 1 of each bar
PAD_PEAK_MAX_DB = -6.0    # a calibrated pad chord must leave this much headroom
JUDGED = {"growl": "growl", "sub": "sub+kick"}   # part -> which measurement must be in range


class SharedSurge:
    """One Surge XT instance; each spec's .fxp is swapped in through the plugin state."""

    def __init__(self):
        self.plug = plugins.load_surge(None)

    def load(self, spec):
        data = Path(spec["source"]).read_bytes()
        self.plug.raw_state = plugins.make_state(data[60:])
        for k in self.plug.parameters:
            if k.endswith("_retrigger"):
                setattr(self.plug, k, True)
        # Surge applies a new patch on the next audio block; run one silent block first.
        self.plug([], duration=0.5, sample_rate=SR, num_channels=2, buffer_size=plugins.BUFFER, reset=False)
        self.plug.reset()

    def __call__(self, spec, events, dur):
        self.load(spec)
        return np.asarray(self.plug(events, duration=dur, sample_rate=SR, num_channels=2,
                                    buffer_size=plugins.BUFFER, reset=False), dtype=np.float32)


def phrase_events(part, transpose=0):
    step = 60.0 / BPM / 4
    ev = []
    for s, n, k in PHRASES[part]:
        ev.append((s * step, 1, bytes([0x90, k + transpose, 100])))
        ev.append(((s + n) * step - 0.01, 0, bytes([0x80, k + transpose, 0])))
    ev.sort(key=lambda e: (e[0], e[1]))
    return [(b, t) for t, _, b in ev]


def kick_render(genre, seed, dur):
    """The riddim kick the drums module picks for `seed`, on KICK_STEPS, through the engine's own
    render path, at its catalogue gain. -> (audio, catalogue name)."""
    kick = sound.build(genre, "drums", "", random.Random(seed), BPM)["kick"]
    note = kick["note"] + kick.get("transpose", 0)
    step = 60.0 / BPM / 4
    ev = []
    for s in KICK_STEPS:
        ev += [(bytes([0x90, note, 100]), s * step), (bytes([0x80, note, 0]), s * step + 0.25)]
    y = np.asarray(engine.plugin_render(kick, ev, dur), dtype=np.float32) * 10 ** (kick.get("gain_db", 0.0) / 20)
    return y, kick["catalogue_name"]


def fit(y, n):
    return np.pad(y, ((0, 0), (0, max(0, n - y.shape[1]))))[:, :n]


def movement(x, lo, hi, n=4096, hop=512, gate_db=40.0):
    m = x.mean(axis=0).astype(np.float64)
    win = np.hanning(n + 1)[:n]   # periodic Hann, as measure.js
    a, z = int(np.ceil(lo * n / SR)), int(np.floor(hi * n / SR))
    k = np.arange(a, z + 1)
    frames = []
    for s in range(0, len(m) - n + 1, hop):
        p = np.abs(np.fft.rfft(m[s:s + n] * win)) ** 2
        frames.append(p[a:z + 1])
    P = np.array(frames)
    e = P.sum(axis=1)
    lev = 10 * np.log10(e + 1e-20)
    keep = lev > lev.max() - gate_db
    cent = (P * (k * SR / n)).sum(axis=1) / (e + 1e-20)
    change = []
    for i in range(1, len(P)):
        if keep[i] and keep[i - 1]:
            dot = np.sqrt(P[i] * P[i - 1]).sum()
            change.append(1 - dot / np.sqrt(e[i] * e[i - 1] + 1e-20))
    c, l = cent[keep], lev[keep]
    corr = float(np.corrcoef(c, l)[0, 1]) if len(c) > 2 and c.std() > 0 and l.std() > 0 else float("nan")
    return {"p10": float(np.percentile(c, 10)), "p50": float(np.percentile(c, 50)),
            "p90": float(np.percentile(c, 90)), "corr": corr, "change": float(np.mean(change)),
            "frames": int(keep.sum())}


def targets(genre):
    m = genre["measured"]
    return {
        "growl": {"p50": (m["mids_250_3000hz_centroid_p50_hz"]["min"], m["mids_250_3000hz_centroid_p50_hz"]["max"]),
                  "corr": (m["mids_250_3000hz_brightness_level_corr"]["min"], m["mids_250_3000hz_brightness_level_corr"]["max"]),
                  "change": (m["mids_250_3000hz_timbre_change"]["min"], m["mids_250_3000hz_timbre_change"]["max"])},
        "sub": {"p50": (m["bass_40_250hz_centroid_p50_hz"]["min"], m["bass_40_250hz_centroid_p50_hz"]["max"]),
                "corr": (m["bass_40_250hz_brightness_level_corr"]["min"], m["bass_40_250hz_brightness_level_corr"]["max"]),
                "change": (m["bass_40_250hz_timbre_change"]["min"], m["bass_40_250hz_timbre_change"]["max"])},
    }


def main():
    seeds, only = [1, 2, 3], []
    args = sys.argv[1:]
    for flag in ("--seeds", "--only"):
        if flag in args:
            i = args.index(flag) + 1
            vals = []
            while i < len(args) and not args[i].startswith("--"):
                vals.append(args[i])
                i += 1
            if flag == "--seeds":
                seeds = [int(s) for s in vals]
            else:
                only = vals
    genre = tomllib.loads(GENRE.read_text(encoding="utf-8"))
    recipes = sound.load_recipes("riddim")
    tg = targets(genre)
    OUT.mkdir(parents=True, exist_ok=True)
    results, fails, wavs = [], [], []
    with plugin_lock():
        surge = SharedSurge()
        for part in ("growl", "sub", "lead", "pad", "fx"):
            for name in sorted(recipes[part]):
                if only and part not in only and f"{part}/{name}" not in only:
                    continue
                cents = []
                draws = []
                for seed in seeds:
                    try:
                        spec = sound.build(genre, part, "", random.Random(seed), BPM, render=surge, recipe=name)
                    except Exception as e:  # noqa: BLE001
                        fails.append(f"{part}/{name} seed {seed}: build failed: {e}")
                        continue
                    dur = 2 * 4 * 60 / BPM + 1.0
                    if part == "fx":
                        ev = [(bytes([0x90, 60, 100]), 0.0), (bytes([0x80, 60, 0]), 6.0)]
                        dur = 7.5
                    else:
                        ev = phrase_events(part, spec.get("transpose", 0))
                    x = surge(spec, ev, dur) * 10 ** (spec["gain_db"] / 20)
                    wav = OUT / f"{part}_{name}_seed{seed}.wav"
                    sf.write(wav, x.T, SR, subtype="PCM_16")
                    wavs.append(wav)
                    row = {"part": part, "recipe": name, "seed": seed, "gain_db": spec["gain_db"],
                           "tune_cents": spec["tune_cents"], "transpose": spec["transpose"],
                           "peak_dbfs": round(float(20 * np.log10(np.abs(x).max() + 1e-12)), 1), "drawn": spec["drawn"],
                           "wav": str(wav)}
                    if spec["pitched"] and spec["tune_cents"] is None:
                        fails.append(f"{part}/{name} seed {seed}: pitched but no tune_cents")
                    if part == "pad" and row["peak_dbfs"] > PAD_PEAK_MAX_DB:
                        fails.append(f"{part}/{name} seed {seed}: chord peaks at {row['peak_dbfs']} dBFS "
                                     f"(limit {PAD_PEAK_MAX_DB})")
                    if part in BANDS:
                        band = "growl" if part in ("growl", "lead") else "sub"
                        n2 = int(2 * 4 * 60 / BPM * SR)
                        mv = movement(x[:, :n2], *BANDS[part])
                        row["band"] = BANDS[part]
                        row.update({k: round(v, 4) if isinstance(v, float) else v for k, v in mv.items()})
                        if part in tg:
                            row["in_range"] = {k: tg[band][k][0] <= mv[k] <= tg[band][k][1] for k in ("p50", "corr", "change")}
                        if part == "sub":
                            kick, kname = kick_render(genre, seed, dur)
                            xk = x + fit(kick, x.shape[1])
                            kwav = OUT / f"{part}_{name}_kick_seed{seed}.wav"
                            sf.write(kwav, xk.T, SR, subtype="PCM_16")
                            wavs.append(kwav)
                            mk = movement(xk[:, :n2], *BANDS[part])
                            row["with_kick"] = {"kick": kname, **{k: round(v, 4) if isinstance(v, float) else v
                                                                  for k, v in mk.items()},
                                                "in_range": {k: tg[band][k][0] <= mk[k] <= tg[band][k][1]
                                                             for k in ("p50", "corr", "change")},
                                                "wav": str(kwav)}
                        judged = row["with_kick"]["in_range"] if JUDGED.get(part) == "sub+kick" else \
                            row.get("in_range") if part in JUDGED else None
                        if judged and not all(judged.values()):
                            bad = [k for k, v in judged.items() if not v]
                            fails.append(f"{part}/{name} seed {seed}: {JUDGED[part]} out of range on {', '.join(bad)}")
                        cents.append(mv["p50"])
                    draws.append(json.dumps(spec["drawn"], sort_keys=True))
                    results.append(row)
                if len(set(draws)) < len(draws):
                    fails.append(f"{part}/{name}: two seeds drew the same values")
                if len(cents) > 1 and len({round(c) for c in cents}) < len(cents):
                    fails.append(f"{part}/{name}: two seeds measured the same centroid p50 {cents}")
    (OUT / "results.json").write_text(json.dumps(results, indent=1), encoding="utf-8")
    hdr = f"{'part':6s} {'recipe':24s} seed  p10   p50   p90   corr   change  gain  tune  in range (p50 corr change)"
    print(hdr)
    for r in results:
        if "p50" not in r:
            print(f"{r['part']:6s} {r['recipe']:24s} {r['seed']:4d}  (not measured)  gain {r['gain_db']:+.1f}  peak {r['peak_dbfs']}")
            continue
        ir = r.get("in_range")
        flags = " ".join("ok" if v else "OUT" for v in ir.values()) if ir else "(no target)"
        tune = "n/a" if r["tune_cents"] is None else f"{r['tune_cents']:+.0f}"
        print(f"{r['part']:6s} {r['recipe']:24s} {r['seed']:4d} {r['p10']:5.0f} {r['p50']:5.0f} {r['p90']:5.0f} "
              f"{r['corr']:+.2f} {r['change']:.4f} {r['gain_db']:+5.1f} {tune:>5s}  {flags}")
        if "with_kick" in r:
            k = r["with_kick"]
            flags = " ".join("ok" if v else "OUT" for v in k["in_range"].values())
            print(f"{'':6s} {'  + kick ' + k['kick']:24s} {'':4s} {k['p10']:5.0f} {k['p50']:5.0f} {k['p90']:5.0f} "
                  f"{k['corr']:+.2f} {k['change']:.4f} {'':5s} {'':>5s}  {flags}")
    for band, t in tg.items():
        print(f"target {band}: p50 {t['p50']} Hz, corr {t['corr']}, change {t['change']}")
    print("WAVs:", *[str(w) for w in wavs], sep="\n  ")
    for f in fails:
        print("FAIL", f)
    print("FAIL" if fails else "PASS (builds, renders, seeds differ, tuned, growls and sub + kick in range)")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
