//! The `repeats` command: which bars play what an earlier section already played. It compares what
//! each track plays bar by bar, from the song alone (no render), because an agent can't hear a
//! copied section. Repetition is normal in songs, so this only reports.
//!
//! A bar of a track is the list of what plays in it: notes (resolved pitch, place in the bar,
//! length in the bar), audio clips and step hits (sample and where in the sample). Velocity, gain,
//! pan and fades are left out: a copy that is only quieter still plays the same part. Pattern clips
//! are expanded first, so their hits are ordinary audio clips here.

use super::cmds::{clip_len, clip_start};
use super::*;
use crate::pattern;
use crate::roll::{self, Key, Note, TICKS_PER_BEAT};
use crate::song::Clip;
use crate::timing::Timing;
use std::collections::HashMap;

/// Bars in a block when the song has no section there.
const BLOCK_BARS: i64 = 8;
/// Most earlier places one block is reported against.
const MAX_SOURCES: usize = 4;
/// Loop lengths checked for "every track loops", in bars.
const LOOPS: [i64; 4] = [1, 2, 4, 8];
/// A bed: one sample in clips at least this many bars long on average, playing through at least
/// this share of the song. It is left out, because a bed playing again is not a copied section.
const BED_BARS: i64 = 4;
const BED_SHARE: (i64, i64) = (3, 4);
/// `done` mentions repeats when more than this share of the song's bars repeat.
const DONE_SHARE: (usize, usize) = (2, 5);

/// The key a bar plays in. Everything that needs a clip's key gets it here.
pub(super) fn key_at(song: &Song, c: &Clip) -> Option<Key> {
    let key = song.clip_key(c);
    if key.is_empty() {
        return None;
    }
    Key::parse(key).ok()
}

/// The pitch a note plays. Without a song key, a number that still compares the written pitches.
fn resolved_pitch(key: Option<&Key>, c: &Clip, n: &Note) -> i64 {
    match key {
        Some(k) => k.midi(&n.pitch, c.octave),
        None => 100_000 * (c.octave + n.pitch.octave) + 1000 * n.pitch.degree + n.pitch.alter,
    }
}

/// What every track plays in every bar of the song.
struct Bars {
    /// Names of the plain, unmuted tracks that have clips, without beds.
    tracks: Vec<String>,
    /// By track, then bar - 1: an id of what plays in the bar (equal ids play the same); 0 is nothing.
    what: Vec<Vec<u32>>,
    /// By track, then bar - 1: the clips that play in the bar.
    clips: Vec<Vec<Vec<u32>>>,
    /// By track, then bar - 1: the bar only holds notes that started in an earlier bar.
    held: Vec<Vec<bool>>,
}

impl Bars {
    fn read(song: &Song) -> CR<Bars> {
        let flat = pattern::flat(song).map_err(CmdError::Bad)?;
        let tm = flat.timing();
        let total = song.info.bars.max(0) as usize;
        let mut tracks: Vec<String> = vec![];
        let mut index: HashMap<&str, usize> = HashMap::new();
        for t in flat.tracks.iter().filter(|t| t.kind == "track" && !t.mute) {
            let on: Vec<&Clip> = flat.clips.iter().filter(|c| c.track == t.name && !c.mute).collect();
            if !on.is_empty() && !is_bed(&on, song.info.bars) {
                index.insert(t.name.as_str(), tracks.len());
                tracks.push(t.name.clone());
            }
        }
        let mut items: Vec<Vec<Vec<String>>> = vec![vec![vec![]; total]; tracks.len()];
        let mut clips: Vec<Vec<Vec<u32>>> = vec![vec![vec![]; total]; tracks.len()];
        for (i, c) in flat.clips.iter().enumerate().filter(|(_, c)| !c.mute) {
            let Some(&t) = index.get(c.track.as_str()) else { continue };
            let mut put = |bar: i64, item: String| {
                if (1..=total as i64).contains(&bar) {
                    items[t][bar as usize - 1].push(item);
                    let on = &mut clips[t][bar as usize - 1];
                    if on.last() != Some(&(i as u32)) {
                        on.push(i as u32);
                    }
                }
            };
            if c.is_note() {
                note_items(&flat, &tm, c, &mut put);
            } else {
                audio_items(&tm, c, &mut put);
            }
        }
        let held = items.iter().map(|rows| rows.iter().map(|row| !row.is_empty() && row.iter().all(|i| i.starts_with("h:"))).collect()).collect();
        let mut ids: HashMap<String, u32> = HashMap::new();
        let what = items
            .into_iter()
            .map(|rows| {
                rows.into_iter()
                    .map(|mut row| {
                        if row.is_empty() {
                            return 0;
                        }
                        row.sort();
                        let next = ids.len() as u32 + 1;
                        *ids.entry(row.join(";")).or_insert(next)
                    })
                    .collect()
            })
            .collect();
        Ok(Bars { tracks, what, clips, held })
    }

