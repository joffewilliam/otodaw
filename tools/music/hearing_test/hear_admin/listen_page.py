"""Write the page that puts real tracks next to agent-made ones, with what the listening tool says about each.

    python listen_page.py <config.json> <out folder>

config.json (paths are local, so it is not kept in the repo):
  {"drops":  {"real": [{"name", "path"}], "agent": [{"name", "path", "bpm"}]},
   "sounds": {"real": [{"name", "path", "bpm"}], "agent": [{"name", "path", "bpm"}]}}

The page loads and saves picks at /picks/listen (pickserve)."""
import html
import json
import os
import sys

import numpy as np
import soundfile as sf
import librosa
import librosa.display
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(os.path.dirname(HERE), "hear"))
import listen  # noqa: E402
import reference  # noqa: E402

cfg = json.load(open(sys.argv[1], encoding="utf-8"))
out = sys.argv[2]
os.makedirs(os.path.join(out, "audio"), exist_ok=True)


def clip_and_picture(item, entry, a, slug, kind):
    """A loudness-matched clip of the measured bars and a spectrogram of its first 4 bars."""
    y, sr = sf.read(item["path"], always_2d=True)
    bar = 4 * 60.0 / entry["bpm"]
    if kind == "drop":
        first, n = entry["bars"][0], entry["bars"][1] - entry["bars"][0] + 1
        i0 = int(round((entry["offset"] + (first - 1) * bar) * sr))
        seg = y[i0:i0 + int(round(n * bar * sr))]
    else:       # the bars that sound, up to 8, one after another
        live = [r["bar"] for r in a["rows"] if not r.get("silent") and r["sounding"] > 0.25][:8] or [1]
        first, n = live[0], len(live)
        seg = np.concatenate([y[int(round((b - 1) * bar * sr)):int(round(b * bar * sr))] for b in live])
    seg = seg / (np.sqrt(np.mean(seg ** 2)) + 1e-12) * 10 ** (-18 / 20)
    seg = seg / max(1.0, np.max(np.abs(seg)) / 0.98)
    sf.write(os.path.join(out, "audio", f"listen_{slug}.wav"), seg, sr, subtype="PCM_16")
    m = seg.mean(axis=1)[: int(4 * bar * sr)].astype(np.float32)
    S = librosa.feature.melspectrogram(y=m, sr=sr, n_fft=2048, hop_length=256, n_mels=160, fmin=30, fmax=16000)
    D = 10 * np.log10(S + 1e-10)
    fig, ax = plt.subplots(figsize=(9, 3.4), dpi=90)
    librosa.display.specshow(D, sr=sr, hop_length=256, x_axis="time", y_axis="mel", fmin=30, fmax=16000, ax=ax,
                             vmin=D.max() - 70, vmax=D.max(), cmap="magma")
    for b in range(17):
        ax.axvline(b * 60 / entry["bpm"], color="w", lw=0.8 if b % 4 == 0 else 0.3, alpha=0.7 if b % 4 == 0 else 0.4)
    ax.axhline(2000, color="c", lw=0.8, ls="--")
    ax.set_xlabel(""); ax.set_ylabel("Hz")
    fig.tight_layout(); fig.savefig(os.path.join(out, f"listen_{slug}.png")); plt.close(fig)
    return first, n


def label(kind, first, n, entry):
    return f"bars {first}-{first + n - 1}, {entry['bpm']:g} BPM" if kind == "drop" else f"{entry['bpm']:g} BPM"


def card(item, slug, text, judged, pick):
    btn = (f'<div class=btns data-id="{slug}"><button data-v="match">Matches what I hear</button>'
           f'<button data-v="no">Doesn\'t match</button></div>') if pick else ""
    j = f"<pre class=j>{html.escape(judged)}</pre>" if judged else ""
    return (f'<div class=card><div class=t>{html.escape(item["name"])}</div>'
            f'<audio controls preload="metadata" src="audio/listen_{slug}.wav"></audio>'
            f'<img src="listen_{slug}.png"><pre>{html.escape(text)}</pre>{j}{btn}</div>')


