//! T09 regression fixtures: a fixed short input through `reverb`, `ott` and `pitch` (with its
//! `formant` value), compared with a stored reference in `tests/refs`.
//!
//! - `reverb`: the reference is the Python effect (fx.py, Pedalboard's Freeverb), written by
//!   `tools/regression_refs.py`. The waveforms match: level 0.00 dB, null -70 dB or lower.
//! - `ott`: the Python effect differs by design (causal crossovers against its zero-phase split,
//!   docs/dsp.md), so the test checks the level against Python within the documented spread and
//!   the waveform against a stored Rust output (`*.rs.f32`).
//! - `pitch`: no Python effect. The reference is a stored Rust output.
//!
//! Rust references are written by the test when `MUSIC_WRITE_REFS=1` is set (then the test fails
//! on purpose, so a run that writes them never passes by accident). Files are raw little-endian
//! f32, all of the left channel and then all of the right, 48 kHz; every input peaks at -20 dBFS.

use dsp::testutil::*;
use engine::device::Device;
use std::path::PathBuf;

const SR: f64 = 48000.0;

fn refs() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("refs")
}

fn read(name: &str) -> [Vec<f32>; 2] {
    let p = refs().join(name);
    let b = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e} (run tools/regression_refs.py)", p.display()));
    let v: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let n = v.len() / 2;
    [v[..n].to_vec(), v[n..].to_vec()]
}

fn write(name: &str, x: &[Vec<f32>; 2]) {
    let b: Vec<u8> = x[0].iter().chain(x[1].iter()).flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(refs().join(name), b).unwrap();
}

fn writing() -> bool {
    std::env::var("MUSIC_WRITE_REFS").is_ok_and(|v| v == "1")
}

fn energy(x: &[Vec<f32>; 2]) -> f64 {
    x.iter().flat_map(|c| c.iter()).map(|&v| (v as f64).powi(2)).sum::<f64>()
}

/// (level of `ours` minus level of `reference` in dB, null in dB: RMS of the difference relative
/// to the reference RMS, as compare_pedalboard.py measures it).
fn compare(ours: &[Vec<f32>; 2], reference: &[Vec<f32>; 2]) -> (f64, f64) {
    assert_eq!(ours[0].len(), reference[0].len(), "length");
    let level = 10.0 * (energy(ours) / energy(reference)).log10();
    let diff: f64 = (0..2).flat_map(|c| ours[c].iter().zip(&reference[c]).map(|(a, b)| (*a as f64 - *b as f64).powi(2))).sum();
    let null = 10.0 * (diff.max(1e-30) / energy(reference)).log10();
    (level, null)
}

fn render(spec: &str, x: &[Vec<f32>; 2], block: usize) -> [Vec<f32>; 2] {
    let mut d = dsp::spec::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
    d.prepare(SR, 4096);
    run_with(d.as_mut(), x, SR, &Run { block, ..Run::default() })
}

fn render_dev(mut d: Box<dyn Device>, x: &[Vec<f32>; 2], block: usize) -> [Vec<f32>; 2] {
    d.prepare(SR, 4096);
    run_with(d.as_mut(), x, SR, &Run { block, ..Run::default() })
}

/// The stored Rust output `name`. With MUSIC_WRITE_REFS=1, `y` is written as it first (the test
/// then fails at its end through `not_writing`).
fn rust_ref(name: &str, y: &[Vec<f32>; 2]) -> [Vec<f32>; 2] {
    if writing() {
        write(name, y);
        println!("wrote {name}");
    }
    read(name)
}

fn not_writing() {
    assert!(!writing(), "references written; run again without MUSIC_WRITE_REFS");
}

// ------------------------------------------------------------------------------------- reverb

