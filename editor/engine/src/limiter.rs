//! The live master's true-peak limiter: 8x oversampled peak detection, a look-ahead gain that
//! always reaches the needed reduction before the peak, a hold (`HOLD_MS`) and a release.
//! Streaming, one stereo frame at a time, no allocation after `new`.
//!
//! The gain at frame m is the average, over a window around m, of the windowed minimum of the
//! needed gain; m lies in every window, so the gain at m is never above what frame m needs. The
//! limiter works 0.25 dB under the ceiling, as engine.py's master does, which covers the peaks
//! between samples after the gain is applied.

use std::collections::VecDeque;

pub const TAPS: usize = 48; // taps of each interpolation phase: x[c-23] .. x[c+24]
const OVERSAMPLE: usize = 8; // the detector looks at 8 points a sample: 4x can under-read by 0.7 dB
/// After a peak the gain stays down this long before the release starts. Without it the 60 ms
/// release let the gain come back between the peaks of a bass note (10 ms apart at 50 Hz), which
/// distorted it: -36 dB of harmonics on a 50 Hz tone at 6 dB of limiting.
pub const HOLD_MS: f64 = 20.0;

pub(crate) fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

/// Kaiser-windowed sinc interpolator taps (points between samples at k/oversample), each phase
/// normalised to unity gain at DC.
pub fn interp_taps(oversample: usize, taps: usize) -> Vec<Vec<f64>> {
    let back = taps / 2 - 1;
    let r = (taps / 2) as f64;
    let beta = 6.0;
    (1..oversample)
        .map(|k| {
            let f = k as f64 / oversample as f64;
            let mut h: Vec<f64> = (0..taps)
                .map(|j| {
                    let d = j as f64 - back as f64 - f;
                    let sinc = if d.abs() < 1e-12 { 1.0 } else { (std::f64::consts::PI * d).sin() / (std::f64::consts::PI * d) };
                    let u = (d / r).clamp(-1.0, 1.0); // -1..1 across the window
                    let w = bessel_i0(beta * (1.0 - u * u).sqrt()) / bessel_i0(beta);
                    sinc * w
                })
                .collect();
            let s: f64 = h.iter().sum();
            h.iter_mut().for_each(|v| *v /= s);
            h
        })
        .collect()
}

