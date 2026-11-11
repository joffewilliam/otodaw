"""The machine summary of one run: `python tools/agent_eval/summary.py <run dir> [<run dir> ...]`.

Reads transcript.jsonl, final.song.toml, run.json and post/*.txt in the run folder and writes
summary.json there. With several folders it also prints one table row per run.
"""

import collections
import hashlib
import json
import re
import shlex
import shutil
import sys
import tomllib
from pathlib import Path

RUN_TOOL = "mcp__music-editor__run"
PREFIX = "mcp__music-editor__"
TWO_WORD = {"track", "clip", "sample", "genre", "pattern", "template", "slice", "export", "words", "note", "tag", "time"}


# ------------------------------------------------------------------ transcript

def result_text(content) -> str:
    if isinstance(content, str):
        return content
    out = []
    for c in content or []:
        if isinstance(c, dict):
            if c.get("type") == "text":
                out.append(c.get("text", ""))
            elif c.get("type") == "tool_reference":
                out.append(f"[tool {c.get('tool_name')}]")
    return "\n".join(out)


def read_transcript(path: Path) -> dict:
    calls, by_id, texts = [], {}, []
    init, result = {}, {}
    seen_usage = {}
    if not path.is_file():
        return {"calls": calls, "init": init, "result": result, "texts": texts, "usage_by_message": seen_usage}
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            d = json.loads(line)
        except json.JSONDecodeError:
            continue
        t = d.get("type")
        if t == "system" and d.get("subtype") == "init":
            init = d
        elif t == "result":
            result = d
        elif t == "assistant":
            m = d.get("message", {})
            if m.get("id") and m.get("usage"):
                seen_usage[m["id"]] = m["usage"]
            for c in m.get("content", []):
                if c.get("type") == "tool_use":
                    call = {"n": len(calls) + 1, "id": c["id"], "tool": c["name"], "input": c.get("input", {}), "result": None, "failed": None}
                    calls.append(call)
                    by_id[c["id"]] = call
                elif c.get("type") == "text" and c.get("text", "").strip():
                    texts.append(c["text"])
        elif t == "user":
            content = d.get("message", {}).get("content")
            if isinstance(content, list):
                for c in content:
                    if isinstance(c, dict) and c.get("type") == "tool_result" and c.get("tool_use_id") in by_id:
                        call = by_id[c["tool_use_id"]]
                        call["result"] = result_text(c.get("content"))
                        call["failed"] = bool(c.get("is_error"))
    return {"calls": calls, "init": init, "result": result, "texts": texts, "usage_by_message": seen_usage}


def command_lines(text: str) -> list:
    return [l.strip() for l in (text or "").splitlines() if l.strip() and not l.strip().startswith("#")]


def tokens(line: str) -> list:
    try:
        return shlex.split(line, posix=True)
    except ValueError:
        return line.split()


def verb(line: str) -> str:
    t = line.split()
    if not t:
        return ""
    if t[0] in TWO_WORD and len(t) > 1 and re.fullmatch(r"[a-z_]+", t[1]):
        return f"{t[0]} {t[1]}"
    if t[0] == "fx" and len(t) > 2 and t[2] in ("add", "set", "remove", "move", "on", "off"):
        return f"fx {t[2]}"
    if t[0] == "eq" and len(t) > 2:
        return f"eq {t[2]}"
    return t[0]


FAIL = re.compile(r"line (\d+) failed: (.*)\n\s*error: (.*)")
# the reply of a run batch that changed the sound ends with the check of the bars it changed
AUTO_CHECK = re.compile(r"^measured bars ", re.M)


def guide_topics(calls: list, commands: list) -> list:
    """The guide topics read, in order: guide tool calls and `guide <topic>` lines run in batches."""
    out = []
    lines = collections.defaultdict(list)
    for c in commands:
        if c["ran"] and verb(c["line"]) == "guide":
            lines[c["call"]].append(c["line"])
    for c in calls:
        if c["tool"] == PREFIX + "guide":
            out.append(c["input"].get("topic") or "index")
        for l in lines.get(c["n"], []):
            words = l.split()
            out.append(words[1] if len(words) > 1 else "index")
    return out


