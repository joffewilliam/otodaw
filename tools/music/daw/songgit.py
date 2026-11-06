"""Commit one song's own files to the git repository that holds the song folder
(docs/editor.md, part 7).

    commit(files, "drop 1: hats down 3 dB") -> (short hash or None, what happened)

Only the given files go in the commit (git commit --only), so other staged or changed files in the
repository stay as they are. Hooks run as usual. Nothing is pushed here.
"""
from __future__ import annotations

import subprocess
from pathlib import Path


def _git(args, cwd) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *args], cwd=str(cwd), capture_output=True, text=True, encoding="utf-8",
                          errors="replace", creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))


def commit(files, message: str) -> tuple[str | None, str]:
    files = [Path(f).resolve() for f in files]
    folder = files[0].parent
    try:
        top = _git(["rev-parse", "--show-toplevel"], folder)
    except FileNotFoundError:
        return None, "git is not installed; nothing committed"
    if top.returncode != 0:
        return None, f"{folder} is not in a git repository; nothing committed"
    names = []
    for f in files:
        tracked = _git(["ls-files", "--error-unmatch", "--", f.name], folder).returncode == 0
        if f.exists() or tracked:
            names.append(f.name)
    if not names:
        return None, "no song files to commit"
    r = _git(["add", "-A", "--", *names], folder)
    if r.returncode != 0:
        return None, f"git add failed: {(r.stderr or r.stdout).strip().splitlines()[-1:]}"
    staged = _git(["diff", "--cached", "--name-only", "--", *names], folder)
    if not staged.stdout.strip():
        return None, "nothing to commit: the song files match the last commit"
    r = _git(["commit", "-q", "-m", message, "--only", "--", *names], folder)
    if r.returncode != 0:
        tail = (r.stderr or r.stdout).strip().splitlines()
        return None, f"git commit failed: {tail[-1] if tail else r.returncode}"
    h = _git(["rev-parse", "--short", "HEAD"], folder).stdout.strip()
    return h, f"committed {h} ({', '.join(n for n in names if n in staged.stdout)})"
