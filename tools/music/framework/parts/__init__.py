"""Part writers. Each module has write(plan, genre, rolls, song) -> [compose.Track]. A track's
instrument field is a placeholder (the track name); make.py swaps in the sound built for it."""
from framework.parts import drums, fx, growl, lead, pad, sub

WRITERS = {"drums": drums.write, "sub": sub.write, "growl": growl.write, "lead": lead.write, "pad": pad.write,
           "fx": fx.write}