#[test]
fn reverb_matches_the_python_reverb_on_the_fixed_input() {
    let x = read("hits.f32");
    // (spec, file, largest level difference in dB, highest null in dB). The second setting has
    // width 30%, between two points of the wet gain table (width steps of 0.125, docs/dsp.md), so
    // its wet gain is interpolated: -0.012 dB against Python, which is all of its -57.5 dB null.
    for (spec, file, max_level, max_null) in [
        ("reverb size=60% wet=25%", "reverb_a.py.f32", 0.005, -110.0),
        ("reverb size=85% damping=20% width=30% wet=100% lowcut=300Hz highcut=5kHz", "reverb_b.py.f32", 0.02, -55.0),
    ] {
        let want = read(file);
        for block in [32, 256, 1000] {
            let y = render(spec, &x, block);
            let (level, null) = compare(&y, &want);
            println!("{spec}, blocks of {block}: level {level:+.3} dB, null {null:.1} dB");
            assert!(level.abs() < max_level, "{spec}: level {level:+.3} dB against Python");
            assert!(null < max_null, "{spec}: null {null:.1} dB against Python");
        }
    }
}

// ---------------------------------------------------------------------------------------- ott

#[test]
fn ott_level_follows_python_and_the_waveform_stays_put() {
    let x = read("hits.f32");
    // ours minus Python: the documented level spread on the drum loop and bass note is +0.07 to
    // +0.62 dB (docs/dsp.md)
    for (spec, py, rs) in [("ott 50%", "ott_a.py.f32", "ott_a.rs.f32"), ("ott 100%", "ott_b.py.f32", "ott_b.rs.f32")] {
        let y = render(spec, &x, 256);
        let (level, null) = compare(&y, &read(py));
        println!("{spec}: against Python level {level:+.3} dB, null {null:.1} dB");
        assert!(level.abs() < 0.7, "{spec}: level {level:+.3} dB against Python (documented spread up to +0.62)");
        let stored = rust_ref(rs, &y);
        for block in [32, 256, 1000] {
            let y = render(spec, &x, block);
            let (level, null) = compare(&y, &stored);
            println!("{spec}, blocks of {block}: against the stored Rust output level {level:+.4} dB, null {null:.1} dB");
            assert!(level.abs() < 0.001 && null < -100.0, "{spec}: changed: level {level:+.4} dB, null {null:.1} dB");
        }
    }
    not_writing();
}

// -------------------------------------------------------------------------------------- pitch

/// A 0.5 s pulse train at 110 Hz through one resonance at 1 kHz (a one-formant vowel), peak
/// -20 dBFS. The harmonics sit every 110 Hz, so the strongest one shows where the formant is.
fn vowel(n: usize) -> [Vec<f32>; 2] {
    let period = SR / 110.0;
    let mut src = vec![0f64; n];
    let mut next = 0.0f64;
    while (next as usize) < n {
        src[next as usize] = 1.0;
        next += period;
    }
    // two-pole resonator at 1 kHz, bandwidth 120 Hz
    let (f, bw) = (1000.0, 120.0);
    let r = (-std::f64::consts::PI * bw / SR).exp();
    let a1 = -2.0 * r * (2.0 * std::f64::consts::PI * f / SR).cos();
    let a2 = r * r;
    let (mut y1, mut y2) = (0.0, 0.0);
    let mut y: Vec<f64> = src
        .iter()
        .map(|&v| {
            let o = v - a1 * y1 - a2 * y2;
            y2 = y1;
            y1 = o;
            o
        })
        .collect();
    let pk = y.iter().fold(0f64, |m, v| m.max(v.abs()));
    y.iter_mut().for_each(|v| *v *= 0.1 / pk);
    let v: Vec<f32> = y.iter().map(|&v| v as f32).collect();
    [v.clone(), v]
}

/// Amplitude of each harmonic of 110 Hz (1 to 40) in the steady part of `x`.
fn harmonics(x: &[f32], from: usize, len: usize) -> Vec<f64> {
    let seg = &x[from..from + len];
    (1..=40).map(|k| tone_amp(seg, 110.0 * k as f64, SR)).collect()
}

