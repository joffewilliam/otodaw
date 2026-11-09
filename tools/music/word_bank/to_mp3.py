"""One audio file as an MP3, with PyAV, for the private word bank when no ffmpeg is in the tools folder.

    python -I to_mp3.py <input> <output.mp3>

Exits non-zero with one short line on stderr.
"""

import os
import sys

BIT_RATE = 192000


def main(argv):
    if len(argv) != 3:
        print("usage: to_mp3.py <input> <output.mp3>", file=sys.stderr)
        return 2
    import av

    source, out = argv[1], argv[2]
    tmp = out + ".part"
    written = 0
    with av.open(source) as inp, av.open(tmp, "w", format="mp3") as output:
        stream = output.add_stream("libmp3lame", rate=44100, layout="stereo")
        stream.bit_rate = BIT_RATE
        resampler = av.AudioResampler(format="s16p", layout="stereo", rate=44100)

        def put(frames):
            nonlocal written
            for frame in frames:
                frame.pts = None
                for packet in stream.encode(frame):
                    output.mux(packet)
                    written += 1

        for frame in inp.decode(inp.streams.audio[0]):
            put(resampler.resample(frame))
        put(resampler.resample(None))
        for packet in stream.encode(None):
            output.mux(packet)
    if not written:
        os.remove(tmp)
        raise ValueError("no audio in the download")
    os.replace(tmp, out)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv))
    except Exception as e:  # one short line; the caller shows it
        print(f"ERROR: {type(e).__name__}: {str(e)[:200]}", file=sys.stderr)
        sys.exit(1)
