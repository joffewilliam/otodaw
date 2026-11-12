"""listen.py must report what is known to be true of sounds built for the test.
Run: python -m pytest tools/music/hearing_test/tests/test_listen.py -q"""
import os
import sys

import numpy as np
import pytest
import soundfile as sf

HEAR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "hear")
sys.path.insert(0, HEAR)
import listen  # noqa: E402
import synth  # noqa: E402

BEAT = int(round(60.0 / synth.BPM * synth.SR))


def patch(**kw):
    return synth.render({**synth.default_params(), **kw})


def write(tmp_path, y, name="a.wav"):
    p = str(tmp_path / name)
    sf.write(p, y, synth.SR)
    return p


def listen_to(tmp_path, y):
    return listen.summary(listen.analyse(write(tmp_path, y), synth.BPM))


def test_a_held_saw_has_a_tone_that_does_not_move(tmp_path):
    s = listen_to(tmp_path, patch(osc="saw", cutoff_lo=1200, cutoff_hi=1200))
    assert s["tone_move"] < 0.5
    assert s["static_bars"] == s["sounding_bars"] == 2
    assert s["tones"] == 1


@pytest.mark.parametrize("rate", ["1/4", "1/8", "1/8T", "1/16"])
def test_a_filter_sweep_is_reported_with_its_rate(tmp_path, rate):
    s = listen_to(tmp_path, patch(osc="saw", cutoff_lo=200, cutoff_hi=3000, lfo_rate=rate, drive_db=6))
    assert s["tone_move"] > 3.0
    assert s["static_bars"] == 0
    assert s["rates"][0][0] == rate


def test_a_wider_sweep_reads_as_more_movement(tmp_path):
    narrow = listen_to(tmp_path, patch(cutoff_lo=400, cutoff_hi=800, lfo_rate="1/8"))
    wide = listen_to(tmp_path, patch(cutoff_lo=200, cutoff_hi=4000, lfo_rate="1/8"))
    assert wide["tone_move"] > narrow["tone_move"] + 1.5


def test_four_different_sounds_in_turn_count_as_four_tones(tmp_path):
    sounds = [patch(osc="saw", cutoff_lo=300, cutoff_hi=300),
              patch(osc="saw", cutoff_lo=5000, cutoff_hi=5000, drive_db=20),
              patch(osc="square", cutoff_lo=1200, cutoff_hi=1200, vowel_a="i", vowel_b="i", vowel_amount=1.0),
              patch(osc="fm", fm_ratio=3.0, fm_index=6.0, cutoff_lo=8000, cutoff_hi=8000)]
    y = np.concatenate([sounds[i % 4][i * BEAT:(i + 1) * BEAT] for i in range(8)])
    s = listen_to(tmp_path, y)
    assert s["tones"] == 4
    assert 20 <= s["top_tone_share"] <= 30


def test_the_same_sound_on_different_notes_stays_one_tone(tmp_path):
    notes = [33, 36, 31, 38, 33, 40, 36, 31]
    y = np.concatenate([patch(osc="saw", note=n, cutoff_lo=1500, cutoff_hi=1500, drive_db=10)[i * BEAT:(i + 1) * BEAT]
                        for i, n in enumerate(notes)])
    s = listen_to(tmp_path, y)
    assert s["tones"] == 1


def test_distortion_lowers_the_crest_factor(tmp_path):
    clean = listen_to(tmp_path, patch(cutoff_lo=2000, cutoff_hi=2000, resonance=0.6))
    driven = listen_to(tmp_path, patch(cutoff_lo=2000, cutoff_hi=2000, resonance=0.6, drive_db=24))
    assert driven["crest"] < clean["crest"] - 3


def test_two_equal_bars_count_as_one_repeat(tmp_path):
    s = listen_to(tmp_path, patch(cutoff_lo=200, cutoff_hi=2000, lfo_rate="1/4"))
    assert s["repeats"] == 1


