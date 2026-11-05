"""Render lock tests (tools/music/renderlock.py). Headless, about 40 s, never touches the real lock:

    "D:\\New folder\\tools\\music\\venv\\Scripts\\python.exe" tools/music/tests/test_renderlock.py

Each test uses its own temp lock file (MUSIC_LOCK_PATH) and short MUSIC_LOCK_STUCK_S /
MUSIC_LOCK_POLL_S, starts its own holder processes (lock_holder.py) and kills any it left behind.
"""
import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import psutil

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import renderlock  # noqa: E402

HOLDER = HERE / "lock_holder.py"


def _sleep_forever(_):
    time.sleep(600)


def _spin(secs):
    end = time.monotonic() + secs
    x = 0
    while time.monotonic() < end:
        for i in range(100000):
            x += i * i
    return secs


class LockTest(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="renderlock_test_"))
        self.lock = self.dir / "render.lock"
        self.env_old = {k: os.environ.get(k) for k in ("MUSIC_LOCK_PATH", "MUSIC_LOCK_STUCK_S", "MUSIC_LOCK_POLL_S")}
        os.environ["MUSIC_LOCK_PATH"] = str(self.lock)
        os.environ["MUSIC_LOCK_STUCK_S"] = "3"
        os.environ["MUSIC_LOCK_POLL_S"] = "0.5"
        self.procs = []

    def tearDown(self):
        for p in self.procs:
            if p.stdout:
                p.stdout.close()
            for q in [p] + (p.children(recursive=True) if p.is_running() else []):
                with contextlib.suppress(psutil.Error):
                    q.kill()
        psutil.wait_procs(self.procs, timeout=10)
        for k, v in self.env_old.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        shutil.rmtree(self.dir, ignore_errors=True)

    def holder(self, mode, secs, child=False):
        """Start a holder; return (psutil.Popen, child pid or 0) once it has the lock."""
        args = [sys.executable, str(HOLDER), mode, str(secs)] + (["child"] if child else [])
        p = psutil.Popen(args, stdout=subprocess.PIPE, text=True)
        self.procs.append(p)
        line = p.stdout.readline().strip()
        self.assertTrue(line.startswith("locked"), f"holder said {line!r}")
        return p, int(line.split()[1])

    def acquire(self):
        """Take the lock in this process; return (seconds waited, printed text)."""
        buf = io.StringIO()
        t0 = time.monotonic()
        with contextlib.redirect_stdout(buf):
            with renderlock.plugin_lock():
                waited = time.monotonic() - t0
                owner = renderlock.read_owner(self.lock)
                self.assertEqual(owner["pid"], os.getpid())
        return waited, buf.getvalue()

    def test_acquire_and_release(self):
        me = psutil.Process()
        with renderlock.plugin_lock():
            owner = renderlock.read_owner(self.lock)
            self.assertEqual(owner["pid"], me.pid)
            self.assertAlmostEqual(owner["create_time"], me.create_time(), places=2)
            self.assertIn("cmd", owner)
            self.assertIn("started", owner)
        self.assertFalse(renderlock.owner_path(self.lock).exists())
        p, _ = self.holder("sleep", 0)          # another process gets it straight away
        self.assertEqual(p.wait(timeout=20), 0)

    def test_reentrant(self):
        with renderlock.plugin_lock():
            with renderlock.plugin_lock():
                self.assertTrue(renderlock.owner_path(self.lock).exists())
            self.assertTrue(renderlock.owner_path(self.lock).exists())
            self.assertEqual(renderlock.read_owner(self.lock)["pid"], os.getpid())
        self.assertFalse(renderlock.owner_path(self.lock).exists())
        self.assertEqual(renderlock.plugin_lock._depth, 0)

    def test_waits_for_busy_holder(self):
        p, _ = self.holder("spin", 7)          # uses CPU for 7 s, over twice MUSIC_LOCK_STUCK_S
        waited, out = self.acquire()
        self.assertEqual(p.wait(timeout=20), 0, "busy holder was killed")
        self.assertGreater(waited, 5.0)
        self.assertIn("waiting for another render", out)
        self.assertNotIn("killed", out)

    def test_kills_idle_holder_tree(self):
        p, kid = self.holder("sleep", 120, child=True)
        self.assertTrue(psutil.pid_exists(kid))
        owner = renderlock.read_owner(self.lock)   # the venv python.exe launcher's child is the holder
        self.assertIn(owner["pid"], [p.pid] + [q.pid for q in p.children(recursive=True)])
        waited, out = self.acquire()
        self.assertLess(waited, 20.0)
        self.assertGreater(waited, 2.5)         # not before MUSIC_LOCK_STUCK_S
        self.assertIn("render lock: the holder used no CPU", out)
        self.assertIn(f"PID {owner['pid']}", out)
        p.wait(timeout=10)                       # the launcher exits once its python is killed
        self.assertIn("lock_holder.py", out)
        self.assertIsNotNone(p.poll(), "holder still alive")
        self.assertFalse(psutil.pid_exists(kid) and psutil.Process(kid).status() != psutil.STATUS_ZOMBIE,
                         "holder's child still alive")

    def test_stale_owner_with_dead_pid_ignored(self):
        dead = psutil.Popen([sys.executable, "-c", "pass"])
        ct = dead.create_time()
        dead.wait(timeout=20)
        renderlock.owner_path(self.lock).write_text(json.dumps(
            {"pid": dead.pid, "create_time": ct, "cmd": "old", "started": "x"}), encoding="utf-8")
        waited, out = self.acquire()
        self.assertLess(waited, 1.0)
        self.assertNotIn("killed", out)
        self.assertFalse(renderlock.owner_path(self.lock).exists())

    def test_pid_reuse_guard(self):
        p, _ = self.holder("sleep", 6)          # idle holder, but its owner file is replaced below
        victim = psutil.Popen([sys.executable, "-c", "import time; time.sleep(600)"])
        self.procs.append(victim)
        # The owner file names a live, idle process whose create time does not match: a reused PID.
        renderlock.owner_path(self.lock).write_text(json.dumps(
            {"pid": victim.pid, "create_time": victim.create_time() - 1000.0, "cmd": "reused", "started": "x"}),
            encoding="utf-8")
        waited, out = self.acquire()
        self.assertNotIn("killed", out)
        self.assertTrue(victim.is_running(), "a process with a reused PID was killed")
        self.assertEqual(p.wait(timeout=20), 0, "holder was killed")
        self.assertGreater(waited, 4.0)


