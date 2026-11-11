//! Sample data for the samplers, with band-limited reading at any pitch.
//!
//! A `SampleBuf` keeps the sample and copies of it at 1/2, 1/4, ... of its rate (each low
//! passed before it is halved). Reading at a pitch ratio r (source frames per output frame) picks
//! the copy where the ratio left is under 2, then reads it through a Kaiser-windowed sinc whose
//! cutoff is lowered by that ratio. So nothing above the output's Nyquist frequency is read, and
//! pitching up doesn't alias. Pitching down reads the full sample with the same kernel at its
//! fixed cutoff.
//!
//! The kernel has 32 zero crossings each side and Kaiser beta 10 (about -100 dB stop band). Its
//! cutoff is 0.475 of the rate at the recorded pitch and below, and 0.455 of the output rate
//! when pitching up. So at a 48 kHz output it is flat within 0.01 dB to 20 kHz, and when pitching
//! up it is more than 90 dB down from the output's Nyquist frequency on, so nothing folds back.
//! Building a `SampleBuf` allocates; do it off the audio thread.
//!
//! Reading uses polyphase tables: the kernel's tap weights at many read points between two
//! frames, with linear interpolation between neighbouring points, laid out so a read is a
//! straight dot product the compiler vectorizes. One table holds the 0.475 cutoff. For ratios
//! between 1 and 2, `UP_TABLES` tables split the range evenly and each holds the cutoff of its
//! highest ratio, so a read never uses a higher cutoff than the exact one (at most 1/64 lower).
//!
//! `read_mapped` reads the original tap by tap with the same cutoff, through a map from each
//! tap's frame to the frame it takes: the sampler uses it where the kernel reaches across a
//! loop's ends, so it sees the loop's own frames there.

use std::sync::OnceLock;

/// Zero crossings of the kernel on each side.
pub const ZC: usize = 32;
/// Cutoff in cycles per sample at ratio 1 and below (0.5 is Nyquist).
pub const CUT: f64 = 0.475;
/// Cutoff times the ratio when pitching up: low enough that the kernel's transition band ends
/// at the output's Nyquist frequency, so nothing folds back.
pub const CUT_UP: f64 = 0.455;
const KRES: usize = 512;
const BETA: f64 = 10.0;
/// Copies at lower rates (the highest pitch-up read without aliasing is 2^LEVELS).
pub const LEVELS: usize = 8;
/// Zeros before and after each copy. A table row reaches `half` frames before the read point
/// and `taps - half` after it. The lowest cutoff (CUT_UP / 2) has the widest kernel, `half` =
/// ceil(ZC / CUT_UP) = 71 frames, and its row is padded up to a multiple of 8 taps, which adds
/// at most 7 more after the read point. So every read inside the sample takes the table path.
pub const GUARD: usize = (ZC as f64 / CUT_UP) as usize + 1 + 7;
/// Tables for ratios between 1 and 2.
const UP_TABLES: usize = 64;

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..50 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

/// K(u) = sinc(u) * kaiser(u / ZC), u in zero crossings, 0..=ZC, KRES points per unit.
fn kernel() -> &'static [f32] {
    static K: OnceLock<Vec<f32>> = OnceLock::new();
    K.get_or_init(|| {
        let n = ZC * KRES;
        let i0b = bessel_i0(BETA);
        (0..=n + 1)
            .map(|j| {
                let u = j as f64 / KRES as f64;
                if u >= ZC as f64 {
                    return 0.0;
                }
                let s = if u == 0.0 { 1.0 } else { (std::f64::consts::PI * u).sin() / (std::f64::consts::PI * u) };
                let t = u / ZC as f64;
                let w = bessel_i0(BETA * (1.0 - t * t).max(0.0).sqrt()) / i0b;
                (s * w) as f32
            })
            .collect()
    })
}

/// Weight of a tap `d` samples from the read point for cutoff `fc` (cycles per sample).
#[inline]
fn weight(k: &[f32], d: f64, fc: f64) -> f32 {
    let u = (d.abs() * 2.0 * fc) * KRES as f64;
    let i = u as usize;
    if i >= ZC * KRES {
        return 0.0;
    }
    let f = (u - i as f64) as f32;
    let a = k[i];
    (2.0 * fc) as f32 * (a + (k[i + 1] - a) * f)
}

