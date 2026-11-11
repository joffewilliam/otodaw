//! Note clips as a list of notes: the note text read into notes and written back, for the piano
//! roll and the `roll` command (docs/guide/notes.md, "Note text"; docs/guide/roll.md).
//!
//! The note text is the agent's format (`1 . . - | 1 . 5, .`) with a few additions that old
//! texts never use, so every old text reads as before:
//!
//! - a bar has 1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96 or 192 steps;
//! - a note token can end in `v<1-127>` (velocity), `p<-100..100>` (pan, -100 left to 100
//!   right), `c<-100..100>` (fine pitch in cents), `r<1-127>` (release velocity) and `m` (muted), in that order; start with `~`
//!   (slide into it from the note before it); and take `n` for a natural degree of the major
//!   scale (`n3` is the major third in any mode, as `b3` is the minor third);
//! - `;` separates voices: lines of notes that play at the same time, each with the same bars.
//!
//! Inside the model a note's place and length are ticks of 1/48 beat (192 per bar), the finest
//! grid the text can hold.

use crate::py;
use crate::theory::{self, scale_pcs};
use regex::Regex;
use std::sync::OnceLock;

pub const TICKS_PER_BEAT: i64 = 48;
pub const TICKS_PER_BAR: i64 = 192;
/// Steps a bar of note text can have. Each divides 192.
pub const NOTE_STEPS: [usize; 14] = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 192];
/// Semitones of the major scale, for degrees written with b, # or n.
pub const MAJOR_STEPS: [i64; 7] = [0, 2, 4, 5, 7, 9, 11];
pub const VEL_MAX: u8 = 127;
/// Pan runs -100 (left) to 100 (right), fine pitch -100 to 100 cents. 0 is written as no mark.
pub const PAN_MAX: i64 = 100;
pub const FINE_MAX: i64 = 100;
/// Release velocity runs 1 to 127; 0 is the default (no mark), which sends a note off with velocity 0.
pub const REL_MAX: u8 = 127;

/// A note's pitch as the text writes it: a scale degree with its marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pitch {
    pub degree: i64,
    pub alter: i64,
    pub octave: i64,
    /// Written with b, # or n: measured from the major scale, so it means the same in every mode.
    pub explicit: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    /// Ticks from the start of the note text.
    pub start: i64,
    pub len: i64,
    pub pitch: Pitch,
    /// 1-127. 127 is written as no mark.
    pub vel: u8,
    /// -100 (left) to 100 (right). 0 is written as no mark.
    pub pan: i8,
    /// Cents, -100 to 100. 0 is written as no mark.
    pub fine: i8,
    /// Release velocity, 1-127. 0 is the default and is written as no mark.
    pub rel: u8,
    pub mute: bool,
    pub slide: bool,
}

impl Note {
    /// A note with no marks (velocity 127, centred, in tune, not muted, no slide).
    pub fn plain(start: i64, len: i64, pitch: Pitch) -> Note {
        Note { start, len, pitch, vel: VEL_MAX, pan: 0, fine: 0, rel: 0, mute: false, slide: false }
    }
}

/// The marks of one note token besides its pitch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marks {
    pub vel: u8,
    pub pan: i8,
    pub fine: i8,
    pub rel: u8,
    pub mute: bool,
    pub slide: bool,
}

impl Marks {
    pub const PLAIN: Marks = Marks { vel: VEL_MAX, pan: 0, fine: 0, rel: 0, mute: false, slide: false };
}

/// A note clip's text as notes. `bars` is the length of the text; the clip repeats it.
#[derive(Clone, Debug, PartialEq)]
pub struct Roll {
    pub bars: i64,
    pub notes: Vec<Note>,
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).unwrap())
}

fn bad_token(tok: &str) -> String {
    format!("bad note token '{tok}': use a scale degree like 1, b3, #4, 5' or 1, or '.' or '-'")
}

