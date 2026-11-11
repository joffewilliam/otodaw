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
    fn engine_stretch_input_latency(h: *mut RawStretch) -> c_int;
    fn engine_stretch_output_latency(h: *mut RawStretch) -> c_int;
    fn engine_stretch_seek(h: *mut RawStretch, inp: *const *const f32, in_frames: c_int, rate: f64);
    fn engine_stretch_process(h: *mut RawStretch, inp: *const *const f32, in_frames: c_int, out: *const *mut f32, out_frames: c_int);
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
    // Over 2x the library gives each band a random time factor, which put sidebands 25 dB under
    // a tone and smeared a click over 35 ms. A longer stretch is done in equal passes of at most
    // 2x each (the pitch shift in the first), which keeps both clean.
    let passes = passes_for(ratio);
    if passes > 1 {
        let each = ratio.powf(1.0 / passes as f64);
        let mut y = Arc::new(stretch_pass(src, ((n_in as f64) * each).round() as usize, semitones, sample_rate)?);
        for p in 2..=passes {
            let len = if p == passes { n_out } else { ((n_in as f64) * each.powi(p as i32)).round() as usize };
            y = Arc::new(stretch_pass(&y, len, 0.0, sample_rate)?);
        }
        return Ok(y);
    }
    Ok(Arc::new(stretch_pass(src, n_out, semitones, sample_rate)?))
}

/// The library's longest stretch that it does without random phases.
const CLEAN_STRETCH: f64 = 2.0;

/// How many passes a stretch to `ratio` is done in: each at most `CLEAN_STRETCH`.
fn passes_for(ratio: f64) -> usize {
    if ratio <= CLEAN_STRETCH {
        1
    } else {
        // a little under, so 4x is two passes of 2x and not three
        (ratio.ln() / CLEAN_STRETCH.ln() - 1e-9).ceil() as usize
    }
}

/// One run of the stretcher: `src` to `n_out` frames (at most `CLEAN_STRETCH` times as long),
/// pitch shifted by `semitones`. `src` and `n_out` are not empty.
fn stretch_pass(src: &AudioData, n_out: usize, semitones: f64, sample_rate: f64) -> Result<AudioData, String> {
    let n_in = src.frames();
    let ratio = n_out as f64 / n_in as f64;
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
    Ok(AudioData::stereo(ol, or))
}

/// Output frames between changes of the read speed in `warp`.
const WARP_BLOCK: usize = 256;

