//! T09 regression fixtures for the master stage and the `pitch` and `tune` sample edits: a fixed
//! short input, compared with a stored reference in `tests/refs` (raw little-endian f32, all of
//! the left channel then all of the right, 48 kHz; inputs peak at -20 dBFS).
//!
//! - Master: targets -14, -16 and -7 LUFS, and -7 with the mix 14 dB louder (the riddim level
//!   that clipped before the -14 cap: the mix at its own level needs more than the master gain
//!   limit for -7, so it stops at the limit and stays quieter than the target). The reference is
//!   a stored Rust output (`master_<key>.rs.f32`, written when `MUSIC_WRITE_REFS=1` is set). The
//!   master no longer gives the Python master's waveform: its limiter holds its gain for 20 ms
//!   before the release, and its bus clipper runs at 8x through a longer filter. The Python
//!   master's figures (`master.py.json`, from `editor/dsp/tools/regression_refs.py`) stay as a
//!   check that gain, limiting and clipping are still close to it.
//! - `pitch` and `tune`: Python uses Rubber Band (GPL), which Rust does not copy; its level change
//!   is stored in `pitch_rubberband.json` for the record. The reference is a stored Rust output,
//!   written when `MUSIC_WRITE_REFS=1` is set (the test then fails on purpose).

use songrender::edits::ops::{shift, Smp};
use songrender::master::{lufs, master_stage};
use std::path::PathBuf;

fn refs() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("refs")
}

fn read(name: &str) -> [Vec<f32>; 2] {
    let p = refs().join(name);
    let b = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e} (run editor/dsp/tools/regression_refs.py)", p.display()));
    let v: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let n = v.len() / 2;
    [v[..n].to_vec(), v[n..].to_vec()]
}

fn writing() -> bool {
    std::env::var("MUSIC_WRITE_REFS").is_ok_and(|v| v == "1")
}

fn energy(x: &[Vec<f32>; 2]) -> f64 {
    x.iter().flat_map(|c| c.iter()).map(|&v| (v as f64).powi(2)).sum::<f64>()
}

/// (level difference in dB, null in dB relative to the reference RMS).
fn compare(ours: &[Vec<f32>; 2], reference: &[Vec<f32>; 2]) -> (f64, f64) {
    assert_eq!(ours[0].len(), reference[0].len(), "length");
    let level = 10.0 * (energy(ours) / energy(reference)).log10();
    let diff: f64 = (0..2).flat_map(|c| ours[c].iter().zip(&reference[c]).map(|(a, b)| (*a as f64 - *b as f64).powi(2))).sum();
    (level, 10.0 * (diff.max(1e-30) / energy(reference)).log10())
}

fn json() -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(refs().join("master.py.json")).unwrap()).unwrap()
}

#[test]
fn master_matches_the_python_master_on_the_fixed_mix() {
    let mix = read("mix.f32");
    let info_py = json();
    // (target LUFS, reference key, gain on the mix, whether it stops at the master gain limit)
    for (target, key, scale, at_limit) in
        [(-14.0f64, "14", 1.0f32, false), (-16.0, "16", 1.0, false), (-7.0, "7", 1.0, true), (-7.0, "7hot", 5.0, false)]
    {
        let name = format!("master_{key}.rs.f32");
        let input: Vec<Vec<f32>> = mix.iter().map(|c| c.iter().map(|v| v * scale).collect()).collect();
        let (y, info) = master_stage([&input[0], &input[1]], target);
        if writing() {
            let b: Vec<u8> = y[0].iter().chain(y[1].iter()).flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(refs().join(&name), b).unwrap();
            println!("wrote {name}");
        }
        let (level, null) = compare(&y, &read(&name));
        let loud = lufs([&y[0], &y[1]]);
        let py = &info_py[key];
        println!(
            "target {target}: level {level:+.4} dB, null {null:.1} dB, {loud:.2} LUFS, gain {:+.2} dB (Python {}), limiter {:.2} dB (Python {}), clipped {:.3}% (Python {}), steps {} (Python {})",
            info.gain_db, py["gain_db"], info.limiter_gr_db, py["limiter_gr_db"], info.clipped_samples_pct, py["clipped_samples_pct"], info.steps, py["steps"]
        );
        assert!(level.abs() < 0.001, "target {target}: level {level:+.4} dB against the stored output");
        assert!(null < -100.0, "target {target}: null {null:.1} dB against the stored output");
        if at_limit {
            assert_eq!(info.gain_db, engine::loudness::MASTER_GAIN_MAX_DB, "target {target}: the gain isn't the limit");
            assert!(loud < target - 0.2, "target {target}: {loud:.2} LUFS reached the target");
        } else {
            assert!((loud - target).abs() <= 0.2, "target {target}: {loud:.2} LUFS");
        }
        let tp = songrender::resample::true_peak_db([&y[0], &y[1]]);
        assert!(tp <= -1.0, "target {target}: true peak {tp:.2} dBTP");
        // the hold costs a little level, which the gain search gives back: the gain is within
        // 0.7 dB of Python's and never under it, in the same number of steps
        let more = info.gain_db - py["gain_db"].as_f64().unwrap();
        assert!((0.0..=0.7).contains(&more), "target {target}: gain {more:+.2} dB against Python");
        assert!((info.limiter_gr_db - py["limiter_gr_db"].as_f64().unwrap()).abs() <= 0.3, "target {target}: limiter");
        assert_eq!(info.clip_dbfs, py["clip_dbfs"].as_f64().unwrap(), "target {target}: clip threshold");
        assert!((info.clip_over_db - py["clip_over_db"].as_f64().unwrap()).abs() <= 0.7, "target {target}: clip over");
        assert_eq!(info.steps as u64, py["steps"].as_u64().unwrap(), "target {target}: steps");
    }
    assert!(!writing(), "references written; run again without MUSIC_WRITE_REFS");
}

#[test]
fn pitch_and_tune_edits_match_their_stored_output() {
    let x = read("tone.f32");
    let src = Smp::new(x[0].clone(), x[1].clone());
    let rb: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(refs().join("pitch_rubberband.json")).unwrap()).unwrap();
    for (semis, name) in [(-5.0f64, "pitch_-5.rs.f32"), (-3.0, "pitch_-3.rs.f32"), (3.0, "pitch_3.rs.f32"), (0.5, "tune_0.5.rs.f32")] {
        let y = shift(&src, semis, 1.0).unwrap();
        let y = [y.l, y.r];
        assert_eq!(y[0].len(), x[0].len(), "{semis}: length");
        let lvl = 10.0 * (energy(&y) / energy(&x)).log10();
        let rb_lvl = rb[format!("{semis}")].as_f64().unwrap();
        println!("{semis:+} st: level against the input {lvl:+.3} dB (Rubber Band in Python {rb_lvl:+.3} dB)");
        // Signalsmith keeps the level within 0.3 dB (docs/songrender.md)
        assert!(lvl.abs() < 0.3, "{semis:+} st: level {lvl:+.3} dB");
        if writing() {
            let b: Vec<u8> = y[0].iter().chain(y[1].iter()).flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(refs().join(name), b).unwrap();
            println!("wrote {name}");
        }
        let (level, null) = compare(&y, &read(name));
        println!("{semis:+} st: against the stored Rust output level {level:+.4} dB, null {null:.1} dB");
        assert!(level.abs() < 0.001 && null < -100.0, "{semis:+} st: changed: level {level:+.4} dB, null {null:.1} dB");
    }
    assert!(!writing(), "references written; run again without MUSIC_WRITE_REFS");
}
