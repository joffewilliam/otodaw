"""Sound-matching tool. Usage:
    python match.py <trial>                    show the instructions and the target's readout
    python match.py <trial> key=value ...      render an attempt and compare it with the target
Parameters you don't pass keep the value from your previous attempt."""
import base64
import json
import os
import sys
import zlib

import numpy as np
import soundfile as sf

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import synth  # noqa: E402
import describe as D  # noqa: E402
import views  # noqa: E402

_P = os.path.join(os.path.dirname(HERE), base64.b64decode(b"aGVhcl9wcml2YXRl").decode())
MAX_ATTEMPTS = 12


def _key(trial):
    with open(os.path.join(_P, trial + ".bin"), "rb") as fh:
        return json.loads(zlib.decompress(fh.read()))


def mel_loss(a, b):
    import librosa
    tot = 0.0
    for n_fft in (512, 2048, 8192):
        A = librosa.feature.melspectrogram(y=a.astype(float), sr=synth.SR, n_fft=n_fft, hop_length=n_fft // 4, n_mels=80)
        B = librosa.feature.melspectrogram(y=b.astype(float), sr=synth.SR, n_fft=n_fft, hop_length=n_fft // 4, n_mels=80)
        tot += float(np.mean(np.abs(np.log(A + 1e-6) - np.log(B + 1e-6))))
    return tot / 3


def main():
    if len(sys.argv) < 2:
        print(__doc__); return
    trial = sys.argv[1]
    key = _key(trial)
    cond = key["condition"]
    out = os.path.join(HERE, "runs", trial)
    os.makedirs(out, exist_ok=True)
    state_path = os.path.join(out, "state.json")
    state = json.load(open(state_path)) if os.path.exists(state_path) else {"attempts": []}
    target = synth.render(key["target"])

    if len(sys.argv) == 2:
        print(__doc__)
        print("The target is a two-bar bass sound at 140 BPM made with this synth. Parameters:")
        print(synth.schema_text())
        print("Vowel formants in Hz: " + "; ".join(f"{v} = {f[0]}, {f[1]}, {f[2]}" for v, f in synth.VOWELS.items()))
        print("Signal path: oscillator (+ sub) -> low-pass filter (cutoff moved by the LFO) -> distortion -> formant filter. "
              "The output level is normalized, so loudness doesn't depend on the parameters.")
        print(f"\nAttempts used: {len(state['attempts'])} of {MAX_ATTEMPTS}\n")
        if cond == "levels":
            print(D.levels_text("target", target))
        elif cond == "mel":
            p = os.path.join(out, "target.png")
            views.plain_mel(target, p, "target")
            print(f"target spectrogram image: {p}")
        else:
            print("TARGET\n" + D.describe_text(D.describe(target)))
        return

    if len(state["attempts"]) >= MAX_ATTEMPTS:
        print(f"All {MAX_ATTEMPTS} attempts are used. Report your best attempt number."); return
    params = dict(state["attempts"][-1]["params"]) if state["attempts"] else synth.default_params()
    for arg in sys.argv[2:]:
        if "=" not in arg:
            print(f"error: expected key=value, got {arg!r}"); return
        k, v = arg.split("=", 1)
        params[k.strip()] = v.strip()
    try:
        params = synth.validate(params)
    except ValueError as e:
        print(f"error: {e}"); return
    y = synth.render(params)
    n = len(state["attempts"]) + 1
    sf.write(os.path.join(out, f"attempt_{n}.wav"), y, synth.SR)
    state["attempts"].append({"params": params})
    json.dump(state, open(state_path, "w"), indent=1)
    with open(os.path.join(_P, trial + ".log"), "a") as fh:
        fh.write(json.dumps({"n": n, "params": params, "loss": mel_loss(target, y)}) + "\n")

    print(f"attempt {n} of {MAX_ATTEMPTS}: " + " ".join(f"{k}={v}" for k, v in params.items()))
    if cond == "levels":
        print(D.levels_text("target", target))
        print(D.levels_text(f"attempt {n}", y))
    elif cond == "mel":
        tp = os.path.join(out, "target.png")
        if not os.path.exists(tp):
            views.plain_mel(target, tp, "target")
        ap = os.path.join(out, f"attempt_{n}.png")
        views.plain_mel(y, ap, f"attempt {n}")
        print(f"target spectrogram image: {tp}\nattempt {n} spectrogram image: {ap}")
    else:
        dt, da = D.describe(target), D.describe(y)
        print(D.diff_text(dt, da))
        print("\nTARGET\n" + D.describe_text(dt))
        print(f"\nATTEMPT {n}\n" + D.describe_text(da))
        if cond == "describe+figure":
            fp = os.path.join(out, f"compare_{n}.png")
            views.compare_figure(target, y, fp, n)
            print(f"\ncomparison image: {fp}")


if __name__ == "__main__":
    main()
