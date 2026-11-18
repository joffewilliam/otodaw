"""The command layer of the music creator app (docs/daw.md, docs/guide).

    python tools/music/daw/daw.py [--who <name>] <song> <command ...>   one command
    python tools/music/daw/daw.py [--who <name>] <song> -              many commands from stdin, one per line

<song> is a song file path, or a name: `riddim_01` means <song folder>/riddim_01.song.toml, looked
up in the song folders from the settings (settings.py; default tools/music/songs).
Each command edits the song file (through song.py, which checks every value) and prints what
changed in a line or two. A command that fails leaves the song as it was and says why and how to
fix it. In a batch, the first failing line stops the run; the lines before it are kept.

Every change saves the old file in a hidden folder beside the song (`songs/.history/<name>/`,
the last 500 versions), so `undo` steps back one change at a time and `redo` steps forward again
until the next new change.

The editor and an agent can work on one song at once (docs/editor.md, part 1): each command takes
the song lock (`<song>.song.toml.lock`), reads the song again if the file changed, and lands in
reports/daw/<song>/commands.log as `time <tab> who <tab> result <tab> command`. who is `user` for
the editor, or the agent's name (--who, else DAW_WHO, else claude or codex when run from their
shells, else agent).

Python API: Session(path, who=).run(tokens) -> list of output lines (raises CommandError);
run_batch(session, text) -> (lines, ok); tokenize(line) -> tokens.
"""
from __future__ import annotations

import copy
import difflib
import os
import shlex
import math
import re
import time
import tomllib
import traceback
from dataclasses import dataclass
from pathlib import Path

from . import MUSIC
from .changes import ChangesLog, diff as song_diff
from .notes import NotesFile, Offer, Option, OptionsFile, now as time_now
from .song import NAME_RE, Clip, Section, Song, SongError, SongInfo, key_root_mode
from .songlock import LockBusy, SongLock
from . import layout as _layout
import paths as _paths  # noqa: E402  (tools/music is on sys.path through daw/__init__)
import settings as _settings  # noqa: E402

REPO = MUSIC.parents[1]
SONG_FOLDERS = list(_paths.SETTINGS.song_folders)
SONGS = SONG_FOLDERS[0]
REPORTS = _paths.SETTINGS.reports       # logs and renders of flat songs (layout.py)
PROJECTS = _paths.SETTINGS.projects     # the projects folder: <name>/<name>.song.toml
CACHE = _settings.cache_folder()        # the player's output files of projects
GENRES = REPO / "docs" / "music_research" / "genres"
HISTORY_KEEP = 500
USER = "user"                  # who the editor's commands run as
WHO_RE = re.compile(r"[A-Za-z0-9_\-]+(?::[A-Za-z0-9_\-]+)?")   # claude, or agent:claude (the editor's MCP server)
DRUM_WORDS = ("kick", "clap", "snare", "hat", "perc", "drum", "cymbal", "crash", "ride", "shaker", "tom",
              "fx", "noise", "riser", "impact", "sweep", "zap", "fill")
NOTE_NAMES = ("C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B")


class CommandError(Exception):
    pass


# ---------------------------------------------------------------- small parsers
def tokenize(line: str) -> list[str]:
    """Split a command line on spaces. "..." or '...' keep spaces (quotes can sit inside a token:
    key="D# minor"). An unquoted token that starts with # starts a comment."""
    toks, cur, quote, quoted = [], [], None, False
    for ch in line:
        if quote:
            if ch == quote:
                quote = None
            else:
                cur.append(ch)
        elif ch in "\"'":
            quote, quoted = ch, True
        elif ch.isspace():
            if cur or quoted:
                toks.append("".join(cur))
            cur, quoted = [], False
        elif ch == "#" and not cur and not quoted:
            break
        else:
            cur.append(ch)
    if quote:
        raise CommandError("a quote is not closed")
    if cur or quoted:
        toks.append("".join(cur))
    return toks


_NUM = re.compile(r"([+-]?(?:\d+\.?\d*|\.\d+))\s*([a-zA-Z%]*)")


def num(text, what: str, units=("db",), lo=None, hi=None) -> float:
    """'-3', '-3dB', '120ms' -> float. units: allowed unit words (lower case); '' always allowed."""
    m = _NUM.fullmatch(str(text).strip())
    if not m or (m.group(2) and m.group(2).lower() not in units):
        u = f" (units: {', '.join(units)})" if units else ""
        raise CommandError(f"{what}: '{text}' is not a number{u}")
    v = float(m.group(1))
    if m.group(2).lower() == "s" and "ms" in units:
        v *= 1000.0
    if (lo is not None and v < lo) or (hi is not None and v > hi):
        raise CommandError(f"{what}: {v:g} is outside {lo:g} .. {hi:g}")
    return v


def seconds(text, what) -> float:
    """'0.5', '0.5s', '200ms' -> seconds."""
    m = _NUM.fullmatch(str(text).strip())
    if not m or m.group(2).lower() not in ("", "s", "ms"):
        raise CommandError(f"{what}: '{text}' is not a time in seconds (0.5, 0.5s or 200ms)")
    return float(m.group(1)) / (1000.0 if m.group(2).lower() == "ms" else 1.0)


def split_args(args, flags=(), keys=None):
    """-> (kv dict, set of flags, positional list). key=value tokens go to kv; listed flag words
    go to flags. keys: allowed kv keys (None = any)."""
    kv, fl, pos = {}, set(), []
    for a in args:
        m = re.fullmatch(r"([A-Za-z_][A-Za-z0-9_]*)=(.*)", a, re.S)
        if m:
            k = m.group(1).lower()
            if keys is not None and k not in keys:
                raise CommandError(f"unknown option '{k}='; options: {', '.join(sorted(keys)) or 'none'}")
            kv[k] = m.group(2)
        elif a.lower() in flags:
            fl.add(a.lower())
        else:
            pos.append(a)
    return kv, fl, pos


def note_name(midi: float | None, cents=True) -> str:
    if midi is None:
        return "no clear pitch"
    k = int(round(midi))
    c = round((midi - k) * 100)
    base = f"{NOTE_NAMES[k % 12]}{k // 12 - 1}"
    return base + (f" {c:+d}c" if cents and abs(c) >= 5 else "")


def scale_pcs(key: str) -> tuple[int, set]:
    from compose import SCALES
    root, mode = key_root_mode(key)
    rpc = NOTE_NAMES.index(root) if root in NOTE_NAMES else NOTE_NAMES.index(
        {"Db": "C#", "Eb": "D#", "Gb": "F#", "Ab": "G#", "Bb": "A#", "Cb": "B", "Fb": "E"}.get(root, root))
    return rpc, {(rpc + s) % 12 for s in SCALES[mode]}


def key_note(midi: float | None, key: str) -> str:
    """'' when in key, else a short fix: 'not in D# minor: pitch -1 puts it on D#'."""
    if midi is None:
        return ""
    k = int(round(midi))
    off = (midi - k) * 100
    _, pcs = scale_pcs(key)
    if k % 12 in pcs and abs(off) < 35:
        return ""
    if k % 12 in pcs:
        return f"{off:+.0f} cents off the grid: pitch {-off / 100:+.2f}"
    for d in (-1, 1, -2, 2):
        if (k + d) % 12 in pcs:
            return f"not in {key}: pitch {d - off / 100:+.2f} puts it on {NOTE_NAMES[(k + d) % 12]}"
    return f"not in {key}"


def key_fits(pc: int, mode: str, key: str) -> bool:
    """A measured key (root pitch class, major/minor) fits the song key: the same root, or the
    relative major or minor."""
    rpc, _ = scale_pcs(key)
    _, smode = key_root_mode(key)
    if pc == rpc:
        return True
    if mode == "minor" and smode in ("major", "ionian", "lydian", "mixolydian"):
        return (pc + 3) % 12 == rpc
    if mode == "major" and smode in ("minor", "aeolian", "dorian", "phrygian", "harmonic_minor", "melodic_minor"):
        return (pc + 9) % 12 == rpc
    return False


def looks_drum(*names) -> bool:
    t = " ".join(n.lower() for n in names if n)
    return any(w in t for w in DRUM_WORDS)


def parse_where(text: str, song: Song):
    """'9-16' | '9' | '9:2.5' (bar 9, beat 2.5) | section name | 'all' -> (first, last, beat)."""
    t = text.strip()
    if t == "all":
        return 1, song.info.bars, 1.0
    m = re.fullmatch(r"(\d+)(?::(\d+(?:\.\d+)?))?(?:-(\d+))?", t)
    if m:
        a = int(m.group(1))
        b = int(m.group(3)) if m.group(3) else a
        beat = float(m.group(2)) if m.group(2) else 1.0
        return a, b, beat
    for s in song.info.sections:
        if s.name == t:
            return s.bars[0], s.bars[1], 1.0
    secs = ", ".join(s.name for s in song.info.sections) or "none yet"
    raise CommandError(f"'{text}' is not bars (9-16, 9, 9:2.5, all) or a section (sections: {secs})")


def parse_range(args, song: Song, default="all"):
    t = args[0] if args else default
    a, b, _ = parse_where(t, song)
    if not 1 <= a <= b <= song.info.bars:
        raise CommandError(f"bars {a}-{b}: the song has bars 1-{song.info.bars} (song bars=<n> makes it longer)")
    return a, b


def song_name_of(path: Path) -> str:
    n = path.name
    for suf in (".song.toml", ".toml"):
        if n.endswith(suf):
            return n[: -len(suf)]
    return path.stem


def song_path(arg: str) -> Path:
    """A song name is looked up as a project in the projects folder, then in each song folder
    (settings), first match wins; a new song goes in the first song folder. A path is used as it
    is."""
    p = Path(arg)
    if p.suffix == ".toml" or "/" in arg or "\\" in arg or p.exists():
        return p if p.is_absolute() else (Path.cwd() / p).resolve()
    if PROJECTS and (Path(PROJECTS) / arg / f"{arg}.song.toml").exists():
        return Path(PROJECTS) / arg / f"{arg}.song.toml"
    for d in SONG_FOLDERS:
        if (Path(d) / f"{arg}.song.toml").exists():
            return Path(d) / f"{arg}.song.toml"
    return SONGS / f"{arg}.song.toml"


def join_tokens(toks) -> str:
    """Tokens back to one command line that tokenize() reads the same way (quotes where needed)."""
    out = []
    for t in toks:
        if t and not re.search(r"[\s\"']", t) and not t.startswith("#"):
            out.append(t)
            continue
        m = re.fullmatch(r"([A-Za-z_][A-Za-z0-9_]*)=(.*)", t, re.S)
        if '"' not in t:
            out.append(f'{m.group(1)}="{m.group(2)}"' if m else f'"{t}"')
        elif "'" not in t:
            out.append(f"{m.group(1)}='{m.group(2)}'" if m else f"'{t}'")
        else:
            out.append(shlex.quote(t))                  # both quote kinds: '..'"'"'..' reads back the same
    return " ".join(out)


def default_who() -> str:
    w = os.environ.get("DAW_WHO", "").strip()
    if w:
        return w
    if os.environ.get("CLAUDECODE"):
        return "claude"
    if any(k.startswith("CODEX_") for k in os.environ):
        return "codex"
    return "agent"


# ---------------------------------------------------------------- commands table
@dataclass
class Cmd:
    name: str
    fn: object
    usage: list
    examples: list
    about: str
    mutates: bool
    writes: bool = False          # writes files beside the song (undo, notes, offers): takes the lock too


COMMANDS: dict[str, Cmd] = {}
ALIASES = {"tracks": "track", "clips": "clip", "samples": "sample", "sections": "section", "auto": "automate",
           "automation": "automate", "?": "help", "ls": "show", "grid": "show", "play": "audition", "sc": "sidechain",
           "pat": "pattern"}


def command(name, usage, examples, about, mutates=True, writes=False):
    def deco(fn):
        COMMANDS[name] = Cmd(name, fn, [usage] if isinstance(usage, str) else list(usage),
                             [examples] if isinstance(examples, str) else list(examples), about, mutates, writes)
        return fn
    return deco


def lookup(word: str) -> Cmd | None:
    w = word.lower()
    return COMMANDS.get(ALIASES.get(w, w))


def _parse_song(text: str, path) -> Song:
    try:
        return Song.loads(text, path)
    except tomllib.TOMLDecodeError as e:
        raise SongError(f"{Path(path).name}: not valid TOML: {e}") from None