/// Build `n_out` frames that read `src` along a time map, pitch kept: output frame `n` plays the
/// source at `at(n)` (frames, rising with `n`). One stretcher runs through the whole result, so a
/// change of speed has no seam. Source frames outside the sample are silence; `looped` (a, b)
/// repeats `src[a..b]` past `b`, with `at` running on. Same input, same output.
pub fn warp(src: &AudioData, n_out: usize, looped: Option<(usize, usize)>, at: &dyn Fn(f64) -> f64, sample_rate: f64) -> Result<AudioData, String> {
    if n_out == 0 {
        return Ok(AudioData::silence(0));
    }
    let h = Handle(unsafe { engine_stretch_new(2, sample_rate as f32) });
    if h.0.is_null() {
        return Err("warp: could not create the stretcher".into());
    }
    let in_lat = unsafe { engine_stretch_input_latency(h.0) }.max(0) as i64;
    let out_lat = unsafe { engine_stretch_output_latency(h.0) }.max(0) as usize;
    let read = |from: i64, to: i64, l: &mut Vec<f32>, r: &mut Vec<f32>| {
        let (sl, sr, m) = (src.left(), src.right(), src.frames() as i64);
        l.clear();
        r.clear();
        for x in from..to {
            let i = match looped {
                Some((a, b)) if x >= b as i64 => a as i64 + (x - b as i64) % (b - a) as i64,
                _ => x,
            };
            let (a, b) = if (0..m).contains(&i) { (sl[i as usize], sr[i as usize]) } else { (0.0, 0.0) };
            l.push(a);
            r.push(b);
        }
    };
    let (mut in_l, mut in_r) = (Vec::new(), Vec::new());
    // the input read so far when output frame j comes out
    let fed = |j: usize| at(j as f64).round() as i64 + in_lat;
    let first = fed(0);
    let pre = 2 * (in_lat + out_lat as i64);
    read(first - pre, first, &mut in_l, &mut in_r);
    let rate = (at(WARP_BLOCK as f64) - at(0.0)) / WARP_BLOCK as f64;
    let inp = [in_l.as_ptr(), in_r.as_ptr()];
    unsafe { engine_stretch_seek(h.0, inp.as_ptr(), pre as c_int, rate) };
    let total = n_out + out_lat;
    let (mut ol, mut or) = (vec![0f32; total + WARP_BLOCK], vec![0f32; total + WARP_BLOCK]);
    let mut j = 0;
    let mut have = first;
    while j < total {
        let want = fed(j + WARP_BLOCK).max(have);
        read(have, want, &mut in_l, &mut in_r);
        let inp = [in_l.as_ptr(), in_r.as_ptr()];
        let out = [unsafe { ol.as_mut_ptr().add(j) }, unsafe { or.as_mut_ptr().add(j) }];
        unsafe { engine_stretch_process(h.0, inp.as_ptr(), (want - have) as c_int, out.as_ptr(), WARP_BLOCK as c_int) };
        have = want;
        j += WARP_BLOCK;
    }
    Ok(AudioData::stereo(ol[out_lat..total].to_vec(), or[out_lat..total].to_vec()))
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

    /// A short burst of a 3 kHz tone at each frame in `at`, -20 dBFS.
    fn clicks(at: &[usize], n: usize) -> AudioData {
        let mut v = vec![0f32; n];
        for &a in at {
            for k in 0..240 {
                v[a + k] = 0.1 * (2.0 * std::f64::consts::PI * 3000.0 * k as f64 / 48000.0).sin() as f32;
            }
        }
        AudioData::mono(v)
    }

    /// The frame of the loudest point of the 5 ms envelope near each frame in `near` (within 60 ms).
    fn peaks(x: &[f32], near: &[f64]) -> Vec<f64> {
        let w = 240usize;
        let env: Vec<f32> = x.windows(w).map(|s| s.iter().map(|v| v * v).sum::<f32>()).collect();
        near.iter()
            .map(|&c| {
                let (a, b) = ((c as i64 - 2880).max(0) as usize, ((c as usize + 2880).min(env.len())).max(1));
                let k = (a..b).max_by(|&i, &j| env[i].partial_cmp(&env[j]).unwrap()).unwrap();
                k as f64
            })
            .collect()
    }

    #[test]
    fn warp_puts_each_burst_where_the_map_says() {
        // bursts every 0.5 s, played half as fast for the first second and twice as fast after
        let at = [24000, 48000, 72000, 96000];
        let s = clicks(&at, 144000);
        let map = |n: f64| if n < 96000.0 { n / 2.0 } else { 48000.0 + (n - 96000.0) * 2.0 };
        let y = warp(&s, 144000, None, &map, 48000.0).unwrap();
        assert_eq!(y.frames(), 144000);
        let want = [48000.0, 96000.0, 108000.0, 120000.0];
        let got = peaks(y.left(), &want);
        for (g, w) in got.iter().zip(want) {
            println!("burst at {g}, wanted {w}, off by {:.2} ms", (g - w) / 48.0);
            assert!((g - w).abs() < 240.0, "{g} against {w}");
        }
    }

    #[test]
    fn warp_of_a_steady_rate_keeps_the_pitch_and_repeats_exactly() {
        let sr = 48000.0;
        let s = sine(440.0, sr, 48000);
        let f = |n: f64| n / 2.5; // above 2x: where the library randomises phases
        let a = warp(&s, 96000, None, &f, sr).unwrap();
        let b = warp(&s, 96000, None, &f, sr).unwrap();
        assert_eq!(a, b, "two builds differ");
        let g = freq(a.left(), sr);
        assert!((g - 440.0).abs() < 3.0, "{g} Hz");
    }

    /// Everything in the middle second of `x` that is not a steady tone near `hz`, in dB under
    /// the tone: the tone (its frequency found within 0.5 Hz, its level and phase) is fitted and
    /// taken away, the rest measured.
    fn residual_db(x: &[f32], hz: f64) -> f64 {
        let seg = &x[x.len() / 2 - 24000..x.len() / 2 + 24000];
        let fit = |f: f64| {
            let (mut a, mut b) = (0f64, 0f64);
            for (i, v) in seg.iter().enumerate() {
                let p = 2.0 * std::f64::consts::PI * f * i as f64 / 48000.0;
                a += *v as f64 * p.cos();
                b += *v as f64 * p.sin();
            }
            (2.0 * a / seg.len() as f64, 2.0 * b / seg.len() as f64)
        };
        let power = |f: f64| {
            let (a, b) = fit(f);
            a * a + b * b
        };
        let (mut f, mut step) = (hz, 0.05);
        while step > 1e-4 {
            let best = (-10..=10).map(|k| f + k as f64 * step).max_by(|p, q| power(*p).partial_cmp(&power(*q)).unwrap()).unwrap();
            f = best.clamp(hz - 0.5, hz + 0.5);
            step /= 5.0;
        }
        let hz = f;
        let (a, b) = fit(hz);
        let rest: f64 = seg
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let p = 2.0 * std::f64::consts::PI * hz * i as f64 / 48000.0;
                (*v as f64 - a * p.cos() - b * p.sin()).powi(2)
            })
            .sum::<f64>()
            / seg.len() as f64;
        10.0 * (rest / ((a * a + b * b) / 2.0)).max(1e-30).log10()
    }

    #[test]
    fn a_stretched_tone_stays_clean() {
        // with the default preset (4 blocks overlapping) everything else was 45 to 57 dB under the
        // tone in all of these (and the sidebands alone 25 dB under it in one pass over 2x); now
        // a length change leaves over 90 dB, a pitch shift over 65
        let s = sine(1000.0, 48000.0, 4 * 48000);
        for (ratio, semis, hz, want) in [
            (1.5, 0.0, 1000.0, -90.0),
            (0.75, 0.0, 1000.0, -90.0),
            (2.5, 0.0, 1000.0, -90.0),
            (4.0, 0.0, 1000.0, -90.0),
            (1.0, 3.0, 1189.207, -65.0),
            (1.0, -12.0, 500.0, -65.0),
            (1.0, 12.0, 2000.0, -65.0),
        ] {
            let y = stretch(&s, ratio, semis, 48000.0).unwrap();
            let r = residual_db(y.left(), hz);
            assert!(r < want, "x{ratio}, {semis:+} st: the rest is {r:.1} dB under the tone");
        }
    }

    #[test]
    fn a_click_stretched_over_2x_stays_short() {
        // in one pass over 2x a click was spread over 35 ms (90% of its energy) and 213 ms (99%)
        for ratio in [2.5, 3.3] {
            let mut v = vec![0f32; 2 * 48000];
            v[48000] = 0.5;
            let y = stretch(&AudioData::mono(v), ratio, 0.0, 48000.0).unwrap();
            let x = y.left();
            let e: Vec<f64> = x.iter().map(|s| (*s as f64).powi(2)).collect();
            let total: f64 = e.iter().sum();
            let at = (48000.0 * ratio) as usize;
            let near: f64 = e[at - 240..at + 240].iter().sum();
            assert!(near > 0.99 * total, "x{ratio}: {:.1}% of the energy is within 5 ms of the click", 100.0 * near / total);
        }
    }

    #[test]
    fn a_stretch_in_passes_has_the_exact_length() {
        for (n, ratio) in [(48000usize, 2.5), (12345, 3.3), (1000, 4.0), (777, 9.7), (300, 2.01)] {
            let y = stretch(&sine(440.0, 48000.0, n), ratio, 2.0, 48000.0).unwrap();
            assert_eq!(y.frames(), ((n as f64) * ratio).round() as usize, "{n} frames x{ratio}");
        }
        assert_eq!((passes_for(1.0), passes_for(2.0), passes_for(2.01), passes_for(4.0), passes_for(4.1), passes_for(9.7)), (1, 1, 2, 2, 3, 4));
    }

    #[test]
    fn rejects_bad_ratios() {
        let s = sine(100.0, 48000.0, 100);
        assert!(stretch(&s, 0.0, 0.0, 48000.0).is_err());
        assert!(stretch(&s, 1.0, 99.0, 48000.0).is_err());
    }
}
