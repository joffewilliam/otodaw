//! The measures of a scan on files generated here, against what the files are known to be. Nothing
//! is played; every file is -20 dBFS or quieter. Python's own figures are checked in
//! tests/analysis.rs and tests/real_library.rs.
use music_library::analysis::measure_file;
use serde_json::Value;
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};

const SR: u32 = 44100;
const LEVEL: f32 = 0.1; // -20 dBFS

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("music_scan_measures_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn wav(path: &Path, channels: u16, samples: &[f32]) {
    let spec = hound::WavSpec { channels, sample_rate: SR, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for s in samples {
        w.write_sample((s * 32768.0) as i16).unwrap();
    }
    w.finalize().unwrap();
}

/// The same 16-bit samples as an AIFF file.
fn aiff(path: &Path, channels: u16, samples: &[f32]) {
    let frames = samples.len() as u32 / channels as u32;
    let data = samples.len() as u32 * 2;
    let mut b: Vec<u8> = vec![];
    b.extend_from_slice(b"FORM");
    b.extend_from_slice(&(4 + 26 + 16 + data).to_be_bytes());
    b.extend_from_slice(b"AIFFCOMM");
    b.extend_from_slice(&18u32.to_be_bytes());
    b.extend_from_slice(&channels.to_be_bytes());
    b.extend_from_slice(&frames.to_be_bytes());
    b.extend_from_slice(&16u16.to_be_bytes());
    // 44100 as an 80-bit float: exponent 16383 + 15, mantissa 44100 << 48
    b.extend_from_slice(&(16383u16 + 15).to_be_bytes());
    b.extend_from_slice(&(44100u64 << 48).to_be_bytes());
    b.extend_from_slice(b"SSND");
    b.extend_from_slice(&(8 + data).to_be_bytes());
    b.extend_from_slice(&[0u8; 8]);
    for s in samples {
        b.extend_from_slice(&((s * 32768.0) as i16).to_be_bytes());
    }
    std::fs::write(path, b).unwrap();
}

fn sine(hz: f32, seconds: f32) -> Vec<f32> {
    (0..(SR as f32 * seconds) as usize).map(|i| (i as f32 / SR as f32 * hz * TAU).sin() * LEVEL).collect()
}

fn num(m: &Value, key: &str) -> f64 {
    m[key].as_f64().unwrap_or_else(|| panic!("{key} is {:?} in {m}", m[key]))
}

fn near(m: &Value, key: &str, want: f64, tolerance: f64) {
    let got = num(m, key);
    assert!((got - want).abs() <= tolerance, "{key}: {got}, wanted {want} +- {tolerance}");
}

#[test]
fn a_sine_tone_measures_as_what_it_is() {
    let d = dir("sine");
    let f = d.join("tone.wav");
    wav(&f, 1, &sine(440.0, 1.5));
    let m = measure_file(&f);
    assert_eq!(m["sr"], 44100);
    assert_eq!(m["ch"], 1);
    assert_eq!(m["frames"], 66150);
    near(&m, "length_s", 1.5, 0.0);
    near(&m, "peak_db", -20.0, 0.02);
    near(&m, "rms_db", -23.01, 0.02);
    near(&m, "f0_midi", 69.0, 0.05);
    assert!(num(&m, "f0_conf") > 0.9, "{m}");
    assert_eq!(m["stereo"], "mono");
    near(&m, "width", 0.0, 0.0);
    near(&m, "centroid_hz", 440.0, 60.0);
    near(&m, "low_frac", 0.0, 0.01);
    near(&m, "hi_frac", 0.0, 0.01);
    assert!(num(&m, "flatness") < 0.1, "{m}");
    assert_eq!(m["chroma_root"], 9, "A is pitch class 9: {m}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn left_and_right_opposite_is_full_width() {
    let d = dir("width");
    let f = d.join("wide.wav");
    let s: Vec<f32> = sine(220.0, 1.0).into_iter().flat_map(|v| [v, -v]).collect();
    wav(&f, 2, &s);
    let m = measure_file(&f);
    assert_eq!(m["ch"], 2);
    assert_eq!(m["stereo"], "stereo");
    near(&m, "width", 1.0, 0.001);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn clicks_on_the_beat_give_the_tempo_and_the_bars() {
    let d = dir("tempo");
    let f = d.join("clicks.wav");
    // 4 bars at 120 BPM: 16 beats of 0.5 s
    let mut s = vec![0f32; SR as usize * 8];
    for beat in 0..16usize {
        let at = beat * SR as usize / 2;
        for i in 0..2000usize {
            let t = i as f32 / SR as f32;
            s[at + i] = LEVEL * (t * 3000.0 * TAU).sin() * (-t * 300.0).exp();
        }
    }
    wav(&f, 1, &s);
    let m = measure_file(&f);
    near(&m, "bpm", 120.0, 0.01);
    assert_eq!(m["bpm_bars"], 4, "{m}");
    assert_eq!(m["bpm_how"], "bars+onset", "{m}");
    assert!(num(&m, "bpm_conf") > 0.2, "{m}");
    near(&m, "attack_s", 0.0, 0.01);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_fading_tone_has_the_tail_it_was_made_with() {
    let d = dir("tail");
    let f = d.join("fade.wav");
    // -40 dB after 0.5 s; the RMS blocks are 5 ms
    let s: Vec<f32> = sine(1000.0, 1.0).into_iter().enumerate().map(|(i, v)| v * 10f32.powf(-2.0 * (i as f32 / SR as f32) / 0.5)).collect();
    wav(&f, 1, &s);
    let m = measure_file(&f);
    near(&m, "tail_s", 0.5, 0.02);
    assert!(m.get("tail_open").is_none(), "{m}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_c_major_chord_reads_as_c_major() {
    let d = dir("chord");
    let f = d.join("chord.wav");
    let (c, e, g) = (sine(261.63, 3.0), sine(329.63, 3.0), sine(392.0, 3.0));
    let s: Vec<f32> = c.iter().zip(&e).zip(&g).map(|((a, b), x)| (a + b + x) / 3.0).collect();
    wav(&f, 1, &s);
    let m = measure_file(&f);
    assert_eq!(m["chroma_root"], 0, "{m}");
    assert_eq!(m["chroma_mode"], "major", "{m}");
    assert!(num(&m, "chroma_conf") > 0.5, "{m}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn silence_stops_at_the_levels() {
    let d = dir("silent");
    let f = d.join("silent.wav");
    wav(&f, 1, &vec![0f32; 22050]);
    let m = measure_file(&f);
    assert_eq!(m["silent"], true);
    near(&m, "peak_db", -200.0, 0.0);
    assert!(m.get("f0_midi").is_none() && m.get("bpm").is_none(), "{m}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn only_30_seconds_are_analysed_but_the_length_is_true() {
    let d = dir("long");
    let f = d.join("long.wav");
    wav(&f, 1, &sine(100.0, 40.0));
    let m = measure_file(&f);
    near(&m, "length_s", 40.0, 0.0);
    near(&m, "analysed_s", 30.0, 0.0);
    assert_eq!(m["frames"], 44100 * 40);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn aiff_measures_the_same_as_wav() {
    let d = dir("aiff");
    let (a, b) = (d.join("tone.wav"), d.join("tone.aif"));
    let s: Vec<f32> = sine(330.0, 1.0).into_iter().flat_map(|v| [v, v * 0.5]).collect();
    wav(&a, 2, &s);
    aiff(&b, 2, &s);
    assert_eq!(measure_file(&a), measure_file(&b));
    let _ = std::fs::remove_dir_all(&d);
}

/// A mono 8-bit WAV of the given format tag.
fn g711_wav(path: &Path, tag: u16, data: &[u8]) {
    let mut b: Vec<u8> = vec![];
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&tag.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&8000u32.to_le_bytes());
    b.extend_from_slice(&8000u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&8u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(data);
    std::fs::write(path, b).unwrap();
}

#[test]
fn a_law_and_u_law_decode_to_the_g711_values() {
    let d = dir("g711");
    let (a, u) = (d.join("a.wav"), d.join("u.wav"));
    g711_wav(&a, 6, &[0xD5, 0x55, 0xAA, 0x2A]);
    g711_wav(&u, 7, &[0xFF, 0x7F, 0x80, 0x00]);
    let got = |f: &Path| -> Vec<i32> { music_library::decode::read_audio(f, 100).unwrap().samples.iter().map(|s| (s * 32768.0) as i32).collect() };
    assert_eq!(got(&a), [8, -8, 32256, -32256]);
    assert_eq!(got(&u), [0, 0, 32124, -32124]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_file_that_is_not_audio_is_an_error_not_a_panic() {
    let d = dir("bad");
    let f = d.join("bad.wav");
    std::fs::write(&f, b"RIFF....WAVE this stops short").unwrap();
    assert!(measure_file(&f).get("error").is_some());
    let g = d.join("empty.mp3");
    std::fs::write(&g, b"").unwrap();
    assert!(measure_file(&g).get("error").is_some());
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(windows)]
#[test]
fn the_scan_threads_run_at_the_lowest_priority() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_LOWEST};
    std::thread::spawn(|| {
        music_library::index::lower_thread_priority();
        // SAFETY: the pseudo handle of the calling thread is always valid.
        assert_eq!(unsafe { GetThreadPriority(GetCurrentThread()) }, THREAD_PRIORITY_LOWEST);
    })
    .join()
    .unwrap();
}
