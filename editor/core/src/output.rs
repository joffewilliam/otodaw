//! What the sound device's callback does with the player's audio: the song, the browser preview on
//! top, the output gain, then conversion to the device's rate and channels. The app's callback
//! (src-tauri/src/audio.rs) and the tests (tests/live_output.rs) both run this, so a test hears
//! what the device gets.

use crate::browser::preview::PreviewMixer;
use crate::engine::SR;
use crate::resample::Resampler;
use std::sync::atomic::{AtomicU32, Ordering};

/// The listening level, a gain as f32 bits: what the master volume slider sets. It is for the
/// listener's ears only; the song and the renders don't have it, and the test taps see the audio
/// before it.
static LISTEN: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0

/// Quietest slider position in dB; at or below it the gain is zero.
pub const LISTEN_MIN_DB: f32 = -60.0;
/// Loudest slider position in dB.
pub const LISTEN_MAX_DB: f32 = 6.0;

/// The gain for a listening level in dB: 0 at or below `LISTEN_MIN_DB`, `LISTEN_MAX_DB` at most.
pub fn listen_gain_of(db: f32) -> f32 {
    if db.is_nan() || db <= LISTEN_MIN_DB {
        return 0.0;
    }
    10f32.powf(db.min(LISTEN_MAX_DB) / 20.0)
}

/// Set the listening level in dB.
pub fn set_listen_db(db: f32) {
    LISTEN.store(listen_gain_of(db).to_bits(), Ordering::Relaxed);
}

fn listen_gain() -> f32 {
    f32::from_bits(LISTEN.load(Ordering::Relaxed))
}

/// Scale interleaved stereo from gain `*cur` to `target` across the buffer (a straight ramp, so a
/// slider drag makes no clicks), then keep it inside full scale. `*cur` ends at `target`.
fn apply_listen(buf: &mut [f32], cur: &mut f32, target: f32) {
    if *cur == 1.0 && target == 1.0 {
        return;
    }
    let frames = buf.len() / 2;
    let step = if frames > 0 && *cur != target { (target - *cur) / frames as f32 } else { 0.0 };
    let mut g = *cur;
    for f in buf.chunks_exact_mut(2) {
        g += step;
        f[0] = (f[0] * g).clamp(-1.0, 1.0);
        f[1] = (f[1] * g).clamp(-1.0, 1.0);
    }
    *cur = target;
}

/// Frames of 48 kHz stereo filled at a time when the device needs no rate conversion but has more
/// than two channels.
const SPLIT: usize = 4096;

pub struct Output {
    ch: usize,
    gain: f32,
    /// The listening gain the last buffer ended at.
    listen: f32,
    rs: Option<Resampler>,
    tmp: Vec<f32>,
}

impl Output {
    /// For a device at `rate` with `ch` channels (at least 1). `gain` scales everything played.
    pub fn new(rate: u32, ch: usize, gain: f32) -> Output {
        let ch = ch.max(1);
        Output { ch, gain, listen: listen_gain(), rs: (rate != SR).then(|| Resampler::new(SR, rate)), tmp: vec![0f32; 2 * SPLIT] }
    }

    /// Fill one device buffer (`data`, interleaved, the device's channels at its rate).
    ///
    /// `song` fills interleaved 48 kHz stereo with the song's player (the mixer port); the
    /// preview is mixed on top and the gain applied. `tap` sees that 48 kHz stereo, block by
    /// block, before conversion. A mono device gets the mean of left and right; channels past the
    /// second get silence.
    pub fn fill(&mut self, data: &mut [f32], song: &mut impl FnMut(&mut [f32]), preview: &mut PreviewMixer, tap: &mut impl FnMut(&[f32])) {
        let gain = self.gain;
        let target = listen_gain();
        let mut cur = self.listen;
        {
            let mut pull = |buf: &mut [f32]| {
                song(buf);
                preview.mix(buf);
                if gain != 1.0 {
                    buf.iter_mut().for_each(|x| *x *= gain);
                }
                tap(buf);
                apply_listen(buf, &mut cur, target);
            };
            self.convert(data, &mut pull);
        }
        self.listen = cur;
    }

    /// `pull` fills 48 kHz stereo; `data` gets it at the device's rate and channels.
    fn convert(&mut self, data: &mut [f32], pull: &mut impl FnMut(&mut [f32])) {
        let ch = self.ch;
        if let Some(rs) = self.rs.as_mut() {
            rs.process(data, ch, pull);
            return;
        }
        if ch == 2 {
            pull(data);
            return;
        }
        let frames = data.len() / ch;
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(SPLIT);
            pull(&mut self.tmp[..2 * n]);
            for i in 0..n {
                let f = &mut data[(done + i) * ch..(done + i + 1) * ch];
                let (l, r) = (self.tmp[2 * i], self.tmp[2 * i + 1]);
                if ch == 1 {
                    f[0] = 0.5 * (l + r);
                } else {
                    f.fill(0.0);
                    f[0] = l;
                    f[1] = r;
                }
            }
            done += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listening_gain_follows_the_slider_in_db() {
        assert_eq!(listen_gain_of(0.0), 1.0);
        assert!((listen_gain_of(-6.0) - 0.501_187).abs() < 1e-5);
        assert!((listen_gain_of(6.0) - 1.995_262).abs() < 1e-5);
        assert_eq!(listen_gain_of(20.0), listen_gain_of(LISTEN_MAX_DB), "no louder than the top");
        assert_eq!(listen_gain_of(LISTEN_MIN_DB), 0.0);
        assert_eq!(listen_gain_of(f32::NEG_INFINITY), 0.0);
        assert_eq!(listen_gain_of(f32::NAN), 0.0);
    }

    #[test]
    fn full_level_leaves_the_audio_alone() {
        let mut b = vec![0.25, -0.5, 1.0, -1.0];
        let mut cur = 1.0;
        apply_listen(&mut b, &mut cur, 1.0);
        assert_eq!(b, vec![0.25, -0.5, 1.0, -1.0]);
    }

    #[test]
    fn a_steady_gain_scales_both_channels() {
        let mut b = vec![0.5, -0.5, 0.25, -0.25];
        let mut cur = 0.5;
        apply_listen(&mut b, &mut cur, 0.5);
        assert_eq!(b, vec![0.25, -0.25, 0.125, -0.125]);
        assert_eq!(cur, 0.5);
    }

    #[test]
    fn a_change_ramps_across_the_buffer_and_lands_on_the_target() {
        let mut b = vec![1.0; 8]; // 4 frames
        let mut cur = 1.0;
        apply_listen(&mut b, &mut cur, 0.0);
        let left: Vec<f32> = b.iter().step_by(2).copied().collect();
        assert!(left.windows(2).all(|w| w[1] < w[0]), "{left:?}");
        assert!(left[3].abs() < 1e-6, "the last frame reaches the target: {left:?}");
        assert_eq!(b[0], b[1], "both channels get the same gain");
        assert_eq!(cur, 0.0);
    }

    #[test]
    fn a_boost_stays_inside_full_scale() {
        let mut b = vec![0.9, -0.9];
        let mut cur = 2.0;
        apply_listen(&mut b, &mut cur, 2.0);
        assert_eq!(b, vec![1.0, -1.0]);
    }
}
