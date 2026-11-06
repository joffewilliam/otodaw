//! Transient slices for `chop onsets`: `edit.onsets`. The peak of each 10 ms block in dB; a block
//! that rises `rise_db` over the one before, within 50 dB of the loudest block, and 50 ms after
//! the last slice start, starts a slice.
//!
//! The sampler's own transient detection (`instruments::slices::detect`, 1 ms windows against the
//! 20 ms before, on the sample and its first difference, moved back to a zero crossing) is a
//! different detector and gives other points, so the edit keeps edit.py's (docs/songrender.md).

/// Slice starts in frames, the first always 0.
pub fn onsets(ch: [&[f32]; 2], sr: f64, rise_db: f64, min_gap_s: f64) -> Vec<usize> {
    let hop = (0.01 * sr) as usize;
    let len = ch[0].len();
    let n = if hop == 0 { 0 } else { len / hop };
    if n < 2 {
        return vec![0];
    }
    let e: Vec<f64> = (0..n)
        .map(|i| {
            let mut m = 0f32;
            for c in ch {
                for v in &c[i * hop..(i + 1) * hop] {
                    m = m.max(v.abs());
                }
            }
            20.0 * (m as f64).max(1e-12).log10()
        })
        .collect();
    let floor = e.iter().cloned().fold(f64::NEG_INFINITY, f64::max) - 50.0;
    let gap = min_gap_s * sr;
    let mut out = vec![0usize];
    let mut last: i64 = -1_000_000_000;
    for i in 1..n {
        if e[i] > floor && e[i] - e[i - 1] >= rise_db && ((i as i64 - last) * hop as i64) as f64 >= gap {
            if (i * hop - out[out.len() - 1]) as f64 >= gap {
                out.push(i * hop);
            }
            last = i as i64;
        }
    }
    out
}
