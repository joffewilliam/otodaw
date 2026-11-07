//! What the sound device's callback does with the player's audio: the song, the browser preview on
//! top, the output gain, then conversion to the device's rate and channels. The app's callback
//! (src-tauri/src/audio.rs) and the tests (tests/live_output.rs) both run this, so a test hears
//! what the device gets.

use crate::browser::preview::PreviewMixer;
use crate::engine::SR;
use crate::resample::Resampler;

/// Frames of 48 kHz stereo filled at a time when the device needs no rate conversion but has more
/// than two channels.
const SPLIT: usize = 4096;

pub struct Output {
    ch: usize,
    gain: f32,
    rs: Option<Resampler>,
    tmp: Vec<f32>,
}

impl Output {
    /// For a device at `rate` with `ch` channels (at least 1). `gain` scales everything played.
    pub fn new(rate: u32, ch: usize, gain: f32) -> Output {
        let ch = ch.max(1);
        Output { ch, gain, rs: (rate != SR).then(|| Resampler::new(SR, rate)), tmp: vec![0f32; 2 * SPLIT] }
    }

    /// Fill one device buffer (`data`, interleaved, the device's channels at its rate).
    ///
    /// `song` fills interleaved 48 kHz stereo with the song's player (the mixer port); the
    /// preview is mixed on top and the gain applied. `tap` sees that 48 kHz stereo, block by
    /// block, before conversion. A mono device gets the mean of left and right; channels past the
    /// second get silence.
    pub fn fill(&mut self, data: &mut [f32], song: &mut impl FnMut(&mut [f32]), preview: &mut PreviewMixer, tap: &mut impl FnMut(&[f32])) {
        let gain = self.gain;
        let mut pull = |buf: &mut [f32]| {
            song(buf);
            preview.mix(buf);
            if gain != 1.0 {
                buf.iter_mut().for_each(|x| *x *= gain);
            }
            tap(buf);
        };
        let ch = self.ch;
        if let Some(rs) = self.rs.as_mut() {
            rs.process(data, ch, &mut pull);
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
