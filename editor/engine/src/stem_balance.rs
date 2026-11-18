//! Reads the stems of a render and says which track is too loud for its job, and which two tracks
//! fill the same frequencies at the same moments. The agent can't hear, so `done` and `levels` read
//! these lines. Beside `mix_check`, which looks at the mix; this file looks at the tracks against
//! each other.
//!
//! A track's job comes from what the agent stated (`track set <t> job=`), then from the sound: a
//! short low hit is a kick, a short hit that isn't low is another drum, a held low sound is a bass,
//! and anything else is a held sound. A name with `vocal` or `vox` in it counts as a vocal.
//!
//! There are almost no professional stems to measure against, so these limits can't be calibrated
//! on pro multitracks. They come from two places: mixing rules of thumb (`OVER_KICK_DB`,
//! `OVER_VOCAL_DB`, `SHARE`), and the stems of eight songs made in this program (`HAT_UNDER_KICK_DB`,
//! `FIGHT_EACH`, `KICK_MIN_SHARE`, the job limits), set so only the worst one or two tracks of a song
//! are named. They aren't a measure of a good mix.

use crate::mix_check::{windows_of, Bars, Problem, Spectrum, Stem, FFT};
use crate::song_sound::{vol_change, TrackFacts};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// The bands `levels` prints, name and edges in Hz.
pub const BANDS: [(&str, f64, f64); 7] = [
    ("sub", 20.0, 60.0),
    ("bass", 60.0, 250.0),
    ("low mid", 250.0, 500.0),
    ("mid", 500.0, 2000.0),
    ("upper mid", 2000.0, 4000.0),
    ("presence", 4000.0, 8000.0),
    ("air", 8000.0, 20000.0),
];

/// A track counts as playing in a window above this many dB under the loudest track there.
const PLAYS_WITHIN_DB: f64 = 30.0;
/// A window where even the loudest track is below this isn't judged.
const QUIET_DB: f64 = -45.0;

/// Too loud: a held sound is this many dB over the kick's hits, in the same window.
pub const OVER_KICK_DB: f64 = 3.0;
/// Too loud: a hat's hits are less than this many dB under the kick's hits. On the eight songs
/// the hits of a hat sat 11 to 22 dB under the kick, and one sat at 6.
pub const HAT_UNDER_KICK_DB: f64 = 9.0;
/// Too loud: a backing sound is this many dB over the vocal, in the same window.
pub const OVER_VOCAL_DB: f64 = 0.0;
/// Too loud: one track has this share of all the tracks' energy, with at least `CROWD` others
/// playing.
pub const SHARE: f64 = 0.5;
const CROWD: usize = 3;
/// Same frequencies: both tracks together hold this share of the band and neither is under
/// `FIGHT_EACH` of it, frame by frame.
pub const FIGHT_EACH: f64 = 0.25;
/// The band has to carry this share of the whole window's energy.
pub const FIGHT_BAND_SHARE: f64 = 0.15;
/// Bands that can be fought over. Over 2 kHz, two tracks overlapping is ordinary brightness.
const FIGHT_BANDS: usize = 4;

/// Frame size for the shape of a hit: about 20 ms.
pub(crate) const FINE: usize = 1024;
/// A stem is a hit when the strongest fifth of its frames stands this far over its median frame.
pub const HIT_DB: f64 = 10.0;
/// A low stem is a kick when its hits stand this far over its median frame, or it's named kick.
pub const KICK_HIT_DB: f64 = 20.0;
/// A low hit not named kick carries at least this share of all the tracks' energy over the render
/// to count as the kick; a timpani or a bass drum in an orchestra doesn't, and shouldn't be the
/// level others are judged against. A track named kick counts however quiet it is: a pad far over
/// a quiet kick is the problem this file looks for.
pub const KICK_MIN_SHARE: f64 = 0.1;
/// A hit is a hat when this share of its energy is over 4 kHz.
pub const HAT_HIGH_SHARE: f64 = 0.6;
/// A stem is low when this share of its energy is under 250 Hz.
pub const LOW_SHARE: f64 = 0.6;

/// A problem has to last this many windows (about 3 seconds each).
pub const MIN_WINDOWS: usize = 3;
/// At most this many lines per render.
pub const MAX_FINDINGS: usize = 6;

/// A track's job in the song.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Kick,
    Drum,
    /// Hats, shakers, rides: hits made of treble.
    Hat,
    Bass,
    Vocal,
    Lead,
    Pad,
    /// A held sound that isn't low: a pad, chords or a lead; the sound can't say which.
    Held,
}

