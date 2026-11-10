"""Make a copy of a rendered cut whose song is quieter from the drop (bar 25) to the end.

Usage: python -I ending.py <cut.mp4> <out.mp4> <dB, for example -2> [song seconds at the cut's start = 0]

The picture is copied untouched. The sound comes from the song's render again, so it is encoded
once. The gain moves inside the silent beat before the drop (bar 24, beat 4), where nothing plays,
so no level change is heard as a step. The song project is not touched.
"""
import os
import re
import subprocess
import sys

import imageio_ffmpeg

HERE = os.path.dirname(os.path.abspath(__file__))
SONG = os.path.join(HERE, "..", "work", "audio", "anthem.wav")
BEAT = 60 / 128
QUIET_FROM, DROP = 23 * 4 * BEAT + 3 * BEAT, 24 * 4 * BEAT  # bar 24 beat 4, bar 25


def main():
    cut, out, db = sys.argv[1], sys.argv[2], float(sys.argv[3])
    start = float(sys.argv[4]) if len(sys.argv) > 4 else 0.0
    ff = imageio_ffmpeg.get_ffmpeg_exe()
    # the cut's length, read from ffmpeg's file report ("Duration: 00:01:00.00")
    h, m, s = re.search(r"Duration: (\d+):(\d+):([\d.]+)", subprocess.run([ff, "-hide_banner", "-i", cut], capture_output=True, text=True).stderr).groups()
    length = int(h) * 3600 + int(m) * 60 + float(s)
    gain = 10 ** (db / 20)
    a, b = QUIET_FROM - start, DROP - start
    ramp = f"if(lt(t,{a:.6f}),1,if(gt(t,{b:.6f}),{gain:.6f},1+({gain:.6f}-1)*(t-{a:.6f})/{b - a:.6f}))"
    cmd = [ff, "-hide_banner", "-loglevel", "error", "-y", "-i", cut, "-ss", f"{start:.6f}", "-i", SONG, "-map", "0:v", "-map", "1:a", "-c:v", "copy",
           "-af", f"volume='{ramp}':eval=frame,apad", "-c:a", "aac", "-b:a", "320k", "-ar", "48000", "-t", f"{length:.6f}", "-movflags", "+faststart", out]
    sys.exit(subprocess.run(cmd).returncode)


if __name__ == "__main__":
    main()
