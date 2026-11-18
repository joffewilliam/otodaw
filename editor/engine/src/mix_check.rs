//! A check for what makes a render painful to listen to, per bar group of a mix: too much energy
//! at 2-6 kHz, a narrow peak that stays at one frequency, flat-topped samples, peaks too close to
//! the average, left and right that don't match in a loud part, and a sparse render the master
//! pushed up. The agent can't hear, so it reads these lines; `levels` prints them and `done` says
//! when there are any. Lives in this crate so `editor/model` and `editor/core` can both call it.
//!
//! The thresholds come from real renders (the song `Testing`, `daw_test_riddim`) against
//! professional mixes the user owns (docs/guide/levels.md, "Problems in a render"). A window is
//! about three seconds of music, as in that calibration.

use crate::fft::Rfft;
use std::path::{Path, PathBuf};

pub(crate) const FFT: usize = 4096;
/// A window lasts at least this long: bars are grouped until they reach it.
const WINDOW_SECONDS: f64 = 2.8;
/// Without a bar map, windows last this long.
const PLAIN_WINDOW_SECONDS: f64 = 3.0;

/// Below this level (dB RMS) a window isn't judged on harshness or narrow peaks.
const GATE_DB: f64 = -40.0;
/// Below this level a window doesn't count towards the loudest loudness of the render.
const COUNTS_DB: f64 = -45.0;

/// Harsh: 2-6 kHz over 200 Hz-2 kHz by more than this, and at least this share of all the energy.
const HARSH_OVER_MIDS_DB: f64 = 0.0;
const HARSH_SHARE_DB: f64 = -3.0;

/// Clipping: at least this percent of a window's samples sit in flat runs.
const FLAT_PERCENT: f64 = 0.2;
/// A step between neighbouring samples smaller than this counts as flat.
const FLAT_STEP: f32 = 3e-4;

/// Low crest: the median peak over RMS of 85 ms frames below this, within `CREST_WITHIN_DB` of
/// the loudest window.
const CREST_DB: f64 = 5.5;
const CREST_WITHIN_DB: f64 = 12.0;
/// A window where one tone holds at least this share of the energy (a sine sub, a test tone) is
/// not low crest: a pure tone's peaks are 3 dB over its average by nature. A square wave's
/// fundamental holds 81%, so it still counts.
const TONE_SHARE: f64 = 0.9;

/// Phase: left against right below `PHASE_CORR`, the mids below `PHASE_MIDS_CORR`, at a level
/// where it is heard (loudness above `PHASE_LOUD`).
const PHASE_CORR: f64 = 0.2;
const PHASE_MIDS_CORR: f64 = 0.3;
const PHASE_LOUD: f64 = -16.0;

/// Resonance: a peak this many dB over the frequencies around it, at most `RES_DOWN_DB` under
/// the whole window, between these frequencies, at one frequency for `RES_WINDOWS` windows.
const RES_DB: f64 = 26.0;
const RES_DOWN_DB: f64 = 30.0;
const RES_LOW_HZ: f64 = 1500.0;
const RES_HIGH_HZ: f64 = 8000.0;
const RES_HZ_SAME: f64 = 40.0;
const RES_WINDOWS: usize = 4;

/// Pushed loud: the master raised the render by at least this much and at most this many tracks
/// play in it.
const PUSHED_GAIN_DB: f64 = 8.0;
const PUSHED_TRACKS: usize = 6;
/// A stem counts as playing above this RMS.
const STEM_PLAYS_DB: f64 = -60.0;
/// How many stretches of the stems are read to compare them with the mix.
const SPOTS: usize = 16;
const SPOT_FRAMES: usize = 4096;

/// How many problem lines one render prints.
const MAX_LINES: usize = 12;

/// The bars of a render: `starts[k]` is where bar `first + k` starts, in seconds from the file's
/// start. The last entry is the end of the render.
#[derive(Clone, Debug, PartialEq)]
pub struct Bars {
    pub first: i64,
    pub starts: Vec<f64>,
}

/// One window's measures.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub start: usize,
    pub end: usize,
    /// First and last bar, 0 when the render has no bar map.
    pub bars: (i64, i64),
    /// dB of both channels' RMS.
    pub rms: f64,
    /// K-weighted level, close to LUFS without the gate.
    pub loudness: f64,
    /// 2-6 kHz against 200 Hz-2 kHz, dB.
    pub harsh_over_mids: f64,
    /// 2-6 kHz against all the energy, dB.
    pub harsh_share: f64,
    /// The narrow peak between 800 Hz and 10 kHz: dB above its surroundings, Hz, dB under the
    /// window's total energy.
    pub peak: (f64, f64, f64),
    /// The median of peak over RMS in FFT-sized frames, dB.
    pub frame_crest: f64,
    /// The median, over the same frames, of the share of the energy the strongest tone holds
    /// (its frequency and the two either side), 0 to 1.
    pub tone: f64,
    /// Percent of samples in flat runs.
    pub flat: f64,
    /// Left against right, -1 to 1.
    pub corr: f64,
    /// The same from 300 Hz to 6 kHz.
    pub corr_mids: f64,
}

/// A problem found in a render.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub kind: &'static str,
    /// `bars 1-8`, `bar 5` or `at 12-24 s`.
    pub place: String,
    pub track: Option<String>,
    pub cause: String,
    /// Samples of the mix it covers.
    span: (usize, usize),
    /// The peak's frequency, for a resonance.
    freq: f64,
}

impl Problem {
    /// A problem found from the stems, with its place and cause already worked out.
    pub fn of_stems(kind: &'static str, place: String, track: String, cause: String) -> Problem {
        Problem { kind, place, track: Some(track), cause, span: (0, 0), freq: 0.0 }
    }

    pub fn line(&self) -> String {
        match &self.track {
            Some(t) => format!("{}: {}: {t}: {}", self.kind, self.place, self.cause),
            None => format!("{}: {}: {}", self.kind, self.place, self.cause),
        }
    }
}

fn to_db(power: f64) -> f64 {
    10.0 * power.max(1e-20).log10()
}

/// BS.1770's K weighting as a power gain at `f` Hz: the shelf and the high-pass.
fn k_weight(f: f64) -> f64 {
    let f = f.max(1.0);
    let hp = (f / 38.0).powi(4) / (1.0 + (f / 38.0).powi(4));
    let shelf = (1.0 + (f / 1500.0).powi(2) * 10f64.powf(0.4)) / (1.0 + (f / 1500.0).powi(2));
    hp * shelf
}

