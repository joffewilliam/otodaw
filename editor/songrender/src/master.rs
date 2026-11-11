//! The master stage of `render.py` (engine.py's `_master_clipped` with `bus_clip` and `tp_limit`):
//! a gain to the genre's loudness, a hard bus clipper 8x oversampled at 0.5 dB over the limiter
//! ceiling, then a look-ahead true-peak limiter, in a loop that steps the gain until the loudness
//! is within 0.2 LU of the target and the true peak is under -1 dBTP. The gain stays inside
//! `engine::loudness::limit_master_gain`'s range: a song that can't reach its target inside it
//! ends at the limit, quieter than the target.

use crate::resample::{oversampled_peaks, par_map, true_peak_db, ClipFilter};
use engine::loudness::limit_master_gain;

pub const SR: f64 = 48000.0;
pub const CEILING_DBTP: f64 = -1.0;
pub const BUS_CLIP_DB: f64 = 0.5;
pub const TOL_LU: f64 = 0.2;

pub fn db2a(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

pub fn a2db(a: f64) -> f64 {
    20.0 * a.max(1e-12).log10()
}

/// Integrated loudness (BS.1770, pyloudnorm's filters and gates) of planar stereo.
pub fn lufs(ch: [&[f32]; 2]) -> f64 {
    let lr: Vec<f32> = ch[0].iter().zip(ch[1]).flat_map(|(l, r)| [*l, *r]).collect();
    engine::loudness::integrated_lufs(&lr, SR as u32)
}

pub fn peak(ch: [&[f32]; 2]) -> f32 {
    ch[0].iter().chain(ch[1].iter()).fold(0f32, |m, v| m.max(v.abs()))
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// The bus clipper: a hard clip at `threshold_db`, done at `ClipFilter::OS` times the rate so
/// what the clip adds over 24 kHz is filtered out instead of folding back. The stream version is
/// `editor_core::playback::master`; both use `ClipFilter` and give the same numbers.
pub fn bus_clip(x: [&[f32]; 2], threshold_db: f64) -> [Vec<f32>; 2] {
    let thr = db2a(threshold_db);
    let f = ClipFilter::new();
    let (os, half) = (ClipFilter::OS, f.half);
    let n = x[0].len();
    let mut out = [vec![], vec![]];
    for c in 0..2 {
        // zeros before the first frame and after the last, at both rates
        let mut xp = vec![0f64; n + 2 * half];
        for (o, v) in xp[half..].iter_mut().zip(x[c]) {
            *o = *v as f64;
        }
        let u = par_map(os * n, |m| f.up_at(m % os, &xp[m / os..m / os + 2 * half + 1]).clamp(-thr, thr));
        let mut up = vec![0f64; os * (n + 2 * half)];
        up[os * half..os * (half + n)].copy_from_slice(&u);
        drop(u);
        out[c] = par_map(n, |k| f.down_at(&up[os * k..os * (k + 2 * half) + 1])).into_iter().map(|v| v as f32).collect();
    }
    out
}

/// scipy.ndimage.minimum_filter1d(g, size), mode reflect.
fn min_filter(g: &[f64], size: usize) -> Vec<f64> {
    let n = g.len() as isize;
    let h = (size / 2) as isize;
    let at = |i: isize| -> f64 {
        let mut i = i;
        // reflect: d c b a | a b c d | d c b a
        loop {
            if i < 0 {
                i = -i - 1;
            } else if i >= n {
                i = 2 * n - i - 1;
            } else {
                return g[i as usize];
            }
        }
    };
    // monotonic deque over the reflected sequence
    let mut out = Vec::with_capacity(g.len());
    let mut dq: std::collections::VecDeque<(isize, f64)> = std::collections::VecDeque::new();
    for i in -h..n + h {
        let v = at(i);
        while dq.back().map(|b| b.1 >= v).unwrap_or(false) {
            dq.pop_back();
        }
        dq.push_back((i, v));
        let c = i - h; // centre whose window ends at i
        if c >= 0 {
            while dq.front().map(|f| f.0 < c - h).unwrap_or(false) {
                dq.pop_front();
            }
            out.push(dq.front().unwrap().1);
        }
    }
    out
}

/// scipy.ndimage.uniform_filter1d(g, size), mode reflect: a running sum as scipy keeps it.
fn mean_filter(g: &[f64], size: usize) -> Vec<f64> {
    let n = g.len() as isize;
    let h = (size / 2) as isize;
    let at = |i: isize| -> f64 {
        let mut i = i;
        loop {
            if i < 0 {
                i = -i - 1;
            } else if i >= n {
                i = 2 * n - i - 1;
            } else {
                return g[i as usize];
            }
        }
    };
    let mut out = Vec::with_capacity(g.len());
    let mut s = 0.0;
    for k in -h..=h {
        s += at(k);
    }
    let sz = size as f64;
    out.push(s / sz);
    for i in 1..n {
        s += at(i + h) - at(i - h - 1);
        out.push(s / sz);
    }
    out
}

/// Frames per step of the limiter's release follower.
pub const FOLLOW_BLOCK: usize = 16;
/// After a peak the limiter keeps its gain down this long before it lets go, so the gain does
/// not follow the waveform of a bass note (its peaks are 10 ms apart at 50 Hz). Without it a
/// 50 Hz tone 6 dB over the ceiling came out with -36 dB of distortion.
pub const HOLD_MS: f64 = 20.0;
/// `HOLD_MS` in steps of the follower.
const HOLD_STEPS: usize = 60;
/// The release after the hold.
pub const RELEASE_MS: f64 = 60.0;

/// The limiter's gain follower, one step per `FOLLOW_BLOCK` frames: the offline master and the
/// live one step the same follower, so they give the same gain.
#[derive(Clone, Debug)]
pub struct Follower {
    v: f64,
    /// The gains asked for in the last `HOLD_STEPS` steps (a ring; `at` is the next to write).
    past: [f64; HOLD_STEPS],
    at: usize,
    release: f64,
}

impl Follower {
    pub fn new() -> Follower {
        debug_assert_eq!(HOLD_STEPS, (HOLD_MS / 1000.0 * SR / FOLLOW_BLOCK as f64).round() as usize);
        Follower { v: 1.0, past: [1.0; HOLD_STEPS], at: 0, release: 1.0 - (-(FOLLOW_BLOCK as f64) / (SR * RELEASE_MS / 1000.0)).exp() }
    }

    /// As `new` leaves it.
    pub fn reset(&mut self) {
        self.v = 1.0;
        self.past = [1.0; HOLD_STEPS];
        self.at = 0;
    }

    /// One step: `m` is the lowest gain any frame of the step asks for. -> the gain of the step,
    /// never above `m`: the lowest gain asked for in the last `HOLD_MS`, or the gain of the step
    /// before on its way back up, whichever is lower.
    #[inline]
    pub fn step(&mut self, m: f64) -> f64 {
        self.past[self.at] = m;
        self.at = (self.at + 1) % HOLD_STEPS;
        let held = self.past.iter().fold(1.0f64, |a, b| a.min(*b));
        self.v = held.min(self.v + (1.0 - self.v) * self.release);
        self.v
    }
}

impl Default for Follower {
    fn default() -> Self {
        Follower::new()
    }
}

/// engine.tp_limit with a hold before the release (`Follower`): look-ahead limiter on 4x
/// oversampled peaks. -> (audio, max reduction dB).
pub fn tp_limit(x: [&[f32]; 2], ceiling_db: f64) -> ([Vec<f32>; 2], f64) {
    let lookahead_ms = 1.5;
    let c = db2a(ceiling_db);
    let n = x[0].len();
    let ov = oversampled_peaks(x, 4);
    let req: Vec<f64> = (0..n)
        .map(|i| {
            let p = ov[i].max(x[0][i].abs().max(x[1][i].abs()) as f64);
            (c / p.max(1e-12)).min(1.0)
        })
        .collect();
    let blk = FOLLOW_BLOCK;
    let nb = n.div_ceil(blk);
    let mut g = Vec::with_capacity(n);
    let mut follow = Follower::new();
    for b in 0..nb {
        let m = req[b * blk..((b + 1) * blk).min(n)].iter().fold(1.0f64, |m, r| m.min(*r));
        let v = follow.step(m);
        for _ in 0..blk {
            if g.len() < n {
                g.push(v);
            }
        }
    }
    let l = ((SR * lookahead_ms / 1000.0) as usize).max(1);
    let g = mean_filter(&min_filter(&g, 2 * l + 1), 2 * l + 1);
    let gmin = g.iter().fold(f64::INFINITY, |m, v| m.min(*v));
    let out = [
        x[0].iter().zip(&g).map(|(s, k)| (*s as f64 * k) as f32).collect(),
        x[1].iter().zip(&g).map(|(s, k)| (*s as f64 * k) as f32).collect(),
    ];
    (out, 20.0 * gmin.log10())
}

/// What the master did (render.master_stage's info).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MasterInfo {
    pub target_lufs: f64,
    pub gain_db: f64,
    pub limiter_gr_db: f64,
    pub clip_over_db: f64,
    pub clipped_samples_pct: f64,
    pub clip_dbfs: f64,
    pub steps: usize,
}

/// The gain and limiter ceiling the master's last step used, unrounded: what a live master
/// needs to sound the same (the clipper sits `BUS_CLIP_DB` over the ceiling).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MasterParams {
    pub gain_db: f64,
    pub ceiling_db: f64,
}

