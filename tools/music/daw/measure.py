"""Measure a bar range of a song against the genre file and the reference project's section map
(docs/daw.md, measure.py). Used by `daw.py <song> measure <bars|section|all>`.

    rep = measure(song, (9, 16));  print("\n".join(rep.lines()));  rep.flags -> [(code, text)]

What it reports, and how:
  gain staging   before-master LUFS and peak; master gain, limiter reduction and how much of the
                 audio the bus clipper cuts (render.master_stage). When the master clips, each
                 top-level bus (tracks and groups that feed the master, and returns) is measured over
                 the samples where the clipper cuts, so the loudest ones are named; then the loudest
                 tracks inside the loudest group.
  layers         per bar, the plain tracks whose post-fader stem is above -60 dBFS RMS. The map counts
                 tracks in a raw render (no effects), so a track that its effects make silent counts
                 here and not there; the difference is small in practice.
  section level  power mean of the per-bar RMS of the mix before the master, relative to the loudest
                 measured section, against the map's level range for that kind of section.
  bass slices    in drop sections: clips of sliced samples (<sample>.<n>) on tracks that are not drums,
                 per bar, distinct slices, and the share of beats they cover, against the map's drops.
  phrases        in drops and builds: the last bar of each 8-bar phrase should differ from the bars
                 before it (a fill), and the second 8 bars of a drop should not repeat the first.
  key            the measured root (short sounds) or key (long loops) of each pitched sample that
                 audio clips in the range use, against the song key. Drum and FX sounds are skipped.
  clipping       clips whose sample peak plus clip gain is over 0 dBFS, and tracks or groups whose
                 post-fader output is over 0 dBFS.
  genre          framework/genre_check.py on the mastered range (non-passing lines are shown).
Section kinds come from the section name: one that starts with intro, build, false_drop, drop, outro or
impact (break and breakdown count as build) is compared with that kind in the map.
"""
from __future__ import annotations

import math
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np

from . import MUSIC
from .song import Song

REPO = MUSIC.parents[1]
PROJECTS = REPO / "docs" / "music_research" / "projects"
GENRES = REPO / "docs" / "music_research" / "genres"
LAYER_FLOOR_DB = -60.0
DRUM_WORDS = ("kick", "clap", "snare", "hat", "perc", "drum", "cymbal", "crash", "ride", "shaker", "tom",
              "fx", "noise", "riser", "impact", "sweep", "zap", "fill")
KIND_WORDS = (("false_drop", "false_drop"), ("falsedrop", "false_drop"), ("intro", "intro"), ("build", "build"),
              ("breakdown", "build"), ("break", "build"), ("drop", "drop"), ("outro", "outro"), ("impact", "impact"),
              ("end", "impact"))


@dataclass
class Report:
    head: list = field(default_factory=list)
    body: list = field(default_factory=list)
    flags: list = field(default_factory=list)       # (code, text)
    data: dict = field(default_factory=dict)

    def flag(self, code, text):
        self.flags.append((code, text))

    def lines(self):
        out = list(self.head) + list(self.body)
        if self.flags:
            out.append(f"problems ({len(self.flags)}):")
            out += [f"  - {t}" for _, t in self.flags]
        else:
            out.append("problems: none found")
        return out


def section_kind(name: str) -> str | None:
    n = name.lower()
    for w, k in KIND_WORDS:
        if n.startswith(w):
            return k
    return None


def load_map(genre: str):
    """The first reference section map whose [project] genre is the song's genre, or None."""
    for f in sorted(PROJECTS.glob("*.map.toml")):
        d = tomllib.loads(f.read_text(encoding="utf-8"))
        if d.get("project", {}).get("genre") == genre:
            return f, d
    return None, None


def map_kinds(m: dict) -> dict:
    """kind -> {layers: [medians], layer_min: [mins], level: [dB], bass: [bass_edits]}"""
    out = {}
    for s in m.get("sections", []):
        k = s.get("kind")
        d = out.setdefault(k, {"layers": [], "layer_min": [], "level": [], "bass": [], "names": []})
        lc = s.get("layer_count", {})
        d["layers"].append(float(lc.get("median", 0)))
        d["layer_min"].append(float(lc.get("min", 0)))
        d["level"].append(float(s.get("level_db", 0)))
        d["names"].append(s.get("name", ""))
        be = s.get("bass_edits", {})
        if "clips_per_bar" in be:
            d["bass"].append(be)
    return out


