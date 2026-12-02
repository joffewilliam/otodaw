//! What `done` and `levels` read in the written notes, beside what a render shows: parts that are
//! typed in and not played.
//!
//! - `restarts every bar`: a sound that holds plays one long note a bar, each one starting on the
//!   bar line, with nothing held over a bar line and nothing shaping the level.
//! - `flat velocity`: a recorded instrument plays every note at one velocity, or at one velocity
//!   a bar; or every pitched track of the song, whatever it loads, plays at one velocity.
//! - `slow attack`: a run of notes shorter than the time the loaded sound takes to speak.
//! - `same rhythm`: many pitched tracks play one rhythm for a long stretch.
//! - `no space`: no pitched track has a reverb or a delay, of its own or through a send.
//!
//! Each kind is one line that names the tracks and bars and the change to make, and stops `done`
//! once (`Tier::Once`). Drums, percussion and arpeggiated tracks are left out, and a track whose
//! sound is not known (a plugin, an SFZ file, a synth sound that was changed) is not judged by
//! its sound.

use crate::roll::{self, Key, TICKS_PER_BEAT};
use crate::song::{Clip, Song};
use crate::timing::Timing;
use engine::song_sound::{Finding, Tier};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A stretch has at least this many bars before a line is written about it.
pub const STRETCH_BARS: usize = 8;
/// `restarts every bar`: at least this share of the stretch's bars restart (7 of 8), and a note
/// fills at least this share of its bar (a shorter note on each bar line is a rhythm figure).
const RESTART_SHARE: (usize, usize) = (7, 8);
const LONG_NOTE: f64 = 0.75;
/// `flat velocity`: at least this many note starts in the stretch, and two a bar or more;
/// velocities this close are one velocity; and for "one velocity a bar", at least this many bars
/// with three or more starts.
const FLAT_STARTS: usize = 16;
const FLAT_SPREAD: u8 = 3;
const FLAT_BARS: usize = 6;
/// `flat velocity` for the whole song: every pitched track with enough notes to judge plays at
/// one velocity, and there are at least this many of them.
const FLAT_ALL_TRACKS: usize = 2;
/// `slow attack`: a sound that takes at least this long to speak is checked; a note counts as too
/// short when it sounds for less than this many times the attack; and a run has this many notes.
const ATTACK_MIN_MS: i64 = 30;
const ATTACK_TIMES: f64 = 1.25;
const ATTACK_RUN: usize = 8;
/// `same rhythm`: this many pitched tracks with the same note starts in a bar make a block bar;
/// a line is written for this many block bars in a row, or when they are this many and half of
/// the bars in which pitched tracks play.
pub const BLOCK_TRACKS: usize = 6;
const BLOCK_BARS: usize = 16;
/// `no space`: at least this many pitched tracks that are not the bass, and this many bars.
const SPACE_TRACKS: usize = 3;
const SPACE_BARS: usize = 16;
/// Tracks a line names before "and N more".
const NAMED: usize = 5;

/// What is known about the sound a track loads.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    /// The instrument's or preset's name.
    pub name: String,
    /// Milliseconds a test note took to reach its level.
    pub attack_ms: i64,
    /// A held note keeps sounding (bowed, blown, sung), where a struck or plucked one fades.
    pub sustains: bool,
    /// A player of this instrument shapes each note's loudness: a recorded instrument that is
    /// not an organ or a harpsichord.
    pub velocity: bool,
}

/// The sound of the instrument a track loads, when the instrument's own measurements say:
/// a recorded instrument's `[sound]` table, or a synth preset that has no control changed
/// (`synth_sounds`). None for drums and percussion and for everything else.
pub fn sound_of(song: &Song, track: &str) -> Option<Sound> {
    let p = song.instrument(track)?;
    if crate::builtin::file_id(&p.id).is_some() {
        let lib = crate::instfile::library();
        let d = lib.of_plugin(&p.id)?;
        if d.kind == crate::instfile::Kind::Kit {
            return None;
        }
        let f = d.sound.as_ref()?;
        let l = format!("{} {}", d.name, d.family).to_lowercase();
        let velocity = !["organ", "harpsichord", "accordion", "bagpipe", "harmonica"].iter().any(|w| l.contains(w));
        return Some(Sound { name: d.name.clone(), attack_ms: f.attack_ms, sustains: f.sustains, velocity });
    }
    if p.id == "builtin:synth" && p.params.is_empty() && p.state.is_empty() {
        if instruments::synth::presets::info(&p.preset).is_some_and(|i| i.group == "Drums") {
            return None;
        }
        let f = crate::synth_sounds::of(&p.preset)?;
        return Some(Sound { name: p.preset.clone(), attack_ms: f.attack_ms, sustains: f.sustains, velocity: false });
    }
    None
}

/// One note as it plays, in beats from the song start.
#[derive(Clone, Copy, Debug)]
struct Hit {
    start: f64,
    end: f64,
}

/// One bar of one track.
#[derive(Clone, Debug, Default)]
struct BarOf {
    /// The notes that start in the bar: ticks from the bar line, velocity, pitch.
    starts: Vec<(i64, u8, i64)>,
    /// A note that started in an earlier bar still sounds.
    held_in: bool,
    /// A note that starts here sounds past the next bar line.
    crosses: bool,
    /// Where the last note that starts here ends, as a share of the bar (1 = the next bar line).
    end: f64,
    /// The first bar of the clip the notes are in, for the `roll` line a finding proposes.
    clip_bar: i64,
}

impl BarOf {
    fn sounds(&self) -> bool {
        self.held_in || !self.starts.is_empty()
    }
}

/// One pitched track's notes.
struct Part {
    name: String,
    hits: Vec<Hit>,
    bars: Vec<BarOf>,
    /// A clip or the track has accents that differ from step to step.
    accented: bool,
    arp: bool,
}

const EPS: f64 = 1.0 / 96.0;

fn uneven(accent: &[f64]) -> bool {
    accent.iter().any(|a| (a - accent[0]).abs() > 0.02)
}

