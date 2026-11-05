"""Test pattern: 20 bars at 160 bpm (30 s) of jungle-feel hand drums on the new sample libraries
(instruments.d/drums.json): Gogodze Phu I bobobo drums and cajon, Gogodze Phu II kit, Swirly Drums
djembe, darbouka, bongos, cowbell and cajon kick, and jSteelDrum. Proves each entry plays and mixes;
not a game track."""
from compose import Song, Track, Note, drum_pattern, humanize, n

SEED = 20261105
BARS = 20
A, B = 4.0, 4.0  # beats per bar


def grid(rows, bars, start, keymap, vel=100):
    """rows: {name: "x.X.g..."}; 16th steps; x = vel, X = vel + 20, g = vel - 45. keymap: name -> key."""
    out = []
    for b in range(bars):
        for name, row in rows.items():
            for i, c in enumerate(row.replace(" ", "")):
                if c in ".-":
                    continue
                v = {"x": vel, "X": min(127, vel + 20), "g": max(30, vel - 45)}[c]
                out.append(Note(start + b * 4 + i * 0.25, 0.2, keymap[name], v))
    return out


def build():
    s = Song("test_percussion", bpm=160, intro_bars=0, loop_bars=BARS, seed=SEED, key="",
             sends={"room": {"kind": "ir", "ir": "palimpsest_room", "low_cut_hz": 200, "tail_s": 1.2,
                             "hpf_hz": 150, "lpf_hz": 9000, "return_db": -5.0}})
    # kit: broken, jungle-style bar; toms and snare roll fill every 4th bar
    kit_keys = {"kick": 36, "snare": 38, "hat": 42, "ohat": 46, "tom_lo": 41, "tom_mid": 43, "tom_hi": 45}
    main = {"kick": "x.........x.....", "snare": "....X.g..g..X..g", "hat": "x.xxx.xxx.xxx.xx"}
    fill = {"kick": "x...............", "snare": "........x.x.xxXX", "tom_hi": "....x.x.........",
            "tom_mid": "......x.x.......", "tom_lo": "........x.x.....", "hat": "x.x.x.x.........",
            "ohat": "x......."}
    kit = []
    for bar in range(BARS):
        rows = fill if bar % 4 == 3 else main
        kit += grid(rows, 1, bar * 4, kit_keys, vel=96)
    # bobobo: bass on the kick pattern's offbeats, tenor and treble in a rolling 16th line from bar 4
    bobo_keys = {"bass": 36, "tl1": 38, "tl2": 39, "ts1": 40, "ts2": 41, "trl1": 43, "trl2": 44, "trs1": 45, "trs2": 46}
    bobo = []
    for bar in range(4, BARS):
        bobo += grid({"bass": "x..x..x...x..x..", "tl1": "..x.....x...x...", "ts1": "....x...x.......",
                      "trl1": "x...x.x...x.x...", "trs1": "...x...x....x.x.",
                      "trs2": "..............g."}, 1, bar * 4, bobo_keys, vel=92)
    # swirly djembe (65) and darbouka (70): low drum on the off-beat, answer on the last 8ths
    djembe = grid({"d": "..x...x...x.....", "e": "..........g.x.x."}, BARS, 0, {"d": 65, "e": 65}, vel=96)
    darb = grid({"d": "......x.....x.x.", "e": "x.......g......."}, BARS, 0, {"d": 70, "e": 70}, vel=90)
    bongos = grid({"hi": "x.g.x.g.x.g.xxg.", "lo": "..x.....x.x....."}, BARS, 0, {"hi": 71, "lo": 69}, vel=88)
    cow = grid({"c": "x...x...x...x..x"}, BARS, 0, {"c": 66}, vel=85)
    cajon = grid({"k": "x.....x...x....."}, BARS, 0, {"k": 35}, vel=100)
    # gogodze cajon: strokes in the second half
    gcajon = []
    for bar in range(8, BARS):
        gcajon += grid({"a": "....x.......x...", "b": ".x.g..x..g.x....", "c": "...........x.g.x"}, 1, bar * 4,
                       {"a": 48, "b": 50, "c": 55}, vel=90)
    # steel drum: A minor pentatonic hook over 4 bars, from bar 8
    hook = [(0, 1, 69), (1.5, 0.5, 72), (2, 1, 76), (3.5, 0.5, 74),
            (4, 1.5, 72), (6, 1, 69), (7, 1, 67),
            (8, 1, 69), (9.5, 0.5, 72), (10, 1, 76), (11.5, 0.5, 79),
            (12, 2, 76), (14, 1, 72), (15, 1, 74)]
    steel = []
    for rep in range(8, BARS, 4):
        for t, d, p in hook:
            steel.append(Note(rep * 4 + t, d * 1.5, p, 96 if t % 4 == 0 else 84))

    def tr(name, inst, notes, level, pan=0.0, room=0.15, role="drums"):
        notes = humanize(notes, timing_ms=5, vel=5, bpm=s.bpm, seed=SEED + len(s.tracks))
        s.tracks.append(Track(name, inst, notes, level_db=level, pan=pan, role=role, sends={"room": room}))

    tr("kit", "gogodze2_kit", kit, 0.0)
    tr("bobobo", "gogodze_bobobo", bobo, -4.0, room=0.2)
    tr("djembe", "swirly_djembe", djembe, -3.0, pan=-0.3)
    tr("darbouka", "swirly_darbouka", darb, -4.0, pan=0.3)
    tr("bongos", "swirly_bongos", bongos, -6.0, pan=0.35)
    tr("cowbell", "swirly_cowbell", cow, -9.0, pan=-0.2, room=0.1)
    tr("cajon_kick", "swirly_cajon", cajon, -3.0)
    tr("cajon_strokes", "gogodze_cajon", gcajon, -5.0, pan=-0.15)
    tr("steel", "jsteeldrum", steel, -7.0, pan=0.1, room=0.35, role="melody")
    return s
