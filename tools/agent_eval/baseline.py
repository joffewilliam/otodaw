"""Run the baseline: every brief on Sonnet, and house and synthwave on Haiku too, in parallel.

    python tools/agent_eval/baseline.py [--only sonnet|haiku] [--date 2026-11-11] [--minutes 45]

Each run goes to <main checkout>/reports/agent_eval/<date>_<brief>_<model>/ (see run.py).
"""

import argparse
import datetime
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from run import main_checkout  # noqa: E402

RUNS = [
    ("house", "sonnet", "claude-sonnet-5-5"),
    ("orchestral", "sonnet", "claude-sonnet-5-5"),
    ("synthwave", "sonnet", "claude-sonnet-5-5"),
    ("lofi", "sonnet", "claude-sonnet-5-5"),
    ("house", "haiku", "claude-haiku-5-5"),
    ("synthwave", "haiku", "claude-haiku-5-5"),
]


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--only", choices=["sonnet", "haiku"])
    ap.add_argument("--date", default=datetime.date.today().isoformat())
    ap.add_argument("--minutes", default="45")
    a = ap.parse_args()
    root = main_checkout() / "reports" / "agent_eval"
    procs = []
    for brief, short, model in RUNS:
        if a.only and a.only != short:
            continue
        out = root / f"{a.date}_{brief}_{short}"
        if out.exists():
            print(f"skipped, it exists: {out}")
            continue
        out.mkdir(parents=True)
        cmd = [sys.executable, str(HERE / "run.py"), str(HERE / "briefs" / f"{brief}.txt"), "--model", model, "--out", str(out), "--minutes", a.minutes]
        procs.append((out, subprocess.Popen(cmd, stdout=open(out / "harness.log", "wb"), stderr=subprocess.STDOUT)))
        print(f"started {out}")
    failed = 0
    for out, p in procs:
        code = p.wait()
        failed += code != 0
        print(f"{'ended' if code == 0 else 'FAILED'} {out}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