fn read(song: &Song) -> Option<(Vec<Part>, Timing)> {
    let flat = crate::pattern::flat(song).ok()?;
    let tm = flat.timing();
    let total = song.info.bars.max(0) as usize;
    let mut out: Vec<Part> = vec![];
    for t in flat.tracks.iter().filter(|t| t.kind == "track" && !t.mute) {
        if !crate::render_check::plays_pitches(&flat, &t.name) || crate::quality::is_drum(&flat, &t.name) {
            continue;
        }
        let clips: Vec<&Clip> = flat.clips.iter().filter(|c| c.track == t.name && !c.mute && c.is_note()).collect();
        if clips.is_empty() {
            continue;
        }
        let mut part = Part { name: t.name.clone(), hits: vec![], bars: vec![BarOf::default(); total], accented: false, arp: !t.arp.is_empty() };
        for c in clips {
            let Ok(text) = roll::Text::read(c.notes.as_deref().unwrap_or("")) else { continue };
            part.accented |= uneven(&flat.clip_feel(c).accent);
            let key = Key::parse(flat.clip_key(c)).ok();
            let (start, len) = crate::commands::repeats::clip_span(&tm, c);
            let ticks = (len * TICKS_PER_BEAT as f64).round() as i64;
            for n in text.played(&flat.clip_meter(c), 0, ticks).iter().filter(|n| !n.mute) {
                let pitch = match &key {
                    Some(k) => k.midi(&n.pitch, c.octave),
                    None => 12 * (c.octave + n.pitch.octave) + 2 * n.pitch.degree + n.pitch.alter,
                };
                let a = start + n.start as f64 / TICKS_PER_BEAT as f64;
                let b = start + (n.start + n.len) as f64 / TICKS_PER_BEAT as f64;
                part.hits.push(Hit { start: a, end: b });
                let first = tm.bar_at_beat(a + 1e-9).floor() as i64;
                let mut bar = first;
                loop {
                    let (b0, b1) = (tm.beat_at(bar as f64), tm.beat_at((bar + 1) as f64));
                    if (1..=total as i64).contains(&bar) {
                        let x = &mut part.bars[bar as usize - 1];
                        if bar == first {
                            x.starts.push((((a - b0) * TICKS_PER_BEAT as f64).round() as i64, n.vel, pitch));
                            x.crosses |= b > b1 + EPS;
                            x.end = x.end.max((b.min(b1) - b0) / (b1 - b0).max(1e-9));
                            if x.clip_bar == 0 {
                                x.clip_bar = c.bars[0];
                            }
                        } else {
                            x.held_in = true;
                        }
                    }
                    bar += 1;
                    if b <= b1 + EPS || bar > total as i64 + 1 {
                        break;
                    }
                }
            }
        }
        part.hits.sort_by(|x, y| x.start.total_cmp(&y.start));
        out.push(part);
    }
    Some((out, tm))
}

/// Something moves the level or the tone of the track in bars `a` to `b`: an automation lane or
/// clip on it or on its group (not pan), or a controller lane on one of its note clips.
fn shaped(song: &Song, track: &str, a: i64, b: i64) -> bool {
    let group = song.tracks.iter().find(|t| t.name == track).map(|t| t.group.as_str()).unwrap_or("");
    let on = |t: &str| t == track || (!group.is_empty() && t == group);
    let (lo, hi) = (a as f64, (b + 1) as f64);
    let lane = song.automation.iter().any(|l| {
        on(&l.track)
            && l.param != "pan"
            && (l.lfo.is_some() || {
                let inside: Vec<f64> = l.points.iter().filter(|p| p.bar.v >= lo - 1.0 && p.bar.v <= hi).map(|p| p.value.v).collect();
                let spans = l.points.first().is_some_and(|p| p.bar.v < hi) && l.points.last().is_some_and(|p| p.bar.v > lo);
                spans && l.points.len() >= 2 && (inside.len() < 2 || inside.iter().any(|v| (v - inside[0]).abs() > 1e-9))
            })
    });
    let clip = song.automation_clips.iter().any(|c| on(&c.track) && c.param != "pan" && c.points.len() >= 2 && c.start.v < hi && c.start.v + c.len.v > lo);
    let ctl = song.clips.iter().any(|c| c.track == track && !c.mute && c.bars[0] <= b && c.bars[1] >= a && c.controllers.iter().any(|l| l.points.len() >= 2));
    lane || clip || ctl
}

fn bars_text(a: i64, b: i64) -> String {
    if a == b {
        format!("bar {a}")
    } else {
        format!("bars {a}-{b}")
    }
}

/// `violins (bars 1-64), violas (bars 9-64) and 3 more tracks`.
fn listed(items: &[(String, i64, i64)]) -> String {
    let mut out: Vec<String> = items.iter().take(NAMED).map(|(n, a, b)| format!("{n} ({})", bars_text(*a, *b))).collect();
    let text = if items.len() > NAMED {
        let more = items.len() - NAMED;
        format!("{} and {more} more track{}", out.join(", "), if more == 1 { "" } else { "s" })
    } else if out.len() > 1 {
        let last = out.pop().unwrap();
        format!("{} and {last}", out.join(", "))
    } else {
        out.join("")
    };
    text
}

/// The stretches of bars (1-based, inclusive) in a row in which the track sounds.
fn runs(bars: &[BarOf]) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut at = 0;
    while at < bars.len() {
        if bars[at].sounds() {
            let from = at;
            while at < bars.len() && bars[at].sounds() {
                at += 1;
            }
            out.push((from + 1, at));
        } else {
            at += 1;
        }
    }
    out
}

/// The longest stretch of each track in which nearly every bar is one long note that starts on
/// the bar line and is not held over the next one.
fn restarts(song: &Song, parts: &[Part], sounds: &dyn Fn(&str) -> Option<Sound>) -> Vec<(String, i64, i64, i64)> {
    let mut out = vec![];
    for p in parts.iter().filter(|p| !p.arp) {
        if !sounds(&p.name).is_some_and(|s| s.sustains) {
            continue;
        }
        // a bar restarts: every note starts on the bar line, none comes in held or goes out
        // held, the notes fill the bar, and there is a gap before the next bar or the bar
        // strikes the pitches of the bar before it again
        let pitches = |b: &BarOf| b.starts.iter().map(|s| s.2).collect::<BTreeSet<i64>>();
        let is: Vec<bool> = (0..p.bars.len())
            .map(|i| {
                let b = &p.bars[i];
                let plain = !b.starts.is_empty() && !b.held_in && !b.crosses && b.starts.iter().all(|s| s.0.abs() <= 3) && b.end >= LONG_NOTE;
                let gap = b.end < 1.0 - EPS / 4.0;
                let again = i > 0 && !p.bars[i - 1].starts.is_empty() && pitches(&p.bars[i - 1]) == pitches(b);
                let next_again = i + 1 < p.bars.len() && !p.bars[i + 1].starts.is_empty() && pitches(&p.bars[i + 1]) == pitches(b);
                plain && (gap || again || next_again)
            })
            .collect();
        let mut best: Option<(usize, usize)> = None;
        for (from, to) in runs(&p.bars) {
            let mut i = from;
            while i <= to {
                if !is[i - 1] {
                    i += 1;
                    continue;
                }
                let (mut end, mut hit, mut n) = (i, 0usize, 0usize);
                for j in i..=to {
                    n += 1;
                    hit += is[j - 1] as usize;
                    if is[j - 1] && hit * RESTART_SHARE.1 >= n * RESTART_SHARE.0 {
                        end = j;
                    }
                }
                let len = end - i + 1;
                if len >= STRETCH_BARS && !shaped(song, &p.name, i as i64, end as i64) && best.is_none_or(|(a, b)| len > b - a + 1) {
                    best = Some((i, end));
                }
                i = end + 1;
            }
        }
        if let Some((a, b)) = best {
            let clip_bar = p.bars[a - 1].clip_bar.max(1);
            out.push((p.name.clone(), a as i64, b as i64, clip_bar));
        }
    }
    out.sort_by_key(|x| std::cmp::Reverse(x.2 - x.1));
    out
}