# ---------------------------------------------------------------- the session
class Session:
    """One song file and the commands run on it. run(tokens) -> output lines.

    who: `user` for the editor, else the agent's name. dry: a scratch copy that never writes
    (offer checks); it shares the renderer's memory cache with the session it came from."""
    DISK_CACHE = True             # renderer track cache on disk (tests turn it off)
    LOCK_TIMEOUT = 600.0          # seconds to wait for the song lock

    def __init__(self, path, who: str | None = None, dry: bool = False, _song=None):
        self.path = Path(path)
        self.name = song_name_of(self.path)
        self.who = who or default_who()
        if not WHO_RE.fullmatch(self.who):
            raise SongError(f"who '{self.who}': use letters, digits, '_' and '-', and one ':' "
                            "after a kind (agent:claude)")
        self.dry = dry
        if _song is not None or dry:
            self.song, self._text = _song, (_song.dumps() if _song is not None else None)
        else:
            self._text = self.path.read_text(encoding="utf-8") if self.path.exists() else None
            self.song: Song | None = _parse_song(self._text, self.path) if self._text is not None else None
        self._mem, self._emem = None, None
        self.disk_cache = Session.DISK_CACHE
        self.lock = SongLock(self.path, self.who, timeout=Session.LOCK_TIMEOUT)
        self.offer: Offer | None = None          # an offer block being written (offer ... offer end)
        self._offer_current: set = set()
        self._offer_lines: dict = {}
        self.batch_line: int | None = None       # the batch line being run (offer errors name it)
        self._post: list = []                    # run after a successful save (pick)

    # ------------------------------------------------ files beside the song
    @property
    def notes_path(self) -> Path:
        return self.path.with_name(f"{self.name}.notes.toml")

    @property
    def options_path(self) -> Path:
        return self.path.with_name(f"{self.name}.options.toml")

    @property
    def layout(self) -> _layout.Layout:
        """Where this song's history, logs and renders go (a project folder, or a flat song)."""
        return _layout.of(self.path, reports=REPORTS, cache=CACHE)

    @property
    def changes_log(self) -> ChangesLog:
        return ChangesLog(self.layout.logs)

    def song_files(self) -> list[Path]:
        """The song's own files: what a song commit holds."""
        return [self.path, self.notes_path, self.options_path]

    def scratch(self) -> "Session":
        """A dry copy of this session's song (nothing it runs is saved or logged)."""
        sc = Session(self.path, who=self.who, dry=True, _song=copy.deepcopy(self.song) if self.song else None)
        if self.song is not None:
            sc.song.path = self.path
        sc.disk_cache = self.disk_cache
        if self._mem is None and self.song is not None:
            self.renderer()
        sc._mem, sc._emem = self._mem, self._emem
        return sc

    def refresh(self):
        """Read the song again if its file changed since this session last read or wrote it."""
        if self.dry:
            return
        text = self.path.read_text(encoding="utf-8") if self.path.exists() else None
        if text != self._text:
            try:
                self.song = _parse_song(text, self.path) if text is not None else None
            except SongError as e:
                raise CommandError(f"{self.path.name} was changed outside the commands and does not read: {e}") from None
            self._text = text

    # ------------------------------------------------ helpers for commands
    def need(self) -> Song:
        if self.song is None:
            raise CommandError(f"no song file {self.path.name} yet; start it with: new key=\"F minor\" bpm=140 bars=8")
        return self.song

    def renderer(self):
        from .render import Renderer
        r = Renderer(self.need(), disk_cache=self.disk_cache)
        if self._mem is None:
            self._mem, self._emem = r.mem, r.editor.mem
        else:
            r.mem, r.editor.mem = self._mem, self._emem
        return r

    @property
    def history_dir(self) -> Path:
        return self.layout.history

    def _numbered(self, d: Path, text: str | None, keep: int):
        d.mkdir(parents=True, exist_ok=True)
        have = sorted(d.glob("*.*"))
        n = int(have[-1].name.split(".")[0]) + 1 if have else 1   # 000123.toml, or 000123.toml.gz from the editor
        f = d / (f"{n:06d}.toml" if text is not None else f"{n:06d}.none")
        f.write_text(text or "", encoding="utf-8", newline="\n")
        for old in sorted(d.glob("*.*"))[:-keep]:
            old.unlink()

    def snapshot(self, text: str | None):
        """Keep the song as it was before a change (None: there was no file), for undo."""
        hidden = self.history_dir if self.layout.project else self.history_dir.parent   # the .history folder
        new_dir = not hidden.exists()
        self._numbered(self.history_dir, text, HISTORY_KEEP)
        if new_dir:
            _hide(hidden)

    def history(self) -> list[Path]:
        return sorted(self.history_dir.glob("*.*")) if self.history_dir.exists() else []

    @property
    def redo_dir(self) -> Path:
        return self.history_dir / "redo"

    def redo_list(self) -> list[Path]:
        return sorted(self.redo_dir.glob("*.*")) if self.redo_dir.exists() else []

    def clear_redo(self):
        for f in self.redo_list():
            f.unlink()

    def restore(self, text: str | None):
        """Make the song file `text` (None: no file) and read it."""
        if text is None:
            if self.path.exists():
                self.path.unlink()
            self.song = None
        else:
            song = _parse_song(text, self.path)
            tmp = self.path.with_suffix(".tmp")
            tmp.write_text(text, encoding="utf-8", newline="\n")
            tmp.replace(self.path)
            self.song = song
        self._text = text

    # ------------------------------------------------ run
    def run(self, toks: list[str]) -> list[str]:
        """Run one command under the song lock and append it to reports/daw/<song>/commands.log as
        `time <tab> who <tab> result <tab> command`."""
        if not toks:
            return []
        cmd = lookup(toks[0])
        locked = False
        try:
            if not self.dry:
                self.lock.what = join_tokens(toks)
                try:
                    self.lock.acquire()
                except LockBusy as e:
                    raise CommandError(str(e)) from None
                locked = True
            try:
                self.refresh()
                if locked and not (cmd is not None and (cmd.mutates or cmd.writes)):
                    self.lock.release()                   # reading commands (render, measure) run unlocked
                    locked = False
                old_text, old_song = self._text, self.song
                out = self._run(toks)
                if not self.dry and self._text != old_text:
                    out += self._record(toks, old_song)
            finally:
                if locked:
                    self.lock.release()
        except CommandError as e:
            self._log(toks, "error: " + str(e).splitlines()[0])
            raise
        self._log(toks, "ok")
        return out

    def _log(self, toks, result):
        if self.dry:
            return
        if self.layout.project and not self.layout.folder.is_dir():
            return                                      # the project moved or was renamed: don't make its folder again
        try:
            d = self.layout.logs
            d.mkdir(parents=True, exist_ok=True)
            with open(d / "commands.log", "a", encoding="utf-8") as f:
                f.write(f"{time.strftime('%Y-%m-%d %H:%M:%S')}\t{self.who}\t{result}\t{join_tokens(toks)}\n")
        except OSError:
            pass

    def _record(self, toks, old_song) -> list[str]:
        """Log what the command changed, and tell an agent when it touched what someone else changed
        since the agent's last turn (`done`)."""
        items = song_diff(old_song, self.song)
        if not items:
            return []
        log = self.changes_log
        rows = log.entries()
        log.add(self.who, join_tokens(toks), items)
        if self.who == USER:
            return []
        touched = {t for c in items for t in c.touched}
        lines = []
        for r in log.since_mark(self.who, "done", rows):
            for c in r.get("changed", []):
                if touched & set(c.get("touched", [])):
                    who = "you" if r["who"] == USER else r["who"]
                    ln = f"{who} changed {c['subject']} at {r['time'][11:16]} ({c['detail']})"
                    if ln not in lines:
                        lines.append(ln)
        return lines

    def _run(self, toks: list[str]) -> list[str]:
        cmd = lookup(toks[0])
        if cmd is None:
            name = toks[0].lower()
            close = difflib.get_close_matches(name, list(COMMANDS) + list(ALIASES), n=3)
            hint = f"; did you mean {' or '.join(close)}?" if close else ""
            raise CommandError(f"unknown command '{toks[0]}'{hint} (help lists the commands)")
        before_text = self._text
        old = self.song
        self._post = []
        if cmd.mutates and old is not None:
            self.song = copy.deepcopy(old)
            self.song.path = self.path
        try:
            out = cmd.fn(self, toks[1:])
        except CommandError as e:
            self.song = old
            raise CommandError(f"{e}\n  usage: {cmd.usage[0]}" + ("" if len(cmd.usage) == 1 else f"  (help {cmd.name})")) from None
        except (SongError, ValueError, KeyError, FileNotFoundError) as e:
            self.song = old
            msg = e.args[0] if isinstance(e, KeyError) and e.args else str(e)
            raise CommandError(f"{msg}\n  usage: {cmd.usage[0]}" + ("" if len(cmd.usage) == 1 else f"  (help {cmd.name})")) from None
        except Exception as e:  # a bug, not a bad command: say where
            self.song = old
            tb = traceback.extract_tb(e.__traceback__)[-1]
            raise CommandError(f"internal error {type(e).__name__}: {e} (at {Path(tb.filename).name}:{tb.lineno}); "
                               "the song is unchanged") from None
        if cmd.mutates and self.song is not None:
            changed = old is None or before_text is None or self.song.dumps() != old.dumps()
            if changed and self.dry:
                try:
                    self.song.validate()
                    Song.loads(self.song.dumps())
                except SongError as e:
                    self.song = old
                    raise CommandError(f"{e}\n  usage: {cmd.usage[0]}") from None
            elif changed:
                try:
                    self.song.save(self.path)
                except SongError as e:
                    self.song = old
                    raise CommandError(f"{e}\n  usage: {cmd.usage[0]}") from None
                self._text = self.path.read_text(encoding="utf-8")
                self.snapshot(before_text)
                self.clear_redo()
        for fn in self._post:
            out += fn()
        self._post = []
        return out


def _hide(p: Path):
    try:
        import ctypes
        ctypes.windll.kernel32.SetFileAttributesW(str(p), 0x02)
    except Exception:
        pass


def run_batch(session: Session, text: str):
    """Run many command lines. Stops at the first failing line. -> (output lines, ok).
    For an agent, the last line says when notes, picks or changes by others wait."""
    out, ok = _batch(session, text)
    if session.offer is not None:
        out.append(f"offer {session.offer.name} was not saved: an offer block ends with offer end")
        session.offer = None
    w = waiting_line(session)
    if w:
        out.append(w)
    return out, ok


def _batch(session: Session, text: str):
    out = []
    lines = text.splitlines()
    done = 0
    for i, line in enumerate(lines, 1):
        try:
            toks = tokenize(line)
        except CommandError as e:
            out += [f"line {i} failed: {line.strip()}", f"  error: {e}", _stop_line(done, i)]
            return out, False
        if not toks:
            continue
        session.batch_line = i
        try:
            res = session.run(toks)
        except CommandError as e:
            msg = str(e).split("\n")
            out += [f"line {i} failed: {line.strip()}", f"  error: {msg[0]}"] + msg[1:] + [_stop_line(done, i)]
            return out, False
        finally:
            session.batch_line = None
        done += 1
        out += [f"{i}: {r}" for r in res]
    out.append(f"ok: {done} command{'s' if done != 1 else ''}")
    return out, True


def waiting_line(s: Session) -> str | None:
    """'2 new notes, 1 pick: run notes, picks' when something new waits for an agent; None for the
    editor or when nothing waits."""
    if s.who == USER or s.dry:
        return None
    parts, cmds = [], []
    try:
        n = len(NotesFile(s.notes_path).unread()) if s.notes_path.exists() else 0
        p = len(OptionsFile(s.options_path).unread_picks()) if s.options_path.exists() else 0
    except SongError as e:
        return f"the notes or options file does not read: {e}"
    rows = s.changes_log.since_mark(s.who, "changes")
    if n:
        parts.append(f"{n} new note{'s' if n != 1 else ''}")
        cmds.append("notes")
    if p:
        parts.append(f"{p} pick{'s' if p != 1 else ''}")
        cmds.append("picks")
    if rows:
        k = len(rows)
        users = all(r.get("who") == USER for r in rows)
        parts.append(f"{k} hand edit{'s' if k != 1 else ''}" if users else f"{k} change{'s' if k != 1 else ''} by others")
        cmds.append("changes")
    return f"{', '.join(parts)}: run {', '.join(cmds)}" if parts else None


def _stop_line(done, i):
    return (f"stopped: {done} command{'s' if done != 1 else ''} before line {i} are saved; line {i} and after were not run "
            "(the song is as it was before line {i})").replace("{i}", str(i))


# ---------------------------------------------------------------- song and sections
def _genre_file(genre: str) -> Path:
    gfile = GENRES / f"{genre}.toml"
    if not gfile.exists():
        raise CommandError(f"no genre file {genre}; genres: {', '.join(p.stem for p in GENRES.glob('*.toml'))}")
    return gfile


def _song_line(song: Song) -> str:
    """'riddim_01: riddim, 140 BPM, F minor, 86 bars (147.4 s)'; what is not set yet says so."""
    i = song.info
    parts = [i.genre or "no genre yet", f"{i.bpm:g} BPM" if i.bpm else "no BPM yet", i.key or "no key yet",
             f"{i.bars} bars" + (f" ({i.bars * song.bar_s:.1f} s)" if i.bpm else "")]
    return f"{i.name}: {', '.join(parts)}"


@command("new", 'new [key="F minor"] [bpm=140] [bars=8] [genre=riddim] [force]',
         ['new key="D# minor" bpm=140 bars=24', "new bars=64"],
         "Start a song file. Genre, bpm and key can wait: set them later with song. With a genre and no "
         "bpm, bpm is the genre's common tempo. force replaces an existing file (undo brings it back).")
def c_new(s: Session, a):
    kv, fl, pos = split_args(a, flags={"force"}, keys={"key", "bpm", "bars", "genre"})
    if pos:
        raise CommandError(f"unexpected '{pos[0]}'")
    if s.path.exists() and "force" not in fl:
        raise CommandError(f"{s.path.name} already exists; add force to start over (undo brings it back)")
    genre = kv.get("genre", "")
    bpm = None
    if "bpm" in kv:
        bpm = num(kv["bpm"], "bpm", units=("bpm",), lo=40, hi=300)
    elif genre:
        g = tomllib.loads(_genre_file(genre).read_text(encoding="utf-8"))
        bpm = float(g.get("tempo", {}).get("bpm", {}).get("common", 120))
    if genre:
        _genre_file(genre)
    bars = int(num(kv.get("bars", 8), "bars", units=(), lo=1, hi=2000))
    s.song = Song(SongInfo(s.name, genre, float(bpm) if bpm else None, kv.get("key", ""), bars, []), path=s.path)
    s.song.validate()
    return [f"new song {_song_line(s.song)} -> {s.path}"]


@command("song", 'song [bpm=] [key="F minor"] [bars=] [genre=]', ["song bars=86", 'song bpm=140 key="F minor"'],
         "Show or change the song's tempo, key, length and genre. In a new project the tempo and key may "
         "not be set yet: set them when the song needs them. Set by hand, they are the user's choice: "
         "work to them.")
def c_song(s: Session, a):
    song = s.need()
    kv, _, pos = split_args(a, keys={"bpm", "key", "bars", "genre", "name"})
    if pos:
        raise CommandError(f"unexpected '{pos[0]}'; use key=value")
    ch = {}
    if "bpm" in kv:
        if kv["bpm"].strip() == "":
            if song.clips:
                raise CommandError("the song has clips: it keeps a BPM (give a number)")
            ch["bpm"] = None
        else:
            ch["bpm"] = num(kv["bpm"], "bpm", units=("bpm",))
    if "bars" in kv:
        ch["bars"] = int(num(kv["bars"], "bars", units=()))
    if kv.get("genre", "").strip():
        _genre_file(kv["genre"].strip())
    for k in ("key", "genre", "name"):
        if k in kv:
            ch[k] = kv[k].strip()
    if ch:
        song.set_song(**ch)
    return [f"song {_song_line(song)}, "
            f"{len(song.tracks)} tracks, {len(song.samples)} samples, {len(song.clips)} clips"]


@command("section", ["section <name> <bars> [<name> <bars> ...]", "section remove <name>", "section"],
         ["section intro 1-8 drop 9-24", "section remove intro"],
         "Name parts of the arrangement. Section names that start with intro, build, drop, break, "
         "outro or impact are compared with the reference project of that kind by measure.")
def c_section(s: Session, a):
    song = s.need()
    if a and a[0] == "remove":
        for n in a[1:]:
            song.remove_section(n)
        return [f"removed section {', '.join(a[1:])}"] + _sections_line(song)
    if len(a) % 2:
        raise CommandError("give pairs of <name> <bars>, like: section intro 1-8 drop 9-24")
    for n, b in zip(a[::2], a[1::2]):
        m = re.fullmatch(r"(\d+)-(\d+)", b) or re.fullmatch(r"(\d+)", b)
        if not m:
            raise CommandError(f"section {n}: bars '{b}' should be like 9-16")
        bars = [int(m.group(1)), int(m.group(m.lastindex))]
        song.set_section(n, bars)
    return _sections_line(song)


