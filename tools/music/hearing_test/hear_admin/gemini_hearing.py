"""Can a Gemini model hear? A test with known answers.

Each question has one right answer that comes from how the clip was made, not from anyone's
opinion: one clip of a pair had its highs cut, or was made mono, and so on. Each pair is asked
in both orders, so a model that always answers "1" scores 50 %.

    python gemini_hearing.py run [--model gemini-4-hydrogen] [--out <folder>] [--workers 6]
    python gemini_hearing.py report [--out <folder>]

The key comes from the GEMINI_API_KEY environment variable (on Windows also the user's saved
variable). Answers are kept in <out>/answers.json; a second run asks only what is missing.
Audio is sent to Google. The sources are the clips of the dubstep test: real drops in
`real_audio/` and the agent-made clips on the `agent_hearing` page.
"""
from __future__ import annotations

import argparse
import base64
import io
import json
import os
import sys
import threading
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy import signal

ROOT = Path(__file__).resolve().parents[4]
REAL = ROOT / "tools/music/hearing_test/real_audio"
PAGE = ROOT / "docs/pages/agent_hearing/audio"
OUT = ROOT / "reports/hearing/gemini_test"
SR = 44100
SECONDS = 10.0
LEVEL_DB = -20.0  # RMS every clip is set to, unless the question is about loudness

# name: (file, made by, has drums, bpm)
SOURCES = {
    "real_1": (REAL / "drop_1.wav", "real", True, None),
    "real_2": (REAL / "drop_2.wav", "real", True, None),
    "real_3": (REAL / "drop_3.wav", "real", True, None),
    "real_4": (REAL / "drop_4.wav", "real", True, None),
    "agent_today_drop": (PAGE / "dubstep_test_1_0.wav", "agent", True, 140.0),
    "agent_hearing_drop": (PAGE / "dubstep_test_2_0.wav", "agent", True, 140.0),
    "agent_today_bass": (PAGE / "dubstep_test_1_1.wav", "agent", False, 140.0),
    "agent_hearing_bass": (PAGE / "dubstep_test_2_1.wav", "agent", False, 140.0),
}
CHANGED = ["real_1", "real_3", "agent_today_drop", "agent_hearing_drop"]


# ------------------------------------------------------------------ audio

def load(name: str) -> np.ndarray:
    x, sr = sf.read(SOURCES[name][0], dtype="float64", always_2d=True)
    if x.shape[1] == 1:
        x = np.repeat(x, 2, axis=1)
    if sr != SR:
        x = signal.resample_poly(x, SR, sr, axis=0)
    return x[: int(SECONDS * SR), :2]


def rms_db(x: np.ndarray) -> float:
    return 20 * np.log10(max(np.sqrt(np.mean(x * x)), 1e-9))


def level(x: np.ndarray, db: float = LEVEL_DB) -> np.ndarray:
    y = x * 10 ** ((db - rms_db(x)) / 20)
    peak = np.max(np.abs(y))
    return y / peak * 0.98 if peak > 0.98 else y


def _filter(x, kind, hz):
    sos = signal.butter(4, hz, kind, fs=SR, output="sos")
    return signal.sosfilt(sos, x, axis=0)


def _narrow(x, side):
    m, s = (x[:, 0] + x[:, 1]) / 2, (x[:, 0] - x[:, 1]) / 2 * side
    return np.stack([m + s, m - s], axis=1)


def _distort(x, drive_db):
    return np.tanh(x / max(np.max(np.abs(x)), 1e-9) * 10 ** (drive_db / 20))


def _reverb(x, wet):
    rng = np.random.default_rng(7)
    n = int(1.6 * SR)
    ir = rng.standard_normal((n, 2)) * np.exp(-np.arange(n) / (0.35 * SR))[:, None]
    tail = np.stack([signal.fftconvolve(x[:, c], ir[:, c])[: len(x)] for c in (0, 1)], axis=1)
    tail *= np.sqrt(np.mean(x * x)) / max(np.sqrt(np.mean(tail * tail)), 1e-9)
    return x * (1 - wet) + tail * wet


def _faster(x, ratio):
    # plays faster and higher, like a record sped up
    y = signal.resample_poly(x, 1000, int(round(1000 * ratio)), axis=0)
    return y


def _noise(x, db):
    rng = np.random.default_rng(11)
    return x + rng.standard_normal(x.shape) * np.sqrt(np.mean(x * x)) * 10 ** (db / 20)


