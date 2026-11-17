"""Run one agent session on a song brief through the editor's own MCP server, with no window.

    python tools/agent_eval/run.py <brief-file> --model <id> --out <dir>
    python tools/agent_eval/run.py --probe --out <dir>

What it does:
1. Makes a new temp folder with a settings file of its own (projects, songs and reports inside
   it; the tools folder, sample folders and plugin folders of the settings this process sees).
2. Starts `server/` (the app's MCP server code, built headless) on a new project `untitled_1`.
3. Runs `claude -p` the way the app's chat does: the Claude Code system prompt and tools, no user
   or project settings, only this MCP server, its tools allowed, permissions bypassed, and the
   first message as two text blocks ("The song open in the music editor is ..." and the brief).
4. When the session ends (or the time cap kills it), renders the whole song through the same
   server (`render all nomp3 stems`, then `levels`), reads `show`, `repeats all` and `measure`, and writes to <dir>:
   transcript.jsonl, final.song.toml, final.wav, commands.log, post/*.txt, summary.json.

--probe starts the server on a scratch project and records what the agents have to work with:
the tool list, the server instructions and what `find kick`, `plugins` and `instruments` return.

Nothing is shared between runs, so runs can go in parallel.
"""

import argparse
import datetime
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
SERVER_NAME = "music-editor"
SONG = "untitled_1"


# ------------------------------------------------------------------ folders

def main_checkout() -> Path:
    """The main checkout: the code folder the release build and the bundled instruments are in."""
    env = os.environ.get("MUSIC_CODE")
    if env:
        return Path(env)
    out = subprocess.run(["git", "worktree", "list", "--porcelain"], cwd=HERE, capture_output=True, text=True).stdout
    for line in out.splitlines():
        if line.startswith("worktree "):
            return Path(line[len("worktree "):])
    return HERE.parent.parent


def server_exe() -> Path:
    p = HERE / "server" / "target" / "release" / ("agent-eval-server.exe" if os.name == "nt" else "agent-eval-server")
    if not p.is_file():
        sys.exit(f"{p} is missing. Build it: cargo build --release --manifest-path {HERE / 'server' / 'Cargo.toml'}")
    return p


def base_settings_file() -> Path:
    env = os.environ.get("MUSIC_SETTINGS")
    if env:
        return Path(env)
    return Path(os.environ.get("APPDATA", "")) / "music-editor" / "settings.toml"


def posix(p) -> str:
    return str(p).replace("\\", "/")


def write_settings(work: Path) -> Path:
    """The run's own settings file. Sounds come from where the user's settings point."""
    base = {}
    f = base_settings_file()
    if f.is_file():
        base = tomllib.loads(f.read_text(encoding="utf-8"))
    lines = []
    if "tools" in base:
        lines.append(f'tools = "{posix(base["tools"])}"')
    for key in ("sample_folders", "instrument_folders", "plugin_folders"):
        vals = ", ".join(f'"{posix(v)}"' for v in base.get(key, []))
        lines.append(f"{key} = [{vals}]")
    if base.get("blocked_plugins"):
        lines.append("blocked_plugins = [" + ", ".join(json.dumps(v) for v in base["blocked_plugins"]) + "]")
    for key in ("projects", "reports"):
        (work / key).mkdir(parents=True, exist_ok=True)
        lines.append(f'{key} = "{posix(work / key)}"')
    (work / "songs").mkdir(exist_ok=True)
    lines.append(f'song_folders = ["{posix(work / "songs")}"]')
    lines.append("\n[versions]\ngit = false")
    out = work / "settings.toml"
    out.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return out


# ------------------------------------------------------------------ the server

