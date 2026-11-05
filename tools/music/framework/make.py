"""Plan -> song -> render + checks.

    python tools/music/framework/make.py tools/music/songs/riddim_example.plan.toml --seed 1 [--out DIR] [--no-render]

Builds the compose.Song from the plan, the genre file and the seed (roll.py, parts/), gets each
track's instrument from framework.sound.build(genre, part, words, rng, bpm), puts the specs in
Song.instruments, sets the master loudness from the genre's [mix] and [measured] loudness, renders
with the existing render path (render.render_one, which takes the plugin render lock) and runs the
existing checks. The roll log goes into the render folder as rolls.txt.

Sound interface: build() is called once per track. `part` is the track name: drums, sub, growl,
growl_answer (the second bass voice), lead, pad, impact, riser, or a hand-written part's name.
`words` is plan [sounds] for that track, else for the part that wrote it (growl_answer -> growl,
impact and riser -> fx). When framework.sound can't be imported, or raises for a track,
framework/sound_fallback.py gives a catalogue instrument and the log says so.

A part writer that raises fails its own track only: the error is logged and the rest renders.
"""
from __future__ import annotations

import json
import random
import sys
import traceback
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))

from compose import Note, Song, Track  # noqa: E402
from framework import genre as G  # noqa: E402
from framework import plan as P  # noqa: E402
from framework import sound_fallback  # noqa: E402
from framework.parts import WRITERS  # noqa: E402
from framework.parts.common import bar_beat, in_range  # noqa: E402
from framework.roll import roll  # noqa: E402

PARENT_PART = {"growl_answer": "growl", "impact": "fx", "riser": "fx"}
# Track name -> the part name framework.sound builds for it. None = no recipe fits; use the fallback
# (the impact track plays GM crash + kick notes, which a drum kit covers).
SOUND_PART = {"growl_answer": "growl", "impact": None}
# GM drum note -> drum piece in the genre's [drums] recipes. Notes not listed stay on a "drums_kit"
# track played by the fallback kit.
DRUM_PIECE = {36: "kick", 38: "snare", 39: "snare", 40: "snare", 42: "hat_closed", 44: "hat_closed",
              46: "hat_open", 37: "perc"}
PART_RANGES = {"sub": (28, 44), "growl": (40, 60), "pad": (48, 72)}
REGISTER_RANGES = {"low": (36, 55), "mid": (48, 67), "high": (58, 72)}


def load_sound(log):
    try:
        from framework import sound  # noqa: F401
        log.append("sound: framework.sound")
        return sound
    except ImportError as e:
        log.append(f"sound: framework.sound not importable ({e}); using framework.sound_fallback for every track")
        return None


def master_target(genre, log):
    mix = genre.sec("mix").get("loudness_lufs") or {}
    meas = genre.sec("measured").get("integrated_lufs") or {}
    vals = [v for v in (mix.get("common"), meas.get("median")) if isinstance(v, (int, float))]
    if not vals:
        log.append("master: genre gives no loudness, keeping -16 LUFS")
        return -16.0
    t = sum(vals) / len(vals)
    if "min" in mix and "max" in mix:
        t = min(max(t, mix["min"]), mix["max"])
    t = round(t, 1)
    log.append(f"master: target {t} LUFS (mean of [mix] common {mix.get('common')} and [measured] median "
               f"{meas.get('median')}, inside [mix] {mix.get('min')} to {mix.get('max')})")
    return t


