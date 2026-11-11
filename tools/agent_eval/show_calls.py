"""Print a run's tool calls in order, with the start of each result: `python show_calls.py <run dir> [first] [last] [chars]`."""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import summary

sys.stdout.reconfigure(encoding="utf-8", errors="replace")
d = Path(sys.argv[1])
first = int(sys.argv[2]) if len(sys.argv) > 2 else 1
last = int(sys.argv[3]) if len(sys.argv) > 3 else 10**9
chars = int(sys.argv[4]) if len(sys.argv) > 4 else 600
for c in summary.read_transcript(d / "transcript.jsonl")["calls"]:
    if not first <= c["n"] <= last:
        continue
    tool = c["tool"].replace(summary.PREFIX, "")
    text = c["input"].get("commands") if tool == "run" else json.dumps(c["input"])
    print(f"--- {c['n']} {tool}{' FAILED' if c['failed'] else ''}")
    print((text or "")[:chars * 3])
    print("  =>", (c["result"] or "").replace("\n", "\n     ")[:chars])
