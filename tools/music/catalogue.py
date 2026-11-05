"""Instrument catalogue: build instruments.json, render a one-note-per-instrument clip, check pitch.

    venv/Scripts/python.exe tools/music/catalogue.py            # write json + render + check
    venv/Scripts/python.exe tools/music/catalogue.py --json     # only rewrite instruments.json

Each entry: engine (surge | sfizz), source (Surge factory patch 'Folder/Name' or repo SFZ name),
licence, range [low, high] MIDI, use, test note, pitched, gain_db (calibrated so a velocity-100
test note peaks near -12 dBFS; written back by the render step).
"""
import json
import re
import sys
from pathlib import Path

import numpy as np
import soundfile as sf

sys.path.insert(0, str(Path(__file__).resolve().parent))
import analysis  # noqa: E402
import plugins  # noqa: E402
from paths import HERE, SFZ_TEMPLATES, REPORTS, SR  # noqa: E402

SURGE_LIC = "Surge XT factory patch (GPL-3.0 synth; rendered audio is ours to sell)"
VSCO_LIC = "VSCO 2 CE samples, CC0 1.0"
VCSL_LIC = "VCSL samples, CC0 1.0"

# name: (engine, source, use, test note, pitched, range override)
ENTRIES = {
    # drums and percussion
    "drumkit": ("sfizz", "vcsl_drumkit", "drums (GM map: 36 kick, 38 snare, 40 ghost, 42/44/46 hats, toms, 49 crash, 51 ride, 54 tamb, 56 cowbell, 62-64 congas, 70 shaker)", 38, False, None),
    "surge_kick_909": ("surge", "Percussion/Kick 909ish", "drums (electronic kick, layer with drumkit)", 36, False, [24, 60]),
    "surge_snare_tight": ("surge", "Percussion/Snare Tight", "drums (electronic snare)", 60, False, [36, 84]),
    # bass
    "upright_bass": ("sfizz", "vsco_upright_bass_pizz", "bass (upright, pizzicato)", 40, True, None),
    "surge_e_bass": ("surge", "Basses/E-Bass", "bass (electric)", 40, True, [28, 60]),
    "surge_fingered_bass": ("surge", "Basses/Fingered", "bass (electric fingered)", 40, True, [28, 60]),
    "surge_fm_slap": ("surge", "Basses/FM Slap", "bass (slap / funk)", 40, True, [28, 64]),
    "surge_sub": ("surge", "Basses/Sub 1", "bass (sub)", 36, True, [24, 55]),
    "surge_rubber_bass": ("surge", "Basses/Rubber Bass", "bass (synth funk)", 40, True, [24, 60]),
    # keys
    "upright_piano": ("sfizz", "vsco_upright_piano", "keys (upright piano)", 60, True, None),
    "grand_piano": ("sfizz", "vcsl_grand_piano", "keys (grand piano)", 60, True, None),
    "fm_piano": ("sfizz", "vcsl_fm_piano", "keys (TX81Z FM electric piano)", 60, True, None),
    "clavisynth": ("sfizz", "vcsl_clavisynth", "keys (TX81Z clav, funk comping)", 60, True, None),
    "surge_ep": ("surge", "Keys/EP 1", "keys (electric piano)", 60, True, [36, 96]),
    "surge_organ": ("surge", "Keys/Organ 1", "keys (organ)", 60, True, [36, 96]),
    # mallets
    "vibraphone": ("sfizz", "vcsl_vibraphone", "keys / lead (vibraphone)", 65, True, None),
    "marimba": ("sfizz", "vsco_marimba", "percussion (marimba)", 60, True, None),
    "glockenspiel": ("sfizz", "vsco_glockenspiel", "lead / sparkle (glockenspiel)", 84, True, None),
    "xylophone": ("sfizz", "vsco_xylophone", "lead (xylophone)", 72, True, None),
    "kalimba": ("sfizz", "vcsl_kalimba", "plucks (kalimba)", 67, True, None),
    "harp": ("sfizz", "vsco_harp", "orchestral (harp)", 60, True, None),
    # strings
    "violins": ("sfizz", "vsco_violins_sus", "orchestral (violin section sustain)", 67, True, None),
    "violins_pizz": ("sfizz", "vsco_violins_pizz", "orchestral (violin section pizzicato)", 67, True, None),
    "violas": ("sfizz", "vsco_violas_sus", "orchestral (viola section sustain)", 60, True, None),
    "cellos": ("sfizz", "vsco_cellos_sus", "orchestral (cello section sustain)", 48, True, None),
    # brass
    "trumpet": ("sfizz", "vsco_trumpet_sus", "brass (trumpet sustain)", 67, True, None),
    "trumpet_stac": ("sfizz", "vsco_trumpet_stac", "brass (trumpet staccato, stabs)", 67, True, None),
    "trombone": ("sfizz", "vsco_trombone_sus", "brass (tenor trombone sustain)", 53, True, None),
    "trombone_stac": ("sfizz", "vsco_trombone_stac", "brass (trombone staccato, stabs)", 53, True, None),
    "horn": ("sfizz", "vsco_horn_sus", "brass (F horn)", 55, True, None),
    "tuba": ("sfizz", "vsco_tuba_sus", "brass (tuba)", 41, True, None),
    "tenor_sax": ("sfizz", "vcsl_tenor_sax", "lead (tenor sax)", 60, True, None),
    "tenor_sax_stac": ("sfizz", "vcsl_tenor_sax_stac", "brass stabs (tenor sax staccato)", 60, True, None),
    "surge_synth_brass": ("surge", "Brass/Synth Brass 1", "brass (synth stabs)", 60, True, [36, 96]),
    # woodwinds
    "flute": ("sfizz", "vsco_flute_sus", "woodwinds (flute)", 72, True, None),
    "flute_stac": ("sfizz", "vsco_flute_stac", "woodwinds (flute staccato)", 76, True, None),
    "clarinet": ("sfizz", "vsco_clarinet_sus", "woodwinds (clarinet)", 62, True, None),
    "oboe": ("sfizz", "vsco_oboe_sus", "woodwinds (oboe)", 69, True, None),
    "bassoon": ("sfizz", "vsco_bassoon_sus", "woodwinds (bassoon)", 48, True, None),
    "ocarina": ("sfizz", "vcsl_ocarina", "lead (ocarina, whistle-like)", 74, True, None),
    "alto_recorder": ("sfizz", "vcsl_alto_recorder", "lead (recorder, whistle-like)", 72, True, None),
    "harmonica": ("sfizz", "vcsl_harmonica", "lead (harmonica)", 67, True, None),
    # guitar-like
    "strumstick": ("sfizz", "vcsl_strumstick", "guitar-like plucked strings (strumstick)", 62, True, None),
    "surge_e_guitar": ("surge", "Plucks/E-Guitar", "guitar (synth e-guitar)", 60, True, [40, 84]),
    # synth leads / pads / plucks
    "surge_whistle": ("surge", "Winds/Flute 1", "lead (whistle / flute synth)", 72, True, [55, 96]),
    "surge_classic_lead": ("surge", "Leads/Classic Lead 1", "lead (saw lead)", 67, True, [48, 96]),
    "surge_square_lead": ("surge", "Leads/Square", "lead (square)", 67, True, [48, 96]) ,
    "surge_formant_lead": ("surge", "Leads/Formant Pulse", "lead (formant, vocal-ish)", 64, True, [48, 84]),
    "surge_pad_warm": ("surge", "Pads/MKS-70 Warm Pad", "pad (warm analog)", 60, True, [36, 84]),
    "surge_pad_strings": ("surge", "Polysynths/Juno-60 Strings", "pad (string machine)", 60, True, [36, 84]),
    "surge_choir_ooh": ("surge", "Pads/Ooh", "pad (synth choir 'ooh', vocal fallback)", 60, True, [43, 79]),
    "surge_sine_lead": ("surge", "Leads/Sine Lead", "lead (sine whistle)", 72, True, [55, 96]),
    "surge_nice_pluck": ("surge", "Plucks/Nice Pluck 1", "pluck", 67, True, [48, 96]),
}