pub(crate) fn windows_of(n: usize, sr: u32, bars: Option<&Bars>) -> Vec<(usize, usize, (i64, i64))> {
    let sr64 = sr as f64;
    let mut out = vec![];
    match bars {
        Some(b) if b.starts.len() > 1 => {
            let count = b.starts.len() - 1;
            let bar_s = (b.starts[1] - b.starts[0]).max(1e-3);
            let per = ((WINDOW_SECONDS / bar_s).ceil() as usize).max(1);
            let mut k = 0;
            while k < count {
                let to = (k + per).min(count);
                let start = (b.starts[k] * sr64) as usize;
                let mut end = (b.starts[to] * sr64) as usize;
                if to == count {
                    end = n;
                }
                if start < n && end > start {
                    out.push((start, end.min(n), (b.first + k as i64, b.first + to as i64 - 1)));
                }
                k = to;
            }
        }
        _ => {
            let step = (PLAIN_WINDOW_SECONDS * sr64) as usize;
            let mut at = 0;
            while at + step <= n {
                out.push((at, at + step, (0, 0)));
                at += step;
            }
            if at < n && out.is_empty() {
                out.push((at, n, (0, 0)));
            }
        }
    }
    out
}

/// One channel's percent of samples in flat runs: at least three flat steps in a row, above half
/// the file's top level, that the wave hits or leaves abruptly (a step of more than twice
/// `FLAT_STEP` into or out of the run) or that hold one level (at least 8 steps within a quarter
/// of `FLAT_STEP`). A smooth wave slows down near its peak too: a low sine at -12 dBFS takes
/// steps below `FLAT_STEP` for a sixth of its samples, but it arrives there gently and keeps
/// moving.
fn flat_percent(x: &[f32], top: f32) -> f64 {
    if x.len() < 4 {
        return 0.0;
    }
    let hot = 0.5 * top.max(1e-6);
    let flat = |k: usize| (x[k] - x[k - 1]).abs() < FLAT_STEP && x[k].abs() > hot;
    let step = |k: usize| if k >= 1 && k < x.len() { (x[k] - x[k - 1]).abs() } else { 0.0 };
    let mut count = 0usize;
    let mut i = 1;
    while i < x.len() {
        if !flat(i) {
            i += 1;
            continue;
        }
        let first = i;
        let (mut lo, mut hi) = (x[i - 1], x[i - 1]);
        while i < x.len() && flat(i) {
            lo = lo.min(x[i]);
            hi = hi.max(x[i]);
            i += 1;
        }
        let steps = i - first;
        let abrupt = step(first - 1) > 2.0 * FLAT_STEP || step(i) > 2.0 * FLAT_STEP;
        let level = steps >= 8 && hi - lo < FLAT_STEP / 4.0;
        if steps >= 3 && (abrupt || level) {
            count += steps - 2;
        }
    }
    100.0 * count as f64 / (x.len() - 3) as f64
}

pub(crate) struct Spectrum {
    fft: Rfft,
    win: Vec<f64>,
    win_power: f64,
    k: Vec<f64>,
    scratch: Vec<f64>,
    power: Vec<f64>,
}

impl Spectrum {
    /// What a spectrum divides by to read as a level: the window's own energy, times its length.
    pub(crate) fn window_power(&self) -> f64 {
        FFT as f64 * self.win_power
    }

    /// The power spectrum of the last `add`, before it was added.
    pub(crate) fn last(&self) -> &[f64] {
        &self.power
    }

    /// K weighting of bin `i`.
    pub(crate) fn k_weight(&self, i: usize) -> f64 {
        self.k[i]
    }

    pub(crate) fn new(sr: u32) -> Spectrum {
        let win: Vec<f64> = (0..FFT).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (FFT - 1) as f64).cos()).collect();
        let win_power = win.iter().map(|v| v * v).sum();
        let k = (0..=FFT / 2).map(|i| k_weight(i as f64 * sr as f64 / FFT as f64)).collect();
        Spectrum { fft: Rfft::new(FFT), win, win_power, k, scratch: vec![0.0; FFT], power: vec![0.0; FFT / 2 + 1] }
    }

    /// Adds the windowed power spectrum of `x` (`FFT` samples) to `into`, times `scale`.
    pub(crate) fn add(&mut self, x: impl Iterator<Item = f64>, into: &mut [f64]) {
        for ((s, w), v) in self.scratch.iter_mut().zip(&self.win).zip(x) {
            *s = v * w;
        }
        self.fft.power(&self.scratch, &mut self.power);
        for (a, b) in into.iter_mut().zip(&self.power) {
            *a += b;
        }
    }
}

fn band_sum(p: &[f64], sr: u32, lo: f64, hi: f64) -> f64 {
    let k = sr as f64 / FFT as f64;
    let a = (lo / k).ceil() as usize;
    let b = ((hi / k).ceil() as usize).min(p.len());
    if a >= b {
        return 0.0;
    }
    p[a..b].iter().sum()
}

/// The strongest narrow peak: dB over the median of the third of an octave either side, Hz, and
/// dB under the window's total energy.
fn narrow_peak(p: &[f64], sr: u32) -> (f64, f64, f64) {
    let hz = sr as f64 / FFT as f64;
    let mut smooth = vec![0f64; p.len()];
    for i in 0..p.len() {
        let a = i.saturating_sub(1);
        let b = (i + 2).min(p.len());
        smooth[i] = to_db(p[a..b].iter().sum::<f64>() / 3.0);
    }
    let total: f64 = to_db(p.iter().sum());
    let lo = (800.0 / hz) as usize;
    let hi = ((10000.0 / hz) as usize).min(p.len().saturating_sub(1));
    let mut best = (-99.0, 0.0, 0.0);
    let mut around = vec![];
    let mut k = lo;
    while k < hi {
        let a = (k as f64 * 2f64.powf(-1.0 / 3.0)) as usize;
        let b = ((k as f64 * 2f64.powf(1.0 / 3.0)) as usize).min(p.len());
        around.clear();
        around.extend_from_slice(&smooth[a..b]);
        let mid = around.len() / 2;
        around.select_nth_unstable_by(mid, |x, y| x.total_cmp(y));
        let prom = smooth[k] - around[mid];
        if prom > best.0 {
            best = (prom, k as f64 * hz, smooth[k] - total);
        }
        k += 2;
    }
    best
}

/// The share of a frame's energy its strongest bin and the two either side hold (a Hann window
/// spreads one tone over about three bins).
fn tone_share(p: &[f64]) -> f64 {
    let total: f64 = p.iter().sum();
    let Some(k) = (1..p.len()).max_by(|a, b| p[*a].total_cmp(&p[*b])) else { return 0.0 };
    if total <= 0.0 {
        return 0.0;
    }
    p[k.saturating_sub(2)..(k + 3).min(p.len())].iter().sum::<f64>() / total
}

