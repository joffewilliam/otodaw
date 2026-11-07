//! `decode::read_audio` against libsndfile. The fixtures and `decode_expected.json` come from
//! `make_decode_fixture.py`, which reads each file with python-soundfile (libsndfile 1.2.2).
//! WAV, AIFF and FLAC must match bit for bit. MP3 is compared by shape: the Rust decoder is not
//! libsndfile's, so samples may differ slightly; the test aligns by the best shift and reports it.

use music_library::decode::{read_audio, Decoded};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};

const MP3_FRAME: i64 = 2304;
const MP3_TOLERANCE: f32 = 0.01;

fn tests_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

fn expected() -> Value {
    let text = std::fs::read_to_string(tests_dir().join("decode_expected.json")).expect("decode_expected.json");
    serde_json::from_str(&text).expect("decode_expected.json parses")
}

fn names(v: &Value, key: &str) -> Vec<String> {
    v[key].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()
}

fn sha1_hex(samples: &[f32]) -> String {
    let mut h = Sha1::new();
    for s in samples {
        h.update(s.to_le_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A scratch folder that is removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("music_decode_{}_{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Compares the exact formats; returns one line per difference.
fn check_exact(name: &str, entry: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let path = tests_dir().join("fixtures").join(name);
    let (sr, ch, frames) = (entry["sr"].as_u64().unwrap(), entry["ch"].as_u64().unwrap(), entry["frames"].as_u64().unwrap());
    for read in entry["reads"].as_array().unwrap() {
        let max = read["max"].as_u64().unwrap();
        let n = read["n"].as_u64().unwrap();
        let tag = format!("{name} max_frames={max}");
        let d = match read_audio(&path, max) {
            Ok(d) => d,
            Err(e) => {
                out.push(format!("{tag}: error {e}"));
                continue;
            }
        };
        if d.sample_rate as u64 != sr || d.channels as u64 != ch || d.total_frames != frames {
            out.push(format!("{tag}: sr/ch/frames {}/{}/{} want {sr}/{ch}/{frames}", d.sample_rate, d.channels, d.total_frames));
        }
        if d.samples.len() as u64 != n * ch {
            out.push(format!("{tag}: {} samples, want {}", d.samples.len(), n * ch));
            continue;
        }
        let want_sha = read["sha1"].as_str().unwrap();
        if sha1_hex(&d.samples) != want_sha {
            let first: Vec<String> = d.samples.iter().take(8).map(|s| format!("{:08x}", s.to_bits())).collect();
            out.push(format!("{tag}: samples differ; first 8 got {first:?} want {}", read["first"]));
        }
    }
    out
}

fn check_group(prefix: &[&str]) {
    let exp = expected();
    let mut failures = Vec::new();
    let mut checked = 0;
    for name in names(&exp, "exact") {
        if prefix.iter().any(|p| name.starts_with(p)) {
            checked += 1;
            failures.extend(check_exact(&name, &exp["files"][&name]));
        }
    }
    assert!(checked > 0, "no fixtures for {prefix:?}");
    assert!(failures.is_empty(), "{} difference(s):\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn wav_matches_libsndfile_bit_for_bit() {
    check_group(&["wav"]);
}

#[test]
fn aiff_matches_libsndfile_bit_for_bit() {
    check_group(&["aif"]);
}

#[test]
fn flac_matches_libsndfile_bit_for_bit() {
    check_group(&["flac"]);
}

// ------------------------------------------------------------------------------------ MP3

fn read_f32(path: &Path) -> Vec<f32> {
    std::fs::read(path).unwrap().chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// Mean absolute difference of `got` shifted by `shift` frames against `want`, and the max.
fn compare_shifted(got: &[f32], want: &[f32], ch: usize, shift: i64) -> (f64, f32, usize) {
    let (gf, wf) = ((got.len() / ch) as i64, (want.len() / ch) as i64);
    let lo = 0.max(-shift);
    let hi = wf.min(gf - shift);
    let mut sum = 0f64;
    let mut max = 0f32;
    let mut n = 0usize;
    for i in lo..hi {
        for c in 0..ch {
            let d = (got[((i + shift) as usize) * ch + c] - want[(i as usize) * ch + c]).abs();
            sum += d as f64;
            max = max.max(d);
            n += 1;
        }
    }
    if n == 0 {
        return (f64::MAX, f32::MAX, 0);
    }
    (sum / n as f64, max, n)
}

/// Best integer shift in +/- MP3_FRAME frames by mean difference; returns (shift, max abs there, overlap).
fn best_shift(got: &[f32], want: &[f32], ch: usize) -> (i64, f32, usize) {
    let mut best = (0i64, f64::MAX);
    for s in -MP3_FRAME..=MP3_FRAME {
        let (mean, _, n) = compare_shifted(got, want, ch, s);
        if n > 0 && mean < best.1 {
            best = (s, mean);
        }
    }
    let (_, max, n) = compare_shifted(got, want, ch, best.0);
    (best.0, max, n)
}

#[test]
fn mp3_matches_libsndfile_in_shape() {
    let exp = expected();
    let mut failures = Vec::new();
    for name in names(&exp, "mp3") {
        let entry = &exp["files"][&name];
        let path = tests_dir().join("fixtures").join(&name);
        let want = read_f32(&tests_dir().join("fixtures").join(entry["samples_file"].as_str().unwrap()));
        let (sr, ch, frames) = (entry["sr"].as_u64().unwrap(), entry["ch"].as_u64().unwrap(), entry["frames"].as_u64().unwrap());
        let d = match read_audio(&path, u64::MAX) {
            Ok(d) => d,
            Err(e) => {
                failures.push(format!("{name}: error {e}"));
                continue;
            }
        };
        if d.sample_rate as u64 != sr || d.channels as u64 != ch {
            failures.push(format!("{name}: sr/ch {}/{} want {sr}/{ch}", d.sample_rate, d.channels));
            continue;
        }
        let frame_diff = d.total_frames as i64 - frames as i64;
        let (shift, max, overlap) = best_shift(&d.samples, &want, ch as usize);
        eprintln!(
            "MP3 {name}: frames got {} want {frames} (diff {frame_diff}), best shift {shift} frames, max abs diff {max:.6} over {overlap} samples",
            d.total_frames
        );
        if frame_diff.abs() > MP3_FRAME {
            failures.push(format!("{name}: frames {} want {frames} (+/-{MP3_FRAME})", d.total_frames));
        }
        if d.samples.len() as u64 != d.total_frames * ch {
            failures.push(format!("{name}: {} samples for {} frames", d.samples.len(), d.total_frames));
        }
        if !(max < MP3_TOLERANCE) {
            failures.push(format!("{name}: max abs diff {max} at shift {shift}, limit {MP3_TOLERANCE}"));
        }
        if overlap < want.len() / 2 {
            failures.push(format!("{name}: only {overlap} of {} samples overlap at shift {shift}", want.len()));
        }

        // A cut read is the start of the full read, and total_frames stays the true length.
        for read in entry["reads"].as_array().unwrap() {
            let max_frames = read["max"].as_u64().unwrap();
            if max_frames >= frames {
                continue;
            }
            match read_audio(&path, max_frames) {
                Ok(c) => {
                    if c.total_frames != d.total_frames || c.samples.len() as u64 != max_frames * ch || c.samples[..] != d.samples[..c.samples.len()] {
                        failures.push(format!("{name} max_frames={max_frames}: cut read differs from the full read"));
                    }
                }
                Err(e) => failures.push(format!("{name} max_frames={max_frames}: error {e}")),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn mp3_id3_tag_is_skipped() {
    let plain = read_audio(&tests_dir().join("fixtures/mp3_stereo.mp3"), u64::MAX).unwrap();
    let tagged = read_audio(&tests_dir().join("fixtures/mp3_id3_stereo.mp3"), u64::MAX).unwrap();
    assert_eq!(plain.total_frames, tagged.total_frames);
    assert_eq!(plain.samples, tagged.samples);
}

// ------------------------------------------------------------------------------------ behaviour

#[test]
fn max_frames_cuts_samples_but_not_total() {
    let path = tests_dir().join("fixtures/wav16_long_mono.wav");
    let d = read_audio(&path, 100).unwrap();
    assert_eq!((d.total_frames, d.samples.len()), (12000, 100));
    let zero = read_audio(&path, 0).unwrap();
    assert_eq!((zero.total_frames, zero.samples.len(), zero.channels), (12000, 0, 1));
    let all = read_audio(&path, u64::MAX).unwrap();
    assert_eq!(all.samples.len(), 12000);
    assert_eq!(all.samples[..100], d.samples[..]);
}

#[test]
fn big_file_reads_only_what_is_asked() {
    // 32 MB of 16-bit stereo, about 8 million frames; a read of 1000 frames returns at once.
    let s = Scratch::new("big");
    let frames: u32 = 8_000_000;
    let data_len = frames * 4;
    let mut b = wav_header(1, 2, 48000, 16, data_len);
    b.extend((0..data_len as usize).map(|i| (i % 251) as u8));
    let p = s.write("big.wav", &b);
    let d = read_audio(&p, 1000).unwrap();
    assert_eq!((d.total_frames, d.samples.len()), (frames as u64, 2000));
    assert_eq!(d.samples[0], i16::from_le_bytes([0, 1]) as f32 / 32768.0);
}

fn wav_header(tag: u16, ch: u16, sr: u32, bits: u16, data_len: u32) -> Vec<u8> {
    let block = ch * bits / 8;
    let mut b = Vec::new();
    b.extend(b"RIFF");
    b.extend(36u32.wrapping_add(data_len).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(tag.to_le_bytes());
    b.extend(ch.to_le_bytes());
    b.extend(sr.to_le_bytes());
    b.extend((sr * block as u32).to_le_bytes());
    b.extend(block.to_le_bytes());
    b.extend(bits.to_le_bytes());
    b.extend(b"data");
    b.extend(data_len.to_le_bytes());
    b
}

#[test]
fn wav_values_scale_like_libsndfile() {
    let s = Scratch::new("scale");
    // 16-bit: -32768, 32767, 1 ; 8-bit: 0, 128, 255
    let mut b = wav_header(1, 1, 8000, 16, 6);
    b.extend([0x00, 0x80, 0xFF, 0x7F, 0x01, 0x00]);
    let d = read_audio(&s.write("s16.wav", &b), 10).unwrap();
    assert_eq!(d.samples, vec![-1.0, 32767.0 / 32768.0, 1.0 / 32768.0]);
    let mut b = wav_header(1, 1, 8000, 8, 3);
    b.extend([0, 128, 255]);
    let d = read_audio(&s.write("u8.wav", &b), 10).unwrap();
    assert_eq!(d.samples, vec![-1.0, 0.0, 127.0 / 128.0]);
    // 24-bit: -8388608, 8388607
    let mut b = wav_header(1, 1, 8000, 24, 6);
    b.extend([0x00, 0x00, 0x80, 0xFF, 0xFF, 0x7F]);
    let d = read_audio(&s.write("s24.wav", &b), 10).unwrap();
    assert_eq!(d.samples, vec![-1.0, 8388607.0 / 8388608.0]);
}

#[test]
fn streaming_wav_with_unknown_size_reads_to_the_end() {
    let s = Scratch::new("stream");
    let mut b = wav_header(1, 1, 8000, 16, 0xFFFF_FFFF);
    b.extend([1u8, 0, 2, 0, 3, 0]);
    let d = read_audio(&s.write("stream.wav", &b), 10).unwrap();
    assert_eq!((d.total_frames, d.samples.len()), (3, 3));
}

// ------------------------------------------------------------------------------------ errors

fn assert_error_shape(label: &str, e: &str) {
    if e == "empty file" {
        return;
    }
    let (kind, msg) = e.split_once(": ").unwrap_or_else(|| panic!("{label}: error has no kind: {e:?}"));
    assert!(!kind.is_empty() && kind.chars().all(|c| c.is_ascii_alphanumeric()), "{label}: bad kind in {e:?}");
    assert!(!msg.is_empty() && msg.chars().count() <= 100, "{label}: bad message length in {e:?}");
    assert_ne!(kind, "DecodeError", "{label}: the decoder panicked ({e})");
}

fn assert_clean(label: &str, r: Result<Decoded, String>) {
    match r {
        Ok(d) => {
            assert!(d.channels > 0 && d.sample_rate > 0, "{label}: bad format");
            assert!(d.samples.len() as u64 <= d.total_frames * d.channels as u64, "{label}: too many samples");
            assert_eq!(d.samples.len() % d.channels, 0, "{label}: partial frame");
        }
        Err(e) => assert_error_shape(label, &e),
    }
}

#[test]
fn missing_file_is_an_io_error() {
    let e = read_audio(Path::new("no/such/file.wav"), 100).err().unwrap();
    assert!(e.starts_with("IoError: "), "{e}");
}

#[test]
fn empty_and_unknown_files_are_errors() {
    let s = Scratch::new("unknown");
    for name in ["empty.wav", "empty.flac", "empty.mp3", "empty.aiff", "empty", "empty.txt"] {
        let e = read_audio(&s.write(name, b""), 100).err().unwrap_or_else(|| panic!("{name}: no error"));
        assert_error_shape(name, &e);
    }
    let e = read_audio(&s.write("notes.txt", b"this is not audio at all, just a line of text"), 100).err().unwrap();
    assert!(e.starts_with("UnsupportedFormat: "), "{e}");
}

#[test]
fn zero_frame_files_report_empty_file() {
    let s = Scratch::new("zero");
    let wav = wav_header(1, 2, 44100, 16, 0);
    assert_eq!(read_audio(&s.write("zero.wav", &wav), 100).err().unwrap(), "empty file");
    // AIFF with 0 frames.
    let mut a = Vec::new();
    a.extend(b"FORM");
    a.extend(46u32.to_be_bytes());
    a.extend(b"AIFFCOMM");
    a.extend(18u32.to_be_bytes());
    a.extend([0, 1, 0, 0, 0, 0, 0, 16, 0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
    a.extend(b"SSND");
    a.extend(8u32.to_be_bytes());
    a.extend([0u8; 8]);
    assert_eq!(read_audio(&s.write("zero.aiff", &a), 100).err().unwrap(), "empty file");
    // The same header with a real frame reads, which proves the 44100 Hz extended number parses.
    a[22..26].copy_from_slice(&1u32.to_be_bytes());
    let n = a.len();
    a[n - 12..n - 8].copy_from_slice(&10u32.to_be_bytes());
    a.extend([0x40, 0x00]);
    let d = read_audio(&s.write("one.aiff", &a), 100).unwrap();
    assert_eq!((d.sample_rate, d.channels, d.total_frames), (44100, 1, 1));
    assert_eq!(d.samples, vec![0.5]);
}

#[test]
fn unsupported_wav_formats_are_named() {
    let s = Scratch::new("unsupported");
    let mut b = wav_header(0x0011, 1, 8000, 4, 8); // IMA ADPCM
    b.extend([0u8; 8]);
    let e = read_audio(&s.write("adpcm.wav", &b), 100).err().unwrap();
    assert!(e.starts_with("UnsupportedFormat: "), "{e}");
    let e = read_audio(&s.write("zero_channels.wav", &wav_header(1, 0, 8000, 16, 0)), 100).err().unwrap();
    assert!(e.starts_with("WavError: "), "{e}");
}

/// xorshift64, so the "random" bytes are the same every run.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn random_bytes_never_panic() {
    let s = Scratch::new("random");
    let mut rng = Rng(0x9E3779B97F4A7C15);
    for ext in ["wav", "aiff", "aif", "flac", "mp3", "bin"] {
        for len in [1usize, 3, 4, 11, 12, 44, 200, 5000, 70000] {
            let bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            let name = format!("r{len}.{ext}");
            assert_clean(&name, read_audio(&s.write(&name, &bytes), 1000));
        }
    }
}

fn fixture_names() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(tests_dir().join("fixtures"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| !n.ends_with(".f32"))
        .collect();
    v.sort();
    v
}

#[test]
fn truncated_headers_and_bodies_never_panic() {
    let s = Scratch::new("truncated");
    for name in fixture_names() {
        let bytes = std::fs::read(tests_dir().join("fixtures").join(&name)).unwrap();
        let ext = Path::new(&name).extension().unwrap().to_str().unwrap().to_string();
        let mut cuts = vec![0usize, 1, 3, 4, 8, 11, 12, 13, 20, 35, 43, 44, 45, 100, 700, bytes.len() / 2, bytes.len() * 9 / 10, bytes.len() - 1];
        cuts.retain(|&c| c < bytes.len());
        for cut in cuts {
            let label = format!("{name} cut at {cut}");
            let p = s.write(&format!("cut.{ext}"), &bytes[..cut]);
            assert_clean(&label, read_audio(&p, 100000));
            assert_clean(&label, read_audio(&p, 10));
        }
    }
}

#[test]
fn damaged_files_never_panic() {
    let s = Scratch::new("damaged");
    let mut rng = Rng(0x2545F4914F6CDD1D);
    for name in fixture_names() {
        let bytes = std::fs::read(tests_dir().join("fixtures").join(&name)).unwrap();
        let ext = Path::new(&name).extension().unwrap().to_str().unwrap().to_string();
        for round in 0..40 {
            let mut b = bytes.clone();
            // Hit the header area more often than the body.
            for _ in 0..1 + round % 6 {
                let span = if rng.next() % 2 == 0 { b.len().min(200) } else { b.len() };
                let at = (rng.next() as usize) % span;
                b[at] = rng.next() as u8;
            }
            let label = format!("{name} damage round {round}");
            assert_clean(&label, read_audio(&s.write(&format!("dmg.{ext}"), &b), 100000));
        }
    }
}

#[test]
fn truncated_wav_reports_the_frames_that_are_there() {
    // libsndfile reads 4001 frames from this file whose header claims 8000.
    check_group(&["wav16_truncated"]);
}