impl Job {
    /// The job the agent states with `track set <t> job=`.
    pub fn stated(word: &str) -> Option<Job> {
        match word {
            "kick" => Some(Job::Kick),
            "drum" => Some(Job::Drum),
            "hat" => Some(Job::Hat),
            "bass" => Some(Job::Bass),
            "vocal" => Some(Job::Vocal),
            "lead" => Some(Job::Lead),
            "pad" => Some(Job::Pad),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Job::Kick => "kick",
            Job::Drum => "drum",
            Job::Hat => "hat",
            Job::Bass => "bass",
            Job::Vocal => "vocal",
            Job::Lead => "lead",
            Job::Pad => "pad",
            Job::Held => "held",
        }
    }

    fn hits(self) -> bool {
        matches!(self, Job::Kick | Job::Drum | Job::Hat)
    }

    /// Sits under the kick and the vocal.
    fn backing(self) -> bool {
        matches!(self, Job::Pad | Job::Held)
    }
}

fn to_db(power: f64) -> f64 {
    10.0 * power.max(1e-20).log10()
}

/// One stem, frame by frame.
pub struct StemFrames {
    pub name: String,
    pub job: Job,
    /// How far its hits stand over its in-between frames (dB), and its share of energy under 250 Hz.
    pub shape: (f64, f64, f64),
    /// Energy of each `FINE`-sized frame, for the shape of its hits.
    pub(crate) fine: Vec<f64>,
    /// K-weighted energy of each FFT-sized frame.
    pub(crate) k: Vec<f64>,
    /// Energy per band of each frame.
    pub(crate) bands: Vec<[f64; 7]>,
    /// Side level against mid plus side, in percent: 0 is mono.
    pub(crate) width: f64,
}

/// How a stem's job reads from its sound: how far its hits stand over its in-between frames, as
/// a median over the windows it plays in (dB), and the share of its energy under 250 Hz and over
/// 4 kHz.
fn measure_shape(k: &[f64], fine: &[f64], bands: &[[f64; 7]], ws: &[Win]) -> (f64, f64, f64) {
    let per = FFT / FINE;
    let mut pulses: Vec<f64> = ws
        .iter()
        .filter(|w| w.a < k.len() && level(k, w) > -60.0)
        .map(|w| {
            let mut v: Vec<f64> = fine[(w.a * per).min(fine.len())..(w.b * per).min(fine.len())].to_vec();
            if v.is_empty() {
                return 1.0;
            }
            v.sort_by(|x, y| y.total_cmp(x));
            let top = (v.len() / 5).max(1);
            let hit = v[..top].iter().sum::<f64>() / top as f64;
            hit / v[v.len() / 2].max(1e-12)
        })
        .collect();
    pulses.sort_by(f64::total_cmp);
    let pulse = if pulses.is_empty() { 0.0 } else { to_db(pulses[pulses.len() / 2]) };
    let (mut lo, mut high, mut all) = (0f64, 0f64, 0f64);
    for b in bands {
        lo += b[0] + b[1];
        high += b[5] + b[6];
        all += b.iter().sum::<f64>();
    }
    if all > 0.0 {
        (pulse, lo / all, high / all)
    } else {
        (pulse, 0.0, 0.0)
    }
}

/// Fills in `shape` and each track's job. The kick is the low hit that stands out most and
/// carries real weight in the mix; every other low sound is a bass.
fn assign_jobs(tracks: &mut [StemFrames], ws: &[Win], stated: &HashMap<String, String>) {
    let shapes: Vec<(f64, f64, f64)> = tracks.iter().map(|t| measure_shape(&t.k, &t.fine, &t.bands, ws)).collect();
    let is_hit = |i: usize| shapes[i].0 >= HIT_DB;
    let is_low = |i: usize| shapes[i].1 >= LOW_SHARE;
    let named = |i: usize| tracks[i].name.to_ascii_lowercase().contains("kick");
    // of the low hits, one named kick wins; the sound alone can't tell a kick from a punchy bass
    let total: Vec<f64> = tracks.iter().map(|t| t.k.iter().sum::<f64>()).collect();
    let everyone: f64 = total.iter().sum();
    let weighs = |i: usize| everyone > 0.0 && total[i] / everyone >= KICK_MIN_SHARE;
    let kick = (0..tracks.len()).filter(|i| is_low(*i) && (named(*i) || (weighs(*i) && shapes[*i].0 >= KICK_HIT_DB))).max_by(|a, b| (named(*a), shapes[*a].0).partial_cmp(&(named(*b), shapes[*b].0)).unwrap_or(std::cmp::Ordering::Equal));
    for (i, t) in tracks.iter_mut().enumerate() {
        t.shape = shapes[i];
        let lower = t.name.to_ascii_lowercase();
        t.job = if let Some(j) = stated.get(&t.name).and_then(|w| Job::stated(w)) {
            j
        } else if lower.contains("vocal") || lower.contains("vox") {
            Job::Vocal
        } else if Some(i) == kick {
            Job::Kick
        } else if is_low(i) {
            Job::Bass
        } else if is_hit(i) && shapes[i].2 >= HAT_HIGH_SHARE {
            Job::Hat
        } else if is_hit(i) {
            Job::Drum
        } else {
            Job::Held
        };
    }
}

