//! The genre check (port of `tools/music/framework/genre_check.py`): a rendered song against the
//! genre file's `[measured]` ranges. Every number is measured as `docs/music_research/tools/measure.js`
//! measures the reference tracks: BS.1770 loudness, Hann FFT band shares, stereo, and the movement
//! of the bass and mid bands in the loud bars. The lines it adds to the report are the Python
//! check's lines, character for character.

use super::fft::Rfft;
use music_model::py;
use std::f64::consts::PI;

pub const BANDS: [(&str, f64, f64); 5] = [("sub", 20.0, 60.0), ("low", 60.0, 250.0), ("mid", 250.0, 2000.0), ("presence", 2000.0, 6000.0), ("air", 6000.0, 16000.0)];

/// JavaScript `Math.round`: halves go up.
fn round_js(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// FFT size for 48 kHz, doubled for every doubling of the sample rate.
fn scale_n(n: usize, sr: f64) -> usize {
    let k = round_js((sr / 48000.0).log2()).max(0.0) as u32;
    n * 2usize.pow(k)
}

fn db(v: f64) -> f64 {
    10.0 * (v + 1e-20).log10()
}

/// measure.js `pct`: sorted, index floor(p / 100 * n), no interpolation.
fn pct(a: &[f64], p: f64) -> f64 {
    if a.is_empty() {
        return f64::NAN;
    }
    let mut s = a.to_vec();
    s.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    let i = ((p / 100.0 * s.len() as f64).floor() as usize).min(s.len() - 1);
    s[i]
}

fn corr(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let ma = a.iter().sum::<f64>() / n;
    let mb = b.iter().sum::<f64>() / n;
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (da, dbb) = (x - ma, y - mb);
        ab += da * dbb;
        aa += da * da;
        bb += dbb * dbb;
    }
    ab / (aa * bb + 1e-20).sqrt()
}

fn hann(n: usize) -> Vec<f64> {
    (0..n).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()).collect()
}

/// scipy.signal.lfilter with a[0] = 1 (transposed direct form II), in f64.
fn lfilter(b: [f64; 3], a: [f64; 3], x: &[f64]) -> Vec<f64> {
    let (mut z1, mut z2) = (0.0, 0.0);
    x.iter()
        .map(|&xi| {
            let y = b[0] * xi + z1;
            z1 = b[1] * xi - a[1] * y + z2;
            z2 = b[2] * xi - a[2] * y;
            y
        })
        .collect()
}

