"""What a command changed in the song, in plain words, and the log of those changes
(docs/editor.md, part 4).

    items = diff(old_song, new_song)       # [Change(subject, detail, text, touched), ...]
    log = ChangesLog(folder)               # reports/daw/<song>/changes.jsonl
    log.add(who, command, items); log.since_mark("claude", "changes")

Each line of changes.jsonl is one JSON object:
    {"n": 12, "time": "2026-11-05 22:04:11", "who": "user", "command": "track set hat vol=-6dB",
     "changed": [{"subject": "hat volume", "detail": "-3 dB -> -6 dB", "text": "hat volume -3 dB -> -6 dB",
                  "touched": ["track:hat"]}]}
or a mark an agent leaves:
    {"n": 13, "time": "...", "who": "claude", "mark": "changes"}     (it read the changes)
    {"n": 14, "time": "...", "who": "claude", "mark": "done"}        (it ended its turn)
"""
from __future__ import annotations

import json
import time
from collections import Counter
from dataclasses import asdict, dataclass, field
from pathlib import Path

from .song import Clip, Song, clip_fields


@dataclass
class Change:
    subject: str                 # "hat volume", "zap clips"
    detail: str                  # "-3 dB -> -6 dB", "removed 1 in bar 34"
    text: str                    # the line `changes` prints: "hat volume -3 dB -> -6 dB"
    touched: list = field(default_factory=list)    # ["track:hat"], ["sample:bass"], ["song"]


def _g(v) -> str:
    return f"{v:g}" if isinstance(v, float) else str(v)


def _bars_text(bars: list[int]) -> str:
    lo, hi = min(bars), max(bars)
    return f"bar {lo}" if lo == hi else f"bars {lo}-{hi}"


def _clip_pos(c: Clip) -> float:
    return (c.bars[0] - 1) * 4.0 + (c.beat - 1.0)


def _clip_key(c: Clip, offset=0.0):
    """A hashable clip without its place (for 'moved' checks)."""
    d = clip_fields(c)
    for k in ("bars", "beat", "beats", "track"):
        d.pop(k)
    d["len"] = c.beats if c.beats is not None else (c.bars[1] - c.bars[0] + 1) * 4.0 - (c.beat - 1.0)
    return tuple(sorted((k, json.dumps(v)) for k, v in d.items()))


def _clip_full(c: Clip):
    return tuple(sorted((k, json.dumps(v)) for k, v in clip_fields(c).items()))


def _clip_changes(track: str, old: list[Clip], new: list[Clip]) -> list[Change]:
    oc, nc = Counter(_clip_full(c) for c in old), Counter(_clip_full(c) for c in new)
    gone_k, came_k = oc - nc, nc - oc
    if not gone_k and not came_k:
        return []
    def take(clips, left):
        out = []
        for c in clips:
            k = _clip_full(c)
            if left[k] > 0:
                left[k] -= 1
                out.append(c)
        return out
    gone, came = take(old, gone_k), take(new, came_k)
    touched = [f"track:{track}"]
    subj = f"{track} clips"

    def n_clips(n):
        return f"{n} {track} clip{'s' if n != 1 else ''}"
    if gone and len(gone) == len(came):
        # moved: the same clips, all shifted by one offset
        g = sorted(gone, key=_clip_pos)
        c2 = sorted(came, key=_clip_pos)
        d = _clip_pos(c2[0]) - _clip_pos(g[0])
        if all(_clip_key(a) == _clip_key(b) and abs(_clip_pos(b) - _clip_pos(a) - d) < 1e-6 for a, b in zip(g, c2)):
            spans = [b for c in came for b in c.bars]
            where = _bars_text(spans)
            one = "clip" if len(came) == 1 else f"{len(came)} clips"
            return [Change(subj, f"moved to {where}", f"{track} {one} now {where}", touched)]
        if len(gone) == 1:
            a, b = gone[0], came[0]
            bits = []
            for k in ("sample", "beats", "gain_db", "start", "loop", "fade_in_ms", "fade_out_ms", "reverse", "notes",
                      "octave", "glide_ms", "velocity", "release_ms", "bars", "beat"):
                va, vb = getattr(a, k), getattr(b, k)
                if va != vb:
                    name = {"gain_db": "gain", "fade_in_ms": "fade in", "fade_out_ms": "fade out", "glide_ms": "glide",
                            "release_ms": "release", "beats": "length"}.get(k, k)
                    bits.append(f"{name} {_g(va) if va is not None else 'to bar end'} -> {_g(vb) if vb is not None else 'to bar end'}")
            where = _bars_text([a.bars[0]])
            return [Change(f"{track} clip in {where}", ", ".join(bits), f"{track} clip in {where}: {', '.join(bits)}", touched)]
        where = _bars_text([c.bars[0] for c in came])
        return [Change(subj, f"changed {len(came)} in {where}", f"changed {n_clips(len(came))} in {where}", touched)]
    out = []
    if gone:
        where = _bars_text([c.bars[0] for c in gone])
        out.append(Change(subj, f"removed {len(gone)} in {where}", f"removed {n_clips(len(gone))} in {where}", touched))
    if came:
        where = _bars_text([c.bars[0] for c in came])
        out.append(Change(subj, f"added {len(came)} in {where}", f"added {n_clips(len(came))} in {where}", touched))
    return out


