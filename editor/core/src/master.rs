//! The live master's gain: measured once from a full render, so that changes are heard at their
//! own level instead of being levelled out by a gain that moves with every change.
//!
//! Like render.master_stage, it starts at target - loudness and steps the gain until the limited
//! mix lands within 0.2 LU of the genre's target. It leaves out the bus clipper, which the final
//! render (`render all`) still runs.

use crate::limiter::{db2a, Limiter};
use crate::loudness::{integrated_lufs, limit_master_gain};
use crate::mixer::{FileSet, Gains};

/// The sum of a set's outputs with the given gains, interleaved, the whole file length.
pub fn premaster(set: &FileSet, gains: &Gains) -> Vec<f32> {
    let n = set.frames as usize;
    let mut out = vec![0f32; 2 * n];
    for (o, g) in set.outputs.iter().zip(gains.iter()) {
        if g[0] == 0.0 && g[1] == 0.0 {
            continue;
        }
        for (i, fr) in o.file.bytes(0, n).chunks_exact(8).enumerate() {
            out[2 * i] += f32::from_le_bytes([fr[0], fr[1], fr[2], fr[3]]) * g[0];
            out[2 * i + 1] += f32::from_le_bytes([fr[4], fr[5], fr[6], fr[7]]) * g[1];
        }
    }
    out
}

pub struct MasterGain {
    pub gain_db: f32,
    pub lufs_before: f64,
    pub lufs_after: f64,
    pub steps: u32,
}

/// The gain that brings the limited mix to target_lufs.
pub fn estimate(premaster: &[f32], sr: u32, target_lufs: f64, ceiling_dbtp: f32) -> MasterGain {
    let before = integrated_lufs(premaster, sr);
    if !before.is_finite() {
        return MasterGain { gain_db: 0.0, lufs_before: before, lufs_after: before, steps: 0 };
    }
    let mut g = limit_master_gain(((target_lufs - before) as f32) as f64) as f32;
    let mut after = before;
    let mut steps = 0;
    for _ in 0..8 {
        steps += 1;
        // a 4x, 12-tap detector: the loudness hardly depends on it and it is 10 times cheaper
        let y = Limiter::with_detector(sr, ceiling_dbtp, 4, 12).run_all(premaster, db2a(g));
        after = integrated_lufs(&y, sr);
        if (after - target_lufs).abs() <= 0.2 {
            break;
        }
        let next = limit_master_gain((g + (target_lufs - after) as f32) as f64) as f32;
        if next == g {
            break; // at the limit and short of the target
        }
        g = next;
    }
    MasterGain { gain_db: g, lufs_before: before, lufs_after: after, steps }
}
