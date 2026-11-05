"""The render lock: one plugin render at a time on this PC, across every process and worktree.

A render's plugin workers peak around 13 GB at MUSIC_WORKERS=3, so two at once can run the PC out
of RAM. The lock is an msvcrt byte lock on render.lock; the OS frees it if the holder dies.

A holder can also hang without dying (a deadlocked worker pool at zero CPU). So:
- The holder writes an owner file next to the lock (render.lock.owner.json: PID, process create
  time, command line, start time) once it has the lock, and removes it on release.
- A waiter checks the owner every MUSIC_LOCK_POLL_S seconds (default 30). If the holder's whole
  process tree (holder + all descendants) has used less than STUCK_CPU_S of CPU time for
  MUSIC_LOCK_STUCK_S seconds (default 300), the waiter prints who it is, how long it has been idle
  and its command, kills the tree and takes the lock. Plugin loads wait 10-40 s with little CPU and
  real renders always use CPU, so 300 s of no CPU means stuck.
- The owner's process create time must match, so a reused PID is never killed. An owner file whose
  PID is dead is ignored.
- wait_workers() is the holder side: it waits on a worker pool and raises WorkersStuck when the
  workers make no CPU progress for MUSIC_LOCK_STUCK_S, instead of hanging with the lock held.

MUSIC_LOCK_PATH overrides the lock file (tests use a temp file so they never touch the real lock).
"""
from __future__ import annotations

import json
import os
import sys
import time
from concurrent.futures import ALL_COMPLETED, wait
from pathlib import Path

import psutil

sys.path.insert(0, str(Path(__file__).resolve().parent))
from paths import TOOLS  # noqa: E402

DEFAULT_PATH = TOOLS / "render.lock"
STUCK_CPU_S = 0.5      # a process tree that gains less CPU time than this over the whole window is idle
TRY_EVERY_S = 2.0      # how often a waiter tries the lock


def _env_float(name, default):
    raw = os.environ.get(name, "").strip()
    if not raw:
        return default
    try:
        v = float(raw)
    except ValueError:
        raise ValueError(f"{name} must be a number of seconds, got '{raw}'") from None
    if v <= 0:
        raise ValueError(f"{name} must be more than 0, got '{raw}'")
    return v


def lock_path() -> Path:
    raw = os.environ.get("MUSIC_LOCK_PATH", "").strip()
    return Path(raw) if raw else DEFAULT_PATH


def owner_path(lock: Path) -> Path:
    return lock.with_name(lock.name + ".owner.json")


def stuck_s():
    return _env_float("MUSIC_LOCK_STUCK_S", 300.0)


def poll_s():
    return _env_float("MUSIC_LOCK_POLL_S", 30.0)


