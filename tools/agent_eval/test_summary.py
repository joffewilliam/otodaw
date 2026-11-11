"""Fast tests for the run summary's counts (no run folder needed). Covers agent_eval/summary.py.

    python -m pytest tools/agent_eval/test_summary.py -q
    python tools/agent_eval/test_summary.py          (plain asserts, no pytest needed)
"""
import json
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import summary as S  # noqa: E402


def call(n, tool, inp, result, failed=False):
    return {"n": n, "id": f"t{n}", "tool": tool, "input": inp, "result": result, "failed": failed}


RUN = S.RUN_TOOL
GUIDE = S.PREFIX + "guide"
LEVELS = S.PREFIX + "levels"

CALLS = [
    call(1, GUIDE, {}, "index"),
    call(2, RUN, {"commands": "guide levels\nsong bars=32\nguide\n# a comment\nguide done"}, "ok"),
    call(3, GUIDE, {"topic": "mixing"}, "mixing"),
    call(4, RUN, {"commands": "clip kick 1-8 hit\nmeasure verse"},
         "ok\nmeasured bars 1-8, the bars that changed: 2 problems, the worst first:\n- harsh: bars 3-4\n- phase: bars 5"),
    call(5, RUN, {"commands": "track set kick vol=-3\nlevels all\nlevels 1-8"}, "ok\nmeasured bars 1-8, the bars that changed: no problems found"),
    call(6, LEVELS, {"render": "all"}, "master: ..."),
    # a failed line: what came after it did not run
    call(7, RUN, {"commands": "nope\nguide key\nmeasure drop"}, "line 1 failed: nope\n  error: unknown command", failed=True),
    call(8, RUN, {"commands": "track set kick vol=-4"}, "ok"),
]


def test_guide_topics_count_guide_lines_in_batches_in_order():
    rc = S.run_calls(CALLS)
    assert S.guide_topics(CALLS, rc["commands"]) == ["index", "levels", "index", "done", "mixing"]


def test_measure_and_levels_uses_count_lines_and_tool_calls():
    rc = S.run_calls(CALLS)
    assert S.uses(CALLS, rc["commands"], "measure") == {"total": 1, "in_run": 1, "tool": 0}
    assert S.uses(CALLS, rc["commands"], "levels") == {"total": 3, "in_run": 2, "tool": 1}


def test_automatic_check_replies_are_counted():
    assert S.auto_checks(CALLS) == {"replies": 2, "with_problems": 1}
    # the line must start the line: a quote of it inside another line is not a check
    assert S.auto_checks([call(1, RUN, {"commands": "x"}, "said: measured bars 1-2")]) == {"replies": 0, "with_problems": 0}


def test_the_summary_file_holds_the_counts():
    with tempfile.TemporaryDirectory() as d:
        out = Path(d)
        lines = []
        for c in CALLS:
            lines.append({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": c["id"], "name": c["tool"], "input": c["input"]}]}})
            lines.append({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": c["id"], "content": c["result"], "is_error": c["failed"]}]}})
        (out / "transcript.jsonl").write_text("\n".join(json.dumps(x) for x in lines), encoding="utf-8")
        s = S.summarize(out)
        assert s["guide_topics_read"] == ["index", "levels", "index", "done", "mixing"]
        assert s["measure_uses"]["total"] == 1 and s["levels_uses"]["total"] == 3
        assert s["auto_measure_replies"] == {"replies": 2, "with_problems": 1}
        assert "auto checks 2" in S.row(s)


if __name__ == "__main__":
    for name, fn in list(globals().items()):
        if name.startswith("test_"):
            fn()
            print("ok", name)
