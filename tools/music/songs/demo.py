"""Demo: 2-bar intro + 16-bar loop, 120 BPM funk in B dorian. Drums, slap bass, clav, pad,
whistle lead, brass stabs. Exercises swing, ghost notes, fills, humanise, voice leading, an intro
filter sweep, lo-fi grit, tape and sidechain ducking."""
import pedalboard as pb

from compose import Song, Note, Scale, progression, drum_pattern, fill, swing, humanize, melody, shift, repeat
from fx import Curve, auto_filter, lofi, tape
from sampler import render_break, ScratchSampler

SEED = 20261104


def build():
    s = Song("demo", bpm=120, intro_bars=2, loop_bars=16, seed=SEED)
    L0 = s.intro_beats                      # loop start (beat 8)
    prog = ["Bm9", "E9", "Gmaj9", "F#7#9"]

    # ---- drums: funk groove with ghost notes, swung 16ths, fills every 8 bars
    groove = {
        "kick":  "x..x..x...x..x..",
        "snare": "....X..g.g..X..g",
        "hat":   "xgxgxgxgxgxgxgxo",
    }
    intro = drum_pattern({"kick": "x.......x.......", "hat": "x.x.x.x.x.x.x.x."}, bars=2, start=0)
    loop = []
    for b in range(16):
        if b in (7, 15):
            loop += drum_pattern({"kick": "x..x..x.", "snare": "....X..g", "hat": "xgxgxgxg"}, bars=1, start=L0 + b * 4,
                                 steps_per_beat=4, beats_per_bar=2)
            loop += [x for x in fill("toms", start=L0 + b * 4 + 2, beats=2, seed=SEED + b) if x.start < L0 + (b + 1) * 4 - 1e-6]
        else:
            loop += drum_pattern(groove, bars=1, start=L0 + b * 4)
    loop += [Note(L0, 1.0, 49, 110)]                       # crash on the loop downbeat
    drums = humanize(swing(intro + loop, amount=0.35, grid=0.25), seed=SEED, timing_ms=6, vel=8, bpm=s.bpm)
    s.track("drums", "drumkit", notes=drums, role="drums", level_db=-1.0, sends={"room": 0.18},
            fx=[pb.Compressor(-16, 3, 4, 90), lofi(bits=12, rate=26040, mix=0.35)],
            automation={"highpass": Curve([(0, 1500), (L0, 25)], "exp")})

    # ---- chords (voice-led), one per bar
    chords, cmap = progression(prog * 4, beats_each=4, start=L0, style="drop2", low=59, high=83, vel=70)
    s.chords = cmap
    # clav: offbeat 16th stabs taken from the voiced chords
    clav = []
    for b in range(16):
        voicing = [x.pitch for x in chords if abs(x.start - (L0 + b * 4)) < 1e-6]
        for step in (2, 6, 7, 10, 14):
            for p in voicing:
                clav.append(Note(L0 + b * 4 + step * 0.25, 0.18, p, 84 if step in (6, 14) else 70))
    s.track("clav", "clavisynth", notes=humanize(swing(clav, 0.35, 0.25), SEED + 1, 5, 6, s.bpm), role="keys",
            level_db=-7.0, pan=-0.35, sends={"plate": 0.12}, fx=[pb.HighpassFilter(180)])

    # ---- pad: sustained voicings, quiet, wide
    pad, _ = progression(prog * 4, beats_each=4, start=L0, style="close", low=60, high=79, vel=60)
    s.track("pad", "surge_pad_strings", notes=pad, role="chords", level_db=-15.0, sends={"plate": 0.35},
            fx=[pb.HighpassFilter(220)], duck={"source": "drums", "depth_db": 3, "release_ms": 140})

    # ---- slap bass: syncopated octaves
    bass = []
    roots = {"Bm9": 35, "E9": 40, "Gmaj9": 43, "F#7#9": 42}
    figure = [(0.0, 0, 110, 0.4), (0.75, 12, 95, 0.2), (1.5, 7, 100, 0.4), (2.5, 0, 105, 0.3),
              (3.0, 10, 90, 0.2), (3.5, 12, 100, 0.3)]
    for b in range(16):
        r = roots[prog[b % 4]]
        for t, iv, v, d in figure:
            bass.append(Note(L0 + b * 4 + t, d, r + iv, v))
    bass += [Note(4.0, 3.5, 35, 100)]                        # intro: one long root in bar 2
    s.track("bass", "surge_fm_slap", notes=humanize(swing(bass, 0.35, 0.25), SEED + 2, 4, 6, s.bpm), role="bass",
            level_db=-3.0, fx=[tape(drive=0.35, warmth=0.4)])

    # ---- lead: whistle, phrase A twice, rest, phrase A again
    sc = Scale("B", "dorian")
    a = melody("F#5:1 A5:0.5 B5:0.5 r:0.5 A5:0.5 F#5:1 "
               "E5:1.5 F#5:0.5 G#5:1 B5:1 "
               "D5:1 F#5:0.5 A5:0.5 B5:1.5 A5:0.5 "
               "A#5:1 C#6:0.5 A#5:0.5 F#5:2", scale=sc, vel=96)
    a2 = melody("F#5:0.5 F#5:0.5 A5:0.5 B5:0.5 D6:1 B5:1 "
                "B5:1 G#5:1 E5:1 F#5:1 "
                "F#5:1.5 A5:0.5 D6:1 B5:1 "
                "C#6:1 A#5:1 F#5:2", scale=sc, vel=96)
    lead = shift(a, L0) + shift(a2, L0 + 16) + shift(a, L0 + 48)
    s.track("lead", "surge_whistle", notes=humanize(lead, SEED + 3, 5, 5, s.bpm), role="melody", level_db=-6.0,
            pan=0.1, sends={"plate": 0.22}, fx=[pb.Delay(delay_seconds=0.375, feedback=0.25, mix=0.15)])

    # ---- brass stabs on bars 9-12 (where the lead rests): trumpet + trombone
    stabs_t, stabs_b = [], []
    for b in range(8, 12):
        voicing = sorted(x.pitch for x in chords if abs(x.start - (L0 + b * 4)) < 1e-6)
        for t in (1.5, 3.0):
            stabs_t += [Note(L0 + b * 4 + t, 0.3, p, 100) for p in voicing[-2:]]
            stabs_b += [Note(L0 + b * 4 + t, 0.3, voicing[0] - 12, 100)]
    s.track("trumpet", "trumpet_stac", notes=stabs_t, role="brass", level_db=-6.0, pan=0.3, sends={"plate": 0.18})
    s.track("trombone", "trombone_stac", notes=stabs_b, role="brass", level_db=-6.0, pan=-0.2, sends={"plate": 0.18})

    # ---- chopped break (played on the VCSL kit, rendered, cut into 16ths) on bars 13-16
    brk = render_break(bars=2, bpm=s.bpm, seed=SEED, swing_amt=0.35)
    order = [0, 1, 2, 3, 4, 5, 4, 5, 8, 9, 10, 11, 12, 12, 14, 15]
    chop = []
    for b in range(12, 16):
        for i, sl in enumerate(order):
            opts = {}
            if i == 13:
                opts = {"stutter": 2}
            if b == 15 and i >= 12:
                opts = {"reverse": True}
            chop.append(Note(L0 + b * 4 + i * 0.25, 0.25, 36 + sl + (16 if b % 2 else 0), 110, opts))
    s.track("break", "sampler", sampler=brk, notes=chop, role="drums", level_db=-5.0,
            fx=[lofi(bits=12, rate=26040, mix=0.6)], sends={"room": 0.1})

    # ---- turntable scratches on the break: a chirp in bar 8, a transformer in bar 16
    scr = ScratchSampler(brk.x)
    s.track("scratch", "sampler", sampler=scr, role="fx", level_db=-8.0, pan=0.2, notes=[
        Note(L0 + 7 * 4 + 1, 1.0, 60, 110, {"move": "chirp", "strokes": 2, "start_s": 0.0}),
        Note(L0 + 15 * 4 + 1, 1.0, 60, 110, {"move": "transformer", "start_s": 0.5})])
    return s
