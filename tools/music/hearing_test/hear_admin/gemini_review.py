"""Have a Gemini model review whole tracks against one fixed list of faults.

Every track gets the same questions, so the answers add up: which faults come back across
agent-made tracks, and which the model also "hears" in real released tracks (those are noise).
`gemini_hearing.py` showed what the model can't hear (bass level, stereo width, tempo, which
instruments play), so the list leaves those out.

    python gemini_review.py run [--model gemini-4-hydrogen] [--runs 2] [--workers 5]
    python gemini_review.py report

Tracks: every `reports/agent_eval/*/final.wav` (with its `brief.txt`), and the real tracks
named in REAL. Audio is sent to Google. Answers are kept in <out>/reviews.json.
"""
from __future__ import annotations

import argparse
import base64
import io
import json
import threading
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import soundfile as sf

from gemini_hearing import ROOT, key

OUT = ROOT / "reports/hearing/gemini_review"
REAL = [
    ("dubstep", Path.home() / "Downloads/bombinsound-dubstep-514135.mp3"),
    ("dubstep", Path.home() / "Downloads/bombinsound-dubstep-dubstep-music-version-4-never-stop-564670.mp3"),
    ("dubstep", Path.home() / "Downloads/prettyjohn1-dubstep-dubstep-music_55sec-595092.mp3"),
    ("dubstep", Path.home() / "Downloads/tatamusic-dubstep-dubstep-music-632589.mp3"),
]
GENRES = ["dubstep", "house", "synthwave", "lofi", "orchestral"]

# id: what the model is asked
FAULTS = {
    "static_sounds": "Instrument sounds stay the same from note to note and over time: no filter movement, no change in tone.",
    "cheap_sounds": "Instrument sounds are thin or basic, like raw waveforms, a toy keyboard or an old video game.",
    "weak_drums": "Drums lack punch or sit behind the other parts.",
    "repeating_drums": "The drum pattern loops with no fills or variation.",
    "robotic_playing": "Parts sound programmed: every note the same strength and exactly on the grid.",
    "choppy_notes": "Notes are short and separate where a player would hold or connect them.",
    "dry": "Little sense of space: parts sound dry, with no room, reverb or depth.",
    "muddy": "Parts blur into each other; it is hard to pick them apart.",
    "harsh": "Harsh, brittle or piercing highs.",
    "crowded": "Too many parts play at once and fight for attention.",
    "empty": "Too little is happening; it sounds unfinished.",
    "abrupt_sections": "Sections change with no lead-in: no fills, risers, drops in level or pauses.",
    "flat_energy": "Energy stays the same throughout: no build and no release.",
    "weak_melody": "The melody is aimless or forgettable, or there is none where the genre needs one.",
    "wrong_notes": "Notes clash with the harmony.",
    "unbalanced": "One part is far too loud or far too quiet next to the rest.",
    "abrupt_ending": "The track stops with no ending.",
    "wrong_genre": "It does not sound like the genre that was asked for.",
}

SCHEMA = {
    "type": "OBJECT",
    "properties": {
        "professional": {"type": "INTEGER", "description": "1 (beginner) to 10 (commercial release)"},
        "faults": {"type": "ARRAY", "items": {"type": "OBJECT", "properties": {
            "id": {"type": "STRING"},
            "severity": {"type": "INTEGER", "description": "0 not present, 1 slight, 2 clear, 3 severe"},
            "where": {"type": "STRING", "description": "time in the track and the part, when severity is above 0"},
        }, "required": ["id", "severity", "where"]}},
        "worst": {"type": "ARRAY", "items": {"type": "STRING"}, "description": "the three things that most hold the track back, each with a time"},
        "other": {"type": "STRING", "description": "an important fault that is not on the list, or empty"},
    },
    "required": ["professional", "faults", "worst", "other"],
}


def tracks() -> list[dict]:
    out = []
    for d in sorted((ROOT / "reports/agent_eval").glob("*/")):
        f = d / "final.wav"
        if not f.exists():
            continue
        genre = next((g for g in GENRES if g in d.name), None)
        if genre:
            out.append({"id": d.name, "made": "agent", "genre": genre, "file": f})
    out += [{"id": p.stem, "made": "real", "genre": g, "file": p} for g, p in REAL if p.exists()]
    return out


def audio(path: Path) -> tuple[str, str]:
    if path.suffix.lower() == ".mp3":
        return "audio/mp3", base64.b64encode(path.read_bytes()).decode()
    x, sr = sf.read(path, dtype="float32", always_2d=True)
    b = io.BytesIO()
    sf.write(b, x, sr, format="MP3")
    return "audio/mp3", base64.b64encode(b.getvalue()).decode()


