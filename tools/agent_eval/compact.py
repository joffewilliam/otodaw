"""A run's calls in short: `python compact.py <run dir> [chars]`. Guide text is left out; a failed call shows its error."""
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import summary

sys.stdout.reconfigure(encoding="utf-8", errors="replace")
d = Path(sys.argv[1])
chars = int(sys.argv[2]) if len(sys.argv) > 2 else 300
for c in summary.read_transcript(d / "transcript.jsonl")["calls"]:
    tool = c["tool"].replace(summary.PREFIX, "")
    res = c["result"] or ""
    if tool == "guide":
        print(f"--- {c['n']} guide {c['input'].get('topic', 'index')} ({len(res)} chars)")
        continue
    text = c["input"].get("commands") if tool == "run" else json.dumps(c["input"])
    print(f"--- {c['n']} {tool}{' FAILED' if c['failed'] else ''} ({len(res)} chars back)")
    print("\n".join(l[:260] for l in (text or "")[:6000].splitlines()))
    if c["failed"]:
        m = re.search(r"line \d+ failed.*", res, re.S)
        print("  =>", (m.group(0) if m else res)[:700].replace("\n", "\n     "))
    else:
        print("  =>", res[:chars].replace("\n", "\n     "))