fn measure_window(l: &[f32], r: &[f32], sr: u32, top: f32, spec: &mut Spectrum) -> Option<Window> {
    let n = l.len().min(r.len());
    let frames = n / FFT;
    if frames < 3 {
        return None;
    }
    let bins = FFT / 2 + 1;
    let (mut pm, mut ps) = (vec![0f64; bins], vec![0f64; bins]);
    let mut crest = Vec::with_capacity(frames);
    let mut frame_rms = Vec::with_capacity(frames);
    let mut tones = Vec::with_capacity(frames);
    for f in 0..frames {
        let a = f * FFT;
        let (fl, fr) = (&l[a..a + FFT], &r[a..a + FFT]);
        spec.add(fl.iter().zip(fr).map(|(x, y)| ((x + y) / 2.0) as f64), &mut pm);
        tones.push(tone_share(spec.last()));
        spec.add(fl.iter().zip(fr).map(|(x, y)| ((x - y) / 2.0) as f64), &mut ps);
        let (mut peak, mut e) = (0f64, 0f64);
        for (x, y) in fl.iter().zip(fr) {
            peak = peak.max(x.abs() as f64).max(y.abs() as f64);
            e += (*x as f64).powi(2) + (*y as f64).powi(2);
        }
        let rms = (e / (2.0 * FFT as f64)).sqrt();
        frame_rms.push(rms);
        crest.push(20.0 * (peak.max(1e-9) / rms.max(1e-9)).log10());
    }
    for v in pm.iter_mut().chain(ps.iter_mut()) {
        *v /= frames as f64;
    }
    // |L|^2 + |R|^2 from mid and side: 2 (|M|^2 + |S|^2)
    let total: Vec<f64> = pm.iter().zip(&ps).map(|(m, s)| 2.0 * (m + s)).collect();
    let weighted: f64 = total.iter().zip(&spec.k).map(|(p, k)| p * k).sum();
    let window_power = FFT as f64 * spec.win_power;

    let (mut ll, mut rr, mut lr, mut peak_sq) = (0f64, 0f64, 0f64, 0f64);
    for (x, y) in l.iter().zip(r) {
        let (a, b) = (*x as f64, *y as f64);
        ll += a * a;
        rr += b * b;
        lr += a * b;
        peak_sq = peak_sq.max(a * a).max(b * b);
    }
    let rms = to_db((ll + rr) / (2.0 * n as f64));
    let corr = if ll > 0.0 && rr > 0.0 { lr / (ll * rr).sqrt() } else { 1.0 };
    let (am, as_) = (band_sum(&pm, sr, 300.0, 6000.0), band_sum(&ps, sr, 300.0, 6000.0));
    let corr_mids = if am + as_ > 0.0 { (am - as_) / (am + as_) } else { 1.0 };
    let loud_frame = frame_rms.iter().cloned().fold(0.0, f64::max) * 0.1;
    let loud = |i: &usize| frame_rms[*i] > loud_frame.max(1e-5);
    let median = |mut v: Vec<f64>, none: f64| {
        v.sort_by(f64::total_cmp);
        if v.is_empty() {
            none
        } else {
            v[v.len() / 2]
        }
    };
    let frame_crest = median((0..frames).filter(loud).map(|i| crest[i]).collect(), 20.0);
    let tone = median((0..frames).filter(loud).map(|i| tones[i]).collect(), 0.0);
    let flat = (flat_percent(&l[..n], top) + flat_percent(&r[..n], top)) / 2.0;
    let e2 = band_sum(&total, sr, 2000.0, 6000.0);
    let harsh_over_mids = to_db(e2) - to_db(band_sum(&total, sr, 200.0, 2000.0));
    let harsh_share = to_db(e2) - to_db(band_sum(&total, sr, 20.0, 20000.0));
    Some(Window {
        start: 0,
        end: n,
        bars: (0, 0),
        rms,
        loudness: to_db(weighted / window_power),
        harsh_over_mids,
        harsh_share,
        peak: narrow_peak(&total, sr),
        frame_crest,
        tone,
        flat,
        corr,
        corr_mids,
    })
}

/// Measure every window of a stereo mix. `top` is the file's highest level.
pub fn measure(l: &[f32], r: &[f32], sr: u32, bars: Option<&Bars>) -> Vec<Window> {
    let n = l.len().min(r.len());
    let (l, r) = (&l[..n], &r[..n]);
    let top = l.iter().chain(r).fold(0f32, |m, v| m.max(v.abs()));
    let mut spec = Spectrum::new(sr);
    let mut out = vec![];
    for (a, b, bar) in windows_of(n, sr, bars) {
        if let Some(mut w) = measure_window(&l[a..b], &r[a..b], sr, top, &mut spec) {
            w.start = a;
            w.end = b;
            w.bars = bar;
            out.push(w);
        }
    }
    out
}

/// Windows next to each other become one run; one window between two runs is bridged.
fn runs(hit: &[bool]) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = vec![];
    for (i, h) in hit.iter().enumerate() {
        if !*h {
            continue;
        }
        match out.last_mut() {
            Some(r) if i <= r.1 + 2 => r.1 = i,
            _ => out.push((i, i)),
        }
    }
    out
}

fn place(ws: &[Window], a: usize, b: usize, sr: u32) -> String {
    let (first, last) = (ws[a].bars.0, ws[b].bars.1);
    if first > 0 {
        if first == last {
            format!("bar {first}")
        } else {
            format!("bars {first}-{last}")
        }
    } else {
        format!("at {:.0}-{:.0} s", ws[a].start as f64 / sr as f64, ws[b].end as f64 / sr as f64)
    }
}

fn add_runs(out: &mut Vec<Problem>, ws: &[Window], sr: u32, kind: &'static str, hit: &[bool], worst: impl Fn(&[Window]) -> String) {
    for (a, b) in runs(hit) {
        out.push(Problem { kind, place: place(ws, a, b, sr), track: None, cause: worst(&ws[a..=b]), span: (ws[a].start, ws[b].end), freq: 0.0 });
    }
}

fn max_of(ws: &[Window], f: impl Fn(&Window) -> f64) -> f64 {
    ws.iter().map(f).fold(f64::NEG_INFINITY, f64::max)
}

fn min_of(ws: &[Window], f: impl Fn(&Window) -> f64) -> f64 {
    ws.iter().map(f).fold(f64::INFINITY, f64::min)
}