/// Spectral centroid of the harmonic amplitudes, Hz: where the formant sits.
fn formant_hz(h: &[f64]) -> f64 {
    let w: f64 = h.iter().map(|a| a * a).sum();
    h.iter().enumerate().map(|(i, a)| 110.0 * (i + 1) as f64 * a * a).sum::<f64>() / w
}

#[test]
fn pitch_formant_moves_the_formant_and_keeps_the_pitch() {
    let n = SR as usize * 2;
    let x = vowel(n);
    // the steady middle, past the shifter's latency
    let (from, len) = (SR as usize, SR as usize / 2);
    let f0 = formant_hz(&harmonics(&x[0], from, len));
    println!("input formant {f0:.0} Hz");
    assert!((f0 - 1000.0).abs() < 60.0, "{f0}");
    // (formant_base, how close the moved formant must be to the asked shift, in semitones):
    // 110 Hz is the tone's own pitch; the default (150 Hz) smooths a little wider and moves the
    // formant a little less
    for (base, within_st) in [(Some(110.0), 0.6), (None, 1.6)] {
        for st in [-5.0f64, 5.0] {
            let mut p = vec![("semitones", 0.0), ("formant", st)];
            if let Some(b) = base {
                p.push(("formant_base", b));
            }
            let y = render_dev(dsp::make("pitch", &p).unwrap(), &x, 256);
            assert!(all_finite(&y));
            let h = harmonics(&y[0], from, len);
            let moved = 12.0 * (formant_hz(&h) / f0).log2();
            println!("formant_base {base:?}, formant {st:+} st: the formant moved {moved:+.2} st");
            assert!((moved - st).abs() < within_st, "formant_base {base:?}, formant {st:+} st: moved {moved:+.2} st");
            // the pitch stays: the energy is on the harmonics of 110 Hz, not between them
            let on: f64 = h.iter().map(|a| a * a).sum();
            let off: f64 = (1..=40).map(|k| tone_amp(&y[0][from..from + len], 110.0 * (k as f64 + 0.5), SR).powi(2)).sum();
            assert!(on > 30.0 * off, "formant {st:+} st: energy between the harmonics ({:.1} dB)", 10.0 * (off / on).log10());
        }
    }
    // the stretcher's own pitch guess (formant_base 0) is why the parameter exists: it moves this
    // formant by under a semitone when 5 are asked
    let y = render_dev(dsp::make("pitch", &[("formant", 5.0), ("formant_base", 0.0)]).unwrap(), &x, 256);
    let moved = 12.0 * (formant_hz(&harmonics(&y[0], from, len)) / f0).log2();
    println!("formant_base 0, formant +5 st: the formant moved {moved:+.2} st");
    assert!(moved < 1.0, "{moved}");
}

#[test]
fn pitch_shift_with_formant_matches_its_stored_output() {
    let x = vowel(SR as usize);
    for (name, params) in [
        ("pitch_up3.rs.f32", vec![("semitones", 3.0), ("formant", 0.0)]),
        ("pitch_down5_comp.rs.f32", vec![("semitones", -5.0), ("formant", 0.0), ("formant_comp", 1.0)]),
        ("pitch_formant4.rs.f32", vec![("semitones", 0.0), ("formant", 4.0)]),
    ] {
        let y = render_dev(dsp::make("pitch", &params).unwrap(), &x, 256);
        let lvl = 10.0 * (energy(&y) / energy(&x)).log10();
        println!("{name}: level against the input {lvl:+.2} dB");
        let stored = rust_ref(name, &y);
        for block in [32, 256, 1000] {
            let y = render_dev(dsp::make("pitch", &params).unwrap(), &x, block);
            let (level, null) = compare(&y, &stored);
            println!("{name}, blocks of {block}: level {level:+.4} dB, null {null:.1} dB");
            assert!(level.abs() < 0.001 && null < -100.0, "{name}: changed: level {level:+.4} dB, null {null:.1} dB");
        }
    }
    not_writing();
}