    fn at(&self, t: usize, bar: i64) -> u32 {
        self.what[t][bar as usize - 1]
    }

    /// Bar `a` and bar `b` of the track are the same music in two separate clips.
    fn repeats(&self, t: usize, a: i64, b: i64) -> bool {
        let w = self.at(t, a);
        w != 0 && w == self.at(t, b) && !self.clips[t][a as usize - 1].iter().any(|c| self.clips[t][b as usize - 1].contains(c))
    }

    fn sounds(&self, t: usize, a: i64, b: i64) -> usize {
        (a..=b).filter(|&x| self.at(t, x) != 0).count()
    }
}

/// Where a clip starts and how long it is, in beats from the song start, for `performance`.
pub(crate) fn clip_span(tm: &Timing, c: &Clip) -> (f64, f64) {
    (clip_start(tm, c), clip_len(tm, c))
}

/// What every track plays in every bar, for `quality`: the tracks; by track then bar - 1 an id
/// of what plays (equal ids play the same; 0 is nothing); and whether the bar only holds notes
/// that started earlier.
pub(crate) fn bar_ids(song: &Song) -> Option<(Vec<String>, Vec<Vec<u32>>, Vec<Vec<bool>>)> {
    let b = Bars::read(song).ok()?;
    Some((b.tracks, b.what, b.held))
}

/// The song's sections in order, the bars outside them cut in 8-bar blocks: name, first and
/// last bar.
pub(crate) fn parts(song: &Song) -> Vec<(Option<String>, i64, i64)> {
    blocks(song).into_iter().map(|b| (b.name, b.a, b.b)).collect()
}

/// The track plays one sample through most of the song in long clips.
fn is_bed(on: &[&Clip], song_bars: i64) -> bool {
    if on.iter().any(|c| c.is_note()) || on.iter().any(|c| c.sample != on[0].sample) {
        return false;
    }
    let total: i64 = on.iter().map(|c| c.bars[1] - c.bars[0] + 1).sum();
    let mut bars: BTreeSet<i64> = BTreeSet::new();
    for c in on {
        bars.extend(c.bars[0]..=c.bars[1]);
    }
    total >= BED_BARS * on.len() as i64 && bars.len() as i64 * BED_SHARE.1 >= song_bars * BED_SHARE.0
}

fn note_items(song: &Song, tm: &Timing, c: &Clip, put: &mut dyn FnMut(i64, String)) {
    let Ok(text) = roll::Text::read(c.notes.as_deref().unwrap_or("")) else { return };
    let key = key_at(song, c);
    let start = clip_start(tm, c);
    let ticks = (clip_len(tm, c) * TICKS_PER_BEAT as f64).round() as i64;
    let tick = |beats: f64| (beats * TICKS_PER_BEAT as f64).round() as i64;
    for n in text.played(&song.clip_meter(c), 0, ticks).iter().filter(|n| !n.mute) {
        let pitch = resolved_pitch(key.as_ref(), c, n);
        let (a, b) = (start + n.start as f64 / TICKS_PER_BEAT as f64, start + (n.start + n.len) as f64 / TICKS_PER_BEAT as f64);
        let mut bar = tm.bar_at_beat(a + 1e-9).floor() as i64;
        let first = bar;
        loop {
            let (b0, b1) = (tm.beat_at(bar as f64), tm.beat_at((bar + 1) as f64));
            let len = tick(b.min(b1) - a.max(b0));
            if bar == first {
                put(bar, format!("n{}:{pitch}:{len}:{}", tick(a - b0), c.sample));
            } else {
                put(bar, format!("h:{pitch}:{len}:{}", c.sample));
            }
            bar += 1;
            if b <= b1 + 1e-9 {
                break;
            }
        }
    }
}

fn audio_items(tm: &Timing, c: &Clip, put: &mut dyn FnMut(i64, String)) {
    let start = clip_start(tm, c);
    let end = start + clip_len(tm, c);
    let tick = |beats: f64| (beats * TICKS_PER_BEAT as f64).round() as i64;
    let how = format!("{}:{:.3}:{:.3}:{}:{:.3}:{:.3}:{:.3}:{:.0}", c.sample, c.start.v, c.stretch.v, c.reverse as u8, c.pitch.v, c.transpose.v, c.warp_bpm.v, c.filter_hz.v);
    let mut bar = tm.bar_at_beat(start + 1e-9).floor() as i64;
    loop {
        let (b0, b1) = (tm.beat_at(bar as f64), tm.beat_at((bar + 1) as f64));
        put(bar, format!("a{}:{}:{how}", tick((start - b0).max(0.0)), tick((b0 - start).max(0.0))));
        bar += 1;
        if end <= b1 + 1e-9 {
            break;
        }
    }
}

