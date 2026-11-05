"""Save one measure.js result as measurements/<subgenre>/<track>.json.

    python save_measurement.py < result.json     (the string __meas.results[name] gives, compact)
    measure_local.py imports save() from here.

YouTube's page metadata goes stale after loadVideoById, so artist, track and URL come from TRACKS
below, keyed by the result's name ("<subgenre>_<track>"). Add a row before measuring a new track.

PUBLISHED holds each track's tempo from BPM sites (looked up 2026-11-05; Beatport, Tunebat,
Musicstax and some GetSongBPM pages refuse direct fetches, so "search text" means the value came
from search-result text). The saved file says whether the measured tempo matches it, or half or
double of it, within 2 %.
"""
import json
import pathlib
import re
import sys

OUT = pathlib.Path(__file__).resolve().parent.parent / "measurements"


TRACKS = {
    "riddim_wraz_hypho_bitcrush": ("5LDkEFbglws", "Wraz & Hypho", "Bitcrush Riddim", "UKF Dubstep"),
    "riddim_monxx_froggy_riddim": ("hs8bs90lEC0", "MONXX", "FROGGY RIDDIM", ""),
    "riddim_virtual_riot_pray_for_riddim": ("3XrbWS5-5cU", "Virtual Riot", "Pray For Riddim", ""),
    "deep_house_mr_fingers_can_you_feel_it": ("R053WSFegFk", "Mr. Fingers", "Can You Feel It (Instrumental)", "Mr. Fingers - Topic"),
    "deep_house_kerri_chandler_rain": ("kqy4gpiTPaA", "Kerri Chandler", "Rain (Original Mix)", "Kerri Chandler"),
    "deep_house_moodymann_cant_kick_this_feelin": ("HN-VLcK3N_Y", "Moodymann", "I Can't Kick This Feeling When It Hits", "moodymann - Topic"),
    "lofi_hip_hop_jinsang_affection": ("NAkZ8gUXcIE", "Jinsang", "affection", "Jinsang - Topic"),
    "lofi_hip_hop_idealism_controlla": ("LkhPi6J5Xg0", "idealism", "controlla", "idealism"),
    "lofi_hip_hop_kupla_owls_of_the_night": ("FXyzs_lTsWc", "Kupla", "Owls of the Night", "Kupla"),
    "bossa_nova_getz_gilberto_girl_from_ipanema": ("sx0TLkdWFEU", "Stan Getz & João Gilberto", "The Girl from Ipanema", "Jazz & Blues"),
    "bossa_nova_jobim_wave": ("c1a1imMYO6g", "Antônio Carlos Jobim", "Wave", "Verve Records"),
    "bossa_nova_luiz_bonfa_manha_de_carnaval": ("FNK-OaWhwGU", "Luiz Bonfá", "Manhã de Carnaval", "Luiz Bonfá - Topic"),
    "cinematic_orchestral_hans_zimmer_time": ("c56t7upa8Bk", "Hans Zimmer", "Time (Inception)", "WaterTower Music"),
    "cinematic_orchestral_two_steps_from_hell_heart_of_courage": ("K2iC1aCPbKA", "Two Steps From Hell", "Heart of Courage", "Two Steps From Hell"),
    "cinematic_orchestral_audiomachine_breath_and_life": ("6db9hrzGhH4", "Audiomachine", "Breath and Life", "Audiomachine"),
}
PUBLISHED = {
    "riddim_wraz_hypho_bitcrush": (None, "not found; Beatport files it only under the 140 genre label"),
    "riddim_monxx_froggy_riddim": (151, "Beatport 151, Mixgraph 151"),
    "riddim_virtual_riot_pray_for_riddim": (150, "SongBPM 75 (half), Tunebat 75 (search text), Beatport 150 (search text)"),
    "deep_house_mr_fingers_can_you_feel_it": (116, "Audiokeychain 116, Beatport 115-119 by release, Tunebat 115, SongBPM 112"),
    "deep_house_kerri_chandler_rain": (125, "Beatport 125, Traxsource 125, Mixgraph 125"),
    "deep_house_moodymann_cant_kick_this_feelin": (120, "SongBPM 120, GetSongBPM 119, Songdata 125"),
    "lofi_hip_hop_jinsang_affection": (84, "SongBPM 84, Tunebat 84 (search text), Musicstax 84"),
    "lofi_hip_hop_idealism_controlla": (80, "Tunebat 80, Musicstax 80 (search text)"),
    "lofi_hip_hop_kupla_owls_of_the_night": (78, "SongBPM 78, Musicstax 78 (search text)"),
    "bossa_nova_getz_gilberto_girl_from_ipanema": (130, "GetSongBPM 130, Tunebat 129-131 by release (search text)"),
    "bossa_nova_jobim_wave": (145, "SongBPM 145, Tunebat 145, Musicstax 145, GetSongBPM 72 (half)"),
    "bossa_nova_luiz_bonfa_manha_de_carnaval": (105, "SongBPM 105, GetSongBPM 105, Musicstax 104-105; the 1959 solo guitar take may be 63"),
    "cinematic_orchestral_hans_zimmer_time": (63, "SongBPM 63, Tunebat 63, Musicstax 63, Songdata 127 (double)"),
    "cinematic_orchestral_two_steps_from_hell_heart_of_courage": (135, "GetSongBPM 135, Songdata 135, SongBPM 135"),
    "cinematic_orchestral_audiomachine_breath_and_life": (120, "SongBPM 120, Tunebat 120 and 60 (half), Musicstax 60"),
}
SUBGENRES = ["cinematic_orchestral", "lofi_hip_hop", "deep_house", "bossa_nova", "riddim"]


