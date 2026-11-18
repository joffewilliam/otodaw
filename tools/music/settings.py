"""Settings of the music creator app: where its tools, samples, plugins, songs and reports live.

    python tools/music/settings.py           show the settings and the file they come from
    python tools/music/settings.py init      write the settings file with the values in use now

The settings file is TOML. It is read from MUSIC_SETTINGS when that is set, else from
%APPDATA%/music-editor/settings.toml (~/.config/music-editor/settings.toml off Windows). The
editor's settings screen writes the same file (docs/editor.md, part 12).

    tools          = "D:/Music tools"       # plugins, sample libraries, caches (setup.py installs here)
    sample_folders = ["E:/My samples"]      # more sample folders for the library, beside <tools>/libs
    plugin_folders = ["C:/Program Files/Common Files/VST3"]   # VST3 folders; Surge XT and sfizz are found here
    projects       = "D:/Music editor"      # the projects folder: one folder per project (docs/app_shell.md, part 2)
    song_folders   = ["D:/Songs"]           # song folders; a song name is looked up in each, new songs go in the first
    reports        = "D:/Songs/reports"     # renders, logs and measure reports
    mcp_port       = 7391                   # the editor's MCP server port on 127.0.0.1 (only the editor reads it)

Every key is optional. Missing keys fall back to: tools = PAPERWING_MUSIC_TOOLS or
%LOCALAPPDATA%/music-editor/tools; sample_folders and plugin_folders empty (plus the plugins
inside <tools>); projects = Documents/Music editor; song_folders = tools/music/songs beside this
file; reports = reports/daw in the code folder; mcp_port = 7391. Relative paths are relative to the
settings file.
"""
from __future__ import annotations

import os
import sys
import tomllib
from dataclasses import dataclass, field
from pathlib import Path

HERE = Path(__file__).resolve().parent              # <code>/tools/music
CODE = HERE.parent.parent                           # the code folder (the repository)
# storage is a table only the editor reads: cache_gb and undo_steps (docs/app_shell.md, "Working files").
# audio, agent and versions are tables the editor's settings window writes (docs/app_shell.md, part 8); only the editor reads them
KEYS = ("tools", "projects", "sample_folders", "instrument_folders", "plugin_folders", "blocked_plugins", "song_folders", "reports", "mcp_port", "playback", "audio", "agent", "versions", "storage", "update_url", "preset_favourites", "shortcuts", "theme", "windows")
MCP_PORT = 7391


class SettingsError(ValueError):
    pass


def settings_file() -> Path:
    env = os.environ.get("MUSIC_SETTINGS")
    if env:
        return Path(env)
    base = os.environ.get("APPDATA") if os.name == "nt" else None
    base = Path(base) if base else Path.home() / ".config"
    return base / "music-editor" / "settings.toml"


def _default_tools() -> Path:
    env = os.environ.get("PAPERWING_MUSIC_TOOLS")
    if env:
        return Path(env)
    base = os.environ.get("LOCALAPPDATA") if os.name == "nt" else None
    base = Path(base) if base else Path.home() / ".local" / "share"
    return base / "music-editor" / "tools"


def documents_folder() -> Path:
    """The Windows Documents folder (it may be moved, for example into OneDrive), else ~/Documents."""
    if os.name == "nt":
        try:
            import ctypes
            import uuid
            from ctypes import wintypes

            class GUID(ctypes.Structure):
                _fields_ = [("d1", wintypes.DWORD), ("d2", wintypes.WORD), ("d3", wintypes.WORD), ("d4", ctypes.c_ubyte * 8)]
            u = uuid.UUID("FDD39AD0-238F-46AF-ADB4-6C85480369C7")           # FOLDERID_Documents
            g = GUID(u.time_low, u.time_mid, u.time_hi_version, (ctypes.c_ubyte * 8)(*u.bytes[8:]))
            out = ctypes.c_wchar_p()
            if ctypes.windll.shell32.SHGetKnownFolderPath(ctypes.byref(g), 0, None, ctypes.byref(out)) == 0:
                try:
                    return Path(out.value)
                finally:
                    ctypes.windll.ole32.CoTaskMemFree(out)
        except (OSError, AttributeError):
            pass
    return Path.home() / "Documents"


def default_projects() -> Path:
    return documents_folder() / "Music editor"


def cache_folder() -> Path:
    """%LOCALAPPDATA%/music-editor/cache: the player's output files, one folder per project."""
    base = os.environ.get("LOCALAPPDATA") if os.name == "nt" else None
    base = Path(base) if base else Path.home() / ".cache"
    return base / "music-editor" / "cache"