class Server:
    def __init__(self, work: Path, code: Path):
        env = dict(os.environ, MUSIC_SETTINGS=str(write_settings(work)), MUSIC_CODE=str(code))
        # hosted plugins (VST3, CLAP) play through the release build's plugin host, as in the app
        host = code / "editor" / "target" / "release" / ("music-plughost.exe" if os.name == "nt" else "music-plughost")
        if host.is_file():
            env.setdefault("MUSIC_PLUGHOST_EXE", str(host))
        self.log = open(work / "server.log", "wb")
        flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
        self.proc = subprocess.Popen([str(server_exe()), SONG], cwd=work, env=env, stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, stderr=self.log, creationflags=flags)
        line = self.proc.stdout.readline().decode("utf-8", "replace").strip()
        if not line:
            self.proc.wait(10)
            sys.exit("the server did not start:\n" + (work / "server.log").read_text(errors="replace")[-2000:])
        info = json.loads(line)
        self.url, self.token, self.song = info["url"], info["token"], Path(info["song"])

    def stop(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(20)
        except Exception:
            self.proc.kill()
        self.log.close()


class Mcp:
    """A small MCP client over Streamable HTTP, for the calls the harness makes itself."""

    def __init__(self, url: str, token: str):
        self.url, self.token, self.session, self.n = url, token, None, 0
        self.init = self.rpc("initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                                            "clientInfo": {"name": "agent-eval", "version": "1"}})
        self.rpc("notifications/initialized", None, notify=True)

    def rpc(self, method, params, notify=False, timeout=1800):
        body = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            body["params"] = params
        if not notify:
            self.n += 1
            body["id"] = self.n
        headers = {"Authorization": f"Bearer {self.token}", "Content-Type": "application/json",
                   "Accept": "application/json, text/event-stream"}
        if self.session:
            headers["Mcp-Session-Id"] = self.session
        req = urllib.request.Request(self.url, data=json.dumps(body).encode(), headers=headers, method="POST")
        with urllib.request.urlopen(req, timeout=timeout) as r:
            self.session = r.headers.get("Mcp-Session-Id") or self.session
            raw = r.read().decode("utf-8", "replace")
        if notify:
            return None
        msgs = []
        if raw.lstrip().startswith("{"):
            msgs.append(json.loads(raw))
        else:
            for line in raw.splitlines():
                if line.startswith("data:") and line[5:].strip():
                    try:
                        msgs.append(json.loads(line[5:].strip()))
                    except json.JSONDecodeError:
                        pass
        for m in msgs:
            if m.get("id") == body["id"]:
                if "error" in m:
                    raise RuntimeError(m["error"])
                return m["result"]
        raise RuntimeError(f"no answer to {method}: {raw[:300]}")

    def call(self, tool, args=None):
        """(text, failed)"""
        try:
            r = self.rpc("tools/call", {"name": tool, "arguments": args or {}})
        except Exception as e:  # the harness's own reads never stop a run
            return f"{type(e).__name__}: {e}", True
        text = "\n".join(c.get("text", "") for c in r.get("content", []) if c.get("type") == "text")
        return text, bool(r.get("isError"))

    def run(self, commands):
        return self.call("run", {"commands": commands})


# ------------------------------------------------------------------ the agent

def claude_args(model: str, mcp_config: Path, max_turns: int) -> list:
    exe = shutil.which("claude")
    if not exe:
        sys.exit("claude is not on PATH")
    return [
        exe, "-p", "--model", model,
        "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
        # as the app's session: none of the user's settings, hooks, rules or MCP servers
        "--setting-sources", "",
        "--strict-mcp-config", "--mcp-config", str(mcp_config),
        "--allowedTools", f"mcp__{SERVER_NAME}",
        "--disallowedTools", "AskUserQuestion",
        "--permission-mode", "bypassPermissions",
        "--max-turns", str(max_turns),
    ]


def run_agent(brief: str, model: str, srv: Server, work: Path, out: Path, minutes: float, max_turns: int) -> dict:
    cfg = work / "mcp.json"
    cfg.write_text(json.dumps({"mcpServers": {SERVER_NAME: {
        "type": "http", "url": srv.url, "headers": {"Authorization": f"Bearer {srv.token}"}}}}), encoding="utf-8")
    # the instructions go with the first message, as the app's chat sends them to every agent
    # (editor/src-tauri/src/acp_mcp.rs, first_prompt); asking for them marks the token as told
    instructions, failed = Mcp(srv.url, srv.token).call("guide", {"topic": "instructions"})
    if failed:
        sys.exit(f"the server gave no instructions: {instructions}")
    (out / "instructions.txt").write_text(instructions, encoding="utf-8")
    first = {"type": "user", "message": {"role": "user", "content": [
        {"type": "text", "text": instructions},
        {"type": "text", "text": f"The song open in the music editor is {SONG} ({srv.song})."},
        {"type": "text", "text": brief},
    ]}}
    args = claude_args(model, cfg, max_turns)
    env = {k: v for k, v in os.environ.items() if not k.startswith("CLAUDE_CODE_") and k != "CLAUDECODE"}
    env["MCP_TOOL_TIMEOUT"] = "600000"
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    t0 = time.time()
    with open(out / "transcript.jsonl", "wb") as tr, open(out / "claude.stderr.txt", "wb") as err:
        p = subprocess.Popen(args, cwd=work, env=env, stdin=subprocess.PIPE, stdout=tr, stderr=err, creationflags=flags)
        p.stdin.write((json.dumps(first) + "\n").encode("utf-8"))
        p.stdin.close()
        timed_out = False
        try:
            p.wait(minutes * 60)
        except subprocess.TimeoutExpired:
            timed_out = True
            if os.name == "nt":
                subprocess.run(["taskkill", "/T", "/F", "/PID", str(p.pid)], capture_output=True)
            else:
                p.kill()
            p.wait(30)
    safe = [a if a != str(cfg) else "<mcp.json>" for a in args]
    return {"wall_s": round(time.time() - t0, 1), "timed_out": timed_out, "exit_code": p.returncode, "args": safe}


# ------------------------------------------------------------------ reading the result

def wait_idle(mcp: Mcp, seconds=600):
    """A batch the agent left running in the background ends before the harness reads the song."""
    end = time.time() + seconds
    while time.time() < end:
        text, _ = mcp.call("status")
        if "still running" not in text:
            return
        time.sleep(5)


def rendered_wav(render_text: str):
    """The mix file a `render` reply names (`... -> <file>.wav`)."""
    m = re.search(r"-> (.+?\.wav)\s*$", render_text, re.M)
    return Path(m.group(1)) if m and Path(m.group(1)).is_file() else None


def post(mcp: Mcp, srv: Server, out: Path) -> dict:
    (out / "post").mkdir(exist_ok=True)
    res = {}
    wait_idle(mcp)
    # the song as the agent left it, before the harness's own commands
    shutil.copy2(srv.song, out / "final.song.toml")
    for name, commands in (("show", "show"), ("show_tracks", "show tracks"), ("repeats", "repeats all")):
        text, failed = mcp.run(commands)
        (out / "post" / f"{name}.txt").write_text(text, encoding="utf-8")
        res[name + "_failed"] = failed
    t = time.time()
    text, failed = mcp.run("render all nomp3 stems")
    (out / "post" / "render.txt").write_text(text, encoding="utf-8")
    res["render_failed"] = failed
    res["render_s"] = round(time.time() - t, 1)
    wav = rendered_wav(text)
    if wav:
        shutil.copy2(wav, out / "final.wav")
        res["render_source"] = str(wav)
    text, failed = mcp.call("levels")
    (out / "post" / "levels.txt").write_text(text, encoding="utf-8")
    res["levels_failed"] = failed
    text, failed = mcp.run("measure")
    (out / "post" / "measure.txt").write_text(text, encoding="utf-8")
    res["measure_failed"] = failed
    return res


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("brief", nargs="?", help="a text file with the user's message")
    ap.add_argument("--model", default="claude-sonnet-5-5")
    ap.add_argument("--out", required=True, help="output folder (made new)")
    ap.add_argument("--minutes", type=float, default=45, help="time cap for the session")
    ap.add_argument("--max-turns", type=int, default=300)
    ap.add_argument("--probe", action="store_true", help="record the tools and sounds the agents get; no agent runs")
    ap.add_argument("--keep-work", action="store_true", help="keep the temp folder")
    a = ap.parse_args()

    out = Path(a.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    code = main_checkout()
    work = Path(tempfile.mkdtemp(prefix="agent_eval_"))
    srv = Server(work, code)
    try:
        if a.probe:
            from probe import probe
            probe(Mcp(srv.url, srv.token), out, code, base_settings_file())
            return
        if not a.brief:
            sys.exit("give a brief file")
        brief = Path(a.brief).read_text(encoding="utf-8").strip()
        (out / "brief.txt").write_text(brief + "\n", encoding="utf-8")
        # where done reads the user's first message for the song (music_model::quality::BRIEF_FILE)
        (srv.song.parent / "brief.txt").write_text(brief + "\n", encoding="utf-8")
        started = datetime.datetime.now().isoformat(timespec="seconds")
        agent = run_agent(brief, a.model, srv, work, out, a.minutes, a.max_turns)
        log = next(iter((work / "reports").rglob("commands.log")), None) or next(iter(srv.song.parent.rglob("commands.log")), None)
        if log:
            shutil.copy2(log, out / "commands.log")
        posted = post(Mcp(srv.url, srv.token), srv, out)
        run = {"brief_file": str(a.brief), "brief": brief, "model": a.model, "started": started, "code": str(code),
               "settings_seen": str(base_settings_file()), "work": str(work), **agent, "post": posted}
        (out / "run.json").write_text(json.dumps(run, indent=1), encoding="utf-8")
    finally:
        srv.stop()
    try:
        from summary import summarize
        s = summarize(out)
        keys = ("model", "wall_s", "cost_usd", "run_calls", "commands", "failed_calls", "done_passed", "bars", "tracks")
        print(json.dumps({k: s.get(k) for k in keys}))
    except Exception as e:  # the run's files are saved; summary.py <dir> makes the summary again
        print(f"summary failed: {type(e).__name__}: {e}", file=sys.stderr)
    if not a.keep_work:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.path.insert(0, str(HERE))
    main()
