"""SFZ mappings built from VCSL (CC0): a General MIDI style drum kit, hand percussion, and pitched
instruments VSCO 2 CE lacks (vibraphone, grand piano, tenor sax, ocarina, harmonica, TX81Z keys).

Drum kit notes (GM): 36 kick, 37 side stick, 38 snare, 40 snare ghost (taps), 39 clap,
42 closed hat, 44 pedal hat, 46 open hat (choked by 42/44), 41/43/45/47/48/50 toms,
49 crash, 51 ride, 53 ride bell, 54 tambourine, 56 cowbell, 62 conga slap, 63 conga open,
64 tumba, 70 shaker, 82 shaker slap.
"""
import re
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from paths import VCSL, SFZ_TEMPLATES  # noqa: E402
import make_sfz  # noqa: E402

M = "Membranophones/Struck Membranophones/"
I = "Idiophones/Struck Idiophones/"


def layers(folder, pattern):
    """Files in folder matching regex pattern, grouped into velocity layers (sorted by dyn)."""
    files = sorted(p for p in (VCSL / folder).glob("*.wav") if re.search(pattern, p.name))
    if not files:
        raise SystemExit(f"no files for {folder} / {pattern}")
    by = defaultdict(list)
    for p in files:
        by[make_sfz.dyn_of(p.stem.replace("vl", "v"))].append(p)
    return [sorted(by[d], key=lambda p: make_sfz.rr_of(p.stem)) for d in sorted(by)]


def piece(key, folder, pattern, opcodes="", transpose=0):
    out = []
    ls = layers(folder, pattern)
    for j, fl in enumerate(ls):
        lov = 1 + (127 * j) // len(ls)
        hiv = (127 * (j + 1)) // len(ls)
        out.append(f"<group> key={key} lovel={lov} hivel={hiv} pitch_keycenter={key + transpose}"
                   + (f" seq_length={len(fl)}" if len(fl) > 1 else "") + (" " + opcodes if opcodes else ""))
        for k, p in enumerate(fl):
            out.append(f"<region> sample={p.relative_to(VCSL).as_posix()}"
                       + (f" seq_position={k + 1}" if len(fl) > 1 else ""))
    return out


ONE = "loop_mode=one_shot"
KIT = [
    (36, M + "Bass Drum 1", r"_hit_", ONE + " ampeg_decay=0.45 ampeg_sustain=0 ampeg_release=0.05", 0),
    (37, M + "Snare Drum, Modern 1", r"_stick_", ONE, 0),
    (38, M + "Snare Drum, Modern 1", r"_HitSN_", ONE, 0),
    (40, M + "Snare Drum, Modern 1", r"_taps_|_HitNS_v2", ONE, 0),
    (39, I + "Claps", r"^Clap_rr", ONE, 0),
    (42, I + "Hi-Hat Cymbal", r"HitC_", ONE + " group=2", 0),
    (44, I + "Hi-Hat Cymbal", r"_Close_", ONE + " group=2", 0),
    (46, I + "Hi-Hat Cymbal", r"_HitO_|_HitOC_|_HitLoose_", ONE + " group=1 off_by=2 off_mode=fast", 0),
    (41, M + "Tom 2/Stick", r"_HitS_", ONE + " tune=-300", 0),
    (43, M + "Tom 2/Stick", r"_HitS_", ONE, 0),
    (45, M + "Tom 2/Stick", r"_HitS_", ONE + " tune=300", 0),
    (47, M + "Tom 1/Stick", r"_HitS_", ONE + " tune=-300", 0),
    (48, M + "Tom 1/Stick", r"_HitS_", ONE, 0),
    (50, M + "Tom 1/Stick", r"_HitS_", ONE + " tune=300", 0),
    (49, I + "Suspended Cymbal 1", r"_hit_stick_", ONE, 0),
    (51, I + "Suspended Cymbal 2", r"_hit_stick_", ONE, 0),
    (53, I + "Suspended Cymbal 2", r"_hit_bell_", ONE, 0),
    (54, I + "Tambourine 1", r"_Hit_", ONE, 0),
    (56, I + "Cowbells", r"Cowbell1_Hit_", ONE, 0),
    (62, M + "Conga", r"^Quinto_HitN_", ONE, 0),
    (63, M + "Conga", r"^Conga_HitN_", ONE, 0),
    (64, M + "Conga", r"^Tumba_HitN_", ONE, 0),
    (70, I + "Shaker, Small", r"ShakerDouble_Down", ONE, 0),
    (82, I + "Shaker, Small", r"_Slap_", ONE, 0),
]

PITCHED = [
    # name, folders, kwargs for make_sfz.build (octave_shift set from measured pitch)
    ("vcsl_vibraphone", [I + "Vibraphone/Soft Mallets"], dict(amp_release=1.2)),
    ("vcsl_grand_piano", ["Chordophones/Zithers/Grand Piano, Steinway B/Sus"], dict(amp_release=0.5)),
    ("vcsl_tenor_sax", ["Aerophones/Reed Aerophones/Tenor Saxophone/Non-Vibrato"], dict(amp_release=0.2)),
    ("vcsl_tenor_sax_stac", ["Aerophones/Reed Aerophones/Tenor Saxophone/Staccato"], dict(amp_release=0.1)),
    ("vcsl_ocarina", ["Aerophones/Edge-blown Aerophones/Ocarina, Typical/Sustains/Sus"], dict(amp_release=0.15)),
    ("vcsl_harmonica", ["Aerophones/Free Aerophones/Harmonica-Hohner-Super64/Sustains/Normal"], dict(amp_release=0.15)),
    ("vcsl_alto_recorder", ["Aerophones/Edge-blown Aerophones/Baroque Alto Recorder/Sustain"], dict(amp_release=0.15)),
    ("vcsl_fm_piano", ["Electrophones/TX81Z/FM Piano"], dict(amp_release=0.4)),
    ("vcsl_clavisynth", ["Electrophones/TX81Z/Clavisynth"], dict(amp_release=0.15)),
    ("vcsl_kalimba", ["Idiophones/Plucked Idiophones/Kalimba, Kenya"], dict(amp_release=0.6)),
    ("vcsl_strumstick", ["Chordophones/Composite Chordophones/Strumstick/Finger"], dict(amp_release=0.4)),
]
# Measured octave offsets (file-name note vs real pitch), filled in by measure_octaves().
OCTAVE_SHIFT = {"vcsl_vibraphone": 1, "vcsl_tenor_sax": 1, "vcsl_tenor_sax_stac": 1, "vcsl_ocarina": 1,
                "vcsl_harmonica": 1, "vcsl_alto_recorder": 1, "vcsl_clavisynth": 2, "vcsl_kalimba": 1,
                "vcsl_strumstick": 1}


def main():
    lines = ["// VCSL drum kit, generated by tools/music/make_sfz_vcsl.py (CC0 samples)",
             "<control> default_path=$VCSL/", "<global> ampeg_release=0.08"]
    for key, folder, pat, op, tr in KIT:
        lines += piece(key, folder, pat, op, tr)
    (SFZ_TEMPLATES / "vcsl_drumkit.sfz").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print("vcsl_drumkit:", len(KIT), "keys")
    for name, folders, kw in PITCHED:
        try:
            make_sfz.build(VCSL, "$VCSL", folders, name, octave_shift=OCTAVE_SHIFT.get(name, 0), **kw)
        except SystemExit as e:
            print("SKIP", name, e)


if __name__ == "__main__":
    main()
