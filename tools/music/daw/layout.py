"""Where a song's files go (docs/app_shell.md, part 2).

    lay = layout.of(song_path)
    lay.history, lay.logs, lay.renders, lay.outputs

A project is a folder that holds a song of the same name: `riddim_01/riddim_01.song.toml`. Its
undo steps go in `riddim_01/.history/`, `commands.log` and `changes.jsonl` beside the song, renders
in `riddim_01/renders/`, imported audio in `riddim_01/samples/`, and the player's output files in
%LOCALAPPDATA%/music-editor/cache/riddim_01-<8 hex digits>/ (they can be rebuilt, so the project
stays small; the digits are a hash of the project folder's path, see cache_name).

Any other song file is a flat song, as in tools/music/songs: undo steps in `.history/<song>/` beside
it, logs and renders in <reports>/<song>/ (settings), player output in <reports>/<song>/outputs/.

editor/core/src/project.rs follows the same rules.
"""
from __future__ import annotations

import os
from dataclasses import dataclass
from pathlib import Path

import paths as _paths  # noqa: E402  (tools/music is on sys.path through daw/__init__)
import settings as _settings


def song_name_of(path: Path) -> str:
    n = Path(path).name
    for suf in (".song.toml", ".toml"):
        if n.endswith(suf):
            return n[: -len(suf)]
    return Path(path).stem


def is_project(path) -> bool:
    """A song file in a folder of its own name."""
    p = Path(path)
    return p.name.endswith(".song.toml") and p.parent.name == song_name_of(p)


def cache_name(name: str, folder) -> str:
    """The project's folder name in the cache folder: `<name>-<8 hex digits>`, the digits a hash of
    the project folder's full path, so two projects of the same name in different folders, and the
    cache's own folders (`peaks`), never share a folder. Same rules as cache_name in
    editor/core/src/project.rs: absolute path, no `\\\\?\\` prefix, `/` as `\\`, no trailing `\\`,
    ASCII letters lowercased, 32-bit FNV-1a over the UTF-8 bytes."""
    s = os.path.abspath(str(folder))
    s = s.removeprefix("\\\\?\\").replace("/", "\\").rstrip("\\")
    h = 0x811C9DC5
    for b in s.encode("utf-8").lower():
        h ^= b
        h = (h * 0x01000193) & 0xFFFFFFFF
    return f"{name}-{h:08x}"


@dataclass
class Layout:
    song: Path
    name: str
    folder: Path          # the folder that holds the song file
    project: bool
    history: Path         # undo snapshots
    logs: Path            # commands.log and changes.jsonl
    renders: Path         # render, measure and audition output
    outputs: Path         # the player's output files
    samples: Path | None  # imported audio (projects only)


def of(path, reports: Path | None = None, cache: Path | None = None) -> Layout:
    p = Path(path)
    name = song_name_of(p)
    folder = p.parent
    if is_project(p):
        cache = Path(cache) if cache else _settings.cache_folder()
        return Layout(p, name, folder, True, folder / ".history", folder, folder / "renders",
                      cache / cache_name(name, folder), folder / "samples")
    rep = (Path(reports) if reports else _paths.SETTINGS.reports) / name
    return Layout(p, name, folder, False, folder / ".history" / name, rep, rep, rep / "outputs", None)
