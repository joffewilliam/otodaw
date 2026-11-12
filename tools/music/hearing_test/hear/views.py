"""Pictures of audio for an agent to look at."""
import numpy as np
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
import librosa
import librosa.display
from scipy.signal import welch

from synth import SR, BPM


def plain_mel(y, path, title):
    """A standard mel spectrogram, as most tools draw it."""
    S = librosa.feature.melspectrogram(y=y.astype(float), sr=SR, n_fft=2048, hop_length=512, n_mels=128)
    fig, ax = plt.subplots(figsize=(10, 4), dpi=100)
    img = librosa.display.specshow(librosa.power_to_db(S, ref=np.max), sr=SR, hop_length=512,
                                   x_axis="time", y_axis="mel", ax=ax)
    fig.colorbar(img, ax=ax, format="%+2.0f dB")
    ax.set_title(title)
    fig.tight_layout()
    fig.savefig(path)
    plt.close(fig)


def _logspec(y, beats=4.0):
    n_fft, hop = 2048, 128
    n = int(beats * 60 / BPM * SR)
    S = np.abs(librosa.stft(y[:n + n_fft].astype(float), n_fft=n_fft, hop_length=hop)) ** 2
    freqs = librosa.fft_frequencies(sr=SR, n_fft=n_fft)
    grid = np.geomspace(30, 12000, 300)
    out = np.empty((len(grid), S.shape[1]))
    for i in range(S.shape[1]):
        out[:, i] = np.interp(grid, freqs, S[:, i])
    t_beats = np.arange(S.shape[1]) * hop / SR * BPM / 60
    keep = t_beats <= beats
    cent = (freqs[:, None] * S).sum(0) / (S.sum(0) + 1e-20)
    return 10 * np.log10(out[:, keep] + 1e-12), grid, t_beats[keep], cent[keep]


def compare_figure(target, attempt, path, n):
    """Target, attempt and their difference on one beat grid, plus two overlays."""
    T, grid, tb, tc = _logspec(target)
    A, _, _, ac = _logspec(attempt)
    top = max(T.max(), A.max())
    fig, axes = plt.subplots(5, 1, figsize=(12, 15), dpi=100,
                             gridspec_kw={"height_ratios": [3, 3, 3, 2, 2.4]})
    yt = [50, 100, 200, 500, 1000, 2000, 5000, 10000]

    def spec(ax, M, title, cmap, vmin, vmax, label):
        im = ax.pcolormesh(tb, grid, M, cmap=cmap, vmin=vmin, vmax=vmax, shading="auto")
        ax.set_yscale("log"); ax.set_yticks(yt); ax.set_yticklabels([str(v) for v in yt])
        ax.set_ylabel("Hz"); ax.set_title(title, loc="left", fontsize=11)
        for b in np.arange(0, 4.01, 0.25):
            ax.axvline(b, color="white" if cmap != "RdBu_r" else "black",
                       lw=1.0 if abs(b - round(b)) < 1e-9 else 0.3, alpha=0.6)
        ax.set_xticks(np.arange(0, 4.01, 0.5))
        fig.colorbar(im, ax=ax, pad=0.01).set_label(label)

    spec(axes[0], T, "TARGET, first bar (thick lines = beats, thin lines = 1/16 notes)", "magma", top - 70, top, "dB")
    spec(axes[1], A, f"YOUR ATTEMPT {n}", "magma", top - 70, top, "dB")
    spec(axes[2], np.clip(A - T, -24, 24), "DIFFERENCE, yours minus target (red = you have more, blue = you have less)",
         "RdBu_r", -24, 24, "dB")

    ax = axes[3]
    ax.plot(tb, tc, color="black", lw=1.8, label="target")
    ax.plot(tb, ac, color="tab:red", lw=1.4, ls="--", label=f"attempt {n}")
    ax.set_yscale("log"); ax.set_ylabel("brightness (centroid), Hz"); ax.set_xlim(0, 4)
    ax.set_xticks(np.arange(0, 4.01, 0.5)); ax.set_xlabel("beats")
    for b in np.arange(0, 4.01, 0.25):
        ax.axvline(b, color="gray", lw=0.8 if abs(b - round(b)) < 1e-9 else 0.2)
    ax.yaxis.set_major_formatter(matplotlib.ticker.ScalarFormatter()); ax.yaxis.set_minor_formatter(matplotlib.ticker.ScalarFormatter())
    ax.legend(loc="upper right"); ax.set_title("Brightness over the first bar", loc="left", fontsize=11)

    ax = axes[4]
    for y, c, ls, lab in ((target, "black", "-", "target"), (attempt, "tab:red", "--", f"attempt {n}")):
        f, p = welch(y.astype(float), SR, nperseg=16384)
        ax.plot(f, 10 * np.log10(p + 1e-14), color=c, ls=ls, lw=1.0, label=lab)
    ax.set_xscale("log"); ax.set_xlim(30, 12000); ax.set_xticks(yt); ax.set_xticklabels([str(v) for v in yt])
    lo = 10 * np.log10(welch(target.astype(float), SR, nperseg=16384)[1].max() + 1e-14)
    ax.set_ylim(lo - 80, lo + 5); ax.set_xlabel("Hz"); ax.set_ylabel("dB")
    ax.grid(True, which="both", lw=0.2); ax.legend(loc="upper right")
    ax.set_title("Average spectrum of the whole clip (each spike is one harmonic)", loc="left", fontsize=11)

    fig.tight_layout()
    fig.savefig(path)
    plt.close(fig)
