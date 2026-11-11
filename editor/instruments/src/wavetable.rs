//! Wavetables: a row of single-cycle frames, played at a position between frames, with
//! band-limited copies (mip-maps) so no harmonic goes past what the output rate can hold.
//!
//! Each copy keeps the harmonics up to a limit: 512, then half-octave steps down to 1. The
//! oscillator picks the copy whose top harmonic stays under the alias limit at the note's
//! frequency. Copies are stored at 32 samples per top harmonic (at least 8 for the 512-harmonic
//! copy), so the images of linear reading stay far under the harmonics.
//!
//! The factory tables are our own, built from formulas: Analog (sine to triangle to saw to square
//! to thin pulse), Vowel (sung vowels a, e, i, o, u), Talk (a moving resonance, for talking
//! basses), FM (two-operator FM, index 0 to 8) and Sync (hard-sync saw, slave 1x to 8x).

use crate::fft::{fft, ifft};
use std::sync::OnceLock;

pub const MAX_HARM: usize = 512;
const LEVELS: usize = 19;

#[derive(Clone, Debug)]
struct Level {
    harm: usize,
    len: usize,
    /// frames * (len + 1): each frame has one wrap-around sample at the end
    data: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct Wavetable {
    pub name: String,
    frames: usize,
    levels: Vec<Level>,
}

/// Harmonic limit of copy `l`: 512 / 2^(l/2).
fn harm_of(l: usize) -> usize {
    ((MAX_HARM as f64) / 2f64.powf(l as f64 / 2.0)).floor().max(1.0) as usize
}

impl Wavetable {
    /// From frames given as harmonic spectra: `spectra[f][h]` is (cos, sin) amplitude of
    /// harmonic h+1.
    pub fn from_spectra(name: &str, spectra: &[Vec<(f64, f64)>]) -> Wavetable {
        assert!(!spectra.is_empty());
        let frames = spectra.len();
        let mut levels = Vec::with_capacity(LEVELS);
        for l in 0..LEVELS {
            let harm = harm_of(l);
            let len = (32 * harm).next_power_of_two().clamp(256, 4096);
            let mut data = Vec::with_capacity(frames * (len + 1));
            for sp in spectra {
                let mut re = vec![0f64; len];
                let mut im = vec![0f64; len];
                for (h, &(c, s)) in sp.iter().enumerate().take(harm.min(len / 2 - 1)) {
                    let k = h + 1;
                    // x(t) = c cos + s sin  =>  X[k] = n/2 (c - i s), X[n-k] = conj
                    re[k] = c * len as f64 / 2.0;
                    im[k] = -s * len as f64 / 2.0;
                    re[len - k] = re[k];
                    im[len - k] = -im[k];
                }
                ifft(&mut re, &mut im);
                data.extend(re.iter().map(|&v| v as f32));
                data.push(re[0] as f32);
            }
            levels.push(Level { harm, len, data });
        }
        Wavetable { name: name.to_string(), frames, levels }
    }