def uses(calls: list, commands: list, name: str) -> dict:
    """How often `name` was used: as lines in run batches and as its own tool."""
    in_run = len([c for c in commands if c["ran"] and verb(c["line"]) == name])
    tool = len([c for c in calls if c["tool"] == PREFIX + name])
    return {"total": in_run + tool, "in_run": in_run, "tool": tool}


def auto_checks(calls: list) -> dict:
    """The run replies that end with the automatic check of the changed bars, and how many of
    those found problems."""
    replies = [c for c in calls if c["tool"] == RUN_TOOL and AUTO_CHECK.search(c["result"] or "")]
    with_problems = [c for c in replies if re.search(r"^measured bars .*: \d+ problems?", c["result"] or "", re.M)]
    return {"replies": len(replies), "with_problems": len(with_problems)}


def run_calls(calls: list) -> dict:
    """Every command sent through run, the failures, and what the agent looked up."""
    commands, failures, helps, searches, verbs = [], [], [], [], collections.Counter()
    n_calls = failed_calls = 0
    for c in calls:
        if c["tool"] != RUN_TOOL:
            continue
        n_calls += 1
        text = c["input"].get("commands") or c["input"].get("command") or ""
        lines = command_lines(text)
        result = c["result"] or ""
        fail_at = None
        if c["failed"]:
            failed_calls += 1
            m = FAIL.search(result)
            if m:
                fail_at = int(m.group(1))
                failures.append({"call": c["n"], "line": m.group(2).strip(), "verb": verb(m.group(2)), "error": m.group(3).strip()[:400],
                                 "lines_in_batch": len(lines), "lines_not_run": max(0, len(lines) - fail_at + 1)})
            else:
                failures.append({"call": c["n"], "line": None, "verb": None, "error": result.strip()[:400], "lines_in_batch": len(lines), "lines_not_run": None})
        for i, l in enumerate(lines, 1):
            ran = fail_at is None or i < fail_at
            commands.append({"call": c["n"], "line": l, "ran": ran})
            if not ran:
                continue
            v = verb(l)
            verbs[v] += 1
            if v == "help":
                helps.append(l)
            if v in ("instruments", "find", "plugins"):
                searches.append(l)
    # a streak: failures in consecutive run calls on the same command
    streaks, run_ns = [], [c["n"] for c in calls if c["tool"] == RUN_TOOL]
    for f in failures:
        prev = streaks[-1] if streaks else None
        idx = run_ns.index(f["call"])
        if prev and prev["verb"] == f["verb"] and run_ns.index(prev["last_call"]) == idx - 1:
            prev["tries"] += 1
            prev["last_call"] = f["call"]
        else:
            streaks.append({"verb": f["verb"], "first_call": f["call"], "last_call": f["call"], "tries": 1, "first_error": f["error"]})
    return {"run_calls": n_calls, "failed_calls": failed_calls, "commands": commands, "failures": failures,
            "failure_streaks": streaks, "help_lookups": helps, "searches": searches, "verbs": dict(verbs.most_common())}


ROW = re.compile(r'track set <track> instrument=(plugin:)?"([^"]+)"(?: preset="([^"]+)")?')


def instrument_choices(calls: list) -> list:
    """For each instrument load: was it in an earlier search, and at which row of its list."""
    out = []
    listings = []  # (call n, kind header, [names])
    for c in calls:
        if c["tool"] != RUN_TOOL:
            continue
        section = []
        for line in (c["result"] or "").splitlines():
            body = re.sub(r"^\d+:\s?", "", line)
            if re.match(r"(Instruments|Plugins|Sampled instruments|Built-in)", body):
                section = []
                listings.append((c["n"], body.split(",")[0].split(":")[0], section))
            m = ROW.search(body)
            if m and "<track>" in body:
                section.append(m.group(3) or m.group(2))
        text = c["input"].get("commands") or c["input"].get("command") or ""
        for l in command_lines(text):
            m = re.match(r'track set (\S+) instrument=(.+)', l)
            if not m:
                continue
            toks = tokens(l)
            value = next((t.split("=", 1)[1] for t in toks if t.startswith("instrument=")), "")
            preset = next((t.split("=", 1)[1] for t in toks if t.startswith("preset=")), None)
            name = preset or value
            rank = listed_call = None
            for n, _, names in reversed([x for x in listings if x[0] < c["n"]]):
                hit = [i for i, x in enumerate(names, 1) if x.lower() == name.lower()]
                if hit:
                    rank, listed_call = hit[0], n
                    break
            out.append({"call": c["n"], "track": m.group(1), "instrument": value, "preset": preset, "row_in_search": rank, "search_call": listed_call})
    return out


