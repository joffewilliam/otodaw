"""Save one measure.js result as measurements/<subgenre>/<track>.json.

    python save_measurement.py < result.json     (the string __meas.results[name] gives, compact)

YouTube's page metadata goes stale after loadVideoById, so artist, track and URL come from TRACKS
below, keyed by the result's name ("<subgenre>_<track>"). Add a row before measuring a new track.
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
SUBGENRES = ["cinematic_orchestral", "lofi_hip_hop", "deep_house", "bossa_nova", "riddim"]

raw = sys.stdin.read().strip()
if raw.startswith('"'):
    raw = json.loads(raw)
r = json.loads(raw)
name = r["name"]
# Bars far below the loudest bar are player stalls, not music. Allow them only in the last 2 bars.
silent = [i for i, e in enumerate(r["energy_per_bar_db"][:-2]) if e < -100]
if silent:
    raise SystemExit(f"{name}: {len(silent)} silent bars from bar {silent[0]}; re-record it")
vid, artist, track, channel = TRACKS[name]
sub = next(s for s in SUBGENRES if name.startswith(s + "_"))
out = {"subgenre": sub, "artist": artist, "track": track, "youtube_channel": channel,
       "url": f"https://www.youtube.com/watch?v={vid}"}
out.update({k: v for k, v in r.items() if k != "name"})
d = OUT / sub
d.mkdir(parents=True, exist_ok=True)
p = d / (name[len(sub) + 1:] + ".json")
txt = json.dumps(out, indent=1, ensure_ascii=False)
# Keep number lists on one line.
txt = re.sub(r"\[\s+([-0-9.,\s]+?)\s+\]", lambda m: "[" + ", ".join(x.strip() for x in m.group(1).split(",")) + "]", txt)
p.write_text(txt + "\n", encoding="utf-8", newline="\n")
print(p, r["tempo"]["bpm"], r["grid"]["feel"])
