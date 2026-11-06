"""Check that framework/sound.py specs play through the engine the way a song plays them.

    python tools/music/framework/test_engine_path.py [--seed 1] [--kick-seed 5] [--growl fold_talker]

Use sounds that render the same every time: no Sample & Hold LFO, no noise oscillator. Surge's S&H
and noise are unseeded, so on 2026-11-05 fm_gun_metal seed 1 (S&H LFO) correlated with its test render
at only 0.87, and the Surge 909 kick (kick seeds 1-4) at 0.997 with a 0.13 dB peak difference. Default: fold_talker seed 1 and the sample kick
gogodze2_kit (kick seed 5).

Builds one growl spec and the riddim drums for a seed, puts them in Song.instruments, and renders the
growl phrase and a kick pattern the way engine.render does for each track (timeline_notes ->
midi_events with the spec's transpose -> render_plugins_parallel, which loads each spec in a worker
process with plugins.load_instrument, then the spec's gain_db). The stem cache is bypassed so the
worker really renders.

Compared against the test render: the growl against test_sound's shared Surge XT instance with the same
events, the kick against an in-process plugins.load_instrument render. Pass when both engine renders
are not silent, correlate with the test render at 0.999 or more, and match its peak and RMS within
0.1 dB. The growl's band measurements from both renders are printed too.
"""
from __future__ import annotations

import os
import random
import sys
import tomllib
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
sys.path.insert(0, str(HERE))
os.environ["MUSIC_NO_CACHE"] = "1"   # before engine is used: render fresh, don't read old stems
import engine  # noqa: E402
import plugins  # noqa: E402
import sound  # noqa: E402
import test_sound as T  # noqa: E402
from compose import Note, Song  # noqa: E402
from paths import SR  # noqa: E402
from renderlock import plugin_lock  # noqa: E402

MIN_CORR = 0.999
MAX_DB = 0.1


def db(v):
    return 20 * np.log10(max(float(v), 1e-12))


def compare(label, a, b):
    """a: engine render, b: test render, same length. -> (ok, line)."""
    n = min(a.shape[1], b.shape[1])
    a, b = a[:, :n].astype(np.float64), b[:, :n].astype(np.float64)
    peak_a, peak_b = np.abs(a).max(), np.abs(b).max()
    rms_a, rms_b = np.sqrt((a ** 2).mean()), np.sqrt((b ** 2).mean())
    corr = float(np.corrcoef(a.ravel(), b.ravel())[0, 1]) if rms_a > 0 and rms_b > 0 else float("nan")
    resid = db(np.sqrt(((a - b) ** 2).mean()) / max(rms_b, 1e-12))
    dpk, drms = db(peak_a) - db(peak_b), db(rms_a) - db(rms_b)
    ok = peak_a > 1e-4 and corr >= MIN_CORR and abs(dpk) <= MAX_DB and abs(drms) <= MAX_DB
    line = (f"{label:28s} engine peak {db(peak_a):6.1f} dBFS, test peak {db(peak_b):6.1f}, peak diff {dpk:+.2f} dB, "
            f"RMS diff {drms:+.2f} dB, corr {corr:.5f}, difference {resid:6.1f} dB under the test render  "
            f"{'ok' if ok else 'FAIL'}")
    return ok, line


def main():
    args = sys.argv[1:]
    seed = int(args[args.index("--seed") + 1]) if "--seed" in args else 1
    kseed = int(args[args.index("--kick-seed") + 1]) if "--kick-seed" in args else 5
    gname = args[args.index("--growl") + 1] if "--growl" in args else "fold_talker"
    genre = tomllib.loads(T.GENRE.read_text(encoding="utf-8"))
    bpm = T.BPM
    step_beats = 0.25
    with plugin_lock():
        # Specs built with the default calibration render (engine.plugin_render), as a song build does.
        growl = sound.build(genre, "growl", "", random.Random(seed), bpm, recipe=gname)
        kick = sound.build(genre, "drums", "", random.Random(kseed), bpm)["kick"]
        song = Song(name="engine_path_check", bpm=bpm, loop_bars=2, passes=1,
                    instruments={"growl": growl, "drums_kick": kick})
        gap = 0.01 * bpm / 60.0   # test_sound ends each note 10 ms early
        g = song.track("growl", "growl")
        for s, n, k in T.PHRASES["growl"]:
            g.notes.append(Note(s * step_beats, n * step_beats - gap, k, 100))
        d = song.track("kick", "drums_kick")
        for s in T.KICK_STEPS:
            d.notes.append(Note(s * step_beats, 0.25 * bpm / 60.0, kick["note"], 100))
        # engine.render, per track (engine.py lines 336-357): catalogue + song instruments, events, workers
        cat = {**engine.load_catalogue(), **song.instruments}
        dur = engine.total_seconds(song)
        jobs = {t.name: (cat[t.instrument], engine.midi_events(song, engine.timeline_notes(song, t.notes),
                                                              engine.timeline_cc(song, t.cc),
                                                              cat[t.instrument].get("transpose", 0),
                                                              cat[t.instrument].get("vel_range")), dur)
                for t in song.tracks}
        raw = engine.render_plugins_parallel(jobs)
        eng = {t.name: raw[t.name] * 10 ** (cat[t.instrument].get("gain_db", 0.0) / 20) for t in song.tracks}

        # Test renders of the same events.
        surge = T.SharedSurge()
        ev_test = T.phrase_events("growl", growl.get("transpose", 0))
        same_events = [(b.hex(), round(t, 6)) for b, t in jobs["growl"][1]] == [(b.hex(), round(t, 6)) for b, t in ev_test]
        test_growl = surge(growl, jobs["growl"][1], dur) * 10 ** (growl["gain_db"] / 20)
        kp = plugins.load_instrument(kick)
        kp([], duration=0.5, sample_rate=SR, num_channels=2, buffer_size=plugins.BUFFER, reset=False)
        test_kick = np.asarray(kp(jobs["kick"][1], duration=dur, sample_rate=SR, num_channels=2,
                                  buffer_size=plugins.BUFFER, reset=False), dtype=np.float32) \
            * 10 ** (kick.get("gain_db", 0.0) / 20)

    print(f"seed {seed}: growl {gname} ({Path(growl['source']).name}, gain {growl['gain_db']:+.1f} dB, "
          f"transpose {growl['transpose']}, tune {growl['tune_cents']} cents); kick {kick['catalogue_name']} "
          f"note {kick['note']} ({kick['engine']}, gain {kick.get('gain_db', 0):+.1f} dB)")
    print(f"growl events from Song notes match test_sound's phrase events: {same_events}")
    ok1, l1 = compare(f"growl {gname}", eng["growl"], test_growl)
    ok2, l2 = compare(f"kick {kick['catalogue_name']}", eng["kick"], test_kick)
    print(l1)
    print(l2)
    n2 = int(2 * 4 * 60 / bpm * SR)
    for label, x in (("engine", eng["growl"]), ("test", test_growl)):
        mv = T.movement(x[:, :n2], *T.BANDS["growl"])
        print(f"growl band, {label:6s} render: p50 {mv['p50']:.0f} Hz, corr {mv['corr']:+.3f}, change {mv['change']:.4f}")
    ok = ok1 and ok2 and same_events
    print("PASS" if ok else "FAIL")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
