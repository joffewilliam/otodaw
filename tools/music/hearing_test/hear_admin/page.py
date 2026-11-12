"""Write the results page with audio into the project. Usage: python page.py <out folder>"""
import html
import json
import os
import shutil
import sys

import soundfile as sf

from common import ADMIN, INDEX, ROOT, params_right, synth

out = sys.argv[1]
os.makedirs(os.path.join(out, "audio"), exist_ok=True)
scores = json.load(open(os.path.join(ADMIN, "scores.json")))
RUNS = os.path.join(ROOT, "hear", "runs")

COND = [("levels", "Today's numbers"), ("mel", "Plain spectrogram"), ("describe", "Written description"),
        ("describe+figure", "Description and picture")]
SOUND = {"wobble": "Wobble: detuned saw, filter sweep", "growl": "Growl: FM, vowel filter, heavy distortion",
         "talk": "Talk: square, vowel filter"}


def player(name):
    return f'<audio controls preload="metadata" src="audio/{name}"></audio>'


rows = []
OPT = {}
for tname, tparams in INDEX["targets"].items():
    sf.write(os.path.join(out, "audio", f"target_{tname}.wav"), synth.render(tparams), synth.SR)
    cells = [f"<td>{player(f'target_{tname}.wav')}</td>"]
    for cond, _ in COND:
        r = next(s for s in scores if s["target"] == tname and s["condition"] == cond)
        shutil.copy(os.path.join(RUNS, r["trial"], f"attempt_{r['chosen']}.wav"),
                    os.path.join(out, "audio", f"{tname}_{r['trial']}.wav"))
        cells.append(f"<td>{player(tname + '_' + r['trial'] + '.wav')}<div class=n>{r['right']} of {r['of']} settings right<br>distance {r['chosen_loss']:.2f}</div></td>")
    bp = os.path.join(ADMIN, f"baseline_{tname}.json")
    b = json.load(open(bp)) if os.path.exists(bp) else {}
    for key in ("opt300", "opt2000"):
        if key in b:
            OPT[key] = b[key]["evals"]
            sf.write(os.path.join(out, "audio", f"{tname}_{key}.wav"), synth.render(b[key]["params"]), synth.SR)
            cells.append(f"<td>{player(tname + '_' + key + '.wav')}<div class=n>{len(b[key]['right'])} of {b[key]['of']} settings right<br>distance {b[key]['loss']:.2f}</div></td>")
        else:
            cells.append("<td class=n>not run</td>")
    rows.append(f"<tr><th>{SOUND[tname]}</th>{''.join(cells)}</tr>")

# what the agent was shown, for one sound
ex = {}
sys.path.insert(0, os.path.join(ROOT, "hear"))
import describe as D  # noqa: E402
y = synth.render(INDEX["targets"]["growl"])
ex["levels"] = D.levels_text("target", y)
ex["describe"] = D.describe_text(D.describe(y))
s9 = next(s for s in scores if s["target"] == "growl" and s["condition"] == "describe+figure")
f7 = next(s for s in scores if s["target"] == "growl" and s["condition"] == "mel")
shutil.copy(os.path.join(RUNS, s9["trial"], f"compare_{s9['chosen']}.png"), os.path.join(out, "picture.png"))
shutil.copy(os.path.join(RUNS, f7["trial"], "target.png"), os.path.join(out, "spectrogram.png"))

WAYS = json.load(open(os.path.join(ADMIN, "ways.json"), encoding="utf-8"))
cards = []
for group in WAYS:
    cards.append(f"<h3>{html.escape(group['group'])}</h3>")
    for w in group["ways"]:
        facts = "".join(f"<li>{html.escape(x)}</li>" for x in w["facts"])
        cards.append(f'''<div class=way data-id="{w['id']}"><div class=wt>{html.escape(w['title'])}</div>
<div class=wd>{html.escape(w['what'])}</div><ul>{facts}</ul>
<div class=btns><button data-v="build">Build</button><button data-v="skip">Skip</button></div></div>''')

