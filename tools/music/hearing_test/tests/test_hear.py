"""hear.py must draw a picture, name the pitch played, and rank the right difference first.
Run: python -m pytest tools/music/hearing_test/tests/test_hear.py -q"""
import json
import os
import sys

import pytest
import soundfile as sf

HEAR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "hear")
sys.path.insert(0, HEAR)
import hear  # noqa: E402
import synth  # noqa: E402


def patch(**kw):
    return synth.render({**synth.default_params(), **kw})


@pytest.fixture
def lib(tmp_path, monkeypatch):
    """A library of its own with one bright, moving sound in it."""
    folder = tmp_path / "real"
    folder.mkdir()
    sf.write(str(folder / "bright.wav"), patch(osc="square", cutoff_lo=600, cutoff_hi=8000, lfo_rate="1/4", drive_db=24,
                                               vowel_a="i", vowel_b="a", vowel_amount=1.0), synth.SR)
    (folder / "index.json").write_text(json.dumps({"bright": {"file": "bright.wav", "kind": "bass sound", "bpm": synth.BPM, "bars": 2}}))
    monkeypatch.setattr(hear, "LIB", str(folder))
    return folder


def wav(tmp_path, y, name="mine.wav"):
    p = str(tmp_path / name)
    sf.write(p, y, synth.SR)
    return p


def test_look_draws_a_picture_and_names_the_pitch(tmp_path, lib):
    text = hear.look(wav(tmp_path, patch(osc="saw", note=33, cutoff_lo=2000, cutoff_hi=2000)), synth.BPM, None, str(tmp_path))
    picture = text.splitlines()[0].split("picture: ")[1]
    assert os.path.getsize(picture) > 10000
    assert "sounds in 2 of 2 bars" in text
    pitch = [l for l in text.splitlines() if "lowest pitch" in l][0].split(": ")[1].replace("| ", "").split()
    assert pitch.count("A1") >= 14            # note 33 is A1; 16 half beats


def test_a_real_name_can_be_looked_at_without_a_tempo(tmp_path, lib):
    assert 'real "bright"' in hear.look("bright", None, None, str(tmp_path))


def test_the_same_sound_against_itself_shows_no_difference(tmp_path, lib):
    y, sr = sf.read(str(lib / "bright.wav"))
    text = hear.against(wav(tmp_path, y), "bright", synth.BPM, None, str(tmp_path))
    assert "average tone difference: 0.0 dB" in text and "difference over time: 0.0 dB" in text
    assert "no measured difference stands out" in text


def test_a_dull_sound_against_a_bright_one_is_told_about_its_top_first(tmp_path, lib):
    text = hear.against(wav(tmp_path, patch(osc="saw", cutoff_lo=250, cutoff_hi=250)), "bright", synth.BPM, None, str(tmp_path))
    lines = text.splitlines()
    first = lines[lines.index("differences, largest first:") + 1]
    assert "held sound" in first and ("above 2 kHz" in first or "presence" in first or "air" in first or "upper mid" in first)
    tone = float([l for l in lines if l.startswith("average tone difference")][0].split(": ")[1].split(" dB")[0])
    assert tone > 5


def test_a_wav_file_needs_a_tempo(tmp_path, lib):
    with pytest.raises(SystemExit):
        hear.look(wav(tmp_path, patch()), None, None, str(tmp_path))
