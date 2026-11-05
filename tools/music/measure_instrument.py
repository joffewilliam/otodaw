"""Measure a catalogue instrument's level on a grid of keys and velocities, through the real pipeline.

    venv/Scripts/python.exe tools/music/measure_instrument.py big_rusty_kit
    ... measure_instrument.py big_rusty_kit --keys 36,38 --vel-step 1 --repeats 4

Plays every grid hit through the same plugin loader as a song render (sfizz with the instrument's
wrapper SFZ, or Surge), with the instrument's sfz_overrides and keep_keys but WITHOUT its trim_db, so
the file holds raw levels and the check (evaluate) adds the trims. Hits are rendered in worker
processes and cached in the stem cache, so a second run with the same settings takes seconds.

Writes reports/music/instruments/<name>.json and <name>.txt:
  levels[key][vel]  dB, RMS of the first `window` seconds of each hit, power-averaged over the repeats
                    (the repeats walk through the round robins)
  rr_spread[key][vel]  loudest minus quietest repeat, dB
  neighbours[key][vel] (pitched only) level minus the median of up to 3 measured keys each side
  tune_cents, gain_db_suggested  from one held test note at velocity 100, like catalogue.py

Grid: velocities 1..127 every --vel-step (default 2) plus 100 and 127, on every key when the
instrument has 16 keys or fewer (keep_keys, or its range). Wider instruments get the full velocity
sweep on 16 keys spread over the range, and every key at 4 velocities for the neighbour test.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from paths import REPORTS, SR  # noqa: E402

OUT_DIR = REPORTS / "instruments"
MEASURE_VERSION = 1
STEP_LIMIT_DB = 3.0       # the check: largest allowed step between neighbouring grid velocities
NEIGHBOUR_LIMIT_DB = 3.0  # the check: largest allowed key offset from its neighbours (pitched)
SILENT_DB = -80.0
MAX_SWEEP_KEYS = 16
NEIGHBOUR_VELS = (32, 64, 96, 120)


def settings_hash(spec) -> str:
    """What the raw measurement depends on. trim_db and vel_range are not in it: the check applies them."""
    keep = {k: spec.get(k) for k in ("engine", "source", "params", "fine_tune_cents", "sfz_overrides", "keep_keys")}
    return hashlib.sha256(json.dumps([MEASURE_VERSION, keep], sort_keys=True).encode()).hexdigest()[:16]


def plan(spec, keys=None, vel_step=2):
    lo, hi = spec.get("key_range") or spec["range"]
    all_keys = sorted(int(k) for k in (keys or spec.get("keep_keys") or range(lo, hi + 1)))
    if len(all_keys) <= MAX_SWEEP_KEYS:
        sweep = all_keys
    else:
        idx = np.linspace(0, len(all_keys) - 1, MAX_SWEEP_KEYS).round().astype(int)
        sweep = sorted({all_keys[i] for i in idx})
    vels = sorted(set(range(1, 128, vel_step)) | {100, 127})
    hits = [(k, v) for k in sweep for v in vels]
    if spec.get("pitched") and len(all_keys) > len(sweep):
        hits += [(k, v) for k in all_keys if k not in sweep for v in NEIGHBOUR_VELS]
    return all_keys, sweep, vels, hits


def _events(hits, repeats, spacing, hold):
    ev, t = [], 0.0
    for k, v in hits:
        for _ in range(repeats):
            ev += [(bytes([0x90, k, v]), t), (bytes([0x80, k, 0]), t + hold)]
            t += spacing
    return ev, t + 1.0


def measure(name, spec, keys=None, vel_step=2, repeats=4, spacing=0.4, window=0.25, workers=None, log=print):
    import analysis
    import engine
    all_keys, sweep, vels, hits = plan(spec, keys, vel_step)
    workers = workers or engine.worker_limit(3)
    raw_spec = dict(spec, _trims=False) if spec.get("trim_db") else dict(spec)
    raw_spec.pop("vel_range", None)
    if spec["source"].startswith("libs:"):   # build the wrapper once, before the workers start
        import sfzwrap
        sfzwrap.build(raw_spec, trims=False)
    chunks = [hits[i::workers] for i in range(workers)]
    chunks = [sorted(c) for c in chunks if c]
    hold = min(0.3, spacing * 0.75)
    jobs = {}
    for i, c in enumerate(chunks):
        ev, dur = _events(c, repeats, spacing, hold)
        jobs[f"grid{i}"] = (raw_spec, ev, round(dur, 3))
    tn = int(spec["test_note"]) + int(spec.get("transpose", 0))
    jobs["test"] = (raw_spec, [(bytes([0x90, tn, 100]), 0.0), (bytes([0x80, tn, 0]), 1.5)], 2.5)
    log(f"{name}: {len(hits)} grid points x {repeats} repeats = {len(hits) * repeats} hits in {len(chunks)} jobs")
    out = engine.render_plugins_parallel(jobs, workers=workers)
    n_win = int(window * SR)
    levels, spread = {}, {}
    for i, c in enumerate(chunks):
        y = out[f"grid{i}"]
        j = 0
        for k, v in c:
            reps = []
            for _ in range(repeats):
                a = int(round(j * spacing * SR))
                seg = y[:, a:a + n_win]
                reps.append(float(np.mean(seg.astype(np.float64) ** 2)))
                j += 1
            db = [10 * np.log10(r + 1e-20) for r in reps]
            levels.setdefault(str(k), {})[str(v)] = round(float(10 * np.log10(np.mean(reps) + 1e-20)), 2)
            spread.setdefault(str(k), {})[str(v)] = round(float(max(db) - min(db)), 2)
    test = out["test"]
    peak = float(np.abs(test).max())
    tune = None
    if spec.get("pitched") and peak > 1e-4:
        f = analysis.yin_pitch(test, SR, start=0.12, length=0.5)
        tune = None if f is None else round(float(analysis.cents(f, spec["test_note"])), 1)
    meas = {"instrument": name, "settings": settings_hash(spec), "source": spec["source"],
            "pitched": bool(spec.get("pitched")),
            "grid": {"keys": all_keys, "sweep_keys": sweep, "vels": vels, "repeats": repeats,
                     "spacing_s": spacing, "window_s": window, "neighbour_vels": list(NEIGHBOUR_VELS)},
            "levels": levels, "rr_spread": spread,
            "test_note_peak_dbfs": round(20 * np.log10(peak + 1e-12), 2),
            "gain_db_suggested": round(-12.0 - 20 * np.log10(peak), 1) if peak > 0 else None,
            "tune_cents": tune}
    meas["neighbours"] = neighbours(meas, {}) if meas["pitched"] else {}
    return meas


def _trimmed(meas, trims):
    return {int(k): {int(v): L + float(trims.get(str(k), trims.get(int(k), 0.0)) if trims else 0.0)
                     for v, L in row.items()} for k, row in meas["levels"].items()}


def neighbours(meas, trims, vel_range=None, key_range=None):
    """{key: {vel: dB off the median of up to 3 measured keys each side}}, at velocities every key has."""
    lv = _trimmed(meas, trims)
    lo, hi = key_range or (0, 127)
    keys = sorted(k for k in lv if lo <= k <= hi)
    vlo, vhi = vel_range or (1, 127)
    common = set.intersection(*[set(lv[k]) for k in keys]) if keys else set()
    vels = sorted(v for v in common if vlo <= v <= vhi)
    out = {}
    for i, k in enumerate(keys):
        nb = keys[max(0, i - 3):i] + keys[i + 1:i + 4]
        if not nb:
            continue
        for v in vels:
            out.setdefault(str(k), {})[str(v)] = round(lv[k][v] - float(np.median([lv[n][v] for n in nb])), 2)
    return out


def evaluate(meas, spec):
    """Apply the instrument's vel_range, key_range (or keep_keys) and trim_db to a measurement.
    -> (problems: [str], per_key: {key: {"max_step": dB, "at": vel, "worst_neighbour": dB, ...}})"""
    problems = []
    if meas.get("settings") != settings_hash(spec):
        problems.append("measurement is out of date (source, overrides or keep_keys changed); measure again")
    trims = spec.get("trim_db") or {}
    vlo, vhi = spec.get("vel_range") or (1, 127)
    klo, khi = spec.get("key_range") or spec.get("range") or (0, 127)
    keep = set(int(k) for k in spec["keep_keys"]) if spec.get("keep_keys") else None
    lv = _trimmed(meas, trims)
    sweep = set(meas["grid"]["sweep_keys"])
    per_key = {}
    for k in sorted(lv):
        if not klo <= k <= khi or (keep is not None and k not in keep):
            continue
        row = {v: L for v, L in lv[k].items() if vlo <= v <= vhi}
        vs = sorted(row)
        if len(vs) < 2 or k not in sweep:   # keys measured at 4 velocities only feed the neighbour test
            continue
        steps = [(abs(row[b] - row[a]), b, row[b] - row[a]) for a, b in zip(vs, vs[1:])]
        worst = max(steps)
        quiet = min(row.values())
        rr = max(meas["rr_spread"].get(str(k), {}).get(str(v), 0.0) for v in vs)
        per_key[k] = {"max_step": round(worst[2], 2), "at": worst[1], "rr_spread": round(rr, 2),
                      "lowest_db": round(quiet, 1)}
        if worst[0] > STEP_LIMIT_DB:
            problems.append(f"key {k}: {worst[2]:+.1f} dB step into velocity {worst[1]} (limit {STEP_LIMIT_DB:g})")
        if quiet < SILENT_DB:
            problems.append(f"key {k}: silent ({quiet:.0f} dB) inside vel_range")
    if meas.get("pitched"):
        keys_in = [k for k in lv if klo <= k <= khi and (keep is None or k in keep)]
        nb = neighbours(meas, trims, (vlo, vhi), (min(keys_in, default=klo), max(keys_in, default=khi)))
        for k, row in nb.items():
            if not row:
                continue
            v, d = max(row.items(), key=lambda kv: abs(kv[1]))
            per_key.setdefault(int(k), {})["worst_neighbour"] = d
            if abs(d) > NEIGHBOUR_LIMIT_DB:
                problems.append(f"key {k}: {d:+.1f} dB off its neighbours at velocity {v} (limit {NEIGHBOUR_LIMIT_DB:g})")
    return problems, per_key


def table(meas, spec):
    """Short text table: level by velocity per key (trimmed), worst step, neighbour offset, RR spread."""
    problems, per_key = evaluate(meas, spec)
    lv = _trimmed(meas, spec.get("trim_db") or {})
    grid = meas["grid"]["vels"]
    show = sorted({min(grid, key=lambda g: abs(g - s)) for s in (8, 16, 24, 32, 48, 64, 80, 96, 112, 127)})
    vr = spec.get("vel_range") or [1, 127]
    lines = [f"{meas['instrument']}  source {meas['source']}",
             f"vel_range {vr}  trims {spec.get('trim_db') or {}}  repeats {meas['grid']['repeats']}  "
             f"window {meas['grid']['window_s']} s  (dB RMS, trims applied)",
             "key  " + "".join(f"v{v:<6d}" for v in show) + " max step     nbr   RR"]
    for k in sorted(lv):
        row = lv[k]
        cells = "".join(f"{row[v]:<7.1f}" if v in row else f"{'':7s}" for v in show)
        pk = per_key.get(k, {})
        step = f"{pk['max_step']:+5.1f}@v{pk['at']:<4d}" if "max_step" in pk else " " * 11
        nb = f"{pk['worst_neighbour']:+5.1f}" if "worst_neighbour" in pk else "    -"
        rr = f"{pk['rr_spread']:4.1f}" if "rr_spread" in pk else "   -"
        lines.append(f"{k:<4d} {cells} {step} {nb} {rr}")
    lines.append(f"test note peak {meas['test_note_peak_dbfs']} dBFS -> gain_db {meas['gain_db_suggested']}"
                 + (f", tune {meas['tune_cents']} cents" if meas.get("pitched") else ""))
    lines.append("check: PASS" if not problems else "check: FAIL\n  " + "\n  ".join(problems))
    return "\n".join(lines)


def load(name):
    p = OUT_DIR / f"{name}.json"
    return json.loads(p.read_text(encoding="utf-8")) if p.exists() else None


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("instrument")
    ap.add_argument("--keys", help="comma-separated MIDI keys (default: keep_keys or the range)")
    ap.add_argument("--vel-step", type=int, default=2)
    ap.add_argument("--repeats", type=int, default=4, help="hits per grid point (cover the round robins)")
    ap.add_argument("--spacing", type=float, default=0.4, help="seconds between hits")
    ap.add_argument("--window", type=float, default=0.25, help="seconds of each hit measured")
    a = ap.parse_args(argv)
    import catalogue
    cat = catalogue.load_catalogue()
    if a.instrument not in cat:
        raise SystemExit(f"'{a.instrument}' is not in the catalogue")
    spec = cat[a.instrument]
    keys = [int(k) for k in a.keys.split(",")] if a.keys else None
    meas = measure(a.instrument, spec, keys, a.vel_step, a.repeats, a.spacing, a.window)
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    (OUT_DIR / f"{a.instrument}.json").write_text(json.dumps(meas, indent=1), encoding="utf-8")
    text = table(meas, spec)
    (OUT_DIR / f"{a.instrument}.txt").write_text(text + "\n", encoding="utf-8")
    print(text)
    print("->", OUT_DIR / f"{a.instrument}.json")


if __name__ == "__main__":
    main()
