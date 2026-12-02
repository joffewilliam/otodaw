//! Note clips as a list of notes: the note text read into notes and written back, for the piano
//! roll and the `roll` command (docs/guide/notes.md, "Note text"; docs/guide/roll.md).
//!
//! The note text is the agent's format (`1 . . - | 1 . 5, .`) with a few additions that old
//! texts never use, so every old text reads as before:
//!
//! - a note token can end in `v<1-127>` (velocity), `p<-100..100>` (pan, -100 left to 100
//!   right), `c<-100..100>` (fine pitch in cents), `r<1-127>` (release velocity) and `m` (muted), in that order; start with `~`
//!   (slide into it from the note before it); and take `n` for a natural degree of the major
//!   scale (`n3` is the major third in any mode, as `b3` is the minor third);
//! - `;` separates voices: lines of notes that play at the same time, each with the same bars.
//!
//! Each bar of the text spans the song bar it lands on, at that bar's length (`Meter`): bar k of
//! a clip, counting on through repeats of the text, lands on song bar (the clip's first bar + k).
//! A clip that starts inside a bar keeps that offset, so each of its bars starts that far into a
//! song bar. A bar takes any step count that divides its length in ticks: in 4/4 that is 1, 2, 3,
//! 4, 6, 8, 12, 16, 24, 32, 48, 64, 96 or 192 steps, and a 5/4 bar also takes 5 or 10.
//!
//! Inside the model a note's place and length are ticks of 1/48 beat from the clip start (192 a
//! 4/4 bar), the finest grid the text can hold.

use crate::py;
use crate::theory::{self, scale_pcs};
use regex::Regex;
use std::sync::OnceLock;

pub const TICKS_PER_BEAT: i64 = 48;
/// Ticks in a 4/4 bar.
pub const TICKS_PER_BAR: i64 = 192;
/// The step counts a bar took before bars followed the time signature: the counts that divide a
/// 4/4 bar. A saved text still loads with one of them in a bar it doesn't divide
/// (`Fit::Loaded`); each step then starts on the nearest tick.
pub const NOTE_STEPS: [usize; 14] = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 192];
/// Semitones of the major scale, for degrees written with b, # or n.
pub const MAJOR_STEPS: [i64; 7] = [0, 2, 4, 5, 7, 9, 11];
pub const VEL_MAX: u8 = 127;
/// Pan runs -100 (left) to 100 (right), fine pitch -100 to 100 cents. 0 is written as no mark.
pub const PAN_MAX: i64 = 100;
pub const FINE_MAX: i64 = 100;
/// Release velocity runs 1 to 127; 0 is the default (no mark), which sends a note off with velocity 0.
pub const REL_MAX: u8 = 127;

/// Ticks in a bar of time signature `num`/`den` (a beat is a quarter note, so 7/8 is 168).
pub fn sig_ticks(num: i64, den: i64) -> i64 {
    num * TICKS_PER_BAR / den
}

/// The step counts a bar of `len` ticks takes: the counts that divide it, smallest first.
pub fn steps_for(len: i64) -> Vec<usize> {
    let len = len.max(1) as usize;
    (1..=len).filter(|n| len % n == 0).collect()
}

/// Tick where step `s` of `n` starts in a bar of `len` ticks: exact when `n` divides `len`, else
/// the nearest tick (a half rounds up).
fn step_tick(s: i64, len: i64, n: i64) -> i64 {
    (2 * s * len + n) / (2 * n)
}

// ---------------------------------------------------------------- the bars a text lands on
/// The bars a note clip's text lands on: clip bar k (0 is the bar the clip starts in, counting
/// on through repeats of the text) is song bar `first + k`, as long as that bar's time signature
/// makes it. `Meter::common()` is 4/4 throughout.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Meter {
    /// The song bar (1-based) of clip bar 0; 0 when the bars are not a song's.
    first: i64,
    /// The song's time signature changes as (bar, num, den), in bar order; 4/4 before the first.
    marks: Vec<(i64, i64, i64)>,
}

impl Meter {
    /// 4/4 throughout: a pattern's notes, or text with no song around it.
    pub fn common() -> Meter {
        Meter::default()
    }

    /// Clip bar 0 is song bar `first`; `marks` are the song's signature changes (bar, num, den).
    pub fn new(first: i64, mut marks: Vec<(i64, i64, i64)>) -> Meter {
        marks.sort_by_key(|m| m.0);
        Meter { first, marks }
    }