/// One note token -> its pitch and marks.
pub fn parse_token(tok: &str) -> Result<(Pitch, Marks), String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(&R, r"^(~?)(n|[b#]*)(\d+)(['’,]*)(?:v(\d+))?(?:p([+-]?\d+))?(?:c([+-]?\d+))?(?:r(\d+))?(m?)$");
    let Some(m) = r.captures(tok) else { return Err(bad_token(tok)) };
    let degree: i64 = m[3].parse().map_err(|_| bad_token(tok))?;
    if degree < 1 {
        return Err(format!("bad note token '{tok}': scale degrees start at 1"));
    }
    let acc = &m[2];
    let alter = acc.matches('#').count() as i64 - acc.matches('b').count() as i64;
    let octave = m[4].chars().map(|c| if c == '\'' || c == '’' { 1 } else { -1 }).sum();
    let vel = match m.get(5) {
        None => VEL_MAX,
        Some(v) => match v.as_str().parse::<u32>() {
            Ok(x) if (1..=127).contains(&x) => x as u8,
            _ => return Err(format!("bad note token '{tok}': velocity runs 1 to 127 (v1 to v127)")),
        },
    };
    let signed = |i: usize, max: i64, what: &str| -> Result<i8, String> {
        match m.get(i) {
            None => Ok(0),
            Some(v) => match v.as_str().trim_start_matches('+').parse::<i64>() {
                Ok(x) if (-max..=max).contains(&x) => Ok(x as i8),
                _ => Err(format!("bad note token '{tok}': {what}")),
            },
        }
    };
    let pan = signed(6, PAN_MAX, "pan runs -100 to 100 (p-100 left to p100 right)")?;
    let fine = signed(7, FINE_MAX, "fine pitch runs -100 to 100 cents (c-100 to c100)")?;
    let rel = match m.get(8) {
        None => 0,
        Some(v) => match v.as_str().parse::<u32>() {
            Ok(x) if (1..=127).contains(&x) => x as u8,
            _ => return Err(format!("bad note token '{tok}': release velocity runs 1 to 127 (r1 to r127)")),
        },
    };
    let pitch = Pitch { degree, alter, octave, explicit: !acc.is_empty() };
    Ok((pitch, Marks { vel, pan, fine, rel, mute: !m[9].is_empty(), slide: !m[1].is_empty() }))
}

/// The note text -> notes. The errors are plan.parse_note_text's for the old forms.
pub fn parse(text: &str) -> Result<Roll, String> {
    if py::strip(text).is_empty() {
        return Err("note text is empty".into());
    }
    let voices: Vec<&str> = text.split(';').collect();
    let many = voices.len() > 1;
    let mut notes = vec![];
    let mut bars0 = 0usize;
    for (vi, voice) in voices.iter().enumerate() {
        let pre = if many { format!("voice {}: ", vi + 1) } else { String::new() };
        if py::strip(voice).is_empty() {
            return Err(format!("voice {} of the note text is empty (use '-' for a rest bar)", vi + 1));
        }
        let mut bars: Vec<&str> = voice.split('|').collect();
        if bars.last().map(|b| py::strip(b).is_empty()).unwrap_or(false) {
            bars.pop();
        }
        let mut cur: Option<usize> = None;
        for (bi, bar) in bars.iter().enumerate() {
            let toks = py::split(bar);
            if toks.is_empty() {
                return Err(format!("{pre}bar {} of the note text is empty (use '-' for a rest bar)", bi + 1));
            }
            if !NOTE_STEPS.contains(&toks.len()) {
                return Err(format!(
                    "{pre}bar {} has {} steps{}; a bar needs one of {} steps so they fall on the grid. The bar: {}",
                    bi + 1,
                    toks.len(),
                    crate::repeat::off_by(toks.len(), &NOTE_STEPS),
                    NOTE_STEPS.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "),
                    toks.join(" ")
                ));
            }
            let step = TICKS_PER_BAR / toks.len() as i64;
            for (si, tok) in toks.iter().enumerate() {
                let t = bi as i64 * TICKS_PER_BAR + si as i64 * step;
                if *tok == "." {
                    if let Some(c) = cur {
                        let n: &mut Note = &mut notes[c];
                        n.len += step;
                    }
                    continue;
                }
                if *tok == "-" {
                    cur = None;
                    continue;
                }
                let (pitch, k) = parse_token(tok).map_err(|e| format!("{pre}{e}"))?;
                notes.push(Note { start: t, len: step, pitch, vel: k.vel, pan: k.pan, fine: k.fine, rel: k.rel, mute: k.mute, slide: k.slide });
                cur = Some(notes.len() - 1);
            }
        }
        if vi == 0 {
            bars0 = bars.len();
        } else if bars.len() != bars0 {
            return Err(format!("voice {} has {} bar{}; voice 1 has {}", vi + 1, bars.len(), if bars.len() == 1 { "" } else { "s" }, bars0));
        }
    }
    Ok(Roll { bars: bars0 as i64, notes })
}

