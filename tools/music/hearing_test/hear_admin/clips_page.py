"""Write a page of clips in columns, to compare by ear. One pick button per column that asks for one.

    python clips_page.py <config.json> <out folder>

config.json:
  {"file": "dubstep_test.html", "picks": "dubstep_test", "title": "...", "intro": "...",
   "columns": [{"title": "...", "pick": "Better" (left out: no button),
                "clips": [{"label": "...", "path": "...", "bpm": 140,
                           "bars": "loudest" | [first, last] (left out: the whole file, as it is),
                           "picture": true}]}]}

Clips cut by bars are set to the same loudness. The page loads and saves picks at /picks/<picks> (pickserve)."""
import html
import json
import os
import sys

import numpy as np
import soundfile as sf
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(os.path.dirname(HERE), "hear"))
import hear  # noqa: E402
import reference  # noqa: E402

cfg = json.load(open(sys.argv[1], encoding="utf-8"))
out = sys.argv[2]
stem = os.path.splitext(cfg["file"])[0]
os.makedirs(os.path.join(out, "audio"), exist_ok=True)

cols = []
for ci, col in enumerate(cfg["columns"]):
    parts = [f'<h2>{html.escape(col["title"])}</h2>']
    for ki, clip in enumerate(col["clips"]):
        slug = f"{stem}_{ci}_{ki}"
        y, sr = sf.read(clip["path"], always_2d=True)
        note = ""
        if clip.get("bars"):
            bpm = float(clip["bpm"])
            a, b = reference.loudest_bars(y, sr, bpm, 0.0) if clip["bars"] == "loudest" else clip["bars"]
            bar = 4 * 60.0 / bpm * sr
            y = y[int(round((a - 1) * bar)):int(round(b * bar))]
            y = y / (np.sqrt(np.mean(y ** 2)) + 1e-12) * 10 ** (-18 / 20)
            y = y / max(1.0, np.max(np.abs(y)) / 0.98)
            note = f"bars {a}-{b}"
        sf.write(os.path.join(out, "audio", slug + ".wav"), y, sr, subtype="PCM_16")
        img = ""
        if clip.get("picture"):
            fig, ax = plt.subplots(figsize=(8, 3.2), dpi=90)
            hear.draw(ax, y, sr, float(clip["bpm"]), "")
            fig.tight_layout(); fig.savefig(os.path.join(out, slug + ".png")); plt.close(fig)
            img = f'<img src="{slug}.png">'
        label = html.escape(clip["label"]) + (f' <span class=n>{note}</span>' if note else "")
        parts.append(f'<div class=clip><div class=t>{label}</div>'
                     f'<audio controls preload="metadata" src="audio/{slug}.wav"></audio>{img}</div>')
    if col.get("pick"):
        parts.append(f'<button data-id="col{ci}">{html.escape(col["pick"])}</button>')
    cols.append(f'<div class=col>{"".join(parts)}</div>')

page = f'''<!doctype html><meta charset="utf-8"><title>{html.escape(cfg["title"])}</title>
<style>
body{{font:15px/1.45 system-ui,sans-serif;margin:24px;color:#1b1b1b;background:#fafafa}}
h1{{font-size:22px}} h2{{font-size:17px;margin:0 0 10px}}
.cols{{display:grid;grid-template-columns:repeat({len(cols)},1fr);gap:20px;align-items:start}}
.col{{background:#fff;border:2px solid #d6d6d6;border-radius:6px;padding:12px}}
.col.on{{border-color:#1a7f37}}
.clip{{margin-bottom:14px}} .t{{font-weight:600;margin-bottom:4px}} .n{{font-weight:400;color:#555;font-size:13px}}
audio{{width:100%;height:36px;display:block}} img{{width:100%;border:1px solid #d6d6d6;margin-top:6px}}
button{{font:inherit;padding:6px 18px;border:1px solid #999;border-radius:4px;background:#fff;cursor:pointer}}
.col.on button{{background:#1a7f37;color:#fff;border-color:#1a7f37}}
</style>
<h1>{html.escape(cfg["title"])}</h1>
<p>{html.escape(cfg.get("intro", ""))}</p>
<div class=cols>{"".join(cols)}</div>
<script>
let picks = {{}};
const paint = () => document.querySelectorAll('button[data-id]').forEach(b => b.closest('.col').classList.toggle('on', !!picks[b.dataset.id]));
fetch('/picks/{cfg["picks"]}').then(r => r.json()).then(p => {{ picks = p || {{}}; paint(); }}).catch(() => {{}});
document.querySelectorAll('button[data-id]').forEach(b => b.onclick = () => {{
  if (picks[b.dataset.id]) delete picks[b.dataset.id]; else picks[b.dataset.id] = true;
  paint(); fetch('/picks/{cfg["picks"]}', {{method: 'POST', body: JSON.stringify(picks)}});
}});
</script>
'''
with open(os.path.join(out, cfg["file"]), "w", encoding="utf-8") as fh:
    fh.write(page)
print("wrote", os.path.join(out, cfg["file"]))
