//! The reverb against the Python reverb (`tools/music/daw/fx.py`, Pedalboard's Freeverb with the wet gain
//! fx.py applies). The numbers below were printed by `tools/reverb_golden.py` from the Python effect; see the
//! script for how each is measured. The last window of the third impulse (-90 dB) is the constant residue
//! that Pedalboard's reverb leaves after the tail (see `undenormalise` in `src/reverb.rs`). The other reverb
//! tests (pre-delay, width, stability, tail, damping) are in `time_fx.rs`.

use dsp::testutil::*;
use engine::device::Device;

const SR: f64 = 48000.0;

fn build(spec: &str) -> Box<dyn Device> {
    let mut d = dsp::spec::parse(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
    d.prepare(SR, 4096);
    d
}

/// 0.5 on the left input at frame 0, nothing else.
fn left_impulse(n: usize) -> [Vec<f32>; 2] {
    let mut x = silence(n);
    x[0][0] = 0.5;
    x
}

type Golden = (&'static str, [(usize, f32, f32); 10], [f64; 4], [f64; 4]);

#[rustfmt::skip]
const IMPULSE: [Golden; 3] = [
    ("reverb size=50% damping=50% wet=100%", [(1693, 4.102049e-03, 0.000000e+00), (1700, -2.303899e-04, 0.000000e+00), (2173, 1.545621e-04, 1.916051e-04), (2500, 2.072406e-04, 1.517174e-04), (3000, -2.717205e-04, 7.471773e-04), (4000, 7.088151e-04, 2.682327e-03), (7000, 8.620888e-04, -1.878760e-03), (12000, -7.907239e-04, 9.517381e-05), (20000, -2.669278e-04, 4.242315e-05), (30000, 4.656652e-05, -2.583937e-05)], [-16.40, -28.42, -41.23, -65.25], [-16.21, -27.99, -40.86, -64.14]),
    ("reverb size=85% damping=20% width=30% wet=100% lowcut=300Hz highcut=5kHz", [(1693, 1.515617e-03, 8.161016e-04), (1700, -1.579375e-04, -8.504326e-05), (2173, 1.702021e-04, 1.979037e-04), (2500, 3.232622e-04, 2.049824e-04), (3000, 2.634405e-04, 5.088659e-04), (4000, 1.827060e-03, 2.240473e-03), (7000, 1.489003e-04, -6.871074e-04), (12000, -8.911798e-04, -4.165845e-04), (20000, -5.277539e-04, -3.325483e-04), (30000, 4.652673e-05, 3.618476e-05)], [-19.51, -23.39, -27.39, -36.44], [-19.45, -23.30, -27.28, -36.28]),
    ("reverb size=10% damping=100% wet=100% predelay=20ms", [(1693, 0.0, 0.0), (1700, 0.0, 0.0), (2173, 4.234077e-03, 0.0), (2500, 1.922187e-04, 1.155355e-05), (3000, 5.903798e-04, 2.312412e-04), (4000, 2.795916e-03, 2.115458e-03), (7000, -3.118500e-04, -5.414847e-04), (12000, -4.120978e-04, -3.289676e-04), (20000, 3.501172e-05, 3.327762e-05), (30000, -6.627863e-06, 2.053255e-06)], [-18.02, -38.66, -61.21, -90.30], [-17.77, -38.26, -60.25, -90.18]),
];

/// Energy of `x[a..b]` in dB.
fn window_db(x: &[f32], from: f64, to: f64) -> f64 {
    let seg = &x[(from * SR) as usize..(to * SR) as usize];
    10.0 * seg.iter().map(|&v| (v as f64).powi(2)).sum::<f64>().max(1e-30).log10()
}

#[test]
fn impulse_response_matches_the_python_reverb() {
    for (spec, points, left, right) in IMPULSE {
        let mut d = build(spec);
        let y = run(d.as_mut(), &left_impulse(SR as usize * 4), SR);
        for (i, l, r) in points {
            assert!((y[0][i] - l).abs() < 2e-6 + l.abs() * 0.01, "{spec}: left sample {i}: {} against {l}", y[0][i]);
            assert!((y[1][i] - r).abs() < 2e-6 + r.abs() * 0.01, "{spec}: right sample {i}: {} against {r}", y[1][i]);
        }
        for (k, (a, b)) in [(0.0, 0.25), (0.25, 0.5), (0.5, 1.0), (1.0, 3.0)].into_iter().enumerate() {
            let (gl, gr) = (window_db(&y[0], a, b), window_db(&y[1], a, b));
            println!("{spec}: window {k}: left {gl:.2} ({}), right {gr:.2} ({})", left[k], right[k]);
            assert!((gl - left[k]).abs() < 0.1, "{spec}: left window {k}: {gl} against {}", left[k]);
            assert!((gr - right[k]).abs() < 0.1, "{spec}: right window {k}: {gr} against {}", right[k]);
        }
    }
}

/// (size, decay time in s): Schroeder integral of both channels, T20 x 3, damping 20%.
const DECAY: [(f64, f64); 5] = [(0.05, 0.589), (0.3, 0.804), (0.5, 1.100), (0.7, 1.708), (0.85, 2.911)];

#[test]
fn decay_time_matches_the_python_reverb() {
    for (size, want) in DECAY {
        let mut d = build(&format!("reverb size={}% damping=20% wet=100% lowcut=80Hz highcut=20kHz", size * 100.0));
        let n = SR as usize * 12;
        let y = run(d.as_mut(), &left_impulse(n), SR);
        let e: Vec<f64> = y[0].iter().zip(&y[1]).map(|(a, b)| (*a as f64).powi(2) + (*b as f64).powi(2)).collect();
        let mut sch = vec![0.0; n];
        let mut acc = 0.0;
        for i in (0..n).rev() {
            acc += e[i];
            sch[i] = acc;
        }
        let at = |db_: f64| sch.iter().position(|&v| 10.0 * (v / sch[0]).log10() < db_).unwrap() as f64 / SR;
        let t = (at(-25.0) - at(-5.0)) * 3.0;
        println!("reverb size {size}: decay {t:.3} s (Python {want:.3} s)");
        assert!((t - want).abs() < want * 0.03, "size {size}: {t} against {want}");
    }
}

/// (size, damping, dB): output power of white noise through the wet path (`wet` 100%) against the input
/// power, 2 s to 10 s of 10 s of noise.
const NOISE_GAIN: [(f64, f64, f64); 4] = [(0.5, 0.5, -4.69), (0.05, 0.2, -5.19), (0.85, 1.0, -6.47), (0.85, 0.2, -3.22)];

#[test]
fn wet_level_for_noise_matches_the_python_reverb() {
    let x = noise(0.1, 4, SR as usize * 10);
    for (size, damping, want) in NOISE_GAIN {
        let mut d = build(&format!("reverb size={}% damping={}% wet=100% lowcut=80Hz highcut=20kHz", size * 100.0, damping * 100.0));
        let y = run(d.as_mut(), &x, SR);
        let from = SR as usize * 2;
        let power = |s: &[Vec<f32>; 2]| s.iter().flat_map(|c| c[from..].iter()).map(|&v| (v as f64).powi(2)).sum::<f64>();
        let g = 10.0 * (power(&y) / power(&x)).log10();
        println!("reverb size {size} damping {damping}: wet power {g:+.2} dB re input (Python {want:+.2})");
        assert!((g - want).abs() < 0.3, "size {size} damping {damping}: {g} against {want}");
    }
}
