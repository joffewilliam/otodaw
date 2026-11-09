"""Parity check: the same command scripts through daw.py (Python) and daw-rs (Rust), compared.

    python tools/music/daw/parity/parity.py [--rs <daw-rs.exe>] [--only <script>] [--keep]
                                              [--log <commands.log> [--log-name riddim_01]]

Each script in parity/scripts/*.daw runs twice, on two scratch folders that start identical: a
`songs/` git repository, a `projects/` folder, a `reports/` folder and a settings file
(MUSIC_SETTINGS) that points at them and at the real tools folder. Lines run as stdin batches
(`<song> -`); when a line fails, the batch stops there (as it should) and the runner starts a new
batch at the next line, so every line runs on both sides. In a script:

    #song <name or path>        the song the following lines run on
    #who <name>                 who runs the following lines
    #argv <args>                a one-command run, after the lines (daw.py <args>)
    #tone <file> <s> <midi>     write a test WAV (a decaying tone)
    #write <file> "<text>"      write a text file (\n for new lines)
    #sub <file> "<old>" "<new>" replace text in a file (a hand edit)
    #move <from> <to>           move a file or folder
    #git <folder>               make a git repository there (with one empty commit)

`{root}` stands for the scratch folder, and file names are relative to it. The # actions run on
both sides at their place among the lines.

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
sys.path.insert(0, str(HERE))
import additions  # noqa: E402  (what Rust has and Python does not; the compare goes around it)
MUSIC = HERE.parents[1]                       # tools/music
REPO = MUSIC.parents[1]
DAW_PY = MUSIC / "daw" / "daw.py"
SCRIPTS = HERE / "scripts"
PYTHON = Path(sys.executable)
# one folder per run, so two runs at once (two worktrees, two agents) never share scratch folders
SCRATCH = Path(os.environ.get("PARITY_SCRATCH", tempfile.gettempdir())) / "daw_parity" / str(os.getpid())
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


def remove(root: Path):
    """Remove a scratch folder, read-only git objects too. Windows can hold a file for a moment
    after the process that used it ends (git, a virus scan), so it tries a few times."""
    for _ in range(20):
        try:
            shutil.rmtree(root, onerror=lambda f, p, e: (os.chmod(p, 0o700), f(p)))
        except FileNotFoundError:
            pass
        except OSError:
            time.sleep(0.25)
        if not root.exists():
            return
        time.sleep(0.25)
    shutil.rmtree(root, ignore_errors=True)


def make_root(root: Path, real: dict):
    if root.exists():
        remove(root)
    (root / "songs").mkdir(parents=True)
    (root / "projects").mkdir()
    (root / "reports").mkdir()
    (root / "settings.toml").write_text(
        f"tools = {q(real['tools'])}\n"
        f"sample_folders = [{', '.join(q(p) for p in real['sample_folders'])}]\n"
        f"plugin_folders = [{', '.join(q(p) for p in real['plugin_folders'])}]\n"
        f"projects = {q(root / 'projects')}\n"
        f"song_folders = [{q(root / 'songs')}]\n"
        f"reports = {q(root / 'reports')}\n", encoding="utf-8")
    git_init(root / "songs")


def git_init(folder: Path):
    env = {**os.environ, **GIT_ENV}
    folder.mkdir(parents=True, exist_ok=True)
    for args in (["init", "-q"], ["config", "user.name", "parity"], ["config", "user.email", "parity@example.invalid"],
                 ["config", "core.autocrlf", "false"], ["commit", "-q", "--allow-empty", "-m", "start"]):
        subprocess.run(["git", *args], cwd=folder, env=env, check=True, capture_output=True)


def side_env(root: Path) -> dict:
    env = {k: v for k, v in os.environ.items() if k not in ("DAW_WHO", "CLAUDECODE")}
    env.update(GIT_ENV)
    env.update(MUSIC_SETTINGS=str(root / "settings.toml"), DAW_RS_PYTHON=str(PYTHON), PYTHONIOENCODING="utf-8")
    return env


def tone(path: Path, seconds: float, midi: float, sr=48000):
    import numpy as np
    import soundfile as sf
    t = np.arange(int(seconds * sr)) / sr
    x = 0.5 * np.sin(2 * np.pi * 440.0 * 2 ** ((midi - 69) / 12) * t) * np.exp(-t * 4)
    path.parent.mkdir(parents=True, exist_ok=True)
    sf.write(str(path), np.stack([x, x]).T, sr, subtype="PCM_24")


def act(root: Path, line: str) -> str:
    """Run one # action of a script on one side."""
    import shlex
    w = shlex.split(line.replace("{root}", root.as_posix()))
    text = lambda v: v.encode("utf-8").decode("unicode_escape")  # noqa: E731
    f = root / w[1]
    if w[0] == "tone":
        tone(f, float(w[2]), float(w[3]))
    elif w[0] == "write":
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_bytes(text(w[2]).encode("utf-8"))
    elif w[0] == "sub":
        old = f.read_bytes().decode("utf-8")
        if text(w[2]) not in old:
            return f"[{line}: text not found]"
        f.write_bytes(old.replace(text(w[2]), text(w[3])).encode("utf-8"))
    elif w[0] == "git":
        git_init(f)
    elif w[0] == "move":
        (root / w[2]).parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(f), str(root / w[2]))
    else:
        return f"[{line}: unknown action]"
    return f"[{line}]"


