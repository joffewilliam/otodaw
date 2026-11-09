"""Split one file into vocals and the rest with demucs, for the private word bank.

    python -I separate.py <audio> <out folder>

Writes vocals.wav and no_vocals.wav (32-bit float, the model's rate), each under its final name
only when complete. CPU only: the PC has an AMD GPU, which PyTorch can't use here. Audio is read
and written here with PyAV and numpy, so torchaudio's file back ends don't matter. Exits non-zero
with one short line on stderr.
"""

import os
import struct
import sys

MODEL = "htdemucs"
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


def read_audio(path, rate):
    """The file as a float array of shape (2, frames) at `rate`."""
    import av
    import numpy as np

    chunks = []
    with av.open(path) as container:
        stream = container.streams.audio[0]
        resampler = av.AudioResampler(format="fltp", layout="stereo", rate=rate)
        for frame in container.decode(stream):
            for out in resampler.resample(frame):
                chunks.append(out.to_ndarray())
        for out in resampler.resample(None):
            chunks.append(out.to_ndarray())
    if not chunks:
        raise ValueError("no audio in the file")
    return np.concatenate(chunks, axis=1)


def write_wav(path, audio, rate):
    """A 32-bit float WAV, written beside `path` and moved over it when complete."""
    import numpy as np

    data = np.ascontiguousarray(audio.T, dtype="<f4").tobytes()
    head = b"RIFF" + struct.pack("<I", 36 + len(data)) + b"WAVEfmt "
    head += struct.pack("<IHHIIHH", 16, 3, 2, rate, rate * 8, 8, 32) + b"data" + struct.pack("<I", len(data))
    tmp = path + ".tmp"
    with open(tmp, "wb") as f:
        f.write(head)
        f.write(data)
    os.replace(tmp, path)


def main(argv):
    if len(argv) != 3:
        print("usage: separate.py <audio> <out folder>", file=sys.stderr)
        return 2
    audio, out = argv[1], argv[2]
    import numpy as np
    import torch
    import types
    import demucs.apply
    from demucs.apply import apply_model
    from demucs.pretrained import get_model

    # demucs reports its chunks through tqdm; this takes them instead of a console bar
    def counted(items, **_):
        items = list(items)
        for k, item in enumerate(items):
            yield item
            write_progress(out, (k + 1) / len(items))

    demucs.apply.tqdm = types.SimpleNamespace(tqdm=counted)

    torch.set_num_threads(THREADS)
    model = get_model(MODEL)
    model.eval()
    wav = torch.from_numpy(read_audio(audio, model.samplerate)).float()
    ref = wav.mean(0)
    mean, std = ref.mean(), ref.std() + 1e-8
    with torch.no_grad():
        stems = apply_model(model, ((wav - mean) / std)[None], device="cpu", shifts=0, split=True, overlap=0.25, progress=True)[0]
    stems = stems * std + mean
    vocals = stems[model.sources.index("vocals")].numpy()
    # the rest is what the file holds minus the vocals, so the two add back to the original
    rest = wav.numpy() - vocals
    write_wav(os.path.join(out, "no_vocals.wav"), np.asarray(rest), model.samplerate)
    write_wav(os.path.join(out, "vocals.wav"), np.asarray(vocals), model.samplerate)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv))
    except Exception as e:  # one short line; the caller shows it
        print(f"ERROR: {type(e).__name__}: {str(e)[:200]}", file=sys.stderr)
        sys.exit(1)