sections, report = [], {}
for kind, title, ref_name in (("drop", "Drops", "dubstep drop"), ("sound", "Bass sounds on their own", "dubstep bass")):
    group = cfg["drops" if kind == "drop" else "sounds"]
    real = []
    for i, item in enumerate(group["real"]):
        entry, a = reference.measure(item["path"], kind, item.get("bpm"))
        real.append((item, entry, a, f"{kind}_real{i}"))
    ref = {"name": ref_name, "kind": kind, "tracks": [e for _, e, _, _ in real]}
    cols = {"real": [], "agent": []}
    for item, entry, a, slug in real:
        first, n = clip_and_picture(item, entry, a, slug, kind)
        judged = ""
        if kind == "drop":      # each real track against the other real tracks
            others = {**ref, "name": "the other real drops", "tracks": [e for e in ref["tracks"] if e is not entry]}
            judged = reference.judge_text(entry["measures"], others)
            report[item["name"]] = len(reference.judge(entry["measures"], others)[0])
        cols["real"].append(card(item, slug, listen.text(label(kind, first, n, entry), a, table=False), judged, False))
    for i, item in enumerate(group["agent"]):
        entry, a = reference.measure(item["path"], kind, item.get("bpm"))
        slug = f"{kind}_agent{i}"
        first, n = clip_and_picture(item, entry, a, slug, kind)
        judged = reference.judge_text(entry["measures"], ref)
        report[item["name"]] = len(reference.judge(entry["measures"], ref)[0])
        cols["agent"].append(card(item, slug, listen.text(label(kind, first, n, entry), a, table=False), judged, True))
    sections.append(f'<h2>{title}</h2><div class=cols><div><h3>Real</h3>{"".join(cols["real"])}</div>'
                    f'<div><h3>Agent-made</h3>{"".join(cols["agent"])}</div></div>')

page = f'''<!doctype html><meta charset="utf-8"><title>Listening tool</title>
<style>
body{{font:15px/1.45 system-ui,sans-serif;margin:24px;color:#1b1b1b;background:#fafafa}}
h1{{font-size:22px}} h2{{font-size:18px;margin-top:36px}} h3{{font-size:15px;margin:8px 0}}
.cols{{display:grid;grid-template-columns:1fr 1fr;gap:24px;align-items:start}}
.card{{background:#fff;border:2px solid #d6d6d6;border-radius:6px;padding:12px;margin-bottom:14px}}
.card.match{{border-color:#1a7f37}} .card.no{{border-color:#b3261e}}
.t{{font-weight:600;margin-bottom:6px}} audio{{width:100%;height:36px;display:block}}
img{{width:100%;border:1px solid #d6d6d6;margin:8px 0}}
pre{{background:#f6f6f6;border:1px solid #e0e0e0;padding:8px;font-size:12px;white-space:pre-wrap;margin:6px 0}}
pre.j{{background:#fff8e6;border-color:#e6d49a}}
button{{font:inherit;padding:5px 14px;margin:4px 6px 0 0;border:1px solid #999;border-radius:4px;background:#fff;cursor:pointer}}
.card.match button[data-v=match]{{background:#1a7f37;color:#fff;border-color:#1a7f37}}
.card.no button[data-v=no]{{background:#b3261e;color:#fff;border-color:#b3261e}}
</style>
<h1>Listening tool: real dubstep next to agent-made</h1>
<p>Every clip is set to the same loudness. The picture shows the first 4 bars of the clip; the dashed line is 2 kHz. A bass clip plays only the bars that sound.
The grey box is what an agent reads about the clip. The yellow box compares the clip with the real ones.</p>
{"".join(sections)}
<script>
let picks = {{}};
const paint = () => document.querySelectorAll('.btns').forEach(b => {{
  const c = b.closest('.card'); c.classList.remove('match', 'no'); if (picks[b.dataset.id]) c.classList.add(picks[b.dataset.id]); }});
fetch('/picks/listen').then(r => r.json()).then(p => {{ picks = p || {{}}; paint(); }}).catch(() => {{}});
document.querySelectorAll('.btns button').forEach(b => b.onclick = () => {{
  const id = b.parentElement.dataset.id;
  if (picks[id] === b.dataset.v) delete picks[id]; else picks[id] = b.dataset.v;
  paint(); fetch('/picks/listen', {{method: 'POST', body: JSON.stringify(picks)}});
}});
</script>
'''
with open(os.path.join(out, "listen.html"), "w", encoding="utf-8") as fh:
    fh.write(page)
print("wrote", os.path.join(out, "listen.html"))
print("measures outside the range of the real ones:", json.dumps(report, indent=1))
