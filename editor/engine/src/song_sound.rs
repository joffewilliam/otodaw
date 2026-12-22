//! What a render lacks as a whole song: a spectrum far from the reference tracks, a mix that is
//! mono, bars with nothing in them, a long stretch where nothing changes, a build that doesn't
//! rise, a drop that is no bigger than what came before, and rumble on tracks that aren't the bass.
//! `mix_check` finds what hurts in a mix and `stem_balance` which track is too loud; this file
//! reads the song over its bars. The agent can't hear, so `levels` prints these lines and `done`
//! refuses the ones marked `Must`.
//!
//! Every line states a measured number, the limit it is held against and where the limit comes
//! from, the tracks involved and a change that moves the number. The band limits are the ranges
//! of real tracks measured for the genre files (`[measured]`), read the way those were measured:
//! the mean over 85 ms frames of each band's share of the mono signal. The other limits are
//! stated beside their constants.

use crate::mix_check::{read_stereo, Bars, Spectrum, FFT};
use crate::stem_balance::{read_tracks, tracks_from, Job, StemFrames, FINE};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// The bands the genre files measure, name and edges in Hz.
pub const BANDS: [(&str, f64, f64); 5] = [("sub", 20.0, 60.0), ("low", 60.0, 250.0), ("mid", 250.0, 2000.0), ("presence", 2000.0, 6000.0), ("air", 6000.0, 16000.0)];

/// The mix is read in frames of `FFT` samples this far apart, so a hit weighs the same wherever
/// it falls in a frame.
const HOP: usize = FFT / 4;

/// A share this many dB past its limit gets a line, counted as the band against all the rest
/// (77% against a limit of 57% is 4 dB over).
const BAND_LINE_DB: f64 = 1.0;
/// This many dB past its limit, `done` refuses the song.
const BAND_MUST_DB: f64 = 3.0;
/// A lower limit under this share (percent) is too small to measure against.
const BAND_FLOOR: f64 = 0.3;

/// Mono: at least this many tracks other than kick and bass play.
const MONO_TRACKS: usize = 3;
/// Mono: left and right this alike is one channel twice.
const MONO_MUST: f64 = 0.995;
/// A stem this narrow (percent) sits dead centre.
const CENTRE_WIDTH: f64 = 5.0;

/// Silent: a bar this far under the song's middle bar, or under `SILENT_DB`.
const SILENT_UNDER_DB: f64 = 45.0;
const SILENT_DB: f64 = -80.0;
/// More bars of silence than this in a row is an empty stretch, not a break.
pub const SILENT_BARS: usize = 2;

/// No change: groups of this many bars are compared.
const GROUP_BARS: usize = 4;
/// Two groups sound the same within this level, this share of brightness and the same tracks.
const SAME_DB: f64 = 1.0;
const SAME_BRIGHT: f64 = 0.10;
/// A build rises by this much level, this share of brightness, or a track more at its end.
const RISE_DB: f64 = 1.5;
const RISE_BRIGHT: f64 = 0.15;
/// A drop is this much louder than the part it is held against, or has a track more.
const BIGGER_DB: f64 = 1.0;

/// A track plays in a bar above this level and within `PLAYS_WITHIN_DB` of the loudest track there.
const PLAYS_DB: f64 = -60.0;
const PLAYS_WITHIN_DB: f64 = 30.0;

/// Rumble: a track that is not the kick, the bass or a drum has this share of its own energy
/// under 60 Hz, and that is within `RUMBLE_UNDER_DB` of what the kick and bass have there.
const RUMBLE_OWN: f64 = 0.02;
const RUMBLE_UNDER_DB: f64 = 10.0;

/// Two bars sound different by this much level or this share of brightness.
const DIFFERS_DB: f64 = 1.5;
const DIFFERS_BRIGHT: f64 = 0.12;

/// How much a finding stops `done`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// `done` refuses until it is gone.
    Must,
    /// `done` stops once; the next `done` goes through and says it is still there.
    Once,
    /// Printed, never stops.
    Note,
}

/// One thing a check found, as the line the agent reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub kind: &'static str,
    pub tier: Tier,
    /// Higher is worse, within a tier.
    pub weight: f64,
    pub line: String,
}

impl Finding {
    pub fn new(kind: &'static str, tier: Tier, weight: f64, text: String) -> Finding {
        Finding { kind, tier, weight, line: format!("{kind}: {text}") }
    }
}

/// Worst first: the tier, then the weight.
pub fn sort(f: &mut [Finding]) {
    f.sort_by(|a, b| a.tier.cmp(&b.tier).then(b.weight.total_cmp(&a.weight)));
}

/// A named stretch of the song: a section, or a block of bars outside the sections.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: Option<String>,
    pub first: i64,
    pub last: i64,
}

impl Part {
    fn label(&self) -> String {
        match &self.name {
            Some(n) => format!("{n} ({}-{})", self.first, self.last),
            None => format!("bars {}-{}", self.first, self.last),
        }
    }
    fn is(&self, words: &[&str]) -> bool {
        self.name.as_ref().is_some_and(|n| {
            let n = n.to_lowercase();
            words.iter().any(|w| n.contains(w))
        })
    }
    fn builds(&self) -> bool {
        self.is(&["build", "rise", "riser", "lift", "prechorus", "pre_chorus", "pre-chorus", "predrop", "pre_drop", "pre-drop"])
    }
    fn peaks(&self) -> bool {
        !self.builds() && self.is(&["drop", "chorus", "peak", "climax", "hook"])
    }
}

/// What the song says about a track, for the changes a line proposes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackFacts {
    pub name: String,
    /// The fader, dB.
    pub vol: f64,
    /// An automation lane moves the fader, so `vol` is not what plays.
    pub lane: bool,
    /// It has a reverb or a delay in its chain, or a send that is heard.
    pub space: bool,
}

/// The limits a render is held against, and where they come from.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// The least and most of each of `BANDS`, percent.
    pub bands: [(f64, f64); 5],
    /// The most under 250 Hz and the least above 2 kHz, percent.
    pub lows_max: f64,
    pub highs_min: f64,
    /// Left against right above this is too narrow; 1 allows mono.
    pub corr_max: f64,
    /// More bars than this with the same level, brightness and tracks get a line; 0 allows any.
    pub same_bars_max: i64,
    /// `the deep_house reference tracks`: what the band and width limits were measured on.
    pub source: String,
    /// A return track with a reverb, for the send a line proposes.
    pub reverb_return: Option<String>,
}

impl Default for Limits {
    /// The widest any of the 15 reference tracks of the five shipped genres measured: only a mix
    /// outside all of them gets a line.
    fn default() -> Limits {
        Limits {
            bands: [(0.0, 68.4), (9.5, 59.4), (12.0, 60.7), (0.4, 11.0), (0.0, 6.7)],
            lows_max: 80.0,
            highs_min: 0.6,
            corr_max: 0.97,
            same_bars_max: 16,
            source: "the reference tracks of every measured genre".to_string(),
            reverb_return: None,
        }
    }
}

/// One bar of the mix.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BarSound {
    /// K-weighted energy, the mean of its frames.
    pub e: f64,
    /// The spectrum's centre of weight, Hz.
    pub centroid: f64,
}

impl BarSound {
    pub fn level(&self) -> f64 {
        to_db(self.e)
    }
}

/// One stem over the render.
#[derive(Clone, Debug, PartialEq)]
pub struct StemHeard {
    pub name: String,
    pub job: Job,
    /// Energy in each of `stem_balance::BANDS`, added up over the render.
    pub bands: [f64; 7],
    /// Side level against mid plus side, percent.
    pub width: f64,
    /// K-weighted energy of each bar (empty without a bar map).
    pub bars: Vec<f64>,
}