def read_owner(lock: Path):
    try:
        return json.loads(owner_path(lock).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def live_owner(owner):
    """psutil.Process for the owner file's PID when that process is alive and is the same process
    (create time matches), else None (dead PID, or the PID now belongs to another process)."""
    if not owner:
        return None
    try:
        p = psutil.Process(int(owner["pid"]))
        if abs(p.create_time() - float(owner["create_time"])) > 0.01:
            return None
        return p
    except (psutil.Error, KeyError, TypeError, ValueError):
        return None


def tree(p):
    """p and all its descendants that are still alive."""
    try:
        return [p] + p.children(recursive=True)
    except psutil.Error:
        return []


def tree_cpu(procs):
    """(summed user + system CPU seconds, set of PIDs) over the processes that are still alive."""
    total, pids = 0.0, set()
    for q in procs:
        try:
            c = q.cpu_times()
            total += c.user + c.system
            pids.add(q.pid)
        except psutil.Error:
            pass
    return total, frozenset(pids)


class IdleWatch:
    """Tracks how long a set of processes has gone without CPU progress. update(procs) returns the
    idle seconds. Progress is a CPU gain over STUCK_CPU_S since the last progress, or a change in
    which processes exist (a worker started or finished)."""

    def __init__(self):
        self.ref = None   # (time, cpu, pids) at the last progress

    def update(self, procs, now=None):
        now = time.monotonic() if now is None else now
        cpu, pids = tree_cpu(procs)
        if self.ref is None or pids != self.ref[2] or abs(cpu - self.ref[1]) > STUCK_CPU_S:
            self.ref = (now, cpu, pids)
        return now - self.ref[0]


def kill_tree(p):
    procs = tree(p)
    for q in reversed(procs):   # children first
        try:
            q.kill()
        except psutil.Error:
            pass
    psutil.wait_procs(procs, timeout=15)
    return len(procs)


def _describe(owner):
    return (f"PID {owner.get('pid')}, holding since {owner.get('started', '?')}, "
            f"command: {owner.get('cmd', '?')}")


class plugin_lock:
    """Context manager. Re-entrant within one process, so a song's own plugin_render() calls and
    its main render can nest."""

    _depth = 0
    _f = None
    _path = None

    def __enter__(self):
        import msvcrt
        plugin_lock._depth += 1
        if plugin_lock._depth > 1:
            return self
        path = lock_path()
        path.parent.mkdir(parents=True, exist_ok=True)
        stuck, poll = stuck_s(), poll_s()
        f = open(path, "a+b")
        waited = False
        watch, watched, next_check = IdleWatch(), None, 0.0
        try:
            while True:
                try:
                    f.seek(0)
                    msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
                    break
                except OSError:
                    pass
                now = time.monotonic()
                owner = read_owner(path)
                if not waited:
                    who = f" ({_describe(owner)})" if live_owner(owner) else ""
                    print(f"waiting for another render to finish its plugin pass{who}", flush=True)
                    waited = True
                if now >= next_check:
                    next_check = now + poll
                    p = live_owner(owner)
                    key = (p.pid, owner.get("create_time")) if p else None
                    if key != watched:
                        watch, watched = IdleWatch(), key
                    if p is not None:
                        idle = watch.update(tree(p), now)
                        if idle >= stuck:
                            n = kill_tree(p)
                            print(f"render lock: the holder used no CPU for {idle:.0f} s "
                                  f"(MUSIC_LOCK_STUCK_S={stuck:g}); killed it and its {n - 1} child processes. "
                                  f"{_describe(owner)}", flush=True)
                            watch, watched = IdleWatch(), None
                            continue
                time.sleep(min(TRY_EVERY_S, poll))
        except BaseException:
            f.close()
            plugin_lock._depth -= 1
            raise
        plugin_lock._f, plugin_lock._path = f, path
        _write_owner(path)
        return self

    def __exit__(self, *exc):
        import msvcrt
        plugin_lock._depth -= 1
        if plugin_lock._depth > 0:
            return
        f, path = plugin_lock._f, plugin_lock._path
        plugin_lock._f = plugin_lock._path = None
        mine = read_owner(path)
        if mine and mine.get("pid") == os.getpid():
            try:
                owner_path(path).unlink()
            except OSError:
                pass
        f.seek(0)
        msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)
        f.close()


def _write_owner(path):
    me = psutil.Process()
    owner = {"pid": me.pid, "create_time": me.create_time(),
             "cmd": " ".join([sys.executable] + sys.argv),
             "started": time.strftime("%Y-%m-%d %H:%M:%S")}
    dst = owner_path(path)
    tmp = dst.with_name(dst.name + f".{me.pid}.tmp")
    tmp.write_text(json.dumps(owner), encoding="utf-8")
    for _ in range(20):   # a waiter may have the file open for a moment
        try:
            os.replace(tmp, dst)
            return
        except PermissionError:
            time.sleep(0.05)
    tmp.unlink(missing_ok=True)


class WorkersStuck(RuntimeError):
    """A render's worker processes used no CPU for MUSIC_LOCK_STUCK_S; they were killed."""


def wait_workers(futures, pool=None, what="plugin workers"):
    """Wait for every future, checking this process's descendants (the pool workers) for CPU
    progress every MUSIC_LOCK_POLL_S. If they make none for MUSIC_LOCK_STUCK_S, kill them, shut the
    pool down and raise WorkersStuck. Returns when all futures are done (results are not read)."""
    stuck, poll = stuck_s(), poll_s()
    me = psutil.Process()
    watch = IdleWatch()
    pending = set(futures)
    while pending:
        _, pending = wait(pending, timeout=poll, return_when=ALL_COMPLETED)
        if not pending:
            return
        kids = me.children(recursive=True)
        idle = watch.update(kids)
        if idle >= stuck:
            for q in kids:
                try:
                    q.kill()
                except psutil.Error:
                    pass
            psutil.wait_procs(kids, timeout=15)
            if pool is not None:
                pool.shutdown(wait=False, cancel_futures=True)
            raise WorkersStuck(
                f"{len(pending)} of {len(futures)} {what} made no CPU progress for {idle:.0f} s "
                f"(MUSIC_LOCK_STUCK_S={stuck:g}); killed {len(kids)} worker processes and released the "
                f"render lock. Run the render again; if it hangs again, render with MUSIC_WORKERS=1 to find "
                f"the stuck instrument.")
