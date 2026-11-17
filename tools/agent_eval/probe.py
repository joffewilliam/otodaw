"""What the test agents have to work with: `run.py --probe --out <dir>` writes it to <dir>.

environment.json: the agent's instructions and the tool list as served, the settings the harness
saw, and the counts of bundled instruments. probe/*.txt: what the searches and listings return.
"""

import json
from pathlib import Path

COMMANDS = {
    "help": "help",
    "find_kick": "find kick",
    "find_snare": "find snare",
    "plugins": "plugins",
    "instruments_piano": "instruments piano",
    "instruments_organ_bass": "instruments organ bass",
    "instruments_strings": "instruments warm string section",
    "instruments_synth_pad": "instruments synth pad",
    "instruments_nylon_guitar": "instruments nylon guitar",
    "instruments_drum_kit": "instruments drum kit",
    "genre": "genre",
    "fx_list": "fx list",
}


def probe(mcp, out: Path, code: Path, settings_file: Path):
    (out / "probe").mkdir(parents=True, exist_ok=True)
    # first, so no other result carries them: the text every agent works from
    instructions, _ = mcp.call("guide", {"topic": "instructions"})
    (out / "probe" / "instructions.txt").write_text(instructions, encoding="utf-8")
    tools = mcp.rpc("tools/list", {})["tools"]
    results = {}
    for name, commands in COMMANDS.items():
        text, failed = mcp.run(commands)
        (out / "probe" / f"{name}.txt").write_text(text, encoding="utf-8")
        results[name] = {"command": commands, "failed": failed, "lines": len(text.splitlines()), "chars": len(text)}
    guide, _ = mcp.call("guide")
    (out / "probe" / "guide_index.txt").write_text(guide, encoding="utf-8")
    inst = code / "instruments"
    env = {
        "code": str(code),
        "settings_file": str(settings_file),
        "settings_text": settings_file.read_text(encoding="utf-8") if settings_file.is_file() else None,
        "instrument_folders_in_code": sorted(p.name for p in inst.iterdir() if p.is_dir()) if inst.is_dir() else [],
        "server_info": mcp.init.get("serverInfo"),
        "initialize_instructions": mcp.init.get("instructions"),
        "instructions": instructions,
        "tools": [{"name": t["name"], "description": t.get("description", ""), "inputSchema": t.get("inputSchema")} for t in tools],
        "probes": results,
    }
    (out / "environment.json").write_text(json.dumps(env, indent=1), encoding="utf-8")
    print(json.dumps({"tools": [t["name"] for t in tools], "probes": results}, indent=1))