// ------------------------------------------------------------------ basic effects (T10)

/// `render`, with the effect's latency taken out as `examples/render.rs` does: the input gets
/// `latency` frames of silence at its end and the output starts `latency` frames in.
fn render_aligned(spec: &str, x: &[Vec<f32>; 2], block: usize) -> [Vec<f32>; 2] {
    let mut d = dsp::spec::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
    d.prepare(SR, 4096);
    let lat = d.latency() as usize;
    let n = x[0].len();
    let mut xp = x.clone();
    xp.iter_mut().for_each(|c| c.extend(std::iter::repeat(0.0).take(lat)));
    let y = run_with(d.as_mut(), &xp, SR, &Run { block, ..Run::default() });
    [y[0][lat..lat + n].to_vec(), y[1][lat..lat + n].to_vec()]
}

/// Energy of the mid ((L+R)/2) and of the side ((L-R)/2) signal, in dB.
fn mid_side_db(x: &[Vec<f32>; 2]) -> (f64, f64) {
    let m: f64 = x[0].iter().zip(&x[1]).map(|(l, r)| ((*l as f64 + *r as f64) / 2.0).powi(2)).sum();
    let s: f64 = x[0].iter().zip(&x[1]).map(|(l, r)| ((*l as f64 - *r as f64) / 2.0).powi(2)).sum();
    (10.0 * m.max(1e-30).log10(), 10.0 * s.max(1e-30).log10())
}