impl StemHeard {
    fn total(&self) -> f64 {
        self.bands.iter().sum()
    }
    fn of(&self, idx: &[usize]) -> f64 {
        idx.iter().map(|i| self.bands[*i]).sum()
    }
    fn low(&self) -> bool {
        matches!(self.job, Job::Kick | Job::Bass)
    }
}

/// A render as the checks read it.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    /// The first bar; 0 when the render has no bar map.
    pub first: i64,
    pub bars: Vec<BarSound>,
    /// The share of each of `BANDS`, percent, as the reference tracks were measured.
    pub shares: [f64; 5],
    /// Left against right, -1 to 1, and side against mid plus side in percent.
    pub corr: f64,
    pub width: f64,
    pub stems: Vec<StemHeard>,
    /// The render is the whole song: the balance and the width are judged only then.
    pub whole: bool,
}

fn to_db(power: f64) -> f64 {
    10.0 * power.max(1e-20).log10()
}

/// A share in percent as the band against all the rest, dB.
fn against_rest(pct: f64) -> f64 {
    let s = pct.clamp(0.01, 99.99);
    10.0 * (s / (100.0 - s)).log10()
}

/// Reads a render and its stems.
pub fn listen(mix: &Path, stems: Option<&Path>, bars: Option<&Bars>, stated: &HashMap<String, String>, plain: &HashSet<String>) -> Result<Heard, String> {
    let (l, r, sr) = read_stereo(mix)?;
    let tracks = stems.and_then(|d| read_tracks(d, bars, stated, plain)).map(|x| x.0).unwrap_or_default();
    Ok(hear(&l, &r, sr, tracks, bars))
}

/// `listen` for a render that is in memory: the mix, and each stem as name, left and right.
pub fn listen_audio(l: &[f32], r: &[f32], sr: u32, stems: &[(&str, &[f32], &[f32])], bars: Option<&Bars>, stated: &HashMap<String, String>) -> Heard {
    let tracks = tracks_from(stems, sr, bars, stated).map(|x| x.0).unwrap_or_default();
    hear(l, r, sr, tracks, bars)
}

fn hear(l: &[f32], r: &[f32], sr: u32, tracks: Vec<StemFrames>, bars: Option<&Bars>) -> Heard {
    let n = l.len().min(r.len());
    let frames = if n >= FFT { (n - FFT) / HOP + 1 } else { 0 };
    let bins = FFT / 2 + 1;
    let hz = sr as f64 / FFT as f64;
    let mut spec = Spectrum::new(sr);
    let wp = spec.window_power();
    let band: Vec<usize> = (0..bins).map(|i| BANDS.iter().position(|(_, lo, hi)| i as f64 * hz >= *lo && (i as f64 * hz) < *hi).unwrap_or(5)).collect();
    let mut p = vec![0f64; bins];
    let (mut share_sum, mut share_n) = ([0f64; 5], 0usize);
    // per frame: K-weighted energy, and the two sums of the centroid
    let mut fr: Vec<(f64, f64, f64)> = Vec::with_capacity(frames);
    for f in 0..frames {
        let a = f * HOP;
        let (fl, frr) = (&l[a..a + FFT], &r[a..a + FFT]);
        // mono, as the reference tracks were measured
        p.iter_mut().for_each(|v| *v = 0.0);
        spec.add(fl.iter().zip(frr).map(|(x, y)| ((x + y) / 2.0) as f64), &mut p);
        let mut b = [0f64; 5];
        for (i, v) in p.iter().enumerate().skip(1) {
            if band[i] < 5 {
                b[band[i]] += v;
            }
        }
        let bt: f64 = b.iter().sum();
        if bt > 1e-12 {
            for k in 0..5 {
                share_sum[k] += b[k] / bt;
            }
            share_n += 1;
        }
        // both channels, so a sound on one side counts in full
        p.iter_mut().for_each(|v| *v = 0.0);
        spec.add(fl.iter().map(|v| *v as f64), &mut p);
        spec.add(frr.iter().map(|v| *v as f64), &mut p);
        let (mut e, mut num, mut den) = (0f64, 0f64, 0f64);
        for (i, v) in p.iter().enumerate().skip(1) {
            e += v * spec.k_weight(i);
            num += v * i as f64 * hz;
            den += v;
        }
        fr.push((e / wp, num, den));
    }
    let (mut mm, mut ss, mut ll, mut rr, mut lr) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for (a, b) in l[..n].iter().zip(&r[..n]) {
        let (a, b) = (*a as f64, *b as f64);
        mm += ((a + b) / 2.0).powi(2);
        ss += ((a - b) / 2.0).powi(2);
        ll += a * a;
        rr += b * b;
        lr += a * b;
    }
    // the frames that lie wholly inside bar `i`, for frames `hop` apart and `len` long: a frame
    // across a bar line would carry one bar's sound into the next
    let frames_of = |i: usize, b: &Bars, count: usize, hop: usize, len: usize| {
        let (start, end) = ((b.starts[i] * sr as f64).round() as usize, (b.starts[i + 1] * sr as f64).round() as usize);
        let a = start.div_ceil(hop).min(count);
        let z = if end >= len { ((end - len) / hop + 1).min(count) } else { 0 };
        (a, z.max(a))
    };
    let mut out_bars = vec![];
    let mut first = 0;
    if let Some(b) = bars.filter(|b| b.starts.len() > 1) {
        first = b.first;
        for i in 0..b.starts.len() - 1 {
            let (a, z) = frames_of(i, b, fr.len(), HOP, FFT);
            let (mut e, mut num, mut den) = (0f64, 0f64, 0f64);
            for f in &fr[a..z] {
                e += f.0;
                num += f.1;
                den += f.2;
            }
            out_bars.push(BarSound { e: if z > a { e / (z - a) as f64 } else { 0.0 }, centroid: if den > 0.0 { num / den } else { 0.0 } });
        }
    }
    let mut heard_stems = vec![];
    {
        for t in tracks {
            let mut total = [0f64; 7];
            for b in &t.bands {
                for k in 0..7 {
                    total[k] += b[k];
                }
            }
            let mut per_bar = vec![];
            if let Some(b) = bars.filter(|b| b.starts.len() > 1) {
                for i in 0..b.starts.len() - 1 {
                    // the energy of the samples, weighted as the ear does by what the bar's
                    // spectrum says: the spectrum's own frames weigh a hit by where it falls
                    let (a, z) = frames_of(i, b, t.k.len(), FFT, FFT);
                    let (k, raw) = (t.k[a..z].iter().sum::<f64>(), t.bands[a..z].iter().map(|x| x.iter().sum::<f64>()).sum::<f64>());
                    let (a, z) = frames_of(i, b, t.fine.len(), FINE, FINE);
                    let e = if z > a { t.fine[a..z].iter().sum::<f64>() / (z - a) as f64 } else { 0.0 };
                    per_bar.push(if raw > 0.0 { e * k / raw } else { 0.0 });
                }
            }
            heard_stems.push(StemHeard { name: t.name.clone(), job: t.job, bands: total, width: t.width, bars: per_bar });
        }
    }
    let shares = share_sum.map(|v| if share_n > 0 { 100.0 * v / share_n as f64 } else { 0.0 });
    let (mrms, srms) = (mm.sqrt(), ss.sqrt());
    Heard {
        first,
        bars: out_bars,
        shares,
        corr: if ll > 0.0 && rr > 0.0 { lr / (ll * rr).sqrt() } else { 1.0 },
        width: if mrms + srms > 0.0 { 100.0 * srms / (mrms + srms) } else { 0.0 },
        stems: heard_stems,
        whole: false,
    }
}