def body(t: dict) -> dict:
    mime, data = audio(t["file"])
    lines = "\n".join(f"- {k}: {v}" for k, v in FAULTS.items())
    text = (
        f"This is a {t['genre']} track. Listen to all of it and review it the way a producer would review a demo.\n"
        "Score how professional it sounds, then go through this list. Give every id a severity: 0 not present, 1 slight, "
        "2 clear, 3 severe. Mark a fault only when you hear it in this track; a good track has mostly zeros.\n"
        f"{lines}\n"
        "Do not judge bass level, stereo width or tempo. Then name the three things that most hold it back, with times."
    )
    return {"contents": [{"parts": [{"inline_data": {"mime_type": mime, "data": data}}, {"text": text}]}],
            "generationConfig": {"responseMimeType": "application/json", "responseSchema": SCHEMA}}


def ask(model: str, k: str, t: dict) -> dict:
    url = f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    data = json.dumps(body(t)).encode()
    wait = 5.0
    for attempt in range(5):
        req = urllib.request.Request(url, data=data, headers={"x-goog-api-key": k, "Content-Type": "application/json"})
        try:
            d = json.load(urllib.request.urlopen(req, timeout=600))
            a = json.loads("".join(p.get("text", "") for p in d["candidates"][0]["content"]["parts"]))
            a["tokens"] = d.get("usageMetadata", {}).get("totalTokenCount")
            return a
        except urllib.error.HTTPError as e:
            msg = e.read().decode(errors="replace").replace(k, "***")[:600]
            if (e.code == 429 and "per day" in msg) or e.code not in (429, 500, 502, 503, 504) or attempt == 4:
                return {"error": f"HTTP {e.code}: {msg}"}
        except Exception as e:
            if attempt == 4:
                return {"error": str(e).replace(k, "***")[:300]}
        time.sleep(wait)
        wait *= 2
    return {"error": "no answer"}


def run(model: str, out: Path, runs: int, workers: int) -> None:
    out.mkdir(parents=True, exist_ok=True)
    path = out / "reviews.json"
    got = json.loads(path.read_text(encoding="utf-8")) if path.exists() else {}
    k = key()
    todo = [(t, n) for t in tracks() for n in range(runs) if "error" in got.get(f"{model}|{t['id']}|{n}", {"error": 1})]
    print(f"{len(tracks())} tracks, {len(todo)} reviews to ask, model {model}", flush=True)
    lock = threading.Lock()

    def one(job):
        t, n = job
        a = ask(model, k, t)
        a.update({"made": t["made"], "genre": t["genre"], "track": t["id"]})
        with lock:
            got[f"{model}|{t['id']}|{n}"] = a
            path.write_text(json.dumps(got, indent=1), encoding="utf-8")
            print(t["id"], n, a.get("professional", a.get("error", ""))[:80] if isinstance(a.get("error"), str) else a.get("professional"), flush=True)

    with ThreadPoolExecutor(workers) as ex:
        list(ex.map(one, todo))
    report(out)


def report(out: Path) -> None:
    got = [a for a in json.loads((out / "reviews.json").read_text(encoding="utf-8")).values() if "error" not in a]
    groups = [("real", lambda a: a["made"] == "real")] + [(g, lambda a, g=g: a["made"] == "agent" and a["genre"] == g) for g in GENRES]
    groups.append(("all agent-made", lambda a: a["made"] == "agent"))
    cols = [(n, [a for a in got if f(a)]) for n, f in groups]
    cols = [(n, v) for n, v in cols if v]
    lines = ["Share of reviews that marked the fault clear or severe (2 or 3).", "",
             "| Fault | " + " | ".join(f"{n} ({len(v)})" for n, v in cols) + " |", "| --- |" + " --- |" * len(cols)]

    def share(v, fid):
        hit = sum(1 for a in v if any(f["id"] == fid and f["severity"] >= 2 for f in a["faults"]))
        return f"{round(100 * hit / len(v))} %"

    order = sorted(FAULTS, key=lambda fid: -sum(1 for a in cols[-1][1] if any(f["id"] == fid and f["severity"] >= 2 for f in a["faults"])))
    for fid in order:
        lines.append(f"| {fid} | " + " | ".join(share(v, fid) for _, v in cols) + " |")
    lines.append("| professional score, mean | " + " | ".join(f"{sum(a['professional'] for a in v) / len(v):.1f}" for _, v in cols) + " |")
    text = "\n".join(lines) + "\n"
    (out / "report.md").write_text(text, encoding="utf-8")
    print(text)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("cmd", choices=["run", "report", "list"])
    p.add_argument("--model", default="gemini-4-hydrogen")
    p.add_argument("--out", type=Path, default=OUT)
    p.add_argument("--runs", type=int, default=2)
    p.add_argument("--workers", type=int, default=5)
    a = p.parse_args()
    if a.cmd == "run":
        run(a.model, a.out, a.runs, a.workers)
    elif a.cmd == "list":
        for t in tracks():
            print(t["made"], t["genre"], t["id"])
    else:
        report(a.out)