/// The problems of a measured mix, the worst kinds first.
pub fn judge(ws: &[Window], sr: u32) -> Vec<Problem> {
    let loudest = ws.iter().filter(|w| w.rms > COUNTS_DB).map(|w| w.loudness).fold(f64::NEG_INFINITY, f64::max);
    let mut out = vec![];
    let hit = |f: &dyn Fn(&Window) -> bool| -> Vec<bool> { ws.iter().map(f).collect() };

    add_runs(&mut out, ws, sr, "clipping", &hit(&|w| w.flat >= FLAT_PERCENT), |r| {
        format!("up to {:.1}% of the samples sit flat at the top of the wave", max_of(r, |w| w.flat))
    });
    add_runs(&mut out, ws, sr, "low crest", &hit(&|w| w.frame_crest < CREST_DB && w.tone < TONE_SHARE && w.loudness > loudest - CREST_WITHIN_DB && w.rms > COUNTS_DB), |r| {
        format!("peaks are only {:.1} dB above the average level, close to a square wave", min_of(r, |w| w.frame_crest))
    });
    add_runs(&mut out, ws, sr, "phase", &hit(&|w| w.corr < PHASE_CORR && w.corr_mids < PHASE_MIDS_CORR && w.loudness > PHASE_LOUD), |r| {
        format!("left and right barely match (correlation {:.2}) at a loud level", min_of(r, |w| w.corr))
    });
    add_runs(&mut out, ws, sr, "harsh", &hit(&|w| w.harsh_over_mids > HARSH_OVER_MIDS_DB && w.harsh_share > HARSH_SHARE_DB && w.rms > GATE_DB), |r| {
        format!("2-6 kHz is {:.0} dB above 200 Hz-2 kHz and holds most of the energy", max_of(r, |w| w.harsh_over_mids))
    });
    resonances(ws, sr, &mut out);
    out
}

fn resonances(ws: &[Window], sr: u32, out: &mut Vec<Problem>) {
    let candidate = |w: &Window| w.peak.0 > RES_DB && w.peak.2 > -RES_DOWN_DB && w.peak.1 >= RES_LOW_HZ && w.peak.1 < RES_HIGH_HZ && w.rms > GATE_DB;
    let mut used = vec![false; ws.len()];
    loop {
        // the frequency most candidate windows share
        let mut best: Option<(f64, usize)> = None;
        for (i, w) in ws.iter().enumerate() {
            if used[i] || !candidate(w) {
                continue;
            }
            let n = ws.iter().enumerate().filter(|(j, v)| !used[*j] && candidate(v) && (v.peak.1 - w.peak.1).abs() <= RES_HZ_SAME).count();
            if best.map(|b| n > b.1).unwrap_or(true) {
                best = Some((w.peak.1, n));
            }
        }
        let Some((freq, n)) = best else { return };
        if n < RES_WINDOWS {
            return;
        }
        let hit: Vec<bool> = ws.iter().enumerate().map(|(j, v)| !used[j] && candidate(v) && (v.peak.1 - freq).abs() <= RES_HZ_SAME).collect();
        for (j, h) in hit.iter().enumerate() {
            if *h {
                used[j] = true;
            }
        }
        for (a, b) in runs(&hit) {
            let prom = max_of(&ws[a..=b], |w| w.peak.0);
            let khz = freq / 1000.0;
            out.push(Problem {
                kind: "resonance",
                place: place(ws, a, b, sr),
                track: None,
                cause: format!("a narrow peak at {khz:.1} kHz stands {prom:.0} dB over the frequencies around it"),
                span: (ws[a].start, ws[b].end),
                freq,
            });
        }
    }
}

/// The problems of a stereo mix, without looking at stems.
pub fn check(l: &[f32], r: &[f32], sr: u32, bars: Option<&Bars>) -> Vec<Problem> {
    judge(&measure(l, r, sr, bars), sr)
}

fn spots_of(n: usize) -> Vec<usize> {
    if n <= SPOT_FRAMES {
        return vec![0];
    }
    (0..SPOTS).map(|i| (n - SPOT_FRAMES) * i / (SPOTS - 1).max(1)).collect()
}

pub(crate) fn stem_files(stems: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(stems)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|x| x.to_str()) == Some("wav")).collect())
        .unwrap_or_default();
    out.sort();
    out
}

fn name_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

/// A stem opened for reading short stretches. Mono counts as both channels.
pub(crate) struct Stem {
    pub(crate) name: String,
    reader: hound::WavReader<std::io::BufReader<std::fs::File>>,
    channels: usize,
    float: bool,
    scale: f32,
    pub(crate) frames: usize,
    pub(crate) sr: u32,
}

impl Stem {
    pub(crate) fn open(path: &Path) -> Option<Stem> {
        let reader = hound::WavReader::open(path).ok()?;
        let spec = reader.spec();
        let channels = spec.channels.max(1) as usize;
        let frames = reader.duration() as usize;
        let scale = 1.0 / (1u64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
        Some(Stem { name: name_of(path), reader, channels, float: spec.sample_format == hound::SampleFormat::Float, scale, frames, sr: spec.sample_rate })
    }

    /// `count` frames from `at`, as left and right.
    pub(crate) fn read(&mut self, at: usize, count: usize, l: &mut Vec<f32>, r: &mut Vec<f32>) -> bool {
        l.clear();
        r.clear();
        if at >= self.frames || self.reader.seek(at as u32).is_err() {
            return false;
        }
        let want = count.min(self.frames - at) * self.channels;
        let samples: Vec<f32> = if self.float {
            self.reader.samples::<f32>().take(want).map_while(Result::ok).collect()
        } else {
            let scale = self.scale;
            self.reader.samples::<i32>().take(want).map_while(Result::ok).map(|v| v as f32 * scale).collect()
        };
        for f in samples.chunks_exact(self.channels) {
            l.push(f[0]);
            r.push(*f.get(1).unwrap_or(&f[0]));
        }
        !l.is_empty()
    }
}

/// A stem the checks read short stretches of: a WAV file, or audio in memory.
pub(crate) trait StemAudio {
    fn name(&self) -> &str;
    /// `count` frames from `at`, as left and right. False when there are none.
    fn read(&mut self, at: usize, count: usize, l: &mut Vec<f32>, r: &mut Vec<f32>) -> bool;
}

impl StemAudio for Stem {
    fn name(&self) -> &str {
        &self.name
    }
    fn read(&mut self, at: usize, count: usize, l: &mut Vec<f32>, r: &mut Vec<f32>) -> bool {
        Stem::read(self, at, count, l, r)
    }
}

/// A stem in memory.
pub(crate) struct MemStem<'a> {
    pub(crate) name: &'a str,
    pub(crate) l: &'a [f32],
    pub(crate) r: &'a [f32],
}