    /// From single-cycle frames in the time domain (any power-of-two length, the same for all).
    pub fn from_cycles(name: &str, cycles: &[Vec<f32>]) -> Wavetable {
        let spectra: Vec<Vec<(f64, f64)>> = cycles
            .iter()
            .map(|c| {
                let n = c.len();
                assert!(n.is_power_of_two() && n >= 8);
                let mut re: Vec<f64> = c.iter().map(|&v| v as f64).collect();
                let mut im = vec![0f64; n];
                fft(&mut re, &mut im);
                (1..(n / 2).min(MAX_HARM + 1)).map(|k| (2.0 * re[k] / n as f64, -2.0 * im[k] / n as f64)).collect()
            })
            .collect();
        Wavetable::from_spectra(name, &spectra)
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    /// The copy for a phase step `inc` (cycles per sample) with harmonics allowed up to `limit`
    /// cycles per sample.
    #[inline]
    pub fn level_for(&self, inc: f64, limit: f64) -> usize {
        let inc = inc.abs().max(1e-9);
        // first level whose top harmonic times inc stays under the limit
        let need = limit / inc; // harmonics allowed
        if need >= MAX_HARM as f64 {
            return 0;
        }
        let l = (2.0 * (MAX_HARM as f64 / need).log2()).ceil().max(0.0) as usize;
        let mut l = l.min(LEVELS - 1);
        while l + 1 < LEVELS && self.levels[l].harm as f64 > need {
            l += 1;
        }
        while l > 0 && self.levels[l - 1].harm as f64 <= need {
            l -= 1;
        }
        l
    }

    /// Whether `level_for(inc, limit)` is `level`, checked without working it out: `level_for`
    /// gives the first copy whose top harmonic is at most the harmonics allowed (the last copy
    /// if none is), so `level` is the answer when its top harmonic fits and the one before it
    /// does not.
    #[inline]
    pub fn level_holds(&self, level: usize, inc: f64, limit: f64) -> bool {
        let inc = inc.abs().max(1e-9);
        let need = limit / inc;
        if level >= LEVELS {
            return false;
        }
        let fits = |l: usize| self.levels[l].harm as f64 <= need;
        (fits(level) || level == LEVELS - 1) && (level == 0 || !fits(level - 1))
    }

    /// The two frames around table position `pos` (0..1) in copy `level`, for reading many
    /// phases at one position (unison voices). `FramePair::read` gives the same values as
    /// `read`.
    #[inline]
    pub fn frames_at(&self, level: usize, pos: f32) -> FramePair<'_> {
        let lv = &self.levels[level];
        let last = self.frames - 1;
        let fp = pos.clamp(0.0, 1.0) * last as f32;
        // 32-bit conversions: the same values as through usize (fp is 0..frames or NaN, which
        // both turn into 0), without the slower 64-bit unsigned conversions
        let f0 = (fp as i32).min(last as i32);
        let ff = fp - f0 as f32;
        let f0 = f0 as usize;
        let f1 = (f0 + 1).min(last);
        let stride = lv.len + 1;
        FramePair { a: &lv.data[f0 * stride..(f0 + 1) * stride], b: &lv.data[f1 * stride..(f1 + 1) * stride], ff, one: ff <= 0.0 || f0 == f1 }
    }

    /// Value at `phase` (0..1) and table position `pos` (0..1) in copy `level`.
    #[inline]
    pub fn read(&self, level: usize, pos: f32, phase: f64) -> f32 {
        let lv = &self.levels[level];
        let fp = pos.clamp(0.0, 1.0) * (self.frames - 1) as f32;
        let f0 = (fp as usize).min(self.frames - 1);
        let f1 = (f0 + 1).min(self.frames - 1);
        let ff = fp - f0 as f32;
        let x = phase * lv.len as f64;
        let i = (x as usize).min(lv.len - 1);
        let t = (x - i as f64) as f32;
        let stride = lv.len + 1;
        let a = &lv.data[f0 * stride + i..f0 * stride + i + 2];
        let va = a[0] + (a[1] - a[0]) * t;
        if ff <= 0.0 || f0 == f1 {
            return va;
        }
        let b = &lv.data[f1 * stride + i..f1 * stride + i + 2];
        let vb = b[0] + (b[1] - b[0]) * t;
        va + (vb - va) * ff
    }

    /// The table for drawing: at most `frames` cycles at evenly spaced table positions (the
    /// first and last frame included), each `samples` values of one cycle of the full-band copy.
    /// Each value is the average of the cycle over its share of the phase, centred on
    /// `i / samples`, so sharp edges don't alias into the drawing. Values are in -1..1: a table
    /// that goes past 1 anywhere is scaled down by its peak, so its frames keep their levels
    /// against each other.
    pub fn drawing(&self, frames: usize, samples: usize) -> Vec<Vec<f32>> {
        let n = frames.min(self.frames).max(1);
        let samples = samples.max(1);
        let peak = self.levels[0].data.iter().fold(0f32, |m, v| m.max(v.abs()));
        let scale = if peak > 1.0 { 1.0 / peak } else { 1.0 };
        // points averaged per value
        const SUB: usize = 32;
        (0..n)
            .map(|f| {
                let pos = if n == 1 { 0.0 } else { f as f32 / (n - 1) as f32 };
                (0..samples)
                    .map(|i| {
                        let sum: f64 = (0..SUB)
                            .map(|k| {
                                let ph = (i as f64 + (k as f64 + 0.5) / SUB as f64 - 0.5) / samples as f64;
                                self.read(0, pos, ph.rem_euclid(1.0)) as f64
                            })
                            .sum();
                        ((sum / SUB as f64) as f32 * scale).clamp(-1.0, 1.0)
                    })
                    .collect()
            })
            .collect()
    }
}

/// Two neighbouring frames of one copy (from `Wavetable::frames_at`).
pub struct FramePair<'a> {
    /// Each frame is the copy's length plus one wrap-around sample.
    a: &'a [f32],
    b: &'a [f32],
    ff: f32,
    /// Only frame `a` counts.
    one: bool,
}