    /// Every bar is as long as a 4/4 bar.
    pub fn is_common(&self) -> bool {
        self.marks.iter().all(|m| sig_ticks(m.1, m.2) == TICKS_PER_BAR)
    }

    /// The time signature of clip bar `k`.
    pub fn sig(&self, k: i64) -> (i64, i64) {
        let bar = self.first + k;
        self.marks.iter().rev().find(|m| m.0 <= bar).map(|m| (m.1, m.2)).unwrap_or((4, 4))
    }

    /// Ticks in clip bar `k`.
    pub fn len(&self, k: i64) -> i64 {
        let (n, d) = self.sig(k);
        sig_ticks(n, d)
    }

    /// The song bar of clip bar `k`, when the bars are a song's.
    pub fn song_bar(&self, k: i64) -> Option<i64> {
        (self.first > 0).then_some(self.first + k)
    }

    /// The clip bars after 0 where a signature change starts, in order.
    fn changes(&self) -> impl Iterator<Item = i64> + '_ {
        self.marks.iter().map(move |m| m.0 - self.first).filter(|c| *c > 0)
    }

    /// Ticks from the start of clip bar 0 to the start of clip bar `k`.
    pub fn start(&self, k: i64) -> i64 {
        if k <= 0 {
            return 0;
        }
        let (mut at, mut t) = (0, 0);
        for c in self.changes() {
            if c >= k {
                break;
            }
            t += (c - at) * self.len(at);
            at = c;
        }
        t + (k - at) * self.len(at)
    }

    /// The clip bar that holds tick `tick` (from the start of clip bar 0) and the ticks into it.
    pub fn bar_at(&self, tick: i64) -> (i64, i64) {
        let tick = tick.max(0);
        let (mut at, mut t) = (0, 0);
        for c in self.changes() {
            let end = t + (c - at) * self.len(at);
            if tick < end {
                break;
            }
            (at, t) = (c, end);
        }
        let l = self.len(at);
        (at + (tick - t) / l, (tick - t) % l)
    }

    /// The fewest bars from clip bar 0 that hold `ticks` (1 at least).
    pub fn bars_for(&self, ticks: i64) -> i64 {
        if ticks <= 0 {
            return 1;
        }
        let (k, r) = self.bar_at(ticks);
        (if r == 0 { k } else { k + 1 }).max(1)
    }

    /// The same bars from clip bar `k` on.
    pub fn from_bar(&self, k: i64) -> Meter {
        Meter { first: if self.first > 0 { self.first + k } else { 0 }, marks: self.marks.iter().map(|m| if self.first > 0 { *m } else { (m.0 - k, m.1, m.2) }).collect() }
    }
}

// ---------------------------------------------------------------- notes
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
    /// Ticks from the start of the clip.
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

/// A note clip's text as notes: the text's own bars, once, on the bars the clip starts with.
/// `bars` is the length of the text; the clip repeats it.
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

// ---------------------------------------------------------------- reading the text
/// One step of the text.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok {
    /// `.`: the note before it plays on.
    Hold,
    /// `-`
    Rest,
    Note(Pitch, Marks),
}

/// The bars of one voice of note text (a `|` at the end closes the last bar).
fn bar_texts(voice: &str) -> Vec<&str> {
    let mut bars: Vec<&str> = voice.split('|').collect();
    if bars.last().map(|b| py::strip(b).is_empty()).unwrap_or(false) {
        bars.pop();
    }
    bars
}

/// How strictly the step counts of a text must fit the bars it lands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Each bar's step count divides the bar it lands on: what a command that writes or places
    /// note text needs.
    Exact,
    /// As `Exact`, or one of the old `NOTE_STEPS`: a song saved before bars followed the time
    /// signature still loads, and each of those steps starts on the nearest tick.
    Loaded,
}

fn takes(n: usize, len: i64, fit: Fit) -> bool {
    n >= 1 && (len % n as i64 == 0 || (fit == Fit::Loaded && NOTE_STEPS.contains(&n)))
}

/// `1, 2, 3 or 4`
fn or_list(v: &[usize]) -> String {
    let s: Vec<String> = v.iter().map(|x| x.to_string()).collect();
    match s.len() {
        0 => String::new(),
        1 => s[0].clone(),
        n => format!("{} or {}", s[..n - 1].join(", "), s[n - 1]),
    }
}

