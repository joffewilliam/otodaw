"""Score the agent trials. Usage: python score.py [trial=chosen_attempt ...]"""
import json
import os
import sys

from common import ADMIN, INDEX, ROOT, params_right

chosen = dict(a.split("=") for a in sys.argv[1:])
PRIV = os.path.join(ROOT, "hear_private")
rows = []
for tid, info in INDEX["index"].items():
    path = os.path.join(PRIV, tid + ".log")
    if not os.path.exists(path):
        continue
    att = [json.loads(l) for l in open(path)]
    t = INDEX["targets"][info["target"]]
    pick = int(chosen.get(tid, att[-1]["n"]))
    a = next(x for x in att if x["n"] == pick)
    best = min(att, key=lambda x: x["loss"])
    right, keys = params_right(t, a["params"])
    rows.append({"trial": tid, **info, "attempts": len(att), "chosen": pick, "chosen_loss": a["loss"],
                 "best_n": best["n"], "best_loss": best["loss"], "first_loss": att[0]["loss"],
                 "right": len(right), "of": len(keys), "wrong": [k for k in keys if k not in right],
                 "params": a["params"]})
json.dump(rows, open(os.path.join(ADMIN, "scores.json"), "w"), indent=1)
for name in INDEX["targets"]:
    bp = os.path.join(ADMIN, f"baseline_{name}.json")
    b = json.load(open(bp)) if os.path.exists(bp) else {}
    print(f"\n{name}: default {b.get('default_loss', float('nan')):.3f}, random best of 12 {b.get('random12_loss_mean', float('nan')):.3f}"
          + "".join(f", {k} {b[k]['loss']:.3f} ({len(b[k]['right'])}/{b[k]['of']} right)" for k in ("opt300", "opt2000") if k in b))
    for r in rows:
        if r["target"] == name:
            print(f"  {r['condition']:<16} {r['trial']}  attempts {r['attempts']:>2}  chosen #{r['chosen']} loss {r['chosen_loss']:.3f}  "
                  f"best #{r['best_n']} {r['best_loss']:.3f}  right {r['right']}/{r['of']}  wrong: {', '.join(r['wrong'])}")