# ------------------------------------------------------------------ the song

def instrument_kind(plugin: dict) -> str:
    pid = plugin.get("id", "")
    if pid.startswith("builtin:inst:"):
        return "recorded"
    if pid.startswith("builtin:gen:"):
        return "generated"
    if pid == "builtin:synth":
        return "synth preset" if plugin.get("preset") else "plain synth"
    if pid.startswith("builtin:"):
        return pid.split(":", 1)[1]  # drums, sampler
    return "plugin"


def bar_signatures(song: dict) -> list:
    """For each bar, what plays in it on every track: the notes of the bar (a note clip's text
    loops over its bars) or the audio clip and where in it the bar is. Velocity and gain are left
    out, and an audio clip longer than 8 bars (a bed that runs through the song) too."""
    bars = int(song.get("song", {}).get("bars", 0))
    sig = [[] for _ in range(bars + 1)]
    for c in song.get("clips", []):
        b = c.get("bars") or [0, 0]
        try:
            a, z = int(b[0]), int(b[-1])
        except (TypeError, ValueError):
            continue
        body = {k: v for k, v in c.items() if k not in ("bars", "name", "color", "velocity", "vel", "gain_db", "notes")}
        notes = c.get("notes")
        if not isinstance(notes, str) and z - a + 1 > 8:
            continue
        voices = [[x.strip() for x in v.split("|")] for v in notes.split(";")] if isinstance(notes, str) else None
        for bar in range(max(a, 1), min(z, bars) + 1):
            what = [v[(bar - a) % len(v)] for v in voices] if voices else bar - a
            item = json.dumps([body, what], sort_keys=True, default=str)
            sig[bar].append(hashlib.sha1(item.encode()).hexdigest()[:12])
    return [tuple(sorted(s)) for s in sig[1:]]


def read_song(path: Path) -> dict:
    if not path.is_file():
        return {}
    song = tomllib.loads(path.read_text(encoding="utf-8"))
    head = song.get("song", {})
    plugins = song.get("plugins", {})
    tracks = song.get("tracks", [])
    plain = [t for t in tracks if t.get("kind", "track") == "track"]
    clips = song.get("clips", [])
    clips_by_track = collections.Counter(c.get("track") for c in clips)
    instruments, kinds, controls = [], collections.Counter(), []
    for t in plain:
        ref = t.get("instrument")
        if ref and ref in plugins:
            p = plugins[ref]
            kind = instrument_kind(p)
            params = [x.get("name") for x in p.get("params", [])]
            instruments.append({"track": t["name"], "kind": kind, "name": p.get("name"), "preset": p.get("preset"), "controls_changed": params,
                                "clips": clips_by_track.get(t["name"], 0)})
            if params:
                controls.append({"track": t["name"], "instrument": p.get("preset") or p.get("name"), "controls": params})
        else:
            kind = "samples" if clips_by_track.get(t["name"]) else "empty"
            instruments.append({"track": t["name"], "kind": kind, "name": None, "preset": None, "controls_changed": [], "clips": clips_by_track.get(t["name"], 0)})
        kinds[kind] += 1
    effects, per_track_fx = collections.Counter(), {}
    for t in tracks:
        fx = t.get("fx", [])
        per_track_fx[t["name"]] = len(fx)
        for f in fx:
            effects[str(f).split()[0]] += 1
    lanes = song.get("automation", [])
    sigs = bar_signatures(song)
    seen, repeats, empty = set(), 0, 0
    for s in sigs:
        if not s:
            empty += 1
        elif s in seen:
            repeats += 1
        seen.add(s)
    note_clips = [c for c in clips if c.get("notes")]
    bpm, bars = head.get("bpm") or 0, head.get("bars") or 0
    return {
        "bpm": bpm, "key": head.get("key"), "genre": head.get("genre"), "bars": bars,
        "seconds": round(bars * 4 * 60 / bpm, 1) if bpm else None,  # 4/4 assumed
        "sections": [{"name": s["name"], "bars": s["bars"]} for s in head.get("sections", [])],
        "tracks": len(plain),
        "tracks_with_clips": sum(1 for t in plain if clips_by_track.get(t["name"])),
        "groups": [t["name"] for t in tracks if t.get("kind") == "group"],
        "returns": [t["name"] for t in tracks if t.get("kind") == "return"],
        "instruments": instruments,
        "instrument_kinds": dict(kinds),
        "distinct_instruments": len({(i["name"], i["preset"]) for i in instruments if i["name"]}),
        "controls_changed": controls,
        "effects": dict(effects.most_common()),
        "effect_count": sum(effects.values()),
        "tracks_without_effects": [t["name"] for t in plain if not t.get("fx")],
        "sends": sum(len(t.get("sends", {})) for t in tracks),
        "sidechains": [t["name"] for t in tracks if t.get("sidechain")],
        "automation_lanes": [{"track": l.get("track"), "param": l.get("param"), "fx": l.get("fx"), "points": len(l.get("points", []))} for l in lanes],
        "automation_lane_count": len(lanes),
        "samples": len(song.get("samples", {})),
        "clips": len(clips),
        "note_clips": len(note_clips),
        "distinct_note_texts": len({c["notes"] for c in note_clips}),
        "bars_empty": empty,
        "bars_exact_repeat_of_earlier_bar": repeats,
        "bars_exact_repeat_share": round(repeats / max(1, len(sigs) - empty), 3),
    }


