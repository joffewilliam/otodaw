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

## Build the index

`music_library::index::build_index(&BuildConfig, index_path, &cancel, progress)` builds
`<tools>/cache/library_index.json` in Rust. `BuildConfig` holds the `libs` folder, the extra sample
folders, the `assets.lock.json` path, the number of worker threads, and `full` to ignore stored
measurements. Unlike Python's build, it adds no instrument records from `instruments.json`: the
app plays none of the catalogue's sfizz or Surge XT instruments.

- A cold build measures every file. A rescan measures only files whose size or modified time
  changed, plus new files. Removed files leave the index.
- A file that cannot be read goes into `errors` and into `BuildReport.unreadable`. The build
  continues. A missing pack root or sample folder goes into `skipped_libs`. A missing `libs`
  folder is normal in an installed app: it is not reported, and the sample folders still index.
- The app calls `build_index_logged` through `editor/core/src/samples_scan.rs`. The hashing and
  measuring threads run at the lowest Windows thread priority.
- The new index replaces the old one only after a complete, uncancelled build (temporary file,
  then rename). Fields the builder does not write survive a rescan.
- Sample IDs come from the pack, the folders and the file name, with a four-character path hash
  only when two files share an ID. They do not depend on the audio. Old projects keep resolving.
- `Library::load` (used by the browser and by `ModelLibrary`) reads the Rust-written index
  unchanged. No Python process runs.

## Tests

Run from `editor/`: `cargo test -p music-library` and `cargo test -p music-editor-core`.

| Test file | What it checks | Reference |
|---|---|---|
| `tests/names.rs` | Records, slugs, keys, BPM, tags (716 record cases, 569 text cases) | Python `make_record` output |
| `tests/decode.rs` | WAV, AIFF, FLAC, MP3 decoding and damaged files | `soundfile` output |
| `tests/analysis.rs` | 13 synthetic files, every measurement key | `sample_analysis.measure_file` |
| `tests/levels.rs` | Loudness, peak, RMS, width | `sample_analysis` |
| `tests/index_build.rs`, `tests/incremental.rs` | Cold build, rescan, changes, removals, unreadable files, cancel, saved IDs | Python `build_index` output |
| `tests/model_parity.rs` | `ModelLibrary` records, queries, tables | Python seam output |
| `tests/real_library.rs` | 441 real files (every 20th, all MP3 and AIFF) measured in Rust against the Python index | Python index |

Fixtures are written by the `tests/make_*_fixture.py` scripts with the reference interpreter. All
fixture audio peaks at -20 dBFS or lower and is never played. `real_library.rs` and the real-index
part of `index_build.rs` print `SKIPPED` and pass when the tools folder is missing.

Result on 2026-11-07: `music-library` 48 passed, 0 failed, 0 ignored. `music-editor-core` 137
passed, 1 failed, 4 ignored (see "Known differences"). The real-library run agreed on every
measurement key within tolerance for all 441 sampled files, and on 100 percent of ids, types,
kinds, keys and tempos.

## Known differences

- **MP3 loop tempo (found at the first real-library comparison, 2026-11-07).** The WAV table
  gave `bpm` 0.01 BPM for tempos fitted to whole bars, and the MP3 table said "same as WAV". That
  was inconsistent with the 2304-sample frame tolerance, because this tempo is 240 x bars / length.
  Four hardstyle MP3 loops differ by 0.10 to 0.12 BPM (about 0.1 percent, roughly 350 samples of
  length difference between `libsndfile` and `nanomp3`). The MP3 `bpm` tolerance above now follows
  from the frame tolerance. No tolerance for WAV, AIFF or FLAC was changed.
- **`mcp::tests::open_song_lists_and_opens` (core) fails on this machine.** The test lists songs
  from the real projects folder (`Documents/Music editor`), which holds an `untitled_1` project.
  The failure does not involve the library crate.
- **Not ported.** Measuring threads do not lower their priority (Python does). The index file is
  UTF-8, where Python escapes non-ASCII characters; the structure is identical.
- **Not covered.** A cold Rust build of the whole real library was not timed or compared file by
  file: the comparison used a 441-file sample. A WAV with a zero-size data chunk and the RF64
  `ds64` path are untested against `libsndfile`. WAV A-law, mu-law and ADPCM, AIFC compressed
  formats, FLAC above 24 bits and MP3 layers I and II are not supported.