/// A note text read into its voices, bars and steps: what the text says before it is laid over
/// the bars it lands on (`lay`, `played`).
#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    voices: Vec<Vec<Vec<Tok>>>,
    /// Each bar of each voice as written, for messages.
    written: Vec<Vec<String>>,
}

impl Text {
    /// Read the text: tokens, empty bars and voices, and voices of the same length. The step
    /// counts are checked against the bars they land on by `fit`.
    pub fn read(text: &str) -> Result<Text, String> {
        if py::strip(text).is_empty() {
            return Err("note text is empty".into());
        }
        let raw: Vec<&str> = text.split(';').collect();
        let many = raw.len() > 1;
        let mut out = Text { voices: vec![], written: vec![] };
        for (vi, voice) in raw.iter().enumerate() {
            let pre = if many { format!("voice {}: ", vi + 1) } else { String::new() };
            if py::strip(voice).is_empty() {
                return Err(format!("voice {} of the note text is empty (use '-' for a rest bar)", vi + 1));
            }
            let bars = bar_texts(voice);
            let (mut rows, mut written) = (vec![], vec![]);
            for (bi, bar) in bars.iter().enumerate() {
                let toks = py::split(bar);
                if toks.is_empty() {
                    return Err(format!("{pre}bar {} of the note text is empty (use '-' for a rest bar)", bi + 1));
                }
                let mut row = Vec::with_capacity(toks.len());
                for tok in &toks {
                    row.push(match *tok {
                        "." => Tok::Hold,
                        "-" => Tok::Rest,
                        _ => {
                            let (p, k) = parse_token(tok).map_err(|e| format!("{pre}{e}"))?;
                            Tok::Note(p, k)
                        }
                    });
                }
                rows.push(row);
                written.push(toks.join(" "));
            }
            if vi > 0 && rows.len() != out.voices[0].len() {
                let n = rows.len();
                return Err(format!("voice {} has {} bar{}; voice 1 has {}", vi + 1, n, if n == 1 { "" } else { "s" }, out.voices[0].len()));
            }
            out.voices.push(rows);
            out.written.push(written);
        }
        Ok(out)
    }

    /// Bars of the text.
    pub fn bars(&self) -> i64 {
        self.voices[0].len() as i64
    }

    /// Voices of the text.
    pub fn voice_count(&self) -> usize {
        self.voices.len()
    }

    /// The number of steps in each bar of voice `v`.
    pub fn cells(&self, v: usize) -> Vec<usize> {
        self.voices[v].iter().map(|b| b.len()).collect()
    }

    /// For each bar, the most steps any voice has in it.
    pub fn floors(&self) -> Vec<usize> {
        (0..self.voices[0].len()).map(|b| self.voices.iter().map(|v| v[b].len()).max().unwrap_or(1)).collect()
    }

    /// Check every bar's step count against each bar it lands on: the text repeated over `bars`
    /// clip bars (the text's own bars at least).
    pub fn fit(&self, meter: &Meter, bars: i64, fit: Fit) -> Result<(), String> {
        let nb = self.bars();
        let many = self.voices.len() > 1;
        // a meter of one bar length repeats after the text's own bars
        let upto = if meter.marks.iter().all(|m| m.0 <= meter.first) { nb } else { bars.max(nb) };
        for j in 0..upto {
            let len = meter.len(j);
            let k = (j % nb) as usize;
            for (vi, v) in self.voices.iter().enumerate() {
                let n = v[k].len();
                if takes(n, len, fit) {
                    continue;
                }
                let pre = if many { format!("voice {}: ", vi + 1) } else { String::new() };
                let ok = steps_for(len);
                let (num, den) = meter.sig(j);
                let place = match meter.song_bar(j) {
                    Some(b) => format!("it lands on bar {b}, which is {num}/{den} and takes"),
                    None => format!("a {num}/{den} bar takes"),
                };
                return Err(format!(
                    "{pre}bar {} has {n} steps{}; {place} {} steps. The bar: {}",
                    k + 1,
                    crate::repeat::off_by(n, &ok),
                    or_list(&ok),
                    self.written[vi][k]
                ));
            }
        }
        Ok(())
    }