# ------------------------------------------------------------------ levels

def read_levels(text: str) -> dict:
    out = {"master_line": None, "problems": [], "key_lines": []}
    for line in text.splitlines():
        s = line.strip()
        if s.startswith("master:") and out["master_line"] is None:
            out["master_line"] = s
            for key, pat in (("lufs", r"(-?\d+(?:\.\d+)?) LUFS"), ("peak_dbfs", r"peak (-?\d+(?:\.\d+)?)"), ("true_peak_dbfs", r"true peak (-?\d+(?:\.\d+)?)")):
                m = re.search(pat, s)
                if m:
                    out[key] = float(m.group(1))
        if re.search(r"\b(OUT|SILENT)\b", s) or s.startswith("notes outside the key"):
            out["key_lines"].append(s)
    m = re.search(r"^(?:key )?problems.*?:\s*\n((?:\s+.*\n?)+)", text, re.M)
    if m:
        out["problems"] = [l.strip() for l in m.group(1).splitlines() if l.strip()]
    out["no_problems_found"] = "no problems found" in text
    return out


# ------------------------------------------------------------------ the summary

def recover_wav(out: Path, render_text: str):
    """final.wav from the file the post-run render names, when the run did not copy it."""
    m = re.search(r"-> (.+?\.wav)\s*$", render_text, re.M)
    if m and not (out / "final.wav").is_file() and Path(m.group(1)).is_file():
        shutil.copy2(m.group(1), out / "final.wav")


