"""Music creator app (docs/daw.md): sample library, song file, sample edits, effects and the renderer.

Modules: library (index and find samples), song (load, check, save the song file), edit (sample
edits and the note-clip instrument), fx (the fixed effect list), render (song or bar range to audio).
Each module is usable on its own.
"""
import sys
from pathlib import Path

MUSIC = Path(__file__).resolve().parents[1]          # <repo>/tools/music
for p in (MUSIC, MUSIC / "framework"):
    if str(p) not in sys.path:
        sys.path.append(str(p))
