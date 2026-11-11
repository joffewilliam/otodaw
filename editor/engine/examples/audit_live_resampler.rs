//! Measurements of the device resampler (`engine::resample::Resampler`): its look-ahead and the
//! time it takes per second of stereo output, for the device rates a shared-mode device runs at.
//!
//!     cargo run --release -p music-engine --example audit_live_resampler

use engine::resample::Resampler;
use std::time::Instant;

fn main() {
    for to in [44100u32, 88200, 96000] {
        let mut rs = Resampler::new(48000, to);
        let mut n = 0usize;
        let mut pull = |buf: &mut [f32]| {
            for fr in buf.chunks_exact_mut(2) {
                let v = ((n.wrapping_mul(2654435761) % 10007) as f32 / 10007.0 - 0.5) * 0.5;
                fr[0] = v;
                fr[1] = -v;
                n += 1;
            }
        };
        let seconds = 60usize;
        let mut out = vec![0f32; 2 * 512];
        // warm up
        for _ in 0..200 {
            rs.process(&mut out, 2, &mut pull);
        }
        let blocks = seconds * to as usize / 512;
        let t = Instant::now();
        let mut sink = 0f32;
        for _ in 0..blocks {
            rs.process(&mut out, 2, &mut pull);
            sink += out[0];
        }
        let took = t.elapsed().as_secs_f64();
        println!(
            "48000 -> {to}: look-ahead {} frames ({:.2} ms), {:.1} us per second of stereo output ({:.3}% of one core) [{sink:.1}]",
            rs.lookahead(),
            rs.lookahead() as f64 / 48.0,
            took * 1e6 / seconds as f64,
            took * 100.0 / seconds as f64
        );
    }
}