/// BS.1770 K-weighting with the coefficients measure.js computes for any sample rate.
fn k_weight(x: &[f64], sr: f64) -> Vec<f64> {
    let (f0, g, q) = (1681.974450955533f64, 3.999843853973347f64, 0.7071752369554196f64);
    let k = (PI * f0 / sr).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let sb = [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0];
    let sa = [1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
    let (f0, q) = (38.13547087602444f64, 0.5003270373238773f64);
    let k = (PI * f0 / sr).tan();
    let d = 1.0 + k / q + k * k;
    let hb = [1.0, -2.0, 1.0];
    let ha = [1.0, 2.0 * (k * k - 1.0) / d, (1.0 - k / q + k * k) / d];
    lfilter(hb, ha, &lfilter(sb, sa, x))
}

/// measure.js loudness numbers; None where Python has None.
#[derive(Clone, Debug, Default)]
pub struct Loudness {
    pub integrated_lufs: Option<f64>,
    pub short_term_range_lu: Option<f64>,
    pub short_term_max_lufs: Option<f64>,
    pub momentary_max_lu_over_integrated: f64,
    pub sample_peak_dbfs: f64,
    pub peak_to_loudness_db: f64,
}

fn lufs_of(e: f64) -> f64 {
    -0.691 + 10.0 * (e + 1e-20).log10()
}

pub fn loudness(l: &[f64], r: &[f64], sr: f64) -> Loudness {
    let kl = k_weight(l, sr);
    let kr = k_weight(r, sr);
    let mut c = Vec::with_capacity(kl.len() + 1);
    c.push(0.0);
    let mut acc = 0.0;
    for i in 0..kl.len() {
        acc += kl[i] * kl[i] + kr[i] * kr[i];
        c.push(acc);
    }
    let block_ms = |length: usize, hop: usize| -> Vec<f64> {
        let mut out = vec![];
        let mut s = 0;
        while s + length <= kl.len() {
            out.push((c[s + length] - c[s]) / length as f64);
            s += hop;
        }
        out
    };
    let m = block_ms(round_js(0.4 * sr) as usize, round_js(0.1 * sr) as usize);
    let ab: Vec<f64> = m.iter().copied().filter(|e| lufs_of(*e) > -70.0).collect();
    let mut out = Loudness::default();
    if ab.is_empty() {
        return out;
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let rel = lufs_of(mean(&ab)) - 10.0;
    let gated: Vec<f64> = ab.iter().copied().filter(|e| lufs_of(*e) > rel).collect();
    let integrated = lufs_of(mean(&gated));
    let st: Vec<f64> = if kl.len() as f64 >= 3.0 * sr { block_ms((3.0 * sr) as usize, round_js(sr) as usize).iter().map(|e| lufs_of(*e)).collect() } else { vec![] };
    let st: Vec<f64> = st.into_iter().filter(|v| *v > -70.0).collect();
    let gst: Vec<f64> = st.iter().copied().filter(|v| *v > integrated - 20.0).collect();
    let peak = l.iter().chain(r).fold(0f64, |m, v| m.max(v.abs()));
    let peak_db = 20.0 * (peak + 1e-20).log10();
    out.integrated_lufs = Some(integrated);
    out.short_term_range_lu = if gst.is_empty() { None } else { Some(pct(&gst, 95.0) - pct(&gst, 10.0)) };
    out.short_term_max_lufs = st.iter().copied().fold(None, |m: Option<f64>, v| Some(m.map_or(v, |x| x.max(v))));
    out.momentary_max_lu_over_integrated = m.iter().map(|e| lufs_of(*e)).fold(f64::NEG_INFINITY, f64::max) - integrated;
    out.sample_peak_dbfs = peak_db;
    out.peak_to_loudness_db = peak_db - integrated;
    out
}

/// Band shares, centroid and stereo numbers; present when at least one frame has energy.
#[derive(Clone, Debug)]
pub struct Spectrum {
    pub bands_percent: [f64; 5],
    pub centroid_hz: f64,
    pub side_to_mid_db: [f64; 5],
    pub stereo_correlation: f64,
}

fn band_of(n: usize, sr: f64) -> Vec<i32> {
    let half = n / 2;
    let mut band = vec![-1; half + 1];
    for k in 0..=half {
        let f = k as f64 * sr / n as f64;
        for (b, (_, lo, hi)) in BANDS.iter().enumerate() {
            if f >= *lo && f < *hi {
                band[k] = b as i32;
            }
        }
    }
    band
}

pub fn spectrum(l: &[f64], r: &[f64], sr: f64) -> Option<Spectrum> {
    let mono: Vec<f64> = l.iter().zip(r).map(|(a, b)| (a + b) / 2.0).collect();
    let side: Vec<f64> = l.iter().zip(r).map(|(a, b)| (a - b) / 2.0).collect();
    let n = scale_n(8192, sr);
    let hop = n / 4;
    let half = n / 2;
    let freqs: Vec<f64> = (0..=half).map(|k| k as f64 * sr / n as f64).collect();
    let band = band_of(n, sr);
    let win = hann(n);
    let mut fft = Rfft::new(n);
    let (mut shares, mut mid_e, mut side_e) = ([0f64; 5], [0f64; 5], [0f64; 5]);
    let mut cents = vec![];
    let mut frames = 0usize;
    let (mut buf, mut p) = (vec![0.0; n], vec![0.0; half + 1]);
    let mut start = 0;
    while start + n <= mono.len() {
        for i in 0..n {
            buf[i] = mono[start + i] * win[i];
        }
        fft.power(&buf, &mut p);
        let mut b = [0f64; 5];
        let (mut tot, mut wsum) = (0.0, 0.0);
        for k in 1..=half {
            tot += p[k];
            wsum += p[k] * freqs[k];
            if band[k] >= 0 {
                b[band[k] as usize] += p[k];
            }
        }
        let bt: f64 = b.iter().sum();
        if bt > 1e-12 {
            for k in 0..5 {
                shares[k] += b[k] / bt;
                mid_e[k] += b[k];
            }
            cents.push(wsum / tot);
            if frames % 4 == 0 {
                for i in 0..n {
                    buf[i] = side[start + i] * win[i];
                }
                fft.power(&buf, &mut p);
                for k in 1..=half {
                    if band[k] >= 0 {
                        side_e[band[k] as usize] += p[k] * 4.0;
                    }
                }
            }
            frames += 1;
        }
        start += hop;
    }
    if frames == 0 {
        return None;
    }
    let m = l.len().min((30.0 * sr * 4.0) as usize);
    let mut bands_percent = [0f64; 5];
    let mut side_to_mid_db = [0f64; 5];
    for k in 0..5 {
        bands_percent[k] = shares[k] / frames as f64 * 100.0;
        side_to_mid_db[k] = db(side_e[k]) - db(mid_e[k]);
    }
    Some(Spectrum { bands_percent, centroid_hz: round_js(pct(&cents, 50.0)), side_to_mid_db, stereo_correlation: corr(&l[..m], &r[..m]) })
}

/// Bar start times from the known tempo; the last entry only closes the last bar.
pub fn bar_starts(duration_s: f64, bpm: f64, first_bar_s: f64, beats_per_bar: f64) -> Vec<f64> {
    let bar_s = beats_per_bar * 60.0 / bpm;
    let k = ((duration_s - first_bar_s) / bar_s + 1e-9).floor() as i64 + 1;
    (0..k.max(0)).map(|i| first_bar_s + i as f64 * bar_s).collect()
}

/// Per bar: dB of the mean 30-16000 Hz frame power, relative to the loudest bar, whole dB.
fn energy_per_bar(mono: &[f64], sr: f64, starts: &[f64]) -> Vec<f64> {
    let n = scale_n(1024, sr);
    let hop = n / 4;
    let fps = sr / hop as f64;
    let a_bin = ((30.0 * n as f64 / sr).ceil() as usize).max(1);
    let z_bin = (16000.0 * n as f64 / sr).floor() as usize;
    let win = hann(n);
    let mut fft = Rfft::new(n);
    let (mut buf, mut p) = (vec![0.0; n], vec![0.0; n / 2 + 1]);
    let mut env = vec![];
    let mut s = 0;
    while s + n <= mono.len() {
        for i in 0..n {
            buf[i] = mono[s + i] * win[i];
        }
        fft.power(&buf, &mut p);
        env.push(p[a_bin..=z_bin].iter().sum::<f64>());
        s += hop;
    }
    let mut out = vec![];
    for b in 0..starts.len().saturating_sub(1) {
        let a = round_js(starts[b] * fps) as usize;
        let z = round_js(starts[b + 1] * fps) as usize;
        let hi = z.min(env.len());
        let sum: f64 = if a < hi { env[a..hi].iter().sum() } else { 0.0 };
        out.push(db(sum / (z.saturating_sub(a)).max(1) as f64));
    }
    if out.is_empty() {
        return out;
    }
    let top = out.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    out.iter().map(|v| round_js(v - top)).collect()
}

#[derive(Clone, Debug)]
pub struct Movement {
    pub centroid_p50: f64,
    pub timbre_change: f64,
    pub brightness_level_corr: f64,
}

#[derive(Clone, Debug)]
pub struct MovementInLoudBars {
    pub loud_bars: usize,
    pub bass: Option<Movement>,
    pub growl: Option<Movement>,
}

fn movement(mono: &[f64], sr: f64, starts: &[f64], energy: &[f64]) -> Option<MovementInLoudBars> {
    let n = scale_n(4096, sr);
    let hop = n / 8;
    let loud: Vec<usize> = energy.iter().enumerate().filter(|(_, e)| **e >= -3.0).map(|(i, _)| i).collect();
    if loud.is_empty() {
        return None;
    }
    let freqs: Vec<f64> = (0..=n / 2).map(|k| k as f64 * sr / n as f64).collect();
    let specs = [("bass", 40.0, 250.0), ("growl", 250.0, 3000.0)];
    let ranges: Vec<(usize, usize)> = specs.iter().map(|(_, lo, hi)| ((lo * n as f64 / sr).ceil() as usize, (hi * n as f64 / sr).floor() as usize)).collect();
    // per band, per loud bar: the frames' power in the band (frames x bins, row-major)
    let mut per_bar: Vec<Vec<(Vec<f64>, usize)>> = vec![vec![]; 2];
    let win = hann(n);
    let mut fft = Rfft::new(n);
    let (mut buf, mut p) = (vec![0.0; n], vec![0.0; n / 2 + 1]);
    for &bar in &loud {
        let s0 = round_js(starts[bar] * sr) as i64;
        let s1 = round_js(starts[bar + 1] * sr) as i64;
        let last = (s1.min(mono.len() as i64)) - n as i64;
        let mut rows: Vec<Vec<f64>> = vec![vec![], vec![]];
        let mut count = 0;
        if last >= s0 {
            let mut s = s0;
            while s <= last {
                for i in 0..n {
                    buf[i] = mono[s as usize + i] * win[i];
                }
                fft.power(&buf, &mut p);
                for (bi, (a, z)) in ranges.iter().enumerate() {
                    rows[bi].extend_from_slice(&p[*a..=*z]);
                }
                count += 1;
                s += hop as i64;
            }
        }
        for bi in 0..2 {
            if count > 0 {
                per_bar[bi].push((std::mem::take(&mut rows[bi]), count));
            }
        }
    }
    let mut res = MovementInLoudBars { loud_bars: loud.len(), bass: None, growl: None };
    for (bi, (name, _, _)) in specs.iter().enumerate() {
        let (a, z) = ranges[bi];
        let w = z - a + 1;
        let (mut cent, mut lev, mut change) = (vec![], vec![], vec![]);
        for (rows, count) in &per_bar[bi] {
            let row = |i: usize| &rows[i * w..(i + 1) * w];
            for i in 0..*count {
                let band = row(i);
                let e: f64 = band.iter().sum();
                let wf: f64 = band.iter().zip(&freqs[a..=z]).map(|(p, f)| p * f).sum();
                cent.push(wf / (e + 1e-20));
                lev.push(db(e));
            }
            for i in 1..*count {
                let (cur, prev) = (row(i), row(i - 1));
                let dot: f64 = cur.iter().zip(prev).map(|(x, y)| (x * y).sqrt()).sum();
                let n1: f64 = cur.iter().sum();
                let n2: f64 = prev.iter().sum();
                change.push(1.0 - dot / (n1 * n2 + 1e-20).sqrt());
            }
        }
        if cent.is_empty() {
            continue;
        }
        let m = Movement {
            centroid_p50: round_js(pct(&cent, 50.0)),
            timbre_change: if change.is_empty() { f64::NAN } else { change.iter().sum::<f64>() / change.len() as f64 },
            brightness_level_corr: corr(&cent, &lev),
        };
        if *name == "bass" {
            res.bass = Some(m);
        } else {
            res.growl = Some(m);
        }
    }
    Some(res)
}

/// genre_check.measure: the measure.js numbers for a rendered song.
#[derive(Clone, Debug)]
pub struct Measured {
    pub loudness: Loudness,
    pub spectrum: Option<Spectrum>,
    pub movement: Option<MovementInLoudBars>,
}

/// `lines`: the bar lines in seconds from the audio start (the last closes the last bar), for a
/// song whose tempo or signature changes; None: equal bars of `beats_per_bar` beats at `bpm`.
pub fn measure(l: &[f64], r: &[f64], sr: f64, bpm: Option<f64>, first_bar_s: f64, beats_per_bar: f64, lines: Option<&[f64]>) -> Measured {
    let loud = loudness(l, r, sr);
    let spectrum = spectrum(l, r, sr);
    let mut movement_ = None;
    if let Some(b) = bpm.filter(|b| *b != 0.0) {
        let starts = match lines {
            Some(x) => x.to_vec(),
            None => bar_starts(l.len() as f64 / sr, b, first_bar_s, beats_per_bar),
        };
        let mono: Vec<f64> = l.iter().zip(r).map(|(a, b)| (a + b) / 2.0).collect();
        let energy = energy_per_bar(&mono, sr, &starts);
        movement_ = movement(&mono, sr, &starts, &energy);
    }
    Measured { loudness: loud, spectrum, movement: movement_ }
}

// ---------------------------------------------------------------- comparison with the genre
type Getter = fn(&Measured) -> Option<f64>;

struct Metric {
    key: &'static str,
    label: &'static str,
    unit: &'static str,
    floor: f64,
    limits: Option<(Option<f64>, Option<f64>)>,
    get: Getter,
    digits: usize,
}

fn band_get(k: usize) -> Getter {
    // fn pointers can't capture, so one function per index
    match k {
        0 => |m| m.spectrum.as_ref().map(|s| s.bands_percent[0]),
        1 => |m| m.spectrum.as_ref().map(|s| s.bands_percent[1]),
        2 => |m| m.spectrum.as_ref().map(|s| s.bands_percent[2]),
        3 => |m| m.spectrum.as_ref().map(|s| s.bands_percent[3]),
        _ => |m| m.spectrum.as_ref().map(|s| s.bands_percent[4]),
    }
}

fn metrics() -> Vec<(&'static str, Vec<Metric>)> {
    let nolim = None;
    let m = |key, label, unit, floor, limits, get: Getter, digits| Metric { key, label, unit, floor, limits, get, digits };
    let mut band_balance: Vec<Metric> = ["band_sub_percent", "band_low_percent", "band_mid_percent", "band_presence_percent", "band_air_percent"]
        .iter()
        .enumerate()
        .map(|(k, key)| m(*key, BANDS[k].0, "%", 1.0, Some((Some(0.0), Some(100.0))), band_get(k), 1))
        .collect();
    band_balance.push(m("centroid_hz", "centroid", "Hz", 25.0, Some((Some(0.0), None)), |x| x.spectrum.as_ref().map(|s| s.centroid_hz), 0));
    let stereo = vec![
        m("stereo_correlation", "L/R correlation", "", 0.03, Some((Some(-1.0), Some(1.0))), |x| x.spectrum.as_ref().map(|s| s.stereo_correlation), 2),
        m("side_to_mid_low_db", "side/mid low", "dB", 1.0, nolim, |x| x.spectrum.as_ref().map(|s| s.side_to_mid_db[1]), 1),
        m("side_to_mid_mid_db", "side/mid mid", "dB", 1.0, nolim, |x| x.spectrum.as_ref().map(|s| s.side_to_mid_db[2]), 1),
        m("side_to_mid_presence_db", "side/mid presence", "dB", 1.0, nolim, |x| x.spectrum.as_ref().map(|s| s.side_to_mid_db[3]), 1),
    ];
    vec![
        ("loudness", vec![m("integrated_lufs", "integrated", "LUFS", 0.5, nolim, |x| x.loudness.integrated_lufs, 1)]),
        ("peak-to-loudness", vec![m("peak_to_loudness_db", "peak-to-loudness", "dB", 0.5, nolim, |x| x.loudness.integrated_lufs.map(|_| x.loudness.peak_to_loudness_db), 1)]),
        ("loudness range", vec![m("short_term_range_lu", "short-term range", "LU", 0.5, Some((Some(0.0), None)), |x| x.loudness.short_term_range_lu, 1)]),
        ("band balance", band_balance),
        ("stereo width", stereo),
        (
            "bass movement",
            vec![
                m("bass_40_250hz_centroid_p50_hz", "centroid", "Hz", 3.0, Some((Some(0.0), None)), |x| x.movement.as_ref().and_then(|v| v.bass.as_ref()).map(|b| b.centroid_p50), 0),
                m("bass_40_250hz_brightness_level_corr", "brightness/level corr", "", 0.05, Some((Some(-1.0), Some(1.0))), |x| x.movement.as_ref().and_then(|v| v.bass.as_ref()).map(|b| b.brightness_level_corr), 2),
                m("bass_40_250hz_timbre_change", "timbre change", "", 0.002, Some((Some(0.0), Some(1.0))), |x| x.movement.as_ref().and_then(|v| v.bass.as_ref()).map(|b| b.timbre_change), 3),
            ],
        ),
        (
            "mid movement",
            vec![
                m("mids_250_3000hz_centroid_p50_hz", "centroid", "Hz", 25.0, Some((Some(0.0), None)), |x| x.movement.as_ref().and_then(|v| v.growl.as_ref()).map(|b| b.centroid_p50), 0),
                m("mids_250_3000hz_brightness_level_corr", "brightness/level corr", "", 0.05, Some((Some(-1.0), Some(1.0))), |x| x.movement.as_ref().and_then(|v| v.growl.as_ref()).map(|b| b.brightness_level_corr), 2),
                m("mids_250_3000hz_timbre_change", "timbre change", "", 0.003, Some((Some(0.0), Some(1.0))), |x| x.movement.as_ref().and_then(|v| v.growl.as_ref()).map(|b| b.timbre_change), 3),
            ],
        ),
    ]
}

/// (low, high, margin) the song may sit in: the reference min-max extended by range / (n - 1)
/// each side (at least `floor`), clipped to `limits`.
pub fn allowed_range(min: f64, max: f64, n_tracks: usize, floor: f64, limits: Option<(Option<f64>, Option<f64>)>) -> (f64, f64, f64) {
    let margin = floor.max((max - min) / (n_tracks.saturating_sub(1)).max(1) as f64);
    let (mut a, mut b) = (min - margin, max + margin);
    if let Some((lo, hi)) = limits {
        if let Some(lo) = lo {
            a = a.max(lo);
        }
        if let Some(hi) = hi {
            b = b.min(hi);
        }
    }
    (a, b, margin)
}

fn num(v: f64, digits: usize) -> String {
    py::f(v, digits)
}

/// check.Report: the lines and the counts.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub lines: Vec<String>,
    pub fails: usize,
    pub warns: usize,
}

impl Report {
    pub fn add(&mut self, status: &str, name: &str, detail: &str) {
        match status {
            "FAIL" => self.fails += 1,
            "WARN" => self.warns += 1,
            _ => {}
        }
        self.lines.push(format!("{}  {} {detail}", py::ljust(status, 4), py::ljust(name, 28)));
    }

    pub fn text(&self) -> String {
        let mut t = self.lines.join("\n");
        t.push_str(&format!("\n\nresult: {} fail, {} warn", self.fails, self.warns));
        t
    }
}

fn toml_num(v: &toml::Value) -> Option<f64> {
    v.as_float().or_else(|| v.as_integer().map(|i| i as f64))
}

/// genre_check.run: add the genre-check lines to `rep`. `audio` is planar stereo; `bpm` is the
/// song's tempo (None = not set).
pub fn run(rep: &mut Report, audio: [&[f32]; 2], sr: f64, genre: &toml::Value, bpm: Option<f64>, first_bar_s: f64, beats_per_bar: f64, lines: Option<&[f64]>) -> Option<Measured> {
    let Some(reference) = genre.get("measured").and_then(|m| m.as_table()).filter(|t| !t.is_empty()) else {
        rep.add("WARN", "genre check", "the genre file has no [measured] section to compare with");
        return None;
    };
    let n_tracks = reference.get("tracks").and_then(|t| t.as_array()).map(|t| t.len()).filter(|n| *n > 0).unwrap_or(3);
    let l: Vec<f64> = audio[0].iter().map(|v| *v as f64).collect();
    let r: Vec<f64> = audio[1].iter().map(|v| *v as f64).collect();
    let m = measure(&l, &r, sr, bpm, first_bar_s, beats_per_bar, lines);
    if m.loudness.integrated_lufs.is_none() || m.spectrum.is_none() {
        rep.add("WARN", "genre check", "audio is silent or shorter than one 8192-sample frame; nothing to compare");
        return Some(m);
    }
    let bpm = bpm.filter(|b| *b != 0.0);
    let range_of = |key: &str| -> Option<(f64, f64)> {
        let t = reference.get(key)?.as_table()?;
        Some((toml_num(t.get("min")?)?, toml_num(t.get("max").unwrap_or(t.get("min")?))?))
    };
    if let (Some(b), Some((rmin, rmax))) = (bpm, range_of("bpm")) {
        let (a, hi, margin) = allowed_range(rmin, rmax, n_tracks, 2.0, Some((Some(0.0), None)));
        let ok = a <= b && b <= hi;
        let under = b < a;
        let detail = format!(
            "{} BPM (reference {}-{}, margin {}{})",
            py::g(b),
            py::g(rmin),
            py::g(rmax),
            py::f(margin, 1),
            if ok {
                String::new()
            } else {
                let edge = if under { a } else { hi };
                format!("; {} BPM {} the allowed {} {}", py::f((b - edge).abs(), 1), if under { "under" } else { "over" }, if under { "min" } else { "max" }, py::f(edge, 1))
            }
        );
        rep.add(if ok { "PASS" } else { "WARN" }, "tempo (genre)", &detail);
    }
    for (group, specs) in metrics() {
        let (mut parts, mut bad, mut missing) = (vec![], 0, vec![]);
        for s in &specs {
            let Some((rmin, rmax)) = range_of(s.key) else {
                missing.push(s.label.to_string());
                continue;
            };
            let v = match (s.get)(&m) {
                Some(v) if !v.is_nan() => v,
                _ => {
                    missing.push(format!("{} (not measurable)", s.label));
                    continue;
                }
            };
            let (a, b, margin) = allowed_range(rmin, rmax, n_tracks, s.floor, s.limits);
            let ok = a <= v && v <= b;
            let u = if s.unit.is_empty() { String::new() } else { format!(" {}", s.unit) };
            let rng = format!("reference {} to {}, margin {}", num(rmin, s.digits), num(rmax, s.digits), num(margin, s.digits));
            if ok {
                parts.push(format!("{} {}{u} ({rng})", s.label, num(v, s.digits)));
            } else {
                bad += 1;
                let low = v < a;
                let out = if low { a - v } else { v - b };
                parts.push(format!(
                    "{} {}{u} is {}{u} {} the allowed {} {} ({rng})",
                    s.label,
                    num(v, s.digits),
                    num(out, s.digits),
                    if low { "under" } else { "over" },
                    if low { "min" } else { "max" },
                    num(if low { a } else { b }, s.digits)
                ));
            }
        }
        if parts.is_empty() {
            if !missing.is_empty() && (group == "bass movement" || group == "mid movement") && bpm.is_none() {
                rep.add("WARN", &format!("{group} (genre)"), "skipped: no tempo given, so the loud bars can't be found");
            } else if !missing.is_empty() {
                rep.add("WARN", &format!("{group} (genre)"), &format!("not measured: {}", missing.join(", ")));
            }
            continue;
        }
        let extra = if missing.is_empty() { String::new() } else { format!("; no reference or not measurable: {}", missing.join(", ")) };
        rep.add(if bad > 0 { "WARN" } else { "PASS" }, &format!("{group} (genre)"), &format!("{}{extra}", parts.join("; ")));
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_and_percentiles() {
        assert_eq!(round_js(2.5), 3.0);
        assert_eq!(round_js(-2.5), -2.0);
        assert_eq!(scale_n(8192, 48000.0), 8192);
        assert_eq!(scale_n(8192, 96000.0), 16384);
        let v = [5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(pct(&v, 50.0), 3.0);
        assert_eq!(pct(&v, 95.0), 5.0);
        assert_eq!(pct(&v, 10.0), 1.0);
    }

    #[test]
    fn allowed_range_widens_by_range_over_n_minus_1() {
        let (a, b, m) = allowed_range(-8.2, -6.0, 3, 0.5, None);
        assert!((m - 1.1).abs() < 1e-9);
        assert!((a + 9.3).abs() < 1e-9 && (b + 4.9).abs() < 1e-9);
        let (a, b, _) = allowed_range(40.0, 60.0, 3, 1.0, Some((Some(0.0), Some(100.0))));
        assert!(a >= 0.0 && b <= 100.0);
    }

    #[test]
    fn loudness_agrees_with_the_engine_s_bs1770() {
        // two independent ports of BS.1770 (this one follows genre_check.py, the engine one pyloudnorm)
        let sr = 48000.0;
        let x: Vec<f64> = (0..(sr as usize * 6)).map(|i| 0.1 * (2.0 * PI * 997.0 * i as f64 / sr).sin() + 0.05 * (2.0 * PI * 90.0 * i as f64 / sr).sin()).collect();
        let xf: Vec<f32> = x.iter().map(|v| *v as f32).collect();
        let l = loudness(&x, &x, sr);
        let v = l.integrated_lufs.unwrap();
        let want = crate::master::lufs([&xf, &xf]);
        // the filters differ in the fourth digit of their coefficients (measure.js computes them for
        // the sample rate, pyloudnorm uses the standard 48 kHz table): within 0.1 LU
        assert!((v - want).abs() < 0.1, "{v} vs {want}");
        assert!((l.sample_peak_dbfs - 20.0 * 0.15f64.log10()).abs() < 0.05);
    }
}
