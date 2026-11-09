"""Word timestamps for one vocal file, for the private word bank (editor/songrender/src/words).

    python -I transcribe.py <audio> <out.json>

Writes {"model", "language", "duration", "words": [{"start", "end", "text", "confidence"}]}.
CPU only: the PC has an AMD GPU, which CTranslate2 can't use. The model must already be in the
Hugging Face cache; nothing is downloaded. Exits non-zero with one short line on stderr.
"""

import json
import os
import sys

# The one setting for the model: a larger one is a one-word change here.
MODEL = "Systran/faster-whisper-small"
THREADS = 12


def write_progress(folder, share):
    """How far this stage is, 0 to 1, for the app's progress bar. A failed write costs nothing."""
    tmp = os.path.join(folder, "progress.tmp")
    try:
        with open(tmp, "w", encoding="ascii") as f:
            f.write(f"{share:.3f}")
        os.replace(tmp, os.path.join(folder, "progress.txt"))
    except OSError:
        pass


def main(argv):
    if len(argv) != 3:
        print("usage: transcribe.py <audio> <out.json>", file=sys.stderr)
        return 2
    audio, out = argv[1], argv[2]
    os.environ["HF_HUB_OFFLINE"] = "1"
    from faster_whisper import WhisperModel

    model = WhisperModel(MODEL, device="cpu", compute_type="int8", cpu_threads=THREADS, local_files_only=True)
    segments, info = model.transcribe(
        audio,
        word_timestamps=True,
        condition_on_previous_text=False,
        vad_filter=True,
        vad_parameters={"min_silence_duration_ms": 500},
    )
    words = []
    folder = os.path.dirname(os.path.abspath(out))
    for segment in segments:
        if info.duration > 0:
            write_progress(folder, min(1.0, float(segment.end) / float(info.duration)))
        for word in segment.words or []:
            words.append(
                {
                    "start": round(float(word.start), 3),
                    "end": round(float(word.end), 3),
                    "text": word.word.strip(),
                    "confidence": round(float(word.probability), 4),
                }
            )
    data = {"model": MODEL, "language": info.language, "duration": info.duration, "words": words}
    tmp = out + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(data, f, ensure_ascii=False)
    os.replace(tmp, out)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv))
    except Exception as e:  # one short line; the caller shows it
        print(f"ERROR: {type(e).__name__}: {str(e)[:200]}", file=sys.stderr)
        sys.exit(1)
