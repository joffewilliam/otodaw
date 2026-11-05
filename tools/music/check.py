"""Automatic checks for a rendered song. Composers can't hear the audio, so read this report.

    venv/Scripts/python.exe tools/music/check.py <render folder> [song name]

Audio: loudness (the song's own target, Song.master["target_lufs"], else -16, +-0.5 LUFS), true peak (<= -1 dBTP), clipping, loop seam (sample jump and
spectral jump across the wrap, on WAV and decoded OGG, and the intro->loop join), silence and
dropouts, stereo correlation / mono fold-down, band balance against a reference curve.
Spikes: momentary loudness (400 ms), short-term loudness range (3 s), presence-band (2-6 kHz) spikes
and sudden entrances, over the intro, the loop and the loop wrap; with stems (MUSIC_STEMS=1) every
flagged window names its top 3 tracks.
Key (needs the Song's key and the analyzer, render.py only): the analyzer's key against Song.key (WARN).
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
import listen  # noqa: E402
from compose import chord_tones  # noqa: E402
from paths import HERE, SR  # noqa: E402

# Rough band balance of mastered pop / game music (dB of band energy relative to the total).
# It is a guide for spotting a missing or swollen band, not a target to hit exactly.
REFERENCE_BANDS = {"sub 20-60": -9.0, "bass 60-250": -4.0, "low-mid 250-500": -9.0, "mid 500-2k": -9.0,
                   "high-mid 2k-6k": -14.0, "air 6k-20k": -20.0}
BAND_EDGES = {"sub 20-60": (20, 60), "bass 60-250": (60, 250), "low-mid 250-500": (250, 500),
              "mid 500-2k": (500, 2000), "high-mid 2k-6k": (2000, 6000), "air 6k-20k": (6000, 20000)}
BAND_TOL_DB = 6.0
DEFAULT_TARGET_LUFS = -16.0                         # the game target, for songs that set none
LOUDNESS_TOL_LU = 0.5


def target_lufs(song, rendered=None):
    """Loudness the song was mastered to: the engine's recorded target (song, mix file or default)
    when given, else Song.master["target_lufs"] when set, else the game target."""
    if rendered is not None:
        return float(rendered)
    master = getattr(song, "master", None) or {}
    t = master.get("target_lufs")
    return DEFAULT_TARGET_LUFS if t is None else float(t)


def skipped(song, line):
    """The reason the song gives for skipping a check line (Song.check_skip, set by framework/make.py),
    or None. Songs without the attribute run every line."""
    return (getattr(song, "check_skip", None) or {}).get(line) if song is not None else None


def check_loudness(rep, L, song=None, rendered=None):
    """Integrated loudness of the loop against the song's own target (same tolerance for every target)."""
    t = target_lufs(song, rendered)
    rep.add("PASS" if abs(L - t) <= LOUDNESS_TOL_LU else "FAIL", "loudness (loop)",
            f"{L:.2f} LUFS integrated (target {t:g} +-{LOUDNESS_TOL_LU:g})")


class Report:
    def __init__(self):
        self.lines, self.fails, self.warns = [], 0, 0

    def add(self, status, name, detail):
        if status == "FAIL":
            self.fails += 1
        elif status == "WARN":
            self.warns += 1
        self.lines.append(f"{status:4s}  {name:28s} {detail}")

    def note(self, detail):
        """An indented detail line under the last check; not counted as a pass, warn or fail."""
        self.lines.append(f"{'':6s}{detail}")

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