/// Reads a stem's frames.
fn frames_of(mut stem: Stem, spec: &mut Spectrum, sr: u32) -> StemFrames {
    let (mut l, mut r) = (Vec::new(), Vec::new());
    let total = stem.frames;
    stem.read(0, total, &mut l, &mut r);
    frames_from(stem.name.clone(), &l, &r, spec, sr)
}

/// The frames of a stem that is in memory.
pub(crate) fn frames_from(name: String, l: &[f32], r: &[f32], spec: &mut Spectrum, sr: u32) -> StemFrames {
    let total = l.len().min(r.len());
    let bins = FFT / 2 + 1;
    let mut p = vec![0f64; bins];
    let (mut k, mut bands) = (Vec::with_capacity(total / FFT), Vec::with_capacity(total / FFT));
    let hz = sr as f64 / FFT as f64;
    let edge: Vec<usize> = (0..bins).map(|i| band_of(i as f64 * hz)).collect();
    for chunk in 0..total / FFT {
        let a = chunk * FFT;
        p.iter_mut().for_each(|v| *v = 0.0);
        spec.add(l[a..a + FFT].iter().map(|v| *v as f64), &mut p);
        spec.add(r[a..a + FFT].iter().map(|v| *v as f64), &mut p);
        let w = spec.window_power();
        let mut e = 0f64;
        let mut b = [0f64; 7];
        for (i, v) in p.iter().enumerate() {
            e += v * spec.k_weight(i);
            if edge[i] < 7 {
                b[edge[i]] += v;
            }
        }
        k.push(e / w);
        bands.push(b.map(|v| v / w));
    }
    let fine = l.chunks(FINE).zip(r.chunks(FINE)).map(|(a, b)| a.iter().chain(b).map(|v| (*v as f64).powi(2)).sum::<f64>() / (2 * FINE) as f64).collect();
    let (mut mm, mut ss) = (0f64, 0f64);
    for (a, b) in l.iter().zip(r) {
        mm += ((a + b) as f64 / 2.0).powi(2);
        ss += ((a - b) as f64 / 2.0).powi(2);
    }
    let width = if mm + ss > 0.0 { 100.0 * ss.sqrt() / (mm.sqrt() + ss.sqrt()) } else { 0.0 };
    StemFrames { name, job: Job::Held, shape: (0.0, 0.0, 0.0), fine, k, bands, width }
}

fn band_of(f: f64) -> usize {
    BANDS.iter().position(|(_, lo, hi)| f >= *lo && f < *hi).unwrap_or(7)
}

/// A window of the render, in frames, with its bars.
pub(crate) struct Win {
    a: usize,
    b: usize,
    bars: (i64, i64),
    secs: (f64, f64),
}

fn wins_of(frames: usize, sr: u32, bars: Option<&Bars>) -> Vec<Win> {
    windows_of(frames * FFT, sr, bars)
        .into_iter()
        .map(|(a, b, bars)| Win { a: a / FFT, b: (b / FFT).min(frames), bars, secs: (a as f64 / sr as f64, b as f64 / sr as f64) })
        .filter(|w| w.b > w.a)
        .collect()
}

fn level(k: &[f64], w: &Win) -> f64 {
    let n = w.b.saturating_sub(w.a).min(k.len().saturating_sub(w.a));
    if n == 0 {
        return -200.0;
    }
    to_db(k[w.a..w.a + n].iter().sum::<f64>() / (w.b - w.a) as f64)
}

/// The level of the strongest fifth of a window's frames: what a short hit sounds like.
fn hit_level(k: &[f64], w: &Win) -> f64 {
    if w.a >= k.len() {
        return -200.0;
    }
    let mut v: Vec<f64> = k[w.a..w.b.min(k.len())].to_vec();
    v.sort_by(|x, y| y.total_cmp(x));
    let n = (v.len() / 5).max(1);
    to_db(v[..n].iter().sum::<f64>() / n as f64)
}

fn place_of(ws: &[Win], a: usize, b: usize) -> String {
    let (first, last) = (ws[a].bars.0, ws[b].bars.1);
    if first > 0 {
        if first == last { format!("bar {first}") } else { format!("bars {first}-{last}") }
    } else {
        format!("at {:.0}-{:.0} s", ws[a].secs.0, ws[b].secs.1)
    }
}

