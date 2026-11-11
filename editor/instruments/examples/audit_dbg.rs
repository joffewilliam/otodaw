//! Audit: harmonics of the synth's sine against oscillator level, Gain and filter type.
#[path = "audit_common/mod.rs"]
mod common;
use common::*;
use engine::Device;
use instruments::synth::p;
use instruments::Synth;

fn main() {
    let sr = 48000.0;
    let n = 1 << 16;
    for ftype in [5.0, 0.0, 1.0] {
        for level in [1.0, 0.8, 0.4, 0.1] {
            for gain in [0.0, -6.0, -18.0] {
                let mut s = Synth::new();
                s.set_param(p::F1_TYPE, ftype);
                s.set_param(p::GAIN, gain);
                s.set_param(p::osc(0, p::LEVEL), level);
                s.set_param(p::osc(0, p::RANDOM), 0.0);
                s.set_param(p::osc(0, p::SHAPE), 0.0);
                // 46.875 Hz * 21 = 984.375 Hz: whole bins, so harmonics do not leak
                s.set_param(p::TUNE, 12.0 * (984.375f64 / 880.0).log2());
                let x = render(&mut s, sr, 24000 + n, &[on(0, 81, 1)]).0;
                let sp = spectrum(&x[24000..]);
                let bin = |k: usize| sp[(984.375 * k as f64 / sr * n as f64).round() as usize];
                let f = bin(1);
                println!("filter type {ftype}, osc level {level}, Gain {gain} dB: fundamental {:.1} dBFS, 2nd {:.1} dBc, 3rd {:.1} dBc, 5th {:.1} dBc", db(f), db(bin(2) / f), db(bin(3) / f), db(bin(5) / f));
            }
        }
    }
}