impl StemAudio for MemStem<'_> {
    fn name(&self) -> &str {
        self.name
    }
    fn read(&mut self, at: usize, count: usize, l: &mut Vec<f32>, r: &mut Vec<f32>) -> bool {
        l.clear();
        r.clear();
        let n = self.l.len().min(self.r.len());
        if at >= n {
            return false;
        }
        let b = at + count.min(n - at);
        l.extend_from_slice(&self.l[at..b]);
        r.extend_from_slice(&self.r[at..b]);
        !l.is_empty()
    }
}

/// What `add_stems` takes from the stems of a render. `stem_figures` keeps it in place of the
/// stem audio.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct StemsHeard {
    /// Frames of the mix the stems were read against.
    pub(crate) mix_frames: usize,
    /// The energy of the stems added together, over the stretches `spots_of` names.
    pub(crate) sum_e: f64,
    /// Each stem that has audio in those stretches: its name and its mean energy there.
    pub(crate) levels: Vec<(String, f64)>,
    /// The worst track of each problem of the mix: the problem's kind, span and frequency, and
    /// the track (None when no stem has sound there).
    pub(crate) blame: Vec<(String, (usize, usize), f64, Option<String>)>,
}

/// Reads what `add_stems` needs from the stems, one stem at a time, in the order of their files.
pub(crate) struct StemListener {
    n: usize,
    sr: u32,
    spots: Vec<usize>,
    sums: Vec<f64>,
    levels: Vec<(String, f64)>,
    /// The problems to find a track for: kind, span, frequency, and the best score so far.
    blame: Vec<(String, (usize, usize), f64, Option<(f64, String)>)>,
    spec: Spectrum,
    bl: Vec<f32>,
    br: Vec<f32>,
}

impl StemListener {
    /// `problems`: the problems of the mix (`check`); `n`: the mix's frames.
    pub(crate) fn new(problems: &[Problem], n: usize, sr: u32) -> StemListener {
        let spots = if n == 0 { vec![] } else { spots_of(n) };
        StemListener {
            n,
            sr,
            sums: vec![0.0; spots.len() * SPOT_FRAMES * 2],
            spots,
            levels: vec![],
            blame: problems.iter().filter(|p| p.kind != "pushed loud" && p.track.is_none()).map(|p| (p.kind.to_string(), p.span, p.freq, None)).collect(),
            spec: Spectrum::new(sr),
            bl: Vec::new(),
            br: Vec::new(),
        }
    }

    pub(crate) fn add(&mut self, stem: &mut dyn StemAudio) {
        if self.n == 0 {
            return;
        }
        let (sl, sr_) = (&mut self.bl, &mut self.br);
        // its part of the stems added together, and its own level
        let mut e = 0f64;
        let mut count = 0usize;
        for (s, at) in self.spots.iter().enumerate() {
            if !stem.read(*at, SPOT_FRAMES, sl, sr_) {
                continue;
            }
            for (i, (a, b)) in sl.iter().zip(sr_.iter()).enumerate() {
                self.sums[(s * SPOT_FRAMES + i) * 2] += *a as f64;
                self.sums[(s * SPOT_FRAMES + i) * 2 + 1] += *b as f64;
                e += (*a as f64).powi(2) + (*b as f64).powi(2);
            }
            count += sl.len() * 2;
        }
        if count > 0 {
            self.levels.push((stem.name().to_string(), e / count as f64));
        }
        // its score for each problem, from a few frames spread over the problem's bars
        let n = self.n;
        for (kind, span, freq, best) in self.blame.iter_mut() {
            let (a, b) = (span.0.min(n), span.1.min(n));
            if b <= a + FFT {
                continue;
            }
            let steps = 6usize;
            let mut s = 0f64;
            for k in 0..steps {
                let at = a + (b - a - FFT) * k / (steps - 1);
                if stem.read(at, FFT, sl, sr_) {
                    s += score(kind, *freq, sl, sr_, self.sr, &mut self.spec);
                }
            }
            if s > 0.0 && best.as_ref().map(|x| s > x.0).unwrap_or(true) {
                *best = Some((s, stem.name().to_string()));
            }
        }
    }

    pub(crate) fn finish(self) -> StemsHeard {
        let mut sum_e = 0f64;
        for (s, at) in self.spots.iter().enumerate() {
            for i in 0..SPOT_FRAMES.min(self.n - at) {
                sum_e += self.sums[(s * SPOT_FRAMES + i) * 2].powi(2) + self.sums[(s * SPOT_FRAMES + i) * 2 + 1].powi(2);
            }
        }
        StemsHeard { mix_frames: self.n, sum_e, levels: self.levels, blame: self.blame.into_iter().map(|(k, span, f, best)| (k, span, f, best.map(|b| b.1))).collect() }
    }
}

/// How one stem scores for a problem: higher is more to blame.
fn score(kind: &str, freq: f64, l: &[f32], r: &[f32], sr: u32, spec: &mut Spectrum) -> f64 {
    let bins = FFT / 2 + 1;
    if l.len() < FFT {
        return 0.0;
    }
    let (fl, fr) = (&l[..FFT], &r[..FFT]);
    match kind {
        "harsh" | "resonance" => {
            let mut p = vec![0f64; bins];
            spec.add(fl.iter().map(|v| *v as f64), &mut p);
            spec.add(fr.iter().map(|v| *v as f64), &mut p);
            if kind == "harsh" {
                band_sum(&p, sr, 2000.0, 6000.0)
            } else {
                band_sum(&p, sr, (freq - 60.0).max(1.0), freq + 60.0)
            }
        }
        "phase" => fl.iter().zip(fr).map(|(a, b)| ((a - b) / 2.0).powi(2) as f64).sum(),
        _ => fl.iter().zip(fr).map(|(a, b)| (a * a + b * b) as f64).sum(),
    }
}

/// Names the worst track of each problem, and adds the `pushed loud` problem, from the stems of
/// a render: `stems` holds the stem WAVs, or the figures kept in their place
/// (`stem_figures`). Reads only short stretches of each stem.
pub fn add_stems(problems: &mut Vec<Problem>, l: &[f32], r: &[f32], sr: u32, stems: &Path, bars: Option<&Bars>) {
    let n = l.len().min(r.len());
    if n == 0 {
        return;
    }
    let heard = match crate::stem_figures::StemFigures::load(stems) {
        Some(f) => f.heard,
        None => {
            let mut files: Vec<Stem> = stem_files(stems).iter().filter_map(|p| Stem::open(p)).collect();
            if files.is_empty() {
                return;
            }
            let mut listener = StemListener::new(problems, n, sr);
            for stem in files.iter_mut() {
                listener.add(stem);
            }
            listener.finish()
        }
    };
    apply_stems(problems, l, r, &heard, bars);
}