pub fn db2a(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn a2db(a: f32) -> f32 {
    20.0 * a.max(1e-12).log10()
}

pub struct Limiter {
    thr: f32,
    rel: f32,
    l: usize,
    taps: usize,
    back: usize,
    /// Interpolation phases, one after the other (`taps` each).
    h: Vec<f32>,
    /// Largest sum of |taps| over the phases: no point between samples can pass
    /// hsum * the largest |x| in the window, so below thr / hsum the interpolation is skipped.
    hsum: f32,
    /// Input history per channel, written twice (at i and i + taps) so the window is one slice.
    hist: [Vec<f32>; 2],
    hi: usize,
    /// Running maximum of |x| (both channels) over the last `taps` frames.
    win_max: VecDeque<(u64, f32)>,
    prev_between: f32,
    v: f32,
    n: u64,
    mins: VecDeque<(u64, f32)>,
    /// The hold in frames, and the needed gains of the last `hold` frames that can still be the
    /// lowest (frame, gain), lowest first.
    hold: u64,
    held: VecDeque<(u64, f32)>,
    avg: VecDeque<f32>,
    sum: f64,
    since_resum: u32,
    delay: VecDeque<(f32, f32)>,
    /// Lowest gain since the last `take_min_gain` (for a meter).
    min_gain: f32,
}

impl Limiter {
    /// The player's limiter: 8x detector, 48 taps a phase. ceiling_dbtp: the true peak never to
    /// pass; the limiter aims 0.25 dB under it.
    pub fn new(sr: u32, ceiling_dbtp: f32) -> Limiter {
        Limiter::with_detector(sr, ceiling_dbtp, OVERSAMPLE, TAPS)
    }

    /// A limiter with another peak detector (a cheaper one estimates the master gain over a
    /// whole song).
    pub fn with_detector(sr: u32, ceiling_dbtp: f32, oversample: usize, taps: usize) -> Limiter {
        let back = taps / 2 - 1;
        let l = (sr as f64 * 0.0015).round().max(taps as f64) as usize; // 1.5 ms look-ahead
        let phases = interp_taps(oversample, taps);
        let hsum = phases.iter().map(|p| p.iter().map(|v| v.abs()).sum::<f64>()).fold(1.0f64, f64::max) as f32;
        let h: Vec<f32> = phases.iter().flatten().map(|&v| v as f32).collect();
        let w = 2 * l + 1;
        let lat = (taps - 1 - back) + 2 * l;
        let hold = ((sr as f64 * HOLD_MS / 1000.0).round() as usize).max(1);
        let mut lim = Limiter {
            thr: db2a(ceiling_dbtp - 0.25),
            rel: (1.0 - (-1.0 / (sr as f64 * 0.060)).exp()) as f32,
            l,
            taps,
            back,
            h,
            hsum: hsum * 1.0001,
            hist: [vec![0.0; 2 * taps], vec![0.0; 2 * taps]],
            hi: 0,
            win_max: VecDeque::with_capacity(taps + 2),
            prev_between: 0.0,
            v: 1.0,
            n: 0,
            mins: VecDeque::with_capacity(w + 2),
            hold: hold as u64,
            held: VecDeque::with_capacity(hold + 2),
            avg: VecDeque::with_capacity(w + 2),
            sum: w as f64,
            since_resum: 0,
            delay: VecDeque::with_capacity(lat + 2),
            min_gain: 1.0,
        };
        for _ in 0..w {
            lim.avg.push_back(1.0);
        }
        for _ in 0..lat {
            lim.delay.push_back((0.0, 0.0));
        }
        lim
    }

    /// Start again as `new` leaves it, without allocating (audio thread).
    pub fn reset(&mut self) {
        let w = 2 * self.l + 1;
        let lat = self.latency();
        for h in self.hist.iter_mut() {
            h.fill(0.0);
        }
        self.hi = 0;
        self.win_max.clear();
        self.prev_between = 0.0;
        self.v = 1.0;
        self.n = 0;
        self.mins.clear();
        self.held.clear();
        self.avg.clear();
        for _ in 0..w {
            self.avg.push_back(1.0);
        }
        self.sum = w as f64;
        self.since_resum = 0;
        self.delay.clear();
        for _ in 0..lat {
            self.delay.push_back((0.0, 0.0));
        }
        self.min_gain = 1.0;
    }

    /// Frames from input to output.
    pub fn latency(&self) -> usize {
        (self.taps - 1 - self.back) + 2 * self.l
    }

    pub fn take_min_gain(&mut self) -> f32 {
        std::mem::replace(&mut self.min_gain, 1.0)
    }

    /// Push one frame; returns the limited frame `latency()` frames back.
    #[inline]
    pub fn process(&mut self, l_in: f32, r_in: f32) -> (f32, f32) {
        let t = self.taps;
        let i = self.n;
        self.n += 1;
        // input history: after this, hist[ch][hi..hi + t] is the window, oldest first
        self.hist[0][self.hi] = l_in;
        self.hist[0][self.hi + t] = l_in;
        self.hist[1][self.hi] = r_in;
        self.hist[1][self.hi + t] = r_in;
        self.hi = (self.hi + 1) % t;
        let a = l_in.abs().max(r_in.abs());
        while let Some(&(_, b)) = self.win_max.back() {
            if b <= a {
                self.win_max.pop_back();
            } else {
                break;
            }
        }
        self.win_max.push_back((i, a));
        while let Some(&(j, _)) = self.win_max.front() {
            if j + t as u64 <= i {
                self.win_max.pop_front();
            } else {
                break;
            }
        }
        let wmax = self.win_max.front().map(|x| x.1).unwrap_or(0.0);
        // the centre frame c = newest - (t - 1 - back); points between c and c + 1
        let mut between = 0f32;
        if wmax * self.hsum > self.thr {
            for ch in 0..2 {
                let win = &self.hist[ch][self.hi..self.hi + t];
                for ph in self.h.chunks_exact(t) {
                    let acc: f32 = ph.iter().zip(win).map(|(h, x)| h * x).sum();
                    between = between.max(acc.abs());
                }
            }
        }
        let c = self.hi + self.back;
        let xc = self.hist[0][c].abs().max(self.hist[1][c].abs());
        let peak = xc.max(between).max(self.prev_between);
        self.prev_between = between;
        let req = if peak > self.thr { self.thr / peak } else { 1.0 };
        // the hold: the lowest gain needed in the last `hold` frames, this one included
        while let Some(&(_, b)) = self.held.back() {
            if b >= req {
                self.held.pop_back();
            } else {
                break;
            }
        }
        self.held.push_back((i, req));
        while let Some(&(j, _)) = self.held.front() {
            if j + self.hold <= i {
                self.held.pop_front();
            } else {
                break;
            }
        }
        let held = self.held.front().map(|x| x.1).unwrap_or(1.0);
        let env = held.min(self.v + (1.0 - self.v) * self.rel);
        self.v = env;
        // sliding minimum over 2l+1 frames
        let w = (2 * self.l + 1) as u64;
        while let Some(&(_, b)) = self.mins.back() {
            if b >= env {
                self.mins.pop_back();
            } else {
                break;
            }
        }
        self.mins.push_back((i, env));
        while let Some(&(j, _)) = self.mins.front() {
            if j + w <= i {
                self.mins.pop_front();
            } else {
                break;
            }
        }
        let m = self.mins.front().map(|x| x.1).unwrap_or(1.0);
        // moving average of the minimum over 2l+1 frames
        let old = self.avg.pop_front().unwrap_or(1.0);
        self.avg.push_back(m);
        self.sum += m as f64 - old as f64;
        self.since_resum += 1;
        if self.since_resum >= 8192 {
            self.sum = self.avg.iter().map(|&v| v as f64).sum();
            self.since_resum = 0;
        }
        let g = ((self.sum / w as f64) as f32).min(1.0);
        self.min_gain = self.min_gain.min(g);
        // the delayed audio frame that gain belongs to
        self.delay.push_back((l_in, r_in));
        let (a, b) = self.delay.pop_front().unwrap_or((0.0, 0.0));
        (a * g, b * g)
    }

    /// Limit a whole interleaved stereo buffer, output aligned with the input (offline use).
    pub fn run_offline(sr: u32, ceiling_dbtp: f32, lr: &[f32], gain: f32) -> Vec<f32> {
        Limiter::new(sr, ceiling_dbtp).run_all(lr, gain)
    }

    /// Run this limiter over a whole buffer (times `gain`), output aligned with the input.
    pub fn run_all(mut self, lr: &[f32], gain: f32) -> Vec<f32> {
        let lat = self.latency();
        let n = lr.len() / 2;
        let mut out = Vec::with_capacity(lr.len());
        for i in 0..n + lat {
            let (a, b) = if i < n { (lr[2 * i] * gain, lr[2 * i + 1] * gain) } else { (0.0, 0.0) };
            let (x, y) = self.process(a, b);
            if i >= lat {
                out.push(x);
                out.push(y);
            }
        }
        out
    }
}

/// True peak (linear) of an interleaved stereo buffer: the largest of |x| and the points
/// between samples from a windowed-sinc interpolator with `taps` taps per phase.
pub fn true_peak(lr: &[f32], oversample: usize, taps: usize) -> f32 {
    let h = interp_taps(oversample, taps);
    let back = taps / 2 - 1;
    let n = lr.len() / 2;
    let mut p = 0f64;
    for ch in 0..2 {
        let x = |i: isize| -> f64 {
            if i < 0 || i as usize >= n {
                0.0
            } else {
                lr[2 * i as usize + ch] as f64
            }
        };
        for c in 0..n as isize {
            p = p.max(x(c).abs());
            for ph in &h {
                let mut acc = 0.0;
                for (j, v) in ph.iter().enumerate() {
                    acc += v * x(c - back as isize + j as isize);
                }
                p = p.max(acc.abs());
            }
        }
    }
    p as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg(seed: &mut u64) -> f32 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
    }

    /// Hard test signals: loud noise, full-scale square waves, a sine just under Nyquist, lone
    /// spikes, bursts after silence, and a level that steps up suddenly.
    fn signals() -> Vec<(&'static str, Vec<f32>)> {
        let sr = 48000.0f32;
        let n = 48000;
        let mut seed = 7u64;
        let mut out = vec![];
        let mut v = vec![];
        for _ in 0..n {
            let a = lcg(&mut seed) * 4.0;
            v.push(a);
            v.push(lcg(&mut seed) * 4.0);
        }
        out.push(("noise +12 dB", v));
        let mut v = vec![];
        for i in 0..n {
            let s = if (i / 37) % 2 == 0 { 2.0 } else { -2.0 };
            v.push(s);
            v.push(-s);
        }
        out.push(("square +6 dB", v));
        let mut v = vec![];
        for i in 0..n {
            let s = (2.0 * std::f32::consts::PI * 11_990.0 * i as f32 / sr + 0.785).sin() * 3.0;
            v.push(s);
            v.push(s);
        }
        out.push(("sine 11.99 kHz +9.5 dB, peaks between samples", v));
        let mut v = vec![0f32; 2 * n];
        for k in (100..n).step_by(997) {
            v[2 * k] = 8.0;
            v[2 * k + 3] = -8.0;
        }
        out.push(("spikes +18 dB", v));
        let mut v = vec![];
        for i in 0..n {
            let on = (i / 2400) % 2 == 1;
            let s = if on { (i as f32 * 0.9).sin() * 6.0 + lcg(&mut seed) } else { 0.0 };
            v.push(s);
            v.push(s * 0.7);
        }
        out.push(("bursts after silence", v));
        let mut v = vec![];
        for i in 0..n {
            let a = if i < n / 2 { 0.1 } else { 10.0 };
            let s = (2.0 * std::f32::consts::PI * 3000.0 * i as f32 / sr).sin() * a;
            v.push(s);
            v.push(s);
        }
        out.push(("step up 40 dB", v));
        out
    }

    /// Low-pass at 20 kHz (255-tap Kaiser-windowed sinc), so a test signal is audio-band like a
    /// render, not full-band up to Nyquist.
    fn audio_band(x: &[f32]) -> Vec<f32> {
        let (taps, mid, fc) = (255usize, 127isize, 20_000.0 / 48_000.0);
        let h: Vec<f64> = (0..taps)
            .map(|j| {
                let d = (j as isize - mid) as f64;
                let s = if d == 0.0 { 2.0 * fc } else { (2.0 * std::f64::consts::PI * fc * d).sin() / (std::f64::consts::PI * d) };
                let u = d / mid as f64;
                s * bessel_i0(8.0 * (1.0 - u * u).max(0.0).sqrt()) / bessel_i0(8.0)
            })
            .collect();
        let n = x.len() / 2;
        let mut y = vec![0f32; x.len()];
        for ch in 0..2 {
            for i in 0..n {
                let mut acc = 0.0;
                for (j, v) in h.iter().enumerate() {
                    let k = i as isize + j as isize - mid;
                    if k >= 0 && (k as usize) < n {
                        acc += v * x[2 * k as usize + ch] as f64;
                    }
                }
                y[2 * i + ch] = acc as f32;
            }
        }
        y
    }

    fn sample_peak(y: &[f32]) -> f32 {
        y.iter().fold(0f32, |m, v| m.max(v.abs()))
    }

    #[test]
    fn never_over_the_ceiling() {
        for ceiling in [-1.0f32, -0.3, -6.0] {
            let c = db2a(ceiling);
            for (name, raw) in signals() {
                let x = audio_band(&raw);
                assert!(true_peak(&x, 4, TAPS) > 1.2 * c, "{name}: the test signal must go over the ceiling");
                let y = Limiter::run_offline(48000, ceiling, &x, 1.0);
                assert_eq!(y.len(), x.len());
                let sp = sample_peak(&y);
                assert!(sp <= db2a(ceiling - 0.25) * 1.000001, "{name}: sample peak {} dB", a2db(sp));
                // a much finer meter than the limiter's own detector (8x, 48 taps a phase)
                let tp = true_peak(&y, 32, 128);
                assert!(tp <= c, "{name} at {ceiling} dBTP: true peak {:.3} dBTP (32x meter)", a2db(tp));
                let tp4 = true_peak(&y, 4, 12);
                assert!(tp4 <= c, "{name} at {ceiling} dBTP: true peak {:.3} dBTP (BS.1770-style 4x meter)", a2db(tp4));
            }
        }
    }

    #[test]
    fn full_band_signals_stay_under_the_ceiling_on_a_4x_meter() {
        // Content right up to Nyquist (white noise, raw squares and spikes) has peaks between samples
        // that only an endless interpolator finds exactly; the BS.1770-style 4x meter (12 taps a
        // phase) and the limiter's own 8x detector both read it under the ceiling.
        for (name, x) in signals() {
            let y = Limiter::run_offline(48000, -1.0, &x, 1.0);
            assert!(sample_peak(&y) <= db2a(-1.25) * 1.000001, "{name}");
            let tp4 = true_peak(&y, 4, 12);
            assert!(tp4 <= db2a(-1.0), "{name}: {:.3} dBTP", a2db(tp4));
            let tp8 = true_peak(&y, 8, TAPS);
            assert!(tp8 <= db2a(-1.0), "{name}: {:.3} dBTP on the 8x detector", a2db(tp8));
        }
    }

    #[test]
    fn quiet_audio_passes_unchanged_after_the_latency() {
        let mut seed = 3u64;
        let x: Vec<f32> = (0..20000).map(|_| lcg(&mut seed) * 0.2).collect();
        let y = Limiter::run_offline(48000, -1.0, &x, 1.0);
        assert_eq!(x, y);
    }

    #[test]
    fn gain_comes_back_after_a_peak() {
        let mut x = vec![0.1f32; 2 * 48000];
        x[2 * 1000] = 4.0;
        x[2 * 1000 + 1] = 4.0;
        let y = Limiter::run_offline(48000, -1.0, &x, 1.0);
        let late = y[2 * 40000] / x[2 * 40000];
        assert!(late > 0.999, "gain after 0.8 s is {late}");
        let near = y[2 * 1100] / x[2 * 1100];
        assert!(near < 0.9, "gain just after the peak is {near}");
    }

    /// THD in dB (harmonics 2 up to 20 kHz against the fundamental) of the last second of the
    /// left channel of `y`, for a tone with a whole number of periods in a second.
    fn thd_db(y: &[f32], hz: f64) -> f64 {
        let seg: Vec<f64> = y[y.len() - 2 * 48000..].iter().step_by(2).map(|v| *v as f64).collect();
        let amp_at = |f: f64| {
            let (mut a, mut b) = (0f64, 0f64);
            for (i, v) in seg.iter().enumerate() {
                let p = 2.0 * std::f64::consts::PI * f * i as f64 / 48000.0;
                a += v * p.cos();
                b += v * p.sin();
            }
            2.0 * (a * a + b * b).sqrt() / seg.len() as f64
        };
        let mut s = 0.0;
        let mut k = 2.0;
        while k * hz <= 20000.0 {
            s += amp_at(k * hz).powi(2);
            k += 1.0;
        }
        20.0 * (s.sqrt() / amp_at(hz)).log10()
    }

    #[test]
    fn a_bass_tone_is_not_distorted_by_the_release() {
        // the gain used to come back between the peaks: -36 dB of harmonics at 50 Hz and 6 dB
        // of limiting. The hold keeps it level.
        for (hz, over_db) in [(50.0f64, 6.0f32), (50.0, 3.0), (30.0, 6.0), (100.0, 6.0)] {
            let amp = db2a(-1.25 + over_db);
            let x: Vec<f32> = (0..3 * 48000).flat_map(|i| [(amp as f64 * (2.0 * std::f64::consts::PI * hz * i as f64 / 48000.0).sin()) as f32; 2]).collect();
            let y = Limiter::run_offline(48000, -1.0, &x, 1.0);
            let thd = thd_db(&y, hz);
            assert!(thd < -80.0, "{hz} Hz, {over_db} dB of limiting: THD {thd:.1} dB");
            let tp = true_peak(&y[y.len() - 2 * 48000..], 32, 128);
            assert!(tp <= db2a(-1.0) && tp > db2a(-1.4), "{hz} Hz: true peak {:.3} dBTP", a2db(tp));
        }
    }

    #[test]
    fn the_hold_ends_and_the_gain_comes_back() {
        // one peak: the gain is still down 15 ms later (inside the hold), and back within 0.5 dB
        // 200 ms later (the hold, then the 60 ms release)
        let mut x = vec![0.1f32; 2 * 48000];
        x[2 * 1000] = 2.0;
        x[2 * 1000 + 1] = 2.0;
        let y = Limiter::run_offline(48000, -1.0, &x, 1.0);
        let gain = |frame: usize| y[2 * frame] / x[2 * frame];
        assert!(gain(1000 + 720) < 0.5, "15 ms after the peak the gain is {}", gain(1720));
        assert!(gain(1000 + 9600) > 0.944, "200 ms after the peak the gain is {}", gain(10600));
    }
}