impl FramePair<'_> {
    /// Value at `phase` (0..1).
    #[inline]
    pub fn read(&self, phase: f64) -> f32 {
        let a = self.a;
        let len = a.len() - 1;
        let x = phase * len as f64;
        // the same index as `(x as usize).min(len - 1)` for every x (negative and NaN give 0),
        // through a 32-bit conversion
        let i = ((x as i32).max(0) as usize).min(len - 1);
        let t = (x - i as i32 as f64) as f32;
        let va = a[i] + (a[i + 1] - a[i]) * t;
        if self.one {
            return va;
        }
        let b = &self.b[..a.len()];
        let vb = b[i] + (b[i + 1] - b[i]) * t;
        va + (vb - va) * self.ff
    }

    /// `read` at four phases at once, with the same operations lane by lane. Phases in 0..1
    /// give the values `read` gives; any other lane reads somewhere inside the frame.
    ///
    /// # Safety
    /// Call only from code compiled with AVX2 enabled, on a CPU that has it.
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    pub unsafe fn read4(&self, phase: std::arch::x86_64::__m256d) -> std::arch::x86_64::__m128 {
        use std::arch::x86_64::*;
        let len = self.a.len() - 1;
        let x = _mm256_mul_pd(phase, _mm256_set1_pd(len as f64));
        let i = _mm_min_epi32(_mm_max_epi32(_mm256_cvttpd_epi32(x), _mm_setzero_si128()), _mm_set1_epi32(len as i32 - 1));
        let t = _mm256_cvtpd_ps(_mm256_sub_pd(x, _mm256_cvtepi32_pd(i)));
        let mut ix = [0i32; 4];
        _mm_storeu_si128(ix.as_mut_ptr() as *mut __m128i, i);
        let (a0, a1) = pairs(self.a, &ix);
        let va = _mm_add_ps(a0, _mm_mul_ps(_mm_sub_ps(a1, a0), t));
        if self.one {
            return va;
        }
        let (b0, b1) = pairs(&self.b[..self.a.len()], &ix);
        let vb = _mm_add_ps(b0, _mm_mul_ps(_mm_sub_ps(b1, b0), t));
        _mm_add_ps(va, _mm_mul_ps(_mm_sub_ps(vb, va), _mm_set1_ps(self.ff)))
    }
}

/// Samples `f[i]` and `f[i + 1]` for four indices, each pair in one 64-bit load.
///
/// # Safety
/// AVX2 code only (see `FramePair::read4`); every `i + 1` must be inside `f`.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn pairs(f: &[f32], ix: &[i32; 4]) -> (std::arch::x86_64::__m128, std::arch::x86_64::__m128) {
    use std::arch::x86_64::*;
    let p = f.as_ptr();
    let lo = _mm_loadh_pd(_mm_load_sd(p.add(ix[0] as usize) as *const f64), p.add(ix[1] as usize) as *const f64);
    let hi = _mm_loadh_pd(_mm_load_sd(p.add(ix[2] as usize) as *const f64), p.add(ix[3] as usize) as *const f64);
    let (lo, hi) = (_mm_castpd_ps(lo), _mm_castpd_ps(hi));
    (_mm_shuffle_ps::<0b10_00_10_00>(lo, hi), _mm_shuffle_ps::<0b11_01_11_01>(lo, hi))
}

/// Factory table names, in index order.
pub const FACTORY: [&str; 5] = ["Analog", "Vowel", "Talk", "FM", "Sync"];

const FRAMES: usize = 32;

fn lerp_spec(a: &[(f64, f64)], b: &[(f64, f64)], t: f64) -> Vec<(f64, f64)> {
    a.iter().zip(b).map(|(x, y)| (x.0 + (y.0 - x.0) * t, x.1 + (y.1 - x.1) * t)).collect()
}

fn keyframes(keys: &[Vec<(f64, f64)>]) -> Vec<Vec<(f64, f64)>> {
    (0..FRAMES)
        .map(|f| {
            let x = f as f64 / (FRAMES - 1) as f64 * (keys.len() - 1) as f64;
            let i = (x as usize).min(keys.len() - 2);
            lerp_spec(&keys[i], &keys[i + 1], x - i as f64)
        })
        .collect()
}

