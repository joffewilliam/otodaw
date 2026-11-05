"""Generate wordless vocal chops (shouts, ad-libs, vocal stabs, choir hits) with the ElevenLabs
sound generation API, and keep a manifest so every chop can be regenerated.

    set ELEVENLABS_API_KEY=...            (environment only; never written anywhere)
    venv/Scripts/python.exe tools/music/voice_chops.py            # generate chops missing on disk
    venv/Scripts/python.exe tools/music/voice_chops.py --list     # show the manifest
    venv/Scripts/python.exe tools/music/voice_chops.py --force hey_shout   # regenerate one

Rules: no lyrics, nothing beyond shouts / ad-libs ("yeah", "hey", "ooh", "ah"), vocal stabs and
choir hits. Chops go to D:/New folder/tools/music/voice/ (outside the repo). Every chop is marked
"non-commercial placeholder": the account is on the free plan, which is not licensed for
commercial use. Regenerate every chop on a paid plan before the game ships.

Not used yet: the key is not set. The fallback for vocal sounds is Surge XT (surge_choir_ooh,
surge_choir_oah, surge_formant_lead in instruments.json) plus any CC0 vocal source.
"""
import datetime
import json
import os
import sys
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from paths import HERE, TOOLS  # noqa: E402

API = "https://api.elevenlabs.io/v1/sound-generation"
MODEL = "eleven_text_to_sound_v2"
OUT = TOOLS / "voice"
MANIFEST = HERE / "voice_manifest.json"
STATUS = "non-commercial placeholder (free plan; regenerate on a paid plan before shipping)"

# The chop list. Edit here, then run the script. prompt_influence 0..1 (higher = closer to prompt).
CHOPS = {
    "yeah_shout": dict(prompt="A single energetic male hype shout 'yeah!', dry studio vocal, no music, no reverb", duration=1.0),
    "hey_shout": dict(prompt="A single short crowd-style 'hey!' shout, one male voice, dry, no music", duration=0.8),
    "go_shout": dict(prompt="One excited male shout 'go!', dry vocal one-shot, no music", duration=0.8),
    "come_on": dict(prompt="One male hype ad-lib 'come on!', dry vocal one-shot, no music", duration=1.0),
    "ooh_female": dict(prompt="A soulful female 'ooh' vocal ad-lib, sustained, dry, no music", duration=1.5),
    "ah_stab": dict(prompt="A short punchy female vocal stab 'ah!', dry, one-shot, no music", duration=0.6),
    "choir_hit_ah": dict(prompt="An orchestral choir hit singing 'ah', short and punchy, one-shot, no instruments", duration=1.2),
    "choir_pad_ooh": dict(prompt="A soft choir sustaining 'ooh' on one chord, no instruments, dry", duration=3.0),
}


def load_manifest():
    if MANIFEST.exists():
        return json.loads(MANIFEST.read_text(encoding="utf-8"))
    return {"_doc": "Wordless vocal chops from ElevenLabs sound generation. Files live in "
                    "D:/New folder/tools/music/voice/. Regenerate with tools/music/voice_chops.py.",
            "chops": {}}


def generate(name, spec, key):
    body = {"text": spec["prompt"], "duration_seconds": spec["duration"],
            "prompt_influence": spec.get("prompt_influence", 0.5), "model_id": MODEL}
    req = urllib.request.Request(API + "?output_format=pcm_48000", data=json.dumps(body).encode(), method="POST",
                                 headers={"xi-api-key": key, "Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=120) as r:
        pcm = r.read()
    import numpy as np
    import soundfile as sf
    x = np.frombuffer(pcm, dtype="<i2").astype(np.float32) / 32768.0
    OUT.mkdir(parents=True, exist_ok=True)
    path = OUT / f"{name}.wav"
    sf.write(str(path), x, 48000, subtype="PCM_16")
    return path, body


def main():
    man = load_manifest()
    if "--list" in sys.argv:
        print(json.dumps(man, indent=1))
        return
    key = os.environ.get("ELEVENLABS_API_KEY")
    if not key:
        raise SystemExit("ELEVENLABS_API_KEY is not set. Set it in the environment for this shell only; "
                         "the script never stores it. Vocal fallback: Surge choir/formant patches.")
    force = sys.argv[sys.argv.index("--force") + 1:] if "--force" in sys.argv else []
    for name, spec in CHOPS.items():
        if (OUT / f"{name}.wav").exists() and name not in force:
            continue
        path, body = generate(name, spec, key)
        man["chops"][name] = {"file": str(path), "prompt": body["text"], "duration_seconds": body["duration_seconds"],
                              "prompt_influence": body["prompt_influence"], "model_id": MODEL,
                              "output_format": "pcm_48000", "date": datetime.date.today().isoformat(),
                              "status": STATUS}
        print("wrote", path)
    MANIFEST.write_text(json.dumps(man, indent=1), encoding="utf-8")


if __name__ == "__main__":
    main()