def _list_change(a: list, b: list) -> str:
    if b[:len(a)] == a and len(b) == len(a) + 1:
        return f"added {b[-1]}"
    if len(a) == len(b) + 1:
        for i in range(len(a)):
            if a[:i] + a[i + 1:] == b:
                return f"removed {a[i]}"
    if len(a) == len(b):
        diffs = [i for i in range(len(a)) if a[i] != b[i]]
        if len(diffs) == 1:
            i = diffs[0]
            return f"{i + 1}. {a[i]} -> {b[i]}"
    return f"{' | '.join(a) or 'none'} -> {' | '.join(b) or 'none'}"


def diff(old: Song | None, new: Song | None) -> list[Change]:
    """The changes from old to new, one per thing that changed."""
    if old is None and new is None:
        return []
    if old is None:
        i = new.info
        bpm = f"{i.bpm:g} BPM" if i.bpm else "no BPM yet"
        return [Change("song", "started", f"new song: {bpm}, {i.key or 'no key yet'}, {i.bars} bars", ["song"])]
    if new is None:
        return [Change("song", "file removed", "song file removed", ["song"])]
    out: list[Change] = []
    for k, unit in (("bpm", " BPM"), ("key", ""), ("bars", " bars"), ("genre", ""), ("name", "")):
        a, b = getattr(old.info, k), getattr(new.info, k)
        if a != b:
            ta = f"{_g(a)}{unit}" if a not in (None, "") else "not set"
            tb = f"{_g(b)}{unit}" if b not in (None, "") else "not set"
            out.append(Change(f"song {k}", f"{ta} -> {tb}", f"song {k} {ta} -> {tb}", ["song"]))
    osec = {s.name: s.bars for s in old.info.sections}
    nsec = {s.name: s.bars for s in new.info.sections}
    for n in nsec:
        if n not in osec:
            out.append(Change(f"section {n}", "added", f"section {n} added, bars {nsec[n][0]}-{nsec[n][1]}", [f"section:{n}"]))
        elif osec[n] != nsec[n]:
            d = f"bars {osec[n][0]}-{osec[n][1]} -> {nsec[n][0]}-{nsec[n][1]}"
            out.append(Change(f"section {n}", d, f"section {n} {d}", [f"section:{n}"]))
    for n in osec:
        if n not in nsec:
            out.append(Change(f"section {n}", "removed", f"section {n} removed", [f"section:{n}"]))
    for n, sd in new.samples.items():
        o = old.samples.get(n)
        src = sd.from_.split("/")[-1]
        if o is None:
            out.append(Change(f"sample {n}", "added", f"sample {n} added: {src}" + (f" | {', '.join(sd.edits)}" if sd.edits else ""),
                              [f"sample:{n}"]))
            continue
        if o.from_ != sd.from_:
            d = f"{o.from_.split('/')[-1]} -> {src}"
            out.append(Change(f"sample {n} source", d, f"sample {n} source {d}", [f"sample:{n}"]))
        if o.edits != sd.edits:
            d = _list_change(o.edits, sd.edits)
            out.append(Change(f"sample {n} edits", d, f"sample {n} edits: {d}", [f"sample:{n}"]))
    for n in old.samples:
        if n not in new.samples:
            out.append(Change(f"sample {n}", "removed", f"sample {n} removed", [f"sample:{n}"]))
    otr = {t.name: t for t in old.tracks}
    ntr = {t.name: t for t in new.tracks}
    for n, t in ntr.items():
        tt = [f"track:{n}"]
        o = otr.get(n)
        if o is None:
            out.append(Change(f"{t.kind} {n}", "added", f"{t.kind} {n} added", tt))
            continue
        if o.volume_db != t.volume_db:
            d = f"{o.volume_db:g} dB -> {t.volume_db:g} dB"
            out.append(Change(f"{n} volume", d, f"{n} volume {d}", tt))
        if o.pan != t.pan:
            d = f"{o.pan:g} -> {t.pan:g}"
            out.append(Change(f"{n} pan", d, f"{n} pan {d}", tt))
        if o.mute != t.mute:
            d = "muted" if t.mute else "unmuted"
            out.append(Change(n, d, f"{n} {d}", tt))
        if o.group != t.group:
            d = f"{o.group or 'master'} -> {t.group or 'master'}"
            out.append(Change(f"{n} output", d, f"{n} output {d}", tt))
        if o.sends != t.sends:
            parts = []
            for r in sorted(set(o.sends) | set(t.sends)):
                a, b = o.sends.get(r), t.sends.get(r)
                if a != b:
                    parts.append(f"{r} {'off' if a is None else f'{a:g} dB'} -> {'off' if b is None else f'{b:g} dB'}")
            d = ", ".join(parts)
            out.append(Change(f"{n} sends", d, f"{n} sends: {d}", tt))
        if o.sidechain != t.sidechain:
            d = ("off" if not t.sidechain else f"ducked by {t.sidechain.get('from')}") if o.sidechain else f"ducked by {t.sidechain.get('from')}"
            if o.sidechain and t.sidechain and o.sidechain.get("from") == t.sidechain.get("from"):
                d = "settings changed"
            out.append(Change(f"{n} sidechain", d, f"{n} sidechain {d}", tt))
        if o.fx != t.fx:
            d = _list_change(o.fx, t.fx)
            out.append(Change(f"{n} effects", d, f"{n} effects: {d}", tt))
    for n, o in otr.items():
        if n not in ntr:
            out.append(Change(f"{o.kind} {n}", "removed", f"{o.kind} {n} removed", [f"track:{n}"]))
    names = list(dict.fromkeys([c.track for c in old.clips] + [c.track for c in new.clips]))
    for n in names:
        out += _clip_changes(n, [c for c in old.clips if c.track == n], [c for c in new.clips if c.track == n])
    oa = {(a.track, a.param, json.dumps(a.fx)): a.lfo or a.points for a in old.automation}
    na = {(a.track, a.param, json.dumps(a.fx)): a.lfo or a.points for a in new.automation}
    for k in list(dict.fromkeys(list(oa) + list(na))):
        if oa.get(k) == na.get(k):
            continue
        d = "added" if k not in oa else "removed" if k not in na else "changed"
        param = "volume" if k[1] == "volume_db" else k[1]
        out.append(Change(f"{k[0]} {param} automation", d, f"{k[0]} {param} automation {d}", [f"track:{k[0]}"]))

    def clip_groups(song):
        g = {}
        for c in song.automation_clips:
            g.setdefault((c["track"], c["param"], json.dumps(c.get("fx"))), []).append(c)
        return g

    oc, nc = clip_groups(old), clip_groups(new)
    for k in list(dict.fromkeys(list(oc) + list(nc))):
        if oc.get(k) == nc.get(k):
            continue
        d = "added" if k not in oc else "removed" if k not in nc else "changed"
        param = "volume" if k[1] == "volume_db" else k[1]
        out.append(Change(f"{k[0]} {param} automation clip", d, f"{k[0]} {param} automation clip {d}", [f"track:{k[0]}"]))
    return out