/// The note starts of a stretch of bars: the highest velocity of the notes that start together.
fn start_velocities(p: &Part, a: usize, b: usize) -> Vec<Vec<u8>> {
    (a..=b)
        .map(|i| {
            let mut at: BTreeMap<i64, u8> = BTreeMap::new();
            for (pos, vel, _) in &p.bars[i - 1].starts {
                let e = at.entry(*pos).or_insert(0);
                *e = (*e).max(*vel);
            }
            at.into_values().collect()
        })
        .collect()
}

/// The tracks that play a recorded instrument at one velocity, or at one velocity a bar: the
/// track, its bars, how many note starts, and the one velocity (None: one a bar).
fn flat(song: &Song, parts: &[Part], sounds: &dyn Fn(&str) -> Option<Sound>) -> Vec<(String, i64, i64, usize, Option<u8>)> {
    let mut out = vec![];
    for p in parts.iter().filter(|p| !p.accented) {
        let Some(s) = sounds(&p.name).filter(|s| s.velocity) else { continue };
        let mut best: Option<(usize, usize, usize, Option<u8>)> = None;
        for (a, b) in runs(&p.bars) {
            if b - a + 1 < STRETCH_BARS || (s.sustains && shaped(song, &p.name, a as i64, b as i64)) {
                continue;
            }
            let per_bar = start_velocities(p, a, b);
            let all: Vec<u8> = per_bar.iter().flatten().copied().collect();
            // long notes, one or so a bar, are shaped by a lane; `restarts every bar` reads those
            if all.len() < FLAT_STARTS || all.len() < 2 * (b - a + 1) {
                continue;
            }
            let (lo, hi) = (*all.iter().min().unwrap(), *all.iter().max().unwrap());
            let one = hi - lo <= FLAT_SPREAD;
            let busy = per_bar.iter().filter(|v| v.len() >= 3).count();
            let by_bar = busy >= FLAT_BARS && per_bar.iter().all(|v| v.is_empty() || v.iter().max().unwrap() - v.iter().min().unwrap() <= 1);
            if (one || by_bar) && best.is_none_or(|x| all.len() > x.2) {
                best = Some((a, b, all.len(), one.then_some(hi)));
            }
        }
        if let Some((a, b, n, v)) = best {
            out.push((p.name.clone(), a as i64, b as i64, n, v));
        }
    }
    out.sort_by_key(|x| std::cmp::Reverse(x.3));
    out
}

/// For the whole song. Every pitched track that plays `FLAT_STARTS` note starts or more, two a bar or more over the
/// bars it plays, when all of them, and at least `FLAT_ALL_TRACKS`, play every note within
/// `FLAT_SPREAD` of one velocity with no accents: the track, its first and last bar, how many
/// note starts and the velocity. Whatever the sound: a synth answers velocity too
/// (`"Velocity to level"` is 0.7 as it loads), and a song where no part has a louder or a softer
/// note sounds programmed on any instrument. None when one track has velocities or accents.
fn all_flat(parts: &[Part]) -> Option<Vec<(String, i64, i64, usize, u8)>> {
    let mut out = vec![];
    for p in parts {
        let on: Vec<usize> = (1..=p.bars.len()).filter(|i| !p.bars[*i - 1].starts.is_empty()).collect();
        let (Some(a), Some(b)) = (on.first().copied(), on.last().copied()) else { continue };
        let all: Vec<u8> = start_velocities(p, a, b).into_iter().flatten().collect();
        // long notes, one or so a bar, are shaped by a lane; an arpeggiator makes many notes of
        // each one it is given
        if all.len() < FLAT_STARTS || (all.len() < 2 * on.len() && !p.arp) {
            continue;
        }
        let (lo, hi) = (*all.iter().min().unwrap(), *all.iter().max().unwrap());
        if p.accented || hi - lo > FLAT_SPREAD {
            return None;
        }
        out.push((p.name.clone(), a as i64, b as i64, all.len(), hi));
    }
    out.sort_by_key(|x| std::cmp::Reverse(x.3));
    (out.len() >= FLAT_ALL_TRACKS).then_some(out)
}

/// The tracks that play runs of notes shorter than their sound takes to speak: the track, its
/// bars, how many such notes, their usual length in ms, and the sound.
fn slow(parts: &[Part], tm: &Timing, sounds: &dyn Fn(&str) -> Option<Sound>) -> Vec<(String, i64, i64, usize, f64, Sound)> {
    let mut out = vec![];
    for p in parts.iter().filter(|p| !p.arp) {
        let Some(s) = sounds(&p.name).filter(|s| s.attack_ms >= ATTACK_MIN_MS) else { continue };
        // notes that start together are one start; it sounds until it ends or the next one starts
        let mut starts: Vec<(f64, f64)> = vec![];
        for h in &p.hits {
            match starts.last_mut() {
                Some(l) if (h.start - l.0).abs() < EPS => l.1 = l.1.max(h.end),
                _ => starts.push((h.start, h.end)),
            }
        }
        let ms: Vec<f64> = (0..starts.len())
            .map(|i| {
                let end = match starts.get(i + 1) {
                    Some(n) => starts[i].1.min(n.0),
                    None => starts[i].1,
                };
                (tm.beat_time(end) - tm.beat_time(starts[i].0)) * 1000.0
            })
            .collect();
        let limit = s.attack_ms as f64 * ATTACK_TIMES;
        let (mut short, mut first, mut last): (Vec<f64>, f64, f64) = (vec![], f64::MAX, 0.0);
        let mut i = 0;
        while i < ms.len() {
            let from = i;
            while i < ms.len() && ms[i] < limit {
                i += 1;
            }
            if i - from >= ATTACK_RUN {
                short.extend(&ms[from..i]);
                first = first.min(starts[from].0);
                last = last.max(starts[i - 1].0);
            }
            i += (i == from) as usize;
        }
        if !short.is_empty() {
            short.sort_by(f64::total_cmp);
            let bar = |beat: f64| tm.bar_at_beat(beat + 1e-9).floor() as i64;
            out.push((p.name.clone(), bar(first), bar(last), short.len(), short[short.len() / 2], s));
        }
    }
    out.sort_by_key(|x| std::cmp::Reverse(x.3));
    out
}