/// A part of the song the report has one line for.
#[derive(Clone, Debug, PartialEq)]
struct Block {
    name: Option<String>,
    a: i64,
    b: i64,
}

impl Block {
    fn label(&self) -> String {
        match &self.name {
            Some(n) => format!("{n} ({}-{})", self.a, self.b),
            None => format!("bars {}-{}", self.a, self.b),
        }
    }
    fn len(&self) -> i64 {
        self.b - self.a + 1
    }
}

/// The song's sections in order, the bars outside them cut in 8-bar blocks.
fn blocks(song: &Song) -> Vec<Block> {
    let total = song.info.bars;
    let mut secs: Vec<&crate::song::Section> = song.info.sections.iter().collect();
    secs.sort_by_key(|s| s.bars[0]);
    let mut out = vec![];
    let gap = |out: &mut Vec<Block>, mut a: i64, b: i64| {
        while a <= b {
            let e = (a + BLOCK_BARS - 1).min(b);
            out.push(Block { name: None, a, b: e });
            a = e + 1;
        }
    };
    let mut next = 1;
    for s in secs {
        let (a, b) = (s.bars[0].max(next), s.bars[1].min(total));
        if a > b {
            continue;
        }
        gap(&mut out, next, a - 1);
        out.push(Block { name: Some(s.name.clone()), a, b });
        next = b + 1;
    }
    gap(&mut out, next, total);
    out
}

/// The bars and tracks of a block that play what bars earlier played, at one distance.
struct Source {
    back: i64,
    tracks: Vec<usize>,
    bars: Vec<i64>,
}

/// The findings for one block.
struct Found {
    block: Block,
    /// Tracks that sound in the block.
    sounding: usize,
    sources: Vec<Source>,
    /// The block's bars that repeat on most of the tracks that sound in them.
    most: usize,
    /// The block's bars with any sound.
    loud_bars: usize,
    /// Every track loops every this many bars.
    loop_bars: Option<i64>,
}

fn best_source(bars: &Bars, bl: &Block, starts: &BTreeSet<i64>, used: &[Vec<bool>]) -> Option<Source> {
    let need = 2.min(bl.len()) as usize;
    let mut best: Option<(usize, bool, i64, Vec<usize>)> = None;
    for back in 1..bl.b {
        let mut score = 0;
        let mut tracks = vec![];
        for t in 0..bars.tracks.len() {
            let sound = bars.sounds(t, bl.a, bl.b);
            let hits = (bl.a..=bl.b)
                .filter(|&b| !used[t][(b - bl.a) as usize] && b - back >= 1 && b - back < bl.a && bars.repeats(t, b, b - back))
                .count();
            if hits >= need && hits * 2 >= sound {
                score += hits;
                tracks.push(t);
            }
        }
        if tracks.is_empty() {
            continue;
        }
        let aligned = starts.contains(&(bl.a - back));
        // most bars; then starting where a section starts; then the earliest place
        let rank = (score, aligned, back);
        if best.as_ref().map(|x| rank > (x.0, x.1, x.2)).unwrap_or(true) {
            best = Some((score, aligned, back, tracks));
        }
    }
    let (_, _, back, tracks) = best?;
    let matched = |t: usize, b: i64| !used[t][(b - bl.a) as usize] && b - back >= 1 && b - back < bl.a && bars.repeats(t, b, b - back);
    let list: Vec<i64> = (bl.a..=bl.b).filter(|&b| tracks.iter().filter(|&&t| matched(t, b)).count() * 2 >= tracks.len().max(1) && tracks.iter().any(|&t| matched(t, b))).collect();
    Some(Source { back, tracks, bars: list })
}

fn scan(bars: &Bars, bl: &Block, starts: &BTreeSet<i64>) -> Found {
    let n = bars.tracks.len();
    let mut used = vec![vec![false; bl.len() as usize]; n];
    let mut sources = vec![];
    while sources.len() < MAX_SOURCES {
        let Some(src) = best_source(bars, bl, starts, &used) else { break };
        for &t in &src.tracks {
            for b in bl.a..=bl.b {
                if b - src.back >= 1 && b - src.back < bl.a && bars.repeats(t, b, b - src.back) {
                    used[t][(b - bl.a) as usize] = true;
                }
            }
        }
        sources.push(src);
    }
    let (mut most, mut loud_bars) = (0, 0);
    for b in bl.a..=bl.b {
        let sounding = (0..n).filter(|&t| bars.at(t, b) != 0).count();
        if sounding > 0 {
            loud_bars += 1;
            let same = (0..n).filter(|&t| used[t][(b - bl.a) as usize]).count();
            if same * 2 > sounding {
                most += 1;
            }
        }
    }
    let sounding = (0..n).filter(|&t| bars.sounds(t, bl.a, bl.b) > 0).count();
    Found { block: bl.clone(), sounding, sources, most, loud_bars, loop_bars: loop_length(bars, bl) }
}