    /// Voice `v` laid over the clip's bars from clip bar `bar` on: text bar k spans clip bar
    /// `bar + k`, at its length. Ticks are from the start of the clip.
    pub fn lay(&self, v: usize, meter: &Meter, bar: i64) -> Vec<Note> {
        let mut notes: Vec<Note> = vec![];
        let mut cur: Option<usize> = None;
        let mut b0 = meter.start(bar);
        for (k, row) in self.voices[v].iter().enumerate() {
            let len = meter.len(bar + k as i64);
            let n = row.len() as i64;
            for (si, t) in row.iter().enumerate() {
                let (a, b) = (b0 + step_tick(si as i64, len, n), b0 + step_tick(si as i64 + 1, len, n));
                match t {
                    Tok::Hold => {
                        if let Some(c) = cur {
                            notes[c].len = b - notes[c].start;
                        }
                    }
                    Tok::Rest => cur = None,
                    Tok::Note(p, m) => {
                        notes.push(Note { start: a, len: b - a, pitch: *p, vel: m.vel, pan: m.pan, fine: m.fine, rel: m.rel, mute: m.mute, slide: m.slide });
                        cur = Some(notes.len() - 1);
                    }
                }
            }
            b0 += len;
        }
        notes
    }

    /// Every voice, voice by voice, laid from clip bar `bar` on (`lay`).
    pub fn lay_all(&self, meter: &Meter, bar: i64) -> Vec<Note> {
        (0..self.voices.len()).flat_map(|v| self.lay(v, meter, bar)).collect()
    }

    /// The text's notes once, on the clip's first bars.
    pub fn roll(&self, meter: &Meter) -> Roll {
        Roll { bars: self.bars(), notes: self.lay_all(meter, 0) }
    }

    /// The notes the clip plays from tick `from` for `len` ticks: the text repeated, each pass
    /// on the bars it lands on, as notes from `from`. A note cut at the start begins there and
    /// does not slide.
    pub fn played(&self, meter: &Meter, from: i64, len: i64) -> Vec<Note> {
        let nb = self.bars();
        let mut out = vec![];
        let mut r = 0;
        loop {
            if meter.start(r * nb) >= from + len {
                break;
            }
            if meter.start((r + 1) * nb) > from {
                for n in self.lay_all(meter, r * nb) {
                    let (a, b) = (n.start, n.start + n.len);
                    let (s, e) = (a.max(from), b.min(from + len));
                    if e > s {
                        let mut m = n;
                        m.start = s - from;
                        m.len = e - s;
                        if a < from {
                            m.slide = false;
                        }
                        out.push(m);
                    }
                }
            }
            r += 1;
        }
        out
    }
}

/// The note text -> its notes once, on 4/4 bars. Every bar must take its step count in 4/4.
pub fn parse(text: &str) -> Result<Roll, String> {
    parse_on(text, &Meter::common(), Fit::Exact)
}

/// The note text -> its notes once, on the clip's first bars (`meter`). Each of the text's bars
/// must take its step count on the bar it lands on (`fit`).
pub fn parse_on(text: &str, meter: &Meter, fit: Fit) -> Result<Roll, String> {
    let t = Text::read(text)?;
    t.fit(meter, t.bars(), fit)?;
    Ok(t.roll(meter))
}