/// The number of steps in each bar of one voice of note text.
pub fn bar_cells(voice: &str) -> Vec<usize> {
    let mut bars: Vec<&str> = voice.split('|').collect();
    if bars.last().map(|b| py::strip(b).is_empty()).unwrap_or(false) {
        bars.pop();
    }
    bars.iter().map(|b| py::split(b).len()).collect()
}

/// One voice of note text: its notes and the steps of each of its bars.
#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub notes: Vec<Note>,
    pub cells: Vec<usize>,
}

/// The voices of a note text. The clip repeats them every `cells.len()` bars.
pub fn voices(text: &str) -> Result<Vec<Voice>, String> {
    parse(text)?;
    text.split(';').map(|v| Ok(Voice { notes: parse(v)?.notes, cells: bar_cells(v) })).collect()
}

/// For each bar of a note text, the most steps any voice has in it.
pub fn bar_floors(text: &str) -> Vec<usize> {
    let mut out: Vec<usize> = vec![];
    for v in text.split(';') {
        for (b, n) in bar_cells(v).into_iter().enumerate() {
            if b == out.len() {
                out.push(n);
            } else {
                out[b] = out[b].max(n);
            }
        }
    }
    out
}

/// How a note clip plays its steps. `swing` is a percent: 50 is straight, 66.7 is triplet swing,
/// and every second step of a bar plays later, so it sits that percent of the way through its
/// pair, as in a pattern. The step is the bar's own, so 16 steps to a bar swing 16ths and 8 swing
/// 8ths. A note end on a late step moves with it, so notes that joined still join.
///
/// `accent` scales the velocity of each step: it counts the steps of a bar from the first and
/// repeats, starting again at each bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Feel {
    pub swing: f64,
    pub accent: Vec<f64>,
}

impl Feel {
    /// Nothing changes: the notes play as written.
    pub fn is_plain(&self) -> bool {
        self.swing == 50.0 && self.accent.iter().all(|a| *a == 1.0)
    }

    /// The step a place in the text is on: the bar's step length and the step's number in the bar,
    /// or None off the grid or past the text.
    fn step_at(cells: &[usize], tick: i64) -> Option<(i64, i64)> {
        let n = *cells.get((tick / TICKS_PER_BAR) as usize)? as i64;
        let step = TICKS_PER_BAR / n.max(1);
        let in_bar = tick % TICKS_PER_BAR;
        (in_bar % step == 0).then_some((step, in_bar / step))
    }

    /// Beats that a place in the text plays late.
    pub fn delay(&self, cells: &[usize], tick: i64) -> f64 {
        match Self::step_at(cells, tick) {
            Some((step, k)) if k % 2 == 1 && self.swing != 50.0 => (self.swing - 50.0) / 100.0 * 2.0 * step as f64 / TICKS_PER_BEAT as f64,
            _ => 0.0,
        }
    }

    /// A note's start and length in beats. `b0` is where the text puts its start in the clip,
    /// `total` the clip's length; the note ends by the clip end. The start can reach `total`.
    pub fn place(&self, cells: &[usize], n: &Note, b0: f64, total: f64) -> (f64, f64) {
        let len = n.len as f64 / TICKS_PER_BEAT as f64;
        if self.swing == 50.0 {
            return (b0, len.min(total - b0));
        }
        let start = b0 + self.delay(cells, n.start);
        let end = if b0 + len >= total { total } else { (b0 + len + self.delay(cells, n.start + n.len)).min(total) };
        (start, end - start)
    }

    /// A note's velocity after its step's accent, 1 to 127.
    pub fn velocity(&self, cells: &[usize], n: &Note) -> u8 {
        if self.accent.is_empty() {
            return n.vel;
        }
        let k = Self::step_at(cells, n.start).map_or(0, |x| x.1) as usize;
        (n.vel as f64 * self.accent[k % self.accent.len()]).round().clamp(1.0, 127.0) as u8
    }
}

/// A key as the root pitch class and the scale's semitones.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub root: i64,
    pub steps: Vec<i64>,
}