def check_audio(rep, render_info, song=None):
    files = render_info["files"]
    loop, sr = sf.read(files["loop"]["wav"], always_2d=True, dtype="float32")
    loop = loop.T
    L = analysis.lufs(loop, sr)
    tp = analysis.true_peak_db(loop)
    check_loudness(rep, L, song, render_info.get("target_lufs"))
    rep.add("PASS" if tp <= -1.0 else "FAIL", "true peak (loop)", f"{tp:.2f} dBTP (limit -1.0)")
    clip = int(np.sum(np.abs(loop) >= 0.999))
    rep.add("PASS" if clip == 0 else "FAIL", "clipping", f"{clip} samples at full scale")
    if "intro" in files:
        intro = sf.read(files["intro"]["wav"], always_2d=True, dtype="float32")[0].T
        tpi = analysis.true_peak_db(intro)
        rep.add("PASS" if tpi <= -1.0 else "FAIL", "true peak (intro)", f"{tpi:.2f} dBTP")
    n = int(0.25 * sr)
    one_shot = render_info.get("one_shot", False)   # a song that plays once (passes == 1) has no seam
    if one_shot:
        rep.add("SKIP", "loop seam", "one-shot song, not a loop")
    else:
        check_seam(rep, "loop seam (wav)", loop, sr, loop[:, -n:], loop[:, :n])
    ogg = sf.read(files["loop"]["ogg"], always_2d=True, dtype="float32")[0].T
    rep.add("PASS" if ogg.shape[1] == loop.shape[1] else "WARN", "ogg length",
            f"{ogg.shape[1]} samples vs wav {loop.shape[1]}")
    if not one_shot:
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
    skip = skipped(song, "band balance vs reference")
    if skip:
        rep.add("SKIP", "band balance vs reference", skip)
        return {"lufs": L, "tp": tp}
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


# ---------------------------------------------------------------- spike checks
# Loud moments inside a track. Every song is mastered to -16 LUFS integrated, so a part that comes in
# far louder than the rest only shows up in short windows. The checks run on the intro, the loop and
# the first SPIKE_TAIL_S of the loop again, so the intro -> loop join and the loop wrap are inside
# the windows.
MOMENTARY_WARN_LU, MOMENTARY_FAIL_LU = 4.0, 6.0      # max 400 ms loudness above the integrated loudness
LRA_WARN_LU = 8.0                                    # loudness range of the 3 s values (10th-95th pct)
PRESENCE_BAND = (2000.0, 6000.0)                     # where the ear is most sensitive
PRESENCE_WARN_DB, PRESENCE_FAIL_DB = 6.0, 9.0        # 400 ms band energy above the band's median
ENTRANCE_FAIL_LU = 6.0                               # 400 ms loudness above the previous 4 s
ENTRANCE_FLOOR_LU = -10.0                            # windows quieter than integrated - 10 LU are ignored
SPIKE_TAIL_S = 5.0
SPIKE_LIST_MAX = 12                                  # events listed per check in the text report
_MOM, _SHORT, _PREV = 4, 30, 40                      # 100 ms blocks in 400 ms, 3 s and 4 s


def _events(idx, excess, status_of, gap=5):
    """Flagged window indices -> events: windows within gap blocks merge; each event keeps its
    loudest window."""
    out = []
    for i in idx:
        i = int(i)
        if out and i - out[-1]["last"] <= gap:
            e = out[-1]
            e["last"] = i
            if excess[i] > e["excess"]:
                e["i"], e["excess"] = i, float(excess[i])
        else:
            out.append({"i": i, "first": i, "last": i, "excess": float(excess[i])})
    for e in out:
        e["status"] = status_of(e["excess"])
    return out


def _section_name(song, bar0):
    """Section of 0-based loop bar bar0 from the song file's SECTIONS map: {name: (first, end)} or
    {name: first}."""
    sec = getattr(song, "sections", None) if song is not None else None
    if not sec:
        return None
    items = []
    for name, v in sec.items():
        items.append((name, v[0], v[1]) if isinstance(v, (tuple, list)) else (name, v, None))
    items.sort(key=lambda t: t[1])
    for k, (name, a, b) in enumerate(items):
        if b is None:
            b = items[k + 1][1] if k + 1 < len(items) else 10 ** 9
        if a <= bar0 < b:
            return name
    return None


