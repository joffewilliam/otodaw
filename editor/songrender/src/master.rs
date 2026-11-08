//! The master stage of `render.py` (engine.py's `_master_clipped` with `bus_clip` and `tp_limit`):
//! a gain to the genre's loudness, a hard bus clipper 4x oversampled at 0.5 dB over the limiter
//! ceiling, then a look-ahead true-peak limiter, in a loop that steps the gain until the loudness
//! is within 0.2 LU of the target and the true peak is under -1 dBTP. The gain stays inside
//! `engine::loudness::limit_master_gain`'s range: a song that can't reach its target inside it
//! ends at the limit, quieter than the target.

use crate::resample::{oversampled_peaks, par_map, true_peak_db, Poly};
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

/// engine.bus_clip, hard shape: clip at `threshold_db` at 4x the rate.
pub fn bus_clip(x: [&[f32]; 2], threshold_db: f64) -> [Vec<f32>; 2] {
    let thr = db2a(threshold_db);
    let n = x[0].len();
    let up = Poly::new(4, 1, n);
    let dn = Poly::new(1, 4, 4 * n);
    let mut out = [vec![], vec![]];
    for c in 0..2 {
        let src = x[c];
        let f = |i: usize| src[i] as f64;
        let u = par_map(4 * n, |k| up.at(&f, n, k).clamp(-thr, thr));
        let g = |i: usize| u[i];
        out[c] = par_map(n, |k| dn.at(&g, 4 * n, k)).into_iter().map(|v| v as f32).collect();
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

/// engine.tp_limit: look-ahead limiter on 4x oversampled peaks. -> (audio, max reduction dB).
pub fn tp_limit(x: [&[f32]; 2], ceiling_db: f64) -> ([Vec<f32>; 2], f64) {
    let lookahead_ms = 1.5;
    let release_ms = 60.0;
    let c = db2a(ceiling_db);
    let n = x[0].len();
    let ov = oversampled_peaks(x, 4);
    let req: Vec<f64> = (0..n)
        .map(|i| {
            let p = ov[i].max(x[0][i].abs().max(x[1][i].abs()) as f64);
            (c / p.max(1e-12)).min(1.0)
        })
        .collect();
    let blk = 16;
    let nb = n.div_ceil(blk);
    let a = 1.0 - (-(blk as f64) / (SR * release_ms / 1000.0)).exp();
    let mut g = Vec::with_capacity(n);
    let mut v = 1.0f64;
    for b in 0..nb {
        let m = req[b * blk..((b + 1) * blk).min(n)].iter().fold(1.0f64, |m, r| m.min(*r));
        v = if m < v { m } else { v + (1.0 - v) * a };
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