impl Key {
    pub fn parse(key: &str) -> Result<Key, String> {
        let (root, _) = scale_pcs(key)?;
        let (_, mode) = theory::parse_key(key).map_err(|e| format!("song.key: {e}"))?;
        Ok(Key { root, steps: theory::scale(&mode).unwrap().to_vec() })
    }

    /// plan.degree_pitch: the MIDI note of a pitch in a clip of base octave `octave`.
    pub fn midi(&self, p: &Pitch, octave: i64) -> i64 {
        let oct = octave + p.octave;
        if !p.explicit {
            let n = self.steps.len() as i64;
            let (o, k) = ((p.degree - 1).div_euclid(n), (p.degree - 1).rem_euclid(n));
            return 12 * (oct + 1 + o) + self.root + self.steps[k as usize];
        }
        let (o, k) = ((p.degree - 1).div_euclid(7), (p.degree - 1).rem_euclid(7));
        12 * (oct + 1 + o) + self.root + MAJOR_STEPS[k as usize] + p.alter
    }

    /// The pitch to write for a MIDI note: a plain degree when it is in the scale, else b2, b3,
    /// #4, b6, b7 or a natural (n3, n6, n7) of the major scale; octaves as ' and ,.
    pub fn spell(&self, midi: i64, octave: i64) -> Pitch {
        let rel = midi - 12 * (octave + 1) - self.root;
        let (o, s) = (rel.div_euclid(12), rel.rem_euclid(12));
        if let Some(k) = self.steps.iter().position(|x| *x == s) {
            return Pitch { degree: k as i64 + 1, alter: 0, octave: o, explicit: false };
        }
        let (k, alter) = match s {
            1 => (1, -1),
            3 => (2, -1),
            6 => (3, 1),
            8 => (5, -1),
            10 => (6, -1),
            _ => (MAJOR_STEPS.iter().position(|x| *x == s).unwrap() as i64, 0),
        };
        Pitch { degree: k + 1, alter, octave: o, explicit: true }
    }

    /// The pitch `by` scale degrees from `p`, in this key, for a clip of base octave `octave`. A
    /// note in the scale stays in the scale. A note between scale notes keeps its distance above
    /// the scale note under it.
    pub fn step(&self, p: &Pitch, octave: i64, by: i64) -> Pitch {
        let n = self.steps.len() as i64;
        let rel = self.midi(p, octave) - 12 * (octave + 1) - self.root;
        let (o, s) = (rel.div_euclid(12), rel.rem_euclid(12));
        let k = self.steps.iter().rposition(|x| *x <= s).unwrap_or(0) as i64;
        let off = s - self.steps[k as usize];
        let pos = o * n + k + by;
        let moved = 12 * pos.div_euclid(n) + self.steps[pos.rem_euclid(n) as usize] + off;
        self.spell(12 * (octave + 1) + self.root + moved, octave)
    }

    pub fn in_scale(&self, midi: i64) -> bool {
        self.steps.contains(&(midi - self.root).rem_euclid(12))
    }
}

/// Ticks from the start of a note text -> `bar:beat` (1:1 is its start).
pub fn at_text(t: i64) -> String {
    let bar = t.div_euclid(TICKS_PER_BAR) + 1;
    let beat = 1.0 + t.rem_euclid(TICKS_PER_BAR) as f64 / TICKS_PER_BEAT as f64;
    format!("{bar}:{}", py::g(py::round(beat, 4)))
}

/// The notes that are not in the key's scale, in time order then low to high: where each starts
/// (ticks from the start of the note text) and its MIDI number. Muted notes are left out.
pub fn outside(notes: &[Note], key: &Key, octave: i64) -> Vec<(i64, i64)> {
    let mut out: Vec<(i64, i64)> = notes.iter().filter(|n| !n.mute).map(|n| (n.start, key.midi(&n.pitch, octave))).filter(|(_, m)| !key.in_scale(*m)).collect();
    out.sort();
    out.dedup();
    out
}

/// How many notes a list of notes outside the key names before it counts the rest.
pub const OUTSIDE_SHOWN: usize = 8;