/// The bars in which `BLOCK_TRACKS` or more pitched tracks start their notes at the same places:
/// the longest stretch of them, how many there are, the most tracks in one bar, and the tracks
/// by how often they are among them.
fn blocks(parts: &[Part], total: usize) -> Option<(i64, i64, usize, usize, Vec<String>)> {
    let mut block = vec![false; total];
    let mut most = 0usize;
    let mut sounding = 0usize;
    let mut often: HashMap<usize, usize> = HashMap::new();
    for bar in 0..total {
        let mut same: HashMap<Vec<i64>, Vec<usize>> = HashMap::new();
        for (i, p) in parts.iter().enumerate().filter(|(_, p)| !p.arp) {
            let mut at: Vec<i64> = p.bars[bar].starts.iter().map(|s| (s.0 as f64 / 4.0).round() as i64).collect();
            if at.is_empty() {
                continue;
            }
            at.sort();
            at.dedup();
            same.entry(at).or_default().push(i);
        }
        sounding += !same.is_empty() as usize;
        if let Some(group) = same.values().max_by_key(|g| g.len()).filter(|g| g.len() >= BLOCK_TRACKS) {
            block[bar] = true;
            most = most.max(group.len());
            for i in group {
                *often.entry(*i).or_insert(0) += 1;
            }
        }
    }
    let count = block.iter().filter(|b| **b).count();
    let (mut best, mut at) = ((0usize, 0usize), 0usize);
    while at < total {
        if block[at] {
            let from = at;
            while at < total && block[at] {
                at += 1;
            }
            if at - from > best.1 - best.0 {
                best = (from, at);
            }
        } else {
            at += 1;
        }
    }
    let long = best.1 - best.0;
    if long < BLOCK_BARS && !(count >= BLOCK_BARS && count * 2 >= sounding) {
        return None;
    }
    let mut names: Vec<(usize, usize)> = often.into_iter().collect();
    names.sort_by_key(|(i, n)| (std::cmp::Reverse(*n), *i));
    Some(((best.0 + 1) as i64, best.1 as i64, count, most, names.into_iter().map(|(i, _)| parts[i].name.clone()).collect()))
}

/// The pitched tracks that are not the bass, when none of them has a reverb or a delay: on its
/// own chain, on its group, or through a send to a return that has one. None when a track
/// plays a plugin instrument, whose own effects the song can't see.
fn dry_tracks(song: &Song, parts: &[Part]) -> Option<Vec<String>> {
    let space_fx = |t: &crate::song::Track| t.fx.iter().any(|f| crate::quality::is_space(f));
    let by_name = |n: &str| song.tracks.iter().find(|t| t.name == n);
    let mut dry = vec![];
    for p in parts {
        let t = by_name(&p.name)?;
        let l = t.name.to_lowercase();
        if t.job == "bass" || ["bass", "sub", "808"].iter().any(|w| l.contains(w)) {
            continue;
        }
        if song.instrument(&t.name).is_some_and(|i| !i.id.starts_with("builtin:")) {
            return None;
        }
        let sent = t.sends.keys().any(|r| by_name(r).is_some_and(space_fx));
        let grouped = !t.group.is_empty() && by_name(&t.group).is_some_and(|g| space_fx(g) || g.sends.keys().any(|r| by_name(r).is_some_and(space_fx)));
        if space_fx(t) || sent || grouped {
            return None;
        }
        dry.push(t.name.clone());
    }
    let bars = (0..song.info.bars.max(0) as usize).filter(|b| parts.iter().any(|p| p.bars[*b].sounds())).count();
    (dry.len() >= SPACE_TRACKS && bars >= SPACE_BARS).then_some(dry)
}

/// The lines about the written notes, for the whole song or for the bars `range` (a line is
/// kept when its bars reach into the range). The sound of each track comes from `sound_of`.
pub fn findings(song: &Song, range: Option<(i64, i64)>) -> Vec<Finding> {
    findings_with(song, range, &|t| sound_of(song, t))
}

