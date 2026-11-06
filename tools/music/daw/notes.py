"""The two files beside a song that the editor and the agent share (docs/editor.md, parts 5 and 6).

<song>.notes.toml: your notes for the agent.

    [[notes]]
    id = 3
    text = "hats too loud in the drop"
    bars = [33, 40]                  # optional: the bars you selected
    tracks = ["hat"]                 # optional: the tracks (or the tracks of the clips) you selected
    written = "2026-11-05 22:04:11"
    read = ""                        # when the agent read it with `notes`; empty until then
    answer = "took the hats down 3 dB in both drops"     # optional: note answer <id> "<text>"

<song>.options.toml: the agent's sound offers and your picks.

    [[offers]]
    name = "bass"
    title = "Bass"
    where = "drop1a"                 # what the offer was given: a section name or bars
    bars = [25, 32]                  # where the options play
    by = "claude"                    # who offered
    offered = "2026-11-05 22:10:02"
    state = "open"                   # open, picked or none
    picked = 2                       # the picked option (state picked only)
    pick_time = ""                   # when you picked (or chose none); empty while open
    read = ""                        # when the agent read the pick with `picks`

    [[offers.options]]
    n = 1
    label = "FM growl"
    commands = ["sample bass resample track bsrc_fm 1-4 normalize -3 chop beats 1"]
                                     # [] = the song as it is (`current`)

Both files are written whole, in a fixed key order, through a temp file. Times are local
"YYYY-MM-DD HH:MM:SS", the same as commands.log.
"""
from __future__ import annotations

import time
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

from .song import NAME_RE, SongError, _val

STATES = ("open", "picked", "none")


def now() -> str:
    return time.strftime("%Y-%m-%d %H:%M:%S")


def _write(path: Path, text: str):
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(text, encoding="utf-8", newline="\n")
    tmp.replace(path)


def _load(path: Path) -> dict:
    if not path.exists():
        return {}
    try:
        return tomllib.loads(path.read_text(encoding="utf-8"))
    except tomllib.TOMLDecodeError as e:
        raise SongError(f"{path.name}: not valid TOML: {e}") from None


def _check(d: dict, keys, where):
    if not isinstance(d, dict):
        raise SongError(f"{where}: must be a table")
    bad = sorted(set(d) - set(keys))
    if bad:
        raise SongError(f"{where}: unknown key {', '.join(bad)}; allowed: {', '.join(keys)}")


# ---------------------------------------------------------------- notes
@dataclass
class Note:
    id: int
    text: str
    written: str
    read: str = ""
    bars: list | None = None
    tracks: list | None = None
    answer: str = ""


NOTE_KEYS = ("id", "text", "bars", "tracks", "written", "read", "answer")


class NotesFile:
    def __init__(self, path: Path):
        self.path = Path(path)
        d = _load(self.path)
        _check(d, ("notes",), self.path.name)
        self.notes: list[Note] = []
        for i, n in enumerate(d.get("notes", [])):
            w = f"{self.path.name} notes[{i}]"
            _check(n, NOTE_KEYS, w)
            if not isinstance(n.get("id"), int) or not isinstance(n.get("text"), str):
                raise SongError(f"{w}: needs id (a number) and text")
            self.notes.append(Note(n["id"], n["text"], str(n.get("written", "")), str(n.get("read", "")),
                                   n.get("bars"), n.get("tracks"), str(n.get("answer", ""))))

    def get(self, nid: int) -> Note:
        for n in self.notes:
            if n.id == nid:
                return n
        raise SongError(f"no note {nid}; notes: {', '.join(str(n.id) for n in self.notes) or 'none'}")

    def unread(self) -> list[Note]:
        return [n for n in self.notes if not n.read]

    def add(self, text: str, bars=None, tracks=None) -> Note:
        if not text.strip():
            raise SongError("the note is empty")
        n = Note(max((x.id for x in self.notes), default=0) + 1, text, now(), bars=bars, tracks=tracks)
        self.notes.append(n)
        return n

    def dumps(self) -> str:
        out = ["# Notes for the agent (docs/editor.md, part 5). The editor writes them; the agent marks them read."]
        for n in self.notes:
            out += ["", "[[notes]]", f"id = {n.id}", f"text = {_val(n.text)}"]
            if n.bars:
                out.append(f"bars = {_val(list(n.bars))}")
            if n.tracks:
                out.append(f"tracks = {_val(list(n.tracks))}")
            out += [f"written = {_val(n.written)}", f"read = {_val(n.read)}"]
            if n.answer:
                out.append(f"answer = {_val(n.answer)}")
        return "\n".join(out) + "\n"

    def save(self):
        _write(self.path, self.dumps())