def run_lines(cmd_base: list, root: Path, lines: list[tuple[str, str, str]]) -> list[str]:
    """Run (who, song, line) rows as batches; a failing line ends its batch and the next batch starts
    after it. Rows with who "!" are # actions."""
    outs = []
    i = 0
    while i < len(lines):
        who, song = lines[i][0], lines[i][1]
        if who == "!":
            outs.append(act(root, lines[i][2]))
            i += 1
            continue
        j = i
        while j < len(lines) and lines[j][:2] == (who, song):
            j += 1
        chunk = [ln.replace("{root}", root.as_posix()) for _, _, ln in lines[i:j]]
        r = subprocess.run([*cmd_base, "--who", who, song.replace("{root}", root.as_posix()), "-"],
                           input="\n".join(chunk) + "\n", cwd=REPO,
                           env=side_env(root), capture_output=True, text=True, encoding="utf-8", errors="replace")
        outs.append(f"[batch --who {who} {song} from line {i + 1}, exit {r.returncode}]")
        outs.extend(r.stdout.splitlines())
        if r.stderr.strip():
            outs.append("[stderr] " + r.stderr.strip().splitlines()[-1])
        m = re.search(r"^line (\d+) failed", r.stdout, re.M)
        i = i + int(m.group(1)) if m else j
    return outs


def run_argv(cmd_base: list, root: Path, argv: list[str]) -> list[str]:
    argv = [x.replace("{root}", root.as_posix()) for x in argv]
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
        parts = f.relative_to(root).parts
        if f.is_dir() or ".git" in parts or rel == "settings.toml":
            continue
        # the Rust side names its undo steps in .history/labels (docs/model.md, "Undo steps"); the
        # Python twin keeps none, and the song and the steps themselves are compared as before
        if ".history" in parts and "labels" in parts:
            continue
        data = f.read_bytes()
        if f.suffix in TEXT:
            crlf = "[CRLF line endings]\n" if b"\r\n" in data else ""
            out[rel] = crlf + norm(data.decode("utf-8", errors="replace"), root)
        else:
            out[rel] = "sha256 " + hashlib.sha256(data).hexdigest()
    for g in sorted(root.rglob(".git")):
        log = subprocess.run(["git", "log", "--format=%s", "--name-only"], cwd=g.parent, capture_output=True,
                             text=True, encoding="utf-8")
        out[f"<git log {g.parent.relative_to(root).as_posix()}>"] = norm(log.stdout, root)
    return out


# ---------------------------------------------------------------- scripts
ACTIONS = ("#tone ", "#write ", "#sub ", "#move ", "#git ")


def read_script(path: Path) -> tuple[list[tuple[str, str, str]], list[list[str]]]:
    """-> (who, song, line) rows (who "!" for # actions), argv cases (#argv lines)."""
    song, who, lines, argvs = "parity", "claude", [], []
    import shlex
    for raw in path.read_text(encoding="utf-8").splitlines():
        s = raw.strip()
        if s.startswith("#song "):
            song = s.split(None, 1)[1]
        elif s.startswith("#who "):
            who = s.split()[1]
        elif s.startswith("#argv "):
            argvs.append(shlex.split(s[6:]))
        elif s.startswith(ACTIONS):
            lines.append(("!", song, s[1:]))
        elif s and not s.startswith("#"):
            lines.append((who, song, raw))
    return lines, argvs