/// The number of steps in each bar of one voice of note text.
pub fn bar_cells(voice: &str) -> Vec<usize> {
    bar_texts(voice).iter().map(|b| py::split(b).len()).collect()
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
///
/// `cells` are the step counts of the text's bars (`Text::cells`); clip bar k plays text bar
/// k modulo their number, at the length `meter` gives it.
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

    /// The step a place in the clip is on: the step's length in ticks and its number in the bar,
    /// or None off the grid.
    fn step_at(meter: &Meter, cells: &[usize], tick: i64) -> Option<(f64, i64)> {
        let (bar, in_bar) = meter.bar_at(tick);
        let n = (*cells.get(bar.rem_euclid(cells.len().max(1) as i64) as usize)?).max(1) as i64;
        let len = meter.len(bar);
        if len % n == 0 {
            let step = len / n;
            return (in_bar % step == 0).then_some((step as f64, in_bar / step));
        }
        let k = (in_bar * n * 2 + len) / (2 * len);
        (step_tick(k, len, n) == in_bar).then_some((len as f64 / n as f64, k))
    }

    /// Beats that a place in the clip plays late.
    pub fn delay(&self, meter: &Meter, cells: &[usize], tick: i64) -> f64 {
        match Self::step_at(meter, cells, tick) {
            Some((step, k)) if k % 2 == 1 && self.swing != 50.0 => (self.swing - 50.0) / 100.0 * 2.0 * step / TICKS_PER_BEAT as f64,
            _ => 0.0,
        }
    }

    /// A note's start and length in beats. `b0` is where the text puts its start in the clip,
    /// `total` the clip's length; the note ends by the clip end. The start can reach `total`.
    pub fn place(&self, meter: &Meter, cells: &[usize], n: &Note, b0: f64, total: f64) -> (f64, f64) {
        let len = n.len as f64 / TICKS_PER_BEAT as f64;
        if self.swing == 50.0 {
            return (b0, len.min(total - b0));
        }
        let start = b0 + self.delay(meter, cells, n.start);
        let end = if b0 + len >= total { total } else { (b0 + len + self.delay(meter, cells, n.start + n.len)).min(total) };
        (start, end - start)
    }

    /// A note's velocity after its step's accent, 1 to 127.
    pub fn velocity(&self, meter: &Meter, cells: &[usize], n: &Note) -> u8 {
        if self.accent.is_empty() {
            return n.vel;
        }
        let k = Self::step_at(meter, cells, n.start).map_or(0, |x| x.1) as usize;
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


/// Ticks from the start of a note text -> `bar:beat` (1:1 is its start), on 4/4 bars.
pub fn at_text(t: i64) -> String {
    at_text_on(&Meter::common(), t)
}

/// Ticks from the start of a clip -> `bar:beat` on the clip's bars (1:1 is its start).
pub fn at_text_on(meter: &Meter, t: i64) -> String {
    let (k, in_bar) = if t < 0 { (t.div_euclid(TICKS_PER_BAR), t.rem_euclid(TICKS_PER_BAR)) } else { meter.bar_at(t) };
    let beat = 1.0 + in_bar as f64 / TICKS_PER_BEAT as f64;
    format!("{}:{}", k + 1, py::g(py::round(beat, 4)))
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

/// `F#2 at 1:3, B2 at 2:1 (+3 more)` for `outside`'s list, on 4/4 bars.
pub fn outside_text(found: &[(i64, i64)]) -> String {
    outside_text_on(&Meter::common(), found)
}

/// `outside_text` on the clip's bars.
pub fn outside_text_on(meter: &Meter, found: &[(i64, i64)]) -> String {
    let mut bits: Vec<String> = found.iter().take(OUTSIDE_SHOWN).map(|(t, m)| format!("{} at {}", midi_name(*m), at_text_on(meter, *t))).collect();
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
/// the text or key does not read): `outside C minor: F#2 at 1:3, B2 at 2:1`. On 4/4 bars.
pub fn outside_line(text: &str, key_text: &str, octave: i64) -> Option<String> {
    outside_line_on(text, &Meter::common(), key_text, octave)
}

/// `outside_line` with the text on the clip's bars.
pub fn outside_line_on(text: &str, meter: &Meter, key_text: &str, octave: i64) -> Option<String> {
    let key = Key::parse(key_text).ok()?;
    let r = parse_on(text, meter, Fit::Loaded).ok()?;
    let found = outside(&r.notes, &key, octave);
    (!found.is_empty()).then(|| format!("outside {key_text}: {}", outside_text_on(meter, &found)))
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

/// Notes -> note text of `bars` 4/4 bars (`write_on`).
pub fn write(bars: i64, notes: &[Note]) -> String {
    write_on(&Meter::common(), bars, notes, &[])
}

/// Notes -> note text of `bars` bars of the clip (`meter`). The notes go into as few voices as can
/// hold them without overlaps, in the order given (sort them low to high first, so the lowest line
/// is voice 1); a slide note goes in the voice whose last note ends nearest before it. Each bar
/// takes the fewest steps that keep every note in place and divide the bar. Notes past the end are
/// cut at it.
///
/// Where `floors` (one a bar, repeating) is not empty, each bar keeps a step count that its floor
/// divides, if the bar's length allows one. A clip with swing or accents keeps its steps this way:
/// they count the bar's steps.
pub fn write_on(meter: &Meter, bars: i64, notes: &[Note], floors: &[usize]) -> String {
    let bars = bars.max(1);
    let starts: Vec<i64> = (0..=bars).map(|b| meter.start(b)).collect();
    let total = starts[bars as usize];
    let mut order: Vec<&Note> = notes.iter().filter(|n| n.start >= 0 && n.start < total && n.len > 0).collect();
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
    let mut bar_start = vec![false; total as usize];
    for s in &starts[..bars as usize] {
        bar_start[*s as usize] = true;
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
                None if resting && bar_start[j] => *t = Some("-".into()),
                None => {}
            }
        }
        let mut texts = vec![];
        for b in 0..bars as usize {
            let chunk = &toks[starts[b] as usize..starts[b + 1] as usize];
            let len = chunk.len();
            let floor = if floors.is_empty() { 1 } else { floors[b % floors.len()].max(1) };
            let floor = if len % floor == 0 { floor } else { 1 };
            for k in steps_for(len as i64).into_iter().filter(|k| k % floor == 0) {
                let g = len / k;
                if chunk.iter().enumerate().all(|(j, t)| j % g == 0 || t.is_none()) {
                    let steps: Vec<&str> = chunk.iter().step_by(g).map(|t| t.as_deref().unwrap_or(".")).collect();
                    texts.push(steps.join(" "));
                    break;
                }
            }
        }
        out.push(texts.join(" | "));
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
    bar_texts(text).iter().all(|b| {
        let t = py::split(b);
        theory::TOKENS_PER_BAR.contains(&t.len()) && t.iter().all(|x| *x == "." || *x == "-" || r.is_match(x))
    })
}

/// The notes a clip plays from tick `from` for `len` ticks, as notes from `from`: the text
/// repeated, each pass on the bars it lands on (`Text::played`). The text must read.
pub fn played(text: &str, meter: &Meter, from: i64, len: i64) -> Result<Vec<Note>, String> {
    Ok(Text::read(text)?.played(meter, from, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> Key {
        Key::parse(k).unwrap()
    }

    /// The meter of a clip that starts at song bar `first` in a song with these signatures.
    fn song(first: i64, marks: &[(i64, i64, i64)]) -> Meter {
        Meter::new(first, marks.to_vec())
    }

    fn spans(notes: &[Note]) -> Vec<(i64, i64)> {
        notes.iter().map(|n| (n.start, n.len)).collect()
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
        assert_eq!(
            parse("1 2 3 4 5").unwrap_err(),
            "bar 1 has 5 steps, 1 fewer than 6; a 4/4 bar takes 1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96 or 192 steps. The bar: 1 2 3 4 5"
        );
        assert_eq!(parse("1 x").unwrap_err(), bad_token("x"));
        assert!(parse("0").unwrap_err().contains("scale degrees start at 1"));
        assert_eq!(parse(" ").unwrap_err(), "note text is empty");
        // the step counts of a 4/4 bar are the old list
        assert_eq!(steps_for(TICKS_PER_BAR), NOTE_STEPS);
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
        // in 3/4 the second bar starts 3 beats in
        let m = song(1, &[(1, 3, 4)]);
        assert_eq!(outside_line_on("1 b2 b3 | n3 . .", &m, "C minor", 2).unwrap(), "outside C minor: C#2 at 1:2, E2 at 2:1");
        assert_eq!(at_text_on(&m, 144 + 72), "2:2.5");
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
    fn three_four() {
        let m = song(1, &[(1, 3, 4)]);
        assert_eq!(steps_for(144), [1, 2, 3, 4, 6, 8, 9, 12, 16, 18, 24, 36, 48, 72, 144]);
        let r = parse_on("1 2 3 | 4 . 5 . 6 .", &m, Fit::Exact).unwrap();
        assert_eq!(spans(&r.notes), [(0, 48), (48, 48), (96, 48), (144, 48), (192, 48), (240, 48)]);
        assert!(parse_on("1 2 3 4 5 6 7 8 9", &m, Fit::Exact).is_ok());
        assert_eq!(
            parse_on("1 | 1 2 3 4 5", &m, Fit::Exact).unwrap_err(),
            "bar 2 has 5 steps, 1 fewer than 6; it lands on bar 2, which is 3/4 and takes 1, 2, 3, 4, 6, 8, 9, 12, 16, 18, 24, 36, 48, 72 or 144 steps. The bar: 1 2 3 4 5"
        );
        // 32 steps don't divide a 3/4 bar: refused when written, loaded from an old save
        let old = format!("1 {}", vec!["2"; 31].join(" "));
        assert!(parse_on(&old, &m, Fit::Exact).unwrap_err().starts_with("bar 1 has 32 steps, 4 fewer than 36"));
        let r = parse_on(&old, &m, Fit::Loaded).unwrap();
        assert_eq!(r.notes.len(), 32);
        // each step starts on the nearest tick: 144 / 32 = 4.5 ticks a step
        assert_eq!(spans(&r.notes[..3]), [(0, 5), (5, 4), (9, 5)]);
        assert_eq!(r.notes.iter().map(|n| n.len).sum::<i64>(), 144);
        // written back, it takes a count that divides the bar: the rounded steps need all 144
        let w = write_on(&m, 1, &r.notes, &[]);
        assert_eq!(w.split(' ').count(), 144);
        assert!(parse_on(&w, &m, Fit::Exact).is_ok());
        assert_eq!(write_on(&m, 2, &parse_on("1 2 3 | 4 . 5 . 6 .", &m, Fit::Exact).unwrap().notes, &[]), "1 2 3 | 4 5 6");
    }

    #[test]
    fn five_four_and_seven_eight() {
        let m = song(3, &[(3, 5, 4)]);
        assert_eq!(steps_for(240), [1, 2, 3, 4, 5, 6, 8, 10, 12, 15, 16, 20, 24, 30, 40, 48, 60, 80, 120, 240]);
        let r = parse_on("1 2 3 4 5", &m, Fit::Exact).unwrap();
        assert_eq!(spans(&r.notes), [(0, 48), (48, 48), (96, 48), (144, 48), (192, 48)]);
        let r = parse_on("1 . 2 . 3 . 4 . 5 .", &m, Fit::Exact).unwrap();
        assert_eq!(spans(&r.notes), [(0, 48), (48, 48), (96, 48), (144, 48), (192, 48)]);
        assert_eq!(write_on(&m, 1, &r.notes, &[]), "1 2 3 4 5");
        assert_eq!(write_on(&m, 1, &r.notes, &[10]), "1 . 2 . 3 . 4 . 5 .");
        assert!(parse_on("1 2 3 4 5 6 7", &m, Fit::Exact).unwrap_err().contains("it lands on bar 3, which is 5/4"));
        let m = song(1, &[(1, 7, 8)]);
        assert_eq!(steps_for(168), [1, 2, 3, 4, 6, 7, 8, 12, 14, 21, 24, 28, 42, 56, 84, 168]);
        let r = parse_on("1 . 2 . 3 . 4", &m, Fit::Exact).unwrap();
        assert_eq!(spans(&r.notes), [(0, 48), (48, 48), (96, 48), (144, 24)]);
        assert_eq!(write_on(&m, 1, &r.notes, &[]), "1 . 2 . 3 . 4");
        assert!(parse_on("1 2 3 4 5 6 7 8 9 10 11 12 13 14", &m, Fit::Exact).is_ok());
        assert!(parse_on("1 2 3 4 5", &m, Fit::Exact).is_err());
    }

    #[test]
    fn a_change_in_the_middle_and_repeats() {
        // the clip starts at bar 3; bar 4 turns to 3/4 and bar 6 back to 4/4
        let m = song(3, &[(4, 3, 4), (6, 4, 4)]);
        assert_eq!((0..5).map(|k| m.len(k)).collect::<Vec<_>>(), [192, 144, 144, 192, 192]);
        assert_eq!((0..5).map(|k| m.start(k)).collect::<Vec<_>>(), [0, 192, 336, 480, 672]);
        assert_eq!(m.bar_at(335), (1, 143));
        assert_eq!(m.bar_at(336), (2, 0));
        assert_eq!(m.bar_at(700), (4, 28));
        assert_eq!(m.bars_for(337), 3);
        // two bars of text over five bars: each pass follows the bars it lands on
        let t = Text::read("1 . 2 . | 3 . 4 .").unwrap();
        t.fit(&m, 5, Fit::Exact).unwrap();
        let got: Vec<(i64, i64, i64)> = t.played(&m, 0, 864).iter().map(|n| (n.start, n.len, n.pitch.degree)).collect();
        assert_eq!(
            got,
            [(0, 96, 1), (96, 96, 2), (192, 72, 3), (264, 72, 4), (336, 72, 1), (408, 72, 2), (480, 96, 3), (576, 96, 4), (672, 96, 1), (768, 96, 2)]
        );
        // a window in the middle starts at its own tick 0; a note cut at its start does not slide
        let t = Text::read("~1 . 2 . | 3 . 4 .").unwrap();
        let got: Vec<(i64, i64, bool)> = t.played(&m, 300, 100).iter().map(|n| (n.start, n.len, n.slide)).collect();
        assert_eq!(got, [(0, 36, false), (36, 64, true)]);
        // a text whose second pass doesn't fit names the song bar it lands on, old save or not
        let t = Text::read("1 | 1 2 3 4 5 6 7 8 9").unwrap();
        let e = "bar 2 has 9 steps, 1 more than 8; it lands on bar 6, which is 4/4 and takes 1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96 or 192 steps. The bar: 1 2 3 4 5 6 7 8 9";
        assert_eq!(t.fit(&m, 4, Fit::Exact).unwrap_err(), e);
        assert_eq!(t.fit(&m, 4, Fit::Loaded).unwrap_err(), e);
        t.fit(&m, 3, Fit::Exact).unwrap();
        // writing follows the bars too
        let r = Text::read("1 . 2 . | 3 . 4 . | 1 . 2 . | 3 . 4 . | 1 . 2 .").unwrap().roll(&m);
        assert_eq!(write_on(&m, 5, &r.notes, &[]), "1 2 | 3 4 | 1 2 | 3 4 | 1 2");
        // the same meter seen from bar 2 of the clip
        assert_eq!(m.from_bar(1).len(0), 144);
        assert_eq!(m.from_bar(1).start(2), 288);
    }

    #[test]
    fn four_four_unchanged() {
        // a 4/4 song meter is the plain one, to the tick
        let m = song(5, &[(1, 4, 4)]);
        for t in ["1 . 2 . | 3 4 5 6 7 8", "1 2 3 | 1 . . . . . . . . . . . 2 . . . . . . . . . . ."] {
            assert_eq!(parse_on(t, &m, Fit::Exact).unwrap(), parse(t).unwrap());
            let tx = Text::read(t).unwrap();
            assert_eq!(tx.played(&m, 0, 192 * 7), tx.played(&Meter::common(), 0, 192 * 7));
        }
        assert_eq!(m.start(3), 576);
        assert_eq!(m.bar_at(1000), (5, 40));
        // a song with no signatures at all is the plain meter
        assert!(song(1, &[]).is_common());
        assert!(!song(1, &[(2, 3, 4)]).is_common());
    }

    #[test]
    fn feel_follows_the_bars() {
        let m = song(1, &[(2, 3, 4)]);
        let cells = [4, 6];
        let feel = Feel { swing: 75.0, accent: vec![1.0, 0.5] };
        // bar 1 is 4/4 with 4 steps (48 ticks), bar 2 is 3/4 with 6 steps (24 ticks)
        assert_eq!(feel.delay(&m, &cells, 48), 0.5);
        assert_eq!(feel.delay(&m, &cells, 192 + 24), 0.25);
        assert_eq!(feel.delay(&m, &cells, 192 + 48), 0.0);
        // the third bar is 3/4 too and plays the text's first bar again: 4 steps of 36 ticks
        assert_eq!(feel.delay(&m, &cells, 336 + 36), 0.375);
        let n = Note::plain(336 + 36, 36, key("C major").spell(60, 4));
        assert_eq!(feel.velocity(&m, &cells, &n), 64);
    }

    #[test]
    fn played_matches_the_old_unroll() {
        let r = Text::read("1 . 2 . | 3 . . .").unwrap();
        // from beat 1 of the first bar for 2 bars: 1 is cut, then 2, 3, then the text again
        let got: Vec<(i64, i64, i64)> = r.played(&Meter::common(), 48, 384).iter().map(|n| (n.start, n.len, n.pitch.degree)).collect();
        assert_eq!(got, [(0, 48, 1), (48, 96, 2), (144, 192, 3), (336, 48, 1)]);
        assert!(is_plain("1 . . - | 1 . 5, ."));
        assert!(!is_plain("1v90 . . -"));
        assert!(!is_plain("1 ; 3"));
    }
}