def test_gating_reads_as_level_movement_and_hits(tmp_path):
    y = patch(cutoff_lo=1500, cutoff_hi=1500).copy()
    step = BEAT // 2
    fade = int(0.01 * synth.SR)
    gate = np.zeros(step)
    gate[:step // 2] = 1.0
    gate[:fade] = np.linspace(0, 1, fade)
    gate[step // 2 - fade:step // 2] = np.linspace(1, 0, fade)
    y[:16 * step] *= np.tile(gate, 16)        # sound for the first half of each eighth note
    s = listen_to(tmp_path, y)
    assert s["level_move"] > 20
    assert 6 <= s["hits"] <= 9
    assert s["rates"][0][0] == "1/8"


def test_silence_is_reported_as_silent(tmp_path):
    a = listen.analyse(write(tmp_path, np.concatenate([patch(), np.zeros(8 * BEAT, dtype=np.float32)])), synth.BPM)
    assert [bool(r.get("silent")) for r in a["rows"]] == [False, False, True, True]


def test_a_held_tone_does_not_move_while_held(tmp_path):
    s = listen_to(tmp_path, patch(osc="saw", cutoff_lo=1200, cutoff_hi=1200))
    assert s["note_move"] < 0.5


def test_a_sweep_moves_while_the_note_is_held(tmp_path):
    s = listen_to(tmp_path, patch(osc="saw", cutoff_lo=200, cutoff_hi=3000, lfo_rate="1/4", drive_db=6))
    assert s["note_move"] > 3.0


def test_changing_sound_between_notes_is_not_movement_inside_a_note(tmp_path):
    sounds = [patch(osc="saw", cutoff_lo=300, cutoff_hi=300),
              patch(osc="saw", cutoff_lo=5000, cutoff_hi=5000, drive_db=20),
              patch(osc="square", cutoff_lo=1200, cutoff_hi=1200, vowel_a="i", vowel_b="i", vowel_amount=1.0),
              patch(osc="fm", fm_ratio=3.0, fm_index=6.0, cutoff_lo=8000, cutoff_hi=8000)]
    y = np.concatenate([sounds[i % 4][i * BEAT:(i + 1) * BEAT] for i in range(8)])
    s = listen_to(tmp_path, y)
    assert s["tone_move"] > 3.0      # the bar as a whole changes a lot
    assert s["note_move"] < 1.0      # each note is static


def test_held_sound_above_2_khz_tells_a_dull_bass_from_a_bright_one(tmp_path):
    dull = listen_to(tmp_path, patch(osc="saw", cutoff_lo=300, cutoff_hi=300))
    saw = listen_to(tmp_path, patch(osc="saw", cutoff_lo=8000, cutoff_hi=8000, drive_db=20))
    vowel = listen_to(tmp_path, patch(osc="square", cutoff_lo=8000, cutoff_hi=8000, vowel_a="i", vowel_b="i",
                                      vowel_amount=1.0, drive_db=24))
    assert dull["held_top"] < -40                       # a saw closed to 300 Hz has nothing up there
    assert -26 < saw["held_top"] < -16                  # an open saw falls 6 dB per octave: about -18 dB above 2 kHz
    assert vowel["held_top"] > saw["held_top"] + 8      # a peak near 2.5 kHz puts far more up there


def test_hits_on_top_do_not_count_as_held_sound(tmp_path):
    y = patch(osc="saw", cutoff_lo=300, cutoff_hi=300).copy()
    rng = np.random.default_rng(3)
    n = int(0.02 * synth.SR)
    hat = np.diff(rng.standard_normal(n + 1)) * np.linspace(1, 0, n) ** 2 * 0.2    # 20 ms of bright noise
    for i in range(16):
        y[i * BEAT // 2:i * BEAT // 2 + n] += hat
    plain = listen_to(tmp_path, patch(osc="saw", cutoff_lo=300, cutoff_hi=300))
    s = listen_to(tmp_path, y)
    assert s["bands"][5] + s["bands"][6] > 3 * (plain["bands"][5] + plain["bands"][6]) + 0.5   # the hats are there
    assert s["held_top"] < -30                                                                # the held sound is still dull
    assert s["top_held"] < 20