/// K at `u` zero crossings, computed directly.
fn kernel_exact(u: f64, i0b: f64) -> f64 {
    let u = u.abs();
    if u >= ZC as f64 {
        return 0.0;
    }
    let s = if u == 0.0 { 1.0 } else { (std::f64::consts::PI * u).sin() / (std::f64::consts::PI * u) };
    let t = u / ZC as f64;
    s * bessel_i0(BETA * (1.0 - t * t).max(0.0).sqrt()) / i0b
}

/// The kernel at one cutoff, as tap weights for `phases + 1` read points between frames.
struct Table {
    fc: f64,
    /// Taps reach `half` frames each side of the read point.
    half: usize,
    /// Taps per row: `2 * half` rounded up to a multiple of 8 (the extra taps weigh zero).
    taps: usize,
    phases: usize,
    /// Row p is the read point p / phases of a frame past frame c; tap j reads frame
    /// c + 1 - half + j.
    w: Vec<f32>,
}

impl Table {
    fn new(fc: f64) -> Table {
        let i0b = bessel_i0(BETA);
        let half = (ZC as f64 / (2.0 * fc)).ceil() as usize;
        let taps = (2 * half).next_multiple_of(8);
        // KRES / 2 read points per zero crossing: the summed weight error stays under the
        // kernel's own -90 dB stop band (test `table_weights_match_the_kernel`), and a table
        // stays small (35 kB at most), so voices at many pitches miss the cache less
        let phases = (KRES as f64 * fc).ceil() as usize;
        let mut w = vec![0f32; (phases + 1) * taps];
        for p in 0..=phases {
            for j in 0..2 * half {
                let d = p as f64 / phases as f64 + half as f64 - 1.0 - j as f64;
                w[p * taps + j] = (2.0 * fc * kernel_exact(d * 2.0 * fc, i0b)) as f32;
            }
        }
        Table { fc, half, taps, phases, w }
    }
}

/// tables()[0] is the 0.475 cutoff; tables()[q] serves ratios in (1 + (q-1)/64, 1 + q/64].
fn tables() -> &'static [Table] {
    static T: OnceLock<Vec<Table>> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = vec![Table::new(CUT)];
        t.extend((1..=UP_TABLES).map(|q| Table::new(CUT_UP / (1.0 + q as f64 / UP_TABLES as f64))));
        // the taps before and the padded taps past the read point stay inside the guard
        debug_assert!(t.iter().all(|t| t.half <= GUARD && t.taps - t.half <= GUARD));
        t
    })
}

/// The table for ratio `r` (under 2, except past the last copy, where it stays at the lowest
/// cutoff).
#[inline]
fn table_for(r: f64) -> &'static Table {
    let t = tables();
    if r <= 1.0 {
        return &t[0];
    }
    // the table whose top ratio is at or above r: ceil((r - 1) * UP_TABLES), without a library
    // call
    let y = (r - 1.0) * UP_TABLES as f64;
    let q = y as usize;
    let q = if (q as f64) < y { q + 1 } else { q };
    &t[q.clamp(1, UP_TABLES)]
}

#[inline]
fn lanes(a: [f32; 8]) -> f32 {
    ((a[0] + a[4]) + (a[1] + a[5])) + ((a[2] + a[6]) + (a[3] + a[7]))
}

/// Sum of s[j] * (r0[j] + (r1[j] - r0[j]) * f), in 8 lanes.
#[inline]
fn dot_lerp(s: &[f32], r0: &[f32], r1: &[f32], f: f32) -> f32 {
    let mut acc = [0f32; 8];
    for ((s, a), b) in s.chunks_exact(8).zip(r0.chunks_exact(8)).zip(r1.chunks_exact(8)) {
        for i in 0..8 {
            acc[i] += s[i] * (a[i] + (b[i] - a[i]) * f);
        }
    }
    lanes(acc)
}

