//! The figures `levels` prints for one stereo signal: level, loudness, width, the share of the
//! energy in each band and the clip count. The `levels` tool (`editor/core`) prints them for the
//! mix and each stem of a render; a render made for the checks works out each stem's line here,
//! from memory, and keeps it in place of the stem's WAV (`engine::stem_figures`).

use crate::analysis::{peak_db, rms_db, short_term_lufs};
use crate::measure::fft::Rfft;
use crate::resample::true_peak_db;


/// The bands the spectrum splits into: name and edges in Hz.
pub const BANDS: [(&str, f64, f64); 7] = [
    ("sub", 20.0, 60.0),
    ("bass", 60.0, 250.0),
    ("low mid", 250.0, 500.0),
    ("mid", 500.0, 2000.0),
    ("upper mid", 2000.0, 4000.0),
    ("presence", 4000.0, 8000.0),
    ("air", 8000.0, 20000.0),
];

/// A sample this close to full scale or over it counts as clipped.
const CLIP_AT: f32 = 0.9995;

const FFT: usize = 4096;
/// At most this many windows are read per file, spread over its length.
const MAX_WINDOWS: usize = 300;

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub name: String,
    pub seconds: f64,
    /// dBFS; -inf for silence.
    pub peak: f64,
    pub true_peak: f64,
    pub rms: f64,
    /// Integrated loudness; None when the file is silent or shorter than 0.4 s.
    pub lufs: Option<f64>,
    /// The loudest 3 s, ungated; None for silence.
    pub loudest: Option<f64>,
    /// Side level against mid and mid plus side, in percent: 0 is mono, 50 is two unrelated channels.
    pub width: f64,
    /// Left against right, -1 to 1.
    pub corr: f64,
    /// Share of the energy in each of `BANDS`, in percent.
    pub bands: [f64; 7],
    pub clipped: usize,
}

/// Measure one stereo signal.
pub fn analyse(name: &str, l: &[f32], r: &[f32], sr: u32) -> Report {
    let n = l.len().min(r.len());
    let (l, r) = (&l[..n], &r[..n]);
    let peak = peak_db([l, r]);
    let silent = !peak.is_finite() || peak < -120.0;
    let inter: Vec<f32> = l.iter().zip(r).flat_map(|(a, b)| [*a, *b]).collect();
    let lufs = Some(engine_lufs(&inter, sr)).filter(|v| v.is_finite());
    let loudest = Some(short_term_lufs([l, r], sr as f64, 3.0)).filter(|v| *v > -119.0);
    let (mut mm, mut ss, mut ll, mut rr, mut lr) = (0f64, 0f64, 0f64, 0f64, 0f64);
    let mut clipped = 0usize;
    let mut run = false;
    for (a, b) in l.iter().zip(r) {
        let (a, b) = (*a as f64, *b as f64);
        let (m, s) = ((a + b) / 2.0, (a - b) / 2.0);
        mm += m * m;
        ss += s * s;
        ll += a * a;
        rr += b * b;
        lr += a * b;
        // a run of clipped samples counts once
        let hot = a.abs() >= CLIP_AT as f64 || b.abs() >= CLIP_AT as f64;
        if hot && !run {
            clipped += 1;
        }
        run = hot;
    }
    let (mrms, srms) = (mm.sqrt(), ss.sqrt());
    let width = if mrms + srms > 0.0 { 100.0 * srms / (mrms + srms) } else { 0.0 };
    let corr = if ll > 0.0 && rr > 0.0 { lr / (ll * rr).sqrt() } else { 0.0 };
    Report {
        name: name.to_string(),
        seconds: n as f64 / sr.max(1) as f64,
        peak: if silent { f64::NEG_INFINITY } else { peak },
        true_peak: if silent { f64::NEG_INFINITY } else { true_peak_db([l, r]) },
        rms: if silent { f64::NEG_INFINITY } else { rms_db([l, r]) },
        lufs,
        loudest,
        width,
        corr,
        bands: if silent { [0.0; 7] } else { band_shares(l, r, sr) },
        clipped,
    }
}

fn engine_lufs(inter: &[f32], sr: u32) -> f64 {
    engine::loudness::integrated_lufs(inter, sr)
}

/// The share of both channels' energy in each band, from Hann-windowed FFTs spread over the signal.
fn band_shares(l: &[f32], r: &[f32], sr: u32) -> [f64; 7] {
    let n = l.len();
    let mut out = [0f64; 7];
    if n < FFT {
        return out;
    }
    let mut fft = Rfft::new(FFT);
    let win: Vec<f64> = (0..FFT).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / FFT as f64).cos()).collect();
    let windows = (n / FFT).min(MAX_WINDOWS).max(1);
    let stride = if windows > 1 { (n - FFT) / (windows - 1) } else { 0 };
    let mut x = vec![0f64; FFT];
    let mut p = vec![0f64; FFT / 2 + 1];
    for w in 0..windows {
        let at = w * stride;
        // each channel on its own, so content that is only in the side doesn't cancel
        for ch in [l, r] {
            for i in 0..FFT {
                x[i] = ch[at + i] as f64 * win[i];
            }
            fft.power(&x, &mut p);
            for (k, v) in p.iter().enumerate() {
                let f = k as f64 * sr as f64 / FFT as f64;
                if let Some(b) = BANDS.iter().position(|(_, lo, hi)| f >= *lo && f < *hi) {
                    out[b] += v;
                }
            }
        }
    }
    let total: f64 = out.iter().sum();
    if total > 0.0 {
        for v in out.iter_mut() {
            *v = 100.0 * *v / total;
        }
    }
    out
}

fn db(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.1}")
    } else {
        "silent".to_string()
    }
}

/// One report as the text the agent reads.
pub fn line(r: &Report) -> String {
    if !r.peak.is_finite() {
        return format!("{}: silent", r.name);
    }
    let lufs = match (r.lufs, r.loudest) {
        (Some(a), Some(b)) => format!("{a:.1} LUFS (loudest 3 s {b:.1})"),
        (None, Some(b)) => format!("under 0.4 s long, loudest {b:.1} LUFS"),
        _ => "no loudness".to_string(),
    };
    let bands: Vec<String> = BANDS.iter().zip(r.bands).map(|((n, _, _), v)| format!("{n} {}", v.round() as i64)).collect();
    let clip = if r.clipped == 0 { "no clipping".to_string() } else { format!("clipped in {} places", r.clipped) };
    format!(
        "{}: peak {} dBFS, true peak {} dBTP, {lufs}, rms {} dB, width {:.0}% (correlation {:.2}), {clip}\n  energy by band, %: {}",
        r.name,
        db(r.peak),
        db(r.true_peak),
        db(r.rms),
        r.width,
        r.corr,
        bands.join(", ")
    )
}