/// `add_stems` with what was read from the stems.
pub(crate) fn apply_stems(problems: &mut Vec<Problem>, l: &[f32], r: &[f32], heard: &StemsHeard, bars: Option<&Bars>) {
    let n = l.len().min(r.len());
    // figures of another mix (a file replaced by hand) say nothing about this one
    if n == 0 || heard.mix_frames != n {
        return;
    }
    // the worst track of each problem
    for p in problems.iter_mut().filter(|p| p.kind != "pushed loud" && p.track.is_none()) {
        if let Some(b) = heard.blame.iter().find(|b| b.0 == p.kind && b.1 == p.span && b.2.to_bits() == p.freq.to_bits()) {
            p.track = b.3.clone();
        }
    }

    // pushed loud: the mix's level against the level of the stems added together
    let spots = spots_of(n);
    let mut mix_e = 0f64;
    let sum_e = heard.sum_e;
    let mut playing: Vec<(f64, String)> = heard.levels.iter().filter(|(_, e)| to_db(*e) >= STEM_PLAYS_DB).map(|(name, e)| (*e, name.clone())).collect();
    let mut mix_n = 0usize;
    for at in spots.iter() {
        for i in 0..SPOT_FRAMES.min(n - at) {
            mix_e += (l[at + i] as f64).powi(2) + (r[at + i] as f64).powi(2);
            mix_n += 2;
        }
    }
    if mix_n > 0 && sum_e > 0.0 {
        let gain = to_db(mix_e) - to_db(sum_e);
        if gain >= PUSHED_GAIN_DB && playing.len() <= PUSHED_TRACKS && !playing.is_empty() {
            playing.sort_by(|a, b| b.0.total_cmp(&a.0));
            let names: Vec<&str> = playing.iter().take(3).map(|p| p.1.as_str()).collect();
            let more = playing.len().saturating_sub(3);
            let who = if more > 0 { format!("{} and {more} more", names.join(", ")) } else { names.join(", ") };
            let place = match bars {
                Some(b) if b.starts.len() > 1 => {
                    let last = b.first + b.starts.len() as i64 - 2;
                    if last > b.first {
                        format!("bars {}-{last}", b.first)
                    } else {
                        format!("bar {}", b.first)
                    }
                }
                _ => "the whole render".to_string(),
            };
            let up = (gain - PUSHED_GAIN_DB / 2.0).round();
            let cause = format!(
                "only {who} play{}, and the master raised the render {gain:.0} dB to reach full loudness, so every level in this report reads {gain:.0} dB high; in a render of part of the song, judge loudness from levels all; in a render of the whole song, raise each of them about {up:.0} dB (track set {} vol=<its value + {up:.0}>) or add the parts that are missing",
                if playing.len() == 1 { "s" } else { "" },
                names[0]
            );
            problems.insert(0, Problem { kind: "pushed loud", place, track: None, cause, span: (0, n), freq: 0.0 });
        }
    }
}

/// Reads a WAV as left and right. Mono counts as both channels.
pub fn read_stereo(path: &Path) -> Result<(Vec<f32>, Vec<f32>, u32), String> {
    let (d, sr) = crate::clip::AudioData::read_wav(path)?;
    Ok((d.left().to_vec(), d.right().to_vec(), sr))
}

/// The problems of a render file and its stems folder.
pub fn check_file(mix: &Path, stems: Option<&Path>, bars: Option<&Bars>) -> Result<Vec<Problem>, String> {
    let (l, r, sr) = read_stereo(mix)?;
    let mut problems = check(&l, &r, sr, bars);
    if let Some(d) = stems {
        add_stems(&mut problems, &l, &r, sr, d, bars);
    }
    Ok(problems)
}

/// The lines `levels` prints: one per problem, or one line when there are none.
pub fn lines(problems: &[Problem]) -> Vec<String> {
    if problems.is_empty() {
        return vec!["no problems found".to_string()];
    }
    let mut out: Vec<String> = problems.iter().take(MAX_LINES).map(Problem::line).collect();
    if problems.len() > MAX_LINES {
        out.push(format!("and {} more", problems.len() - MAX_LINES));
    }
    out
}

/// The one line `done` adds when the last render has problems.
pub fn done_line(problems: &[Problem]) -> Option<String> {
    if problems.is_empty() {
        return None;
    }
    let mut kinds: Vec<&str> = vec![];
    for p in problems {
        if !kinds.contains(&p.kind) {
            kinds.push(p.kind);
        }
    }
    Some(format!("the last render has problems ({}); levels lists them", kinds.join(", ")))
}

/// The files of the newest render in `renders`: its mix, and the stems folder beside it when the
/// render wrote one.
pub fn last_render(folders: &[PathBuf]) -> Option<(PathBuf, Option<PathBuf>)> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for e in folders.iter().filter_map(|f| std::fs::read_dir(f).ok()).flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("wav") {
            continue;
        }
        let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().map(|(b, _)| t > *b).unwrap_or(true) {
            best = Some((t, p));
        }
    }
    let mix = best?.1;
    let stems = mix.file_stem().zip(mix.parent()).map(|(s, d)| d.join(format!("{}_stems", s.to_string_lossy()))).filter(|d| d.is_dir());
    Some((mix, stems))
}

