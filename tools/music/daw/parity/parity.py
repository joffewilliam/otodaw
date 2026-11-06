"""Parity check: the same command scripts through daw.py (Python) and daw-rs (Rust), compared.

    python tools/music/daw/parity/parity.py [--rs <daw-rs.exe>] [--only <script>] [--keep]
                                              [--log <commands.log> [--log-name riddim_01]]

Each script in parity/scripts/*.daw runs twice, on two scratch folders that start identical: a
`songs/` git repository, a `reports/` folder and a settings file (MUSIC_SETTINGS) that points at
them and at the real tools folder. Lines run as stdin batches (`<song> -`); when a line fails, the
batch stops there (as it should) and the runner starts a new batch at the next line, so every line
runs on both sides. `#who <name>` lines switch who runs the following lines.

--log replays the command column of a commands.log on a fresh song of that name; render and
measure lines are left out (they only read the song, and a full render takes minutes per side).

Compared after each script, after taking out what differs by run (the scratch folder path, clock
times, timings, git hashes):
- the stdout of every batch, line for line;
- every file under songs/ (song, notes, options, .history, .redo; not .git) and reports/
  (commands.log, changes.jsonl, rendered WAV and MP3, auditions, stems): text files after the
  normalising above, other files byte for byte;
- the subjects of the commits in the songs repository.

Audio on the Rust side comes from the Python tools through daw-rs's bridge (rs_bridge.py), so
audio numbers are compared as text but say nothing about a Rust engine.
Exit code 0 when everything matched.
"""
from __future__ import annotations

import argparse
import difflib
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
MUSIC = HERE.parents[1]                       # tools/music
REPO = MUSIC.parents[1]
DAW_PY = MUSIC / "daw" / "daw.py"
SCRIPTS = HERE / "scripts"
PYTHON = Path(sys.executable)
SCRATCH = Path(os.environ.get("PARITY_SCRATCH", tempfile.gettempdir())) / "daw_parity"
GIT_ENV = {"GIT_AUTHOR_NAME": "parity", "GIT_AUTHOR_EMAIL": "parity@example.invalid",
           "GIT_COMMITTER_NAME": "parity", "GIT_COMMITTER_EMAIL": "parity@example.invalid",
           "GIT_AUTHOR_DATE": "2026-01-01T00:00:00", "GIT_COMMITTER_DATE": "2026-01-01T00:00:00"}
TEXT = {".toml", ".none", ".log", ".jsonl", ".txt", ".json", ".md"}


def real_settings() -> dict:
    sys.path.insert(0, str(MUSIC))
    import settings as S
    c = S.CURRENT
    return {"tools": c.tools, "sample_folders": c.sample_folders, "plugin_folders": c.plugin_folders}


def q(p) -> str:
    return '"' + Path(p).as_posix().replace('"', '\\"') + '"'


def make_root(root: Path, real: dict):
    if root.exists():
        shutil.rmtree(root, onerror=lambda f, p, e: (os.chmod(p, 0o700), f(p)))
    (root / "songs").mkdir(parents=True)
    (root / "reports").mkdir()
    (root / "settings.toml").write_text(
        f"tools = {q(real['tools'])}\n"
        f"sample_folders = [{', '.join(q(p) for p in real['sample_folders'])}]\n"
        f"plugin_folders = [{', '.join(q(p) for p in real['plugin_folders'])}]\n"
        f"song_folders = [{q(root / 'songs')}]\n"
        f"reports = {q(root / 'reports')}\n", encoding="utf-8")
    env = {**os.environ, **GIT_ENV}
    for args in (["init", "-q"], ["config", "user.name", "parity"], ["config", "user.email", "parity@example.invalid"],
                 ["config", "core.autocrlf", "false"], ["commit", "-q", "--allow-empty", "-m", "start"]):
        subprocess.run(["git", *args], cwd=root / "songs", env=env, check=True, capture_output=True)


def side_env(root: Path) -> dict:
    env = {k: v for k, v in os.environ.items() if k not in ("DAW_WHO", "CLAUDECODE")}
    env.update(GIT_ENV)
    env.update(MUSIC_SETTINGS=str(root / "settings.toml"), DAW_RS_PYTHON=str(PYTHON), PYTHONIOENCODING="utf-8")
    return env