/// Runs of `hit` at least `MIN_WINDOWS` long; one miss between two hits is bridged.
fn long_runs(hit: &[bool]) -> Vec<(usize, usize)> {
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
    out.retain(|(a, b)| b + 1 - a >= MIN_WINDOWS);
    out
}

/// A problem, and the tracks it names.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub problem: Problem,
    pub tracks: Vec<String>,
}

struct Finding {
    /// Higher is worse: how long it lasts times how far past its limit it is.
    weight: f64,
    found: Found,
}

/// The worst run of `hit`, as one finding.
fn longest(hit: &[bool]) -> Option<(usize, usize)> {
    long_runs(hit).into_iter().max_by_key(|(a, b)| b - a)
}

/// Reads the stems of the tracks in `plain` (every stem when it's empty): group and return stems
/// are other tracks added up and would count twice.
pub(crate) fn read_tracks(stems: &Path, bars: Option<&Bars>, stated: &HashMap<String, String>, plain: &HashSet<String>) -> Option<(Vec<StemFrames>, Vec<Win>)> {
    // a render made for the checks keeps the stems' figures, not their audio
    if let Some(f) = crate::stem_figures::StemFigures::load(stems) {
        let mut tracks: Vec<StemFrames> = f.stems.iter().filter(|s| plain.is_empty() || plain.contains(&s.name)).filter(|s| !not_music(&s.name)).map(|s| s.frames()).collect();
        if tracks.is_empty() {
            return None;
        }
        let frames = tracks.iter().map(|t| t.k.len()).max()?;
        let ws = wins_of(frames, f.sr, bars);
        assign_jobs(&mut tracks, &ws, stated);
        return Some((tracks, ws));
    }
    let files: Vec<Stem> = crate::mix_check::stem_files(stems).iter().filter_map(|p| Stem::open(p)).filter(|s| plain.is_empty() || plain.contains(&s.name)).filter(|s| !not_music(&s.name)).collect();
    let sr = files.first()?.sr;
    let mut spec = Spectrum::new(sr);
    let mut tracks: Vec<StemFrames> = files.into_iter().map(|s| frames_of(s, &mut spec, sr)).collect();
    let frames = tracks.iter().map(|t| t.k.len()).max()?;
    let ws = wins_of(frames, sr, bars);
    assign_jobs(&mut tracks, &ws, stated);
    Some((tracks, ws))
}

/// `read_tracks` for stems that are in memory: name, left and right.
pub(crate) fn tracks_from(stems: &[(&str, &[f32], &[f32])], sr: u32, bars: Option<&Bars>, stated: &HashMap<String, String>) -> Option<(Vec<StemFrames>, Vec<Win>)> {
    let mut spec = Spectrum::new(sr);
    let mut tracks: Vec<StemFrames> = stems.iter().filter(|s| !not_music(s.0)).map(|(n, l, r)| frames_from(n.to_string(), l, r, &mut spec, sr)).collect();
    let frames = tracks.iter().map(|t| t.k.len()).max()?;
    let ws = wins_of(frames, sr, bars);
    assign_jobs(&mut tracks, &ws, stated);
    Some((tracks, ws))
}

/// A click track or a metronome keeps time for the player; it isn't part of the mix.
pub fn not_music(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "click" || n.starts_with("click_") || n.starts_with("metronome")
}

/// The balance problems of a render, from its stems: the worst ones, at most `MAX_FINDINGS`.
/// `stated` maps a track to the job the agent gave it; `plain` is the tracks to read.
pub fn check(stems: &Path, bars: Option<&Bars>, stated: &HashMap<String, String>, plain: &HashSet<String>) -> Vec<Found> {
    check_with(stems, bars, stated, plain, &[])
}

/// `check`, with the faders of the song's tracks, so a line that says how far to lower a track
/// also says the value to set.
pub fn check_with(stems: &Path, bars: Option<&Bars>, stated: &HashMap<String, String>, plain: &HashSet<String>, faders: &[TrackFacts]) -> Vec<Found> {
    let Some((tracks, ws)) = read_tracks(stems, bars, stated, plain) else { return vec![] };
    judge(&tracks, &ws, faders)
}

/// `lower it about 4 dB: track set pad vol=-10 (it is -6 now)`.
fn lower(faders: &[TrackFacts], name: &str, db: f64) -> String {
    let n = db.ceil().max(1.0);
    format!("lower it about {n:.0} dB: {}", vol_change(faders, name, -n))
}