def _db(x):
    return 20 * math.log10(max(float(x), 1e-12))


def _rms_db(x):
    x = np.asarray(x, np.float64)
    return 10 * math.log10(max(float((x ** 2).mean()) if x.size else 0.0, 1e-24))


def _rng(v):
    lo, hi = min(v), max(v)
    return f"{lo:g}" if abs(hi - lo) < 1e-9 else f"{lo:g} to {hi:g}"


def measure(song: Song, bars, renderer=None) -> Report:
    from .render import Renderer
    r0 = renderer or Renderer(song)
    s = song
    first, last = (1, s.info.bars) if bars in (None, "all") else (s.section(bars).bars if isinstance(bars, str) else bars)
    res = r0.render((first, last), stems=True)
    rep = Report()
    nb = last - first + 1
    sr = res.sr
    bar_n = int(round(s.bar_s * sr))
    secs_in = []
    for sec in s.info.sections:
        lo, hi = max(sec.bars[0], first), min(sec.bars[1], last)
        if lo <= hi:
            secs_in.append((sec.name, lo, hi, section_kind(sec.name)))
    label = ", ".join(f"{n} {a}-{b}" for n, a, b, _ in secs_in) or "no sections"
    rep.head.append(f"measure bars {first}-{last} ({label}): {res.audio.shape[1] / sr:.1f} s, rendered in {res.seconds:.1f} s")

    # ------------------------------------------------ gain staging
    m = res.master
    rep.body.append(f"gain staging: before master {res.premaster_lufs:.1f} LUFS, peak {res.premaster_peak:+.1f} dBFS; "
                    f"master gain {m['gain_db']:+.1f} dB, limiter {m['limiter_gr_db']:.1f} dB, bus clipper "
                    f"{m['clip_over_db']:.1f} dB over on {m['clipped_samples_pct']:.1f}% of samples; final {res.lufs:.1f} LUFS, "
                    f"true peak {res.true_peak:.1f} dBTP")
    rep.data["premaster_peak"] = res.premaster_peak
    rep.data["clipped_pct"] = m["clipped_samples_pct"]
    pre = res.premaster
    top = [t for t in s.tracks if t.kind == "return" or not t.group]
    clip_thr = 10 ** ((m["clip_dbfs"] - m["gain_db"]) / 20.0)
    mask = np.abs(pre).max(axis=0) > clip_thr
    hot = res.premaster_peak > 0.0 or m["clipped_samples_pct"] > 2.0
    rep.data["hot"] = hot

    def ranked(tracks, where):
        rows = []
        for t in tracks:
            x = res.stems.get(t.name)
            if x is None:
                continue
            seg = x[:, where] if where is not None and where.any() else x
            rows.append((_rms_db(seg), _db(np.abs(x).max()), t))
        rows.sort(key=lambda r: -r[0])
        return rows
    where = mask if mask.any() else None
    tops = ranked(top, where)
    what = "where the master clips" if where is not None else "overall"
    rep.body.append(f"  loudest {what}: " + ", ".join(
        f"{t.name}{' (group)' if t.kind == 'group' else ''} {lv:.1f} dB (peak {pk:+.1f})" for lv, pk, t in tops[:4]))
    rep.data["loudest"] = [t.name for _, _, t in tops]
    inner = None
    if tops and tops[0][2].kind == "group":
        g = tops[0][2]
        kids = ranked(_leaves(s, g.name), where)
        inner = kids
        rep.body.append(f"  in {g.name}: " + ", ".join(f"{t.name} {lv:.1f} dB" for lv, _, t in kids[:4]))
    lead = tops[0][2] if tops else None
    lead_txt = ""
    if lead is not None:
        lead_txt = (f"{lead.name}{' (group)' if lead.kind == 'group' else ''}"
                    + (f" (mostly {inner[0][2].name})" if inner else ""))
    if res.premaster_peak > 0.0:
        d = math.ceil(res.premaster_peak + 1.0)
        tip = f"; loudest is {lead_txt}: try track set {lead.name} vol={lead.volume_db - d:g}" if lead is not None else ""
        rep.flag("hot_premaster", f"the mix peaks {res.premaster_peak:+.1f} dBFS before the master (over 0 dBFS): "
                 f"it arrives too hot{tip}")
    if m["clipped_samples_pct"] > 2.0:
        # The master sets its gain for the target loudness, so this is about peaks against loudness
        # (crest), not the fader level: clip or compress the bus whose peaks the clipper is cutting.
        tip = f"; loudest where it cuts is {lead_txt}: clip its peaks (fx {lead.name} add clip 4dB)" if lead is not None else ""
        rep.flag("master_clipper", f"the bus clipper cuts {m['clip_over_db']:.1f} dB on {m['clipped_samples_pct']:.1f}% of samples: "
                 f"the peaks are too high for the loudness, so the master is doing the mix's work{tip}")
    if m["limiter_gr_db"] < -3.0:
        rep.flag("limiter", f"the limiter takes {abs(m['limiter_gr_db']):.1f} dB: tame the peaks in the mix")

    # ------------------------------------------------ layers per bar
    plain = [t for t in s.tracks if t.kind == "track" and not t.mute]
    layers, who = [], []
    for i in range(nb):
        n, names = 0, []
        for t in plain:
            x = res.stems.get(t.name)
            if x is not None and _rms_db(x[:, i * bar_n:(i + 1) * bar_n]) > LAYER_FLOOR_DB:
                n += 1
                names.append(t.name)
        layers.append(n)
        who.append(names)
    rep.data["layers"] = layers
    per = 8 if nb <= 24 else 16
    for i in range(0, nb, per):
        rep.body.append(f"layers bars {first + i}-{min(last, first + i + per - 1)}: " + " ".join(map(str, layers[i:i + per])))
    mpath, mp = load_map(s.info.genre) if s.info.genre else (None, None)
    kinds = map_kinds(mp) if mp else {}
    if not s.info.genre:
        rep.body.append("(no genre: layer, level and bass checks against a reference project skipped)")
    elif not mp:
        rep.body.append(f"(no reference section map for {s.info.genre}; layer, level and bass checks against it skipped)")
    for name, a, b, kind in secs_in:
        seg = layers[a - first:b - first + 1]
        med = float(np.median(seg))
        ref = kinds.get(kind)
        if ref:
            lo, hi = min(ref["layers"]), max(ref["layers"])
            rep.body.append(f"  {name}: median {med:g} layers (min {min(seg)}, max {max(seg)}); reference {kind} {_rng(ref['layers'])}")
            if med < lo - 0.5:
                rep.flag("few_layers", f"too few layers in {name}: median {med:g} per bar, the reference {kind} sections have "
                         f"{_rng(ref['layers'])} (add a layer: a pad, a top loop, a second bass track, a texture)")
            elif med > hi + 2:
                rep.flag("many_layers", f"many layers in {name}: median {med:g} per bar, the reference {kind} sections have "
                         f"{_rng(ref['layers'])}")
        elif kind is None and kinds:
            rep.body.append(f"  {name}: median {med:g} layers (name it intro/build/drop/outro... to compare)")

    # ------------------------------------------------ section levels
    sec_lv = {}
    for name, a, b, kind in secs_in:
        seg = pre[:, (a - first) * bar_n:(b - first + 1) * bar_n]
        sec_lv[name] = _rms_db(seg)
    if len(sec_lv) >= 2:
        top_lv = max(sec_lv.values())
        kinds_here = {k for _, _, _, k in secs_in if k in kinds}
        ref_top = max(max(kinds[k]["level"]) for k in kinds_here) if kinds_here else None
        parts = []
        for name, a, b, kind in secs_in:
            rel = sec_lv[name] - top_lv
            txt = f"{name} {rel:+.1f}"
            if ref_top is not None and kind in kinds:
                rl = [v - ref_top for v in kinds[kind]["level"]]
                txt += f" (reference {kind} {_rng([round(v, 1) for v in rl])})"
                if rel < min(rl) - 4:
                    rep.flag("section_level", f"{name} is {rel:+.1f} dB against the loudest section; the reference {kind} "
                             f"sits at {_rng([round(v, 1) for v in rl])}: it is too quiet")
                elif rel > max(rl) + 4:
                    rep.flag("section_level", f"{name} is {rel:+.1f} dB against the loudest section; the reference {kind} "
                             f"sits at {_rng([round(v, 1) for v in rl])}: it is too loud")
            parts.append(txt)
        rep.body.append("section levels (dB vs the loudest): " + ", ".join(parts))

    # ------------------------------------------------ bass slices in drops
    bass_tracks = {t.name for t in s.tracks if t.kind == "track" and not _drumish(t.name, t.group)}
    for name, a, b, kind in secs_in:
        if kind != "drop":
            continue
        cl = [c for c in s.clips if c.track in bass_tracks and "." in c.sample and a <= c.bars[0] <= b]
        nbars = b - a + 1
        per_bar = len(cl) / nbars
        distinct = len({c.sample for c in cl})
        covered = np.zeros(int(nbars * 4 * 4), bool)          # 16th grid
        for c in cl:
            t0, t1 = s.clip_span(c)
            g0 = int(round((t0 / s.beat_s - (a - 1) * 4) * 4))
            g1 = int(round((t1 / s.beat_s - (a - 1) * 4) * 4))
            covered[max(0, g0):max(0, min(len(covered), g1))] = True
        pct = 100 * covered.mean()
        changes = 0
        seq = sorted(cl, key=lambda c: s.clip_span(c)[0])
        for p, q in zip(seq, seq[1:]):
            changes += p.track != q.track
        line = f"bass slices in {name}: {per_bar:.1f} clips per bar, {distinct} slices, {pct:.0f}% of beats, {changes} track changes"
        ref = kinds.get("drop", {}).get("bass", [])
        if ref:
            line += (f"; reference drops {_rng([e['clips_per_bar'] for e in ref])} per bar, "
                     f"{_rng([e['distinct_slices'] for e in ref])} slices, {_rng([e['beats_covered_pct'] for e in ref])}%")
            lo = min(e["clips_per_bar"] for e in ref)
            if per_bar < lo - 1:
                rep.flag("bass_sparse", f"the bass in {name} changes too little: {per_bar:.1f} slice clips per bar, the reference "
                         f"drops have {_rng([e['clips_per_bar'] for e in ref])} (use pattern with more slices)")
            if distinct < 3 and cl:
                rep.flag("bass_sparse", f"the bass in {name} uses {distinct} slice{'s' if distinct != 1 else ''}; the reference uses "
                         f"{_rng([e['distinct_slices'] for e in ref])}")
        if not cl:
            rep.flag("bass_sparse", f"no sliced bass clips in {name}: riddim drops are a chopped bass (sample ... chop beats 1, then pattern)")
        rep.body.append(line)
        rep.data.setdefault("bass", {})[name] = {"per_bar": per_bar, "distinct": distinct, "covered_pct": pct}

    # ------------------------------------------------ phrases: fills and repeats
    def bar_sig(b):
        return tuple(sorted((c.track, c.sample, round(c.beat, 3), c.beats, c.notes or "") for c in s.clips
                            if c.bars[0] == b and not s.track(c.track).mute))
    for name, a, b, kind in secs_in:
        if kind not in ("drop", "build"):
            continue
        sec = s.section(name)
        for p0 in range(sec.bars[0], sec.bars[1] + 1, 8):
            p1 = min(p0 + 7, sec.bars[1])
            if p1 - p0 < 7 or p1 > last or p0 < first:
                continue
            end_sig = bar_sig(p1)
            if any(bar_sig(x) == end_sig for x in range(p0, p1)) and set(who[p1 - first]) <= set().union(*[set(who[x - first]) for x in range(p0, p1)]):
                rep.flag("no_fill", f"no fill at the end of the phrase {p0}-{p1} in {name}: bar {p1} repeats an earlier bar "
                         f"(change the bass, add a fill hit, cut the drums for a beat)")
        if kind == "drop" and sec.bars[1] - sec.bars[0] + 1 >= 16:
            a0 = sec.bars[0]
            if a0 >= first and a0 + 15 <= last:
                same = all(bar_sig(a0 + i) == bar_sig(a0 + 8 + i) for i in range(8))
                if same:
                    rep.flag("drop_repeats", f"the second 8 bars of {name} ({a0 + 8}-{a0 + 15}) repeat the first: "
                             f"change the bass pattern or add a layer")

    # ------------------------------------------------ key
    from .commands import key_note, note_name
    from .edit import measure_root
    seen = {}
    if not s.info.key:
        rep.body.append("key: not checked, the song has no key")
    for c in s.clips if s.info.key else []:
        if c.is_note or not (first <= c.bars[0] <= last) or c.sample in seen:
            continue
        t = s.track(c.track)
        sd = s.sample(c.sample)
        if _drumish(c.track, t.group, c.sample, sd.from_.split("/")[-1]):
            continue
        smp = r0.editor.get(c.sample)
        secs = smp.x.shape[1] / smp.sr
        note = ""
        if secs < 0.09:
            continue
        if secs <= 4.0:
            root = measure_root(smp.x, smp.sr)
            if root is None:
                continue
            kn = key_note(root, s.info.key)
            seen[c.sample] = (note_name(root), kn)
        else:
            from .sample_analysis import chroma_key
            pc, mode, corr = chroma_key(smp.x.mean(axis=0), smp.sr)
            if pc is None or corr < 0.6:
                continue
            from .commands import key_fits, NOTE_NAMES
            ok = key_fits(pc, mode, s.info.key)
            kn = "" if ok else f"reads as {NOTE_NAMES[pc]} {mode}, not {s.info.key}"
            seen[c.sample] = (f"{NOTE_NAMES[pc]} {mode}", kn)
        if seen[c.sample][1]:
            rep.flag("out_of_key", f"{c.sample} (on {c.track}) measures {seen[c.sample][0]}: {seen[c.sample][1]}")
    if seen:
        rep.body.append("key: " + ", ".join(f"{k} {v[0]}" + (" OUT" if v[1] else "") for k, v in list(seen.items())[:12])
                        + (f" (+{len(seen) - 12} more)" if len(seen) > 12 else ""))

    # ------------------------------------------------ clipping
    peaks, over = {}, {}
    for i, c in enumerate(s.clips):
        if not (first <= c.bars[0] <= last):
            continue
        if c.sample not in peaks:
            peaks[c.sample] = _db(np.abs(r0.editor.get(c.sample).x).max())
        pk = peaks[c.sample] + c.gain_db
        if pk > 0.05:
            o = over.setdefault((c.track, c.sample), [pk, []])
            o[0] = max(o[0], pk)
            o[1].append(i)
    for (track, smp), (pk, idx) in over.items():
        which = f"clip [{idx[0]}]" if len(idx) == 1 else f"{len(idx)} clips ([{idx[0]}] ...)"
        rep.flag("clip_peak", f"{which} on {track} play {smp} at {pk:+.1f} dBFS: lower their gain= or add normalize "
                 f"to {smp.split('.')[0]}")
    for t in s.tracks:
        x = res.stems.get(t.name)
        if x is None:
            continue
        pk = _db(np.abs(x).max())
        if pk > 0.05:
            rep.flag("track_peak", f"{t.name}{' (group)' if t.kind == 'group' else ''} peaks {pk:+.1f} dBFS after its fader: "
                     f"turn it down (track set {t.name} vol={t.volume_db - math.ceil(pk + 1):g}) or clip it")

    # ------------------------------------------------ genre check
    if not s.info.genre:
        rep.body.append("genre check: skipped, the song has no genre (song genre=<id>)")
    else:
        import genre_check as gc
        from check import Report as GR
        g = tomllib.loads((GENRES / f"{s.info.genre}.toml").read_text(encoding="utf-8"))
        gr = GR()
        gc.run(gr, res.audio, sr, g, bpm=s.info.bpm)
        npass = sum(1 for ln in gr.lines if ln.startswith("PASS"))
        bad = [ln for ln in gr.lines if ln.startswith(("WARN", "FAIL"))]
        rep.body.append(f"genre check ({s.info.genre} [measured]): {npass} pass, {gr.warns} warn, {gr.fails} fail")
        rep.body += [f"  {ln}" for ln in bad]
        if gr.fails:
            rep.flag("genre", f"{gr.fails} genre check{'s' if gr.fails != 1 else ''} failed (see genre check above)")
    if mpath:
        rep.data["map"] = str(mpath)
    return rep


def _leaves(song, group):
    out = []
    for t in song.children(group):
        out += _leaves(song, t.name) if t.kind == "group" else [t]
    return out


def _drumish(*names) -> bool:
    t = " ".join(n.lower() for n in names if n)
    return any(w in t for w in DRUM_WORDS)