def _sections_line(song):
    if not song.info.sections:
        return ["no sections yet"]
    return ["sections: " + ", ".join(f"{x.name} {x.bars[0]}-{x.bars[1]}" for x in song.info.sections)]


# ---------------------------------------------------------------- library
@command("find", "find <type or words> [key=F] [bpm=130-150] [length<2] [attack<0.02] [tail>1] [bright=dark] [pack=] "
         "[loop|one_shot] [n=10] [page=2]",
         ["find 808", "find punchy kick", "find bright clap length<1 n=5", "find bass loop bpm=150",
          "find 808 long tail key=any", "find snare attack<0.01 page=2"],
         "List the library samples that fit. Say the type and describe the sound: bright, dark, warm, short, long, "
         "punchy, soft, tight, noisy or clean, a slow or fast attack, a long or short tail. A describing word is "
         "compared with what each sample measures, not with its name. Any other word must be in its name or tags. "
         "With a type, a sample named for the type comes before one that has the type from another word, and a "
         "sample far longer than is usual for the type comes after the rest unless you say a length. "
         "Samples that fit equally come in turn from each pack and from dark to bright, short to long, so the first "
         "rows are different sounds. The same search always lists them in the same order. The first line says how "
         "many fit; page=2 lists the next rows. A word that fits no sample is left out and named under the table: say "
         "it another way. length, attack and tail are in seconds, with < or >: attack is the time to the loudest "
         "point, tail the time the sound takes to fade. bright= takes bright, dark, mid, a least Hz or lo-hi Hz. "
         "pack= takes part of a pack's name. Uses the song key unless key= is given (key=any for all). "
         "The tune column is the semitones to the key.", mutates=False)
def c_find(s: Session, a):
    from . import library as L
    if not a:
        raise CommandError("say what to look for, like: find 808")
    kw = L.parse_cli_query(a)
    note = ""
    if not kw.get("key") and s.song is not None and s.song.info.key:
        kw["key"] = s.song.info.key
        note = f" (in {s.song.info.key}; key=any for every key)"
    if kw.get("key") in ("any", "none", "all"):
        kw["key"] = None
    kw.setdefault("limit", 10)
    kw = {k: v for k, v in kw.items() if v not in (None, [], "")}
    got = L.search(**kw)
    if not got["total"] and note:
        kw.pop("key")
        got = L.search(**kw)
        note = f" (none in {s.song.info.key}; these are in other keys: tune or pitch them)"
    rows, total = got["rows"], got["total"]
    said = [f"No name and no measurement matched: {', '.join(got['unused'])}. Say it another way."] if got["unused"] else []
    if not total:
        return [f"no match{note}" if said else f"no match{note}; try fewer words"] + said
    limit, page = max(0, kw.get("limit") or 0), kw.get("page", 1)
    if not rows:                                            # a page after the last one
        return [f"no rows on page {page}{note}: the last page is {(total + limit - 1) // max(1, limit)}"] + said
    first = (page - 1) * limit + 1 if limit else 1
    if len(rows) < total:
        head = f"{first}-{first + len(rows) - 1} of {total} samples that fit{note}:"
    else:
        head = f"1 sample that fits{note}:" if total == 1 else f"{total} samples that fit{note}:"
    out = [head] + L.table(rows, show_tune=bool(kw.get("key"))).split("\n") + said
    if limit and page * limit < total:
        asked = [x for x in a if not x.lower().startswith("page=")]
        out.append(f"Next rows: find {join_tokens(asked)} page={page + 1}")
    return out


def resolve_library_id(text: str):
    """A library id, or a unique tail of one ('sparky_808_eb'). -> record or None."""
    from . import library as L
    rec = L.get(text)
    if rec:
        return rec
    data = L._index()["samples"]
    low = text.lower()
    hits = [r for i, r in data.items() if i.lower().endswith("/" + low)] or \
           [r for i, r in data.items() if low in i.lower()]
    if len(hits) == 1:
        return hits[0]
    if len(hits) > 1:
        raise CommandError(f"'{text}' matches {len(hits)} library samples ({', '.join(h['id'] for h in hits[:4])}"
                           f"{', ...' if len(hits) > 4 else ''}); give more of the id")
    return None


@command("audition", "audition <song sample[.slice] | library id>",
         ["audition bass.3", "audition <id from find>"],
         "Measure a song sample after its edits (length, slices, root note, peak, loudness) and write it to "
         "reports/daw/<song>/audition/ to listen; or show a library sample's tags.", mutates=False)
def c_audition(s: Session, a):
    if not a:
        raise CommandError("name a song sample or a library id")
    name = a[0]
    if s.song is not None and name.split(".")[0] in s.song.samples:
        info, smp = sample_info(s, name)
        out_dir = s.layout.renders / "audition"
        out_dir.mkdir(parents=True, exist_ok=True)
        import soundfile as sf
        f = out_dir / f"{name.replace('.', '_')}.wav"
        sf.write(str(f), smp.x.T, smp.sr, subtype="PCM_24")
        return [info, f"wrote {f}"]
    rec = resolve_library_id(name)
    if rec is None:
        have = ", ".join(sorted(s.song.samples)) if s.song else "none"
        raise CommandError(f"'{name}' is not a song sample ({have}) or a library id (find lists ids)")
    tune = ""
    if s.song is not None and s.song.info.key and rec.get("root_midi") is not None and rec["kind"] == "one_shot":
        kn = key_note(float(rec["root_midi"]), s.song.info.key)
        tune = f"; {kn}" if kn else f"; in {s.song.info.key}"
    out = [f"{rec['id']}: {rec['name']} ({rec['pack']}), {rec['kind']} {rec['type']}, {rec['length_s']:.2f} s, "
           f"peak {rec['peak_db']:.1f} dBFS, loudness {rec.get('loudness', float('nan')):.1f} LUFS",
           f"key {rec.get('key') or '-'}, root {rec.get('root_note') or '-'}, bpm {rec.get('bpm') or '-'}, "
           f"brightness {rec.get('centroid_hz') or 0:.0f} Hz, {rec.get('stereo', '')}, tags {' '.join(rec['tags'])}{tune}"]
    if rec.get("use"):
        out.append(f"use: {rec['use']}")
    return out


def sample_info(s: Session, name: str):
    """Build a song sample (or slice) and describe it in one line. -> (line, Sample)."""
    import numpy as np
    from .edit import EditError
    song = s.need()
    r = s.renderer()
    t0 = time.time()
    try:
        smp = r.editor.get(name)
    except EditError as e:
        raise CommandError(str(e)) from None
    took = time.time() - t0
    base = name.split(".")[0]
    full = r.editor.get(base)
    x = smp.x
    secs = x.shape[1] / smp.sr
    pk = float(20 * np.log10(max(float(np.abs(x).max()), 1e-12)))
    parts = [f"{secs:.2f} s ({secs / song.beat_s:.2f} beats)"]
    if "." not in name and full.slices:
        lens = [(b - a) / smp.sr / song.beat_s for a, b in full.slices]
        same = max(lens) - min(lens) < 0.02 if lens else False
        parts.append(f"{len(full.slices)} slices (0-{len(full.slices) - 1})" + (f" of {lens[0]:.2g} beats" if same else ""))
    drum = looks_drum(name, song.sample(base).from_.split("/")[-1])
    if secs > 4.0:                       # a loop or a long sound: its key, not one root note
        from .sample_analysis import chroma_key
        pc, mode, corr = chroma_key(x.mean(axis=0), smp.sr)
        if pc is not None and corr >= 0.6:
            parts.append(f"key reads {NOTE_NAMES[pc]} {mode}" + ("" if drum or not song.info.key else
                         f" ({'in' if key_fits(pc, mode, song.info.key) else 'not'} {song.info.key})"))
        else:
            parts.append("no clear key")
    else:
        root = None
        if secs >= 0.09:
            from .edit import measure_root
            root = measure_root(x, smp.sr)
        if root is not None:
            kn = key_note(root, song.info.key) if song.info.key else ""
            parts.append(f"root {note_name(root)}" + (f" ({kn})" if kn and not drum else ""))
        else:
            parts.append("no clear pitch")
    parts.append(f"peak {pk:+.1f} dBFS")
    if pk > 0.05:
        parts.append("over 0 dBFS: add normalize or lower the clip gain")
    if took > 2:
        parts.append(f"built in {took:.1f} s")
    return f"{name}: " + ", ".join(parts), smp


def split_edits(tokens) -> list[str]:
    """['tune', 'D#1', 'trim', '0', '1.8s,', 'fade', 'out', '40ms'] -> ['tune D#1', 'trim 0 1.8s', 'fade out 40ms'].
    A new edit starts at an edit name or after a comma."""
    from .edit import OPS
    edits, cur = [], []
    for t in tokens:
        if t == ",":
            if cur:
                edits.append(" ".join(cur)); cur = []
            continue
        end = t.endswith(",") and "=" not in t
        t = t.rstrip(",") if end else t
        if t in OPS and cur and not (len(cur) == 3 and cur[0] == "part"):
            edits.append(" ".join(cur)); cur = []
        cur.append(t)
        if end:
            edits.append(" ".join(cur)); cur = []
    if cur:
        edits.append(" ".join(cur))
    return edits


def resolve_from(text: str, song_path: Path | None = None) -> str:
    """A sample source: a file or a library id. A file inside a project folder is kept relative to
    it (`samples/scream.wav`), so the project still plays when the folder moves; other files get
    their full path."""
    if text == "resample":
        return text
    p = Path(text)
    folder = Path(song_path).parent if song_path and _layout.is_project(song_path) else None
    near = [folder / p] if folder else []
    for c in ([p] if p.is_absolute() else near + [Path.cwd() / p, REPO / p, MUSIC / p]):
        if c.is_file():
            c = c.resolve()
            if folder:
                try:
                    return c.relative_to(folder.resolve()).as_posix()
                except ValueError:
                    pass
            return c.as_posix()
    rec = resolve_library_id(text)
    if rec:
        return rec["id"]
    raise CommandError(f"'{text}' is not a file or a library id (find lists ids; quote paths with spaces)")


@command("sample", ["sample <name> <library id | file> [edit ...]", "sample <name> + <edit ...>",
                    "sample <name> edits <edit ...>", "sample remove <name>", "sample [<name>]"],
         ["sample 808 <id from find> tune D#1 trim 0 2b fade out 30ms",
          "sample bass <loop id from find> stretch 150 140 chop beats 0.5",
          "sample 808 + drive 6dB", "sample bass_lo bass pitch -12"],
         "Add or change a song sample: a library id (or a unique end of one), a file, or another song sample "
         "name (copies its source and edits). Edits run in order at render time: tune <note>, pitch <semis>, "
         "stretch <from bpm> [<to>], trim <a> <b>, fade in|out <t>, reverse, chop beats <n> | chop onsets, "
         "layer <sample> [dB], drive <dB>, normalize [dB], resample synth|track|group ... "
         "Times: 0.5s, 200ms, 2b (beats), end. + adds edits to the end; edits replaces them.")
def c_sample(s: Session, a):
    song = s.need()
    if not a:
        if not song.samples:
            return ["no samples yet (find, then sample <name> <id>)"]
        return [f"{n}: {sd.from_.split('/')[-1]}" + (f" | {', '.join(sd.edits)}" if sd.edits else "") for n, sd in song.samples.items()]
    if a[0] == "remove":
        for n in a[1:]:
            song.remove_sample(n)
        return [f"removed sample {', '.join(a[1:])}"]
    name = a[0]
    if len(a) == 1:
        song.sample(name)
        return [sample_info(s, name)[0]]
    if a[1] in ("+", "add"):
        sd = song.sample(name)
        song.set_sample(name, sd.from_, list(sd.edits) + split_edits(a[2:]))
    elif a[1] == "edits":
        sd = song.sample(name)
        song.set_sample(name, sd.from_, split_edits(a[2:]))
    else:
        src = a[1]
        if src in song.samples and src != name:
            other = song.samples[src]
            song.set_sample(name, other.from_, list(other.edits) + split_edits(a[2:]))
        elif src == "resample" and a[2:3] != ["resample"]:     # sample x resample track bass 9-16 ...
            song.set_sample(name, "resample", split_edits(["resample"] + a[2:]))
        else:
            song.set_sample(name, resolve_from(src, s.path), split_edits(a[2:]))
    sd = song.sample(name)
    head = f"sample {name} = {sd.from_.split('/')[-1]}" + (f" | {', '.join(sd.edits)}" if sd.edits else "")
    return [head, sample_info(s, name)[0]]


@command("synth", ["synth <name> <part> [recipe=] [note=D#2] [beats=4] [seed=1] [words ...] [edit ...]", "synth"],
         ["synth growl1 growl seed=3 chop beats 1", "synth sub1 sub recipe=clean_sine_sub note=D#1 beats=8"],
         "Build a Surge XT sound from the genre's recipes (framework/recipes/<genre>.toml), render one held note "
         "(the song key root in octave 2 unless note= is given) and keep it as a song sample. Words pick a "
         "recipe by its words. Edits after it work as in sample. The first build of a sound takes a while "
         "(Surge loads and the level is calibrated); then it is cached. synth alone lists parts and recipes.")
def c_synth(s: Session, a):
    song = s.need()
    if not a:
        import tomllib
        if not song.info.genre:
            return ["no genre yet: synth recipes come from the genre (song genre=riddim)"]
        f = MUSIC / "framework" / "recipes" / f"{song.info.genre}.toml"
        if not f.exists():
            return [f"no Surge recipes for {song.info.genre}"]
        rec = tomllib.loads(f.read_text(encoding="utf-8"))
        return [f"{part}: {', '.join(sorted(v))}" for part, v in rec.items() if isinstance(v, dict)]
    if len(a) < 2:
        raise CommandError("give a name and a part, like: synth growl1 growl")
    from .edit import OPS
    name, part = a[0], a[1]
    rest = a[2:]
    k = next((i for i, t in enumerate(rest) if t in OPS), len(rest))
    kv, _, words = split_args(rest[:k], keys={"recipe", "note", "beats", "seed"})
    spec = ["resample", "synth", part] + [f"{x}={v}" for x, v in kv.items()]
    if words:
        spec.append("words=" + ",".join(words))
    song.set_sample(name, "resample", [" ".join(spec)] + split_edits(rest[k:]))
    t0 = time.time()
    line = sample_info(s, name)[0]
    return [f"synth {name}: {' '.join(spec[2:])} ({time.time() - t0:.1f} s)", line]


# ---------------------------------------------------------------- tracks
def _track_kw(kv, fl):
    kw = {}
    for k, v in kv.items():
        if k in ("vol", "volume", "volume_db", "db"):
            kw["volume_db"] = num(v, "volume", lo=-120, hi=12)
        elif k == "pan":
            kw["pan"] = num(v, "pan", units=(), lo=-1, hi=1)
        elif k == "group":
            kw["group"] = "" if v in ("", "none", "master") else v
        else:
            raise CommandError(f"unknown track option '{k}='; use vol=, pan=, group=, mute or unmute")
    if "mute" in fl:
        kw["mute"] = True
    if "unmute" in fl:
        kw["mute"] = False
    return kw


