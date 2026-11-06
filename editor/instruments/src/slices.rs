//! Slice points for the sampler's slice mode: by transient detection, by beats, or given.
//!
//! Transient detection (off the audio thread) looks for a rise in level: the peak of each 1 ms
//! window against the peak of the 20 ms before it. It runs on the sample and on its first
//! difference (which favours hats and other high, quiet hits over a loud low sound), and a hit
//! in either counts. Each found point moves back to the last zero crossing within 1 ms before
//! it, so a slice starts cleanly.

use crate::sample::SampleBuf;
use crate::util::a2db;

#[derive(Clone, Copy, Debug)]
pub struct DetectOptions {
    /// Rise in dB that marks a hit (lower finds more).
    pub rise_db: f32,
    /// Shortest slice.
    pub min_gap_ms: f32,
    /// Ignore windows this far under the loudest (dB).
    pub floor_db: f32,
}

impl Default for DetectOptions {
    fn default() -> Self {
        DetectOptions { rise_db: 9.0, min_gap_ms: 50.0, floor_db: 50.0 }
    }
}

fn mono_mix(b: &SampleBuf) -> Vec<f32> {
    let (l, r) = (b.data(0), b.data(1));
    l.iter().zip(r).map(|(a, c)| 0.5 * (a + c)).collect()
}

fn rises(x: &[f32], win: usize, look: usize, o: &DetectOptions) -> Vec<usize> {
    let n = x.len() / win;
    if n < 2 {
        return vec![];
    }
    let peaks: Vec<f32> = (0..n).map(|i| x[i * win..(i + 1) * win].iter().fold(0f32, |m, v| m.max(v.abs()))).collect();
    let db: Vec<f32> = peaks.iter().map(|&p| a2db(p)).collect();
    let top = db.iter().cloned().fold(-240f32, f32::max);
    let floor = top - o.floor_db;
    let mut out = vec![];
    let mut i = 1;
    while i < n {
        let before = db[i.saturating_sub(look)..i].iter().cloned().fold(-240f32, f32::max);
        if db[i] > floor && db[i] - before >= o.rise_db {
            out.push(i * win);
            // one hit per rise: skip to where the level stops climbing
            while i + 1 < n && db[i + 1] >= db[i] {
                i += 1;
            }
        }
        i += 1;
    }
    out
}

/// Slice starts in frames, the first always 0, in order.
pub fn detect(b: &SampleBuf, o: &DetectOptions) -> Vec<usize> {
    let sr = b.rate;
    let x = mono_mix(b);
    let win = ((sr * 0.001) as usize).max(1);
    let look = 20;
    let d: Vec<f32> = std::iter::once(0.0).chain(x.windows(2).map(|w| w[1] - w[0])).collect();
    let mut hits = rises(&x, win, look, o);
    hits.extend(rises(&d, win, look, o));
    hits.sort_unstable();
    let gap = (o.min_gap_ms as f64 / 1000.0 * sr) as usize;
    let mut out = vec![0usize];
    for h in hits {
        // the first frame in the window above a quarter of its peak, then back to a zero crossing
        let end = (h + win).min(x.len());
        let pk = x[h..end].iter().fold(0f32, |m, v| m.max(v.abs()));
        let mut p = (h..end).find(|&k| x[k].abs() >= 0.25 * pk).unwrap_or(h);
        let back = p.saturating_sub(win);
        while p > back && p > 0 && (x[p] > 0.0) == (x[p - 1] > 0.0) && x[p] != 0.0 {
            p -= 1;
        }
        if p >= *out.last().unwrap() + gap {
            out.push(p);
        }
    }
    out
}

/// Slices every `beats` beats at `bpm` (the `chop beats` edit).
pub fn by_beats(frames: usize, rate: f64, bpm: f64, beats: f64) -> Vec<usize> {
    let step = beats * 60.0 / bpm * rate;
    if step < 1.0 {
        return vec![0];
    }
    let mut out = vec![];
    let mut t = 0.0f64;
    while (t.round() as usize) < frames {
        out.push(t.round() as usize);
        t += step;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_clicks_in_silence() {
        let sr = 48000.0;
        let mut x = vec![0f32; 48000];
        for &p in &[4800usize, 12000, 30000] {
            for k in 0..2000 {
                x[p + k] = (k as f32 * 0.3).sin() * (-(k as f32) / 300.0).exp();
            }
        }
        let b = SampleBuf::mono(x, sr);
        let s = detect(&b, &DetectOptions::default());
        assert_eq!(s.len(), 4, "{s:?}");
        for (&got, &want) in s[1..].iter().zip(&[4800usize, 12000, 30000]) {
            assert!((got as i64 - want as i64).abs() <= 48, "{got} vs {want}");
        }
    }

    #[test]
    fn beats_grid() {
        assert_eq!(by_beats(48000, 48000.0, 120.0, 1.0), vec![0, 24000]);
    }
}