/// The problems of tracks already read.
fn judge(tracks: &[StemFrames], ws: &[Win], faders: &[TrackFacts]) -> Vec<Found> {
    let levels: Vec<Vec<f64>> = tracks.iter().map(|t| ws.iter().map(|w| level(&t.k, w)).collect()).collect();
    let hits: Vec<Vec<f64>> = tracks.iter().map(|t| ws.iter().map(|w| hit_level(&t.k, w)).collect()).collect();
    let loudest: Vec<f64> = (0..ws.len()).map(|w| levels.iter().map(|l| l[w]).fold(f64::NEG_INFINITY, f64::max)).collect();
    let plays = |t: usize, w: usize| levels[t][w] > loudest[w] - PLAYS_WITHIN_DB && loudest[w] > QUIET_DB;

    let mut found: Vec<Finding> = vec![];
    too_loud(tracks, ws, &levels, &hits, &plays, faders, &mut found);
    fights(tracks, ws, &plays, &mut found);

    found.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    let mut seen: Vec<String> = vec![];
    let mut out = vec![];
    for f in found {
        if f.found.tracks.iter().all(|t| seen.contains(t)) {
            continue;
        }
        seen.extend(f.found.tracks.iter().cloned());
        out.push(f.found);
        if out.len() == MAX_FINDINGS {
            break;
        }
    }
    out
}

fn too_loud(tracks: &[StemFrames], ws: &[Win], levels: &[Vec<f64>], hits: &[Vec<f64>], plays: &dyn Fn(usize, usize) -> bool, faders: &[TrackFacts], out: &mut Vec<Finding>) {
    // a backing sound over the kick's hits
    for (t, tr) in tracks.iter().enumerate().filter(|(_, x)| x.job.backing()) {
        let over: Vec<f64> = (0..ws.len())
            .map(|w| {
                tracks.iter().enumerate().filter(|(k, x)| x.job == Job::Kick && plays(*k, w)).map(|(k, _)| levels[t][w] - hits[k][w]).fold(f64::NEG_INFINITY, f64::max)
            })
            .collect();
        let hit: Vec<bool> = (0..ws.len()).map(|w| plays(t, w) && over[w] >= OVER_KICK_DB).collect();
        if let Some((a, b)) = longest(&hit) {
            let db = over[a..=b].iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            let kick = tracks.iter().find(|x| x.job == Job::Kick).map(|x| x.name.as_str()).unwrap_or("the kick");
            out.push(Finding {
                weight: (b + 1 - a) as f64 * db,
                found: Found { problem: Problem::of_stems("too loud", place_of(ws, a, b), tr.name.clone(), format!("{db:.0} dB over the hits of {kick}, and a held sound stays under {OVER_KICK_DB:.0} dB over them; {}", lower(faders, &tr.name, db - OVER_KICK_DB + 1.0))), tracks: vec![tr.name.clone()] },
            });
        }
    }

    // a hat near the kick
    for (t, tr) in tracks.iter().enumerate().filter(|(_, x)| x.job == Job::Hat) {
        let under: Vec<f64> = (0..ws.len())
            .map(|w| tracks.iter().enumerate().filter(|(k, x)| x.job == Job::Kick && plays(*k, w)).map(|(k, _)| hits[k][w] - hits[t][w]).fold(f64::INFINITY, f64::min))
            .collect();
        let hit: Vec<bool> = (0..ws.len()).map(|w| plays(t, w) && under[w] < HAT_UNDER_KICK_DB).collect();
        if let Some((a, b)) = longest(&hit) {
            let db = under[a..=b].iter().cloned().fold(f64::INFINITY, f64::min);
            let kick = tracks.iter().find(|x| x.job == Job::Kick).map(|x| x.name.as_str()).unwrap_or("the kick");
            out.push(Finding {
                weight: (b + 1 - a) as f64 * (HAT_UNDER_KICK_DB - db + 1.0),
                found: Found { problem: Problem::of_stems("too loud", place_of(ws, a, b), tr.name.clone(), format!("its hits are only {db:.0} dB under the hits of {kick}, and a hat sits {HAT_UNDER_KICK_DB:.0} dB or more under them; {}", lower(faders, &tr.name, HAT_UNDER_KICK_DB - db + 1.0))), tracks: vec![tr.name.clone()] },
            });
        }
    }

    // anything but the drums over a vocal
    for (v, vocal) in tracks.iter().enumerate().filter(|(_, x)| x.job == Job::Vocal) {
        for (t, tr) in tracks.iter().enumerate().filter(|(k, x)| *k != v && x.job.backing() || (*k != v && x.job == Job::Lead)) {
            let over: Vec<f64> = (0..ws.len()).map(|w| levels[t][w] - levels[v][w]).collect();
            let hit: Vec<bool> = (0..ws.len()).map(|w| plays(t, w) && plays(v, w) && over[w] >= OVER_VOCAL_DB).collect();
            if let Some((a, b)) = longest(&hit) {
                let db = over[a..=b].iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                out.push(Finding {
                    weight: (b + 1 - a) as f64 * (db + 4.0),
                    found: Found { problem: Problem::of_stems("too loud", place_of(ws, a, b), tr.name.clone(), format!("{db:.0} dB over {}, and the vocal stays on top; {}", vocal.name, lower(faders, &tr.name, db - OVER_VOCAL_DB + 1.0))), tracks: vec![tr.name.clone(), vocal.name.clone()] },
                });
            }
        }
    }

    // one track over all the others put together; the kick and bass carry most of the energy in
    // any mix, so only the others count here
    for (t, tr) in tracks.iter().enumerate().filter(|(_, x)| !matches!(x.job, Job::Kick | Job::Bass)) {
        let shares: Vec<f64> = (0..ws.len())
            .map(|w| {
                let all: f64 = (0..tracks.len()).map(|o| 10f64.powf(levels[o][w] / 10.0)).sum();
                10f64.powf(levels[t][w] / 10.0) / all.max(1e-20)
            })
            .collect();
        let crowd: Vec<usize> = (0..ws.len()).map(|w| (0..tracks.len()).filter(|o| *o != t && plays(*o, w)).count()).collect();
        let hit: Vec<bool> = (0..ws.len()).map(|w| plays(t, w) && shares[w] >= SHARE && crowd[w] >= CROWD).collect();
        if let Some((a, b)) = longest(&hit) {
            let share = shares[a..=b].iter().cloned().fold(0.0, f64::max);
            let others = crowd[a..=b].iter().max().copied().unwrap_or(0);
            out.push(Finding {
                weight: (b + 1 - a) as f64 * 10.0 * share,
                found: Found { problem: Problem::of_stems("too loud", place_of(ws, a, b), tr.name.clone(), format!(
                        "{:.0}% of the energy of all {} tracks that play, and no track but the kick and bass holds {:.0}%; {}, or take out notes so it plays less",
                        share * 100.0,
                        others + 1,
                        SHARE * 100.0,
                        // down to two fifths of the energy
                        lower(faders, &tr.name, 10.0 * ((share.min(0.99) / (1.0 - share.min(0.99))) / (0.4 / 0.6)).log10())
                    )), tracks: vec![tr.name.clone()] },
            });
        }
    }
}