def _track_line(song, t):
    bits = [t.kind if t.kind != "track" else ""]
    bits.append(f"vol {t.volume_db:+g} dB")
    if t.pan:
        bits.append(f"pan {t.pan:+g}")
    if t.mute:
        bits.append("muted")
    bits.append(f"-> {t.group or 'master'}")
    if t.sends:
        bits.append("sends " + ", ".join(f"{r} {d:+g} dB" for r, d in t.sends.items()))
    if t.sidechain:
        sc = t.sidechain
        bits.append(f"ducked by {sc['from']} {sc.get('depth_db', 6):g} dB")
    if t.instrument:
        p = song.plugins.get(t.instrument)
        bits.append(f'instrument: plugin "{p.name}"' if p else f"instrument: plugin {t.instrument}")
    if t.fx:
        bits.append(f"fx: {' | '.join(t.fx)}")
    n = len(song.clips_on(t.name))
    if t.kind == "track":
        bits.append(f"{n} clip{'s' if n != 1 else ''}")
    return f"{t.name}: " + ", ".join(b for b in bits if b)


@command("track", ["track add <name> [vol=-3] [pan=0] [group=<g>] [mute]", "track set <name> [vol=] [pan=] [group=|none] [mute|unmute]",
                   "track mute <name>", "track unmute <name>", "track remove <name> [clips]", "track rename <old> <new>", "track [<name>]"],
         ["track add kick group=drums vol=-4", "track set bass_b vol=-6", "track remove fx2 clips"],
         "Add, change, remove or list tracks. vol is the fader in dB; group= sends it to a group track. "
         "remove ... clips also removes its clips.")
def c_track(s: Session, a):
    song = s.need()
    if not a:
        return [_track_line(song, t) for t in song.tracks] or ["no tracks yet"]
    sub = a[0]
    # `track mute <track>` and `track unmute <track>` are `track set <track> mute|unmute`; a
    # track called mute keeps the name when the next word isn't a track
    if sub in ("mute", "unmute") and len(a) >= 2 and (not song.has_track(sub) or song.has_track(a[1])):
        sub, a = "set", ["set", a[1], sub] + a[2:]
    if sub not in ("add", "set", "remove", "rename"):
        if song.has_track(sub):
            if len(a) == 1:
                return [_track_line(song, song.track(sub))]
            sub, a = "set", ["set"] + a
        elif sub in ("mute", "unmute"):
            raise CommandError(f"track {sub} needs a track name: track {sub} <track>")
        else:
            raise CommandError(f"no track '{sub}'; add it with: track add {sub}")
    if len(a) < 2:
        raise CommandError(f"track {sub} needs a track name")
    name = a[1]
    if sub == "add":
        kv, fl, pos = split_args(a[2:], flags={"mute", "unmute"})
        if pos:
            raise CommandError(f"unexpected '{pos[0]}'")
        song.add_track(name, **_track_kw(kv, fl))
        return [f"added {_track_line(song, song.track(name))}"]
    if sub == "set":
        kv, fl, pos = split_args(a[2:], flags={"mute", "unmute"})
        if pos:
            raise CommandError(f"unexpected '{pos[0]}'")
        kw = _track_kw(kv, fl)
        if not kw:
            raise CommandError("nothing to set; use vol=, pan=, group=, mute or unmute")
        song.set_track(name, **kw)
        return [_track_line(song, song.track(name))]
    if sub == "remove":
        n = len(song.clips_on(name))
        song.remove_track(name, with_clips="clips" in a[2:])
        return [f"removed track {name}" + (f" and its {n} clips" if n else "")]
    if len(a) < 3:
        raise CommandError("track rename <old> <new>")
    song.rename_track(name, a[2])
    return [f"renamed track {name} to {a[2]}"]


@command("group", ["group <name> [<track> ...] [vol=] [fx effect...]", "group <name> remove <track> ..."],
         ["group bass bass_a bass_b sub", "group drums kick clap hats vol=-3"],
         "Make a group track (a bus) if it does not exist and route the listed tracks into it. A group "
         "can feed another group. Its own effects go on with fx <group> add ....")
def c_group(s: Session, a):
    song = s.need()
    if not a:
        raise CommandError("name the group, like: group drums kick clap")
    name = a[0]
    if len(a) > 1 and a[1] == "remove":
        for t in a[2:]:
            if song.track(t).group != name:
                raise CommandError(f"{t} is not in group {name}")
            song.set_track(t, group="")
        return [f"{', '.join(a[2:])} now feed the master"]
    kv, fl, pos = split_args(a[1:], flags={"mute", "unmute"})
    made = False
    if not song.has_track(name):
        song.add_track(name, kind="group", **_track_kw(kv, fl))
        made = True
    else:
        if song.track(name).kind != "group":
            raise CommandError(f"'{name}' is a {song.track(name).kind} track, not a group")
        if kv or fl:
            song.set_track(name, **_track_kw(kv, fl))
    for t in pos:
        song.set_track(t, group=name)
    kids = [t.name for t in song.children(name)]
    return [f"{'made ' if made else ''}group {name}: {', '.join(kids) or 'no tracks yet'}"
            f" -> {song.track(name).group or 'master'}, vol {song.track(name).volume_db:+g} dB"]


@command("return", "return <name> [effect ...] [vol=]",
         ["return verb reverb size=60% wet=100%", "return echo delay 1/4 feedback=35% wet=100%"],
         "Make a return track (an effect bus fed by sends) with an optional effect. Send to it with send.")
def c_return(s: Session, a):
    song = s.need()
    if not a:
        raise CommandError("name the return, like: return verb reverb size=60% wet=100%")
    name = a[0]
    vol = [x for x in a[1:] if x.lower().startswith("vol=")]
    spec = " ".join(x for x in a[1:] if x not in vol)
    kw = _track_kw(dict(x.split("=", 1) for x in vol), set())
    fxl = []
    if spec:
        from . import fx as fxm
        _no_plugin_add(spec)
        fxm.parse(spec)
        fxl = [spec]
    if song.has_track(name):
        t = song.track(name)
        if t.kind != "return":
            raise CommandError(f"'{name}' is a {t.kind} track, not a return")
        song.set_track(name, **kw, **({"fx": t.fx + fxl} if fxl else {}))
    else:
        song.add_track(name, kind="return", fx=fxl, **kw)
    return [_track_line(song, song.track(name))]


@command("send", "send <track> <return> <dB | off>", ["send clap verb -14", "send clap verb off"],
         "Send a track (post-fader) to a return track.")
def c_send(s: Session, a):
    song = s.need()
    if len(a) != 3:
        raise CommandError("send <track> <return> <dB or off>")
    t = song.track(a[0])
    sends = dict(t.sends)
    if a[2] == "off":
        if a[1] not in sends:
            raise CommandError(f"{a[0]} has no send to {a[1]}")
        del sends[a[1]]
    else:
        sends[a[1]] = num(a[2], "send level", lo=-120, hi=6)
    song.set_track(a[0], sends=sends)
    return [_track_line(song, song.track(a[0]))]


@command("sidechain", ["sidechain <track> [<track> ...] from <key track> [depth=6dB] [release=120ms] [attack=1ms]",
                       "sidechain <track> off"],
         ["sidechain bass sub from kick depth=6dB release=120ms", "sidechain sub off"],
         "Duck tracks or groups when the key track hits (the key's level after its effects).")
def c_sidechain(s: Session, a):
    song = s.need()
    kv, fl, pos = split_args(a, flags={"off"}, keys={"depth", "release", "attack", "from"})
    if "off" in fl:
        for t in pos:
            song.set_track(t, sidechain={})
        return [f"sidechain off on {', '.join(pos)}"]
    if "from" in pos:
        i = pos.index("from")
        if i + 1 >= len(pos):
            raise CommandError("from needs the key track")
        kv["from"] = pos[i + 1]
        pos = pos[:i] + pos[i + 2:]
    if "from" not in kv:
        raise CommandError("say which track ducks them: ... from kick")
    if not pos:
        raise CommandError("name the tracks to duck")
    sc = {"from": kv["from"]}
    if "depth" in kv:
        sc["depth_db"] = num(kv["depth"], "depth")
    if "release" in kv:
        sc["release_ms"] = num(kv["release"], "release", units=("ms", "s"))
    if "attack" in kv:
        sc["attack_ms"] = num(kv["attack"], "attack", units=("ms", "s"))
    for t in pos:
        song.set_track(t, sidechain=dict(sc))
    from .song import SIDECHAIN_DEFAULTS as D
    full = {**D, **sc}
    return [f"{', '.join(pos)} duck {full['depth_db']:g} dB when {sc['from']} hits (attack {full['attack_ms']:g} ms, "
            f"release {full['release_ms']:g} ms)"]


# ---------------------------------------------------------------- effects
def _fx_lines(song, track):
    t = song.track(track)
    if not t.fx:
        return [f"{track}: no effects"]
    return [f"{track} fx: " + " | ".join(f"{i}. {_fx_text(song, sp)}" for i, sp in enumerate(t.fx, 1))]


def _fx_text(song, spec):
    """An effect as `fx <track>` lists it: a plugin effect shows the plugin's name and format."""
    from .song import plugin_key_of
    key = plugin_key_of(spec)
    p = song.plugins.get(key) if key is not None else None
    if p is None:
        return spec
    return f'{spec} ({p.name}, {p.format})'


def _no_plugin_add(spec):
    """Plugin effects are added by the Rust command line and the editor; Python only reads them."""
    if spec.split()[:1] == ["plugin"]:
        raise CommandError("plugin effects are added with the Rust command line (daw-rs-rust) or the editor; "
                           "this command line can't add plugins")


def _fx_index(chain, which):
    if re.fullmatch(r"\d+", which):
        i = int(which)
        if not 1 <= i <= len(chain):
            raise CommandError(f"effect {i}: the chain has {len(chain)} (fx <track> lists them)")
        return i - 1
    hits = [i for i, sp in enumerate(chain) if sp.split()[0] == which]
    if len(hits) != 1:
        raise CommandError(f"effect '{which}' is {'not in the chain' if not hits else 'in the chain more than once; use its number'}")
    return hits[0]


@command("fx", ["fx <track> add <effect ...> [at=<n>]", "fx <track> set <n|effect> <values ...>",
                "fx <track> remove <n|effect>", "fx <track> clear", "fx <track>", "fx list"],
         ["fx bass_a add eq lowcut 120Hz", "fx bass add clip 9dB trim=-4dB", "fx bass_a set ott depth=50%",
          "fx bass_a set 2 filter lp 2kHz", "fx bass_a remove sat"],
         "Effects on a track, in chain order. Effects: eq, comp, clip, sat, drive, ott, filter, chorus, width, "
         "delay, reverb, gate, crush, transient, gain. fx list shows every parameter and its range. set changes "
         "the given values and keeps the rest; a set that starts with an effect name replaces the effect.")
def c_fx(s: Session, a):
    from . import fx as fxm
    if a and a[0] in ("list", "help"):
        if len(a) > 1:
            return [ln for ln in fxm.describe().split("\n") if ln.startswith(a[1] + ":")] or [f"no effect {a[1]}"]
        return fxm.describe().split("\n")
    song = s.need()
    if not a:
        raise CommandError("name a track, like: fx bass_a add eq lowcut 120Hz")
    track = a[0]
    t = song.track(track)
    if len(a) == 1:
        return _fx_lines(song, track)
    sub, rest = a[1], a[2:]
    if sub in fxm.EFFECTS or sub == "plugin":          # forgiving: fx bass_a eq lowcut 120Hz == add
        sub, rest = "add", a[1:]
    if sub == "add":
        at = None
        keep = []
        for x in rest:
            if x.lower().startswith("at="):
                at = int(num(x[3:], "at", units=()))
            else:
                keep.append(x)
        spec = " ".join(keep)
        _no_plugin_add(spec)
        fxm.parse(spec)
        song.add_fx(track, spec, at)
    elif sub == "set":
        if len(rest) < 2:
            raise CommandError("fx <track> set <n|effect> <values>")
        i = _fx_index(t.fx, rest[0])
        vals = rest[1:]
        _no_plugin_add(" ".join(vals))
        if vals[0] in fxm.EFFECTS:
            spec = " ".join(vals)
            fxm.parse(spec)
        else:
            eff = fxm.parse(t.fx[i])
            pos = [p for p in type(eff).POSITIONAL]
            for v in vals:
                if "=" in v:
                    k, val = v.split("=", 1)
                else:
                    if not pos:
                        raise CommandError(f"'{v}': name it like param=value ({', '.join(p.name for p in eff.PARAMS)})")
                    k, val = pos.pop(0), v
                p = eff.param(k)
                eff._set(k, fxm.parse_value(val, p))
            spec = eff.spec()
        ch = list(t.fx)
        ch[i] = spec
        song.set_fx(track, ch)
    elif sub == "remove":
        if not rest:
            raise CommandError("fx <track> remove <n|effect>")
        i = _fx_index(t.fx, rest[0])
        song.remove_fx(track, i + 1)
    elif sub == "clear":
        from .song import INSTRUMENT_FX
        song.automation = [x for x in song.automation if not (x.track == track and x.fx is not None and x.fx != INSTRUMENT_FX)]
        song.set_fx(track, [])
    else:
        raise CommandError(f"fx {track} {sub}: use add, set, remove or clear")
    return _fx_lines(song, track)


@command("automate", ["automate <track> <param> <bar:value> [<bar:value> ...] [fx=<n>]", "automate <track> <param> off"],
         ["automate choir volume 1:0 8.9:0 9:-10", "automate bass_a cutoff 7:250Hz 8.9:1.2kHz 9:3kHz",
          "automate bass_a cutoff off"],
         "Draw an automation lane: points are bar positions (9 = start of bar 9, 9.5 = half way) and values, "
         "straight lines between them. volume and pan are the track's; any other name is an effect parameter on "
         "the track (fx= picks the effect when two have it). Values take units (dB, Hz, kHz, %).")