def run_lines(cmd_base: list, root: Path, song: str, lines: list[tuple[str, str]]) -> list[str]:
    """Run (who, line) pairs as batches; a failing line ends its batch and the next batch starts after it."""
    outs = []
    i = 0
    while i < len(lines):
        who = lines[i][0]
        j = i
        while j < len(lines) and lines[j][0] == who:
            j += 1
        chunk = [ln for _, ln in lines[i:j]]
        r = subprocess.run([*cmd_base, "--who", who, song, "-"], input="\n".join(chunk) + "\n", cwd=REPO,
                           env=side_env(root), capture_output=True, text=True, encoding="utf-8", errors="replace")
        outs.append(f"[batch --who {who} from line {i + 1}, exit {r.returncode}]")
        outs.extend(r.stdout.splitlines())
        if r.stderr.strip():
            outs.append("[stderr] " + r.stderr.strip().splitlines()[-1])
        m = re.search(r"^line (\d+) failed", r.stdout, re.M)
        i = i + int(m.group(1)) if m else j
    return outs


def run_argv(cmd_base: list, root: Path, argv: list[str]) -> list[str]:
    r = subprocess.run([*cmd_base, *argv], cwd=REPO, env=side_env(root), capture_output=True, text=True,
                       encoding="utf-8", errors="replace")
    return [f"[argv {' '.join(argv)}, exit {r.returncode}]"] + r.stdout.splitlines()


# ---------------------------------------------------------------- normalising
def norm(text: str, root: Path) -> str:
    for r in {str(root), root.as_posix(), str(root).replace("\\", "\\\\")}:
        text = text.replace(r, "<ROOT>")
    text = re.sub(r"\d{4}-\d\d-\d\d[ T]\d\d:\d\d(:\d\d(\.\d+)?)?", "<TIME>", text)
    text = re.sub(r"^\((\d+\.\d) s\)$", "(<T> s)", text, flags=re.M)                       # batch time
    text = re.sub(r", built in \d+\.\d s", "", text)                                       # sample build time
    text = re.sub(r"(rendered bars \d+-\d+ \(\d+\.\d s\)) in \d+\.\d s", r"\1 in <T> s", text)
    text = re.sub(r"(: measure bars .*, )rendered in \d+\.\d s$", r"\1rendered in <T> s", text, flags=re.M)
    text = re.sub(r"^(\d+: synth \S+: .*) \(\d+\.\d s\)$", r"\1 (<T> s)", text, flags=re.M)
    text = re.sub(r"committed [0-9a-f]{7,40}", "committed <HASH>", text)
    text = re.sub(r"^(\d+: )\d\d:\d\d ", r"\1<HM> ", text, flags=re.M)                     # changes rows
    text = re.sub(r" at \d\d:\d\d \(", " at <HM> (", text)                                 # 'you changed ... at 12:30 (...)'
    text = re.sub(r'"pid": \d+', '"pid": <PID>', text)
    return text


def snapshot(root: Path) -> dict[str, str]:
    """relative path -> normalised text, or sha256 for other files."""
    out = {}
    for f in sorted(root.rglob("*")):
        rel = f.relative_to(root).as_posix()
        if f.is_dir() or rel.startswith("songs/.git/") or rel == "settings.toml":
            continue
        data = f.read_bytes()
        if f.suffix in TEXT:
            crlf = "[CRLF line endings]\n" if b"\r\n" in data else ""
            out[rel] = crlf + norm(data.decode("utf-8", errors="replace"), root)
        else:
            out[rel] = "sha256 " + hashlib.sha256(data).hexdigest()
    log = subprocess.run(["git", "log", "--format=%s", "--name-only"], cwd=root / "songs", capture_output=True,
                         text=True, encoding="utf-8")
    out["<git log>"] = norm(log.stdout, root)
    return out


# ---------------------------------------------------------------- scripts
def read_script(path: Path) -> tuple[str, list[tuple[str, str]], list[list[str]]]:
    """-> song name, (who, line) pairs, argv cases (#argv lines)."""
    song, who, lines, argvs = "parity", "claude", [], []
    import shlex
    for raw in path.read_text(encoding="utf-8").splitlines():
        s = raw.strip()
        if s.startswith("#song "):
            song = s.split()[1]
        elif s.startswith("#who "):
            who = s.split()[1]
        elif s.startswith("#argv "):
            argvs.append(shlex.split(s[6:]))
        elif s and not s.startswith("#"):
            lines.append((who, raw))
    return song, lines, argvs


