# Sample library (Rust)

The `music-library` crate (`editor/library`) builds, stores and searches the sample index. It
replaces `tools/music/daw/library.py` and `sample_analysis.py` at runtime. No Python process is
needed. The Python tools stay as the reference that the parity tests compare against.

## Parts

| Module | Job | Python source |
|---|---|---|
| `lib.rs` | Index file reader, `Library`, the `find` query | `library.py` (query part) |
| `model.rs` | `ModelLibrary`, the command model's library seam | `library.py` (query part) |
| `decode.rs` | Read WAV, AIFF, FLAC and MP3 files | `soundfile` |
| `dsp.rs` | Filters and resampling that match SciPy | `scipy.signal` |
| `analysis.rs` | Level, spectrum, pitch, key and tempo measurements | `sample_analysis.py` |
| `names.rs` | Type, kind, key, BPM, ID and tag rules | `library.py` (`make_record`, `finish_tags`) |
| `index.rs` | Discovery, incremental scan, atomic index write | `library.py` (`build_index`) |

The browser (`editor/core/src/browser`) and `ModelLibrary` read the same index file through
`Library::load`.

## Parity tolerances

These tolerances were written before the first comparison run. The test code reads the same
numbers. Do not widen a tolerance to make a test pass. If a case fails, fix the code or record the
case as a known difference in "Known differences" with its cause.

### What is compared

1. **Names and tags (`names.rs`).** The Rust `make_record` gets the pack, the pack root, the path
   and the stored measurements `m` from a Python-built index. The Rust record must equal the
   Python record. Fields compared exactly: every string, list and integer field. Float fields
   compare within 1e-9.
2. **Measurements (`analysis.rs`).** Synthetic audio fixtures (at -20 dBFS peak or quieter) are
   measured with `sample_analysis.measure_file` and with the Rust `measure_file`. Fixture
   expected values are written by `editor/library/tests/make_analysis_fixture.py`.
3. **Decoding (`decode.rs`).** Sample rate, channel count, frame count and sample values are
   compared with `soundfile` for generated files of each format.
4. **Real library (`index_parity`, runs only if the tools folder exists).** A cold Rust build
   over a sample of the real library compares full records with the Python index.

### Measurement tolerances (WAV, AIFF, FLAC)

| Key | Tolerance |
|---|---|
| `sr`, `ch`, `frames`, `length_s`, `analysed_s` | exact |
| `peak_db`, `rms_db`, `loudness` | 0.02 dB |
| `width` | 0.002 |
| `stereo`, `silent`, `tail_open` | exact |
| `attack_s`, `tail_s` | 0.005 s (one 5 ms envelope block) |
| `rise` | 1 percent relative, or 0.001 absolute |
| `centroid_hz` | 0.5 Hz |
| `low_frac`, `hi_frac`, `flatness` | 0.002 |
| `f0_midi` | 0.05 semitone; voiced or unvoiced (`null`) must match |
| `f0_conf` | 0.02 |
| `chroma_root`, `chroma_mode`, `bass_pc` | exact |
| `chroma_conf` | 0.01 |
| `bpm` (`bpm_how` is `bars+onset`) | 0.01 BPM |
| `bpm` (`bpm_how` is `onset`) | 0.25 BPM (one grid step) |
| `bpm_bars`, `bpm_how` | exact |
| `bpm_conf` | 0.02 |

### MP3

MP3 decoders differ in output rounding and in how they trim encoder delay.

| Key | Tolerance |
|---|---|
| `sr`, `ch` | exact |
| `frames` | 2304 samples |
| `peak_db`, `rms_db`, `loudness` | 0.1 dB |
| `attack_s`, `tail_s` | 0.02 s |
| `bpm` when `bpm_how` is `bars+onset` | 0.01 BPM plus the length tolerance: `bpm * 2304 / frames` (added after the first real-library run; see "Known differences") |
| all other keys | same as WAV |

### Real library sample (rates, not exact)

Threshold effects (a confidence at exactly 0.6, for example) can flip a category for a real file
even when every measurement is inside tolerance. For the real library sample, the required
agreement with the Python index is:

| Field | Required agreement |
|---|---|
| `type`, `kind` | 99 percent of files |
| `key` (both sides non-null) | 97 percent |
| `bpm` within 0.5 (both sides non-null) | 97 percent |
| `loudness` within 0.02 dB (non-MP3) | 99 percent |
| `id` | 100 percent (names only, no audio involved) |

IDs depend only on the pack, the folders and the file name, plus a short path hash when two files
share an ID. They must match for every file. This keeps saved sample IDs in old projects valid.

## Known differences

- **MP3 loop tempo (found at the first real-library comparison, 2026-11-07).** The WAV table
  gave `bpm` 0.01 BPM for tempos fitted to whole bars, and the MP3 table said "same as WAV". That
  was inconsistent with the 2304-sample frame tolerance, because this tempo is 240 x bars / length.
  Four hardstyle MP3 loops differ by 0.10 to 0.12 BPM (about 0.1 percent, roughly 350 samples of
  length difference between `libsndfile` and `nanomp3`). The MP3 `bpm` tolerance above now follows
  from the frame tolerance. No tolerance for WAV, AIFF or FLAC was changed.