/// The newest render in `folders` that wrote a stems folder, with that folder and when it was
/// written.
pub fn last_stems_render(folders: &[PathBuf]) -> Option<(PathBuf, PathBuf, std::time::SystemTime)> {
    let mut best: Option<(PathBuf, PathBuf, std::time::SystemTime)> = None;
    for e in folders.iter().filter_map(|f| std::fs::read_dir(f).ok()).flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("wav") {
            continue;
        }
        let Some(stem) = p.file_stem().zip(p.parent()).map(|(s, d)| d.join(format!("{}_stems", s.to_string_lossy()))) else { continue };
        if !stem.is_dir() {
            continue;
        }
        let t = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().map(|(_, _, b)| t > *b).unwrap_or(true) {
            best = Some((p, stem, t));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48000;

    fn noise(n: usize, seed: &mut u32) -> Vec<f32> {
        (0..n)
            .map(|_| {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 17;
                *seed ^= *seed << 5;
                (*seed as f32 / u32::MAX as f32) * 2.0 - 1.0
            })
            .collect()
    }

    fn sine(f: f64, amp: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| amp * (2.0 * std::f64::consts::PI * f * i as f64 / SR as f64).sin() as f32).collect()
    }

    /// Band-limited noise: one-pole high-pass then low-pass.
    fn band(x: &[f32], lo: f64, hi: f64) -> Vec<f32> {
        let dt = 1.0 / SR as f64;
        let hp = 1.0 / (1.0 + 2.0 * std::f64::consts::PI * lo * dt);
        let lp = 1.0 - (-2.0 * std::f64::consts::PI * hi * dt).exp();
        let (mut h, mut prev, mut low) = (0f64, 0f64, 0f64);
        x.iter()
            .map(|v| {
                let v = *v as f64;
                h = hp * (h + v - prev);
                prev = v;
                low += lp * (h - low);
                low as f32
            })
            .collect()
    }

    fn mix_of(parts: &[Vec<f32>]) -> Vec<f32> {
        let n = parts.iter().map(Vec::len).max().unwrap();
        (0..n).map(|i| parts.iter().map(|p| *p.get(i).unwrap_or(&0.0)).sum()).collect()
    }

    fn scale_to(x: &mut [f32], peak: f32) {
        let m = x.iter().fold(0f32, |a, v| a.max(v.abs())).max(1e-6);
        for v in x.iter_mut() {
            *v *= peak / m;
        }
    }

    /// Kick-like low thumps, a bass line, mid chords and hats, centred: the shape of a mix.
    fn clean_mix(seconds: usize) -> Vec<f32> {
        let n = SR as usize * seconds;
        let mut seed = 7u32;
        let bass = sine(55.0, 0.5, n);
        let mids = mix_of(&[sine(220.0, 0.22, n), sine(330.0, 0.16, n), sine(495.0, 0.12, n), sine(880.0, 0.06, n)]);
        let hats = band(&noise(n, &mut seed), 6000.0, 14000.0);
        let air = band(&noise(n, &mut seed), 500.0, 3000.0);
        let beat = SR as usize / 2;
        let shaped: Vec<f32> = bass
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let t = (i % beat) as f32 / SR as f32;
                v * (0.25 + 0.75 * (-t * 7.0).exp())
            })
            .collect();
        let hat_env: Vec<f32> = hats.iter().enumerate().map(|(i, v)| v * 0.2 * (-((i % (beat / 2)) as f32 / SR as f32) * 40.0).exp()).collect();
        let air_low: Vec<f32> = air.iter().map(|v| v * 0.06).collect();
        let mut m = mix_of(&[shaped, mids, hat_env, air_low]);
        scale_to(&mut m, 0.7);
        m
    }

    fn kinds(p: &[Problem]) -> Vec<&'static str> {
        let mut k: Vec<&'static str> = vec![];
        for x in p {
            if !k.contains(&x.kind) {
                k.push(x.kind);
            }
        }
        k
    }

    #[test]
    fn a_clean_mix_passes_with_one_line() {
        let x = clean_mix(16);
        let p = check(&x, &x, SR, None);
        assert_eq!(p, vec![], "{p:?}");
        assert_eq!(lines(&p), vec!["no problems found".to_string()]);
        assert_eq!(done_line(&p), None);
    }

    #[test]
    fn energy_at_2_to_6_khz_is_harsh() {
        let n = SR as usize * 16;
        let mut seed = 11u32;
        let mut x = band(&band(&noise(n, &mut seed), 2500.0, 5000.0), 2500.0, 5000.0);
        // a low amount of body, far under the harsh band
        let body = sine(120.0, 0.01, n);
        for (a, b) in x.iter_mut().zip(&body) {
            *a += *b;
        }
        scale_to(&mut x, 0.7);
        let p = check(&x, &x, SR, None);
        assert!(kinds(&p).contains(&"harsh"), "{p:?}");
        assert!(p.iter().find(|q| q.kind == "harsh").unwrap().line().contains("2-6 kHz"), "{p:?}");
        assert!(!kinds(&p).contains(&"clipping"), "{p:?}");
    }

    #[test]
    fn a_held_narrow_peak_is_a_resonance_and_a_moving_one_is_not() {
        let n = SR as usize * 24;
        let mut seed = 13u32;
        let body = mix_of(&[sine(150.0, 0.4, n), band(&noise(n, &mut seed), 300.0, 1500.0).iter().map(|v| v * 0.4).collect()]);
        let noise_floor = body.clone();
        let tone = sine(3500.0, 0.1, n);
        let mut quiet: Vec<f32> = mix_of(&[body, tone]);
        scale_to(&mut quiet, 0.5);
        let p = check(&quiet, &quiet, SR, None);
        assert!(kinds(&p).contains(&"resonance"), "{p:?}");
        let line = p.iter().find(|q| q.kind == "resonance").unwrap().line();
        assert!(line.contains("3.5 kHz"), "{line}");

        // the peak moves every 3 seconds: a melody, not a resonance
        let mut moving = noise_floor;
        let notes = [2000.0, 2500.0, 3100.0, 3700.0, 2100.0, 2600.0, 3200.0, 3800.0];
        for (s, f) in notes.iter().enumerate() {
            for (i, v) in sine(*f, 0.1, SR as usize * 3).iter().enumerate() {
                moving[s * SR as usize * 3 + i] += *v;
            }
        }
        scale_to(&mut moving, 0.5);
        let p = check(&moving, &moving, SR, None);
        assert!(!kinds(&p).contains(&"resonance"), "{p:?}");
    }

    #[test]
    fn flat_topped_samples_are_clipping() {
        let n = SR as usize * 12;
        let mut x = clean_mix(12);
        // a hard clip of the mix, pushed 12 dB into the limit
        for v in x.iter_mut() {
            *v = (*v * 4.0).clamp(-0.9, 0.9);
        }
        assert_eq!(x.len(), n);
        let p = check(&x, &x, SR, None);
        assert!(kinds(&p).contains(&"clipping"), "{p:?}");
        assert!(p[0].line().contains("flat"), "{p:?}");
    }

    #[test]
    fn sustained_square_like_level_is_low_crest() {
        let x: Vec<f32> = (0..SR as usize * 12).map(|i| if (i % 200) < 100 { 0.9 } else { -0.9 }).collect();
        let p = check(&x, &x, SR, None);
        assert!(kinds(&p).contains(&"low crest"), "{p:?}");
    }

    #[test]
    fn a_clean_sine_sub_is_neither_clipping_nor_low_crest() {
        // a sine sub at -12 dBFS: it slows down at each peak, and a pure tone's peaks are 3 dB
        // over its average by nature
        for f in [30.0, 40.0, 55.0, 80.0] {
            let x = sine(f, 0.25, SR as usize * 12);
            let p = check(&x, &x, SR, None);
            assert!(!kinds(&p).contains(&"clipping") && !kinds(&p).contains(&"low crest"), "{f} Hz: {p:?}");
        }
        // the same sub clipped a little below its peak is clipping
        let clipped: Vec<f32> = sine(40.0, 0.25, SR as usize * 12).iter().map(|v| v.clamp(-0.22, 0.22)).collect();
        let p = check(&clipped, &clipped, SR, None);
        assert!(kinds(&p).contains(&"clipping"), "{p:?}");
        // and pushed hard into a clip it is low crest as well
        let squashed: Vec<f32> = sine(40.0, 0.25, SR as usize * 12).iter().map(|v| (v * 8.0).clamp(-0.25, 0.25)).collect();
        let p = check(&squashed, &squashed, SR, None);
        assert!(kinds(&p).contains(&"clipping") && kinds(&p).contains(&"low crest"), "{p:?}");
    }

    #[test]
    fn unrelated_left_and_right_at_a_loud_level_are_a_phase_problem() {
        let n = SR as usize * 16;
        let mut seed = 21u32;
        let mut l = band(&noise(n, &mut seed), 300.0, 1500.0);
        let mut r = band(&noise(n, &mut seed), 300.0, 1500.0);
        scale_to(&mut l, 0.9);
        scale_to(&mut r, 0.9);
        let p = check(&l, &r, SR, None);
        assert!(kinds(&p).contains(&"phase"), "{p:?}");

        // the same channels mirrored are out of phase too: the same line, a lower correlation
        let inverted: Vec<f32> = l.iter().map(|v| -v).collect();
        let p = check(&l, &inverted, SR, None);
        assert!(p.iter().find(|q| q.kind == "phase").unwrap().line().contains("correlation -1.00"), "{p:?}");

        // quiet, the same pad is left alone
        let quiet: (Vec<f32>, Vec<f32>) = (l.iter().map(|v| v * 0.1).collect(), r.iter().map(|v| v * 0.1).collect());
        let p = check(&quiet.0, &quiet.1, SR, None);
        assert!(!kinds(&p).contains(&"phase"), "{p:?}");
    }

    #[test]
    fn bars_name_the_place() {
        let bars = Bars { first: 9, starts: (0..=8).map(|b| b as f64 * 2.0).collect() };
        let n = SR as usize * 16;
        let mut seed = 31u32;
        let mut l = band(&noise(n, &mut seed), 300.0, 1500.0);
        let mut r = band(&noise(n, &mut seed), 300.0, 1500.0);
        scale_to(&mut l, 0.9);
        scale_to(&mut r, 0.9);
        let p = check(&l, &r, SR, Some(&bars));
        assert_eq!(p[0].place, "bars 9-16", "{p:?}");
    }

    fn write_stereo(p: &Path, l: &[f32], r: &[f32]) {
        let spec = hound::WavSpec { channels: 2, sample_rate: SR, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(p, spec).unwrap();
        for (a, b) in l.iter().zip(r) {
            w.write_sample((a * 8388607.0) as i32).unwrap();
            w.write_sample((b * 8388607.0) as i32).unwrap();
        }
        w.finalize().unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mix-check-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_sparse_render_raised_by_the_master_is_pushed_loud() {
        let d = scratch("pushed");
        let n = SR as usize * 12;
        let mut seed = 41u32;
        let choir_l = band(&noise(n, &mut seed), 300.0, 1500.0);
        let choir_r = band(&noise(n, &mut seed), 300.0, 1500.0);
        // the stem is quiet; the mix is the same sound 20 dB up
        let (mut l, mut r) = (choir_l.clone(), choir_r.clone());
        scale_to(&mut l, 0.9);
        scale_to(&mut r, 0.9);
        let stem_l: Vec<f32> = l.iter().map(|v| v * 0.1).collect();
        let stem_r: Vec<f32> = r.iter().map(|v| v * 0.1).collect();
        let stems = d.join("stems");
        std::fs::create_dir_all(&stems).unwrap();
        write_stereo(&stems.join("choir.wav"), &stem_l, &stem_r);
        write_stereo(&d.join("mix.wav"), &l, &r);
        let bars = Bars { first: 1, starts: (0..=8).map(|b| b as f64 * 1.5).collect() };
        let p = check_file(&d.join("mix.wav"), Some(&stems), Some(&bars)).unwrap();
        let line = p.iter().find(|q| q.kind == "pushed loud").unwrap().line();
        assert_eq!(
            line,
            "pushed loud: bars 1-8: only choir plays, and the master raised the render 20 dB to reach full loudness, so every level in this report reads 20 dB high; in a render of part of the song, judge loudness from levels all; in a render of the whole song, raise each of them about 16 dB (track set choir vol=<its value + 16>) or add the parts that are missing",
            "{p:?}"
        );
        // the phase line names the stem to blame
        assert!(p.iter().find(|q| q.kind == "phase").unwrap().track.is_some(), "{p:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_worst_stem_is_named() {
        let d = scratch("worst");
        let n = SR as usize * 12;
        let mut seed = 51u32;
        let harsh = band(&band(&noise(n, &mut seed), 2500.0, 5000.0), 2500.0, 5000.0);
        let body = sine(100.0, 0.02, n);
        let mut h = harsh.clone();
        scale_to(&mut h, 0.7);
        write_stereo(&d.join("lead.wav"), &h, &h);
        write_stereo(&d.join("bass.wav"), &body, &body);
        let mix = mix_of(&[h.clone(), body.clone()]);
        write_stereo(&d.join("mix_only.wav"), &mix, &mix);
        let stems = d.join("stems");
        std::fs::create_dir_all(&stems).unwrap();
        std::fs::rename(d.join("lead.wav"), stems.join("lead.wav")).unwrap();
        std::fs::rename(d.join("bass.wav"), stems.join("bass.wav")).unwrap();
        let p = check_file(&d.join("mix_only.wav"), Some(&stems), None).unwrap();
        let harsh = p.iter().find(|q| q.kind == "harsh").unwrap();
        assert_eq!(harsh.track.as_deref(), Some("lead"), "{p:?}");
        assert!(harsh.line().starts_with("harsh: at 0-"), "{p:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn done_says_one_line_with_the_kinds() {
        let d = vec![
            Problem { kind: "clipping", place: "bars 1-8".into(), track: None, cause: "x".into(), span: (0, 0), freq: 0.0 },
            Problem { kind: "phase", place: "bars 1-8".into(), track: None, cause: "y".into(), span: (0, 0), freq: 0.0 },
            Problem { kind: "clipping", place: "bars 17-24".into(), track: None, cause: "z".into(), span: (0, 0), freq: 0.0 },
        ];
        assert_eq!(done_line(&d).unwrap(), "the last render has problems (clipping, phase); levels lists them");
    }
}
