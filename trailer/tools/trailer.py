"""The 60 second trailer, cut to the song (128 BPM, 32 bars, 1.875 s a bar).

    python trailer.py still <seconds> <out.jpg> [height=1080] [end card=1]
    python trailer.py sheet <out.jpg>                      one frame from every shot
    python trailer.py render <out.mp4> [height=2160] [start] [end] [end card=1]

Shots of the app come from the takes in work/capture; a take that played the song is put in
time with the music from its playhead log, so the playhead on screen is where the sound is.
"""
import json
import sys
from pathlib import Path

import cv2
import numpy as np

from compose import AppShot, Black, Cut, Frame, StockShot, render, still
from take import Take

WORK = Path(__file__).resolve().parent.parent / "work"
CAP, FOOTAGE, AUDIO = WORK / "capture", WORK / "footage" / "src", WORK / "audio" / "anthem.wav"
BAR = 60 / 128 * 4
BEAT = BAR / 4


def T(bar, beat=1.0):
    """Seconds at a bar and beat of the song (both count from 1)."""
    return (bar - 1) * BAR + (beat - 1) * BEAT


def info(name):
    return json.loads((CAP / f"{name}_sync.json").read_text())


def playing(name):
    """(a, b) of a take that played the song: take time = a + b * song time."""
    d, take = info(name), Take(CAP / name)
    pts = [(fr / d["sr"], take.at_clock(ms)) for ms, fr, on in d["log"] if on and fr > 0]
    b, a = np.polyfit([p[0] for p in pts], [p[1] for p in pts], 1)
    return float(a), float(b)


def mark(name, what):
    """Take time of a mark the take's script wrote."""
    d = info(name)
    return Take(CAP / name).at_clock(next(m["ms"] for m in d["marks"] if m["what"] == what))


def app(name, song_time, **kw):
    """A shot of a playing take, starting where the song is at `song_time`."""
    a, b = playing(name)
    return AppShot(str(CAP / name), src=a + b * song_time, speed=b, **kw)


THIN = dict(weight=300, size=0.6, tracking=0.16)
SMALL = dict(weight=400, size=0.42, tracking=0.2)
# an app card high in the frame with a line of text under it: (centre x, centre y, width)
CARD = ((0.5, 0.6, 0.76), (0.5, 0.6, 0.79))
UNDER = (0.5, 0.905)

END_CARDS = {
    1: [("NO NAME YET.", {}), ("COMING SOON.", THIN)],
    2: [("THE NAME COMES LATER.", {}), ("THE MUSIC IS READY.", THIN)],
    3: [("NAME IT YOURSELF.", {}), ("COMING SOON.", THIN)],
}