fn analog() -> Wavetable {
    let h = |f: &dyn Fn(usize) -> f64| -> Vec<(f64, f64)> { (1..=MAX_HARM).map(|k| (0.0, f(k))).collect() };
    let pi = std::f64::consts::PI;
    let sine = h(&|k| if k == 1 { 1.0 } else { 0.0 });
    let tri = h(&|k| if k % 2 == 1 { 8.0 / (pi * pi * (k * k) as f64) * if (k / 2) % 2 == 0 { 1.0 } else { -1.0 } } else { 0.0 });
    let saw = h(&|k| 2.0 / (pi * k as f64) * if k % 2 == 1 { 1.0 } else { -1.0 });
    // pulse of width w: harmonics (4/(pi k)) sin(pi k w), as cosine terms keep the shape centred
    // a pulse of width w centred on phase 0: cosine terms 4 sin(pi k w) / (pi k); w = 0.5 is the square
    let pulse = |w: f64| -> Vec<(f64, f64)> { (1..=MAX_HARM).map(|k| (4.0 / (pi * k as f64) * (pi * k as f64 * w).sin(), 0.0)).collect() };
    Wavetable::from_spectra("Analog", &keyframes(&[sine, tri, saw, pulse(0.5), pulse(0.25), pulse(0.1)]))
}

/// Harmonic amplitudes of a sung vowel on a 110 Hz voice: a falling source through formant peaks.
fn vowel(formants: &[(f64, f64, f64)]) -> Vec<(f64, f64)> {
    let f0 = 110.0;
    (1..=MAX_HARM)
        .map(|k| {
            let f = k as f64 * f0;
            let src = 1.0 / (k as f64).powf(1.1);
            let mut g = 0.02;
            for &(fc, bw, amp) in formants {
                let x = (f - fc) / (bw * 0.5);
                g += amp / (1.0 + x * x);
            }
            (0.0, src * g * if k % 2 == 1 { 1.0 } else { -1.0 })
        })
        .collect()
}

fn vowels() -> Wavetable {
    // (Hz, bandwidth Hz, level) for F1..F3, after Peterson and Barney's average adult values
    let a = vowel(&[(730.0, 90.0, 1.0), (1090.0, 110.0, 0.5), (2440.0, 170.0, 0.25)]);
    let e = vowel(&[(530.0, 70.0, 1.0), (1840.0, 120.0, 0.45), (2480.0, 170.0, 0.3)]);
    let i = vowel(&[(270.0, 60.0, 1.0), (2290.0, 120.0, 0.35), (3010.0, 200.0, 0.3)]);
    let o = vowel(&[(570.0, 80.0, 1.0), (840.0, 90.0, 0.6), (2410.0, 170.0, 0.15)]);
    let u = vowel(&[(300.0, 60.0, 1.0), (870.0, 90.0, 0.4), (2240.0, 170.0, 0.1)]);
    Wavetable::from_spectra("Vowel", &keyframes(&[a, e, i, o, u]))
}

fn talk() -> Wavetable {
    // a saw-like source with one resonance whose harmonic number moves from 2 to 40
    let frames: Vec<Vec<(f64, f64)>> = (0..FRAMES)
        .map(|f| {
            let c = 2.0 * 20f64.powf(f as f64 / (FRAMES - 1) as f64);
            (1..=MAX_HARM)
                .map(|k| {
                    let x = (k as f64 - c) / (0.25 * c + 1.0);
                    let g = 0.25 + 3.0 / (1.0 + x * x);
                    (0.0, g / k as f64 * if k % 2 == 1 { 1.0 } else { -0.6 })
                })
                .collect()
        })
        .collect();
    Wavetable::from_spectra("Talk", &frames)
}

fn fm() -> Wavetable {
    let n = 4096;
    let cycles: Vec<Vec<f32>> = (0..FRAMES)
        .map(|f| {
            let index = 8.0 * f as f64 / (FRAMES - 1) as f64;
            (0..n)
                .map(|i| {
                    let t = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
                    (t + index * t.sin()).sin() as f32
                })
                .collect()
        })
        .collect();
    Wavetable::from_cycles("FM", &cycles)
}

fn sync() -> Wavetable {
    // the naive sync saw is rendered with many points so its folded energy is tiny, then the
    // table keeps only harmonics up to 512
    let n = 16384;
    let cycles: Vec<Vec<f32>> = (0..FRAMES)
        .map(|f| {
            let ratio = 1.0 + 7.0 * f as f64 / (FRAMES - 1) as f64;
            (0..n)
                .map(|i| {
                    let p = i as f64 / n as f64;
                    let s = (p * ratio).fract();
                    (2.0 * s - 1.0) as f32 * 0.8
                })
                .collect()
        })
        .collect();
    Wavetable::from_cycles("Sync", &cycles)
}