impl Heard {
    fn place(&self) -> String {
        if self.first > 0 && !self.bars.is_empty() {
            bars_text(self.first, self.first + self.bars.len() as i64 - 1)
        } else {
            "the whole render".to_string()
        }
    }

    /// The index of a bar number, when the render holds it.
    fn index(&self, bar: i64) -> Option<usize> {
        (self.first > 0 && bar >= self.first && ((bar - self.first) as usize) < self.bars.len()).then(|| (bar - self.first) as usize)
    }

    /// The stems that play in bar `i`, as indexes.
    fn playing(&self, i: usize) -> Vec<usize> {
        let loudest = self.stems.iter().map(|s| to_db(s.bars.get(i).copied().unwrap_or(0.0))).fold(f64::NEG_INFINITY, f64::max);
        (0..self.stems.len())
            .filter(|s| {
                let v = to_db(self.stems[*s].bars.get(i).copied().unwrap_or(0.0));
                v > PLAYS_DB && v > loudest - PLAYS_WITHIN_DB
            })
            .collect()
    }

    /// The energy of bar `i` before the master: the stems added up, or the mix without stems.
    fn energy(&self, i: usize) -> f64 {
        if self.stems.is_empty() {
            self.bars[i].e
        } else {
            self.stems.iter().map(|s| s.bars.get(i).copied().unwrap_or(0.0)).sum()
        }
    }

    /// Bar `a` and bar `b` sound different: the level or the brightness moved. False when the
    /// render doesn't hold both.
    pub fn differs(&self, a: i64, b: i64) -> bool {
        let (Some(x), Some(y)) = (self.index(a), self.index(b)) else { return false };
        let (p, q) = (self.bars[x], self.bars[y]);
        (p.level() - q.level()).abs() >= DIFFERS_DB || (p.centroid > 0.0 && q.centroid > 0.0 && (p.centroid / q.centroid).ln().abs() >= (1.0 + DIFFERS_BRIGHT).ln())
    }

    /// The bars each stem plays in, first and last, and how many: None when it never plays.
    pub fn plays_in(&self, stem: &str) -> Option<(i64, i64, usize)> {
        let s = self.stems.iter().position(|x| x.name == stem)?;
        let on: Vec<usize> = (0..self.bars.len()).filter(|i| self.playing(*i).contains(&s)).collect();
        Some((self.first + *on.first()? as i64, self.first + *on.last()? as i64, on.len()))
    }

    /// The stems with the most energy in the bands `idx` of `stem_balance::BANDS`, with their
    /// share of all the stems' energy there.
    fn holders(&self, idx: &[usize]) -> Vec<(String, f64)> {
        let all: f64 = self.stems.iter().map(|s| s.of(idx)).sum();
        if all <= 0.0 {
            return vec![];
        }
        let mut v: Vec<(String, f64)> = self.stems.iter().map(|s| (s.name.clone(), s.of(idx) / all)).filter(|x| x.1 >= 0.1).collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v.truncate(2);
        v
    }
}

fn bars_text(a: i64, b: i64) -> String {
    if a == b {
        format!("bar {a}")
    } else {
        format!("bars {a}-{b}")
    }
}

fn db_text(v: f64) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{:.0}", v.round())
    } else {
        format!("{v:.1}")
    }
}

fn pct(v: f64) -> String {
    if v < 10.0 {
        format!("{v:.1}%")
    } else {
        format!("{v:.0}%")
    }
}

/// `track set kick vol=-11 (it is -7 now)`: the fader `by` dB from where the song has it.
pub fn vol_change(tracks: &[TrackFacts], name: &str, by: f64) -> String {
    match tracks.iter().find(|t| t.name == name) {
        Some(t) if t.lane => format!("its volume is automated, so write the lane again {} dB {} (automate {name} volume ...)", db_text(by.abs()), if by < 0.0 { "lower" } else { "higher" }),
        Some(t) => format!("track set {name} vol={} (it is {} now)", db_text(t.vol + by), db_text(t.vol)),
        None => format!("track set {name} vol=<{} dB {} its value now>", db_text(by.abs()), if by < 0.0 { "under" } else { "over" }),
    }
}

fn names(v: &[(String, f64)]) -> String {
    v.iter().map(|(n, s)| format!("{n} holds {:.0}% of it", s * 100.0)).collect::<Vec<_>>().join(" and ")
}

/// Every finding of a render, the worst first.
pub fn findings(h: &Heard, parts: &[Part], tracks: &[TrackFacts], lim: &Limits) -> Vec<Finding> {
    let mut out = vec![];
    if h.whole {
        balance(h, tracks, lim, &mut out);
        mono(h, tracks, lim, &mut out);
    }
    if h.first > 0 {
        silent(h, parts, &mut out);
        movement(h, parts, tracks, lim, &mut out);
    }
    rumble(h, &mut out);
    dry(h, tracks, lim, &mut out);
    sort(&mut out);
    out
}

/// One band against one limit: how far past it, dB (0 or less is inside).
struct Miss {
    label: &'static str,
    have: f64,
    limit: f64,
    db: f64,
}

fn worst(list: Vec<Miss>) -> Option<Miss> {
    list.into_iter().filter(|m| m.db >= BAND_LINE_DB).max_by(|a, b| a.db.total_cmp(&b.db))
}

fn over(label: &'static str, have: f64, limit: f64) -> Miss {
    Miss { label, have, limit, db: against_rest(have) - against_rest(limit) }
}

fn under(label: &'static str, have: f64, limit: f64) -> Miss {
    Miss { label, have, limit, db: if limit < BAND_FLOOR { 0.0 } else { against_rest(limit) - against_rest(have) } }
}