def build(end_card=1) -> Cut:
    c = Cut(60.0)
    sea = lambda dim=0.8: StockShot("11287848", src=1.0, speed=0.7, zoom=(1.02, 1.12), dim=dim)

    # bars 1-2: the piano alone, dark water
    c.shot(0, sea())
    c.fade(0, 1.3, 0.0, 1.0)
    c.text(T(1, 3), T(3) - 0.12, [("IT STARTS WITH", THIN), "ONE SENTENCE."], size=0.125, fade_in=0.5)

    # bars 3-4: the brief typed into the chat
    t0, t1 = mark("shot_type", "typing"), mark("shot_type", "typed")
    c.shot(T(3), AppShot(str(CAP / "shot_type"), src=t0 - 0.25, speed=(t1 - t0 + 0.6) / (2 * BAR), crop=TYPE_CROP, view=((0.5, 0.5, 0.84), (0.5, 0.5, 0.9)), back=sea(), back_dim=0.8, radius=0.012), mix=0.35)

    # bars 5-8: strings and drone come in; the song built, sped up
    storm = StockShot("16764714", src=2.0, speed=0.6, zoom=(1.0, 1.1), dim=0.9)
    lapse = (BUILD_END - BUILD_START) / (4 * BAR)
    c.shot(T(5), AppShot(str(CAP / "take_build"), src=BUILD_START, speed=lapse, crop=BUILD_CROP, view=((0.5, 0.565, 0.86), (0.5, 0.565, 0.9)), back=storm, back_dim=0.5, radius=0.008), mix=0.25)
    c.text(T(5, 2), T(7) - 0.1, ["IT BUILDS THE WHOLE SONG."], size=0.075, at=UNDER)
    c.text(T(7), T(9) - 0.1, ["TRACK BY TRACK."], size=0.075, at=UNDER)

    # bars 9-10: bass and tick; the sample browser
    waves = StockShot("40200251", src=1.0, speed=0.8, zoom=(1.0, 1.08), dim=0.9)
    b0 = mark("shot_browser", "typing impact")
    c.shot(T(9), AppShot(str(CAP / "shot_browser"), src=b0 - 0.5, crop=MAIN_CROP, view=PANEL, back=waves, back_dim=0.5))
    c.text(T(9, 2), T(11) - 0.1, ["IT PICKS THE SOUNDS."], size=0.075, at=UNDER)

    # bars 11-12: the theme in the piano roll, in time with the piano
    c.shot(T(11), app("shot_piano", T(3), crop=MAIN_CROP, view=PANEL, back=waves, back_dim=0.5))
    c.text(T(11, 2), T(13) - 0.1, ["IT WRITES EVERY NOTE."], size=0.075, at=UNDER)

    # bars 13-14: arp and low drum; the agent's own report of the levels
    ridge = StockShot("39306853", src=1.0, speed=0.8, zoom=(1.0, 1.08), dim=0.85)
    r0 = mark("shot_thread", "scroll")
    c.shot(T(13), AppShot(str(CAP / "shot_thread"), src=r0 + THREAD_FROM, speed=THREAD_SPEED, crop=THREAD_CROP, view=((1.1, 0.5, 0.4), (1.1, 0.5, 0.41)), back=ridge, back_dim=0.75, radius=0.02), mix=0.2)
    c.text(T(13, 2), T(15) - 0.1, [("THEN IT CHECKS", THIN), "ITS OWN WORK."], size=0.1, at=(0.7, 0.5), align="left")

    # bars 15-16: a flight down a mountain
    c.shot(T(15), StockShot("35837645", src=1.3, speed=1.0, zoom=(1.03, 1.0)))
    c.text(T(15, 2), T(17) - 0.12, ["WORK WITH IT.", "OR LET IT RUN."], size=0.125)

    # bars 17-20: drums and horns; a real DAW
    c.flash(T(17), 0.7)
    c.shot(T(17), StockShot("20363746", src=9.6, speed=0.9, zoom=(1.0, 1.08)))
    c.text(T(17, 1.5), T(18) - 0.08, [("THIS IS", THIN), "A REAL DAW."], size=0.14)
    c.flash(T(18), 0.35, 0.1)
    c.shot(T(18), app("play_song", T(18), view=SONG_PULL))
    c.flash(T(19), 0.35, 0.1)
    c.shot(T(19), app("shot_mixer", T(21), view=MIXER_VIEW))
    c.flash(T(20), 0.35, 0.1)
    c.shot(T(20), StockShot("2977311", src=2.0, speed=1.2, zoom=(1.0, 1.1)))
    c.text(T(20, 1.25), T(21) - 0.08, ["YOUR PLUGINS. YOUR SAMPLES.", ("VST3   CLAP   WAV   MIDI", SMALL)], size=0.1)

    # bars 21-24: the build; the engine
    c.flash(T(21), 0.5, 0.12)
    c.shot(T(21), StockShot("31308456", src=1.0, speed=1.5, zoom=(1.0, 1.1)))
    c.text(T(21, 1.25), T(22) - 0.08, [("UNDERNEATH", THIN), "A RUST AUDIO ENGINE."], size=0.115)
    c.shot(T(22), StockShot("36012150", src=0.16, speed=1.0, zoom=(1.0, 1.08)))
    c.text(T(22, 1.25), T(23) - 0.08, ["REAL TIME.", "SAMPLE ACCURATE."], size=0.115)
    c.shot(T(23), app("shot_mixer", T(23), view=MIXER_TIGHT))
    c.shot(T(23, 3), StockShot("5116864", src=8.93, speed=1.0, zoom=(1.05, 1.12)))
    c.dip(T(23), T(23, 3), 0.4, 0.1)
    c.text(T(23, 1.25), T(24) - 0.06, [("THE EXPORT MATCHES PLAYBACK", THIN), "BIT FOR BIT."], size=0.115)
    # bar 24: a cut every half beat, then black for the silent beat
    quick = [
        app("play_song", T(24), view=((0.3, 0.3, 1.6), (0.32, 0.3, 1.7))),
        StockShot("16449783", src=36.2, speed=1.0, zoom=(1.1, 1.15)),
        app("shot_mixer", T(24, 2), view=MIXER_TIGHT),
        StockShot("5116864", src=21.3, speed=1.0, zoom=(1.1, 1.15)),
        app("play_song", T(24, 3), view=((0.55, 0.7, 1.6), (0.57, 0.7, 1.7))),
        StockShot("35837647", src=3.0, speed=1.5, zoom=(1.1, 1.2)),
    ]
    for k, shot in enumerate(quick):
        c.shot(T(24) + k * BEAT / 2, shot)
    c.shot(T(24, 4), Black())

    # bars 25-30: the drop
    c.flash(T(25), 1.0, 0.2)
    c.shot(T(25), StockShot("16449783", src=3.0, speed=0.5, zoom=(1.0, 1.1)))
    c.flash(T(26), 0.5, 0.12)
    c.shot(T(26), app("play_song", T(26), view=SONG_DROP))
    c.flash(T(27), 0.6, 0.14)
    c.shot(T(27), StockShot("35837647", src=1.0, speed=1.3, zoom=(1.0, 1.1)))
    c.text(T(27, 1.25), T(29) - 0.08, ["THIS SONG", "WAS MADE IN IT."], size=0.14)
    c.flash(T(29), 1.0, 0.2)
    c.shot(T(29), StockShot("26256528", src=0.9, speed=0.6, zoom=(1.0, 1.1)))
    c.text(T(29, 1.25), T(30) - 0.08, ["BY THE AI."], size=0.17)
    c.flash(T(30), 0.5, 0.12)
    c.shot(T(30), StockShot("36012150", src=2.62, speed=1.0, zoom=(1.0, 1.1)))
    c.text(T(30, 1.25), T(31) - 0.05, ["IN 23 MINUTES."], size=0.17)

    # bars 31-32: the last hit rings out; no name yet
    c.flash(T(31), 1.0, 0.25)
    c.shot(T(31), sea(0.35))
    c.text(T(31, 2), 59.6, [(s, o) for s, o in END_CARDS[end_card]], size=0.12, fade_in=0.4, fade_out=0.6, drift=0.05)
    c.fade(59.0, 60.0, 1.0, 0.0)
    return c