fn fights(tracks: &[StemFrames], ws: &[Win], plays: &dyn Fn(usize, usize) -> bool, out: &mut Vec<Finding>) {
    for a in 0..tracks.len() {
        for c in a + 1..tracks.len() {
            let (x, y) = (&tracks[a], &tracks[c]);
            // drums that hit together are layered on purpose
            if x.job.hits() && y.job.hits() {
                continue;
            }
            let mut best: Option<(usize, usize, usize, f64, f64)> = None;
            for band in 0..FIGHT_BANDS {
                let stats: Vec<(f64, f64)> = ws.iter().map(|w| overlap(tracks, a, c, band, w)).collect();
                let hit: Vec<bool> = (0..ws.len()).map(|w| plays(a, w) && plays(c, w) && stats[w].0 >= FIGHT_EACH && stats[w].1 >= FIGHT_BAND_SHARE).collect();
                if let Some((s, e)) = longest(&hit) {
                    let share = stats[s..=e].iter().map(|v| v.0).sum::<f64>() / (e + 1 - s) as f64;
                    let band_share = stats[s..=e].iter().map(|v| v.1).sum::<f64>() / (e + 1 - s) as f64;
                    if best.map(|b| (e + 1 - s) as f64 * share > (b.1 + 1 - b.0) as f64 * b.3).unwrap_or(true) {
                        best = Some((s, e, band, share, band_share));
                    }
                }
            }
            if let Some((s, e, band, share, band_share)) = best {
                let (name, lo, hi) = BANDS[band];
                // the one that gives way: not the kick or the bass, else the second
                let (keep, cut) = if matches!(x.job, Job::Kick | Job::Bass) || !matches!(y.job, Job::Kick | Job::Bass) { (x, y) } else { (y, x) };
                let how = if band < 2 && !matches!(cut.job, Job::Kick | Job::Bass) {
                    format!("eq {} add lowcut {hi:.0}Hz", cut.name)
                } else {
                    format!("eq {} add bell {:.0}Hz -4dB q=1", cut.name, (lo * hi).sqrt())
                };
                let weight = (e + 1 - s) as f64 * 20.0 * share * band_share.sqrt();
                out.push(Finding {
                    weight,
                    found: Found {
                        problem: Problem::of_stems(
                            "same frequencies",
                            place_of(ws, s, e),
                            format!("{} and {}", x.name, y.name),
                            format!(
                                "both fill the {name} band ({lo:.0}-{hi:.0} Hz) at the same moments, {:.0}% of it each; let {} have it: fx {} add eq, then {how} (a track that has an eq needs only the second), or duck it under the other: sidechain {} from {} depth=4dB",
                                share * 100.0,
                                keep.name,
                                cut.name,
                                cut.name,
                                keep.name
                            ),
                        ),
                        tracks: vec![x.name.clone(), y.name.clone()],
                    },
                });
            }
        }
    }
}

