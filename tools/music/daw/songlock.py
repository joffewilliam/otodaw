"""The song lock: one command at a time on a song, from any process (docs/editor.md, part 1).

    with SongLock(song_path, who="claude", what="track set hat vol=-6"):
        ...                                   # read, change and save the song and its side files

The lock is the file `<song>.song.toml.lock` beside the song, made with an exclusive create, so the
editor and an agent's `daw.py` run take turns. It holds the owner's process id, who, the command
and the time. A lock whose process has ended is stale and is taken over. A lock is re-entrant for
the object that holds it.
"""
from __future__ import annotations

import json
import os
import time
from pathlib import Path


class LockBusy(Exception):
    pass


def pid_alive(pid: int) -> bool:
    if pid <= 0:
        return False
    if os.name == "nt":
        import ctypes
        k = ctypes.windll.kernel32
        h = k.OpenProcess(0x1000, False, pid)            # PROCESS_QUERY_LIMITED_INFORMATION
        if not h:
            return k.GetLastError() == 5                 # access denied: it exists
        try:
            code = ctypes.c_ulong()
            if not k.GetExitCodeProcess(h, ctypes.byref(code)):
                return True
            return code.value == 259                     # STILL_ACTIVE
        finally:
            k.CloseHandle(h)
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


class SongLock:
    POLL_S = 0.05

    def __init__(self, song_path, who="agent", what="", timeout=600.0):
        self.path = Path(str(song_path) + ".lock")
        self.who, self.what, self.timeout = who, what, timeout
        self.depth = 0

    def read(self) -> dict | None:
        try:
            return json.loads(self.path.read_text(encoding="utf-8") or "{}")
        except (OSError, ValueError):
            return None

    def acquire(self):
        if self.depth:
            self.depth += 1
            return self
        t_end = time.monotonic() + self.timeout
        body = json.dumps({"pid": os.getpid(), "who": self.who, "command": self.what,
                           "since": time.strftime("%Y-%m-%d %H:%M:%S")})
        while True:
            try:
                fd = os.open(self.path, os.O_CREAT | os.O_EXCL | os.O_WRONLY)
            except (FileExistsError, PermissionError) as e:
                # PermissionError on Windows: the old lock is being deleted right now
                info = self.read() if isinstance(e, FileExistsError) else {}
                if info is not None and info.get("pid") is not None and not pid_alive(int(info["pid"])):
                    try:                                  # stale: its process ended
                        self.path.unlink()
                    except OSError:
                        pass
                    continue
                if info is None:                          # being written right now, or unreadable
                    try:
                        age = time.time() - self.path.stat().st_mtime
                    except OSError:
                        continue
                    if age > 30:
                        try:
                            self.path.unlink()
                        except OSError:
                            pass
                        continue
                if time.monotonic() > t_end:
                    i = info or {}
                    raise LockBusy(f"the song is busy: {i.get('who', 'someone')} is running "
                                   f"'{i.get('command', '?')}' since {i.get('since', '?')} (process {i.get('pid', '?')}); "
                                   f"try again when it ends")
                time.sleep(self.POLL_S)
                continue
            except FileNotFoundError:
                raise LockBusy(f"no folder {self.path.parent} for the song") from None
            try:
                os.write(fd, body.encode("utf-8"))
            finally:
                os.close(fd)
            self.depth = 1
            return self

    def release(self):
        if not self.depth:
            return
        self.depth -= 1
        if self.depth == 0:
            # On Windows a file another process is reading can't be deleted for that moment: retry.
            t_end = time.monotonic() + 10.0
            while True:
                try:
                    self.path.unlink()
                    return
                except FileNotFoundError:
                    return
                except PermissionError:
                    if time.monotonic() > t_end:
                        raise LockBusy(f"could not remove the song lock {self.path}") from None
                    time.sleep(0.005)

    def __enter__(self):
        return self.acquire()

    def __exit__(self, *exc):
        self.release()