# ---------------------------------------------------------------- options
@dataclass
class Option:
    n: int
    label: str
    commands: list = field(default_factory=list)


@dataclass
class Offer:
    name: str
    title: str
    where: str
    bars: list
    by: str
    offered: str
    options: list = field(default_factory=list)
    state: str = "open"
    picked: int = 0
    pick_time: str = ""
    read: str = ""

    def option(self, n: int) -> Option:
        for o in self.options:
            if o.n == n:
                return o
        raise SongError(f"offer {self.name} has options {', '.join(str(o.n) for o in self.options)}, not {n}")

    @property
    def place(self) -> str:
        return self.where if self.where else f"bars {self.bars[0]}-{self.bars[1]}"


OFFER_KEYS = ("name", "title", "where", "bars", "by", "offered", "state", "picked", "pick_time", "read", "options")


class OptionsFile:
    def __init__(self, path: Path):
        self.path = Path(path)
        d = _load(self.path)
        _check(d, ("offers",), self.path.name)
        self.offers: list[Offer] = []
        for i, o in enumerate(d.get("offers", [])):
            w = f"{self.path.name} offers[{i}]"
            _check(o, OFFER_KEYS, w)
            for k in ("name", "bars", "state"):
                if k not in o:
                    raise SongError(f"{w}: missing {k}")
            if o["state"] not in STATES:
                raise SongError(f"{w}: state '{o['state']}': use {', '.join(STATES)}")
            opts = []
            for j, p in enumerate(o.get("options", [])):
                _check(p, ("n", "label", "commands"), f"{w} options[{j}]")
                opts.append(Option(int(p["n"]), str(p.get("label", "")), [str(c) for c in p.get("commands", [])]))
            self.offers.append(Offer(o["name"], str(o.get("title", o["name"])), str(o.get("where", "")), list(o["bars"]),
                                     str(o.get("by", "")), str(o.get("offered", "")), opts, o["state"],
                                     int(o.get("picked", 0)), str(o.get("pick_time", "")), str(o.get("read", ""))))

    def open_offer(self, name: str) -> Offer | None:
        for o in self.offers:
            if o.name == name and o.state == "open":
                return o
        return None

    def put(self, offer: Offer):
        """Add an offer; an open offer of the same name is replaced."""
        if not NAME_RE.fullmatch(offer.name):
            raise SongError(f"offer name '{offer.name}': use letters, digits, '_' and '-' only")
        self.offers = [o for o in self.offers if not (o.name == offer.name and o.state == "open")]
        self.offers.append(offer)

    def remove(self, name: str) -> Offer:
        o = self.open_offer(name)
        if o is None:
            have = ", ".join(x.name for x in self.offers if x.state == "open") or "none"
            raise SongError(f"no open offer '{name}'; open offers: {have}")
        self.offers.remove(o)
        return o

    def unread_picks(self) -> list[Offer]:
        return [o for o in self.offers if o.state != "open" and not o.read]

    def dumps(self) -> str:
        out = ["# Sound offers from the agent and your picks (docs/editor.md, part 6)."]
        for o in self.offers:
            out += ["", "[[offers]]", f"name = {_val(o.name)}", f"title = {_val(o.title)}", f"where = {_val(o.where)}",
                    f"bars = {_val(list(o.bars))}", f"by = {_val(o.by)}", f"offered = {_val(o.offered)}",
                    f"state = {_val(o.state)}"]
            if o.state == "picked":
                out.append(f"picked = {o.picked}")
            out += [f"pick_time = {_val(o.pick_time)}", f"read = {_val(o.read)}"]
            for p in o.options:
                out += ["", "[[offers.options]]", f"n = {p.n}", f"label = {_val(p.label)}"]
                if p.commands:
                    out.append("commands = [\n" + "".join(f"  {_val(c)},\n" for c in p.commands) + "]")
                else:
                    out.append("commands = []")
        return "\n".join(out) + "\n"

    def save(self):
        _write(self.path, self.dumps())
