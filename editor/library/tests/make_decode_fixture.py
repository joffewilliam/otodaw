"""Writes the small audio fixtures in `fixtures/` and `decode_expected.json` for `decode.rs`.

The expected values come from libsndfile 1.2.2 through python-soundfile: `sf.info(path)` and
`sf.read(path, frames=min(total, max), dtype="float32", always_2d=True)`, the same calls
`sample_analysis.measure_file` makes. All audio is quiet (peak 0.1, which is -20 dBFS): a 0.07
sine plus a short deterministic noise burst of at most 0.03. Nothing here plays audio.

For every file the JSON holds sr, ch, frames and a list of reads. A read holds `max` (the
`max_frames` argument), `n` (frames returned), `sha1` of the float32 little-endian bytes, the first
eight samples as float32 bit patterns and the largest absolute value. MP3 files also keep the full
float32 read in `fixtures/<name>.f32`, because the Rust MP3 decoder is compared by shape, not bits.

Run with the music venv: python -I tests/make_decode_fixture.py
"""
import hashlib
import json
import struct
from pathlib import Path

import numpy as np
import soundfile as sf

HERE = Path(__file__).resolve().parent
FIX = HERE / "fixtures"
FREQS = (440.0, 660.0, 523.25, 784.0)


def signal(frames, sr, ch, seed):
    """Quiet test signal: a 0.07 sine per channel plus a 1500-sample noise burst of at most 0.03."""
    t = np.arange(frames, dtype=np.float64) / sr
    x = np.stack([0.07 * np.sin(2 * np.pi * FREQS[c % len(FREQS)] * t) for c in range(ch)], axis=1)
    rng = np.random.default_rng(seed)
    burst = min(1500, frames // 4)
    x[frames // 8: frames // 8 + burst] += rng.uniform(-0.03, 0.03, size=(burst, ch))
    assert np.abs(x).max() <= 0.1 + 1e-12
    return x.astype(np.float32)


def be_extended(rate):
    """80-bit IEEE extended number for a whole sample rate, as AIFF stores it."""
    exp = 16383 + rate.bit_length() - 1
    mant = rate << (64 - rate.bit_length())
    return struct.pack(">HQ", exp, mant)


def chunk(cid, body, big=False):
    pad = b"\0" if len(body) % 2 else b""
    return cid + struct.pack(">I" if big else "<I", len(body)) + body + pad


def write_wav_chunks(path, x, sr):
    """16-bit mono WAV with an odd-sized chunk, a LIST chunk before the data and a chunk after it."""
    pcm = (x[:, 0] * 32768).round().astype("<i2").tobytes()
    fmt = struct.pack("<HHIIHH", 1, 1, sr, sr * 2, 2, 16)
    body = (b"WAVE" + chunk(b"fmt ", fmt) + chunk(b"junk", b"abc") + chunk(b"LIST", b"INFOISFT\x05\0\0\0test\0\0")
            + chunk(b"data", pcm) + chunk(b"LIST", b"INFOICMT\x04\0\0\0abc\0"))
    path.write_bytes(b"RIFF" + struct.pack("<I", len(body)) + body)


def write_aifc(path, x, sr, ctype, name):
    """Stereo AIFC. `sowt` is little-endian 16-bit, `fl32` is big-endian float32."""
    if ctype == b"sowt":
        data = (x * 32768).round().astype("<i2").tobytes()
        bits = 16
    else:
        data = x.astype(">f4").tobytes()
        bits = 32
    frames = x.shape[0]
    comm = struct.pack(">hIh", x.shape[1], frames, bits) + be_extended(sr) + ctype + bytes([len(name)]) + name
    if (1 + len(name)) % 2:
        comm += b"\0"
    ssnd = struct.pack(">II", 0, 0) + data
    body = b"AIFC" + chunk(b"FVER", struct.pack(">I", 0xA2805140), True) + chunk(b"COMM", comm, True) + chunk(b"SSND", ssnd, True)
    path.write_bytes(b"FORM" + struct.pack(">I", len(body)) + body)


def id3v2(payload_size=600):
    """An ID3v2.3 tag with one text frame and zero padding."""
    text = b"\x00quiet test tone"
    frame = b"TIT2" + struct.pack(">I", len(text)) + b"\0\0" + text
    body = frame + b"\0" * (payload_size - len(frame))
    size = bytes([(len(body) >> 21) & 0x7F, (len(body) >> 14) & 0x7F, (len(body) >> 7) & 0x7F, len(body) & 0x7F])
    return b"ID3\x03\x00\x00" + size + body


def describe(path, maxes, keep_samples=False):
    info = sf.info(str(path))
    entry = {"sr": int(info.samplerate), "ch": int(info.channels), "frames": int(info.frames), "reads": []}
    for m in maxes:
        n = int(min(info.frames, m))
        x, sr = sf.read(str(path), frames=n, dtype="float32", always_2d=True)
        assert sr == info.samplerate
        raw = np.ascontiguousarray(x, dtype="<f4").tobytes()
        entry["reads"].append({
            "max": int(m),
            "n": int(x.shape[0]),
            "sha1": hashlib.sha1(raw).hexdigest(),
            "first": [f"{v:08x}" for v in np.frombuffer(raw[:32], dtype="<u4")],
            "max_abs": float(np.abs(x).max()) if x.size else 0.0,
        })
        if keep_samples and m >= info.frames:
            (FIX / (path.name + ".f32")).write_bytes(raw)
            entry["samples_file"] = path.name + ".f32"
    return entry


def main():
    FIX.mkdir(exist_ok=True)
    for old in FIX.iterdir():
        old.unlink()
    exact = {}  # name -> maxes, files compared bit for bit
    big = 10 ** 9

    def put(name, frames, sr, ch, seed, fmt, subtype, maxes):
        x = signal(frames, sr, ch, seed)
        sf.write(str(FIX / name), x, sr, format=fmt, subtype=subtype)
        exact[name] = maxes
        return x

    put("wav16_mono.wav", 8000, 44100, 1, 1, "WAV", "PCM_16", [big, 5000])
    put("wav24_stereo.wav", 4800, 48000, 2, 2, "WAV", "PCM_24", [big, 3000])
    put("wav32_stereo.wav", 4410, 44100, 2, 3, "WAV", "PCM_32", [big, 1000])
    put("wavf32_stereo.wav", 4410, 44100, 2, 4, "WAV", "FLOAT", [big, 1000])
    put("wavf64_mono.wav", 4410, 22050, 1, 5, "WAV", "DOUBLE", [big, 1000])
    put("wav8_mono.wav", 4410, 22050, 1, 6, "WAV", "PCM_U8", [big, 1000])
    put("wavex24_stereo.wav", 4800, 48000, 2, 7, "WAVEX", "PCM_24", [big, 2000])
    put("wav16_long_mono.wav", 12000, 22050, 1, 8, "WAV", "PCM_16", [big, 1, 4096, 11999, 12000, 12001])
    put("aiff16_stereo.aiff", 4410, 44100, 2, 9, "AIFF", "PCM_16", [big, 2000])
    put("aiff24_stereo.aiff", 4800, 48000, 2, 10, "AIFF", "PCM_24", [big, 2000])
    put("aiff8_mono.aiff", 4410, 22050, 1, 11, "AIFF", "PCM_S8", [big, 1000])
    put("aiff24_long_stereo.aiff", 6000, 16000, 2, 12, "AIFF", "PCM_24", [big, 777])
    put("flac16_stereo.flac", 6000, 44100, 2, 13, "FLAC", "PCM_16", [big, 5000])
    put("flac24_stereo.flac", 4800, 48000, 2, 14, "FLAC", "PCM_24", [big, 3000])
    put("flac16_long_stereo.flac", 12000, 22050, 2, 15, "FLAC", "PCM_16", [big, 1, 4096, 5000, 12000])

    # Hand-built files libsndfile still reads.
    write_wav_chunks(FIX / "wav16_chunks.wav", signal(4000, 8000, 1, 16), 8000)
    exact["wav16_chunks.wav"] = [big, 1000]
    write_aifc(FIX / "aifc_sowt16.aifc", signal(4000, 44100, 2, 17), 44100, b"sowt", b"")
    exact["aifc_sowt16.aifc"] = [big, 1500]
    write_aifc(FIX / "aifc_fl32.aifc", signal(4000, 32000, 2, 18), 32000, b"fl32", b"IEEE 32-bit float")
    exact["aifc_fl32.aifc"] = [big, 1500]

    # A WAV whose data chunk claims more than the file holds.
    src = (FIX / "wav16_mono.wav").read_bytes()
    (FIX / "wav16_truncated.wav").write_bytes(src[: 44 + 4001 * 2 + 1])
    exact["wav16_truncated.wav"] = [big, 3000]

    expected = {}
    for name, maxes in exact.items():
        expected[name] = describe(FIX / name, maxes)

    # MP3: encoded by libsndfile's MPEG writer (LAME); the expected samples are libsndfile's decode.
    mp3 = {}
    sf.write(str(FIX / "mp3_stereo.mp3"), signal(6615, 44100, 2, 20), 44100, format="MP3", subtype="MPEG_LAYER_III")
    sf.write(str(FIX / "mp3_mono22.mp3"), signal(5512, 22050, 1, 21), 22050, format="MP3", subtype="MPEG_LAYER_III")
    tagged = id3v2() + (FIX / "mp3_stereo.mp3").read_bytes()
    (FIX / "mp3_id3_stereo.mp3").write_bytes(tagged)
    mp3["mp3_stereo.mp3"] = [big, 3000]
    mp3["mp3_mono22.mp3"] = [big, 1000]
    mp3["mp3_id3_stereo.mp3"] = [big, 3000]
    for name, maxes in mp3.items():
        expected[name] = describe(FIX / name, maxes, keep_samples=True)
    # The tagged copy decodes exactly like the plain one, so share one sample file.
    a = (FIX / "mp3_id3_stereo.mp3.f32").read_bytes()
    b = (FIX / "mp3_stereo.mp3.f32").read_bytes()
    assert a == b
    (FIX / "mp3_id3_stereo.mp3.f32").unlink()
    expected["mp3_id3_stereo.mp3"]["samples_file"] = "mp3_stereo.mp3.f32"

    out = {"libsndfile": sf.__libsndfile_version__, "exact": sorted(exact), "mp3": sorted(mp3), "files": expected}
    (HERE / "decode_expected.json").write_text(json.dumps(out, indent=1) + "\n")
    total = sum(p.stat().st_size for p in FIX.iterdir())
    print(f"{len(expected)} files, {total / 1024:.0f} KB in fixtures/")
    for name, e in expected.items():
        print(f"  {name:28s} sr={e['sr']:6d} ch={e['ch']} frames={e['frames']:6d}")


if __name__ == "__main__":
    main()
