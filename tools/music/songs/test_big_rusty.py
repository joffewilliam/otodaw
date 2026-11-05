"""Test pattern: 4 bars of funk on the Big Rusty Drums kit (instruments.d/drums.json) through a
recorded room IR (Sonic Palimpsest, fx.IR_FILES). Proves a sample-library instrument and an IR bus
render end to end; not a game track."""
from compose import Song, Track, drum_pattern, humanize

SEED = 20261105


def build():
    s = Song("test_big_rusty", bpm=100, intro_bars=0, loop_bars=4, seed=SEED, key="",
             sends={"room": {"kind": "ir", "ir": "palimpsest_room", "low_cut_hz": 200, "tail_s": 1.5,
                             "hpf_hz": 150, "lpf_hz": 9000, "return_db": -4.0}})
    groove = {"kick": "x..x..x...x..x..", "snare": "....X..g.g..X..g", "hat": "xgxgxgxgxgxgxgxo"}
    notes = drum_pattern(groove, bars=4, start=0)
    notes = humanize(notes, timing_ms=6, vel=6, bpm=s.bpm, seed=SEED)
    s.tracks = [Track("drums", "big_rusty_kit", notes, level_db=0.0, role="drums", sends={"room": 0.25})]
    return s