class WorkerWatchTest(unittest.TestCase):
    def setUp(self):
        self.env_old = {k: os.environ.get(k) for k in ("MUSIC_LOCK_STUCK_S", "MUSIC_LOCK_POLL_S")}
        os.environ["MUSIC_LOCK_STUCK_S"] = "3"
        os.environ["MUSIC_LOCK_POLL_S"] = "0.5"

    def tearDown(self):
        for k, v in self.env_old.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def test_stuck_workers_raise(self):
        t0 = time.monotonic()
        with self.assertRaises(renderlock.WorkersStuck) as cm:
            with ProcessPoolExecutor(max_workers=2) as ex:
                futs = [ex.submit(_sleep_forever, i) for i in range(2)]
                renderlock.wait_workers(futs, ex)
        self.assertLess(time.monotonic() - t0, 30.0)
        self.assertIn("made no CPU progress", str(cm.exception))
        self.assertEqual(psutil.Process().children(recursive=True), [])

    def test_busy_workers_finish(self):
        with ProcessPoolExecutor(max_workers=2) as ex:
            futs = [ex.submit(_spin, 5) for _ in range(2)]   # longer than MUSIC_LOCK_STUCK_S
            renderlock.wait_workers(futs, ex)
            self.assertEqual([f.result() for f in futs], [5, 5])


if __name__ == "__main__":
    unittest.main(verbosity=2)