/// render.master_stage: (mastered audio, info).
pub fn master_stage(mix: [&[f32]; 2], target: f64) -> ([Vec<f32>; 2], MasterInfo) {
    let (y, info, _) = master_stage_params(mix, target);
    (y, info)
}

/// `master_stage`, with the gain and ceiling of its last step (None for a silent mix, which it
/// leaves as it is: there is nothing to bring to a loudness).
pub fn master_stage_params(mix: [&[f32]; 2], target: f64) -> ([Vec<f32>; 2], MasterInfo, Option<MasterParams>) {
    let loud = lufs(mix);
    if !loud.is_finite() {
        return ([mix[0].to_vec(), mix[1].to_vec()], MasterInfo { target_lufs: target, ..MasterInfo::default() }, None);
    }
    let mut gain_db = limit_master_gain(target - loud);
    let mut ceiling = CEILING_DBTP - 0.25;
    let mut prev: Option<(f64, f64)> = None;
    let mut lim = [mix[0].to_vec(), mix[1].to_vec()];
    // (gain_db, max_gr_db, bus_clip_dbfs), rounded as engine.py logs them
    let mut last = (0.0, 0.0, 0.0);
    let mut used = MasterParams { gain_db, ceiling_db: ceiling };
    let mut steps = 0;
    for _ in 0..20 {
        let gf = db2a(gain_db) as f32;
        let gained: [Vec<f32>; 2] = [mix[0].iter().map(|v| v * gf).collect(), mix[1].iter().map(|v| v * gf).collect()];
        let clip_db = ceiling + BUS_CLIP_DB;
        let clipped = bus_clip([&gained[0], &gained[1]], clip_db);
        let (l, gr) = tp_limit([&clipped[0], &clipped[1]], ceiling);
        let ld = lufs([&l[0], &l[1]]);
        let tp = true_peak_db([&l[0], &l[1]]);
        steps += 1;
        last = (round2(gain_db), round2(gr), round2(clip_db));
        used = MasterParams { gain_db, ceiling_db: ceiling };
        lim = l;
        if tp > CEILING_DBTP {
            ceiling -= tp - CEILING_DBTP + 0.05;
            prev = None;
            continue;
        }
        if (ld - target).abs() <= TOL_LU {
            break;
        }
        let mut slope = 1.0;
        if let Some((pg, pl)) = prev {
            if (gain_db - pg).abs() > 1e-3 {
                slope = ((ld - pl) / (gain_db - pg)).clamp(0.15, 1.0);
            }
        }
        prev = Some((gain_db, ld));
        let next = limit_master_gain(gain_db + (target - ld) / slope);
        if next == gain_db {
            break; // at the limit and short of the target: a step more changes nothing
        }
        gain_db = next;
    }
    let over = a2db(peak(mix) as f64) + last.0 - last.2;
    let gf = db2a(last.0) as f32;
    let thr = db2a(last.2);
    let n = mix[0].len() * 2;
    let hot = mix[0].iter().chain(mix[1].iter()).filter(|v| ((**v * gf).abs() as f64) > thr).count();
    let pct = if n > 0 { hot as f64 / n as f64 * 100.0 } else { 0.0 };
    let info = MasterInfo {
        target_lufs: target,
        gain_db: last.0,
        limiter_gr_db: last.1,
        clip_over_db: round2(over.max(0.0)),
        clipped_samples_pct: (pct * 1000.0).round() / 1000.0,
        clip_dbfs: last.2,
        steps,
    };
    (lim, info, Some(used))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_reflect_at_the_ends() {
        let g = [5.0, 1.0, 4.0, 3.0, 2.0];
        // size 3, reflect: [5 5 1 4 3 2 2]
        assert_eq!(min_filter(&g, 3), vec![1.0, 1.0, 1.0, 2.0, 2.0]);
        let m = mean_filter(&g, 3);
        let want = [11.0 / 3.0, 10.0 / 3.0, 8.0 / 3.0, 3.0, 7.0 / 3.0];
        for (a, b) in m.iter().zip(want) {
            assert!((a - b).abs() < 1e-12);
        }
    }

    #[test]
    fn limiter_holds_the_ceiling() {
        let n = 48000;
        let l: Vec<f32> = (0..n).map(|i| (0.9 * (2.0 * std::f64::consts::PI * 997.0 * i as f64 / SR).sin()) as f32).collect();
        let (y, gr) = tp_limit([&l, &l], -3.0);
        let tp = true_peak_db([&y[0], &y[1]]);
        assert!(tp <= -2.95, "{tp}");
        assert!(gr < -1.5);
    }

    use crate::resample::tests::{amp_at, db};

    fn sine(hz: f64, amp: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / SR).sin()) as f32).collect()
    }

    fn f64s(x: &[f32]) -> Vec<f64> {
        x.iter().map(|v| *v as f64).collect()
    }

    #[test]
    fn the_clipper_leaves_a_mix_that_does_not_clip_as_it_is() {
        // every mix goes through the clipper's two filters: they were 0.5 dB down at 21 kHz
        for hz in [50.0, 1000.0, 10000.0, 16000.0, 20000.0] {
            let x = sine(hz, 0.5, 24000);
            let y = bus_clip([&x, &x], 0.0);
            let g = db(amp_at(&f64s(&y[0]), SR, hz) / 0.5);
            assert!(g.abs() < 0.001, "{hz} Hz: {g:+.5} dB");
            let worst = x[1000..23000].iter().zip(&y[0][1000..23000]).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
            // 1e-5 of 0.5 is 94 dB under the tone
            assert!(worst < 1e-5, "{hz} Hz: the output is {worst} away from the input");
        }
    }

    #[test]
    fn the_clipper_aliases_stay_low() {
        // a full-scale sine clipped 6 dB over: what the clip adds over 24 kHz folded back at
        // -41 dBc (5.1 kHz) and -48 dBc (9.1 kHz) with the 4x clipper and its 81-tap filter.
        // (fundamental, the alias's frequency, the level it must stay under in dBc)
        for (hz, alias, limit) in [(997.0, 23075.0, -95.0), (5100.0, 22500.0, -100.0), (5100.0, 1500.0, -66.0), (9100.0, 900.0, -100.0), (9100.0, 7300.0, -62.0)] {
            let x = sine(hz, 1.0, 24000);
            let y = f64s(&bus_clip([&x, &x], -6.0)[0]);
            let level = db(amp_at(&y, SR, alias) / amp_at(&y, SR, hz));
            assert!(level < limit, "{hz} Hz clipped: {alias} Hz is at {level:.1} dBc");
        }
    }

    #[test]
    fn the_clipper_clips_at_its_threshold() {
        // a low tone far over the threshold comes out as a square at the threshold; the filter
        // rings a little at its edges (the limiter after it takes that)
        let x = sine(100.0, 1.0, 24000);
        let y = bus_clip([&x, &x], -12.0);
        let thr = db2a(-12.0) as f32;
        let flat = y[0][1000..23000].iter().filter(|v| (v.abs() - thr).abs() < 1e-4).count();
        assert!(flat > 15000, "{flat} of 22000 frames sit at the threshold");
        let over = y[0].iter().fold(0f32, |m, v| m.max(v.abs())) / thr;
        assert!(over < 1.13, "overshoot {over}");
    }

    /// THD in dB of the last second of `y` (harmonics 2 up to 20 kHz against `hz`, which has a
    /// whole number of periods in a second).
    fn thd_db(y: &[f32], hz: f64) -> f64 {
        let seg = &y[y.len() - 48000..];
        let amp = |f: f64| {
            let (mut a, mut b) = (0f64, 0f64);
            for (i, v) in seg.iter().enumerate() {
                let p = 2.0 * std::f64::consts::PI * f * i as f64 / SR;
                a += *v as f64 * p.cos();
                b += *v as f64 * p.sin();
            }
            2.0 * (a * a + b * b).sqrt() / seg.len() as f64
        };
        let mut s = 0.0;
        let mut k = 2.0;
        while k * hz <= 20000.0 {
            s += amp(k * hz).powi(2);
            k += 1.0;
        }
        db(s.sqrt() / amp(hz))
    }

    #[test]
    fn the_limiter_does_not_distort_a_bass_tone() {
        // the gain came back between the peaks: -36.6 dB of harmonics at 50 Hz and 6 dB of
        // limiting, -43.2 dB at 3 dB. The hold keeps it level.
        for (hz, over_db) in [(50.0, 6.0), (50.0, 3.0), (30.0, 6.0), (100.0, 6.0)] {
            let x = sine(hz, db2a(-1.25 + over_db), 3 * 48000);
            let (y, gr) = tp_limit([&x, &x], -1.25);
            assert!((gr + over_db).abs() < 0.05, "{hz} Hz: reduction {gr} dB");
            let thd = thd_db(&y[0], hz);
            assert!(thd < -80.0, "{hz} Hz, {over_db} dB of limiting: THD {thd:.1} dB");
            let tp = true_peak_db([&y[0], &y[1]]);
            assert!(tp <= -1.25 + 1e-6 && tp > -1.3, "{hz} Hz: true peak {tp} dBTP");
        }
    }

    #[test]
    fn the_limiter_holds_its_gain_on_a_bass_note_with_harmonics() {
        // the largest peaks of such a note are a whole period apart (18 ms at 55 Hz): the gain
        // moved 1.4 dB with every period
        let hz = 55.0;
        let n = 3 * 48000;
        let x: Vec<f32> = (0..n)
            .map(|i| {
                let p = 2.0 * std::f64::consts::PI * hz * i as f64 / SR;
                (db2a(-1.25) * 2.0 / 1.5 * (p.sin() + 0.5 * (2.0 * p + 0.9).sin())) as f32
            })
            .collect();
        let (y, _) = tp_limit([&x, &x], -1.25);
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for i in n - 48000..n {
            if x[i].abs() > 0.05 {
                let g = a2db((y[0][i] / x[i]).abs() as f64);
                lo = lo.min(g);
                hi = hi.max(g);
            }
        }
        assert!(hi - lo < 0.01, "the gain moves {} dB", hi - lo);
    }

    #[test]
    fn the_limiter_lets_go_after_the_hold() {
        // one loud frame: the gain is still down 15 ms later and back within 0.5 dB 200 ms later
        let mut x = vec![0.1f32; 48000];
        x[1000] = 2.0;
        let (y, _) = tp_limit([&x, &x], -1.25);
        assert!(y[0][1000 + 720] / 0.1 < 0.5, "15 ms after: {}", y[0][1720] / 0.1);
        assert!(y[0][1000 + 9600] / 0.1 > 0.944, "200 ms after: {}", y[0][10600] / 0.1);
    }

    #[test]
    fn the_follower_never_goes_over_what_a_step_asks_for() {
        let mut f = Follower::new();
        let mut s = 99u32;
        for _ in 0..20000 {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            let m = if s >> 28 == 0 { 0.2 + (s >> 8 & 0xffff) as f64 / 82000.0 } else { 1.0 };
            let v = f.step(m);
            assert!(v <= m && v > 0.0);
        }
        f.reset();
        assert_eq!(f.step(1.0), 1.0);
    }

    /// 10 s of 2 ms bursts of 1 kHz at `amp`, `each_s` apart.
    fn bursts(amp: f32, each_s: f64) -> [Vec<f32>; 2] {
        let n = 480000;
        let mut x = vec![0f32; n];
        let hop = (each_s * SR) as usize;
        for b in (0..n).step_by(hop) {
            for k in 0..96.min(n - b) {
                x[b + k] = amp * (2.0 * std::f32::consts::PI * 1000.0 * k as f32 / 48000.0).sin();
            }
        }
        [x.clone(), x]
    }

    #[test]
    fn a_sparse_mix_stops_at_the_gain_limit() {
        // the clipper keeps the bursts from reaching the target: 20 steps went over +400 dB
        let x = bursts(0.1, 0.5);
        let (y, info, p) = master_stage_params([&x[0], &x[1]], -14.0);
        assert_eq!(p.unwrap().gain_db, engine::loudness::MASTER_GAIN_MAX_DB);
        assert_eq!(info.gain_db, engine::loudness::MASTER_GAIN_MAX_DB);
        assert_eq!(info.steps, 1, "at the limit a step more changes nothing");
        assert!(y[0].iter().chain(&y[1]).all(|v| v.is_finite()));
        let tp = true_peak_db([&y[0], &y[1]]);
        assert!(tp <= CEILING_DBTP, "{tp}");
    }

    #[test]
    fn a_very_quiet_mix_stops_at_the_gain_limit_without_clipping() {
        let n = 480000;
        let x: Vec<f32> = (0..n).map(|i| 0.001 * (2.0 * std::f32::consts::PI * 200.0 * i as f32 / 48000.0).sin()).collect();
        let (y, info, p) = master_stage_params([&x, &x], -14.0);
        assert_eq!(p.unwrap().gain_db, engine::loudness::MASTER_GAIN_MAX_DB);
        assert_eq!(info.limiter_gr_db, 0.0);
        assert_eq!(info.steps, 1);
        // 0.001 at +24 dB is about 0.0158, far under the target
        let got = lufs([&y[0], &y[1]]);
        assert!((-44.0..-14.0).contains(&got), "{got}");
        assert!((peak([&y[0], &y[1]]) - 0.01585).abs() < 3e-4, "{}", peak([&y[0], &y[1]]));
    }

    #[test]
    fn a_silent_mix_is_left_alone() {
        let x = vec![0f32; 96000];
        let (y, info, p) = master_stage_params([&x, &x], -14.0);
        assert!(p.is_none());
        assert_eq!((info.gain_db, info.steps), (0.0, 0));
        assert!(y[0].iter().chain(&y[1]).all(|v| *v == 0.0));
    }

    #[test]
    fn a_normal_mix_reaches_its_target_inside_the_limit() {
        let n = 480000;
        let x: Vec<f32> = (0..n).map(|i| 0.1 * (2.0 * std::f32::consts::PI * 200.0 * i as f32 / 48000.0).sin()).collect();
        let (y, info, p) = master_stage_params([&x, &x], -14.0);
        assert!(p.unwrap().gain_db < 20.0);
        assert!((lufs([&y[0], &y[1]]) + 14.0).abs() <= TOL_LU, "{info:?}");
    }
}