def c_automate(s: Session, a):
    from . import fx as fxm
    song = s.need()
    kv, fl, pos = split_args(a, flags={"off"}, keys={"fx"})
    if len(pos) < 2:
        raise CommandError("automate <track> <param> <bar:value> ...")
    track, param, pts = pos[0], pos[1].lower(), pos[2:]
    t = song.track(track)
    fxsel, p = None, None
    if param in ("volume", "vol", "volume_db"):
        param = "volume_db"
    elif param != "pan":
        if "fx" in kv:
            j = _fx_index(t.fx, kv["fx"])
            cand = [j]
        else:
            cand = [j for j, sp in enumerate(t.fx) if any(q.name == param for q in fxm.parse(sp).PARAMS)]
            if not cand:
                raise CommandError(f"no effect on {track} has '{param}'; track params: volume, pan "
                                   f"(fx {track} lists the chain)")
            if len(cand) > 1:
                raise CommandError(f"effects {', '.join(str(j + 1) for j in cand)} on {track} both have '{param}'; add fx=<n>")
        fxsel = cand[0] + 1
        p = fxm.parse(t.fx[cand[0]]).param(param)
    if "off" in fl:
        song.remove_automation(track, param, fxsel)
        return [f"removed {track} {param} automation"]
    if not pts:
        raise CommandError("give points like 9:-10 (bar 9, value -10)")
    points = []
    for x in pts:
        m = re.fullmatch(r"(\d+(?:\.\d+)?)[:@](.+)", x)
        if not m:
            raise CommandError(f"point '{x}': write bar:value, like 9:-10 or 8.5:2kHz")
        bar = float(m.group(1))
        v = m.group(2)
        if p is None:
            val = num(v, param, units=("db",) if param == "volume_db" else ())
        else:
            val = fxm.parse_value(v, p)
        points.append([bar, float(val)])
    song.set_automation(track, param, points, fxsel)
    where = f" (effect {fxsel}: {t.fx[fxsel - 1].split()[0]})" if fxsel else ""
    shown = ", ".join(f"{b:g}:{(fxm.fmt_value(v, p) if p else f'{v:g}')}" for b, v in points)
    return [f"automated {track} {param}{where}: {shown}"]


# ---------------------------------------------------------------- clips
CLIP_KEYS = {"beat", "beats", "len", "start", "gain", "fade_in", "fade_out", "notes", "octave", "glide", "vel", "velocity",
             "release", "stretch", "fade_curve", "take", "transpose", "warp", "warp_markers"}


def _clip_kw(kv, fl):
    kw = {}
    for k, v in kv.items():
        if k in ("beats", "len"):
            kw["beats"] = num(v, "beats", units=("b",))
        elif k == "beat":
            kw["beat"] = num(v, "beat", units=())
        elif k == "start":                       # seconds into the sample: 0.5, 0.5s, 200ms
            kw["start"] = seconds(v, "start")
        elif k == "gain":
            kw["gain_db"] = num(v, "gain")
        elif k in ("fade_in", "fade_out"):
            kw[f"{k}_ms"] = num(v, k, units=("ms", "s"))
        elif k == "notes":
            kw["notes"] = v
        elif k == "octave":
            kw["octave"] = int(num(v, "octave", units=()))
        elif k == "glide":
            kw["glide_ms"] = num(v, "glide", units=("ms", "s"))
        elif k in ("vel", "velocity"):
            kw["velocity"] = int(num(v, "velocity", units=()))
        elif k == "release":
            kw["release_ms"] = num(v, "release", units=("ms", "s"))
        elif k == "stretch":                     # the Rust editor plays it; the Python renderer refuses
            kw["stretch"] = num(v, "stretch", units=("x",))
        elif k == "transpose":                   # the Rust editor plays it; the Python renderer refuses
            kw["transpose"] = num(v, "transpose", units=("st",))
        elif k == "warp":                        # <sample's bpm> or off; the Python renderer refuses
            if v == "off":
                kw["warp"] = False
            else:
                kw["warp"] = True
                kw["warp_bpm"] = num(v, "warp", units=("bpm",))
        elif k == "warp_markers":                # <sample seconds>:<beat>,...; the Python renderer refuses
            pairs = []
            for p in v.split(","):
                if not p:
                    continue
                a, sep, b = p.partition(":")
                if not sep:
                    raise CommandError(f"warp_markers '{p}': write <sample seconds>:<beat>,...")
                pairs.append([num(a, "marker seconds", units=("s",)), num(b, "marker beat", units=("b",))])
            kw["warp_markers"] = pairs
        elif k == "fade_curve":                  # the Rust editor plays it; the Python renderer refuses
            if v not in ("linear", "equal_power"):
                raise CommandError("fade_curve= takes linear or equal_power")
            kw["fade_curve"] = v
        elif k == "take":                        # <group>:<number>: a take of a loop recording; no sound changes
            g, _, n = v.rpartition(":")
            if not g or any(ch.isspace() for ch in g) or not n.isascii() or not n.isdigit() or int(n) < 1:
                raise CommandError("take= is <group>:<number>, like vox_rec1:2")
            kw["take_group"] = g
            kw["take"] = int(n)
    if "loop" in fl:
        kw["loop"] = True
    if "reverse" in fl:
        kw["reverse"] = True
    return kw


# A clip's beat and beats are each rounded to a millionth, so their sum can sit up to a millionth past
# the true end. A bar end this close past a bar line still ends in that bar.
_PLACE_EPS = 2e-6
# The shortest clip, in beats (the song file's lower limit for beats). A split drops a piece shorter
# than this: the gap it leaves is under 1/64 beat.
_MIN_PIECE_BEATS = 1.0 / 64.0


def _place(first, last, beat, beats):
    """A clip at bar `first` beat `beat` lasting `beats` -> bars [first, end bar]."""
    if beats is None:
        return [first, last]
    end = first + int(math.floor((beat - 1 + beats - _PLACE_EPS) / 4.0))
    return [first, max(end, last if last > first else first)]


@command("clip", ["clip <track> <bars|bar:beat|section> <sample> [beats=] [start=] [loop] [gain=] [fade_in=] [fade_out=] [reverse]",
                  "clip <track> <bars> <sample> notes \"<note text>\" [octave=1] [glide=60ms] [vel=127] [release=30ms]",
                  "clip remove <track> [<bars>] [<sample>]", "clip <track> [<bars>]",
                  "clip move <track> <bars> to <bar[:beat]> [track=]", "clip copy <track> <bars> to <bar[:beat]> [track=]",
                  "clip set <track> <bar[:beat]> [beats=] [gain=] [start=] [notes=] [sample=] [fade_in=] [fade_out=] "
                  "[octave=] [glide=] [vel=] [release=] [loop|noloop] [reverse|noreverse] [clip=<index>]",
                  "clip split <track> <bar:beat>"],
         ["clip kick 9-16 kick_bar loop", "clip bass_a 9:1.5 bass.1 beats=0.5",
          "clip sub 9-16 sub notes \"1 . . - | 1 . 5, .\" glide=80ms", "clip remove bass_a 9-16",
          "clip move growlhold 36 to 37", "clip copy hat 33-40 to 9", "clip move zap 34:3 to 35:1 track=zap2",
          "clip set hat 9:2.5 gain=-3", "clip set bass_a 9:1.5 sample=bass.4", "clip split pad 13:3"],
         "Place a clip. An audio clip plays a sample (or slice <sample>.<n>) from its start (start= seconds "
         "in); loop repeats it to fill the clip. Without beats= it runs to the end of the last bar. A note clip "
         "plays the sample as an instrument: note text is scale degrees of the song key, one bar per |, '.' "
         "holds, '-' rests, ',' an octave down and ' up (5, = the 5th below). For many short clips use pattern. "
         "move and copy take the clips that start in the bars (from bar:beat on, when a beat is given): that bar "
         "or bar:beat lands on the target and the clips keep their places around it; track= puts them on "
         "another track. set changes one clip: the one that starts at bar:beat (or the only one in the bar; "
         "clip=<index> from the clip list picks one when several start there). split cuts every clip on the track "
         "that plays across the point into two that play the same.")
def c_clip(s: Session, a):
    song = s.need()
    if not a:
        raise CommandError("clip <track> <bars> <sample> ...")
    if a[0] in ("move", "copy"):
        return _clip_move(s, a[1:], keep=a[0] == "copy")
    if a[0] == "set":
        return _clip_set(s, a[1:])
    if a[0] == "split":
        return _clip_split(s, a[1:])
    if a[0] == "remove":
        if len(a) < 2:
            raise CommandError("clip remove <track> [<bars>] [<sample>]")
        track = a[1]
        song.track(track)
        first, last = (parse_where(a[2], song)[:2]) if len(a) > 2 else (1, song.info.bars)
        smp = a[3] if len(a) > 3 else None
        keep, gone = [], 0
        for c in song.clips:
            if c.track == track and first <= c.bars[0] <= last and (smp is None or c.sample == smp or c.sample.split(".")[0] == smp):
                gone += 1
            else:
                keep.append(c)
        if not gone:
            raise CommandError(f"no clips on {track} start in bars {first}-{last}" + (f" with {smp}" if smp else ""))
        song.clips = keep
        song.validate()
        return [f"removed {gone} clip{'s' if gone != 1 else ''} from {track} in bars {first}-{last}"]
    track = a[0]
    t = song.track(track)
    if len(a) <= 2:
        first, last = (parse_where(a[1], song)[:2]) if len(a) == 2 else (1, song.info.bars)
        rows = [(i, c) for i, c in song.clips_on(track) if first <= c.bars[0] <= last]
        if not rows:
            return [f"no clips on {track} in bars {first}-{last}"]
        return [f"{track}: {len(rows)} clips in bars {first}-{last}"] + [f"  [{i}] {_clip_text(c)}" for i, c in rows]
    if t.kind != "track":
        raise CommandError(f"'{track}' is a {t.kind} track; clips go on plain tracks (track add <name> group={track})")
    kv, fl, pos = split_args(a[1:], flags={"loop", "reverse", "notes"})
    if "notes" in fl:
        # notes "<text>": the text is the positional after the sample
        if len(pos) < 3:
            raise CommandError('notes needs the note text in quotes: notes "1 . . - | 1 . 5, ."')
        kv["notes"] = pos.pop(2)
    if len(pos) != 2:
        raise CommandError("clip <track> <bars> <sample> ...; options are key=value" +
                           (f" (unexpected '{pos[2]}')" if len(pos) > 2 else ""))
    bad = set(kv) - CLIP_KEYS
    if bad:
        raise CommandError(f"unknown clip option '{sorted(bad)[0]}='; options: {', '.join(sorted(CLIP_KEYS))}, loop, reverse")
    first, last, beat = parse_where(pos[0], song)
    sample = pos[1]
    kw = _clip_kw(kv, fl)
    if "beat" in kw:
        beat = kw.pop("beat")
    kw["beat"] = beat
    bars = _place(first, last, beat, kw.get("beats"))
    if "notes" in kw:
        for k in ("loop", "reverse", "start", "fade_in_ms", "fade_out_ms", "stretch", "fade_curve", "transpose", "warp", "warp_markers"):
            if k in kw:
                raise CommandError(f"{k.split('_')[0]} is for audio clips, not note clips")
    idx = song.add_clip(track, bars, sample, **kw)
    c = song.clips[idx]
    line = f"clip [{idx}] on {track}: {_clip_text(c)}"
    info, smp = sample_info(s, sample)
    extra = info.split(": ", 1)[1]
    return [line, f"  {sample}: {extra}"]


def _clip_text(c: Clip) -> str:
    where = f"bar {c.bars[0]}" + (f" beat {c.beat:g}" if c.beat != 1 else "")
    ln = f"{c.beats:g} beats" if c.beats is not None else f"to the end of bar {c.bars[1]}"
    bits = [f"{where}, {ln}, {c.sample or 'plugin instrument'}"]
    if c.is_note:
        bits.append(f'notes "{c.notes}"')
        if c.glide_ms:
            bits.append(f"glide {c.glide_ms:g} ms")
        if c.octave != 1:
            bits.append(f"octave {c.octave}")
    else:
        if c.loop:
            bits.append("loop")
        if c.start:
            bits.append(f"start {c.start:g} s")
        if c.reverse:
            bits.append("reversed")
        if c.stretch != 1.0:
            bits.append(f"stretched {c.stretch:g}x")
        if c.transpose != 0.0:
            bits.append(f"transposed {c.transpose:+g} st")
        if c.warp:
            bits.append(f"warped at {c.warp_bpm:g} bpm")
        if c.fade_curve != "linear":
            bits.append(f"fades {c.fade_curve}")
        if c.pan != 0.0:
            bits.append(f"pan {round(c.pan * 100, 2):g}%")
        if c.pitch != 0.0:
            bits.append(f"pitch {c.pitch:+g} st")
        if c.filter_hz != 0.0:
            bits.append(f"low-pass {c.filter_hz:g} Hz" + (f" q{c.filter_q:g}" if c.filter_q != 0.7 else ""))
    if c.gain_db:
        bits.append(f"gain {c.gain_db:+g} dB")
    if c.take:
        bits.append(f"take {c.take} of {c.take_group}")
    if c.mute:
        bits.append("muted")
    return ", ".join(bits)


# ------------------------------------------------ clip move, copy, set, split
def _beat_pos(bar: int, beat: float) -> float:
    """Bar and beat -> beats from the song start (bar 1 beat 1 = 0)."""
    return (bar - 1) * 4.0 + (beat - 1.0)


def _clip_start(c: Clip) -> float:
    return _beat_pos(c.bars[0], c.beat)


def _clip_len(c: Clip) -> float:
    """Clip length in beats (beats=, or to the end of its last bar)."""
    return c.beats if c.beats is not None else (c.bars[1] - c.bars[0] + 1) * 4.0 - (c.beat - 1.0)


def _at(p: float) -> tuple[int, float]:
    """Beats from the song start -> (bar, beat), rounded to a millionth of a beat."""
    p = round(p, 6)
    bar = int(math.floor(p / 4.0 + 1e-9)) + 1
    return bar, round(p - (bar - 1) * 4.0 + 1.0, 6)


def _point(text: str, what: str, song) -> tuple[int, float]:
    m = re.fullmatch(r"(\d+)(?::(\d+(?:\.\d+)?))?", text.strip())
    if not m:
        raise CommandError(f"{what} '{text}': write a bar (37) or bar:beat (37:2.5)")
    bar, beat = int(m.group(1)), float(m.group(2)) if m.group(2) else 1.0
    bb = song.bar_beats(bar) if 1 <= bar < 10 ** 9 else 4.0
    if bar < 1 or not 1.0 <= beat < 1.0 + bb:
        if bar >= 1 and bb != 4.0:
            sig = [x for x in song.signatures if x["bar"] <= bar][-1]
            raise CommandError(f"{what} '{text}': beats run 1 to {round(bb + 1 - 0.01, 2):g} in bar {bar} "
                               f"({sig['num']}/{sig['den']})")
        raise CommandError(f"{what} '{text}': bars start at 1 and beats run 1 to 4.99")
    return bar, beat


def _set_place(c: Clip, p: float, length: float, keep_to_bar_end: bool):
    """Put clip c at beat position p with the given length in beats."""
    if p < -1e-9:
        raise CommandError(f"a {c.track} clip would start before bar 1")
    bar, beat = _at(p)
    if keep_to_bar_end and abs(beat - 1.0) < 1e-9 and c.beats is None and abs(length / 4.0 - round(length / 4.0)) < 1e-9:
        nb = int(round(length / 4.0))
        c.bars, c.beat = [bar, bar + nb - 1], 1.0
        return
    c.beat, c.beats = beat, round(length, 6)
    c.bars = _place(bar, bar, beat, c.beats)