fn balance(h: &Heard, tracks: &[TrackFacts], lim: &Limits, out: &mut Vec<Finding>) {
    let s = h.shares;
    if s.iter().sum::<f64>() <= 0.0 {
        return;
    }
    let (lows, highs) = (s[0] + s[1], s[3] + s[4]);
    let b = &lim.bands;
    let place = h.place();
    let src = &lim.source;
    let mut push = |kind: &'static str, m: Miss, text: String| {
        let tier = if m.db >= BAND_MUST_DB { Tier::Must } else { Tier::Once };
        out.push(Finding::new(kind, tier, 10.0 + m.db, text));
    };
    let step = |m: &Miss| m.db.ceil().clamp(1.0, 12.0);
    // the two low bands pull apart: one fader can't mend both
    let low_thin = under("60-250 Hz", s[1], b[1].0).db >= BAND_LINE_DB;
    let sub_over = over("20-60 Hz", s[0], b[0].1).db >= BAND_LINE_DB;

    if let Some(m) = worst(vec![over("everything under 250 Hz", lows, lim.lows_max), over("20-60 Hz", s[0], b[0].1), over("60-250 Hz", s[1], b[1].1)]) {
        let idx: &[usize] = if m.label == "20-60 Hz" { &[0] } else if m.label == "60-250 Hz" { &[1] } else { &[0, 1] };
        let hold = h.holders(idx);
        let fix = match hold.first() {
            // too much under 60 Hz and too little over it: the fader would take from both
            Some((n, _)) if m.label == "20-60 Hz" && low_thin => format!(
                "{}: cut {n} under 60 Hz and leave its fader, since 60-250 Hz has too little: fx {n} add eq, then eq {n} add lowshelf 60Hz -{}dB (a track that has an eq needs only the second)",
                names(&hold),
                db_text(step(&m))
            ),
            Some((n, _)) => format!(
                "{}: lower {n} about {} dB ({}), or cut it there (fx {n} add eq, then eq {n} add lowshelf 150Hz -{}dB), or raise the tracks that play above 250 Hz",
                names(&hold),
                db_text(step(&m)),
                vol_change(tracks, n, -step(&m)),
                db_text(step(&m))
            ),
            None => format!("lower the kick and the bass about {} dB, or raise the tracks that play above 250 Hz", db_text(step(&m))),
        };
        let text = format!("{place}: {} holds {} of the energy, {} dB more than {src} allow (at most {}); {fix}", m.label, pct(m.have), db_text(m.db), pct(m.limit));
        push("too much low end", m, text);
    }
    if let Some(m) = worst(vec![under("everything above 2 kHz", highs, lim.highs_min), under("2-6 kHz", s[3], b[3].0), under("6-16 kHz", s[4], b[4].0)]) {
        let hold = h.holders(&[4, 5, 6]);
        // the loudest held sounds, which a brighter setting would open up
        let mut held: Vec<&StemHeard> = h.stems.iter().filter(|x| matches!(x.job, Job::Held | Job::Lead | Job::Pad)).collect();
        held.sort_by(|a, c| c.total().total_cmp(&a.total()));
        let n = db_text(step(&m).min(6.0));
        let mut fix = vec![];
        // a track to raise: one that has a real part of its own energy up there
        let bright = hold.iter().find(|(n, _)| h.stems.iter().any(|x| x.name == *n && !x.low() && x.of(&[4, 5, 6]) >= 0.05 * x.total()));
        if let Some((top, _)) = bright {
            fix.push(format!("{}: raise {top} about {n} dB ({})", names(&hold), vol_change(tracks, top, step(&m).min(6.0))));
        } else if !h.stems.is_empty() {
            fix.push("no track plays up there: add hats, a shaker, cymbals or an airy layer".to_string());
        }
        if let Some(t) = held.first() {
            fix.push(format!("brighten {0}: a brighter preset or an open filter (fx {0} show instrument lists its controls), or fx {0} add eq, then eq {0} add highshelf 6kHz +{n}dB", t.name));
        }
        if fix.is_empty() {
            fix.push(format!("raise the hats and cymbals, open a filter on the lead or the pad, or add a high shelf: eq <track> add highshelf 6kHz +{n}dB"));
        }
        let text = format!("{place}: {} holds {} of the energy, {} dB less than {src} have (at least {}); {}", m.label, pct(m.have), db_text(m.db), pct(m.limit), fix.join("; or "));
        push("dull top end", m, text);
    }
    if let Some(m) = worst(vec![under("250 Hz-2 kHz", s[2], b[2].0)]) {
        let hold = h.holders(&[2, 3]);
        let fix = match hold.first() {
            Some((n, _)) => format!("{}: raise {n} about {} dB ({}), or add chords, a pad or a lead in that range", names(&hold), db_text(step(&m)), vol_change(tracks, n, step(&m))),
            None => "add chords, a pad or a lead in that range, or lower the kick and the bass".to_string(),
        };
        let text = format!("{place}: {} holds {} of the energy, {} dB less than {src} have (at least {}); {fix}", m.label, pct(m.have), db_text(m.db), pct(m.limit));
        push("thin mids", m, text);
    }
    if let Some(m) = worst(vec![over("2-6 kHz", s[3], b[3].1), over("6-16 kHz", s[4], b[4].1)]) {
        let hold = h.holders(&[4, 5, 6]);
        let fix = match hold.first() {
            Some((n, _)) => format!("{}: lower {n} about {} dB ({}), or fx {n} add eq, then eq {n} add highshelf 6kHz -{}dB", names(&hold), db_text(step(&m)), vol_change(tracks, n, -step(&m)), db_text(step(&m))),
            None => "lower the hats, or cut the top of the brightest track with a high shelf".to_string(),
        };
        let text = format!("{place}: {} holds {} of the energy, {} dB more than {src} allow (at most {}); {fix}", m.label, pct(m.have), db_text(m.db), pct(m.limit));
        push("too bright", m, text);
    }
    if let Some(m) = worst(vec![over("250 Hz-2 kHz", s[2], b[2].1)]) {
        let hold = h.holders(&[2, 3]);
        let fix = match hold.first() {
            Some((n, _)) => format!("{}: lower {n} about {} dB ({})", names(&hold), db_text(step(&m)), vol_change(tracks, n, -step(&m))),
            None => "lower the chords, pads and leads, or raise the kick, the bass and the hats".to_string(),
        };
        let text = format!("{place}: {} holds {} of the energy, {} dB more than {src} allow (at most {}); {fix}", m.label, pct(m.have), db_text(m.db), pct(m.limit));
        push("too much mid", m, text);
    }
    if let Some(m) = worst(vec![under("20-60 Hz", s[0], b[0].0), under("60-250 Hz", s[1], b[1].0)]) {
        // a track to raise is one whose place is down there, not a choir with a trace of rumble
        let hold: Vec<(String, f64)> = h.holders(&[0, 1]).into_iter().filter(|(n, _)| h.stems.iter().any(|x| x.name == *n && x.low())).collect();
        let fix = match hold.first() {
            Some(_) if m.label == "60-250 Hz" && sub_over => {
                format!("{}: the low end sits too deep, so a fader doesn't mend it; cut under 60 Hz as the too much low end line says, and play the bass an octave higher or pick a kick with more of its weight around 100 Hz", names(&hold))
            }
            Some((n, _)) => format!("{}: raise {n} about {} dB ({}), or play the bass an octave lower", names(&hold), db_text(step(&m)), vol_change(tracks, n, step(&m))),
            None => "no kick or bass is heard down there: add one, or play the lowest part an octave lower".to_string(),
        };
        let text = format!("{place}: {} holds {} of the energy, {} dB less than {src} have (at least {}); {fix}", m.label, pct(m.have), db_text(m.db), pct(m.limit));
        push("thin low end", m, text);
    }
}

fn mono(h: &Heard, tracks: &[TrackFacts], lim: &Limits, out: &mut Vec<Finding>) {
    if lim.corr_max >= 1.0 || h.corr <= lim.corr_max {
        return;
    }
    // what stays in the middle: the kick, the bass, and any track that is mostly low end or is
    // named for one of them, whatever job it reads as
    let deep = |s: &StemHeard| {
        let n = s.name.to_lowercase();
        s.low() || ["bass", "sub", "kick", "808"].iter().any(|w| n.contains(w)) || s.of(&[0, 1]) >= 0.5 * s.total()
    };
    let side: Vec<&StemHeard> = h.stems.iter().filter(|s| !deep(s) && to_db(s.total()) > PLAYS_DB).collect();
    if side.len() < MONO_TRACKS {
        return;
    }
    let mut centre: Vec<&StemHeard> = side.iter().copied().filter(|s| s.width < CENTRE_WIDTH).collect();
    centre.sort_by(|a, b| b.total().total_cmp(&a.total()));
    let low: Vec<&str> = h.stems.iter().filter(|s| deep(s)).map(|s| s.name.as_str()).collect();
    let keep = if low.is_empty() { String::new() } else { format!("; keep {} in the middle", low.join(" and ")) };
    let fix = match centre.as_slice() {
        [] => "widen the pads and chords (a chorus, or a send to a stereo reverb)".to_string(),
        [a] => format!("{0} sits dead centre: give it a chorus (fx {0} add chorus) or a send to a stereo reverb", a.name),
        [a, b] => format!("{0} and {1} sit dead centre: pan them apart (track set {0} pan=-35, track set {1} pan=35)", a.name, b.name),
        [a, b, c, ..] => format!("{0}, {1} and {2} sit dead centre: pan two apart (track set {0} pan=-35, track set {1} pan=35) and give {2} a chorus (fx {2} add chorus) or a send to a stereo reverb", a.name, b.name, c.name),
    };
    let tier = if h.corr >= MONO_MUST { Tier::Must } else { Tier::Once };
    let text = format!(
        "{}: left and right are {:.2} alike (width {:.0}%) with {} tracks beside the kick and bass; {} are at most {:.2}; {fix}{keep}",
        h.place(),
        h.corr,
        h.width,
        side.len(),
        lim.source,
        lim.corr_max
    );
    let _ = tracks;
    out.push(Finding::new("mono", tier, 8.0 + (h.corr - lim.corr_max) * 100.0, text));
}