/// The factory tables, built once on first use (off the audio thread: `Synth::new` touches them).
pub fn factory() -> &'static [Wavetable] {
    static T: OnceLock<Vec<Wavetable>> = OnceLock::new();
    T.get_or_init(|| vec![analog(), vowels(), talk(), fm(), sync()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saw_frame_matches_a_band_limited_saw() {
        let pi = std::f64::consts::PI;
        let saw: Vec<(f64, f64)> = (1..=MAX_HARM).map(|k| (0.0, -2.0 / (pi * k as f64))).collect();
        let t = Wavetable::from_spectra("saw", &[saw]);
        let lvl = t.level_for(0.01, 0.5); // harmonics up to 50
        assert!(t.levels[lvl].harm <= 50);
        let mut worst = 0f64;
        for i in 0..64 {
            let ph = (i as f64 + 0.37) / 64.0;
            let mut want = 0.0;
            for k in 1..=t.levels[lvl].harm {
                want -= 2.0 / (pi * k as f64) * (2.0 * pi * k as f64 * ph).sin();
            }
            worst = worst.max((t.read(lvl, 0.0, ph) as f64 - want).abs());
        }
        assert!(worst < 0.01, "worst {worst}");
    }

    #[test]
    fn cycles_round_trip() {
        let c: Vec<f32> = (0..256).map(|i| (2.0 * std::f64::consts::PI * i as f64 / 256.0).sin() as f32).collect();
        let t = Wavetable::from_cycles("sine", &[c]);
        for i in 0..50 {
            let ph = i as f64 / 50.0;
            let want = (2.0 * std::f64::consts::PI * ph).sin() as f32;
            assert!((t.read(0, 0.0, ph) - want).abs() < 1e-3);
        }
        // every factory table builds and reads finite values
        for ft in factory() {
            for l in 0..LEVELS {
                assert!(t.read(0, 0.5, 0.3).is_finite() && ft.read(l, 0.7, 0.91).is_finite());
            }
        }
    }

    #[test]
    fn drawings_have_the_asked_shape_and_stay_in_range() {
        for t in factory() {
            let d = t.drawing(16, 96);
            assert_eq!(d.len(), 16.min(t.frames()), "{}", t.name);
            for f in &d {
                assert_eq!(f.len(), 96);
                assert!(f.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)), "{}", t.name);
            }
            // something to draw in every table
            assert!(d.iter().flatten().fold(0f32, |m, v| m.max(v.abs())) > 0.1, "{}", t.name);
        }
        // the first frame of Analog is a sine, the last a thin pulse
        let a = factory()[0].drawing(16, 96);
        // the table's pulses go past 1, so the whole table is scaled down by its peak
        let peak = a.iter().flatten().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.8 && peak <= 1.0, "the loudest frame comes near 1: {peak}");
        let amp = a[0].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(amp > 0.2 && amp < 1.0, "the sine keeps its level against the pulses: {amp}");
        for (i, v) in a[0].iter().enumerate() {
            let want = (2.0 * std::f64::consts::PI * i as f64 / 96.0).sin() as f32;
            // the average over 1/96 of a cycle is a little under the sine's value
            assert!((v / amp - want).abs() < 0.01, "sample {i}: {} against {want}", v / amp);
        }
        assert_ne!(a[0], a[15]);
        // a single-frame table gives one frame, however many are asked for
        let one = Wavetable::from_cycles("one", &[(0..64).map(|i| if i < 32 { 0.5 } else { -0.5 }).collect()]);
        assert_eq!(one.drawing(16, 8).len(), 1);
    }

    #[test]
    fn the_synth_lists_the_tables_in_factory_order() {
        use engine::Device;
        let s = crate::Synth::new();
        let tables: Vec<_> = s.params().into_iter().filter(|p| p.name.ends_with(" table")).collect();
        assert!(!tables.is_empty());
        for p in tables {
            assert_eq!(p.unit, FACTORY.join(", "), "{}", p.name);
            assert_eq!(p.steps, Some(FACTORY.len() as u32));
        }
        assert_eq!(factory().iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), FACTORY);
    }

    #[test]
    fn levels_stay_under_the_limit() {
        let t = &factory()[0];
        for inc in [0.0001, 0.001, 0.01, 0.05, 0.2, 0.45] {
            let l = t.level_for(inc, 0.5);
            assert!(t.levels[l].harm as f64 * inc <= 0.5 + 1e-9 || l == LEVELS - 1, "inc {inc}");
            if l > 0 {
                assert!(t.levels[l - 1].harm as f64 * inc > 0.5, "inc {inc} could use a richer copy");
            }
        }
    }
}