def save(r):
    """Write one result to measurements/ and return the path. Refuses bad recordings."""
    name = r["name"]
    # Bars far below the loudest bar are player stalls, not music. Allow them only in the last 2 bars.
    silent = [i for i, e in enumerate(r["energy_per_bar_db"][:-2]) if e < -100]
    if silent:
        raise ValueError(f"{name}: {len(silent)} silent bars from bar {silent[0]}; re-record it")
    # Recorded time against video time. Off by more than 0.5 % means audio was lost or the clock stalled,
    # which reads tempos wrong by the same share.
    ratio = r.get("clock_ratio")
    if ratio is None or abs(ratio - 1) > 0.005:
        raise ValueError(f"{name}: clock_ratio {ratio}; re-record it with measure.js version 4 or later")
    vid, artist, track, channel = TRACKS[name]
    sub = next(s for s in SUBGENRES if name.startswith(s + "_"))
    out = {"subgenre": sub, "artist": artist, "track": track, "youtube_channel": channel,
           "url": f"https://www.youtube.com/watch?v={vid}"}
    bpm, sources = PUBLISHED[name]
    match = None
    if bpm:
        got = r["tempo"]["bpm"]
        match = next((label for label, k in (("same", 1), ("half", 0.5), ("double", 2)) if abs(got / (bpm * k) - 1) <= 0.02), "no")
    out["published_tempo"] = {"bpm": bpm, "sources": sources, "measured_matches": match}
    out.update({k: v for k, v in r.items() if k != "name"})
    d = OUT / sub
    d.mkdir(parents=True, exist_ok=True)
    p = d / (name[len(sub) + 1:] + ".json")
    txt = json.dumps(out, indent=1, ensure_ascii=False)
    # Keep number lists on one line.
    txt = re.sub(r"\[\s+([-0-9.,\s]+?)\s+\]", lambda m: "[" + ", ".join(x.strip() for x in m.group(1).split(",")) + "]", txt)
    p.write_text(txt + "\n", encoding="utf-8", newline="\n")
    print(p, r["tempo"]["bpm"], "published", bpm, match, "clear" if r["tempo"]["clear"] else "unclear", r["grid"]["feel"])
    return p


if __name__ == "__main__":
    raw = sys.stdin.read().strip()
    if raw.startswith('"'):
        raw = json.loads(raw)
    try:
        save(json.loads(raw))
    except ValueError as err:
        raise SystemExit(str(err))