/// `F#2 at 1:3, B2 at 2:1 (+3 more)` for `outside`'s list.
pub fn outside_text(found: &[(i64, i64)]) -> String {
    let mut bits: Vec<String> = found.iter().take(OUTSIDE_SHOWN).map(|(t, m)| format!("{} at {}", midi_name(*m), at_text(*t))).collect();
    if found.len() > OUTSIDE_SHOWN {
        bits.push(format!("(+{} more)", found.len() - OUTSIDE_SHOWN));
    }
    let more = found.len() > OUTSIDE_SHOWN;
    let n = bits.len();
    if more {
        format!("{} {}", bits[..n - 1].join(", "), bits[n - 1])
    } else {
        bits.join(", ")
    }
}

/// The line a command adds when a note text has notes outside its key (None when it has none, or
/// the text or key does not read): `outside C minor: F#2 at 1:3, B2 at 2:1`.
pub fn outside_line(text: &str, key_text: &str, octave: i64) -> Option<String> {
    let key = Key::parse(key_text).ok()?;
    let r = parse(text).ok()?;
    let found = outside(&r.notes, &key, octave);
    (!found.is_empty()).then(|| format!("outside {key_text}: {}", outside_text(&found)))
}

/// A MIDI number as a note name: 39 -> D#2.
pub fn midi_name(m: i64) -> String {
    format!("{}{}", theory::NOTE_NAMES[m.rem_euclid(12) as usize], m.div_euclid(12) - 1)
}

/// A note name (`D#2`, `Eb2`, `C-1`) -> MIDI number.
pub fn parse_name(s: &str) -> Option<i64> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(&R, r"^([A-G])([#b]?)(-?\d+)$");
    let m = r.captures(s)?;
    let base = match &m[1] {
        "C" => 0,
        "D" => 2,
        "E" => 4,
        "F" => 5,
        "G" => 7,
        "A" => 9,
        _ => 11,
    };
    let acc = match &m[2] {
        "#" => 1,
        "b" => -1,
        _ => 0,
    };
    let o: i64 = m[3].parse().ok()?;
    let v = 12 * (o + 1) + base + acc;
    (0..=127).contains(&v).then_some(v)
}

/// The text of one note.
pub fn token(n: &Note) -> String {
    let p = &n.pitch;
    let mut s = String::new();
    if n.slide {
        s.push('~');
    }
    if p.explicit {
        if p.alter == 0 {
            s.push('n');
        } else {
            let c = if p.alter < 0 { "b" } else { "#" };
            s.push_str(&c.repeat(p.alter.unsigned_abs() as usize));
        }
    }
    s.push_str(&p.degree.to_string());
    let m = if p.octave > 0 { "'" } else { "," };
    s.push_str(&m.repeat(p.octave.unsigned_abs() as usize));
    if n.vel != VEL_MAX {
        s.push_str(&format!("v{}", n.vel));
    }
    if n.pan != 0 {
        s.push_str(&format!("p{}", n.pan));
    }
    if n.fine != 0 {
        s.push_str(&format!("c{}", n.fine));
    }
    if n.rel != 0 {
        s.push_str(&format!("r{}", n.rel));
    }
    if n.mute {
        s.push('m');
    }
    s
}

/// Notes -> note text of `bars` bars. The notes go into as few voices as can hold them without
/// overlaps, in the order given (sort them low to high first, so the lowest line is voice 1); a
/// slide note goes in the voice whose last note ends nearest before it. Each bar takes the fewest
/// steps that keep every note in place. Notes past the end are cut at it.
pub fn write(bars: i64, notes: &[Note]) -> String {
    write_on(bars, notes, &[])
}