fn part_at(parts: &[Part], bar: i64) -> Option<&Part> {
    parts.iter().find(|p| p.first <= bar && bar <= p.last)
}

fn silent(h: &Heard, parts: &[Part], out: &mut Vec<Finding>) {
    let mut sounding: Vec<f64> = h.bars.iter().map(BarSound::level).filter(|v| *v > SILENT_DB).collect();
    if sounding.is_empty() {
        return;
    }
    sounding.sort_by(f64::total_cmp);
    let floor = (sounding[sounding.len() / 2] - SILENT_UNDER_DB).max(SILENT_DB);
    let quiet: Vec<bool> = h.bars.iter().map(|b| b.level() < floor).collect();
    let mut i = 0;
    while i < quiet.len() {
        if !quiet[i] {
            i += 1;
            continue;
        }
        let a = i;
        while i < quiet.len() && quiet[i] {
            i += 1;
        }
        let (count, first, last) = (i - a, h.first + a as i64, h.first + i as i64 - 1);
        if count <= SILENT_BARS {
            continue;
        }
        let named = part_at(parts, first).filter(|p| p.name.is_some()).map(|p| format!(" in {}", p.label())).unwrap_or_default();
        let fix = if i == quiet.len() && h.whole {
            format!("the song ends at bar {}: song bars={} cuts them, or write an ending into them", first - 1, first - 1)
        } else if a == 0 && h.first == 1 {
            format!("the song starts at bar {}: move the start there (help time), or write an intro into them", last + 1)
        } else {
            "write something into them (a pad that holds, a riser, the hook alone, a filtered drum loop) or cut them (help time)".to_string()
        };
        out.push(Finding::new(
            "silent",
            Tier::Must,
            20.0 + count as f64,
            format!("{}{named}: nothing is heard for {count} bars; a break of up to {SILENT_BARS} bars is a break, more is a hole; {fix}", bars_text(first, last)),
        ));
    }
}

/// Bars a..b (indexes, b exclusive) of the render as one measure: level before the master,
/// brightness, and the tracks that play in most of them.
struct Group {
    a: usize,
    b: usize,
    level: f64,
    bright: f64,
    plays: Vec<usize>,
}

fn group(h: &Heard, a: usize, b: usize) -> Group {
    let n = (b - a).max(1) as f64;
    let level = to_db((a..b).map(|i| h.energy(i)).sum::<f64>() / n);
    let (mut num, mut den) = (0f64, 0f64);
    for i in a..b {
        num += h.bars[i].centroid * h.bars[i].e;
        den += h.bars[i].e;
    }
    let mut count = vec![0usize; h.stems.len()];
    for i in a..b {
        for s in h.playing(i) {
            count[s] += 1;
        }
    }
    let plays = (0..h.stems.len()).filter(|s| count[*s] * 2 > b - a).collect();
    Group { a, b, level, bright: if den > 0.0 { num / den } else { 0.0 }, plays }
}

fn same(x: &Group, y: &Group) -> bool {
    x.level > PLAYS_DB
        && y.level > PLAYS_DB
        && (x.level - y.level).abs() < SAME_DB
        && x.bright > 0.0
        && y.bright > 0.0
        && (x.bright / y.bright).ln().abs() < (1.0 + SAME_BRIGHT).ln()
        && x.plays == y.plays
}

fn track_list(h: &Heard, idx: &[usize]) -> String {
    let n: Vec<&str> = idx.iter().take(4).map(|i| h.stems[*i].name.as_str()).collect();
    if idx.len() > 4 {
        format!("{} and {} more", n.join(", "), idx.len() - 4)
    } else {
        n.join(", ")
    }
}

/// A held sound to move in an example, and a drum for a fill: the loudest of each among `idx`.
fn examples(h: &Heard, idx: &[usize]) -> (Option<String>, Option<String>) {
    let pick = |f: &dyn Fn(Job) -> bool| idx.iter().map(|i| &h.stems[*i]).filter(|s| f(s.job)).max_by(|a, b| a.total().total_cmp(&b.total())).map(|s| s.name.clone());
    (pick(&|j| matches!(j, Job::Held | Job::Pad | Job::Lead)), pick(&|j| matches!(j, Job::Drum | Job::Hat | Job::Kick)))
}