/// `findings` with the tracks' sounds given, for tests and for a caller that knows more.
pub fn findings_with(song: &Song, range: Option<(i64, i64)>, sounds: &dyn Fn(&str) -> Option<Sound>) -> Vec<Finding> {
    let Some((parts, tm)) = read(song) else { return vec![] };
    let inside = |a: i64, b: i64| range.is_none_or(|(x, y)| a <= y && b >= x);
    let mut out = vec![];

    let found: Vec<_> = restarts(song, &parts, sounds).into_iter().filter(|x| inside(x.1, x.2)).collect();
    if let Some((t, a, b, clip_bar)) = found.first().cloned() {
        let named: Vec<(String, i64, i64)> = found.iter().map(|x| (x.0.clone(), x.1, x.2)).collect();
        let mid = a + (b.min(a + 7) - a) / 2;
        out.push(Finding::new(
            "restarts every bar",
            Tier::Once,
            8.5,
            format!(
                "{} play{} one long note a bar that stops and starts again on each bar line, with nothing held over a bar line and no lane shaping the level; a sound that holds is played in phrases, not typed in bar by bar. Write phrases of 2, 4 or 8 bars: hold a note into the next bar where the chord keeps it (start that bar with . instead of the note again), let the notes of a phrase touch (roll {t} {clip_bar} legato all), leave the gap only where the phrase ends, and swell each phrase to its peak (automate {t} volume {a}:-8 {mid}:0 {}.9:-5)",
                listed(&named),
                if named.len() == 1 { "s" } else { "" },
                b.min(a + 7),
            ),
        ));
    }

    let found: Vec<_> = flat(song, &parts, sounds).into_iter().filter(|x| inside(x.1, x.2)).collect();
    if let Some((t, a, _, n, v)) = found.first().cloned() {
        let named: Vec<(String, i64, i64)> = found.iter().map(|x| (x.0.clone(), x.1, x.2)).collect();
        let how = match v {
            Some(v) => format!("every note at velocity {v} ({n} notes on {t})"),
            None => format!("one velocity for all the notes of a bar ({n} notes on {t})"),
        };
        let clip_bar = parts.iter().find(|p| p.name == t).map(|p| p.bars[a as usize - 1].clip_bar.max(1)).unwrap_or(a);
        out.push(Finding::new(
            "flat velocity",
            Tier::Once,
            7.0,
            format!(
                "{} play{} {how}; a player gets louder towards the highest note of a phrase and softer after it, and leans on the strong beats. Write the velocities along each phrase (5v72 6v84 1'v104 7v88 5v70), or set the beats with accent=\"1 .7 .85 .7\" on the clip and then vary them: roll {t} {clip_bar} humanize all vel=8 time=0.02",
                listed(&named),
                if named.len() == 1 { "s" } else { "" },
            ),
        ));
    } else if let Some(all) = all_flat(&parts).filter(|_| range.is_none()) {
        let named: Vec<(String, i64, i64)> = all.iter().map(|x| (x.0.clone(), x.1, x.2)).collect();
        let notes: usize = all.iter().map(|x| x.3).sum();
        let (t, v) = (&all[0].0, all[0].4);
        let synth = all.iter().map(|x| &x.0).find(|n| song.instrument(n).is_some_and(|p| p.id == "builtin:synth"));
        let answer = match synth {
            Some(s) => format!(". A synth answers velocity with its level; make the tone answer too: fx {s} set instrument \"Velocity to cutoff\"=12"),
            None => String::new(),
        };
        out.push(Finding::new(
            "flat velocity",
            Tier::Once,
            7.0,
            format!(
                "every pitched track plays all its notes at one velocity ({}; {notes} notes, {t} all at {v}), so no note in the song is played harder or softer than another and every part sounds programmed. Write the velocities along each phrase, the strong beats and the top note louder (5v72 6v84 1'v104 7v88 5v70), or set the beats with accent=\"1 .7 .85 .7\" on a clip or a track{answer}",
                listed(&named),
            ),
        ));
    }

    let found: Vec<_> = slow(&parts, &tm, sounds).into_iter().filter(|x| inside(x.1, x.2)).collect();
    if let Some((t, _, _, n, ms, s)) = found.first().cloned() {
        let named: Vec<(String, i64, i64)> = found.iter().map(|x| (x.0.clone(), x.1, x.2)).collect();
        out.push(Finding::new(
            "slow attack",
            Tier::Once,
            8.0,
            format!(
                "{} play{} notes shorter than the sound takes to speak: {t} has {n} notes of about {:.0} ms, and {} takes {} ms to reach its level, so each note ends before it is heard and the figure blurs. Give the fast figure to a sound with a short attack (instruments <family> short fast attack lists them with their attack; plucked and struck sounds speak at once), or keep this sound and write notes of {:.0} ms or longer",
                listed(&named),
                if named.len() == 1 { "s" } else { "" },
                ms,
                s.name,
                s.attack_ms,
                (s.attack_ms as f64 * 2.0 / 10.0).ceil() * 10.0,
            ),
        ));
    }

    if let Some((a, b, count, most, names)) = blocks(&parts, song.info.bars.max(0) as usize).filter(|x| inside(x.0, x.1)) {
        let shown: Vec<&str> = names.iter().take(NAMED + 1).map(String::as_str).collect();
        let more = names.len().saturating_sub(shown.len());
        out.push(Finding::new(
            "same rhythm",
            Tier::Once,
            9.0,
            format!(
                "up to {most} pitched tracks start their notes at the same places in {count} bars, the longest stretch {} ({}{}), so the song is one block of chords and no line stands out. Give each moment one lead, at most one line that answers it, one held harmony part, one bass and one rhythm part. Keep a doubling only where it adds weight at the unison or the octave; let the harmony hold through the bar while the lead moves; move the answering line into the lead's rests; and take the other tracks out of these bars (clip remove <track> <bars>) so the full band is left for the biggest section",
                bars_text(a, b),
                shown.join(", "),
                if more > 0 { format!(" and {more} more") } else { String::new() },
            ),
        ));
    }

    if range.is_none() {
        if let Some(dry) = dry_tracks(song, &parts) {
            let ret = song.tracks.iter().find(|t| t.kind == "return").map(|t| t.name.clone());
            let make = match &ret {
                Some(r) => format!("fx {r} add reverb size=70% wet=100%"),
                None => "return hall reverb size=70% wet=100% predelay=25ms".to_string(),
            };
            let r = ret.unwrap_or_else(|| "hall".into());
            out.push(Finding::new(
                "no space",
                Tier::Once,
                5.0,
                format!(
                    "none of the {} pitched tracks beside the bass has a reverb or a delay, on its own chain or through a send, so every part sounds pressed against the speaker with no room around it. Make one room and place each part in it by how far back it sits: {make}, then send {} {r} -16 for a part in front and send {} {r} -9 for one behind; bass and kick stay dry (topic mixing, \"Space\")",
                    dry.len(),
                    dry[0],
                    dry[dry.len() - 1],
                ),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A song of `bars` bars at 120 BPM in C major: each track with its extra lines and its
    /// clips as `(first bar, last bar, note text, extra clip lines)`.
    fn build(bars: i64, bpm: f64, extra: &str, tracks: &[(&str, &str, Vec<(i64, i64, String, &str)>)]) -> Song {
        let mut t = format!("[song]\nname = \"s\"\nbpm = {bpm:.1}\nkey = \"C major\"\nbars = {bars}\n\n[samples.tone]\nfrom = \"tone.wav\"\n\n");
        for (name, lines, _) in tracks {
            t.push_str(&format!("[[tracks]]\nname = \"{name}\"\n{lines}\n\n"));
        }
        for (name, track_lines, clips) in tracks {
            let sample = if track_lines.contains("instrument") { "" } else { "tone" };
            for (a, b, notes, lines) in clips {
                let notes = crate::repeat::expand(notes).unwrap_or_else(|e| panic!("{e}: {notes}"));
                t.push_str(&format!("[[clips]]\ntrack = \"{name}\"\nbars = [{a}, {b}]\nsample = \"{sample}\"\nnotes = \"{notes}\"\noctave = 4\n{lines}\n\n"));
            }
        }
        t.push_str(extra);
        Song::loads(&t, None).unwrap_or_else(|e| panic!("{e:?}\n{t}"))
    }

    fn one(a: i64, b: i64, notes: &str) -> Vec<(i64, i64, String, &'static str)> {
        vec![(a, b, notes.to_string(), "")]
    }

    /// `bar` written `n` times, as `n` bars.
    fn rep(bar: &str, n: usize) -> String {
        vec![bar; n].join(" | ")
    }

    fn held(name: &str) -> Sound {
        Sound { name: name.into(), attack_ms: 60, sustains: true, velocity: true }
    }

    fn struck(name: &str) -> Sound {
        Sound { name: name.into(), attack_ms: 3, sustains: false, velocity: true }
    }

    fn kinds(f: &[Finding]) -> Vec<&'static str> {
        f.iter().map(|x| x.kind).collect()
    }

    /// The session's pattern: a note for 15 steps of 16, a rest, the next bar the same.
    const BAR_BY_BAR: &str = "(1v100 .*14 - | 4v103 .*14 - | 5v106 .*14 - | 3v109 .*14 -)*4";
    /// The same harmony as a phrase: held over bar lines, with a breath at the end.
    const PHRASED: &str = "(1v80 . . . . . . . 2v88 . . . 3v96 . . . | . . . . . . . . 4v104 . . . . . . . | 5v112 . . . . . . . . . . . 4v100 . . . | 3v90 . . . . . . . . . . . - - - -)*4";

    fn line<'a>(f: &'a [Finding], kind: &str) -> &'a str {
        &f.iter().find(|x| x.kind == kind).unwrap_or_else(|| panic!("no {kind} in {f:#?}")).line
    }

    #[test]
    fn one_long_note_a_bar_on_a_sound_that_holds_gets_a_line() {
        let text = roll::parse(&crate::repeat::expand(BAR_BY_BAR).unwrap()).unwrap();
        assert_eq!(text.bars, 16);
        let s = build(16, 142.0, "", &[("violins", "", one(1, 16, BAR_BY_BAR)), ("cellos", "", one(1, 16, BAR_BY_BAR))]);
        let f = findings_with(&s, None, &|t| Some(held(t)));
        let l = line(&f, "restarts every bar");
        assert!(l.starts_with("restarts every bar: violins (bars 1-16) and cellos (bars 1-16) play one long note a bar"), "{l}");
        assert!(l.contains("roll violins 1 legato all") && l.contains("automate violins volume 1:-8 4:0 8.9:-5"), "{l}");
        assert!(f.iter().all(|x| x.tier == Tier::Once));
        // only the bars asked about
        assert!(kinds(&findings_with(&s, Some((17, 24)), &|t| Some(held(t)))).is_empty());
        assert_eq!(kinds(&findings_with(&s, Some((9, 12)), &|t| Some(held(t)))), ["restarts every bar"]);
    }

    #[test]
    fn a_phrase_held_over_bar_lines_passes() {
        let s = build(16, 120.0, "", &[("violins", "", one(1, 16, PHRASED))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(held(t)))), Vec::<&str>::new());
    }

    #[test]
    fn whole_notes_that_touch_and_change_pitch_pass_and_the_same_chord_struck_again_does_not() {
        // a chorale in whole notes: each bar a new chord, no gap
        let chorale = "(1 . . . | 7, . . . | 1 . . . | 2 . . .)*4 ; (3 . . . | 2 . . . | 3 . . . | 4 . . .)*4 ; (5 . . . | 5 . . . | 6 . . . | 6 . . .)*4";
        let s = build(16, 120.0, "", &[("strings", "", one(1, 16, chorale))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(held(t)))), Vec::<&str>::new());
        // the same chord struck again on every bar line
        let again = format!("{} ; {} ; {}", rep("1 . . .", 16), rep("3 . . .", 16), rep("5 . . .", 16));
        let s = build(16, 120.0, "", &[("strings", "", one(1, 16, &again))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(held(t)))), ["restarts every bar"]);
    }

    #[test]
    fn plucked_sounds_rhythm_figures_arps_drums_and_shaped_parts_are_left_alone() {
        // a piano or a harp plays one chord a bar and lets it ring
        let s = build(16, 120.0, "", &[("piano", "", one(1, 16, BAR_BY_BAR))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(struck(t)))), Vec::<&str>::new());
        // a sound nobody measured
        assert_eq!(kinds(&findings_with(&s, None, &|_| None)), Vec::<&str>::new());
        // a short stab on each bar line is a rhythm part
        let s = build(16, 120.0, "", &[("brass", "", one(1, 16, &rep("1 . . . - - - - - - - - - - - -", 16)))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(held(t)))), Vec::<&str>::new());
        // an arpeggiated track holds chords for the arpeggiator
        let synth = "[plugins.a]