/// Each row: spec, Python reference, stored Rust output (empty when the waveform matches Python
/// closely enough to test against Python alone), largest level difference in dB, highest null in
/// dB. The limits sit a little beyond the measured values (printed by the test); the
/// "differs" rows are the documented differences of docs/dsp.md.
struct Row(&'static str, &'static str, &'static str, f64, f64);

const BASIC: [Row; 19] = [
    // biquads in f64 against Pedalboard's f32 filters: the 80 Hz cut cascade shows the f32 noise
    Row("eq lowcut 80Hz slope=24", "eq_a.py.f32", "", 0.001, -95.0),
    // differs: the eq's shapes follow the analog curve to the top of the band (`biquad::matched`);
    // the Python eq is RBJ, which squashes the curve towards 24 kHz. The bell at 3 kHz differs by
    // a few hundredths of a dB above 10 kHz, the shelf at 8 kHz by up to about 1 dB near 20 kHz.
    Row("eq bell 3kHz 3dB q=2", "eq_b.py.f32", "eq_b.rs.f32", 0.02, -50.0),
    Row("eq highshelf 8kHz -6dB", "eq_c.py.f32", "eq_c.rs.f32", 0.2, -25.0),
    // 1 ms look-ahead and a 32-frame peak against the Python effect's 32-frame blocks
    Row("comp", "comp_a.py.f32", "", 0.01, -70.0),
    // 10:1, the ratio where a lower-reading detector shows most (it was +0.84 dB, null -17.8 dB,
    // with a 1 ms peak follower and a start at no gain reduction). What is left is the Python
    // gain moving once per 32 frames against ours moving every frame: about -0.08 dB, null -32 dB
    // with the 1 ms attack, -0.06 dB and -40 dB with 10 ms (that one was +1.55 dB, null -10.3 dB).
    Row("comp threshold=-30dB ratio=10x attack=1ms release=50ms knee=0dB makeup=3dB", "comp_b.py.f32", "comp_b.rs.f32", 0.12, -30.0),
    Row("comp threshold=-30dB ratio=10x attack=10ms release=100ms", "comp_c.py.f32", "", 0.08, -39.0),
    // differs: 16 times oversampling (the clip's hard part in antiderivative form) against the
    // Python effects' 2x oversampling, with different halfband filters. Almost all of the
    // difference is between 20 and 24 kHz, where the filters' transition bands differ; below
    // 20 kHz each band differs by -53 dB or less. (The null was -45 to -53 dB with ours at 4x
    // and 2x.) The level still matches.
    Row("clip 24dB", "clip_a.py.f32", "clip_a.rs.f32", 0.03, -33.0),
    Row("clip 24dB soft=50%", "clip_b.py.f32", "clip_b.rs.f32", 0.03, -33.0),
    Row("sat 6dB", "sat_a.py.f32", "sat_a.rs.f32", 0.03, -33.0),
    Row("sat 18dB mix=50%", "sat_b.py.f32", "sat_b.rs.f32", 0.03, -39.0),
    Row("drive 12dB", "drive_a.py.f32", "drive_a.rs.f32", 0.03, -33.0),
    // differs: a causal allpass crossover against the Python zero-phase filter; the mid and the
    // side keep their level (checked below)
    Row("width 1.3", "width_a.py.f32", "width_a.rs.f32", 0.01, 4.5),
    Row("width 0", "width_b.py.f32", "width_b.rs.f32", 0.01, 6.0),
    // differs: sample by sample against the Python gate's decision per 32 frames
    Row("gate -35dB", "gate_a.py.f32", "gate_a.rs.f32", 0.07, -28.0),
    Row("gate -25dB", "gate_b.py.f32", "gate_b.rs.f32", 0.08, -27.0),
    Row("crush 8", "crush_a.py.f32", "", 0.001, -120.0),
    Row("crush 12 rate=12kHz", "crush_b.py.f32", "", 0.001, -120.0),
    Row("gain 6dB", "gain_a.py.f32", "", 0.001, -120.0),
    Row("gain -3dB", "gain_b.py.f32", "", 0.001, -120.0),
];

#[test]
fn basic_effects_match_the_python_effects_on_the_fixed_input() {
    let x = read("hits.f32");
    for Row(spec, py, rs, max_level, max_null) in BASIC {
        let want = read(py);
        let first = render_aligned(spec, &x, 256);
        let stored = if rs.is_empty() { None } else { Some(rust_ref(rs, &first)) };
        for block in [32, 256, 1000] {
            let y = render_aligned(spec, &x, block);
            let (level, null) = compare(&y, &want);
            println!("{spec}, blocks of {block}: level {level:+.4} dB, null {null:.1} dB against Python");
            assert!(level.abs() < max_level, "{spec}: level {level:+.4} dB against Python (limit {max_level})");
            assert!(null < max_null, "{spec}: null {null:.1} dB against Python (limit {max_null})");
            if let Some(st) = &stored {
                let (level, null) = compare(&y, st);
                println!("{spec}, blocks of {block}: against the stored Rust output level {level:+.4} dB, null {null:.1} dB");
                assert!(level.abs() < 0.001 && null < -100.0, "{spec}: changed: level {level:+.4} dB, null {null:.1} dB");
            }
        }
    }
    not_writing();
}

#[test]
fn width_keeps_the_mid_and_side_level_of_the_python_width() {
    let x = read("hits.f32");
    // (spec, file, most the mid or side level may differ from Python, dB)
    for (spec, py, max_db) in [("width 1.3", "width_a.py.f32", 0.03), ("width 0", "width_b.py.f32", 0.03)] {
        let (pm, ps) = mid_side_db(&read(py));
        let (m, s) = mid_side_db(&render_aligned(spec, &x, 256));
        println!("{spec}: mid {:+.4} dB, side {:+.4} dB against Python (Python side {ps:.1} dB below its mid by {:.1})", m - pm, s - ps, pm - ps);
        assert!((m - pm).abs() < max_db, "{spec}: mid {:+.4} dB", m - pm);
        if pm - ps < 100.0 {
            assert!((s - ps).abs() < max_db, "{spec}: side {:+.4} dB", s - ps);
        } else {
            // a mono result: both sides have no side signal to speak of
            assert!(s < m - 100.0, "{spec}: side {s:.1} dB against mid {m:.1} dB");
        }
    }
}