fn movement(h: &Heard, parts: &[Part], tracks: &[TrackFacts], lim: &Limits, out: &mut Vec<Finding>) {
    let last_bar = h.first + h.bars.len() as i64 - 1;
    // groups of four bars from each part's first bar; a rest of one bar joins the group before
    let mut groups: Vec<Group> = vec![];
    for p in parts {
        let (a, b) = (p.first.max(h.first), p.last.min(last_bar));
        let mut x = a;
        while x <= b {
            let mut e = (x + GROUP_BARS as i64 - 1).min(b);
            if b - e == 1 {
                e = b;
            }
            groups.push(group(h, (x - h.first) as usize, (e - h.first) as usize + 1));
            x = e + 1;
        }
    }

    // the same level, brightness and tracks for too long
    if lim.same_bars_max > 0 {
        let mut i = 0;
        while i < groups.len() {
            let mut j = i + 1;
            while j < groups.len() && groups[j].a == groups[j - 1].b && same(&groups[i], &groups[j]) {
                j += 1;
            }
            let bars = (groups[j - 1].b - groups[i].a) as i64;
            if bars > lim.same_bars_max {
                let (a, b) = (h.first + groups[i].a as i64, h.first + groups[j - 1].b as i64 - 1);
                let mid = a + lim.same_bars_max.min(bars / 2);
                let (held, drum) = examples(h, &groups[i].plays);
                // the musical changes first; a ramp moves the sound without changing what plays
                let mut fix = vec![];
                if let Some(t) = groups[i].plays.iter().map(|s| h.stems[*s].name.clone()).find(|n| Some(n) != held.as_ref() && Some(n) != drum.as_ref()).or(held.clone()) {
                    fix.push(format!("a track that leaves or comes in halfway (clip remove {t} {}-{})", mid, (mid + 3).min(b)));
                }
                if let Some(t) = &drum {
                    fix.push(format!("a fill on {t} in bar {}", mid - 1));
                }
                if let Some(t) = &held {
                    fix.push(format!("a ramp that is heard (automate {t} volume {a}:-6 {b}:0, or an eq cut that opens: topic automation)"));
                }
                if fix.is_empty() {
                    fix.push("a track that leaves or comes in halfway, a fill, or a volume or filter ramp (topic automation)".to_string());
                }
                let who = if groups[i].plays.is_empty() { String::new() } else { format!(" and the same {} tracks ({})", groups[i].plays.len(), track_list(h, &groups[i].plays)) };
                out.push(Finding::new(
                    "no change",
                    Tier::Once,
                    (bars - lim.same_bars_max) as f64,
                    format!("{}: {bars} bars with the same level (within {SAME_DB:.0} dB), the same brightness{who}; let something move at least every {} bars: {}", bars_text(a, b), lim.same_bars_max, fix.join(", or ")),
                ));
            }
            i = j;
        }
    }

    // a part as one measure, and the most tracks that play in one of its groups
    let whole = |p: &Part| -> Option<(Group, usize)> {
        let (a, b) = (p.first.max(h.first), p.last.min(last_bar));
        if a > b {
            return None;
        }
        let g = group(h, (a - h.first) as usize, (b - h.first) as usize + 1);
        let most = (g.a..g.b).map(|i| h.playing(i).len()).max().unwrap_or(0);
        (g.level > PLAYS_DB).then_some((g, most))
    };
    for (k, p) in parts.iter().enumerate() {
        let (a, b) = (p.first.max(h.first), p.last.min(last_bar));
        if b - a + 1 < 4 || a != p.first || b != p.last {
            continue;
        }
        if p.builds() {
            let half = ((b - a + 1) / 2) as usize;
            let (x, y) = (group(h, (a - h.first) as usize, (a - h.first) as usize + half), group(h, (b - h.first) as usize + 1 - half, (b - h.first) as usize + 1));
            if x.level <= PLAYS_DB || y.level <= PLAYS_DB {
                continue;
            }
            let brighter = if x.bright > 0.0 { y.bright / x.bright - 1.0 } else { 0.0 };
            let more = h.playing((b - h.first) as usize).len() > h.playing((a - h.first) as usize).len();
            if y.level - x.level >= RISE_DB || brighter >= RISE_BRIGHT || more {
                continue;
            }
            let all: Vec<usize> = (0..h.stems.len()).filter(|s| x.plays.contains(s) || y.plays.contains(s)).collect();
            let (held, drum) = examples(h, &all);
            let mut fix = vec![];
            if let Some(t) = &drum {
                fix.push(format!("write {t} twice as fast in bars {}-{b}", (b - 1).max(a)));
            }
            fix.push("add a riser or a layer that enters halfway".to_string());
            if let Some(t) = &held {
                fix.push(format!("ramp {t} up (automate {t} volume {a}:-9 {b}:0) or open an eq cut on it over the bars (topic automation)"));
            }
            out.push(Finding::new(
                "build doesn't rise",
                Tier::Once,
                6.0,
                format!(
                    "{}: from its first half to its second the level moves {:+.1} dB and the brightness {:+.0}%, and no track comes in; a build needs one of them to rise ({RISE_DB} dB, {:.0}% or a track more): {}",
                    p.label(),
                    y.level - x.level,
                    brighter * 100.0,
                    RISE_BRIGHT * 100.0,
                    fix.join(", or ")
                ),
            ));
        }
        if p.peaks() {
            // the part it has to be bigger than: the verse before it, else the part before it
            // that is neither a build nor a peak itself
            let before = &parts[..k];
            let Some(prev) = before.iter().rev().find(|q| q.is(&["verse"])).or_else(|| before.iter().rev().find(|q| !q.builds() && !q.peaks())) else { continue };
            let (Some((g, most)), Some((pg, pmost))) = (whole(p), whole(prev)) else { continue };
            if g.level - pg.level >= BIGGER_DB || most > pmost {
                continue;
            }
            let (held, _) = examples(h, &g.plays);
            let thin = pg.plays.iter().map(|s| h.stems[*s].name.clone()).find(|n| !h.stems.iter().any(|s| s.name == *n && s.low()));
            let mut fix = vec![];
            if let Some(t) = &held {
                fix.push(format!("double {t} an octave up on a new track, or raise it ({})", vol_change(tracks, t, 2.0)));
            }
            fix.push("add a layer that only plays here (a crash on its first bar, a ride, a second chord track)".to_string());
            if let Some(t) = thin {
                fix.push(format!("thin {} instead (clip remove {t} {}-{})", prev.label(), prev.first.max(h.first), prev.last));
            }
            out.push(Finding::new(
                "drop not bigger",
                Tier::Once,
                6.0,
                format!(
                    "{} is {:+.1} dB against {} with {most} tracks against {pmost}; it needs {BIGGER_DB:.0} dB more or a track more: {}",
                    p.label(),
                    g.level - pg.level,
                    prev.label(),
                    fix.join(", or ")
                ),
            ));
        }
    }
}

fn rumble(h: &Heard, out: &mut Vec<Finding>) {
    let owners: Vec<&StemHeard> = h.stems.iter().filter(|s| s.low()).collect();
    let owned: f64 = owners.iter().map(|s| s.bands[0]).sum();
    if owned <= 0.0 {
        return;
    }
    for s in h.stems.iter().filter(|s| !s.low() && s.job != Job::Drum) {
        let (sub, total) = (s.bands[0], s.total());
        if total <= 0.0 || sub / total < RUMBLE_OWN || to_db(sub) < to_db(owned) - RUMBLE_UNDER_DB {
            continue;
        }
        let place = h.plays_in(&s.name).map(|(a, b, _)| format!("{}: ", bars_text(a, b))).unwrap_or_default();
        let who: Vec<&str> = owners.iter().map(|o| o.name.as_str()).collect();
        out.push(Finding::new(
            "rumble",
            Tier::Once,
            5.0 + to_db(sub) - to_db(owned) + RUMBLE_UNDER_DB,
            format!(
                "{place}{0}: {1} of its energy is under 60 Hz, {2:.0} dB under {3} there, where it only clouds them; cut it: fx {0} add eq, then eq {0} add lowcut 80Hz (a track that has an eq needs only the second)",
                s.name,
                pct(100.0 * sub / total),
                to_db(owned) - to_db(sub),
                who.join(" and ")
            ),
        ));
    }
}