name = \"Synth\"
id = \"builtin:synth\"
format = \"builtin\"
preset = \"Pad\"
";
        let s = build(16, 120.0, synth, &[("arp", "instrument = \"a\"
arp = { mode = \"up\", rate = \"1/16\" }", one(1, 16, BAR_BY_BAR))]);
        assert!(read(&s).unwrap().0[0].arp);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(held(t)))), Vec::<&str>::new());
        // a drum track
        let s = build(16, 120.0, "", &[("drums", "", one(1, 16, BAR_BY_BAR))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(held(t)))), Vec::<&str>::new());
        // a swell on every note: a volume lane over the bars
        let lane = "[[automation]]\ntrack = \"horns\"\nparam = \"volume_db\"\npoints = [[1.0, -10.0], [4.0, 0.0], [8.9, -6.0], [16.9, 0.0]]\n";
        let s = build(16, 120.0, lane, &[("horns", "", one(1, 16, BAR_BY_BAR))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(held(t)))), Vec::<&str>::new());
        // fewer than 8 bars of it
        let s = build(16, 120.0, "", &[("violins", "", one(1, 4, "1 .*14 - | 4 .*14 - | 5 .*14 - | 3 .*14 -"))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(held(t)))), Vec::<&str>::new());
    }

    const TUNE: &str = "1 2 3 5 . 3 2 1 | 2 3 4 6 . 4 3 2 | 3 4 5 1' . 5 4 3 | 2 . 3 . 1 . . -";

    #[test]
    fn a_recorded_instrument_at_one_velocity_or_one_a_bar_gets_a_line() {
        let marked: Vec<String> = TUNE.split(' ').map(|t| if [".", "-", "|"].contains(&t) { t.to_string() } else { format!("{t}v100") }).collect();
        let all_100 = format!("({})*4", marked.join(" "));
        let s = build(16, 120.0, "", &[("flute", "", one(1, 16, &all_100))]);
        let f = findings_with(&s, None, &|t| Some(struck(t)));
        let l = line(&f, "flat velocity");
        assert!(l.starts_with("flat velocity: flute (bars 1-16) plays every note at velocity 100 ("), "{l}");
        assert!(l.contains("roll flute 1 humanize all vel=8 time=0.02"), "{l}");
        // one velocity a bar, rising by 3 each bar
        let bar = |v: u32| format!("1v{v} 2v{v} 3v{v} 5v{v} . 3v{v} 2v{v} 1v{v}");
        let by_bar: Vec<String> = (0..16).map(|i| bar(70 + 3 * i)).collect();
        let s = build(16, 120.0, "", &[("flute", "", one(1, 16, &by_bar.join(" | ")))]);
        let f = findings_with(&s, None, &|t| Some(struck(t)));
        assert!(line(&f, "flat velocity").contains("one velocity for all the notes of a bar"), "{f:#?}");
    }

    #[test]
    fn shaped_velocities_accents_organs_and_synths_are_not_flat() {
        let shaped = "(1v70 2v78 3v86 5v104 . 3v90 2v80 1v72 | 2v72 3v80 4v90 6v108 . 4v92 3v82 2v74 | 3v76 4v84 5v94 1'v112 . 5v96 4v86 3v78 | 2v80 . 3v72 . 1v66 . . -)*4";
        let s = build(16, 120.0, "", &[("flute", "", one(1, 16, shaped))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(struck(t)))), Vec::<&str>::new());
        // no velocities typed, and an accent list on the clip
        let plain = format!("({TUNE})*4");
        let s = build(16, 120.0, "", &[("flute", "", vec![(1, 16, plain.clone(), "accent = [1.0, 0.7, 0.85, 0.7]")])]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(struck(t)))), Vec::<&str>::new());
        // the same on the track
        let s = build(16, 120.0, "", &[("flute", "accent = [1.0, 0.7]", one(1, 16, &plain))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(struck(t)))), Vec::<&str>::new());
        // an organ or a synth has one level for every key
        let organ = Sound { name: "Church organ".into(), attack_ms: 5, sustains: false, velocity: false };
        let s = build(16, 120.0, "", &[("organ", "", one(1, 16, &plain))]);
        assert_eq!(kinds(&findings_with(&s, None, &|_| Some(organ.clone()))), Vec::<&str>::new());
        // a held sound with its level drawn in a lane
        let lane = "[[automation]]\ntrack = \"oboe\"\nparam = \"volume_db\"\npoints = [[1.0, -10.0], [8.0, 0.0], [16.9, -6.0]]\n";
        let s = build(16, 120.0, lane, &[("oboe", "", one(1, 16, &plain))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(Sound { attack_ms: 5, ..held(t) }))), Vec::<&str>::new());
        // without the lane it is flat
        let s = build(16, 120.0, "", &[("oboe", "", one(1, 16, &plain))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(Sound { attack_ms: 5, ..held(t) }))), ["flat velocity"]);
    }

    const SYNTH: &str = "[plugins.a]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Pad\"\n";

    #[test]
    fn a_song_whose_pitched_tracks_all_play_at_one_velocity_gets_a_line_whatever_they_load() {
        let plain = format!("({TUNE})*4");
        let bass = rep("1v90 . 1v90 . 5,v90 . 1v90 .", 16);
        // sounds nobody measured: a synth and a plugin
        let s = build(16, 120.0, SYNTH, &[("lead", "instrument = \"a\"", one(1, 16, &plain)), ("bass", "", one(1, 16, &bass))]);
        let f = findings_with(&s, None, &|_| None);
        assert_eq!(kinds(&f), ["flat velocity"]);
        let l = line(&f, "flat velocity");
        assert!(l.starts_with("flat velocity: every pitched track plays all its notes at one velocity (lead (bars 1-16) and bass (bars 1-16); 160 notes, lead all at 127)"), "{l}");
        assert!(l.contains("accent=\"1 .7 .85 .7\"") && l.ends_with("fx lead set instrument \"Velocity to cutoff\"=12"), "{l}");
        assert_eq!(f[0].tier, Tier::Once);
        // a part of the song is rendered: the whole song is not judged
        assert!(findings_with(&s, Some((5, 8)), &|_| None).is_empty());
        // no synth among them: no line about the synth's controls
        let s = build(16, 120.0, "", &[("lead", "", one(1, 16, &plain)), ("bass", "", one(1, 16, &bass))]);
        assert!(line(&findings_with(&s, None, &|_| None), "flat velocity").ends_with("on a clip or a track"));
        // an arpeggiator makes the notes of a held chord, all at the chord's velocity
        let chords = format!("{} ; {} ; {}", rep("1 . . .", 16), rep("3 . . .", 16), rep("5 . . .", 16));
        let s = build(16, 120.0, SYNTH, &[("arp", "instrument = \"a\"\narp = { mode = \"up\", rate = \"1/16\" }", one(1, 16, &chords)), ("bass", "", one(1, 16, &bass))]);
        assert_eq!(kinds(&findings_with(&s, None, &|_| None)), ["flat velocity"]);
    }

    #[test]
    fn one_track_with_velocities_or_accents_and_a_song_of_one_busy_track_are_not_flat_all_over() {
        let plain = format!("({TUNE})*4");
        let bass = rep("1v90 . 1v90 . 5,v90 . 1v90 .", 16);
        // the bass leans on the first beat
        let leaning = rep("1v104 . 1v84 . 5,v92 . 1v80 .", 16);
        let s = build(16, 120.0, SYNTH, &[("lead", "instrument = \"a\"", one(1, 16, &plain)), ("bass", "", one(1, 16, &leaning))]);
        assert!(findings_with(&s, None, &|_| None).is_empty());
        // an accent list on one track
        let s = build(16, 120.0, SYNTH, &[("lead", "instrument = \"a\"\naccent = [1.0, 0.7, 0.85, 0.7]", one(1, 16, &plain)), ("bass", "", one(1, 16, &bass))]);
        assert!(findings_with(&s, None, &|_| None).is_empty());
        // one busy track over a pad of one chord a bar: too little to call the song flat
        let pad = format!("{} ; {}", rep("1 . . .", 16), rep("5 . . .", 16));
        let s = build(16, 120.0, SYNTH, &[("pad", "instrument = \"a\"", one(1, 16, &pad)), ("bass", "", one(1, 16, &bass))]);
        assert!(findings_with(&s, None, &|_| None).is_empty());
        // drums are not read
        let s = build(16, 120.0, "", &[("drums", "", one(1, 16, &bass)), ("bass", "", one(1, 16, &bass))]);
        assert!(findings_with(&s, None, &|_| None).is_empty());
    }

    /// Sixteenths with velocities that move, so only the attack is at fault.
    const SIXTEENTH_BAR: &str = "1v100 1v60 1v80 1v60 3v100 3v60 3v80 3v60 5v104 5v60 5v84 5v60 3v100 3v60 3v80 3v60";

    #[test]
    fn fast_notes_on_a_slow_sound_get_a_line() {
        // a sixteenth at 142 BPM is 106 ms
        let s = build(8, 142.0, "", &[("spiccato", "", one(1, 8, &rep(SIXTEENTH_BAR, 8)))]);
        let slow_strings = Sound { name: "Tremolo strings".into(), attack_ms: 149, sustains: true, velocity: true };
        let f = findings_with(&s, None, &|_| Some(slow_strings.clone()));
        let l = line(&f, "slow attack");
        assert!(l.starts_with("slow attack: spiccato (bars 1-8) plays notes shorter than the sound takes to speak: spiccato has 128 notes of about 106 ms, and Tremolo strings takes 149 ms"), "{l}");
        assert!(l.contains("write notes of 300 ms or longer"), "{l}");
        // an attack of 105 ms is as long as the note
        let f = findings_with(&s, None, &|_| Some(Sound { attack_ms: 105, ..slow_strings.clone() }));
        assert_eq!(kinds(&f), ["slow attack"]);
    }

    #[test]
    fn fast_notes_on_a_fast_sound_and_slow_notes_on_a_slow_one_pass() {
        let s = build(8, 142.0, "", &[("pizz", "", one(1, 8, &rep(SIXTEENTH_BAR, 8)))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(Sound { attack_ms: 42, ..struck(t) }))), Vec::<&str>::new());
        // quarter notes (423 ms) on the slow sound
        let s = build(8, 142.0, "", &[("strings", "", one(1, 8, &rep("1v100 3v70 5v84 3v70", 8)))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(Sound { attack_ms: 149, ..held(t) }))), Vec::<&str>::new());
        // a grace of four fast notes is not a run
        let s = build(8, 142.0, "", &[("strings", "", one(1, 8, &rep("1v100 . . . . . . . . . . . 5v70 6v80 7v90 1'v100", 8)))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(Sound { attack_ms: 149, ..held(t) }))), Vec::<&str>::new());
        // legato fast notes still each sound for a sixteenth
        let s = build(8, 60.0, "", &[("strings", "", one(1, 8, &rep(SIXTEENTH_BAR, 8)))]);
        assert_eq!(kinds(&findings_with(&s, None, &|t| Some(Sound { attack_ms: 149, ..held(t) }))), Vec::<&str>::new());
    }

    #[test]
    fn many_tracks_on_one_rhythm_for_a_long_stretch_get_a_line() {
        let names = ["violins", "violas", "cellos", "horns", "trumpets", "trombones", "organ", "choir"];
        let tracks: Vec<(&str, &str, Vec<(i64, i64, String, &str)>)> = names.iter().map(|n| (*n, "", one(1, 16, BAR_BY_BAR))).collect();
        let s = build(16, 120.0, "", &tracks);
        let f = findings_with(&s, None, &|_| None);
        let l = line(&f, "same rhythm");
        assert!(l.starts_with("same rhythm: up to 8 pitched tracks start their notes at the same places in 16 bars, the longest stretch bars 1-16 (violins, violas, cellos, horns, trumpets, trombones and 2 more)"), "{l}");
    }

    #[test]
    fn roles_a_short_tutti_and_a_small_band_are_not_a_block() {
        // lead, answer, bed, bass, rhythm: five rhythms on eight tracks
        let lead = format!("({TUNE})*4");
        let answer = "(- - - - - - - - 5 . 6 . 5 . 3 . | - - - - - - - - - - 4 . 3 . 2 .)*8";
        let bed = "(1 . . . . . . . | . . . . 7, . . .)*8";
        let bass = "(1 - - 1 - - 1 - | 5, - - 5, - - 5, -)*8";
        let pulse = rep("1 1 1 1 1 1 1 1", 16);
        let s = build(
            16,
            120.0,
            "",
            &[
                ("flute", "", one(1, 16, &lead)),
                ("oboe", "", one(1, 16, answer)),
                ("violins", "", one(1, 16, bed)),
                ("violas", "", one(1, 16, bed)),
                ("cellos", "", one(1, 16, bed)),
                ("basses", "", one(1, 16, bass)),
                ("harp", "", one(1, 16, &pulse)),
                ("horns", "", one(1, 16, bed)),
            ],
        );
        assert!(!kinds(&findings_with(&s, None, &|_| None)).contains(&"same rhythm"));
        // eight tracks together for 8 bars of 32: an earned tutti
        let names = ["violins", "violas", "cellos", "horns", "trumpets", "trombones", "organ", "choir"];
        let mut tracks: Vec<(&str, &str, Vec<(i64, i64, String, &str)>)> = names.iter().map(|n| (*n, "", one(25, 32, "(1 . . . 3 . . . | 5 . . . 3 . . .)*4"))).collect();
        tracks.push(("flute", "", one(1, 24, &format!("({TUNE})*6"))));
        let s = build(32, 120.0, "", &tracks);
        assert!(!kinds(&findings_with(&s, None, &|_| None)).contains(&"same rhythm"));
        // five tracks on one rhythm: a layered chord, under the limit
        let tracks: Vec<(&str, &str, Vec<(i64, i64, String, &str)>)> = names.iter().take(5).map(|n| (*n, "", one(1, 16, BAR_BY_BAR))).collect();
        let s = build(16, 120.0, "", &tracks);
        assert!(!kinds(&findings_with(&s, None, &|_| None)).contains(&"same rhythm"));
        // drums are not pitched tracks
        let tracks: Vec<(&str, &str, Vec<(i64, i64, String, &str)>)> = ["kick", "snare", "hat", "drums", "clap", "taiko", "timpani"].iter().map(|n| (*n, "", one(1, 16, BAR_BY_BAR))).collect();
        let s = build(16, 120.0, "", &tracks);
        assert!(!kinds(&findings_with(&s, None, &|_| None)).contains(&"same rhythm"));
    }

    #[test]
    fn a_song_with_no_reverb_or_delay_on_any_pitched_track_gets_a_line() {
        let lead = format!("({TUNE})*4");
        let parts = |extra: [&'static str; 4]| {
            vec![
                ("flute", extra[0], one(1, 16, &lead)),
                ("strings", extra[1], one(1, 16, PHRASED)),
                ("harp", extra[2], one(1, 16, &rep("1v96 3v70 5v80 3v70 1'v104 5v72 3v82 5v70", 16))),
                ("bass", extra[3], one(1, 16, &rep("1 - - 1 - - 5, -", 16))),
            ]
        };
        let s = build(16, 120.0, "", &parts(["", "", "", ""]));
        let f = findings_with(&s, None, &|_| None);
        let l = line(&f, "no space");
        assert!(l.starts_with("no space: none of the 3 pitched tracks beside the bass has a reverb or a delay"), "{l}");
        assert!(l.contains("return hall reverb size=70% wet=100% predelay=25ms, then send flute hall -16") && l.contains("send harp hall -9"), "{l}");
        // a part of the song is rendered: the whole song is not judged
        assert_eq!(kinds(&findings_with(&s, Some((1, 8)), &|_| None)), Vec::<&str>::new());
        // a reverb on one track's own chain
        let s = build(16, 120.0, "", &parts(["fx = [\"reverb size=40% wet=20%\"]", "", "", ""]));
        assert_eq!(kinds(&findings_with(&s, None, &|_| None)), Vec::<&str>::new());
        // a send to a return with a reverb
        let ret = "[[tracks]]\nname = \"hall\"\nkind = \"return\"\nfx = [\"reverb size=70% wet=100%\"]\n";
        let s = build(16, 120.0, ret, &parts(["", "sends = { hall = -9.0 }", "", ""]));
        assert_eq!(kinds(&findings_with(&s, None, &|_| None)), Vec::<&str>::new());
        // a delay on the bass alone is not space for the others
        let s = build(16, 120.0, "", &parts(["", "", "", "fx = [\"delay time=0.5 wet=20%\"]"]));
        assert_eq!(kinds(&findings_with(&s, None, &|_| None)), ["no space"]);
        // two pitched tracks are a sketch
        let s = build(16, 120.0, "", &[("flute", "", one(1, 16, &lead)), ("strings", "", one(1, 16, PHRASED))]);
        assert_eq!(kinds(&findings_with(&s, None, &|_| None)), Vec::<&str>::new());
    }
}