def hand_part(name, spec, plan, rolls, song, log):
    """A part the plan writes as notes: note text repeats through every section that lists the part,
    restarting at each section; a list of [start, dur, pitch, vel] is used at those beats as written."""
    secs = [s for s in rolls["sections"] if name in s["parts"]]
    if isinstance(spec["notes"], list):
        notes = P.notes_from_list(spec["notes"], name)
    else:
        events, bars = P.parse_note_text(spec["notes"])
        if name in PART_RANGES:                       # bass and pad parts keep the genre's register
            lo, hi = PART_RANGES[name]
        elif name == (plan.get("hook") or {}).get("part"):
            lo, hi = rolls["hook_range"]              # the plan's register, capped under the bright pluck
        else:
            lo, hi = REGISTER_RANGES[spec.get("register", "mid")]
        mid = (lo + hi) / 2
        best = min(range(1, 7), key=lambda o: abs(sorted(e.pitch(rolls["scale"], o) for e in events)[len(events) // 2] - mid))
        notes = []
        for s in secs:
            t0, t1 = bar_beat(s["start_bar"]), bar_beat(s["start_bar"] + s["bars"])
            k = 0
            while t0 + k * bars * 4 < t1 - 1e-6:
                for e in events:
                    t = t0 + k * bars * 4 + e.start
                    if t < t1 - 1e-6:
                        notes.append(Note(t, min(e.dur * 0.95, t1 - t), e.pitch(rolls["scale"], best),
                                          int(70 + 40 * s["energy"])))
                k += 1
        log.append(f"part {name}: written by the plan, {len(events)} notes over {bars} bars, octave {best}, "
                   f"in {len(secs)} sections")
    role = {"sub": "bass", "growl": "bass", "drums": "drums", "pad": "pad"}.get(name, "melody")
    level = {"sub": -4.0, "growl": -5.0, "pad": -13.0}.get(name, -9.0)
    return [Track(name, name, notes=notes, role=role, level_db=level, sends={"plate": 0.2 if role != "bass" else 0.05})]


def split_drums(t, pieces, song, genre, words, rng, bpm, log):
    """framework.sound gives one spec per drum piece. The drum writer's single GM-note track becomes one
    track per piece, each note moved to the pitch that plays that piece; other GM notes (crash, toms)
    stay on a drums_kit track played by the fallback kit."""
    by_piece, rest = {}, []
    for x in t.notes:
        piece = DRUM_PIECE.get(x.pitch)
        if piece in pieces:
            by_piece.setdefault(piece, []).append(x)
        else:
            rest.append(x)
    out = []
    for piece, notes in by_piece.items():
        spec = pieces[piece]
        name = f"fw_drums_{piece}"
        song.instruments[name] = spec
        play = int(spec.get("note", notes[0].pitch))
        out.append(Track(f"drums_{piece}", name, notes=[Note(x.start, x.dur, play, x.vel, dict(x.opts)) for x in notes],
                         level_db=t.level_db, pan=t.pan, sends=dict(t.sends), fx=list(t.fx), role="drums",
                         cc=list(t.cc), duck=t.duck, automation=dict(t.automation)))
        log.append(f"sound drums_{piece}: framework.sound -> {spec.get('recipe', '?')}"
                   f" note {play}, {len(notes)} hits")
    if rest:
        spec = sound_fallback.build(genre, "drums", words, rng, bpm)
        song.instruments["fw_drums_kit"] = spec
        out.append(Track("drums_kit", "fw_drums_kit", notes=rest, level_db=t.level_db, pan=t.pan,
                         sends=dict(t.sends), role="drums"))
        log.append(f"sound drums_kit: fallback -> {spec.get('_fallback')} for GM notes "
                   f"{sorted({x.pitch for x in rest})}, {len(rest)} hits")
    return out


def hold_riser(t, log):
    """The noise riser recipe rises over one held note; the riser writer steps a new note each beat.
    Back-to-back notes become one held note per run, so the patch's own rise plays through."""
    held = []
    for x in sorted(t.notes, key=lambda x: x.start):
        if held and x.start - (held[-1].start + held[-1].dur) < 0.1:
            last = held[-1]
            held[-1] = Note(last.start, x.start + x.dur - last.start, last.pitch, max(last.vel, x.vel), dict(last.opts))
        else:
            held.append(Note(x.start, x.dur, x.pitch, x.vel, dict(x.opts)))
    log.append(f"track {t.name}: {len(t.notes)} stepped notes held as {len(held)} for the noise riser")
    t.notes = held


def build_song(plan_path, seed):
    log = []
    plan = P.load(plan_path)
    genre = G.load(plan["genre"], plan.get("blend"))
    rolls, rlog = roll(plan, genre, seed)
    bpm = rolls["bpm"]
    song = Song(f"{plan['_name']}_s{seed}", bpm=bpm, intro_bars=0, loop_bars=rolls["total_bars"], seed=seed,
                key=rolls["key"])
    song.passes = 1               # a one-shot song, not a loop (engine keeps pass 1 when passes == 1)
    song.master = {"target_lufs": master_target(genre, log)}
    song.sections = {f"{i + 1} {s['name']}": (s["start_bar"], s["start_bar"] + s["bars"])
                     for i, s in enumerate(rolls["sections"])}
    song.sections[f"{len(rolls['sections']) + 1} tail"] = (rolls["song_bars"], rolls["total_bars"])

    hand = dict(plan["parts"])
    hook = plan.get("hook") or {}
    if hook.get("notes") and hook["part"] not in hand:
        hand[hook["part"]] = {"notes": hook["notes"], "register": hook.get("register", "mid")}
        log.append(f"hook: plan notes used as the {hook['part']} part")
    used = []
    for s in rolls["sections"]:
        for p in s["parts"]:
            if p not in used:
                used.append(p)
    tracks, failed = [], []
    for part in used:
        try:
            if part in hand:
                new = hand_part(part, hand[part], plan, rolls, song, log)
            elif part in WRITERS:
                new = WRITERS[part](plan, genre, rolls, song)
            else:
                raise ValueError(f"no writer for part '{part}' and no [parts.{part}] notes in the plan; "
                                 f"writers: {', '.join(WRITERS)}")
            for t in new:
                bad = [x for x in t.notes if not (x.dur > 0 and x.start >= 0 and 0 <= x.pitch <= 127)]
                if bad:
                    raise ValueError(f"track {t.name}: {len(bad)} bad notes, first {bad[0]}")
            tracks += new
            log.append(f"part {part}: " + ", ".join(f"{t.name} {len(t.notes)} notes" for t in new))
        except Exception as e:
            failed.append(part)
            where = traceback.extract_tb(e.__traceback__)[-1]
            log.append(f"FAIL part {part}: {type(e).__name__}: {e} ({Path(where.filename).name}:{where.lineno}); "
                       "track left out, the rest renders")

    sound = load_sound(log)
    kept = []
    for t in list(tracks):
        words = plan["sounds"].get(t.name) or plan["sounds"].get(PARENT_PART.get(t.name, ""), "")
        rng = random.Random(seed * 31 + zlib.crc32(t.name.encode()))
        spec, src = None, None
        sound_part = SOUND_PART.get(t.name, t.name)
        if sound is not None and sound_part is None:
            log.append(f"sound {t.name}: no recipe for this track; using the fallback")
        elif sound is not None:
            try:
                spec, src = sound.build(genre, sound_part, words, rng, bpm), "framework.sound"
            except Exception as e:
                log.append(f"sound {t.name}: framework.sound failed ({type(e).__name__}: {e}); using the fallback")
        if spec is not None and t.name == "drums" and all(isinstance(v, dict) for v in spec.values()):
            kept += split_drums(t, spec, song, genre, words, rng, bpm, log)
            continue
        if spec is not None and spec.get("recipe") == "noise_riser":
            hold_riser(t, log)
        if spec is None:
            try:
                spec, src = sound_fallback.build(genre, t.name, words, rng, bpm), "fallback"
                t.fx = list(t.fx) + sound_fallback.track_fx(t.name)
            except Exception as e:
                log.append(f"FAIL sound {t.name}: fallback failed too ({type(e).__name__}: {e}); track left out")
                continue
        name = f"fw_{t.name}"
        song.instruments[name] = spec
        t.instrument = name
        log.append(f"sound {t.name}: {src}" + (f" -> {spec.get('_fallback')}" if spec.get("_fallback") else "")
                   + (f"  (words: {words})" if words else ""))
        kept.append(t)
    names = {t.name for t in kept}
    for t in kept:
        if t.duck and t.duck.get("source") == "drums" and "drums" not in names and "drums_kick" in names:
            t.duck = dict(t.duck, source="drums_kick")      # the drums were split per piece; duck to the kick
        if t.duck and t.duck.get("source") not in names:
            log.append(f"track {t.name}: duck source {t.duck['source']} is missing, ducking off")
            t.duck = None
    song.tracks = kept
    from framework import mix as MX
    MX.apply(song, genre.id, log)
    song.check_skip = check_skips(genre, rolls, log)
    log += rolls.get("writer_log", [])
    return song, plan, genre, rolls, rlog, log


def check_skips(genre, rolls, log):
    """Game-only lines of check.py that a framework song skips, with the reason (check.py reads
    Song.check_skip). The band balance line compares against a game music curve; the genre check's
    band balance compares against the genre's measured tracks. Sudden entrances flag a loud window
    after a quiet one, which is what a drop after a gap is meant to do."""
    skip = {}
    meas = genre.sec("measured")
    if all(f"band_{b}_percent" in meas for b in ("sub", "low", "mid", "presence", "air")):
        skip["band balance vs reference"] = ("framework song: the genre check's band balance compares the bands "
                                             "with the genre's measured tracks")
    drops = [s for s in rolls["sections"] if s["kind"] in ("drop", "false_drop")]
    if rolls.get("gap_beats") and drops:
        skip["sudden entrances"] = (f"framework song: the plan puts {rolls['gap_beats']:g} beats of silence before "
                                    f"{len(drops)} drops, so a loud entrance after quiet is wanted")
    for k, v in skip.items():
        log.append(f"check skip {k}: {v}")
    return skip


def summary(song, rolls):
    return {"name": song.name, "seed": rolls["seed"], "bpm": rolls["bpm"], "key": rolls["key"],
            "swing": rolls["swing"], "chords": rolls["chords"], "seconds": round(song.sec(song.loop_beats), 2),
            "target_lufs": song.master.get("target_lufs"),
            "sections": [{k: s[k] for k in ("name", "kind", "bars", "energy", "parts", "start_bar")}
                         | {"drums": (s.get("drum_pattern") or {}).get("name"),
                            "bass": (s.get("bass_rhythm") or {}).get("name"), "detail": s.get("drum_detail")}
                         for s in rolls["sections"]],
            "rules": rolls["rule_rows"], "layers": rolls["layers"], "fill": rolls["fill"],
            "gap_beats": rolls["gap_beats"], "silence": rolls["silence"],
            "tracks": {t.name: {"instrument": t.instrument, "notes": len(t.notes)} for t in song.tracks}}


def main(argv=None):
    import argparse
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("plan")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--out")
    ap.add_argument("--no-render", action="store_true", help="build and log the song, skip the render")
    a = ap.parse_args(argv)
    try:
        song, plan, genre, rolls, rlog, log = build_song(a.plan, a.seed)
    except (P.PlanError, G.GenreError) as e:
        print(f"plan error: {e}")
        return 2
    from paths import REPORTS
    out = Path(a.out) if a.out else REPORTS / song.name
    out.mkdir(parents=True, exist_ok=True)
    text = "\n".join(["# rolls"] + rlog + ["", "# make"] + log) + "\n"
    (out / "rolls.txt").write_text(text, encoding="utf-8")
    (out / "rolls.json").write_text(json.dumps(summary(song, rolls), indent=1, default=str), encoding="utf-8")
    print(text)
    if a.no_render:
        return 0
    import render
    fails = render.render_one(song.name, out=out, song=song)
    fails += framework_checks(song, genre, rolls, out)
    return 1 if fails else 0


def framework_checks(song, genre, rolls, out):
    """Genre check and sameness check on the rendered song. Writes <name>_framework_check.txt next to the
    existing check report and returns the FAIL count (both checks only WARN or flag)."""
    import soundfile as sf
    from check import Report
    from framework import genre_check, sameness
    rep = Report()
    wav = out / f"{song.name}_loop.wav"
    if not wav.exists():
        rep.add("FAIL", "genre check", f"{wav.name} not found in {out}")
    else:
        audio, sr = sf.read(wav, always_2d=True, dtype="float32")
        genre_check.run(rep, audio.T, sr, genre, bpm=song.bpm, first_bar_s=0.0, beats_per_bar=song.beats_per_bar)
    fp = sameness.fingerprint(song, rolls, song.instruments)
    sameness.check(rep, fp, HERE / "songs" / "fingerprints.json")
    text = f"framework checks: {song.name}\n\n" + rep.text()
    (out / f"{song.name}_framework_check.txt").write_text(text + "\n", encoding="utf-8")
    print("\n" + text)
    return rep.fails


if __name__ == "__main__":
    sys.exit(main())
