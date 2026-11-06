"""The music creator app's command line (docs/daw_commands.md).

    python tools/music/daw/daw.py <song> <command ...>     run one command
    python tools/music/daw/daw.py <song> -                 run commands from stdin, one per line
    python tools/music/daw/daw.py help [<command>]

<song> is a song file path or a name (riddim_01 = tools/music/songs/riddim_01.song.toml).
"""
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:] = [p for p in sys.path if Path(p or ".").resolve() != HERE]   # daw/ itself is a package, not a path
sys.path.insert(0, str(HERE.parent))

from daw.commands import main  # noqa: E402

if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