def summarize(out) -> dict:
    out = Path(out).resolve()
    run = json.loads((out / "run.json").read_text(encoding="utf-8")) if (out / "run.json").is_file() else {}
    tr = read_transcript(out / "transcript.jsonl")
    calls = tr["calls"]
    rc = run_calls(calls)
    tools = collections.Counter(c["tool"].replace(PREFIX, "") for c in calls)
    topics = guide_topics(calls, rc["commands"])
    other = [{"call": c["n"], "tool": c["tool"], "input": json.dumps(c["input"])[:300], "failed": c["failed"]}
             for c in calls if not c["tool"].startswith(PREFIX)]
    levels_calls = [{"call": c["n"], "input": c["input"], "failed": c["failed"]} for c in calls if c["tool"] == PREFIX + "levels"]
    # where the tool output went: characters returned per tool
    chars = collections.Counter()
    for c in calls:
        chars[c["tool"].replace(PREFIX, "")] += len(c["result"] or "")
    done = [c for c in rc["commands"] if c["line"].startswith("done")]
    done_calls = {c["call"] for c in done if c["ran"]}
    done_ok = [c for c in calls if c["n"] in done_calls and c["failed"] is False and "turn done" in (c["result"] or "")]
    done_refused = [{"call": c["n"], "error": (c["result"] or "")[-600:]} for c in calls
                    if c["tool"] == RUN_TOOL and c["failed"] and any(f["call"] == c["n"] and (f["verb"] == "done") for f in rc["failures"])]
    res = tr["result"]
    usage = res.get("usage", {})
    song = read_song(out / "final.song.toml")
    post = lambda n: (out / "post" / n).read_text(encoding="utf-8", errors="replace") if (out / "post" / n).is_file() else ""
    recover_wav(out, post("render.txt"))
    own = re.search(r"(\d+) of (\d+) bars repeat an earlier section on most tracks", post("repeats.txt"))
    s = {
        "run": out.name,
        "brief": run.get("brief"),
        "model": run.get("model") or tr["init"].get("model"),
        "claude_code_version": tr["init"].get("claude_code_version"),
        "wall_s": run.get("wall_s"),
        "timed_out": run.get("timed_out"),
        "exit_code": run.get("exit_code"),
        "result_subtype": res.get("subtype"),
        "terminal_reason": res.get("terminal_reason"),
        "num_turns": res.get("num_turns"),
        "duration_api_s": round(res.get("duration_api_ms", 0) / 1000, 1) if res else None,
        "cost_usd": res.get("total_cost_usd"),
        "tokens": {"input": usage.get("input_tokens"), "cache_creation": usage.get("cache_creation_input_tokens"),
                   "cache_read": usage.get("cache_read_input_tokens"), "output": usage.get("output_tokens")},
        "model_usage": res.get("modelUsage"),
        "tool_calls": dict(tools.most_common()),
        "tool_result_chars": dict(chars.most_common()),
        "guide_topics_read": topics,
        "other_tool_calls": other,
        "levels_calls": levels_calls,
        "run_calls": rc["run_calls"],
        "failed_calls": rc["failed_calls"],
        "commands": len([c for c in rc["commands"] if c["ran"]]),
        "commands_not_run_after_a_failure": len([c for c in rc["commands"] if not c["ran"]]),
        "command_verbs": rc["verbs"],
        "failures": rc["failures"],
        "failure_streaks": rc["failure_streaks"],
        "help_lookups": rc["help_lookups"],
        "searches": rc["searches"],
        "instrument_choices": instrument_choices(calls),
        "measure_commands": len([c for c in rc["commands"] if c["ran"] and c["line"].startswith("measure")]),
        "measure_uses": uses(calls, rc["commands"], "measure"),
        "levels_uses": uses(calls, rc["commands"], "levels"),
        "auto_measure_replies": auto_checks(calls),
        "render_commands": len([c for c in rc["commands"] if c["ran"] and c["line"].startswith("render")]),
        "repeats_commands": len([c for c in rc["commands"] if c["ran"] and c["line"].startswith("repeats")]),
        "done_commands": [c["line"][:500] for c in done],
        "done_passed": bool(done_ok),
        "done_refused": done_refused,
        "final_message": tr["texts"][-1][:3000] if tr["texts"] else None,
        **song,
        "levels": read_levels(post("levels.txt")),
        "final_wav": str(out / "final.wav") if (out / "final.wav").is_file() else None,
        "repeats_bars_on_most_tracks": int(own.group(1)) if own else None,
        "repeats_report": post("repeats.txt")[:4000],
        "all_commands": rc["commands"],
    }
    (out / "summary.json").write_text(json.dumps(s, indent=1), encoding="utf-8")
    return s


def row(s: dict) -> str:
    k = s.get("instrument_kinds", {})
    kinds = " ".join(f"{v} {n}" for n, v in k.items())
    return (f"{s['run']}: {s.get('wall_s')} s, ${s.get('cost_usd')}, {s.get('run_calls')} run calls ({s.get('failed_calls')} failed), "
            f"{s.get('commands')} commands, guide {s.get('guide_topics_read')}, measure {s.get('measure_uses', {}).get('total')}, "
            f"levels {s.get('levels_uses', {}).get('total')}, auto checks {s.get('auto_measure_replies', {}).get('replies')}, "
            f"{s.get('bars')} bars at {s.get('bpm')} BPM ({s.get('seconds')} s), "
            f"{len(s.get('sections', []))} sections, {s.get('tracks')} tracks [{kinds}], {s.get('effect_count')} effects, "
            f"{s.get('automation_lane_count')} lanes, repeat share {s.get('bars_exact_repeat_share')}, done {s.get('done_passed')}, "
            f"master {s.get('levels', {}).get('lufs')} LUFS")


if __name__ == "__main__":
    for d in sys.argv[1:]:
        print(row(summarize(d)))