# the whole-song take, framed on the arrangement (under the toolbar)
SONG_PULL = ((0.36, 0.56, 1.45), (0.4, 0.56, 1.14))
SONG_DROP = ((0.58, 0.56, 1.14), (0.6, 0.56, 1.3))
# what each close-up looks at: (centre x, centre y, width in frame widths) at its start and end
# the chat box alone, and the main panel alone, of a 1280x720 close-up take
TYPE_CROP = (0.5875, 0.878, 0.997, 0.961)
MAIN_CROP = (0.0, 0.103, 0.778, 0.785)
PANEL = ((0.5, 0.57, 0.84), (0.5, 0.57, 0.87))
MIXER_VIEW = ((0.35, 0.45, 1.25), (0.4, 0.45, 1.4))
MIXER_TIGHT = ((0.3, 0.6, 2.0), (0.33, 0.6, 2.1))
# the time-lapse of the build: the timeline only, from the first clip to the last track
BUILD_START, BUILD_END = 232.0, 540.0
BUILD_CROP = (0.0, 0.068, 0.7535, 0.716)
# the thread: the panel alone, and the part of the scroll where the table of levels is up
THREAD_CROP = (0.597, 0.135, 0.995, 0.885)
THREAD_FROM, THREAD_SPEED = 21.0, 0.6


def sheet(out, height=540):
    """One frame from the middle of every shot, with its time, to check the cut by eye."""
    cut = build()
    f = Frame(height * 16 // 9, height, FOOTAGE)
    starts = sorted(s[0] for s in cut.shots) + [cut.length]
    cells = []
    for a, b in zip(starts, starts[1:]):
        t = a + (b - a) * 0.6
        img = cut.frame(f, t)
        cv2.putText(img, f"{t:5.2f} s  bar {t / BAR + 1:4.1f}", (12, 28), cv2.FONT_HERSHEY_SIMPLEX, 0.7, (0, 255, 255), 2)
        cells.append(img)
    cols = 4
    while len(cells) % cols:
        cells.append(np.zeros_like(cells[0]))
    rows = [np.hstack(cells[k : k + cols]) for k in range(0, len(cells), cols)]
    cv2.imwrite(str(out), np.vstack(rows), [cv2.IMWRITE_JPEG_QUALITY, 88])
    print(out)


if __name__ == "__main__":
    cmd, *a = sys.argv[1:]
    if cmd == "still":
        still(build(int(a[3]) if len(a) > 3 else 1), float(a[0]), a[1], FOOTAGE, int(a[2]) if len(a) > 2 else 1080)
    elif cmd == "sheet":
        sheet(a[0])
    elif cmd == "render":
        height = int(a[1]) if len(a) > 1 else 2160
        start = float(a[2]) if len(a) > 2 else 0.0
        end = float(a[3]) if len(a) > 3 else None
        card = int(a[4]) if len(a) > 4 else 1
        render(build(card), a[0], FOOTAGE, height, start, end, audio=AUDIO, crf=15 if height >= 2160 else 20, preset="slow" if height >= 2160 else "veryfast")
    else:
        sys.exit(__doc__)