def _clip_move(s: Session, a, keep: bool):
    song = s.need()
    kv, _, pos = split_args(a, keys={"track"})
    if len(pos) != 4 or pos[2] != "to":
        raise CommandError(f"clip {'copy' if keep else 'move'} <track> <bars> to <bar[:beat]> [track=]")
    track, where, target = pos[0], pos[1], pos[3]
    song.track(track)
    first, last, beat = parse_where(where, song)
    from_beat = bool(re.fullmatch(r"\d+:\d+(?:\.\d+)?(?:-\d+)?", where.strip()))
    tbar, tbeat = _point(target, "target", song)
    dest = kv.get("track", track)
    t = song.track(dest)
    if t.kind != "track":
        raise CommandError(f"'{dest}' is a {t.kind} track; clips go on plain tracks")
    origin = _beat_pos(first, beat)
    off = _beat_pos(tbar, tbeat) - origin
    sel = [i for i, c in enumerate(song.clips)
           if c.track == track and first <= c.bars[0] <= last and (not from_beat or _clip_start(c) >= origin - 1e-6)]
    if not sel:
        raise CommandError(f"no clips on {track} start in bars {first}-{last}" + (f" from beat {beat:g}" if from_beat else ""))
    if abs(off) < 1e-9 and dest == track:
        raise CommandError(f"the clips are already at {target}" + ("; a copy there would double them" if keep else ""))
    whole_bars = abs(off / 4.0 - round(off / 4.0)) < 1e-9
    moved = []
    for i in sel:
        c = copy.deepcopy(song.clips[i])
        c.track = dest
        if whole_bars and c.beats is None:
            k = int(round(off / 4.0))
            c.bars = [c.bars[0] + k, c.bars[1] + k]
            if c.bars[0] < 1:
                raise CommandError(f"a {track} clip would start before bar 1")
        else:
            _set_place(c, _clip_start(c) + off, _clip_len(c), keep_to_bar_end=False)
        moved.append(c)
    picked = set(sel)
    stay = [c for i, c in enumerate(song.clips) if keep or i not in picked]
    same = sum(1 for c in moved if c in stay)
    if keep:
        song.clips += moved
    else:
        for i, c in zip(sel, moved):
            song.clips[i] = c
    song.validate()
    n = len(moved)
    b0, b1 = min(c.bars[0] for c in moved), max(c.bars[1] for c in moved)
    span = f"bar {b0}" if b0 == b1 else f"bars {b0}-{b1}"
    head = f"{'copied' if keep else 'moved'} {n} {track} clip{'s' if n != 1 else ''}" + (f" to {dest}" if dest != track else "")
    out = [f"{head}: {'the copies play' if keep else 'now'} {span}"]
    if same:
        out.append(f"{same} of them land on an identical clip already there, so those play doubled; "
                   f"undo if that is not what you want")
    return out


def _clip_set(s: Session, a):
    song = s.need()
    keys = {"beats", "len", "gain", "start", "notes", "sample", "fade_in", "fade_out", "transpose", "octave", "glide", "vel",
            "velocity", "release", "clip"}
    kv, fl, pos = split_args(a, flags={"loop", "noloop", "reverse", "noreverse"}, keys=keys)
    if len(pos) != 2:
        raise CommandError("clip set <track> <bar[:beat]> <option>=<value> ...")
    track = pos[0]
    song.track(track)
    bar, beat = _point(pos[1], "where", song)
    has_beat = ":" in pos[1]
    on = [(i, c) for i, c in song.clips_on(track) if c.bars[0] == bar and (not has_beat or abs(c.beat - beat) < 1e-6)]
    if "clip" in kv:
        k = int(num(kv.pop("clip"), "clip", units=()))
        hit = [(i, c) for i, c in on if i == k]
        if not hit:
            raise CommandError(f"clip [{k}] is not a {track} clip that starts at {pos[1]} (clip {track} {bar} lists them)")
        on = hit
    if not on:
        here = [c for _, c in song.clips_on(track) if c.bars[0] == bar]
        extra = f"; clips there start at beats {', '.join(f'{c.beat:g}' for c in here)}" if here else ""
        raise CommandError(f"no {track} clip starts at {'bar ' + str(bar) + (' beat ' + f'{beat:g}' if has_beat else '')}{extra}")
    if len(on) > 1:
        rows = ", ".join(f"[{i}] beat {c.beat:g} {c.sample}" for i, c in on)
        raise CommandError(f"{len(on)} {track} clips start there ({rows}); give bar:beat or clip=<index>")
    idx, c = on[0]
    if not kv and not fl:
        raise CommandError("nothing to set; options: beats=, gain=, start=, notes=, sample=, fade_in=, fade_out=, "
                           "octave=, glide=, vel=, release=, loop, noloop, reverse, noreverse")
    sample = kv.pop("sample", None)
    kw = _clip_kw(kv, fl & {"loop", "reverse"})
    if "noloop" in fl:
        kw["loop"] = False
    if "noreverse" in fl:
        kw["reverse"] = False
    if sample is not None:
        song.sample(sample)
        kw["sample"] = sample
    audio_only = ("start", "loop", "reverse", "fade_in_ms", "fade_out_ms", "transpose")
    note_only = ("notes", "octave", "glide_ms", "velocity", "release_ms")
    for k in kw:
        if c.is_note and k in audio_only:
            raise CommandError(f"{k.split('_')[0]} is for audio clips; this is a note clip")
        if not c.is_note and k in note_only:
            raise CommandError(f"{k.split('_')[0]} is for note clips; this is an audio clip")
    if "beats" in kw:
        kw["bars"] = _place(c.bars[0], c.bars[0], c.beat, kw["beats"])
    song.set_clip(idx, **kw)
    lines = [f"clip [{idx}] on {track}: {_clip_text(song.clips[idx])}"]
    if sample is not None and "." in sample:
        sample_info(s, sample)                    # a slice past the end fails here, not at render
    return lines


def _note_steps(text: str) -> list[str]:
    """Note text -> one token per 1/12 beat (48 per bar): each written step plus '.' holds."""
    from framework.plan import TOKENS_PER_BAR
    if ";" in text:
        raise CommandError("this note clip has several voices (;): split it in the editor or with daw-rs")
    bars = text.split("|")
    if bars and not bars[-1].strip():
        bars = bars[:-1]
    out = []
    for b in bars:
        tk = b.split()
        if len(tk) not in TOKENS_PER_BAR:
            raise CommandError(f"note text bar '{b.strip()}' has {len(tk)} steps: split it in the editor or with daw-rs")
        k = 48 // len(tk)
        for t in tk:
            out += [t] + ["."] * (k - 1)
    return out


def _note_text(steps: list[str]) -> str:
    """48 steps per bar -> note text with the fewest steps per bar that keep every note in place."""
    from framework.plan import TOKENS_PER_BAR
    bars = []
    for i in range(0, len(steps), 48):
        bar = steps[i:i + 48]
        for k in TOKENS_PER_BAR:
            g = 48 // k
            if all(bar[j] == "." for j in range(48) if j % g):
                bars.append(" ".join(bar[::g]))
                break
    return " | ".join(bars)


def _clip_split(s: Session, a):
    song = s.need()
    if len(a) != 2:
        raise CommandError("clip split <track> <bar:beat>")
    track = a[0]
    song.track(track)
    bar, beat = _point(a[1], "split point", song)
    p = _beat_pos(bar, beat)
    hits = [i for i, c in song.clips_on(track) if _clip_start(c) < p - 1e-6 and _clip_start(c) + _clip_len(c) > p + 1e-6]
    if not hits:
        raise CommandError(f"no {track} clip plays across bar {bar} beat {beat:g}")
    new_clips = {}
    for i in hits:
        c = song.clips[i]
        d = p - _clip_start(c)
        rest = _clip_len(c) - d
        one = copy.deepcopy(c)
        _set_place(one, _clip_start(c), d, keep_to_bar_end=c.beats is None)
        two = copy.deepcopy(c)
        pieces = [one]
        if c.is_note:
            steps = _note_steps(c.notes)
            if steps[0] == ".":                     # a hold at the very start of the text holds nothing: a rest
                steps[0] = "-"
            j = d * 12.0
            if abs(j - round(j)) > 5e-5:
                raise CommandError(f"a note clip splits on its 1/12-beat grid; bar {bar} beat {beat:g} is between steps")
            j = int(round(j)) % len(steps)
            held = next((steps[k] for k in range(j - 1, -1, -1) if steps[k] != "."), "-") if steps[j] == "." else "-"
            if held != "-":
                # the point is inside a held note: a clip of that note for the rest of its hold, then the
                # pattern from the next step (holds never cross the end of the note text, so this is exact)
                h = next((k for k in range(j + 1, len(steps)) if steps[k] != "."), len(steps)) - j
                hold = min(h / 12.0, rest)
                two.notes = " | ".join([held] + ["."] * (int(math.ceil(h / 48.0)) - 1))
                _set_place(two, p, hold, keep_to_bar_end=False)
                pieces.append(two)
                if rest - hold > 1e-6:
                    three = copy.deepcopy(c)
                    k = (j + h) % len(steps)
                    three.notes = _note_text(steps[k:] + steps[:k])
                    _set_place(three, p + hold, rest - hold, keep_to_bar_end=c.beats is None)
                    pieces.append(three)
            else:
                two.notes = _note_text(steps[j:] + steps[:j])
                _set_place(two, p, rest, keep_to_bar_end=c.beats is None)
                pieces.append(two)
        else:
            one.fade_out_ms = 0.0                  # the halves join without a gap
            two.fade_in_ms = 0.0
            if not c.loop:
                two.start = round(c.start + d * song.beat_s, 9)
                _set_place(two, p, rest, keep_to_bar_end=c.beats is None)
                pieces.append(two)
            else:
                # a loop restarts at start=: play the rest of the current pass, then loop again from start=
                r = s.renderer()
                sr = r.sr
                m = r.editor.get(c.sample).x.shape[1]
                st = int(round(c.start * sr))
                span = m - st
                if span <= 0:
                    raise CommandError(f"the clip's start {c.start} s is past the end of {c.sample}")
                c0 = int(round(song.clip_span(c)[0] * sr))
                k = int(round((song.bar_time(1) + p * song.beat_s) * sr)) - c0
                phase = k % span
                if phase == 0:
                    _set_place(two, p, rest, keep_to_bar_end=c.beats is None)
                    pieces.append(two)
                else:
                    left = (span - phase) / sr / song.beat_s          # beats until the loop wraps
                    two.loop = False
                    two.start = (st + phase) / sr
                    if left >= rest - 1e-6:
                        two.fade_out_ms = c.fade_out_ms
                        _set_place(two, p, rest, keep_to_bar_end=False)
                        pieces.append(two)
                    else:
                        two.fade_out_ms = 0.0
                        _set_place(two, p, left, keep_to_bar_end=False)
                        three = copy.deepcopy(c)
                        three.fade_in_ms = 0.0
                        _set_place(three, p + left, rest - left, keep_to_bar_end=False)
                        pieces += [two, three]
        pieces = [q for q in pieces if q.beats is None or q.beats >= _MIN_PIECE_BEATS - 1e-9] or [copy.deepcopy(c)]
        new_clips[i] = pieces
    out = []
    for i, c in enumerate(song.clips):
        out += new_clips.get(i, [c])
    song.clips = out
    song.validate()
    n = len(hits)
    return [f"split {n} {track} clip{'s' if n != 1 else ''} at bar {bar} beat {beat:g}" +
            (f" ({sum(len(v) for v in new_clips.values())} clips now)" if any(len(v) > 2 for v in new_clips.values()) else "")]


@command("pattern", ["pattern <track> <bars> <sample> \"<steps>\" [loop] [gain=] [step=1/8] [add]"],
         ["pattern kick 9-16 kick \"x . . . x . . .\"", "pattern clap 9-16 clap \"- - - - x - - -\"",
          "pattern bass_a 9-16 bass \"0 1 - 2 . - 8 - | 0 1 - - 12 . - 3\" loop",
          "pattern hats 9-16 hat \"x x x x x x x x x x x x x x x x\" gain=-3"],
         "Place a repeated pattern over bars from one line. Steps: x = the sample, a number = that slice of "
         "it (bass.3), a name = another song sample, '.' holds the last hit one more step, '-' is a rest. "
         "'|' ends a bar; a bar has 1, 2, 3, 4, 6, 8, 12, 16, 24 or 48 steps (8 = eighths, 16 = sixteenths, "
         "12 = eighth triplets), or set step= (1/8, 1/16, 1/8T) and any length. The pattern repeats to fill the "
         "bars. loop repeats a held slice; without it a held slice plays once then rests. It replaces the "
         "track's clips that start in those bars unless add is given.")