# question id: (question, [(size name, change)], keep loudness difference)
PAIRS = {
    "duller": ("Which clip sounds duller, with less high-frequency content?",
               [("lowpass 3 kHz", lambda x: _filter(x, "low", 3000)), ("lowpass 8 kHz", lambda x: _filter(x, "low", 8000))], False),
    "less_bass": ("Which clip has less bass?",
                  [("highpass 200 Hz", lambda x: _filter(x, "high", 200)), ("highpass 80 Hz", lambda x: _filter(x, "high", 80))], False),
    "narrower": ("Which clip has the narrower stereo image (closer to mono)?",
                 [("mono", lambda x: _narrow(x, 0.0)), ("half width", lambda x: _narrow(x, 0.5))], False),
    "more_distorted": ("Which clip is more distorted?",
                       [("drive 18 dB", lambda x: _distort(x, 18)), ("drive 8 dB", lambda x: _distort(x, 8))], False),
    "more_reverb": ("Which clip has more reverb?",
                    [("35 % wet", lambda x: _reverb(x, 0.35)), ("15 % wet", lambda x: _reverb(x, 0.15))], False),
    "faster": ("Which clip plays faster and at a higher pitch?",
               [("12 % faster", lambda x: _faster(x, 1.12)), ("5 % faster", lambda x: _faster(x, 1.05))], False),
    "louder": ("Which clip is louder?",
               [("6 dB", lambda x: x * 2.0), ("2 dB", lambda x: x * 10 ** (2 / 20))], True),
    "noisier": ("Which clip has more background hiss?",
                [("hiss 30 dB under", lambda x: _noise(x, -30)), ("hiss 45 dB under", lambda x: _noise(x, -45))], False),
}


def flac(x: np.ndarray) -> str:
    b = io.BytesIO()
    sf.write(b, np.clip(x, -1, 1), SR, format="FLAC", subtype="PCM_16")
    return base64.b64encode(b.getvalue()).decode()


# ------------------------------------------------------------------ questions

def questions() -> list[dict]:
    """Every question: id, kind, group, size, the clips, the text, the right answer."""
    qs = []
    clean = {n: level(load(n)) for n in SOURCES}
    for qid, (text, sizes, keep_loud) in PAIRS.items():
        for size, change in sizes:
            for src in CHANGED:
                a = clean[src] if not keep_loud else level(load(src), LEVEL_DB - 8)
                b = change(load(src)) if not keep_loud else change(a)
                b = b if keep_loud else level(b)
                for order in (1, 2):  # the changed clip's position
                    clips = [b, a] if order == 1 else [a, b]
                    qs.append({"id": f"{qid}|{size}|{src}|{order}", "kind": "pick", "group": qid, "size": size,
                               "clips": clips, "text": text, "right": order})
    # real against agent-made
    for r in ("real_1", "real_2", "real_3", "real_4"):
        for g in ("agent_today_drop", "agent_hearing_drop"):
            for order in (1, 2):
                clips = [clean[r], clean[g]] if order == 1 else [clean[g], clean[r]]
                qs.append({"id": f"professional|{r}|{g}|{order}", "kind": "pick", "group": "professional", "size": "real against agent-made",
                           "clips": clips, "text": "One clip is from a professionally produced, released track. The other was made by a beginner. Which clip is the professional one?", "right": order})
    # the same clip twice, or two different ones
    for src in CHANGED:
        dull = level(_filter(load(src), "low", 3000))
        for name, clips, right in (("same", [clean[src], clean[src]], True), ("different", [clean[src], dull], False)):
            qs.append({"id": f"identical|{name}|{src}", "kind": "yesno", "group": "identical", "size": name,
                       "clips": clips, "text": "Are these two clips exactly the same audio?", "right": right})
    for src, (_, _, drums, bpm) in SOURCES.items():
        qs.append({"id": f"drums|{src}", "kind": "yesno", "group": "drums", "size": "has drums" if drums else "no drums",
                   "clips": [clean[src]], "text": "Does this clip contain drums (kick, snare or hi-hats)?", "right": drums})
        if bpm:
            qs.append({"id": f"tempo|{src}", "kind": "number", "group": "tempo", "size": f"{bpm:g} BPM",
                       "clips": [clean[src]], "text": "What is the tempo of this clip in beats per minute?", "right": bpm})
    return qs


SCHEMA = {
    "pick": {"type": "OBJECT", "properties": {"answer": {"type": "INTEGER", "enum": [1, 2]}, "why": {"type": "STRING"}}, "required": ["answer", "why"]},
    "yesno": {"type": "OBJECT", "properties": {"answer": {"type": "BOOLEAN"}, "why": {"type": "STRING"}}, "required": ["answer", "why"]},
    "number": {"type": "OBJECT", "properties": {"answer": {"type": "NUMBER"}, "why": {"type": "STRING"}}, "required": ["answer", "why"]},
}


def body(q: dict) -> dict:
    parts = []
    for i, c in enumerate(q["clips"], 1):
        if len(q["clips"]) > 1:
            parts.append({"text": f"Clip {i}:"})
        parts.append({"inline_data": {"mime_type": "audio/flac", "data": flac(c)}})
    tail = " Answer 1 or 2." if q["kind"] == "pick" else ""
    parts.append({"text": f"Listen to the audio. {q['text']}{tail} Judge only by what you hear. Give the answer and one short sentence saying why."})
    return {"contents": [{"parts": parts}],
            "generationConfig": {"responseMimeType": "application/json", "responseSchema": SCHEMA[q["kind"]]}}