/// `write`, where each bar keeps a step count that `floors` (one a bar, repeating) divides. A clip
/// with swing or accents keeps its steps this way: they count the bar's steps.
pub fn write_on(bars: i64, notes: &[Note], floors: &[usize]) -> String {
    let total = bars.max(1) * TICKS_PER_BAR;
    let mut order: Vec<&Note> = notes.iter().filter(|n| n.start < total && n.len > 0).collect();
    order.sort_by_key(|n| n.start);
    let mut voices: Vec<(i64, Vec<Note>)> = vec![];
    for n in order {
        let fits = voices.iter().enumerate().filter(|(_, v)| v.0 <= n.start);
        let pick = if n.slide { fits.max_by_key(|(_, v)| v.0).map(|(i, _)| i) } else { fits.map(|(i, _)| i).next() };
        let mut n = *n;
        n.len = n.len.min(total - n.start);
        match pick {
            Some(i) => {
                voices[i].0 = n.start + n.len;
                voices[i].1.push(n);
            }
            None => voices.push((n.start + n.len, vec![n])),
        }
    }
    if voices.is_empty() {
        voices.push((0, vec![]));
    }
    let mut out = vec![];
    for (_, vn) in &voices {
        let mut toks: Vec<Option<String>> = vec![None; total as usize];
        let mut end = 0;
        for n in vn {
            if n.start > end {
                toks[end as usize] = Some("-".into());
            }
            toks[n.start as usize] = Some(token(n));
            end = n.start + n.len;
        }
        if end < total {
            toks[end as usize] = Some("-".into());
        }
        // a bar that starts in a rest starts with '-' (a '.' there would hold nothing)
        let mut resting = false;
        for (j, t) in toks.iter_mut().enumerate() {
            match t {
                Some(x) => resting = x == "-",
                None if resting && j as i64 % TICKS_PER_BAR == 0 => *t = Some("-".into()),
                None => {}
            }
        }
        let mut bar_texts = vec![];
        for b in 0..bars.max(1) {
            let chunk = &toks[(b * TICKS_PER_BAR) as usize..((b + 1) * TICKS_PER_BAR) as usize];
            let floor = if floors.is_empty() { 1 } else { floors[b as usize % floors.len()].max(1) };
            for k in NOTE_STEPS.into_iter().filter(|k| k % floor == 0) {
                let g = TICKS_PER_BAR as usize / k;
                if chunk.iter().enumerate().all(|(j, t)| j % g == 0 || t.is_none()) {
                    let steps: Vec<&str> = chunk.iter().step_by(g).map(|t| t.as_deref().unwrap_or(".")).collect();
                    bar_texts.push(steps.join(" "));
                    break;
                }
            }
        }
        out.push(bar_texts.join(" | "));
    }
    out.join(" ; ")
}

/// Notes sorted by start, then low to high (`key` and `octave` give the pitches); ties keep
/// their order. The `roll` command numbers notes in this order.
pub fn sorted(notes: &[Note], key: &Key, octave: i64) -> Vec<Note> {
    let mut v = notes.to_vec();
    v.sort_by_key(|n| (n.start, key.midi(&n.pitch, octave)));
    v
}

/// The text is the old note text: one voice, steps the old parser takes, plain tokens.
pub fn is_plain(text: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(&R, r"^([b#]*)(\d+)(['’,]*)$");
    if text.contains(';') {
        return false;
    }
    let mut bars: Vec<&str> = text.split('|').collect();
    if bars.last().map(|b| py::strip(b).is_empty()).unwrap_or(false) {
        bars.pop();
    }
    bars.iter().all(|b| {
        let t = py::split(b);
        theory::TOKENS_PER_BAR.contains(&t.len()) && t.iter().all(|x| *x == "." || *x == "-" || r.is_match(x))
    })
}