/// `dot_lerp` for two channels at once.
#[inline]
fn dot_lerp2(sl: &[f32], sr: &[f32], r0: &[f32], r1: &[f32], f: f32) -> (f32, f32) {
    let (mut al, mut ar) = ([0f32; 8], [0f32; 8]);
    for (((l, r), a), b) in sl.chunks_exact(8).zip(sr.chunks_exact(8)).zip(r0.chunks_exact(8)).zip(r1.chunks_exact(8)) {
        for i in 0..8 {
            let w = a[i] + (b[i] - a[i]) * f;
            al[i] += l[i] * w;
            ar[i] += r[i] * w;
        }
    }
    (lanes(al), lanes(ar))
}

/// Low pass `x` at `fc` and keep every second frame (offline).
fn halve(x: &[f32]) -> Vec<f32> {
    let k = kernel();
    let fc = CUT * 0.5;
    let w = (ZC as f64 / (2.0 * fc)).ceil() as isize;
    let n = x.len().div_ceil(2);
    (0..n)
        .map(|j| {
            let c = 2 * j as isize;
            let mut acc = 0f64;
            for t in (c - w + 1).max(0)..=(c + w).min(x.len() as isize - 1) {
                acc += x[t as usize] as f64 * weight(k, (c - t) as f64, fc) as f64;
            }
            acc as f32
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct SampleBuf {
    /// Rate the sample was recorded at.
    pub rate: f64,
    frames: usize,
    /// levels[l][ch]: the copy at 1/2^l of the rate, with GUARD zeros on both sides.
    levels: Vec<Vec<Vec<f32>>>,
}

impl SampleBuf {
    /// One or two channels of the same length.
    pub fn new(channels: Vec<Vec<f32>>, rate: f64) -> SampleBuf {
        assert!(!channels.is_empty() && channels.len() <= 2, "one or two channels");
        let frames = channels[0].len();
        assert!(channels.iter().all(|c| c.len() == frames), "channels must be the same length");
        let mut chans = channels;
        if chans.len() == 2 && chans[0] == chans[1] {
            chans.truncate(1);
        }
        let pad = |x: &[f32]| {
            let mut v = vec![0f32; x.len() + 2 * GUARD];
            v[GUARD..GUARD + x.len()].copy_from_slice(x);
            v
        };
        // build the reading tables here, off the audio thread
        tables();
        let mut levels = vec![chans.iter().map(|c| pad(c)).collect::<Vec<_>>()];
        let mut cur = chans;
        for _ in 1..LEVELS {
            if cur[0].len() < 4 {
                break;
            }
            cur = cur.iter().map(|c| halve(c)).collect();
            levels.push(cur.iter().map(|c| pad(c)).collect());
        }
        SampleBuf { rate, frames, levels }
    }

    pub fn mono(x: Vec<f32>, rate: f64) -> SampleBuf {
        SampleBuf::new(vec![x], rate)
    }

    /// From the engine's sample data (at `rate`).
    pub fn from_audio(d: &engine::AudioData, rate: f64) -> SampleBuf {
        SampleBuf::new(vec![d.left().to_vec(), d.right().to_vec()], rate)
    }

    pub fn read_wav(path: &std::path::Path) -> Result<SampleBuf, String> {
        let (d, sr) = engine::AudioData::read_wav(path)?;
        Ok(SampleBuf::from_audio(&d, sr as f64))
    }

    pub fn frames(&self) -> usize {
        self.frames
    }
    pub fn channels(&self) -> usize {
        self.levels[0].len()
    }
    /// The original data of channel `ch` (0 or 1; a mono sample gives the same for both).
    pub fn data(&self, ch: usize) -> &[f32] {
        let c = &self.levels[0][ch.min(self.channels() - 1)];
        &c[GUARD..GUARD + self.frames]
    }

    /// Stereo value at `pos` (frames of the original, may be fractional) read at `ratio` source
    /// frames per output frame. Outside the sample it reads silence. Audio thread safe.
    #[inline]
    pub fn read(&self, pos: f64, ratio: f64) -> (f32, f32) {
        self.read_sinc(pos, ratio.abs())
    }

    /// The copy `read` uses at `ratio`, and its table.
    #[inline]
    fn level_for(&self, ratio: f64) -> (usize, &'static Table) {
        let mut level = 0usize;
        let mut r = ratio.max(1e-6);
        while r >= 2.0 && level + 1 < self.levels.len() {
            r *= 0.5;
            level += 1;
        }
        // past the last copy the ratio can stay above 2; the lowest cutoff keeps the kernel
        // inside the guard. A halved copy read at exactly its own rate is still a pitch-up: it
        // takes the first pitch-up table, not the one for ratio 1, whose cutoff is above the
        // output's Nyquist frequency there
        let tb = if level > 0 && r <= 1.0 { &tables()[1] } else { table_for(r) };
        (level, tb)
    }

    /// Frames of the original that a read at `ratio` reaches on each side of the read point.
    #[inline]
    pub fn reach(&self, ratio: f64) -> f64 {
        let (level, tb) = self.level_for(ratio.abs());
        (tb.half + 1) as f64 * (1u64 << level) as f64
    }

    /// `read` from the original, tap by tap, where the tap at frame t (whole frames of the
    /// original, may be outside it) takes frame `map(t)` of the original, or silence for None.
    /// The cutoff is the one `read` uses at `ratio`. Audio thread safe.
    pub fn read_mapped(&self, pos: f64, ratio: f64, map: impl Fn(i64) -> Option<usize>) -> (f32, f32) {
        let ratio = ratio.abs();
        let lv = &self.levels[0];
        let get = |t: i64| -> (f32, f32) {
            match map(t) {
                Some(i) if i < self.frames => (lv[0][GUARD + i], lv[lv.len() - 1][GUARD + i]),
                _ => (0.0, 0.0),
            }
        };
        if ratio == 1.0 && pos == pos as i64 as f64 {
            return get(pos as i64);
        }
        let (level, tb) = self.level_for(ratio);
        let fc = tb.fc / (1u64 << level) as f64;
        let half = (ZC as f64 / (2.0 * fc)).ceil() as i64;
        let c = {
            let t = pos as i64;
            if (t as f64) > pos {
                t - 1
            } else {
                t
            }
        };
        let k = kernel();
        let (mut sl, mut sr) = (0f32, 0f32);
        for t in c + 1 - half..=c + half {
            let w = weight(k, pos - t as f64, fc);
            let (a, b) = get(t);
            sl += a * w;
            sr += b * w;
        }
        (sl, sr)
    }

    #[inline]
    fn read_sinc(&self, pos: f64, ratio: f64) -> (f32, f32) {
        // at the recorded pitch on a whole frame: the frame itself
        // (whole-frame and floor tests without library calls: positions stay far under 2^63)
        if ratio == 1.0 && pos == pos as i64 as f64 {
            let lv = &self.levels[0];
            let x = pos + GUARD as f64;
            if x < 0.0 || x >= lv[0].len() as f64 {
                return (0.0, 0.0);
            }
            let i = x as usize;
            return (lv[0][i], lv[lv.len() - 1][i]);
        }
        let (level, tb) = self.level_for(ratio);
        let scale = (1u64 << level) as f64;
        // times 1 / 2^level: exact, and no division
        let x = pos * (1.0 / scale) + GUARD as f64;
        let lv = &self.levels[level];
        let len = lv[0].len() as isize;
        let c = {
            let t = x as i64;
            (if (t as f64) > x { t - 1 } else { t }) as isize
        };
        let start = c + 1 - tb.half as isize;
        if start >= 0 && start + tb.taps as isize <= len {
            let u = (x - c as f64) * tb.phases as f64;
            let p = (u as usize).min(tb.phases - 1);
            let f = (u - p as f64) as f32;
            let r0 = &tb.w[p * tb.taps..(p + 1) * tb.taps];
            let r1 = &tb.w[(p + 1) * tb.taps..(p + 2) * tb.taps];
            let s = start as usize..start as usize + tb.taps;
            return if lv.len() == 1 {
                let v = dot_lerp(&lv[0][s], r0, r1, f);
                (v, v)
            } else {
                dot_lerp2(&lv[0][s.clone()], &lv[1][s], r0, r1, f)
            };
        }
        // near or past the ends: tap by tap
        let fc = tb.fc;
        let w = tb.half as isize;
        let lo = (c - w + 1).max(0);
        let hi = (c + w).min(len - 1);
        if lo > hi {
            return (0.0, 0.0);
        }
        let k = kernel();
        let a = &lv[0];
        if lv.len() == 1 {
            let mut acc = 0f32;
            for t in lo..=hi {
                acc += a[t as usize] * weight(k, x - t as f64, fc);
            }
            (acc, acc)
        } else {
            let b = &lv[1];
            let (mut sl, mut sr) = (0f32, 0f32);
            for t in lo..=hi {
                let wt = weight(k, x - t as f64, fc);
                sl += a[t as usize] * wt;
                sr += b[t as usize] * wt;
            }
            (sl, sr)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sinc_read_at_whole_frames_returns_the_samples() {
        let x: Vec<f32> = (0..200).map(|i| ((i as f32) * 0.37).sin()).collect();
        let b = SampleBuf::mono(x.clone(), 48000.0);
        for i in 40..160 {
            let (v, _) = b.read(i as f64, 1.0);
            // cutoff 0.475 passes this 0.059 cycles/sample sine unchanged
            assert!((v - x[i]).abs() < 2e-3, "at {i}: {v} vs {}", x[i]);
        }
    }

    #[test]
    fn every_table_row_fits_inside_the_guard() {
        // checked in release builds too, where the debug_assert in `tables` is off
        for (q, tb) in tables().iter().enumerate() {
            assert!(tb.half <= GUARD && tb.taps - tb.half <= GUARD, "table {q}: half {} taps {} guard {GUARD}", tb.half, tb.taps);
        }
    }

    #[test]
    fn table_reads_match_tap_by_tap_reads_up_to_the_last_frame() {
        // the table path and the tap-by-tap path read the same kernel; near the end of the
        // sample, every ratio (every table) must still give the kernel's value
        let x: Vec<f32> = (0..300).map(|i| ((i as f32) * 0.11).sin() * 0.8).collect();
        let b = SampleBuf::mono(x.clone(), 48000.0);
        let k = kernel();
        for q in 0..=UP_TABLES {
            let r = if q == 0 { 0.7 } else { 1.0 + (q as f64 - 0.5) / UP_TABLES as f64 };
            let fc = table_for(r).fc;
            for s in 0..40 {
                let pos = 299.0 - s as f64 * 0.37;
                let (v, _) = b.read(pos, r);
                let mut want = 0f64;
                for (t, &xt) in x.iter().enumerate() {
                    want += xt as f64 * weight(k, pos - t as f64, fc) as f64;
                }
                assert!((v as f64 - want).abs() < 1e-4, "ratio {r} at {pos}: {v} vs {want}");
            }
        }
    }

    #[test]
    fn table_weights_match_the_kernel() {
        // the summed weight error bounds the error of a full-scale read
        let i0b = bessel_i0(BETA);
        let mut worst = 0f64;
        for tb in tables() {
            for s in 0..997 {
                let frac = (s as f64 + 0.5) / 997.0;
                let u = frac * tb.phases as f64;
                let p = (u as usize).min(tb.phases - 1);
                let f = u - p as f64;
                let mut err = 0f64;
                for j in 0..tb.taps {
                    let a = tb.w[p * tb.taps + j] as f64;
                    let b = tb.w[(p + 1) * tb.taps + j] as f64;
                    let d = frac + tb.half as f64 - 1.0 - j as f64;
                    let exact = 2.0 * tb.fc * kernel_exact(d * 2.0 * tb.fc, i0b);
                    err += (a + (b - a) * f - exact).abs();
                }
                worst = worst.max(err);
            }
        }
        let db = 20.0 * worst.log10();
        println!("sinc table: worst summed weight error {db:.1} dB");
        assert!(db < -90.0, "{db:.1} dB");
    }

    #[test]
    fn halved_copy_keeps_low_content() {
        let x: Vec<f32> = (0..4000).map(|i| (2.0 * std::f32::consts::PI * 0.01 * i as f32).sin()).collect();
        let b = SampleBuf::mono(x.clone(), 48000.0);
        // ratio 2 reads the first copy; frame 2000 of the original
        let (v, _) = b.read(2000.0, 2.0);
        assert!((v - x[2000]).abs() < 5e-3, "{v} vs {}", x[2000]);
    }
}