fn dry(h: &Heard, tracks: &[TrackFacts], lim: &Limits, out: &mut Vec<Finding>) {
    let held: Vec<&StemHeard> = h.stems.iter().filter(|s| matches!(s.job, Job::Held | Job::Lead | Job::Pad | Job::Vocal)).collect();
    let has = |n: &str| tracks.iter().find(|t| t.name == n).map(|t| t.space);
    let wet: Vec<&str> = held.iter().filter(|s| has(&s.name) == Some(true)).map(|s| s.name.as_str()).collect();
    if wet.len() < 2 || wet.len() * 2 < held.len() {
        return;
    }
    for s in held.iter().filter(|s| has(&s.name) == Some(false)) {
        let send = match &lim.reverb_return {
            Some(r) => format!("send {} {r} -14", s.name),
            None => format!("fx {} add plate wet=15%", s.name),
        };
        out.push(Finding::new("dry", Tier::Note, 1.0, format!("{} has no reverb, delay or send while {} do, so it stands in front of the room they share; if that isn't meant: {send}", s.name, wet.join(", "))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SR: u32 = 48000;
    const BAR: usize = SR as usize * 2;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("song-sound-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("stems")).unwrap();
        d
    }

    fn write(path: &Path, l: &[f32], r: &[f32]) {
        let spec = hound::WavSpec { channels: 2, sample_rate: SR, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for (a, b) in l.iter().zip(r) {
            w.write_sample((a.clamp(-1.0, 1.0) * 8388607.0) as i32).unwrap();
            w.write_sample((b.clamp(-1.0, 1.0) * 8388607.0) as i32).unwrap();
        }
        w.finalize().unwrap();
    }

    fn sine(f: f64, amp: f32, bars: usize) -> Vec<f32> {
        (0..bars * BAR).map(|i| amp * (2.0 * std::f64::consts::PI * f * i as f64 / SR as f64).sin() as f32).collect()
    }

    fn noise(amp: f32, bars: usize, mut seed: u32) -> Vec<f32> {
        (0..bars * BAR)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                amp * ((seed as f32 / u32::MAX as f32) * 2.0 - 1.0)
            })
            .collect()
    }

    fn kick(amp: f32, bars: usize) -> Vec<f32> {
        let beat = SR as usize / 2;
        (0..bars * BAR)
            .map(|i| {
                let t = (i % beat) as f64 / SR as f64;
                amp * ((-t * 26.0).exp() * (2.0 * std::f64::consts::PI * 55.0 * t).sin()) as f32
            })
            .collect()
    }

    /// Ticks of noise above 6 kHz every eighth note.
    fn hat(amp: f32, bars: usize) -> Vec<f32> {
        let eighth = SR as usize / 4;
        let n = noise(1.0, bars, 77);
        let mut prev = 0f32;
        n.iter()
            .enumerate()
            .map(|(i, v)| {
                let hp = v - prev;
                prev = *v;
                amp * hp * (-((i % eighth) as f32 / SR as f32) * 60.0).exp()
            })
            .collect()
    }

    fn add(parts: &[&[f32]]) -> Vec<f32> {
        let n = parts.iter().map(|p| p.len()).max().unwrap();
        (0..n).map(|i| parts.iter().map(|p| *p.get(i).unwrap_or(&0.0)).sum()).collect()
    }

    fn gain(x: &[f32], from_bar: usize, to_bar: usize, g: f32) -> Vec<f32> {
        x.iter().enumerate().map(|(i, v)| if i >= from_bar * BAR && i < to_bar * BAR { v * g } else { *v }).collect()
    }

    fn bar_map(bars: usize) -> Bars {
        Bars { first: 1, starts: (0..=bars).map(|b| b as f64 * 2.0).collect() }
    }

    /// Writes the stems and their sum as the mix, and reads them back as a whole song.
    fn heard(name: &str, stems: &[(&str, Vec<f32>, Vec<f32>)], bars: usize) -> Heard {
        let d = scratch(name);
        let ls: Vec<&[f32]> = stems.iter().map(|s| s.1.as_slice()).collect();
        let rs: Vec<&[f32]> = stems.iter().map(|s| s.2.as_slice()).collect();
        for (n, l, r) in stems {
            write(&d.join("stems").join(format!("{n}.wav")), l, r);
        }
        write(&d.join("mix.wav"), &add(&ls), &add(&rs));
        let mut h = listen(&d.join("mix.wav"), Some(&d.join("stems")), Some(&bar_map(bars)), &HashMap::new(), &HashSet::new()).unwrap();
        h.whole = true;
        let _ = std::fs::remove_dir_all(&d);
        h
    }

    fn both(name: &'static str, x: Vec<f32>) -> (&'static str, Vec<f32>, Vec<f32>) {
        (name, x.clone(), x)
    }

    fn kinds(f: &[Finding]) -> Vec<&'static str> {
        f.iter().map(|x| x.kind).collect()
    }

    fn blocks(bars: i64) -> Vec<Part> {
        (0..bars / 8).map(|k| Part { name: None, first: k * 8 + 1, last: k * 8 + 8 }).collect()
    }

    /// A kick, a bass, chords on two sides, hats and a high pluck: a mix with every band and some width.
    fn full(bars: usize) -> Vec<(&'static str, Vec<f32>, Vec<f32>)> {
        let chords = add(&[&sine(330.0, 0.12, bars), &sine(495.0, 0.1, bars), &sine(660.0, 0.08, bars)]);
        let keys = add(&[&sine(392.0, 0.1, bars), &sine(784.0, 0.06, bars)]);
        let z = vec![0f32; bars * BAR];
        vec![
            both("kick", kick(0.6, bars)),
            both("bass", sine(82.0, 0.2, bars)),
            ("chords", chords.clone(), chords.iter().map(|v| v * 0.3).collect()),
            ("keys", keys.iter().map(|v| v * 0.3).collect(), keys),
            ("hat", hat(0.25, bars), z.clone()),
            ("ride", z, hat(0.2, bars)),
            both("pluck", sine(2500.0, 0.03, bars)),
        ]
    }

    #[test]
    fn a_full_wide_mix_that_changes_has_no_findings() {
        // 32 bars: the keys come in at bar 9, the hats at bar 17
        let mut s = full(32);
        s[3].1 = gain(&s[3].1, 0, 8, 0.0);
        s[3].2 = gain(&s[3].2, 0, 8, 0.0);
        s[4].1 = gain(&s[4].1, 0, 16, 0.0);
        s[5].2 = gain(&s[5].2, 0, 16, 0.0);
        let h = heard("clean", &s, 32);
        let f = findings(&h, &blocks(32), &[], &Limits::default());
        assert_eq!(kinds(&f), Vec::<&str>::new(), "{f:#?}\n{:?} corr {}", h.shares, h.corr);
    }

    #[test]
    fn a_mix_that_is_all_bass_names_the_track_and_the_decibels() {
        let s = vec![both("kick", kick(0.3, 16)), both("bass", sine(82.0, 0.7, 16)), both("keys", sine(440.0, 0.01, 16))];
        let h = heard("lows", &s, 16);
        let faded = [TrackFacts { name: "arp".into(), vol: -8.0, lane: true, space: false }];
        assert_eq!(vol_change(&faded, "arp", -3.0), "its volume is automated, so write the lane again 3 dB lower (automate arp volume ...)");
        let tracks = vec![TrackFacts { name: "bass".into(), vol: -3.0, lane: false, space: false }];
        let f = findings(&h, &blocks(16), &tracks, &Limits::default());
        let low = f.iter().find(|x| x.kind == "too much low end").unwrap_or_else(|| panic!("{f:#?}"));
        assert_eq!(low.tier, Tier::Must, "{low:?}");
        assert!(low.line.contains("bass holds") && low.line.contains("lower bass about") && low.line.contains("track set bass vol=") && low.line.contains("(it is -3 now)"), "{}", low.line);
        // the limits a genre measured allow what the defaults don't
        let lim = Limits { lows_max: 100.0, bands: [(0.0, 100.0); 5], highs_min: 0.0, ..Limits::default() };
        let f = findings(&h, &blocks(16), &tracks, &lim);
        assert!(!kinds(&f).iter().any(|k| k.contains("low end") || k.contains("top end") || k.contains("mids")), "{f:#?}");
    }

    #[test]
    fn no_energy_above_2_khz_is_a_dull_top_end_and_names_what_could_supply_it() {
        let mut s = full(16);
        s.truncate(4);
        let h = heard("dull", &s, 16);
        let f = findings(&h, &blocks(16), &[], &Limits::default());
        let dull = f.iter().find(|x| x.kind == "dull top end").unwrap_or_else(|| panic!("{f:#?} {:?}", h.shares));
        assert_eq!(dull.tier, Tier::Must);
        assert!(dull.line.contains("add hats") && dull.line.contains("show instrument") && dull.line.contains("highshelf"), "{}", dull.line);
    }

    #[test]
    fn several_centred_tracks_are_mono_and_two_tracks_or_a_mono_genre_are_not() {
        let s: Vec<_> = full(16).into_iter().map(|(n, l, _)| (n, l.clone(), l)).collect();
        let h = heard("mono", &s, 16);
        let f = findings(&h, &blocks(16), &[], &Limits { same_bars_max: 0, ..Limits::default() });
        let m = f.iter().find(|x| x.kind == "mono").unwrap_or_else(|| panic!("{f:#?}"));
        assert_eq!(m.tier, Tier::Must);
        assert!(m.line.contains("pan=-35") && m.line.contains("keep bass and kick"), "{}", m.line);
        // a genre whose reference tracks are mono
        let f = findings(&h, &blocks(16), &[], &Limits { corr_max: 1.0, same_bars_max: 0, ..Limits::default() });
        assert!(!kinds(&f).contains(&"mono"), "{f:#?}");
        // a solo piano with a bass: nothing to spread
        let two = vec![both("piano", sine(440.0, 0.3, 16)), both("bass", sine(82.0, 0.2, 16))];
        let f = findings(&heard("mono2", &two, 16), &blocks(16), &[], &Limits::default());
        assert!(!kinds(&f).contains(&"mono"), "{f:#?}");
    }

    #[test]
    fn eight_empty_bars_are_silent_and_a_two_bar_break_is_not() {
        let mut s = full(32);
        for t in s.iter_mut() {
            t.1 = gain(&gain(&t.1, 8, 16, 0.0), 22, 24, 0.0);
            t.2 = gain(&gain(&t.2, 8, 16, 0.0), 22, 24, 0.0);
        }
        let h = heard("silent", &s, 32);
        let parts = vec![Part { name: Some("intro".into()), first: 1, last: 8 }, Part { name: Some("breakdown".into()), first: 9, last: 16 }, Part { name: None, first: 17, last: 32 }];
        let f: Vec<Finding> = findings(&h, &parts, &[], &Limits::default()).into_iter().filter(|x| x.kind == "silent").collect();
        assert_eq!(f.len(), 1, "{f:#?}");
        assert_eq!(f[0].tier, Tier::Must);
        assert!(f[0].line.starts_with("silent: bars 9-16 in breakdown (9-16): nothing is heard for 8 bars"), "{}", f[0].line);
    }

    #[test]
    fn empty_bars_at_the_end_say_where_the_song_ends() {
        let mut s = full(16);
        for t in s.iter_mut() {
            t.1 = gain(&t.1, 12, 16, 0.0);
            t.2 = gain(&t.2, 12, 16, 0.0);
        }
        let f = findings(&heard("tail", &s, 16), &blocks(16), &[], &Limits::default());
        let line = &f.iter().find(|x| x.kind == "silent").unwrap().line;
        assert!(line.contains("bars 13-16") && line.contains("song bars=12"), "{line}");
    }

    #[test]
    fn the_same_sound_for_32_bars_is_no_change_and_a_ramp_or_an_entry_is_change() {
        let s = full(32);
        let h = heard("static", &s, 32);
        let f = findings(&h, &blocks(32), &[], &Limits::default());
        let line = &f.iter().find(|x| x.kind == "no change").unwrap_or_else(|| panic!("{f:#?}")).line;
        assert!(line.starts_with("no change: bars 1-32: 32 bars with the same level") && line.contains("automate ") && line.contains("clip remove "), "{line}");
        assert_eq!(f.iter().find(|x| x.kind == "no change").unwrap().tier, Tier::Once);
        // a genre that allows a long loop
        assert!(!kinds(&findings(&h, &blocks(32), &[], &Limits { same_bars_max: 0, ..Limits::default() })).contains(&"no change"));
        // the chords fade up over the bars: the brightness and the level move
        let mut ramp = full(32);
        for ch in [1usize, 2] {
            let x = if ch == 1 { &mut ramp[2].1 } else { &mut ramp[2].2 };
            let n = x.len() as f32;
            for (i, v) in x.iter_mut().enumerate() {
                *v *= 0.05 + 3.0 * i as f32 / n;
            }
        }
        let f = findings(&heard("ramp", &ramp, 32), &blocks(32), &[], &Limits::default());
        assert!(!kinds(&f).contains(&"no change"), "{f:#?}");
        // a track that comes in halfway
        let mut entry = full(32);
        entry[4].1 = gain(&entry[4].1, 0, 16, 0.0);
        let f = findings(&heard("entry", &entry, 32), &blocks(32), &[], &Limits::default());
        assert!(!kinds(&f).contains(&"no change"), "{f:#?}");
    }

    #[test]
    fn a_build_that_stays_level_and_a_drop_no_bigger_than_the_verse_get_a_line() {
        let parts = vec![
            Part { name: Some("verse".into()), first: 1, last: 8 },
            Part { name: Some("build".into()), first: 9, last: 16 },
            Part { name: Some("drop".into()), first: 17, last: 24 },
        ];
        let lim = Limits { same_bars_max: 0, ..Limits::default() };
        let f = findings(&heard("flat", &full(24), 24), &parts, &[], &lim);
        let build = &f.iter().find(|x| x.kind == "build doesn't rise").unwrap_or_else(|| panic!("{f:#?}")).line;
        assert!(build.starts_with("build doesn't rise: build (9-16): ") && build.contains("automate "), "{build}");
        let drop = &f.iter().find(|x| x.kind == "drop not bigger").unwrap_or_else(|| panic!("{f:#?}")).line;
        assert!(drop.starts_with("drop not bigger: drop (17-24) is ") && drop.contains("against verse (1-8)"), "{drop}");
        // the hats come in halfway through the build and everything is 3 dB up in the drop
        let mut s = full(24);
        s[4].1 = gain(&s[4].1, 0, 12, 0.0);
        s[5].2 = gain(&s[5].2, 0, 12, 0.0);
        for t in s.iter_mut() {
            t.1 = gain(&t.1, 16, 24, 1.41);
            t.2 = gain(&t.2, 16, 24, 1.41);
        }
        let f = findings(&heard("rises", &s, 24), &parts, &[], &lim);
        assert!(!kinds(&f).contains(&"build doesn't rise") && !kinds(&f).contains(&"drop not bigger"), "{f:#?}");
    }

    #[test]
    fn a_pad_with_sub_under_the_bass_rumbles_and_one_with_none_does_not() {
        let mut s = full(16);
        let pad = add(&[&sine(40.0, 0.12, 16), &sine(440.0, 0.12, 16)]);
        s.push(both("pad", pad));
        let f = findings(&heard("rumble", &s, 16), &blocks(16), &[], &Limits::default());
        let r: Vec<&Finding> = f.iter().filter(|x| x.kind == "rumble").collect();
        assert_eq!(r.len(), 1, "{f:#?}");
        assert!(r[0].line.starts_with("rumble: bars 1-16: pad: ") && r[0].line.contains("eq pad add lowcut 80Hz") && r[0].tier == Tier::Once, "{}", r[0].line);
    }

    #[test]
    fn one_dry_held_track_among_wet_ones_is_a_note() {
        let s = full(16);
        let mut tracks: Vec<TrackFacts> = ["chords", "keys"].iter().map(|n| TrackFacts { name: n.to_string(), vol: 0.0, lane: false, space: true }).collect();
        let mut s2 = s.clone();
        s2.push(both("lead", sine(1200.0, 0.1, 16)));
        tracks.push(TrackFacts { name: "lead".into(), vol: 0.0, lane: false, space: false });
        let lim = Limits { reverb_return: Some("verb".into()), ..Limits::default() };
        let f = findings(&heard("dry", &s2, 16), &blocks(16), &tracks, &lim);
        let d = f.iter().find(|x| x.kind == "dry").unwrap_or_else(|| panic!("{f:#?}"));
        assert!(d.tier == Tier::Note && d.line.contains("send lead verb -14"), "{}", d.line);
    }

    #[test]
    fn two_bars_differ_when_the_level_or_the_brightness_moved() {
        let mut s = full(8);
        s[2].1 = gain(&s[2].1, 4, 8, 4.0);
        s[2].2 = gain(&s[2].2, 4, 8, 4.0);
        let h = heard("differs", &s, 8);
        assert!(!h.differs(1, 2) && h.differs(1, 5) && !h.differs(1, 99), "{:?}", h.bars);
        assert_eq!(h.plays_in("kick"), Some((1, 8, 8)));
    }
}