page = f'''<!doctype html><meta charset="utf-8"><title>Agent hearing</title>
<style>
body{{font:15px/1.45 system-ui,sans-serif;margin:24px;max-width:1500px;color:#1b1b1b;background:#fafafa}}
h1{{font-size:22px}} h2{{font-size:18px;margin-top:36px}} h3{{font-size:15px;margin:26px 0 8px}}
table{{border-collapse:collapse}} td,th{{border:1px solid #d6d6d6;padding:8px;vertical-align:top;text-align:left;background:#fff}}
thead th{{background:#f0f0f0}} audio{{width:190px;height:34px;display:block}} .n{{color:#444;font-size:13px;margin-top:4px}}
pre{{background:#fff;border:1px solid #d6d6d6;padding:10px;overflow:auto;font-size:12.5px}}
img{{max-width:100%;border:1px solid #d6d6d6}} details{{margin:8px 0}}
.ways{{display:grid;grid-template-columns:repeat(auto-fill,minmax(330px,1fr));gap:12px}}
.ways h3{{grid-column:1/-1}}
.way{{background:#fff;border:2px solid #d6d6d6;border-radius:6px;padding:12px}}
.way.build{{border-color:#1a7f37}} .way.skip{{opacity:.55}}
.wt{{font-weight:600}} .wd{{margin:6px 0}} .way ul{{margin:6px 0 10px 18px;padding:0;font-size:13.5px;color:#333}}
button{{font:inherit;padding:5px 16px;margin-right:6px;border:1px solid #999;border-radius:4px;background:#fff;cursor:pointer}}
.way.build button[data-v=build]{{background:#1a7f37;color:#fff;border-color:#1a7f37}}
.way.skip button[data-v=skip]{{background:#555;color:#fff;border-color:#555}}
</style>
<h1>Agent hearing</h1>
<h2>Sound-matching test</h2>
<p>A hidden two-bar bass sound. An Opus agent has 12 tries to set a 17-control synth to match it. Each column is a different kind of feedback. One agent per cell.</p>
<p>Distance is the average difference between the two spectrograms. 0 is identical. The synth's starting sound is 3.7 to 5.0 from the targets. The best of 12 random guesses averages 1.3 to 2.0.</p>
<table><thead><tr><th>Sound</th><th>Target</th>{''.join(f'<th>{n}</th>' for _, n in COND)}<th>Search, {OPT.get("opt300", 384):,} renders, no agent</th><th>Search, {OPT.get("opt2000", 1600):,} renders, no agent</th></tr></thead>
<tbody>{''.join(rows)}</tbody></table>
<details><summary>Today's numbers, as the agent saw them (growl)</summary><pre>{html.escape(ex['levels'])}</pre></details>
<details><summary>Plain spectrogram (growl)</summary><img src="spectrogram.png"></details>
<details><summary>Written description (growl)</summary><pre>{html.escape(ex['describe'])}</pre></details>
<details><summary>Picture: the agent's last try against the target (growl)</summary><img src="picture.png"></details>
<h2>Ways</h2>
<div class=ways>{''.join(cards)}</div>
<script>
let picks = {{}};
const paint = () => document.querySelectorAll('.way').forEach(w => {{
  w.classList.remove('build', 'skip'); if (picks[w.dataset.id]) w.classList.add(picks[w.dataset.id]); }});
fetch('/picks/agent_hearing').then(r => r.json()).then(p => {{ picks = p || {{}}; paint(); }});
document.querySelectorAll('.way button').forEach(b => b.onclick = () => {{
  const id = b.closest('.way').dataset.id;
  if (picks[id] === b.dataset.v) delete picks[id]; else picks[id] = b.dataset.v;
  paint(); fetch('/picks/agent_hearing', {{method: 'POST', body: JSON.stringify(picks)}});
}});
</script>
'''
with open(os.path.join(out, "index.html"), "w", encoding="utf-8") as fh:
    fh.write(page)
print("wrote", os.path.join(out, "index.html"))
