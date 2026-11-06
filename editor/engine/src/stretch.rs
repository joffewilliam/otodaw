//! Time stretch and pitch shift of a whole sample, through Signalsmith Stretch (MIT, vendored in
//! `vendor/signalsmith`). Runs when a graph is built, never on the audio thread: a clip that is
//! stretched or pitched plays a new `AudioData` made here, so playback and offline render read
//! the same samples.

use crate::clip::AudioData;
use std::os::raw::{c_float, c_int};
use std::sync::Arc;

#[repr(C)]
struct RawStretch {
    _p: [u8; 0],
}

extern "C" {
    fn engine_stretch_new(channels: c_int, sample_rate: c_float) -> *mut RawStretch;
    fn engine_stretch_free(h: *mut RawStretch);
    fn engine_stretch_transpose(h: *mut RawStretch, factor: c_float);
    fn engine_stretch_output_latency(h: *mut RawStretch) -> c_int;
    fn engine_stretch_exact(h: *mut RawStretch, inp: *const *const f32, in_frames: c_int, out: *const *mut f32, out_frames: c_int) -> c_int;
}

struct Handle(*mut RawStretch);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { engine_stretch_free(self.0) }
    }
}

/// Stretch `src` to `ratio` times its length (2.0 = twice as long, half speed) and shift its
/// pitch by `semitones`, keeping the other one unchanged. ratio 1 and 0 semitones return a copy.
pub fn stretch(src: &AudioData, ratio: f64, semitones: f64, sample_rate: f64) -> Result<Arc<AudioData>, String> {
    if !(ratio.is_finite() && ratio > 0.01 && ratio < 100.0) {
        return Err(format!("stretch ratio {ratio} is outside 0.01..100"));
    }
    if !(semitones.is_finite() && semitones.abs() <= 48.0) {
        return Err(format!("pitch shift {semitones} semitones is outside -48..48"));
    }
    let n_in = src.frames();
    if (ratio - 1.0).abs() < 1e-12 && semitones.abs() < 1e-12 {
        return Ok(Arc::new(src.clone()));
    }
    let n_out = ((n_in as f64) * ratio).round() as usize;
    if n_in == 0 || n_out == 0 {
        return Ok(Arc::new(AudioData::silence(n_out)));
    }
    let h = Handle(unsafe { engine_stretch_new(2, sample_rate as f32) });
    if h.0.is_null() {
        return Err("stretch: could not create the stretcher".into());
    }
    unsafe { engine_stretch_transpose(h.0, 2f64.powf(semitones / 12.0) as f32) };
    // `exact` needs an output at least twice the output latency: pad short results, then cut.
    let lat = unsafe { engine_stretch_output_latency(h.0) }.max(0) as usize;
    let need = n_out.max(2 * lat + 1);
    // pad the input in the same proportion, so the rate stays in_frames / out_frames
    let n_in_p = ((need as f64) / ratio).round().max(n_in as f64) as usize;
    let mut l = src.left().to_vec();
    let mut r = src.right().to_vec();
    l.resize(n_in_p, 0.0);
    r.resize(n_in_p, 0.0);
    let mut ol = vec![0f32; need];
    let mut or = vec![0f32; need];
    let inp = [l.as_ptr(), r.as_ptr()];
    let out = [ol.as_mut_ptr(), or.as_mut_ptr()];
    let ok = unsafe { engine_stretch_exact(h.0, inp.as_ptr(), n_in_p as c_int, out.as_ptr(), need as c_int) };
    if ok == 0 {
        return Err(format!("stretch: {n_in} frames to {n_out} frames failed"));
    }
    ol.truncate(n_out);
    or.truncate(n_out);
    Ok(Arc::new(AudioData::stereo(ol, or)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, sr: f64, n: usize) -> AudioData {
        let v: Vec<f32> = (0..n).map(|i| (2.0 * std::f64::consts::PI * hz * i as f64 / sr).sin() as f32 * 0.5).collect();
        AudioData::stereo(v.clone(), v)
    }

    /// Frequency from zero crossings in the middle half (away from the edges).
    fn freq(x: &[f32], sr: f64) -> f64 {
        let (a, b) = (x.len() / 4, 3 * x.len() / 4);
        let mut first = None;
        let mut last = 0;
        let mut count = 0;
        for i in a + 1..b {
            if x[i - 1] < 0.0 && x[i] >= 0.0 {
                if first.is_none() {
                    first = Some(i);
                } else {
                    count += 1;
                }
                last = i;
            }
        }
        count as f64 * sr / (last - first.unwrap()) as f64
    }

    #[test]
    fn stretch_keeps_pitch_and_sets_length() {
        let sr = 48000.0;
        let s = sine(440.0, sr, 48000);
        let y = stretch(&s, 1.5, 0.0, sr).unwrap();
        assert_eq!(y.frames(), 72000);
        let f = freq(y.left(), sr);
        assert!((f - 440.0).abs() < 3.0, "{f} Hz");
    }

    #[test]
    fn pitch_up_an_octave_keeps_length() {
        let sr = 48000.0;
        let s = sine(220.0, sr, 48000);
        let y = stretch(&s, 1.0, 12.0, sr).unwrap();
        assert_eq!(y.frames(), 48000);
        let f = freq(y.left(), sr);
        assert!((f - 440.0).abs() < 4.0, "{f} Hz");
    }

    #[test]
    fn short_sample_still_works() {
        let sr = 48000.0;
        let s = sine(1000.0, sr, 300);
        let y = stretch(&s, 0.5, 3.0, sr).unwrap();
        assert_eq!(y.frames(), 150);
    }

    #[test]
    fn rejects_bad_ratios() {
        let s = sine(100.0, 48000.0, 100);
        assert!(stretch(&s, 0.0, 0.0, 48000.0).is_err());
        assert!(stretch(&s, 1.0, 99.0, 48000.0).is_err());
    }
}
