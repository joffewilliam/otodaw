"""Test helper for test_renderlock.py: takes the render lock (MUSIC_LOCK_PATH) and holds it.

    python lock_holder.py <spin|sleep> <seconds> [child]

spin: burns CPU while holding; sleep: holds at zero CPU. child: also starts a sleeping child
process first, so the waiter has a process tree to kill. Prints "locked <child pid>" once it holds
the lock, then "released" after letting go.
"""
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import renderlock  # noqa: E402


def main():
    mode, secs = sys.argv[1], float(sys.argv[2])
    kid = None
    if len(sys.argv) > 3 and sys.argv[3] == "child":
        kid = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(600)"])
    with renderlock.plugin_lock():
        print(f"locked {kid.pid if kid else 0}", flush=True)
        end = time.monotonic() + secs
        while time.monotonic() < end:
            if mode == "spin":
                x = 0
                for i in range(200000):
                    x += i * i
            else:
                time.sleep(min(0.5, max(0.0, end - time.monotonic())))
    print("released", flush=True)
    if kid:
        kid.kill()


if __name__ == "__main__":
    main()