def c_pattern(s: Session, a):
    from framework.plan import TOKENS_PER_BAR
    song = s.need()
    kv, fl, pos = split_args(a, flags={"loop", "add", "reverse"}, keys={"gain", "step", "start", "fade_in", "fade_out"})
    if len(pos) < 4:
        raise CommandError('pattern <track> <bars> <sample> "<steps>"')
    track, where, sample = pos[0], pos[1], pos[2]
    t = song.track(track)
    if t.kind != "track":
        raise CommandError(f"'{track}' is a {t.kind} track; clips go on plain tracks")
    first, last, _ = parse_where(where, song)
    text = " ".join(pos[3:])
    bars_txt = [b for b in text.split("|")]
    if bars_txt and not bars_txt[-1].strip():
        bars_txt = bars_txt[:-1]
    steps: list[tuple[str, float]] = []        # (token, length in beats)
    if "step" in kv:
        m = re.fullmatch(r"1/(\d+)([tT]?)", kv["step"])
        if not m:
            raise CommandError("step= is a note value like 1/8, 1/16 or 1/8T")
        st = 4.0 / int(m.group(1)) * (2 / 3 if m.group(2) else 1)
        for b in bars_txt:
            steps += [(tk, st) for tk in b.split()]
    else:
        for i, b in enumerate(bars_txt):
            tk = b.split()
            if not tk:
                raise CommandError(f"bar {i + 1} of the pattern is empty (use - for a rest)")
            if len(tk) not in TOKENS_PER_BAR:
                raise CommandError(f"bar {i + 1} of the pattern has {len(tk)} steps; a bar needs "
                                   f"{', '.join(map(str, TOKENS_PER_BAR))} (or set step=1/16 and any length)")
            steps += [(x, 4.0 / len(tk)) for x in tk]
    if not steps:
        raise CommandError("the pattern has no steps")
    total = 4.0 * (last - first + 1)
    plen = sum(L for _, L in steps)
    base = sample
    song.sample(base)
    gain = num(kv["gain"], "gain") if "gain" in kv else 0.0
    hits = []                                   # [sample, start beat, length]
    pos_b, k, cur = 0.0, 0, None
    while pos_b < total - 1e-9:
        tok, L = steps[k % len(steps)]
        L = min(L, total - pos_b)
        if tok == ".":
            if cur is not None:
                cur[2] += L
        elif tok == "-":
            cur = None
        else:
            if tok == "x":
                name = base
            elif re.fullmatch(r"\d+", tok):
                name = f"{base}.{tok}"
            else:
                name = tok
            song.sample(name)
            cur = [name, pos_b, L]
            hits.append(cur)
        pos_b += L
        k += 1
    removed = 0
    if "add" not in fl:
        keep = []
        for c in song.clips:
            if c.track == track and first <= c.bars[0] <= last:
                removed += 1
            else:
                keep.append(c)
        song.clips = keep
    extra = {}
    if "loop" in fl:
        extra["loop"] = True
    if "reverse" in fl:
        extra["reverse"] = True
    if "start" in kv:
        extra["start"] = seconds(kv["start"], "start")
    for k2 in ("fade_in", "fade_out"):
        if k2 in kv:
            extra[f"{k2}_ms"] = num(kv[k2], k2, units=("ms", "s"))
    for name, o, L in hits:
        bar = first + int(o // 4)
        beat = 1.0 + (o - 4 * (bar - first))
        end = first + int(math.floor((o + L - 1e-9) / 4))
        song.clips.append(Clip(track, [bar, end], name, beat=round(beat, 6), beats=round(L, 6), gain_db=gain, **extra))
    song.validate()
    used = sorted({h[0] for h in hits}, key=lambda n: (n.split(".")[0], int(n.split(".")[1]) if "." in n else -1))
    nb = last - first + 1
    beats_on = sum(h[2] for h in hits)
    # check the slices exist (an out-of-range slice is caught here, not at render)
    for n in used:
        if "." in n:
            sample_info(s, n)
    return [f"pattern on {track}: bars {first}-{last}, {plen / 4:g}-bar pattern, {len(hits)} clips "
            f"({len(hits) / nb:.1f} per bar, {100 * beats_on / total:.0f}% of beats sounding), uses {' '.join(used)}"
            + (f"; replaced {removed} old clips" if removed else "")]


# ---------------------------------------------------------------- render, measure, show
def out_file(s: Session, first, last, label=None) -> Path:
    song = s.need()
    if label is None:
        label = "all" if (first, last) == (1, song.info.bars) else f"b{first}-{last}"
        for sec in song.info.sections:
            if sec.bars == [first, last]:
                label = sec.name
    return s.layout.renders / f"{s.name}_{label}.wav"


def level_rows(bars, key, label, per=8):
    out = []
    for i in range(0, len(bars), per):
        chunk = bars[i:i + per]
        out.append(f"{label} {chunk[0]['bar']}-{chunk[-1]['bar']}: " + " ".join(f"{b[key]:.1f}" for b in chunk))
    return out


@command("render", "render [<bars> | <section> | all] [nomp3]", ["render 9-16", "render drop", "render all"],
         "Render bars to reports/daw/<song>/ as WAV and MP3 and print the loudness, the master figures and "
         "per-bar levels.", mutates=False)
def c_render(s: Session, a):
    song = s.need()
    kv, fl, pos = split_args(a, flags={"nomp3", "stems"})
    first, last = parse_range(pos, song)
    r = s.renderer().render((first, last), stems="stems" in fl)
    f = out_file(s, first, last)
    r.write(f, mp3="nomp3" not in fl)
    m = r.master
    lines = [f"rendered bars {first}-{last} ({r.audio.shape[1] / r.sr:.1f} s) in {r.seconds:.1f} s -> {f}"
             + ("" if "nomp3" in fl else " and .mp3"),
             f"before master: {r.premaster_lufs:.1f} LUFS, peak {r.premaster_peak:+.1f} dBFS | master: gain "
             f"{m['gain_db']:+.1f} dB, limiter {m['limiter_gr_db']:.1f} dB, bus clipper {m['clip_over_db']:.1f} dB over "
             f"on {m['clipped_samples_pct']:.1f}% of samples",
             f"final: {r.lufs:.1f} LUFS (target {m['target_lufs']:g}), true peak {r.true_peak:.1f} dBTP"]
    lines += level_rows([b for b in r.bars if b["bar"] <= last], "rms_db", "rms dB bars", 8 if last - first < 24 else 16)
    if m["clipped_samples_pct"] > 2 or r.premaster_peak > 0:
        lines.append("the mix arrives hot; measure says which tracks and what to change")
    if "stems" in fl:
        d = f.parent / f"{f.stem}_stems"
        d.mkdir(parents=True, exist_ok=True)
        import soundfile as sf
        for n, x in r.stems.items():
            sf.write(str(d / f"{n}.wav"), x.T, r.sr, subtype="PCM_24")
        lines.append(f"stems -> {d}")
    return lines


@command("measure", "measure [<bars> | <section> | all]", ["measure drop", "measure 9-16", "measure all"],
         "Render and check bars against the genre's measured numbers and the reference project's section map: "
         "layers per bar, level per section, bass slices per bar in drops, sounds out of key, clipping, and "
         "gain staging (how hot the mix arrives at the master and which tracks are loudest).", mutates=False)
def c_measure(s: Session, a):
    from . import measure as M
    song = s.need()
    first, last = parse_range(a, song)
    rep = M.measure(song, (first, last), renderer=s.renderer())
    return rep.lines()


@command("show", ["show [<bars>|<section>|all] [sound]", "show sections", "show tracks", "show samples"],
         ["show", "show 9-16 sound", "show sections"],
         "The arrangement as a grid: one row per track (indented under its group), one column per bar. "
         "A digit is the number of clips starting in the bar, = a clip still playing, . nothing. The layers "
         "row counts sounding tracks per bar. sound renders and marks bars where the track is really "
         "audible (# above -60 dBFS). show sections gives one column per section (bars with sound / bars).",
         mutates=False)
def c_show(s: Session, a):
    song = s.need()
    if a and a[0] == "tracks":
        return [_track_line(song, t) for t in song.tracks] or ["no tracks yet"]
    if a and a[0] == "samples":
        return c_sample(s, [])
    by_section = bool(a) and a[0] == "sections"
    kv, fl, pos = split_args(a[1:] if by_section else a, flags={"sound"})
    if by_section:
        first, last = 1, song.info.bars
    else:
        first, last = parse_range(pos, song)
    plain = [t for t in song.tracks if t.kind == "track"]
    active = {t.name: [0] * (last - first + 1) for t in plain}     # 0 none, 1 continues, 2+ = starts + 1
    for c in song.clips:
        if c.track not in active:
            continue
        t0, t1 = song.clip_span(c)
        b0 = c.bars[0]
        b1 = int(math.floor(t1 / song.bar_s - 1e-9)) + 1
        for b in range(max(b0, first), min(b1, last) + 1):
            row = active[c.track]
            i = b - first
            if b == b0:
                row[i] = (row[i] if row[i] >= 2 else 1) + 1
            elif row[i] == 0:
                row[i] = 1
    sound = None
    if "sound" in fl or by_section:
        sound = sounding(s, first, last)
    order = []

    def walk(parent, depth):
        for t in song.tracks:
            if (t.group or "") == parent and t.kind != "return":
                order.append((t, depth))
                if t.kind == "group":
                    walk(t.name, depth + 1)
    walk("", 0)
    order += [(t, 0) for t in song.tracks if t.kind == "return"]
    w = max([len("  " * d + t.name) for t, d in order] + [8]) + 2
    if by_section:
        secs = song.info.sections or [Section("all", [1, song.info.bars])]
        head = "".join(f"{x.name[:9]:>10}" for x in secs)
        lines = [f"{'section':<{w}}{head}", f"{'bars':<{w}}" + "".join(f"{f'{x.bars[0]}-{x.bars[1]}':>10}" for x in secs)]
        for t, d in order:
            label = ("  " * d + t.name + (" (group)" if t.kind == "group" else " (return)" if t.kind == "return" else ""))
            if t.kind != "track":
                lines.append(label)
                continue
            cells = ""
            for x in secs:
                n = sum(1 for b in range(x.bars[0], x.bars[1] + 1) if sound[t.name][b - first])
                cells += f"{f'{n}/{x.bars[1] - x.bars[0] + 1}' if n else '.':>10}"
            lines.append(f"{label + (' M' if t.mute else ''):<{w}}{cells}")
        lay = ""
        for x in secs:
            counts = sorted(sum(1 for t in plain if sound[t.name][b - first]) for b in range(x.bars[0], x.bars[1] + 1))
            lay += f"{f'{counts[0]}-{counts[-1]}':>10}"
        lines.append(f"{'layers':<{w}}{lay}")
        return lines
    ruler = ""
    for b in range(first, last + 1):
        ruler += str(b % 10) if (b - first) % 4 else "|"
    lines = [f"{'bar ' + str(first):<{w}}{ruler}   ('|' = bars {first}, {first + 4}, ...)"]
    sec_row = [" "] * (last - first + 1)
    for sec in song.info.sections:
        lo, hi = max(sec.bars[0], first), min(sec.bars[1], last)
        if lo > hi:
            continue
        label = (sec.name + " " * (hi - lo + 1))[: hi - lo + 1]
        for i, ch in enumerate(label):
            sec_row[lo - first + i] = ch
        sec_row[lo - first] = "["
        if hi - lo + 1 > 1:
            for i, ch in enumerate(sec.name[: hi - lo]):
                sec_row[lo - first + 1 + i] = ch
    if song.info.sections:
        lines.append(f"{'sections':<{w}}{''.join(sec_row)}")
    layers = [0] * (last - first + 1)
    for t, d in order:
        label = "  " * d + t.name
        if t.kind != "track":
            tag = " (group)" if t.kind == "group" else " (return)"
            lines.append(f"{label + tag}")
            continue
        row = active[t.name]
        cells = []
        for i, v in enumerate(row):
            if sound is not None:
                on = sound[t.name][i]
                cells.append("#" if on else ".")
                layers[i] += 1 if on and not t.mute else 0
            else:
                cells.append("." if v == 0 else "=" if v == 1 else (str(v - 1) if v - 1 < 10 else "+"))
                layers[i] += 1 if v and not t.mute else 0
        lines.append(f"{label + (' M' if t.mute else ''):<{w}}{''.join(cells)}")
    lines.append(f"{'layers':<{w}}" + "".join(str(n) if n < 10 else "+" for n in layers))
    lines.append(f"({'from render' if sound is not None else 'from clips; add sound to check what is audible'}; M = muted)")
    return lines


def sounding(s: Session, first, last, floor_db=-60.0):
    """{track: [bool per bar]} from rendered stems: per-bar RMS above floor_db."""
    import numpy as np
    song = s.need()
    r = s.renderer().render((first, last), stems=True, master=False, levels=False)
    n = int(round(song.bar_s * r.sr))
    out = {}
    for t in song.tracks:
        if t.kind != "track":
            continue
        x = r.stems.get(t.name)
        row = []
        for i in range(last - first + 1):
            seg = x[:, i * n:(i + 1) * n].astype(np.float64) if x is not None else np.zeros((2, 1))
            rms = 10 * np.log10(max(float((seg ** 2).mean()) if seg.size else 0.0, 1e-24))
            row.append(rms > floor_db)
        out[t.name] = row
    return out


# ---------------------------------------------------------------- undo and help
def _version_text(f: Path) -> str | None:
    if f.suffix == ".none":
        return None
    if f.suffix == ".gz":   # a step the editor wrote: the song text, gzip-packed
        import gzip
        return gzip.decompress(f.read_bytes()).decode("utf-8")
    return f.read_text(encoding="utf-8")


def _state_line(s: Session) -> str:
    if s.song is None:
        return "the song file did not exist then; removed it"
    i = s.song.info
    return f"{len(s.song.tracks)} tracks, {len(s.song.samples)} samples, {len(s.song.clips)} clips, {i.bars} bars"


@command("undo", "undo [<n>]", ["undo", "undo 3"],
         f"Step back n changes (default 1), yours or the agent's. The last {HISTORY_KEEP} versions are kept in "
         "songs/.history/<song>/; redo steps forward again until the next new change.",
         mutates=False, writes=True)
def c_undo(s: Session, a):
    n = int(num(a[0], "undo count", units=(), lo=1, hi=HISTORY_KEEP)) if a else 1
    hist = s.history()
    if not hist:
        raise CommandError("nothing to undo")
    if n > len(hist):
        raise CommandError(f"only {len(hist)} change{'s' if len(hist) != 1 else ''} can be undone")
    for f in reversed(hist[-n:]):
        text = _version_text(f)
        if text is not None:
            _parse_song(text, s.path)            # a version that does not read stops before anything changes
    for f in reversed(hist[-n:]):
        s._numbered(s.redo_dir, s._text, HISTORY_KEEP)
        s.restore(_version_text(f))
        f.unlink()
    return [f"undid {n} change{'s' if n != 1 else ''}: {_state_line(s)} ({len(hist) - n} more can be undone, "
            f"{len(s.redo_list())} can be redone)"]


@command("redo", "redo [<n>]", ["redo", "redo 2"],
         "Step forward again n undone changes (default 1). A new change after an undo ends redo.",
         mutates=False, writes=True)
def c_redo(s: Session, a):
    n = int(num(a[0], "redo count", units=(), lo=1, hi=HISTORY_KEEP)) if a else 1
    red = s.redo_list()
    if not red:
        raise CommandError("nothing to redo (redo works after undo, until the next new change)")
    if n > len(red):
        raise CommandError(f"only {len(red)} change{'s' if len(red) != 1 else ''} can be redone")
    for f in reversed(red[-n:]):
        s.snapshot(s._text)
        s.restore(_version_text(f))
        f.unlink()
    return [f"redid {n} change{'s' if n != 1 else ''}: {_state_line(s)} ({len(s.redo_list())} more can be redone)"]


# ---------------------------------------------------------------- the agent's turn: changes, notes, offers, done
@command("changes", "changes", ["changes"],
         "What others (you in the editor, or another agent) changed since your last changes: time, who, the "
         "command and what it changed. Run it at the start of each turn. Treat hand edits as direction: keep "
         "them and carry the same intent to similar places.", mutates=False, writes=True)
def c_changes(s: Session, a):
    if a:
        raise CommandError(f"unexpected '{a[0]}'")
    log = s.changes_log
    rows = log.since_mark(s.who, "changes")
    log.mark(s.who, "changes")
    if not rows:
        return ["no changes by others since your last changes"]
    today = time.strftime("%Y-%m-%d")
    w = min(40, max(len(r["command"]) for r in rows))
    ww = max(len(r["who"]) for r in rows)
    out = []
    for r in rows:
        t = r["time"][11:16] if r["time"][:10] == today else r["time"][5:16]
        texts = "; ".join(c["text"] for c in r.get("changed", []))
        out.append(f"{t} {r['who']:<{ww}}  {r['command']:<{w}}  {texts}")
    return out


def _note_where(n) -> str:
    bits = []
    if n.bars:
        bits.append(f"bar {n.bars[0]}" if n.bars[0] == n.bars[1] else f"bars {n.bars[0]}-{n.bars[1]}")
    if n.tracks:
        bits.append(", ".join(n.tracks))
    return f" ({'; '.join(bits)})" if bits else ""


@command("notes", "notes [all]", ["notes", "notes all"],
         "Read the new notes from the editor; reading marks them read (the editor fades them into its History). "
         "notes all lists every note with when it was read and its answer.", mutates=False, writes=True)
def c_notes(s: Session, a):
    nf = NotesFile(s.notes_path)
    if a and a[0] == "all":
        if not nf.notes:
            return ["no notes yet"]
        out = []
        for n in sorted(nf.notes, key=lambda x: x.id, reverse=True):
            out.append(f"[{n.id}]{_note_where(n)} {n.text}  (written {n.written}, " +
                       (f"read {n.read})" if n.read else "not read)"))
            if n.answer:
                out.append(f"    answer: {n.answer}")
        return out
    if a:
        raise CommandError(f"unexpected '{a[0]}'; notes or notes all")
    new = nf.unread()
    if not new:
        return ["no new notes"]
    t = time_now()
    for n in new:
        n.read = t
    nf.save()
    return [f"{len(new)} new note{'s' if len(new) != 1 else ''}:"] + [f"  [{n.id}]{_note_where(n)} {n.text}" for n in new]


@command("note", ['note answer <id> "<text>"', 'note add "<text>" [bars=<bars|section>] [tracks=a,b]',
                  'note edit <id> "<text>"', "note remove <id>"],
         ['note answer 3 "took the hats down 3 dB in both drops"', 'note add "more growl here" bars=33-40 tracks=bass_a'],
         "answer: the agent's answer to a note (the editor shows it under the note in History). add, edit and "
         "remove are the editor's: a note can be edited or removed until the agent reads it.",
         mutates=False, writes=True)
def c_note(s: Session, a):
    if not a or a[0] not in ("answer", "add", "edit", "remove"):
        raise CommandError("note answer <id> \"<text>\" (or add, edit, remove)")
    nf = NotesFile(s.notes_path)
    sub = a[0]
    if sub == "add":
        kv, _, pos = split_args(a[1:], keys={"bars", "tracks"})
        if len(pos) != 1:
            raise CommandError('note add "<text>": put the note in quotes')
        bars = tracks = None
        if "bars" in kv:
            bars = list(parse_range([kv["bars"]], s.need()))
        if "tracks" in kv:
            tracks = [t for t in re.split(r"[,\s]+", kv["tracks"]) if t]
            for t in tracks:
                s.need().track(t)
        n = nf.add(pos[0], bars, tracks)
        nf.save()
        return [f"note [{n.id}]{_note_where(n)}: {n.text}"]
    if len(a) < 2:
        raise CommandError(f"note {sub} <id>")
    nid = int(num(a[1], "note id", units=(), lo=1))
    n = nf.get(nid)
    if sub == "answer":
        text = " ".join(a[2:]).strip()
        if not text:
            raise CommandError('note answer <id> "<text>"')
        n.answer = text
        if not n.read:
            n.read = time_now()
        nf.save()
        return [f"answered note [{n.id}]: {text}"]
    if n.read:
        raise CommandError(f"note {nid} was read at {n.read}; write a new note to add to it")
    if sub == "edit":
        text = " ".join(a[2:]).strip()
        if not text:
            raise CommandError('note edit <id> "<text>"')
        n.text = text
        nf.save()
        return [f"note [{n.id}]{_note_where(n)}: {n.text}"]
    nf.notes.remove(n)
    nf.save()
    return [f"removed note [{nid}]"]


OFFER_BANNED = {"new", "pick", "undo", "redo"}


@command("offer", ['offer <name> "<title>" <bars|section>', "offer end", "offer remove <name>", "offer"],
         ['offer bass "Bass" drop1a', "offer end", "offer remove bass"],
         "Offer 2 to 6 versions of a sound for the editor's sound options panel. Start the block with offer, add "
         "options with option, close it with offer end: each option is checked on a copy of the song (the song "
         "itself does not change until a pick) and the offer is saved to <song>.options.toml. The bars are where "
         "the options play. offer alone lists the open offers.", mutates=False, writes=True)
def c_offer(s: Session, a):
    if not a:
        of = OptionsFile(s.options_path)
        rows = [o for o in of.offers if o.state == "open"]
        return [f"{o.name} \"{o.title}\" ({o.place}): {len(o.options)} options, open since {o.offered}" for o in rows] \
            or ["no open offers"]
    if a[0] == "end":
        return _offer_end(s)
    if a[0] == "remove":
        if len(a) != 2:
            raise CommandError("offer remove <name>")
        of = OptionsFile(s.options_path)
        o = of.remove(a[1])
        of.save()
        return [f"removed offer {o.name} ({o.place})"]
    song = s.need()
    if s.offer is not None:
        raise CommandError(f"offer {s.offer.name} is still being written; close it with offer end first")
    if len(a) != 3:
        raise CommandError('offer <name> "<title>" <bars or section>')
    name, title, where = a
    if not NAME_RE.fullmatch(name):
        raise CommandError(f"offer name '{name}': use letters, digits, '_' and '-' only")
    first, last = parse_range([where], song)
    is_section = any(x.name == where for x in song.info.sections)
    s.offer = Offer(name, title, where if is_section else "", [first, last], s.who, "", [])
    s._offer_current, s._offer_lines = set(), {}
    return [f"offer {name} \"{title}\" at {s.offer.place}: add options (option <n> \"<label>\" <command>), then offer end"]


@command("option", ['option <n> "<label>" <command ...>', 'option <n> "<label>" current'],
         ['option 1 "FM growl" sample bass resample track bsrc_fm 1-4 normalize -3 chop beats 1',
          'option 3 "Both layered" current'],
         "One command of an option in the offer being written. Repeat the line (the label may be left out) for "
         "more commands in the same option. current means the song as it is.", mutates=False)
def c_option(s: Session, a):
    o = s.offer
    if o is None:
        raise CommandError('start the offer first: offer <name> "<title>" <bars or section>')
    if len(a) < 2:
        raise CommandError('option <n> "<label>" <command>')
    n = int(num(a[0], "option number", units=(), lo=1, hi=6))
    have = next((x for x in o.options if x.n == n), None)
    rest = a[1:]
    if have is None:
        if len(rest) < 2:
            raise CommandError(f'option {n} needs a label and a command: option {n} "<label>" <command>')
        have = Option(n, rest[0], [])
        rest = rest[1:]
        o.options.append(have)
    elif rest[0] == have.label:
        rest = rest[1:]
    if not rest:
        raise CommandError(f"option {n}: no command after the label")
    if rest == ["current"]:
        if have.commands:
            raise CommandError(f"option {n} has commands; current means the song as it is, with no commands")
        s._offer_current.add(n)
        return [f"option {n} \"{have.label}\": the song as it is"]
    if n in s._offer_current:
        raise CommandError(f"option {n} is current (the song as it is); it takes no commands")
    cmd = lookup(rest[0])
    if cmd is None:
        raise CommandError(f"option {n}: unknown command '{rest[0]}' (help lists the commands)")
    if not cmd.mutates or cmd.name in OFFER_BANNED:
        raise CommandError(f"option {n}: {cmd.name} can't be part of an option; options hold commands that change the song")
    have.commands.append(join_tokens(rest))
    s._offer_lines[(n, len(have.commands))] = s.batch_line
    return [f"option {n} \"{have.label}\": {len(have.commands)} command{'s' if len(have.commands) != 1 else ''}"]


def _offer_end(s: Session):
    o = s.offer
    if o is None:
        raise CommandError("no offer is being written; start one with offer <name> \"<title>\" <bars or section>")
    s.offer = None                                  # the block ends here, saved or not
    nums = sorted(x.n for x in o.options)
    if not 2 <= len(nums) <= 6:
        raise CommandError(f"an offer has 2 to 6 options; offer {o.name} has {len(nums)}; offer {o.name} was not saved")
    if nums != list(range(1, len(nums) + 1)):
        raise CommandError(f"number the options 1 to {len(nums)} (offer {o.name} has {', '.join(map(str, nums))}); not saved")
    o.options.sort(key=lambda x: x.n)
    s.need()
    for opt in o.options:
        sc = s.scratch()
        for k, line in enumerate(opt.commands, 1):
            try:
                sc._run(tokenize(line))
            except CommandError as e:
                ln = s._offer_lines.get((opt.n, k))
                where = f", line {ln}" if ln else ""
                raise CommandError(f"option {opt.n} \"{opt.label}\"{where} ({line}): {str(e).splitlines()[0]}; "
                                   f"offer {o.name} was not saved") from None
    o.offered = time_now()
    of = OptionsFile(s.options_path)
    of.put(o)
    of.save()
    labels = ", ".join(f"{x.n} {x.label}" for x in o.options)
    return [f"offered {o.name} \"{o.title}\" at {o.place}: {len(o.options)} options ({labels}); each option checked "
            "on a copy of the song; the editor plays them for a pick"]


@command("pick", ["pick <offer> <n>", "pick <offer> none"], ["pick bass 2", "pick hats none"],
         "The editor's pick in the sound options panel: runs that option's commands on the song as one change "
         "(undo takes it back), or none when no option fits. Then commits the song's files.")
def c_pick(s: Session, a):
    if len(a) != 2:
        raise CommandError("pick <offer> <n|none>")
    of = OptionsFile(s.options_path)
    o = of.open_offer(a[0])
    if o is None:
        have = ", ".join(x.name for x in of.offers if x.state == "open") or "none"
        raise CommandError(f"no open offer '{a[0]}'; open offers: {have}")
    if a[1] == "none":
        o.state, o.picked, o.pick_time = "none", 0, time_now()
        msg, line = f'Picked none of the options for {o.name}', f"{o.name} ({o.place}): none of the options"
    else:
        n = int(num(a[1], "option", units=(), lo=1, hi=6))
        opt = o.option(n)
        s.need()
        for line in opt.commands:
            toks = tokenize(line)
            cmd = lookup(toks[0])
            try:
                cmd.fn(s, toks[1:])
            except (CommandError, SongError, ValueError, KeyError, FileNotFoundError) as e:
                raise CommandError(f"option {n} no longer works on the song ({line}): {str(e).splitlines()[0]}") from None
        o.state, o.picked, o.pick_time = "picked", n, time_now()
        msg = f'Picked option {n} "{opt.label}" for {o.name}'
        line = f"{o.name} ({o.place}): picked {n} \"{opt.label}\"" + \
            (f", ran {len(opt.commands)} command{'s' if len(opt.commands) != 1 else ''}" if opt.commands else ", the song as it is")

    def post():
        of.save()
        from .songgit import commit
        _, what = commit(s.song_files(), msg)
        return [what]
    s._post.append(post)
    return [line]


@command("picks", "picks", ["picks"],
         "Read the editor's picks from the sound options panel since your last picks: which option was picked, "
         "or none. Then lists the offers still open.", mutates=False, writes=True)
def c_picks(s: Session, a):
    of = OptionsFile(s.options_path)
    new = of.unread_picks()
    out = []
    t = time_now()
    for o in new:
        if o.state == "picked":
            out.append(f"{o.name} ({o.place}): picked {o.picked} \"{o.option(o.picked).label}\"")
        else:
            out.append(f"{o.name} ({o.place}): none")
        o.read = t
    if new:
        of.save()
    else:
        out.append("no new picks")
    still = [o for o in of.offers if o.state == "open"]
    if still:
        out.append("still open: " + ", ".join(f"{o.name} ({o.place})" for o in still))
    return out


@command("done", 'done "<summary>"', ['done "drop 1: hats down 3 dB, new fill in bar 32"'],
         "End your turn. The summary is the commit message: the song's own files (song, notes, options) are "
         "committed to the git repository that holds the song folder. Say there why you changed anything the "
         "user edited.", mutates=False, writes=True)
def c_done(s: Session, a):
    summary = " ".join(a).strip()
    if not summary:
        raise CommandError('done needs a summary in quotes: done "<what changed and why>"')
    from .songgit import commit
    s.changes_log.mark(s.who, "done")
    _, what = commit(s.song_files(), summary)
    return [f"turn done: {what}"]


@command("help", "help [<command>]", ["help", "help pattern"], "List the commands, or show one in full.", mutates=False)
def c_help(s, a):
    if a:
        name = ALIASES.get(a[0].lower(), a[0].lower())
        c = COMMANDS.get(name)
        if c is None:
            raise CommandError(f"no command '{a[0]}'")
        return [f"{c.name}: {c.about}"] + [f"  {u}" for u in c.usage] + ["examples:"] + [f"  {e}" for e in c.examples]
    lines = ["daw.py <song> <command>   or   daw.py <song> -   (commands from stdin, one per line, # comments)"]
    for c in COMMANDS.values():
        lines.append(f"  {c.usage[0]}")
    lines.append("help <command> shows options and examples; docs/guide/index.md lists the guide's topics")
    return lines


# ---------------------------------------------------------------- CLI
def main(argv) -> int:
    import sys
    try:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass
    argv = list(argv)
    who = None
    if argv and argv[0].startswith("--who"):
        if argv[0].startswith("--who="):
            who = argv.pop(0)[6:]
        elif len(argv) > 1:
            argv.pop(0)
            who = argv.pop(0)
        else:
            print("--who needs a name, like --who claude")
            return 2
    if not argv or argv[0] in ("-h", "--help", "help"):
        print("\n".join(c_help(None, argv[1:] if argv and argv[0] == "help" else [])))
        return 0
    if len(argv) == 1:
        print("give a command after the song, or - to read commands from stdin (help lists them)")
        return 2
    try:
        s = Session(song_path(argv[0]), who=who)
    except SongError as e:
        print(f"error: {e}")
        return 1
    if argv[1:] == ["-"]:
        t0 = time.time()
        raw = sys.stdin.buffer.read()
        try:
            text = raw.decode("utf-8-sig")
        except UnicodeDecodeError:
            text = raw.decode("cp1252", errors="replace")
        lines, ok = run_batch(s, text.lstrip("﻿"))
        print("\n".join(lines))
        print(f"({time.time() - t0:.1f} s)")
        return 0 if ok else 1
    try:
        print("\n".join(s.run(argv[1:])))
    except CommandError as e:
        print(f"error: {e}")
        return 1
    finally:
        w = waiting_line(s)
        if w:
            print(w)
    return 0
