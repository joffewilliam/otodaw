"""Automatic checks for a rendered song. Composers can't hear the audio, so read this report.

    venv/Scripts/python.exe tools/music/check.py <render folder> [song name]

Audio: loudness (-16 +-0.5 LUFS), true peak (<= -1 dBTP), clipping, loop seam (sample jump and
spectral jump across the wrap, on WAV and decoded OGG, and the intro->loop join), silence and
dropouts, stereo correlation / mono fold-down, band balance against a reference curve.
Score (needs the Song): melody vs chord clashes on strong beats, parallel 5ths/8ves in chord
voicings, notes outside the instrument range, mud (too many voices under 250 Hz), and the
catalogue tuning results (instruments.json tune_cents, measured by catalogue.py).
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import numpy as np
import soundfile as sf

sys.path.insert(0, str(Path(__file__).resolve().parent))
import analysis  # noqa: E402
from compose import chord_tones  # noqa: E402
from paths import HERE, SR  # noqa: E402

# Rough band balance of mastered pop / game music (dB of band energy relative to the total).
# It is a guide for spotting a missing or swollen band, not a target to hit exactly.
REFERENCE_BANDS = {"sub 20-60": -9.0, "bass 60-250": -4.0, "low-mid 250-500": -9.0, "mid 500-2k": -9.0,
                   "high-mid 2k-6k": -14.0, "air 6k-20k": -20.0}
BAND_EDGES = {"sub 20-60": (20, 60), "bass 60-250": (60, 250), "low-mid 250-500": (250, 500),
              "mid 500-2k": (500, 2000), "high-mid 2k-6k": (2000, 6000), "air 6k-20k": (6000, 20000)}
BAND_TOL_DB = 6.0


class Report:
    def __init__(self):
        self.lines, self.fails, self.warns = [], 0, 0

    def add(self, status, name, detail):
        if status == "FAIL":
            self.fails += 1
        elif status == "WARN":
            self.warns += 1
        self.lines.append(f"{status:4s}  {name:28s} {detail}")

    def text(self):
        return "\n".join(self.lines + [f"\nresult: {self.fails} fail, {self.warns} warn"])


# ---------------------------------------------------------------- audio checks
def seam_metrics(x, sr, a_end, b_start):
    """x_end -> x_start join. a_end: audio before the join, b_start: audio after it."""
    joined = np.concatenate([a_end, b_start], axis=1)
    j = a_end.shape[1]
    d = np.abs(np.diff(x, axis=1)).max(axis=0)
    jump = float(np.abs(joined[:, j] - joined[:, j - 1]).max())
    jump_ref = float(np.percentile(d, 99.9))
    # spectral flux at the join vs flux everywhere in x
    def flux(sig, centers):
        m = analysis.mono(sig)
        win = np.hanning(1024)
        out = []
        for c in centers:
            f1 = np.abs(np.fft.rfft(m[c - 1024:c] * win))
            f2 = np.abs(np.fft.rfft(m[c:c + 1024] * win))
            out.append(np.sum(np.maximum(0, np.log1p(f2 * 10) - np.log1p(f1 * 10))))
        return np.array(out)
    xm = x
    centers = np.arange(2048, xm.shape[1] - 2048, 2048)
    ref = flux(xm, centers)
    seam = float(flux(joined, [j])[0])
    return jump, jump_ref, seam, float(np.percentile(ref, 99)), float(np.median(ref))


def check_seam(rep, name, x, sr, a_end, b_start):
    jump, jref, sflux, fref, fmed = seam_metrics(x, sr, a_end, b_start)
    ok_jump = jump <= max(jref, 1e-3)
    ok_flux = sflux <= fref
    rep.add("PASS" if ok_jump and ok_flux else "FAIL", name,
            f"sample jump {jump:.4f} (99.9% of normal steps {jref:.4f}); spectral jump {sflux:.1f} "
            f"(99th pct {fref:.1f}, median {fmed:.1f})")


def check_audio(rep, render_info):
    files = render_info["files"]
    loop, sr = sf.read(files["loop"]["wav"], always_2d=True, dtype="float32")
    loop = loop.T
    L = analysis.lufs(loop, sr)
    tp = analysis.true_peak_db(loop)
    rep.add("PASS" if abs(L + 16) <= 0.5 else "FAIL", "loudness (loop)", f"{L:.2f} LUFS integrated (target -16 +-0.5)")
    rep.add("PASS" if tp <= -1.0 else "FAIL", "true peak (loop)", f"{tp:.2f} dBTP (limit -1.0)")
    clip = int(np.sum(np.abs(loop) >= 0.999))
    rep.add("PASS" if clip == 0 else "FAIL", "clipping", f"{clip} samples at full scale")
    if "intro" in files:
        intro = sf.read(files["intro"]["wav"], always_2d=True, dtype="float32")[0].T
        tpi = analysis.true_peak_db(intro)
        rep.add("PASS" if tpi <= -1.0 else "FAIL", "true peak (intro)", f"{tpi:.2f} dBTP")
    n = int(0.25 * sr)
    check_seam(rep, "loop seam (wav)", loop, sr, loop[:, -n:], loop[:, :n])
    ogg = sf.read(files["loop"]["ogg"], always_2d=True, dtype="float32")[0].T
    rep.add("PASS" if ogg.shape[1] == loop.shape[1] else "WARN", "ogg length",
            f"{ogg.shape[1]} samples vs wav {loop.shape[1]}")
    check_seam(rep, "loop seam (ogg)", ogg, sr, ogg[:, -n:], ogg[:, :n])
    if "intro" in files:
        check_seam(rep, "intro -> loop join", loop, sr, intro[:, -n:], loop[:, :n])
    # silence / dropouts inside the loop
    w = int(0.05 * sr)
    m = analysis.mono(loop)
    rms = np.sqrt(np.mean(m[: len(m) // w * w].reshape(-1, w) ** 2, axis=1))
    quiet = int(np.sum(20 * np.log10(rms + 1e-12) < -60))
    zeros = 0
    run = 0
    for v in (np.abs(m) < 1e-7).astype(np.int8)[:: 16]:
        run = run + 1 if v else 0
        zeros = max(zeros, run)
    zero_ms = zeros * 16 / sr * 1000
    rep.add("PASS" if quiet == 0 and zero_ms < 10 else "WARN", "silence / dropouts",
            f"{quiet} windows of 50 ms under -60 dBFS; longest digital-silence run {zero_ms:.1f} ms")
    # stereo
    corr = float(np.corrcoef(loop[0], loop[1])[0, 1])
    mono_l = analysis.lufs(np.stack([m, m]), sr)
    drop = L - mono_l
    rep.add("PASS" if corr > 0.2 and drop < 3 else "WARN", "stereo / mono",
            f"L-R correlation {corr:.2f} (warn under 0.2); mono fold-down loses {drop:.1f} dB (warn over 3)")
    # band balance
    spec = np.abs(np.fft.rfft(m)) ** 2
    freqs = np.fft.rfftfreq(len(m), 1 / sr)
    total = spec[(freqs >= 20) & (freqs <= 20000)].sum()
    parts = []
    worst = 0.0
    for band, (lo, hi) in BAND_EDGES.items():
        e = spec[(freqs >= lo) & (freqs < hi)].sum()
        db = 10 * np.log10(e / total + 1e-12)
        dev = db - REFERENCE_BANDS[band]
        worst = max(worst, abs(dev))
        flag = "" if abs(dev) <= BAND_TOL_DB else (" TOO MUCH" if dev > 0 else " TOO LITTLE")
        parts.append(f"{band} {db:+.1f} ({dev:+.1f}){flag}")
    rep.add("PASS" if worst <= BAND_TOL_DB else "WARN", "band balance vs reference", "; ".join(parts))
    return {"lufs": L, "tp": tp}


# ---------------------------------------------------------------- score checks
def chord_at(song, beat):
    cur = None
    for b, sym, dur in song.chords:
        if b <= beat + 1e-6 < b + dur:
            cur = sym
    return cur


def check_score(rep, song, catalogue):
    bpb = song.beats_per_bar
    strong = {0.0, bpb / 2} if bpb == 4 else {0.0}
    clashes, nonchord = [], 0
    for t in song.tracks:
        if t.role != "melody":
            continue
        for x in t.notes:
            pos = x.start % bpb
            if not any(abs(pos - s) < 0.05 for s in strong) or x.dur < 0.45:
                continue
            sym = chord_at(song, x.start)
            if not sym:
                continue
            tones = chord_tones(sym)
            pc = x.pitch % 12
            if pc in tones:
                continue
            if any((pc - c) % 12 == 1 for c in tones):   # minor 2nd above a chord tone (b9 type)
                clashes.append(f"{t.name} beat {x.start:.2f} note {x.pitch} over {sym}")
            else:
                nonchord += 1
    rep.add("PASS" if not clashes else "WARN", "melody vs chords",
            f"{len(clashes)} clashes (b9 against a chord tone on a strong beat); {nonchord} other strong-beat tensions"
            + ("; " + "; ".join(clashes[:6]) if clashes else ""))
    # parallel fifths / octaves in chord tracks
    par = []
    for t in song.tracks:
        if t.role != "chords":
            continue
        groups = {}
        for x in t.notes:
            groups.setdefault(round(x.start, 3), []).append(x.pitch)
        times = sorted(groups)
        for t1, t2 in zip(times, times[1:]):
            a, b = sorted(groups[t1]), sorted(groups[t2])
            if len(a) != len(b) or a == b:
                continue
            for i in range(len(a)):
                for j in range(i + 1, len(a)):
                    i1, i2 = (a[j] - a[i]) % 12, (b[j] - b[i]) % 12
                    if i1 == i2 and i1 in (0, 7) and a[i] != b[i] and np.sign(b[i] - a[i]) == np.sign(b[j] - a[j]):
                        par.append(f"{t.name} beat {t2:.2f} ({'8ve' if i1 == 0 else '5th'})")
    rep.add("PASS" if not par else "WARN", "parallel 5ths / 8ves", f"{len(par)} found" + ("; " + "; ".join(par[:6]) if par else ""))
    # ranges
    out = []
    for t in song.tracks:
        spec = catalogue.get(t.instrument)
        if not spec or t.role == "drums":
            continue
        lo, hi = spec["range"]
        bad = [x.pitch for x in t.notes if not lo <= x.pitch <= hi]
        if bad:
            out.append(f"{t.name}: {len(bad)} notes outside {lo}-{hi} (e.g. {bad[0]})")
    rep.add("PASS" if not out else "FAIL", "instrument ranges", "; ".join(out) or "all notes in range")
    # mud: simultaneous voices under 250 Hz (MIDI < 59), drums excluded
    ev = []
    for t in song.tracks:
        if t.role == "drums" or t.instrument == "sampler":
            continue
        for x in t.notes:
            if x.pitch < 59:
                ev += [(x.start, 1), (x.start + x.dur, -1)]
    ev.sort(key=lambda e: (e[0], e[1]))
    cur = peak = 0
    where = 0.0
    for b, d in ev:
        cur += d
        if cur > peak:
            peak, where = cur, b
    rep.add("PASS" if peak <= 3 else "WARN", "mud (voices under 250 Hz)", f"max {peak} at once (beat {where:.2f}; warn over 3)")


def check_tuning(rep, catalogue, used=None):
    bad, missing = [], []
    for name, spec in catalogue.items():
        if not spec.get("pitched") or (used and name not in used):
            continue
        c = spec.get("tune_cents")
        if c is None:
            missing.append(name)
        elif abs(c) > 10:
            bad.append(f"{name} {c:+.1f}")
    n = sum(1 for s in catalogue.values() if s.get("pitched"))
    rep.add("PASS" if not bad and not missing else "FAIL", "catalogue tuning (+-10 cents)",
            f"{n - len(bad) - len(missing)}/{n} pitched instruments in tune" + ("; off: " + ", ".join(bad) if bad else "")
            + ("; not measured: " + ", ".join(missing) if missing else ""))


def run(render_info, song=None, versions=None):
    rep = Report()
    cat = json.loads((HERE / "instruments.json").read_text(encoding="utf-8"))["instruments"]
    stats = check_audio(rep, render_info)
    if song is not None:
        check_score(rep, song, cat)
    check_tuning(rep, cat)
    head = [f"check report: {render_info['song']}  ({render_info['bpm']} BPM, intro {render_info['intro_s']:.2f} s, "
            f"loop {render_info['loop_s']:.2f} s, Godot loop_offset for the _full file = {render_info['loop_offset_s']:.4f} s)"]
    if versions:
        head.append("toolchain: " + ", ".join(f"{k} {v}" for k, v in versions.items()))
    text = "\n".join(head) + "\n\n" + rep.text()
    return text, rep, stats


if __name__ == "__main__":
    folder = Path(sys.argv[1])
    infos = list(folder.glob("*_render.json"))
    info = json.loads(infos[0].read_text())
    text, rep, _ = run(info)
    print(text)
    sys.exit(1 if rep.fails else 0)