@dataclass
class Settings:
    tools: Path
    projects: Path = None
    sample_folders: list = field(default_factory=list)
    plugin_folders: list = field(default_factory=list)
    song_folders: list = field(default_factory=list)
    reports: Path = None
    mcp_port: int = MCP_PORT
    file: Path | None = None             # where they were read from (None: defaults only)

    def dumps(self) -> str:
        def q(p):
            return '"' + Path(p).as_posix().replace("\\", "\\\\").replace('"', '\\"') + '"'
        lines = ["# Music creator app settings (tools/music/settings.py)",
                 f"tools = {q(self.tools)}",
                 f"projects = {q(self.projects or default_projects())}",
                 f"sample_folders = [{', '.join(q(p) for p in self.sample_folders)}]",
                 f"plugin_folders = [{', '.join(q(p) for p in self.plugin_folders)}]"]
        # song folders and reports are written only when they differ from the code-relative defaults
        if [Path(p) for p in self.song_folders] != [HERE / "songs"]:
            lines.append(f"song_folders = [{', '.join(q(p) for p in self.song_folders)}]")
        else:
            lines.append(f"# song_folders = [{q(HERE / 'songs')}]")
        if self.reports and Path(self.reports) != CODE / "reports" / "daw":
            lines.append(f"reports = {q(self.reports)}")
        else:
            lines.append(f"# reports = {q(CODE / 'reports' / 'daw')}")
        lines.append(f"mcp_port = {self.mcp_port}" if self.mcp_port != MCP_PORT else f"# mcp_port = {MCP_PORT}")
        return "\n".join(lines) + "\n"


def load(path: Path | None = None) -> Settings:
    """Read the settings file (or the defaults when it does not exist)."""
    path = Path(path) if path else settings_file()
    d = {}
    if path.exists():
        try:
            d = tomllib.loads(path.read_text(encoding="utf-8"))
        except tomllib.TOMLDecodeError as e:
            raise SettingsError(f"{path}: not valid TOML: {e}") from None
        bad = sorted(set(d) - set(KEYS))
        if bad:
            raise SettingsError(f"{path}: unknown setting{'s' if len(bad) > 1 else ''} {', '.join(bad)}; "
                                f"settings: {', '.join(KEYS)}")
    base = path.parent

    def one(k):
        v = d[k]
        if not isinstance(v, str) or not v.strip():
            raise SettingsError(f"{path}: {k} must be a folder path in quotes")
        p = Path(os.path.expandvars(v)).expanduser()
        return p if p.is_absolute() else (base / p).resolve()

    def many(k):
        v = d.get(k, [])
        if isinstance(v, str):
            v = [v]
        if not isinstance(v, list) or not all(isinstance(x, str) and x.strip() for x in v):
            raise SettingsError(f"{path}: {k} must be a list of folder paths in quotes")
        out = []
        for x in v:
            p = Path(os.path.expandvars(x)).expanduser()
            out.append(p if p.is_absolute() else (base / p).resolve())
        return out

    port = d.get("mcp_port", MCP_PORT)
    if isinstance(port, bool) or not isinstance(port, int) or not 1 <= port <= 65535:
        raise SettingsError(f"{path}: mcp_port must be a port number from 1 to 65535")

    return Settings(tools=one("tools") if "tools" in d else _default_tools(),
                    projects=one("projects") if "projects" in d else default_projects(),
                    mcp_port=port,
                    sample_folders=many("sample_folders"),
                    plugin_folders=many("plugin_folders"),
                    song_folders=many("song_folders") or [HERE / "songs"],
                    reports=one("reports") if "reports" in d else CODE / "reports" / "daw",
                    file=path if path.exists() else None)


def find_bundle(name: str, folders) -> Path | None:
    """The first VST3 bundle `name` (like 'Surge XT.vst3') in the folders or one level below them."""
    for f in folders:
        f = Path(f)
        for c in (f / name, *(sub / name for sub in sorted(f.glob("*")) if sub.is_dir())):
            if c.exists():
                return c
    return None


CURRENT = load()


def main(argv) -> int:
    s = CURRENT
    if argv[:1] == ["init"]:
        f = settings_file()
        if f.exists() and "force" not in argv:
            print(f"{f} already exists (add force to write it again)")
            return 1
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(s.dumps(), encoding="utf-8", newline="\n")
        print(f"wrote {f}")
        return 0
    print(f"settings file: {s.file or f'{settings_file()} (not there: defaults)'}")
    print(s.dumps(), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