class ChangesLog:
    """reports/daw/<song>/changes.jsonl: every change with who made it, and the agents' marks."""

    def __init__(self, folder: Path):
        self.path = Path(folder) / "changes.jsonl"

    def entries(self) -> list[dict]:
        if not self.path.exists():
            return []
        out = []
        for ln in self.path.read_text(encoding="utf-8").splitlines():
            try:
                out.append(json.loads(ln))
            except ValueError:
                continue
        return out

    def _append(self, d: dict):
        rows = self.entries()
        d = {"n": (rows[-1]["n"] + 1) if rows else 1, "time": time.strftime("%Y-%m-%d %H:%M:%S"), **d}
        self.path.parent.mkdir(parents=True, exist_ok=True)
        with open(self.path, "a", encoding="utf-8", newline="\n") as f:
            f.write(json.dumps(d, ensure_ascii=False) + "\n")
        return d

    def add(self, who: str, command: str, items: list[Change]):
        return self._append({"who": who, "command": command, "changed": [asdict(c) for c in items]})

    def mark(self, who: str, mark: str):
        return self._append({"who": who, "mark": mark})

    def since_mark(self, who: str, mark: str, rows=None) -> list[dict]:
        """Changes made by others than `who` after `who`'s last mark of that kind."""
        rows = self.entries() if rows is None else rows
        last = 0
        for r in rows:
            if r.get("who") == who and r.get("mark") == mark:
                last = r["n"]
        return [r for r in rows if r["n"] > last and "mark" not in r and r.get("who") != who]