/// The shortest length, in bars, that every sounding track of the block loops at.
fn loop_length(bars: &Bars, bl: &Block) -> Option<i64> {
    let live: Vec<usize> = (0..bars.tracks.len()).filter(|&t| bars.sounds(t, bl.a, bl.b) > 0).collect();
    if live.is_empty() {
        return None;
    }
    LOOPS.into_iter().find(|&p| bl.len() >= 2 * p && live.iter().all(|&t| (bl.a + p..=bl.b).all(|b| bars.at(t, b) == bars.at(t, b - p))))
}

fn source_label(song: &Song, a: i64, b: i64) -> String {
    let mut secs: Vec<&crate::song::Section> = song.info.sections.iter().filter(|s| s.bars[0] <= b && a <= s.bars[1]).collect();
    secs.sort_by_key(|s| s.bars[0]);
    if secs.is_empty() {
        return if a == b { format!("bar {a}") } else { format!("bars {a}-{b}") };
    }
    format!("{} ({})", secs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(" + "), if a == b { a.to_string() } else { format!("{a}-{b}") })
}

fn source_text(song: &Song, bars: &Bars, f: &Found, s: &Source) -> String {
    let names: Vec<&str> = s.tracks.iter().map(|&t| bars.tracks[t].as_str()).collect();
    let (a, b) = (s.bars.first().copied().unwrap_or(f.block.a) - s.back, s.bars.last().copied().unwrap_or(f.block.a) - s.back);
    format!("{} of {} bars repeat {} on {} of {} tracks: {}", s.bars.len(), f.block.len(), source_label(song, a, b), s.tracks.len(), f.sounding, names.join(", "))
}

/// Every block of the song inside bars a..=b, scanned against all the bars before it.
fn scan_song(song: &Song, a: i64, b: i64) -> CR<(Bars, Vec<Found>)> {
    let bars = Bars::read(song)?;
    let all = blocks(song);
    let starts: BTreeSet<i64> = all.iter().map(|x| x.a).collect();
    let mut out = vec![];
    for bl in all {
        let (x, y) = (bl.a.max(a), bl.b.min(b));
        if x <= y {
            out.push(scan(&bars, &Block { name: bl.name.clone(), a: x, b: y }, &starts));
        }
    }
    Ok((bars, out))
}

pub(super) fn c_repeats(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if a.len() > 1 {
        return bad("repeats [<bars>|<section>|all]");
    }
    let song = s.need()?;
    let (first, last) = parse_range(a, song)?;
    let (bars, found) = scan_song(song, first, last)?;
    let mut out = vec![];
    for f in found.iter().filter(|f| f.sounding > 0) {
        match f.sources.split_first() {
            // the song's first block has nothing before it to repeat
            None if f.block.a == 1 => {}
            None => out.push(format!("{}: nothing repeats an earlier section", f.block.label())),
            Some((head, rest)) => {
                out.push(format!("{}: {}", f.block.label(), source_text(song, &bars, f, head)));
                out.extend(rest.iter().map(|x| format!("  also {}", source_text(song, &bars, f, x))));
            }
        }
        if let Some(p) = f.loop_bars {
            out.push(format!("{}: every track loops every {p} bar{}", f.block.label(), if p == 1 { "" } else { "s" }));
        }
    }
    let (most, loud): (usize, usize) = found.iter().fold((0, 0), |x, f| (x.0 + f.most, x.1 + f.loud_bars));
    if loud == 0 {
        return Ok(vec![format!("nothing plays in bars {first}-{last}")]);
    }
    if out.is_empty() {
        out.push("nothing repeats an earlier section".to_string());
    }
    out.push(format!("{most} of {loud} bars repeat an earlier section on most tracks"));
    Ok(out)
}

/// The line `done` adds when much of the song repeats. It never stops the turn.
pub(super) fn done_line(song: &Song) -> Option<String> {
    let (_, found) = scan_song(song, 1, song.info.bars).ok()?;
    let (most, loud): (usize, usize) = found.iter().fold((0, 0), |x, f| (x.0 + f.most, x.1 + f.loud_bars));
    (loud > 0 && most * DONE_SHARE.1 > loud * DONE_SHARE.0).then(|| format!("{most} of {loud} bars repeat an earlier section on most tracks; repeats lists them"))
}