def _bar_beat(t, bar_s, beat_s):
    """(0-based bar, 1-based beat cut to 0.1) of a time in seconds. Float error at a bar line goes
    to the later bar, so a beat never reads past the end of its bar."""
    bar = int(t // bar_s)
    rem = t - bar * bar_s
    if rem >= bar_s - 1e-9:
        bar, rem = bar + 1, rem - bar_s
    return bar, int(max(rem, 0.0) / beat_s * 10 + 1e-9) / 10 + 1


class _Timeline:
    """Maps a window start (block index) in intro + loop + loop head to file times and bars."""

    def __init__(self, info, song, intro_s, loop_s):
        self.intro_s, self.loop_s = intro_s, loop_s
        bpb = info.get("beats_per_bar") or (song.beats_per_bar if song is not None else 4)
        self.beat_s = 60.0 / info["bpm"]
        self.bar_s = bpb * self.beat_s
        self.song = song

    def place(self, i):
        t0 = i * 0.1
        c = t0 + 0.2                          # the window centre names the bar
        d = {"start_s": round(t0, 2)}
        if c < self.intro_s:
            bar, beat = _bar_beat(c, self.bar_s, self.beat_s)
            d.update(where="intro", bar=bar + 1, beat=beat,
                     loop_s=None, full_s=round(t0, 2), section="intro")
            d["label"] = f"intro bar {bar + 1} beat {d['beat']:.1f}, {t0:.1f} s in _full"
            return d
        p = c - self.intro_s
        wrap = p >= self.loop_s
        if wrap:
            p -= self.loop_s
        bar, beat = _bar_beat(p, self.bar_s, self.beat_s)
        join = bool(self.intro_s) and not wrap and p < 4.0
        d.update(where="loop wrap" if wrap else ("intro -> loop join" if join else "loop"),
                 bar=bar + 1, beat=beat,
                 loop_s=round(t0 - self.intro_s - (self.loop_s if wrap else 0), 2),
                 full_s=None if wrap else round(t0, 2), section=_section_name(self.song, bar))
        sec = f" (section {d['section']})" if d["section"] else ""
        where = "after the loop wrap, " if wrap else ("after the intro -> loop join, " if join else "")
        times = f"{d['loop_s']:.1f} s in _loop"
        if self.intro_s and not wrap:
            times += f", {t0:.1f} s in _full"
        d["label"] = f"{where}loop bar {bar + 1} beat {d['beat']:.1f}{sec}, {times}"
        return d


def _stem_windows(stem_dir, intro_n, loop_n, tail_n, sr):
    meta = json.loads((Path(stem_dir) / "stems.json").read_text(encoding="utf-8"))
    out = []
    for st in meta["stems"]:
        x = sf.read(str(Path(stem_dir) / st["file"]), always_2d=True, dtype="float32")[0].T
        tl = np.concatenate([x, x[:, intro_n:intro_n + tail_n]], axis=1)
        kb = analysis.k_blocks(tl, sr)
        bb = analysis.band_blocks(tl, sr, *PRESENCE_BAND)
        out.append({"name": st["name"], "mom": analysis.window_mean(kb, _MOM), "band": analysis.window_mean(bb, _MOM),
                    "prev": analysis.window_mean(kb, _PREV)})
    return out, meta.get("master_gain_db", 0.0)


def _culprits(kind, i, stems, gain_db):
    """Top 3 tracks for window i. kind: momentary (rank by loudness), presence (rank by 2-6 kHz
    energy), entrance (rank by how much each track rose against its own previous 4 s). Levels are
    stem levels plus the master gain: before the mix-bus compressor and the limiter, so approximate."""
    mom = np.array([s["mom"][i] for s in stems])
    band = np.array([s["band"][i] for s in stems])
    prev = np.array([s["prev"][i - _PREV] if i >= _PREV else 0.0 for s in stems])
    if kind == "presence":
        key = band
    elif kind == "entrance":
        key = np.maximum(mom - prev, 0.0)
    else:
        key = mom
    out = []
    for k in np.argsort(-key)[:3]:
        if key[k] <= 0:
            break
        c = {"track": stems[k]["name"], "lufs": round(float(analysis.lu(mom[k]) + gain_db), 1),
             "loudness_share": round(float(mom[k] / max(mom.sum(), 1e-20)), 3),
             "band_db": round(float(10 * np.log10(max(band[k], 1e-20)) + gain_db), 1),
             "band_share": round(float(band[k] / max(band.sum(), 1e-20)), 3)}
        if kind == "entrance":
            c["prev_lufs"] = round(float(analysis.lu(prev[k]) + gain_db), 1)
            c["rise_share"] = round(float(key[k] / max(key.sum(), 1e-20)), 3)
        out.append(c)
    return out


def _culprit_text(kind, cs):
    parts = []
    for c in cs:
        if kind == "presence":
            parts.append(f"{c['track']} {c['band_share']:.0%} of 2-6 kHz ({c['band_db']:.1f} dB), {c['lufs']:.1f} LUFS")
        elif kind == "entrance":
            parts.append(f"{c['track']} {c['lufs']:.1f} LUFS, {c['prev_lufs']:.1f} over the previous 4 s "
                         f"({c['rise_share']:.0%} of the rise), {c['band_share']:.0%} of 2-6 kHz")
        else:
            parts.append(f"{c['track']} {c['lufs']:.1f} LUFS ({c['loudness_share']:.0%} of the loudness), "
                         f"{c['band_share']:.0%} of 2-6 kHz")
    return "; ".join(parts)


def check_spikes(rep, render_info, song=None):
    """Momentary loudness, short-term loudness range, presence-band spikes and sudden entrances, with
    the tracks behind each flagged window when the render wrote stems (MUSIC_STEMS=1)."""
    files = render_info["files"]
    loop, sr = sf.read(files["loop"]["wav"], always_2d=True, dtype="float32")
    loop = loop.T
    intro = (sf.read(files["intro"]["wav"], always_2d=True, dtype="float32")[0].T if "intro" in files
             else np.zeros((2, 0), dtype=np.float32))
    intro_n, loop_n = intro.shape[1], loop.shape[1]
    tail_n = min(loop_n, int(SPIKE_TAIL_S * sr))
    head = np.zeros_like(loop[:, :tail_n]) if render_info.get("one_shot") else loop[:, :tail_n]   # one-shot: no wrap
    tl = np.concatenate([intro, loop, head], axis=1)
    kb = analysis.k_blocks(tl, sr)
    bb = analysis.band_blocks(tl, sr, *PRESENCE_BAND)
    mom = analysis.lu(analysis.window_mean(kb, _MOM))
    short = analysis.lu(analysis.window_mean(kb, _SHORT))
    band = 10 * np.log10(np.maximum(analysis.window_mean(bb, _MOM), 1e-20))
    prev = analysis.lu(analysis.window_mean(kb, _PREV))
    integ = analysis.lufs(loop, sr)
    end_s = (intro_n + loop_n) / sr
    nw = len(mom)
    starts = np.arange(nw) * 0.1
    checked = np.flatnonzero(starts < end_s + 4.0)           # every window once, plus the loop wrap
    unique = np.flatnonzero(starts < end_s)                  # one pass of the music, for range and median
    unique_s = unique[unique < len(short)]
    tlm = _Timeline(render_info, song, intro_n / sr, loop_n / sr)
    stems, gain_db = None, 0.0
    if render_info.get("stems") and Path(render_info["stems"], "stems.json").exists():
        stems, gain_db = _stem_windows(render_info["stems"], intro_n, loop_n, tail_n, sr)
    result = {"integrated_lufs": round(float(integ), 2), "stems": bool(stems)}

    def listing(kind, events, unit):
        events = sorted(events, key=lambda e: -e["excess"])
        for e in events:
            e.update(tlm.place(e["i"]))
            e["span_s"] = round((e["last"] - e["first"]) * 0.1 + 0.4, 1)
            if stems:
                e["culprits"] = _culprits(kind, e["i"], stems, gain_db)
        for e in events[:SPIKE_LIST_MAX]:
            line = f"{e['status']} {e['excess']:+.1f} {unit} at {e['label']}"
            if stems:
                line += ": " + (_culprit_text(kind, e["culprits"]) or "no track rose")
            rep.note(line)
        if len(events) > SPIKE_LIST_MAX:
            rep.note(f"... and {len(events) - SPIKE_LIST_MAX} more (all in <song>_spikes.json)")
        if events and not stems:
            rep.note("(no stems: render with MUSIC_STEMS=1 to name the tracks)")
        return [{k: v for k, v in e.items() if k not in ("i", "first", "last")} for e in events]

    def status(x, warn, fail):
        return "FAIL" if x > fail else ("WARN" if warn is not None and x > warn else "PASS")

    # a. momentary loudness
    over = mom[checked] - integ
    k = int(np.argmax(over))
    mx = float(over[k])
    st = status(mx, MOMENTARY_WARN_LU, MOMENTARY_FAIL_LU)
    rep.add(st, "momentary loudness (400 ms)",
            f"max {integ + mx:.1f} LUFS = integrated {mx:+.1f} LU at {tlm.place(int(checked[k]))['label']} "
            f"(warn over +{MOMENTARY_WARN_LU:g}, fail over +{MOMENTARY_FAIL_LU:g})")
    ex = np.full(nw, -99.0)
    ex[checked] = over
    flagged = checked[over > MOMENTARY_WARN_LU]
    evs = _events(flagged, ex, lambda v: status(v, MOMENTARY_WARN_LU, MOMENTARY_FAIL_LU))
    result["momentary"] = {"status": st, "max_lufs": round(integ + mx, 2), "max_over_integrated_lu": round(mx, 2),
                           "events": listing("momentary", evs, "LU")}
    # b. short-term loudness range
    lra, p10, p95 = analysis.loudness_range(short[unique_s])
    st = "WARN" if lra > LRA_WARN_LU else "PASS"
    rep.add(st, "short-term loudness range", f"{lra:.1f} LU (3 s windows, 10th pct {p10:.1f}, 95th pct {p95:.1f} LUFS, "
            f"max {short[unique_s].max():.1f}; warn over {LRA_WARN_LU:g})")
    result["short_term"] = {"status": st, "range_lu": round(lra, 2), "p10_lufs": round(p10, 2), "p95_lufs": round(p95, 2),
                            "max_lufs": round(float(short[unique_s].max()), 2)}
    # c. presence-band spikes
    med = float(np.median(band[unique]))
    over = band[checked] - med
    k = int(np.argmax(over))
    mx = float(over[k])
    st = status(mx, PRESENCE_WARN_DB, PRESENCE_FAIL_DB)
    rep.add(st, "presence band 2-6 kHz", f"max {mx:+.1f} dB over the band's median at {tlm.place(int(checked[k]))['label']} "
            f"(warn over +{PRESENCE_WARN_DB:g}, fail over +{PRESENCE_FAIL_DB:g})")
    ex = np.full(nw, -99.0)
    ex[checked] = over
    flagged = checked[over > PRESENCE_WARN_DB]
    evs = _events(flagged, ex, lambda v: status(v, PRESENCE_WARN_DB, PRESENCE_FAIL_DB))
    result["presence"] = {"status": st, "max_over_median_db": round(mx, 2), "events": listing("presence", evs, "dB")}
    # d. sudden entrances: a window much louder than the 4 s before it. Skips the first 4 s of the file
    # (it starts from silence) and windows quieter than integrated + ENTRANCE_FLOOR_LU.
    cand = checked[checked >= _PREV]
    jump = mom[cand] - prev[cand - _PREV]
    loud = mom[cand] >= integ + ENTRANCE_FLOOR_LU
    ex = np.full(nw, -99.0)
    ex[cand] = np.where(loud, jump, -99.0)
    flagged = cand[(jump > ENTRANCE_FAIL_LU) & loud]
    mx = float(ex[cand].max()) if len(cand) else 0.0
    st = status(mx, None, ENTRANCE_FAIL_LU)
    evs = _events(flagged, ex, lambda v: status(v, None, ENTRANCE_FAIL_LU))
    detail = (f"{len(evs)} over +{ENTRANCE_FAIL_LU:g} LU against the previous 4 s; "
              f"largest rise {mx:+.1f} LU at {tlm.place(int(np.argmax(ex)))['label']}")
    skip = skipped(song, "sudden entrances")
    if skip:
        rep.add("SKIP", "sudden entrances", f"{skip} (measured: {detail})")
        result["entrances"] = {"status": "SKIP", "max_rise_lu": round(mx, 2), "events": []}
        return result
    rep.add(st, "sudden entrances", detail)
    result["entrances"] = {"status": st, "max_rise_lu": round(mx, 2), "events": listing("entrance", evs, "LU")}
    return result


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


def check_key(rep, song, heard):
    """WARN when the analyzer's key is neither the song's declared key nor its relative key.
    Skipped when the song declares no key or the analyzer gave none."""
    declared = getattr(song, "key", "") or ""
    if not declared or not heard or "key" not in heard:
        return
    if listen.key_pc(declared) is None:
        rep.add("WARN", "key (analyzer)", f"Song.key '{declared}' is not like 'E major' or 'C# minor'")
        return
    agree = listen.keys_agree(declared, heard["key"])
    said = f"song says {declared}, analyzer hears {heard['key']} (confidence {heard['key_confidence']:.2f})"
    rep.add("PASS" if agree else "WARN", "key (analyzer)", said + ("; relative key" if agree == "relative" else ""))


def check_instrument_levels(rep, catalogue, measurements=None):
    """Velocity-layer jumps and hot notes, from reports/music/instruments/<name>.json
    (measure_instrument.py). Every instruments.d entry must be measured and pass inside its vel_range
    and key_range, after trim_db: no step over 3 dB between neighbouring measured velocities, no
    pitched note over 3 dB off its neighbours. instruments.json entries (VSCO 2 CE, VCSL, Surge) are
    exempt unless a measurement exists for them. measurements: {name: dict} to use instead of files."""
    import measure_instrument as mi
    fails, ok, skipped = [], [], 0
    for name, spec in sorted(catalogue.items()):
        meas = (measurements or {}).get(name) if measurements is not None else mi.load(name)
        if meas is None:
            if spec.get("group_file"):
                fails.append(f"{name} not measured (run measure_instrument.py {name})")
            else:
                skipped += 1
            continue
        problems, _ = mi.evaluate(meas, spec)
        if problems:
            fails.append(f"{name}: " + "; ".join(problems[:3]) + (f" (+{len(problems) - 3} more)" if len(problems) > 3 else ""))
        else:
            ok.append(name)
    rep.add("PASS" if not fails else "FAIL", "instrument levels (layer steps, hot notes)",
            f"{len(ok)} measured instruments pass, {skipped} exempt" + ("; " + "; ".join(fails) if fails else ""))
    return fails


def run(render_info, song=None, versions=None, analysis=None):
    """analysis: a callable returning the parsed analyzer report (listen.parse) or None; called
    after the other checks, so the analyzer can run while they do."""
    rep = Report()
    import catalogue
    cat = {**catalogue.load_catalogue(), **(getattr(song, "instruments", None) or {})}
    stats = check_audio(rep, render_info, song)
    stats["spikes"] = check_spikes(rep, render_info, song)
    if song is not None:
        check_score(rep, song, cat)
    check_tuning(rep, cat)
    check_instrument_levels(rep, cat)
    if analysis is not None and song is not None:
        check_key(rep, song, analysis())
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