def log_script(log: Path, song: str) -> list[tuple[str, str, str]]:
    lines = []
    for row in log.read_text(encoding="utf-8").splitlines():
        cmd = row.split("\t")[-1]
        word = cmd.split()[0] if cmd.split() else ""
        if word in ("render", "measure"):
            continue
        lines.append(("claude", song, cmd))
    return lines


def compare(name: str, py: list[str], rs: list[str], py_root: Path, rs_root: Path) -> tuple[list[str], int]:
    bad = []
    a = norm("\n".join(py), py_root).splitlines()
    b = additions.fix_output(norm("\n".join(rs), rs_root).splitlines())   # Rust-only additions: additions.py
    if a != b:
        d = list(difflib.unified_diff(a, b, "daw.py", "daw-rs", lineterm="", n=1))
        bad.append(f"{name}: output differs ({sum(1 for x in d if x[:1] in '+-') - 2} lines)\n  " + "\n  ".join(d[:80]))
    fa, fb = snapshot(py_root), snapshot(rs_root)
    for k in fb:
        if k.endswith("commands.log"):
            fb[k] = additions.fix_file_text(fb[k])
    for k in sorted(set(fa) | set(fb)):
        if k not in fb:
            bad.append(f"{name}: {k} only on the Python side")
        elif k not in fa:
            if not additions.rust_only_file(k):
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
    ap.add_argument("--bless", action="store_true",
                    help="write the saved results of the Rust-only scripts (rust_only/expected); read the diff in git")
    ap.add_argument("--rust-only", action="store_true", help="run only the Rust-only scripts (rust_only/*.txt)")
    ap.add_argument("--no-rust-only", action="store_true", help="skip the Rust-only scripts")
    a = ap.parse_args()
    a.rust_only = a.rust_only or a.bless
    if not Path(a.rs).exists():
        print(f"no daw-rs at {a.rs}; build it with cargo build --release -p music-model")
        return 2
    real = real_settings()
    jobs = []
    if a.log:
        jobs.append((f"log:{Path(a.log).parent.name}", log_script(Path(a.log), a.log_name), []))
    elif not a.rust_only:
        for f in sorted(SCRIPTS.glob("*.daw")):
            if a.only and a.only not in f.name:
                continue
            lines, argvs = read_script(f)
            jobs.append((f.stem, lines, argvs))
    total_bad, ran = [], 0
    py_cmd = [str(PYTHON), "-I", str(DAW_PY)]
    for name, lines, argvs in jobs:
        t0 = time.time()
        roots = SCRATCH / name.replace(":", "_")
        py_root, rs_root = roots / "py", roots / "rs"
        make_root(py_root, real)
        make_root(rs_root, real)
        py_out = run_lines(py_cmd, py_root, lines)
        rs_out = run_lines([a.rs], rs_root, lines)
        for argv in argvs:
            py_out += run_argv(py_cmd, py_root, argv)
            rs_out += run_argv([a.rs], rs_root, argv)
        bad, nfiles = compare(name, py_out, rs_out, py_root, rs_root)
        ran += 1
        words = sorted({ln.split()[0] for w, _, ln in lines if w != "!" and ln.split()})
        nacts = sum(1 for w, _, _ in lines if w == "!")
        print(f"{name}: {len(lines) - nacts} lines, {nacts} actions, {len(argvs)} argv cases, {nfiles} files compared, "
              f"{'match' if not bad else f'{len(bad)} differences'} ({time.time() - t0:.0f} s); commands: {' '.join(words)}")
        for b in bad:
            print("  " + b.replace("\n", "\n  "))
        total_bad += bad
        if not a.keep and not bad:
            remove(roots)
    if jobs:
        print(f"{ran} scripts, {len(total_bad)} differences")
        print(*additions.summary(), sep=chr(10))
    only_failed = 0
    if not a.log and not a.no_rust_only:
        import rustonly
        n, only_failed = rustonly.run_all(sys.modules[__name__], a.rs, a.only, a.bless, a.keep, real)
        print(f"{n} Rust-only scripts, {only_failed} failures")
    try:
        SCRATCH.rmdir()  # only when every script's folder went
    except OSError:
        pass
    return 0 if not total_bad and not only_failed else 1


if __name__ == "__main__":
    sys.exit(main())