GROUP_DIR = HERE / "instruments.d"     # one file per instrument group: drums, bass_guitar, keys_orch, vox_fx
REQUIRED = ("engine", "source", "licence", "use", "test_note", "pitched", "gain_db")


def _check_entry(name, spec, where):
    missing = [k for k in REQUIRED if k not in spec]
    if missing:
        raise ValueError(f"{where}: instrument '{name}' lacks {', '.join(missing)}")
    if "range" not in spec and "key_range" not in spec:
        raise ValueError(f"{where}: instrument '{name}' needs range or key_range")
    for f in ("vel_range", "key_range", "range"):
        r = spec.get(f)
        if r is not None and not (len(r) == 2 and 0 <= r[0] <= r[1] <= 127):
            raise ValueError(f"{where}: instrument '{name}' {f} must be [low, high] within 0-127, got {r}")
    if spec.get("vel_range") and spec["vel_range"][0] < 1:
        raise ValueError(f"{where}: instrument '{name}' vel_range starts at 1 or more")
    for k in spec.get("trim_db") or {}:
        if not str(k).isdigit():
            raise ValueError(f"{where}: instrument '{name}' trim_db keys are MIDI note numbers, got '{k}'")


def load_catalogue(main=None, group_dir=None):
    """instruments.json plus tools/music/instruments.d/*.json, merged into one {name: spec}.

    Group files look like instruments.json: {"_doc": ..., "instruments": {name: spec}}. A name may
    exist only once across all files. key_range, when given, is also the playable range."""
    main = Path(main or HERE / "instruments.json")
    group_dir = Path(group_dir or GROUP_DIR)
    cat = dict(json.loads(main.read_text(encoding="utf-8"))["instruments"])
    origin = {k: main.name for k in cat}
    for f in sorted(group_dir.glob("*.json")) if group_dir.exists() else []:
        try:
            entries = json.loads(f.read_text(encoding="utf-8")).get("instruments", {})
        except json.JSONDecodeError as e:
            raise ValueError(f"{f}: not valid JSON ({e})") from None
        for name, spec in entries.items():
            if name in cat:
                raise ValueError(f"instrument '{name}' is in both {origin[name]} and instruments.d/{f.name}; "
                                 "names must be unique")
            _check_entry(name, spec, f"instruments.d/{f.name}")
            spec = dict(spec)
            spec.setdefault("range", spec.get("key_range"))
            spec.setdefault("transpose", 0)
            spec.setdefault("fine_tune_cents", 0.0)
            spec["group_file"] = f.name
            cat[name] = spec
            origin[name] = f"instruments.d/{f.name}"
    return cat