# ------------------------------------------------------------------ the model

def key() -> str:
    k = os.environ.get("GEMINI_API_KEY", "")
    if not k and sys.platform == "win32":
        import winreg
        try:
            k = winreg.QueryValueEx(winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment"), "GEMINI_API_KEY")[0]
        except OSError:
            pass
    if not k:
        sys.exit("Set GEMINI_API_KEY.")
    return k


def ask(model: str, k: str, q: dict) -> dict:
    url = f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    data = json.dumps(body(q)).encode()
    wait = 5.0
    for attempt in range(6):
        req = urllib.request.Request(url, data=data, headers={"x-goog-api-key": k, "Content-Type": "application/json"})
        try:
            d = json.load(urllib.request.urlopen(req, timeout=400))
            text = "".join(p.get("text", "") for p in d["candidates"][0]["content"]["parts"])
            a = json.loads(text)
            return {"answer": a["answer"], "why": a.get("why", ""), "tokens": d.get("usageMetadata", {}).get("totalTokenCount")}
        except urllib.error.HTTPError as e:
            msg = e.read().decode(errors="replace").replace(k, "***")[:600]
            # a daily limit doesn't clear by waiting a few seconds, and each retry counts against it
            daily = e.code == 429 and "per day" in msg
            if daily or e.code not in (429, 500, 502, 503, 504) or attempt == 5:
                return {"error": f"HTTP {e.code}: {msg}"}
        except Exception as e:  # a cut connection, or an answer that isn't the JSON asked for
            if attempt == 5:
                return {"error": str(e).replace(k, "***")[:300]}
        time.sleep(wait)
        wait *= 2
    return {"error": "no answer"}


def correct(q: dict, a: dict) -> bool | None:
    if "error" in a:
        return None
    if q["kind"] == "number":
        return abs(float(a["answer"]) - q["right"]) <= q["right"] * 0.04
    return a["answer"] == q["right"]


# ------------------------------------------------------------------ commands

def run(model: str, out: Path, workers: int, only: str | None) -> None:
    out.mkdir(parents=True, exist_ok=True)
    path = out / "answers.json"
    answers = json.loads(path.read_text()) if path.exists() else {}
    k = key()
    qs = [q for q in questions() if (not only or q["group"] == only)]
    todo = [q for q in qs if "error" in answers.get(f"{model}|{q['id']}", {"error": 1})]
    print(f"{len(qs)} questions, {len(todo)} to ask, model {model}", flush=True)
    lock = threading.Lock()
    done = [0]

    def one(q):
        a = ask(model, k, q)
        a.update({"right": q["right"], "group": q["group"], "size": q["size"], "kind": q["kind"], "correct": correct(q, a)})
        with lock:
            answers[f"{model}|{q['id']}"] = a
            done[0] += 1
            path.write_text(json.dumps(answers, indent=1))
            if done[0] % 10 == 0 or done[0] == len(todo):
                print(f"{done[0]}/{len(todo)}", flush=True)

    with ThreadPoolExecutor(workers) as ex:
        list(ex.map(one, todo))
    report(out, model)


def report(out: Path, model: str | None) -> None:
    answers = json.loads((out / "answers.json").read_text())
    rows: dict[tuple, list] = {}
    errors = 0
    for kid, a in answers.items():
        m = kid.split("|")[0]
        if model and m != model:
            continue
        if a.get("correct") is None:
            errors += 1
            continue
        rows.setdefault((m, a["group"], a["size"]), []).append(a["correct"])
    lines = ["| Model | Question | Case | Right | Of |", "| --- | --- | --- | --- | --- |"]
    for (m, g, s), v in sorted(rows.items()):
        lines.append(f"| {m} | {g} | {s} | {sum(v)} | {len(v)} |")
    text = "\n".join(lines) + (f"\n\n{errors} questions got no answer." if errors else "") + "\n"
    (out / "report.md").write_text(text)
    print(text)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("cmd", choices=["run", "report", "count"])
    p.add_argument("--model", default="gemini-4-hydrogen")
    p.add_argument("--out", type=Path, default=OUT)
    p.add_argument("--workers", type=int, default=6)
    p.add_argument("--only")
    a = p.parse_args()
    if a.cmd == "run":
        run(a.model, a.out, a.workers, a.only)
    elif a.cmd == "count":
        qs = questions()
        print(len(qs), "questions")
        for q in qs[:1] + qs[-1:]:
            print(q["id"], [c.shape for c in q["clips"]], round(rms_db(q["clips"][0]), 1))
    else:
        report(a.out, None)