/// The notes of a clip from `from` ticks for `len` ticks, as a new text that starts there. A
/// note cut at the start begins there and does not slide.
pub fn unroll(r: &Roll, from: i64, len: i64) -> Roll {
    let period = r.bars * TICKS_PER_BAR;
    let mut notes = vec![];
    if period > 0 {
        let mut rep = from.div_euclid(period) - 1;
        while rep * period < from + len {
            for n in &r.notes {
                let a = rep * period + n.start;
                let b = a + n.len;
                let (s, e) = (a.max(from), b.min(from + len));
                if e > s {
                    let mut m = *n;
                    m.start = s - from;
                    m.len = e - s;
                    if a < from {
                        m.slide = false;
                    }
                    notes.push(m);
                }
            }
            rep += 1;
        }
    }
    Roll { bars: ((len + TICKS_PER_BAR - 1) / TICKS_PER_BAR).max(1), notes }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> Key {
        Key::parse(k).unwrap()
    }

    #[test]
    fn old_texts_read_as_before() {
        let r = parse("1 . . - | 1 . 5, .").unwrap();
        assert_eq!(r.bars, 2);
        assert_eq!(r.notes.len(), 3);
        assert_eq!((r.notes[0].start, r.notes[0].len), (0, 144));
        assert_eq!((r.notes[2].start, r.notes[2].len, r.notes[2].pitch.octave), (192 + 96, 96, -1));
        assert!(r.notes.iter().all(|n| n.vel == 127 && n.pan == 0 && n.fine == 0 && !n.mute && !n.slide));
        assert!(parse("1 2 3").is_ok());
        assert!(parse("1 2 3 4 5").unwrap_err().contains("bar 1 has 5 steps"));
        assert_eq!(parse("1 x").unwrap_err(), bad_token("x"));
        assert!(parse("0").unwrap_err().contains("scale degrees start at 1"));
        assert_eq!(parse(" ").unwrap_err(), "note text is empty");
    }

    #[test]
    fn new_marks_and_voices() {
        let r = parse("~b3'v90 . 5m - ; 1 . . . ").unwrap();
        assert_eq!(r.notes.len(), 3);
        let a = r.notes[0];
        assert!(a.slide && a.vel == 90 && a.pitch == Pitch { degree: 3, alter: -1, octave: 1, explicit: true });
        assert!(r.notes[1].mute && r.notes[1].start == 96);
        assert_eq!((r.notes[2].start, r.notes[2].len), (0, 192));
        assert!(parse("1v0").unwrap_err().contains("velocity runs 1 to 127"));
        assert!(parse("1v128").unwrap_err().contains("velocity runs 1 to 127"));
        assert!(parse("1 | 2 ; 1").unwrap_err().contains("voice 2 has 1 bar; voice 1 has 2"));
        assert!(parse("1 ; ").unwrap_err().contains("voice 2 of the note text is empty"));
        assert!(parse("1 ; 1 2 3 4 5").unwrap_err().starts_with("voice 2: bar 1 has 5 steps"));
        assert_eq!(parse("n3").unwrap().notes[0].pitch, Pitch { degree: 3, alter: 0, octave: 0, explicit: true });
        let pf = parse("~3v90p-30c25m 5p+100 1c-100 2p0c0").unwrap().notes;
        assert_eq!((pf[0].vel, pf[0].pan, pf[0].fine, pf[0].mute, pf[0].slide), (90, -30, 25, true, true));
        assert_eq!((pf[1].pan, pf[1].fine), (100, 0));
        assert_eq!((pf[2].pan, pf[2].fine), (0, -100));
        assert_eq!((pf[3].pan, pf[3].fine), (0, 0));
        assert_eq!(token(&pf[0]), "~3v90p-30c25m");
        assert_eq!(token(&pf[1]), "5p100");
        assert_eq!(token(&pf[3]), "2");
        assert!(parse("1p101").unwrap_err().contains("pan runs -100 to 100"));
        assert!(parse("1c-101").unwrap_err().contains("fine pitch runs -100 to 100 cents"));
        // the marks go in one order: v, p, c, m
        assert_eq!(parse("1c5p5").unwrap_err(), bad_token("1c5p5"));
        assert_eq!(parse("1mv90").unwrap_err(), bad_token("1mv90"));
        let rl = parse("~3v90p-30c25r40m 5r127 1").unwrap().notes;
        assert_eq!((rl[0].rel, rl[1].rel, rl[2].rel), (40, 127, 0));
        assert_eq!(token(&rl[0]), "~3v90p-30c25r40m");
        assert_eq!(token(&rl[1]), "5r127");
        assert!(parse("1r0").unwrap_err().contains("release velocity runs 1 to 127"));
        assert!(parse("1r128").unwrap_err().contains("release velocity runs 1 to 127"));
        assert_eq!(parse("1mr5").unwrap_err(), bad_token("1mr5"));
        let fine = format!("1 {}", vec!["."; 31].join(" "));
        assert_eq!(parse(&fine).unwrap().notes[0].len, 192);
    }

    #[test]
    fn pitches_and_spelling() {
        let k = key("D# minor");
        let p = |t: &str| parse_token(t).unwrap().0;
        assert_eq!(k.midi(&p("1"), 1), 27); // D#1
        assert_eq!(k.midi(&p("5,"), 1), 22); // A#0
        assert_eq!(k.midi(&p("b3"), 1), 30);
        assert_eq!(k.midi(&p("n3"), 1), 31);
        assert_eq!(k.midi(&p("8"), 1), 39);
        for m in 10..100 {
            for kk in ["D# minor", "C major", "F phrygian", "A minor pentatonic", "G blues"] {
                let k = key(kk);
                let s = k.spell(m, 2);
                assert_eq!(k.midi(&s, 2), m, "{kk} {m} {s:?}");
                assert_eq!(s.explicit, !k.in_scale(m));
            }
        }
        assert_eq!(parse_name("D#2"), Some(39));
        assert_eq!(parse_name("Eb2"), Some(39));
        assert_eq!(parse_name("C-1"), Some(0));
        assert_eq!(parse_name("d2"), None);
        assert_eq!(midi_name(39), "D#2");
    }

    #[test]
    fn notes_outside_the_key() {
        let k = key("C minor");
        // b2 is C#, n3 is E, #4 is F#: none is in C minor. b3 and 5 are.
        let r = parse("1 b2 b3 5 | n3 . #4m #4").unwrap();
        assert_eq!(outside(&r.notes, &k, 2), [(48, 37), (192, 40), (336, 42)]);
        assert_eq!(outside_line("1 b2 b3 5 | n3 . #4m #4", "C minor", 2).unwrap(), "outside C minor: C#2 at 1:2, E2 at 2:1, F#2 at 2:4");
        assert_eq!(outside_line("1 2 3 4 | 5 6 7 8", "F# phrygian", 2), None);
        // the same degree is in one mode and outside another
        assert_eq!(outside_line("b3", "A minor", 3), None);
        assert_eq!(outside_line("b3", "A major", 3).unwrap(), "outside A major: C4 at 1:1");
        // a chord: both notes at the same place, low to high
        assert_eq!(outside_line("b2 ; n7", "C minor", 1).unwrap(), "outside C minor: C#1 at 1:1, B1 at 1:1");
        // a long list names the first 8 and counts the rest
        let many = "b2 b2 b2 b2 b2 b2 b2 b2 b2 b2 b2 b2";
        let line = outside_line(many, "C minor", 1).unwrap();
        assert!(line.ends_with("C#1 at 1:3.3333 (+4 more)"), "{line}");
        assert_eq!(line.matches(" at ").count(), 8);
        assert_eq!(at_text(192 + 72), "2:2.5");
    }

    #[test]
    fn write_round_trips() {
        for t in ["1 . . - | 1 . 5, .", "1 2 3 4", "- - 1 .", "1v90 . ~5'm - ; 3 . . .", "-", "- | 1", "1v90p-30c25 . 5p100m 1c-100 ; 3c7 . . ."] {
            let r = parse(t).unwrap();
            let w = write(r.bars, &r.notes);
            let back = parse(&w).unwrap();
            let norm = |r: &Roll| {
                let mut v = r.notes.clone();
                v.sort_by_key(|n| (n.start, n.pitch.degree, n.pitch.octave));
                v
            };
            assert_eq!(norm(&back), norm(&r), "{t} -> {w}");
            assert_eq!(back.bars, r.bars);
        }
        assert_eq!(write(2, &parse("1 . . - | 1 . 5, .").unwrap().notes), "1 . . - | 1 5,");
        assert_eq!(write(1, &parse("1 . . . . . . .").unwrap().notes), "1");
        assert_eq!(write(2, &[]), "- | -");
        // overlapping notes take two voices; a note at 1/32 takes 32 steps
        let k = key("C major");
        let n = |start, len, m| Note::plain(start, len, k.spell(m, 1));
        assert_eq!(write(1, &[n(0, 192, 24), n(48, 48, 28)]), "1 ; - 3 - .");
        assert_eq!(write(1, &[n(6, 6, 24)]).split(' ').count(), 32);
        assert_eq!(write(1, &[n(1, 1, 24)]).split(' ').count(), 192);
    }

    #[test]
    fn plain_and_unroll() {
        assert!(is_plain("1 . . - | 1 . 5, ."));
        assert!(!is_plain("1v90 . . -"));
        assert!(!is_plain("1 ; 3"));
        let r = parse("1 . 2 . | 3 . . .").unwrap();
        // from beat 1 of the first bar for 2 bars: 1 is cut, then 2, 3, then the text again
        let u = unroll(&r, 48, 384);
        let got: Vec<(i64, i64, i64)> = u.notes.iter().map(|n| (n.start, n.len, n.pitch.degree)).collect();
        assert_eq!(got, [(0, 48, 1), (48, 96, 2), (144, 192, 3), (336, 48, 1)]);
        assert_eq!(u.bars, 2);
    }
}