def sfz_range(name):
    keys = [int(k) for k in re.findall(r"(?:lokey|hikey|key)=(\d+)", (SFZ_TEMPLATES / f"{name}.sfz").read_text())]
    return [min(keys), max(keys)]


def build_json(old=None):
    old = old or {}
    out = {}
    for name, (eng, src, use, test, pitched, rng) in ENTRIES.items():
        if eng == "surge":
            lic = SURGE_LIC
        else:
            lic = VSCO_LIC if src.startswith("vsco") else VCSL_LIC
        out[name] = {"engine": eng, "source": src, "licence": lic, "use": use,
                     "range": rng or sfz_range(src), "test_note": test, "pitched": pitched,
                     "gain_db": old.get(name, {}).get("gain_db", 0.0),
                     "transpose": old.get(name, {}).get("transpose", 0),
                     "fine_tune_cents": old.get(name, {}).get("fine_tune_cents", 0.0),
                     "tune_cents": old.get(name, {}).get("tune_cents")}
    return out


def save(cat):
    path = HERE / "instruments.json"
    path.write_text(json.dumps({"_doc": "Generated by tools/music/catalogue.py. gain_db and tune_cents are measured.",
                                "instruments": cat}, indent=1), encoding="utf-8")
    return path


def render_note(spec, note, vel=100, hold=1.5, total=2.5):
    plug = plugins.load_instrument(spec)
    plug([], duration=0.5, sample_rate=SR, num_channels=2, buffer_size=plugins.BUFFER, reset=False)
    ev = [(bytes([0x90, note, vel]), 0.0), (bytes([0x80, note, 0]), hold)]
    return np.asarray(plug(ev, duration=total, sample_rate=SR, num_channels=2, buffer_size=plugins.BUFFER, reset=False))