/// For two tracks in a window and a band: the smaller track's share of the band's energy, frame
/// by frame, and the band's share of all the energy in the window.
fn overlap(tracks: &[StemFrames], a: usize, c: usize, band: usize, w: &Win) -> (f64, f64) {
    let (mut both, mut band_all, mut every) = (0f64, 0f64, 0f64);
    for f in w.a..w.b {
        let get = |t: usize| tracks[t].bands.get(f).map(|b| b[band]).unwrap_or(0.0);
        both += get(a).min(get(c));
        for t in tracks {
            if let Some(b) = t.bands.get(f) {
                band_all += b[band];
                every += b.iter().sum::<f64>();
            }
        }
    }
    (if band_all > 0.0 { both / band_all } else { 0.0 }, if every > 0.0 { band_all / every } else { 0.0 })
}

/// What `levels` prints about fullness: how many tracks play and how far the level moves across
/// the render's windows.
pub fn fullness_line(stems: &Path, bars: Option<&Bars>, stated: &HashMap<String, String>, plain: &HashSet<String>) -> Option<String> {
    let (tracks, ws) = read_tracks(stems, bars, stated, plain)?;
    if ws.len() < 2 {
        return None;
    }
    let (mut least, mut most) = (usize::MAX, 0usize);
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for w in &ws {
        let ls: Vec<f64> = tracks.iter().map(|t| level(&t.k, w)).collect();
        let loud = ls.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let n = ls.iter().filter(|v| **v > loud - PLAYS_WITHIN_DB).count();
        least = least.min(n);
        most = most.max(n);
        let all = to_db(ls.iter().map(|v| 10f64.powf(v / 10.0)).sum::<f64>());
        low = low.min(all);
        high = high.max(all);
    }
    Some(format!("fullness: {least} to {most} tracks play across the bars; the level moves {:.0} dB between them", high - low))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SR: u32 = 48000;
    const SECS: usize = 16;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("stem-balance-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(dir: &Path, name: &str, x: &[f32]) {
        let spec = hound::WavSpec { channels: 2, sample_rate: SR, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(dir.join(format!("{name}.wav")), spec).unwrap();
        for v in x {
            w.write_sample((v * 8388607.0) as i32).unwrap();
            w.write_sample((v * 8388607.0) as i32).unwrap();
        }
        w.finalize().unwrap();
    }

    fn n() -> usize {
        SR as usize * SECS
    }

    fn sine(f: f64, amp: f32) -> Vec<f32> {
        (0..n()).map(|i| amp * (2.0 * std::f64::consts::PI * f * i as f64 / SR as f64).sin() as f32).collect()
    }

    /// Four on the floor: a short low thump every beat at 120 bpm.
    fn kick(amp: f32) -> Vec<f32> {
        let beat = SR as usize / 2;
        (0..n())
            .map(|i| {
                let t = (i % beat) as f64 / SR as f64;
                amp * ((-t * 26.0).exp() * (2.0 * std::f64::consts::PI * 55.0 * t).sin()) as f32
            })
            .collect()
    }

    /// Short noise-free ticks made of 9 kHz, every eighth note.
    fn hat(amp: f32) -> Vec<f32> {
        let eighth = SR as usize / 4;
        (0..n())
            .map(|i| {
                let t = (i % eighth) as f64 / SR as f64;
                amp * ((-t * 60.0).exp() * (2.0 * std::f64::consts::PI * 9000.0 * t).sin()) as f32
            })
            .collect()
    }

    fn bars() -> Bars {
        // 2 s bars at 120 bpm: windows are two bars, as with any bar map
        Bars { first: 1, starts: (0..=(SECS / 2)).map(|b| b as f64 * 2.0).collect() }
    }

    fn found(dir: &Path, stated: &[(&str, &str)]) -> Vec<Found> {
        let map: HashMap<String, String> = stated.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        check(dir, Some(&bars()), &map, &HashSet::new())
    }

    #[test]
    fn a_balanced_set_of_tracks_says_nothing() {
        let d = scratch("clean");
        write(&d, "kick", &kick(0.8));
        write(&d, "bass", &sine(80.0, 0.3));
        write(&d, "pad", &sine(440.0, 0.1));
        write(&d, "hat", &hat(0.1));
        write(&d, "lead", &sine(880.0, 0.15));
        assert_eq!(found(&d, &[]), vec![], "a mix with one thing on top");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_held_sound_over_the_kicks_hits_is_named_with_bars_and_numbers() {
        let d = scratch("over-kick");
        write(&d, "kick", &kick(0.3));
        write(&d, "thing", &sine(440.0, 0.9));
        let f = found(&d, &[]);
        assert_eq!(f.len(), 1, "{f:?}");
        let line = f[0].problem.line();
        assert!(line.starts_with("too loud: bars 1-") && line.contains("thing:") && line.contains("over the hits of kick"), "{line}");
        assert!(line.contains("track set thing vol="), "{line}");
        // the agent says it is the lead: the kick no longer limits it
        assert_eq!(found(&d, &[("thing", "lead")]), vec![], "a stated lead");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_kick_with_no_weight_in_the_mix_sets_no_limit() {
        // an orchestra with a quiet bass drum: the strings aren't too loud for it
        let d = scratch("orchestra");
        write(&d, "bd", &kick(0.02));
        write(&d, "strings", &sine(440.0, 0.5));
        let f = found(&d, &[]);
        assert!(f.is_empty(), "{f:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_hat_near_the_kick_is_too_loud() {
        let d = scratch("hat");
        write(&d, "kick", &kick(0.5));
        write(&d, "hat", &hat(0.45));
        let f = found(&d, &[]);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].problem.line().contains("dB under the hits of kick"), "{f:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_held_sound_over_the_vocal_is_too_loud_and_the_name_marks_a_vocal() {
        let d = scratch("vocal");
        write(&d, "vox", &sine(300.0, 0.05));
        write(&d, "lead", &sine(700.0, 0.2));
        write(&d, "kick", &kick(0.8));
        let f = found(&d, &[]);
        assert!(f.iter().any(|x| x.problem.line().contains("dB over vox")), "{f:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn one_track_with_most_of_the_energy_is_too_loud() {
        let d = scratch("share");
        write(&d, "loud", &sine(500.0, 0.8));
        write(&d, "pad", &sine(900.0, 0.04));
        write(&d, "pluck", &sine(1400.0, 0.04));
        write(&d, "strings", &sine(1800.0, 0.04));
        let f = found(&d, &[]);
        assert!(f.iter().any(|x| x.problem.line().contains("loud: ") && x.problem.line().contains("% of the energy")), "{f:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn two_held_basses_fight_and_a_kick_against_a_bass_does_not() {
        let d = scratch("fight");
        write(&d, "bass1", &sine(100.0, 0.4));
        write(&d, "bass2", &sine(110.0, 0.4));
        write(&d, "kick", &kick(0.9));
        let f = found(&d, &[]);
        assert!(f.iter().any(|x| x.tracks == vec!["bass1", "bass2"] && x.problem.kind == "same frequencies" && x.problem.line().contains("bass band")), "{f:?}");
        assert!(!f.iter().any(|x| x.problem.line().contains("kick") && x.problem.kind == "same frequencies"), "{f:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_plain_tracks_are_read_and_click_is_left_out() {
        let d = scratch("plain");
        write(&d, "kick", &kick(0.3));
        write(&d, "click", &sine(440.0, 0.9));
        assert_eq!(found(&d, &[]), vec![], "a click track");
        write(&d, "bus", &sine(440.0, 0.9));
        let plain: HashSet<String> = ["kick".to_string()].into_iter().collect();
        assert_eq!(check(&d, Some(&bars()), &HashMap::new(), &plain), vec![], "a group stem");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_fullness_line_counts_tracks_and_the_level_range() {
        let d = scratch("fullness");
        write(&d, "kick", &kick(0.5));
        let mut quiet = sine(500.0, 0.5);
        for v in quiet.iter_mut().skip(n() / 2) {
            *v = 0.0;
        }
        write(&d, "pad", &quiet);
        let line = fullness_line(&d, Some(&bars()), &HashMap::new(), &HashSet::new()).unwrap();
        assert!(line.starts_with("fullness: 1 to 2 tracks play"), "{line}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_stems_means_no_findings() {
        let d = scratch("empty");
        assert_eq!(found(&d, &[]), vec![]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
