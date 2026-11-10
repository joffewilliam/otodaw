"""Speech to text for the chat's microphone button (editor/core/src/dictation.rs).

    python -I dictate.py

Loads the model once, prints {"ready": true}, then answers one request per line on stdin: the path
of a mono 16 kHz WAV. Each answer is one JSON line on stdout: {"text": "..."} or {"error": "..."}.
Exits when stdin closes (the app is gone) or after IDLE_SECONDS with no request; the app starts it
again on the next press. CPU only, and the model must already be in the Hugging Face cache; nothing
is downloaded. The model is the one transcribe.py uses.
"""

import json
import os
import queue
import sys
import threading

# The settings in one place: a larger model, another language or a different prompt is a one-line change.
MODEL = "Systran/faster-whisper-small"
LANGUAGE = "en"
THREADS = 8
IDLE_SECONDS = 600
# Words the model should expect; it spells them right more often with this.
PROMPT = "Music production: kick, snare, hi-hat, 808, bass, sample, loop, BPM, bars, reverb, sidechain, drop, chorus."


def say(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def listen(lines):
    """Put each line of stdin on the queue; None when stdin closes."""
    for line in sys.stdin:
        lines.put(line.strip().lstrip(chr(0xFEFF)))
    lines.put(None)


def main():
    # paths come in as UTF-8 and answers go out as UTF-8, whatever the console's code page is
    sys.stdin.reconfigure(encoding="utf-8")
    sys.stdout.reconfigure(encoding="utf-8")
    os.environ["HF_HUB_OFFLINE"] = "1"
    from faster_whisper import WhisperModel

    model = WhisperModel(MODEL, device="cpu", compute_type="int8", cpu_threads=THREADS, local_files_only=True)
    say({"ready": True})
    lines = queue.Queue()
    threading.Thread(target=listen, args=(lines,), daemon=True).start()
    while True:
        try:
            path = lines.get(timeout=IDLE_SECONDS)
        except queue.Empty:
            return 0
        if path is None:
            return 0
        if not path:
            continue
        try:
            segments, _ = model.transcribe(
                path,
                language=LANGUAGE,
                initial_prompt=PROMPT,
                condition_on_previous_text=False,
                vad_filter=True,
                vad_parameters={"min_silence_duration_ms": 500},
            )
            say({"text": " ".join(s.text.strip() for s in segments).strip()})
        except Exception as e:  # one bad clip must not end the server
            say({"error": str(e).splitlines()[0][:160] if str(e) else type(e).__name__})


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as e:
        print(f"ERROR: {str(e).splitlines()[0][:160] if str(e) else type(e).__name__}", file=sys.stderr)
        sys.exit(1)