def log_script(log: Path) -> list[tuple[str, str]]:
    lines = []
    for row in log.read_text(encoding="utf-8").splitlines():
        cmd = row.split("\t")[-1]
        word = cmd.split()[0] if cmd.split() else ""
        if word in ("render", "measure"):
            continue
        lines.append(("claude", cmd))
    return lines


def compare(name: str, py: list[str], rs: list[str], py_root: Path, rs_root: Path) -> tuple[list[str], int]:
    bad = []
    a = norm("\n".join(py), py_root).splitlines()
    b = norm("\n".join(rs), rs_root).splitlines()
    if a != b:
        d = list(difflib.unified_diff(a, b, "daw.py", "daw-rs", lineterm="", n=1))
        bad.append(f"{name}: output differs ({sum(1 for x in d if x[:1] in '+-') - 2} lines)\n  " + "\n  ".join(d[:40]))
    fa, fb = snapshot(py_root), snapshot(rs_root)
    for k in sorted(set(fa) | set(fb)):
        if k not in fb:
            bad.append(f"{name}: {k} only on the Python side")
        elif k not in fa:
            bad.append(f"{name}: {k} only on the Rust side")
        elif fa[k] != fb[k]:
            if fa[k].startswith("sha256 "):
                bad.append(f"{name}: {k} differs (binary)")
            else:
                d = list(difflib.unified_diff(fa[k].splitlines(), fb[k].splitlines(), "daw.py", "daw-rs", lineterm="", n=1))
                bad.append(f"{name}: {k} differs\n  " + "\n  ".join(d[:30]))
    return bad, len(fa)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rs", default=str(REPO / "editor" / "target" / "release" / "daw-rs.exe"))
    ap.add_argument("--only")
    ap.add_argument("--log")
    ap.add_argument("--log-name", default="riddim_01")
    ap.add_argument("--keep", action="store_true", help="keep the scratch folders")
    a = ap.parse_args()
    if not Path(a.rs).exists():
        print(f"no daw-rs at {a.rs}; build it with cargo build --release -p music-model")
        return 2
    real = real_settings()
    jobs = []
    if a.log:
        jobs.append((f"log:{Path(a.log).parent.name}", a.log_name, log_script(Path(a.log)), []))
    else:
        for f in sorted(SCRIPTS.glob("*.daw")):
            if a.only and a.only not in f.name:
                continue
            song, lines, argvs = read_script(f)
            jobs.append((f.stem, song, lines, argvs))
    total_bad, ran = [], 0
    py_cmd = [str(PYTHON), "-I", str(DAW_PY)]
    for name, song, lines, argvs in jobs:
        t0 = time.time()
        roots = SCRATCH / name.replace(":", "_")
        py_root, rs_root = roots / "py", roots / "rs"
        make_root(py_root, real)
        make_root(rs_root, real)
        py_out = run_lines(py_cmd, py_root, song, lines)
        rs_out = run_lines([a.rs], rs_root, song, lines)
        for argv in argvs:
            py_out += run_argv(py_cmd, py_root, argv)
            rs_out += run_argv([a.rs], rs_root, argv)
        bad, nfiles = compare(name, py_out, rs_out, py_root, rs_root)
        ran += 1
        words = sorted({ln.split()[0] for _, ln in lines if ln.split()})
        print(f"{name}: {len(lines)} lines, {len(argvs)} argv cases, {nfiles} files compared, "
              f"{'match' if not bad else f'{len(bad)} differences'} ({time.time() - t0:.0f} s); commands: {' '.join(words)}")
        for b in bad:
            print("  " + b.replace("\n", "\n  "))
        total_bad += bad
        if not a.keep and not bad:
            shutil.rmtree(roots, ignore_errors=True)
    print(f"{ran} scripts, {len(total_bad)} differences")
    return 0 if not total_bad else 1


if __name__ == "__main__":
    sys.exit(main())