def main(calibrate=True):
    path = HERE / "instruments.json"
    old = json.loads(path.read_text())["instruments"] if path.exists() else {}
    cat = build_json(old)
    if "--json" in sys.argv:
        print(save(cat))
        return
    REPORTS.mkdir(parents=True, exist_ok=True)
    clip, lines, fails = [], [], 0
    import engine

    def note_job(spec):
        k = spec["test_note"] + spec.get("transpose", 0)
        return (spec, [(bytes([0x90, k, 100]), 0.0), (bytes([0x80, k, 0]), 1.5)], 2.5)
    if "--recalibrate" in sys.argv:
        # pass 1: measure raw pitch, store octave fix (transpose) and fine correction
        for spec in cat.values():
            spec["transpose"], spec["fine_tune_cents"] = 0, 0.0
        raw = engine.render_plugins_parallel({k: note_job(s) for k, s in cat.items()}, workers=10)
        for name, spec in cat.items():
            f = analysis.yin_pitch(raw[name], SR, start=0.12, length=0.5) if spec["pitched"] else None
            if f is None:
                continue
            c = float(analysis.cents(f, spec["test_note"]))
            octs = int(round(c / 1200))
            spec["transpose"] = -12 * octs
            rest = c - 1200 * octs
            if spec["engine"] == "sfizz" and abs(rest) > 5:
                spec["fine_tune_cents"] = round(rest, 1)
    jobs = {name: note_job(spec) for name, spec in cat.items()}
    rendered = engine.render_plugins_parallel(jobs, workers=10)
    for name, spec in cat.items():
        x = rendered[name]
        peak = float(np.abs(x).max())
        if calibrate and peak > 0:
            spec["gain_db"] = round(-12.0 - 20 * np.log10(peak), 1)
        y = x * 10 ** (spec["gain_db"] / 20)
        clip.append(y)
        clip.append(np.zeros((2, SR // 4), dtype=np.float32))
        silent = peak < 1e-4
        msg = f"{name:22s} peak {20*np.log10(peak+1e-12):6.1f} dBFS  gain {spec['gain_db']:+5.1f} dB"
        if spec["pitched"] and not silent:
            f = analysis.yin_pitch(x, SR, start=0.12, length=0.5)
            c = None if f is None else float(analysis.cents(f, spec["test_note"]))
            spec["tune_cents"] = None if c is None else round(c, 1)
            ok = c is not None and abs(c) <= 10
            msg += f"  pitch {'n/a' if c is None else f'{c:+7.1f}'} cents {'PASS' if ok else 'FAIL'}"
            fails += 0 if ok else 1
        if silent:
            msg += "  SILENT FAIL"
            fails += 1
        print(msg)
        lines.append(msg)
    out = np.concatenate(clip, axis=1)
    sf.write(str(REPORTS / "catalogue_clip.wav"), out.T, SR, subtype="PCM_24")
    (REPORTS / "catalogue_report.txt").write_text("\n".join(lines) + f"\nfailures: {fails}\n", encoding="utf-8")
    save(cat)
    print("failures:", fails, "->", REPORTS / "catalogue_report.txt")


if __name__ == "__main__":
    main()
