"""reference.py must flag a dull, static sound against bright, moving ones, and pass one of their own.
Run: python -m pytest tools/music/hearing_test/tests/test_reference.py -q"""
import os
import sys

import numpy as np
import soundfile as sf

HEAR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "hear")
sys.path.insert(0, HEAR)
import listen  # noqa: E402
import reference  # noqa: E402
import synth  # noqa: E402


def patch(**kw):
    return synth.render({**synth.default_params(), **kw})


def write(tmp_path, y, name):
    p = str(tmp_path / name)
    sf.write(p, y, synth.SR)
    return p


def real_sounds(tmp_path):
    made = [patch(osc="saw", cutoff_lo=400, cutoff_hi=8000, lfo_rate="1/4", drive_db=18),
            patch(osc="fm", fm_ratio=2.0, fm_index=5.0, cutoff_lo=600, cutoff_hi=8000, lfo_rate="1/8", drive_db=12),
            patch(osc="square", cutoff_lo=500, cutoff_hi=8000, lfo_rate="1/4", drive_db=24)]
    tracks = [reference.measure(write(tmp_path, y, f"real{i}.wav"), "sound", synth.BPM)[0] for i, y in enumerate(made)]
    return {"name": "test bass", "kind": "sound", "tracks": tracks}


def test_a_dull_static_sound_is_flagged_for_its_top(tmp_path):
    ref = real_sounds(tmp_path)
    mine = reference.measure(write(tmp_path, patch(osc="saw", cutoff_lo=250, cutoff_hi=250), "mine.wav"), "sound", synth.BPM)[0]
    outside, _ = reference.judge(mine["measures"], ref)
    flagged = {r["key"]: r for r in outside}
    assert flagged["held_top"]["side"] == "lower" and flagged["held_top"]["gap"] > 20
    text = reference.judge_text(mine["measures"], ref)
    assert "held sound above 2 kHz" in text and "lower by" in text


def _ref(key, values):
    return {"name": "t", "kind": "sound", "tracks": [{"measures": {key: v}} for v in values]}


def test_a_difference_counts_only_when_it_is_larger_than_the_real_ones_differ():
    close = _ref("note_move", [8.0, 8.2, 8.6])          # the real ones agree: 2.0 is far out
    outside, _ = reference.judge({"note_move": 2.0}, close)
    assert [r["key"] for r in outside] == ["note_move"] and outside[0]["side"] == "lower"
    apart = _ref("note_move", [1.0, 5.0, 9.0])          # the real ones are 4 apart: 0.0 is only 1 out
    outside, inside = reference.judge({"note_move": 0.0}, apart)
    assert outside == [] and [r["key"] for r in inside] == ["note_move"]
    outside, _ = reference.judge({"note_move": -4.0}, apart)
    assert [r["key"] for r in outside] == ["note_move"]


def test_one_of_the_real_sounds_is_inside_its_own_range(tmp_path):
    ref = real_sounds(tmp_path)
    outside, inside = reference.judge(ref["tracks"][1]["measures"], ref)
    assert outside == [] and len(inside) >= 10


def test_summary_and_flat_values_give_the_same_text(tmp_path):
    ref = real_sounds(tmp_path)
    p = write(tmp_path, patch(osc="saw", cutoff_lo=250, cutoff_hi=250), "mine.wav")
    s = listen.summary(listen.analyse(p, synth.BPM))
    assert reference.judge_text(s, ref) == reference.judge_text(reference.flat(s), ref)


def test_the_loudest_bars_are_found():
    bar = int(round(4 * 60.0 / synth.BPM * synth.SR))
    rng = np.random.default_rng(2)
    y = rng.standard_normal((40 * bar, 2)) * 0.01
    y[10 * bar:26 * bar] *= 10
    assert reference.loudest_bars(y, synth.SR, synth.BPM, 0.0) == (11, 26)
