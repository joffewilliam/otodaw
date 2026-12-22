//! Chords: reading chord names and Roman numerals, writing them out as voices that move
//! smoothly, naming the chord the tracks of a song play together, and finding notes of two
//! tracks that rub against each other.
//!
//! A chord is a root and the semitones above it. `parse` reads `Am7`, `F#m7b5`, `C/G` or, against
//! a key, `ii7`, `bVII`, `V7/ii`. `voicing` picks the notes for a row of chords. `read` gathers
//! what the pitched tracks play, and `heard` names the chord of each half bar.

use crate::roll::{self, Key, Meter, Note, TICKS_PER_BEAT};
use crate::song::{Clip, Song};
use crate::theory::{self, NOTE_NAMES};
use crate::timing::Timing;
use engine::song_sound::{Finding, Tier};
use std::collections::{BTreeMap, BTreeSet};

const FLAT_NAMES: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];
const NUMERALS: [&str; 7] = ["I", "II", "III", "IV", "V", "VI", "VII"];
const MAJOR: [i64; 7] = [0, 2, 4, 5, 7, 9, 11];
const MINOR: [i64; 7] = [0, 2, 3, 5, 7, 8, 10];

// ---------------------------------------------------------------- chords
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chord {
    /// As it was written, or as `heard` names it.
    pub name: String,
    /// Pitch class of the root, C = 0.
    pub root: i64,
    /// Semitones above the root, low to high; a 9th is 14.
    pub tones: Vec<i64>,
    /// The pitch class that has to be the lowest note, when the name gives one (`C/G`).
    pub bass: Option<i64>,
}

impl Chord {
    pub fn pcs(&self) -> Vec<i64> {
        let mut v: Vec<i64> = self.tones.iter().map(|t| (self.root + t).rem_euclid(12)).collect();
        if let Some(b) = self.bass.filter(|b| !v.contains(b)) {
            v.push(b);
        }
        v
    }

    fn has(&self, semis: i64) -> bool {
        self.tones.contains(&semis)
    }

    fn minor(&self) -> bool {
        self.has(3) && !self.has(4)
    }
}

/// Whether the key is written with flats (F major, D minor, Eb anything).
pub fn uses_flats(key: &str) -> bool {
    let Ok((root, mode)) = theory::parse_key(key) else { return false };
    if root.contains('b') {
        return true;
    }
    if root.contains('#') {
        return false;
    }
    let minor = theory::scale(&mode).is_some_and(|s| s.contains(&3) && !s.contains(&4));
    if minor { ["D", "G", "C", "F"].contains(&root.as_str()) } else { root == "F" }
}

pub fn pc_name(pc: i64, flats: bool) -> &'static str {
    let i = pc.rem_euclid(12) as usize;
    if flats { FLAT_NAMES[i] } else { NOTE_NAMES[i] }
}

/// A MIDI note's name with the key's sharps or flats.
pub fn note_name(midi: i64, flats: bool) -> String {
    format!("{}{}", pc_name(midi, flats), midi.div_euclid(12) - 1)
}

/// `F#...` -> (6, the rest).
fn read_pc(s: &str) -> Option<(i64, &str)> {
    let base = match s.chars().next()? {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = &s[1..];
    Some(match rest.chars().next() {
        Some('#') => ((base + 1) % 12, &rest[1..]),
        Some('b') => ((base + 11) % 12, &rest[1..]),
        _ => (base, rest),
    })
}

/// The seven steps the numerals count on: the key's own scale, or the major or minor scale under
/// a scale with another number of notes.
fn degrees(key: &Key) -> [i64; 7] {
    match <[i64; 7]>::try_from(key.steps.as_slice()) {
        Ok(s) => s,
        Err(_) if key.steps.contains(&4) => MAJOR,
        Err(_) => MINOR,
    }
}

/// `bVII7` -> (semitones above the key's root, written small, the rest). A numeral with b, # or n
/// counts from the major scale, as a note token does; a plain one is a step of the key's scale.
fn read_numeral<'a>(s: &'a str, steps: &[i64; 7]) -> Option<(i64, bool, &'a str)> {
    let (alter, body) = match s.chars().next()? {
        'b' => (Some(-1), &s[1..]),
        '#' => (Some(1), &s[1..]),
        'n' => (Some(0), &s[1..]),
        _ => (None, s),
    };
    // the longest numeral first: VII before VI before V
    let (k, small, len) = [6usize, 2, 5, 3, 1, 4, 0].iter().find_map(|k| {
        let n = NUMERALS[*k];
        let low = n.to_lowercase();
        if body.starts_with(n) {
            Some((*k, false, n.len()))
        } else if body.starts_with(&low) {
            Some((*k, true, n.len()))
        } else {
            None
        }
    })?;
    let rest = &body[len..];
    let semis = match alter {
        Some(a) => MAJOR[k] + a,
        // the diminished chord on 7 in a minor key stands on the raised 7th
        None if k == 6 && small && steps[6] == 10 && ["o", "°", "dim", "ø"].iter().any(|d| rest.starts_with(d)) => 11,
        None => steps[k],
    };
    Some((semis, small, rest))
}

/// The tones of a chord's quality text (`m7b5`, `maj9`, `7sus4`, ``). `minor`: a small numeral.
fn quality(text: &str, minor: bool) -> Result<Vec<i64>, String> {
    let clean: String = text.chars().filter(|c| !"(), ".contains(*c)).collect();
    let mut s = clean.as_str();
    let mut third = Some(if minor { 3 } else { 4 });
    let mut fifth = Some(7);
    let mut seventh: Option<i64> = None;
    let (mut maj, mut dim) = (false, false);
    let mut more: BTreeSet<i64> = BTreeSet::new();
    let mut first = true;
    while !s.is_empty() {
        let mut take = |p: &str| -> bool {
            let hit = s.starts_with(p);
            if hit {
                s = &s[p.len()..];
            }
            hit
        };
        if take("maj") || take("Maj") || take("M") {
            maj = true;
        } else if take("Δ") {
            seventh = Some(11);
            maj = true;
        } else if first && (take("min") || take("m") || take("-")) {
            third = Some(3);
        } else if first && (take("dim") || take("°") || take("o")) {
            (third, fifth, dim) = (Some(3), Some(6), true);
        } else if first && take("ø") {
            (third, fifth, seventh) = (Some(3), Some(6), Some(10));
        } else if first && (take("aug") || take("+")) {
            fifth = Some(8);
        } else if take("alt") {
            (third, fifth, seventh) = (Some(4), None, Some(10));
            more.extend([13, 15, 20]);
        } else if take("sus2") {
            third = None;
            more.insert(2);
        } else if take("sus4") || take("sus") {
            third = None;
            more.insert(5);
        } else if take("no3") {
            third = None;
        } else if take("no5") {
            fifth = None;
        } else if take("addb9") {
            more.insert(13);
        } else if take("add#11") {
            more.insert(18);
        } else if take("add9") || take("add2") {
            more.insert(14);
        } else if take("add11") || take("add4") {
            more.insert(17);
        } else if take("add13") || take("add6") {
            more.insert(21);
        } else if take("b5") {
            fifth = Some(6);
        } else if take("#5") {
            fifth = Some(8);
        } else if take("b9") {
            more.remove(&14);
            more.insert(13);
        } else if take("#9") {
            more.remove(&14);
            more.insert(15);
        } else if take("#11") {
            more.remove(&17);
            more.insert(18);
        } else if take("b13") {
            more.remove(&21);
            more.insert(20);
        } else if take("6/9") || take("69") {
            more.extend([9, 14]);
        } else if take("13") {
            seventh = Some(if maj { 11 } else { 10 });
            more.extend([14, 21]);
        } else if take("11") {
            seventh = Some(if maj { 11 } else { 10 });
            more.extend([14, 17]);
            // the 11th rubs against a major 3rd, so an 11 chord leaves the 3rd out
            if third == Some(4) {
                third = None;
            }
        } else if take("9") {
            seventh = Some(if maj { 11 } else { 10 });
            more.insert(14);
        } else if take("7") {
            seventh = Some(if maj { 11 } else if dim { 9 } else { seventh.unwrap_or(10) });
        } else if take("6") {
            more.insert(9);
        } else if first && s == "5" {
            s = "";
            third = None;
        } else {
            return Err(format!("can't read '{s}'"));
        }
        first = false;
    }
    let mut tones: BTreeSet<i64> = more;
    tones.insert(0);
    tones.extend(third.into_iter().chain(fifth).chain(seventh));
    Ok(tones.into_iter().collect())
}

pub const CHORD_FORMS: &str = "write a chord name (Am7, F#m7b5, Bbmaj9, E7#9, Dsus4, G5, C/E) or a numeral of the key (i, bVII, V7/iv, iio7, IV/3)";

/// One chord name or numeral. Numerals are read against `key`.
pub fn parse(text: &str, key: &Key) -> Result<Chord, String> {
    let fail = |why: &str| format!("chord '{text}': {why}; {CHORD_FORMS}");
    // 6/9 holds a slash that is not a bass note
    let guarded = text.replace("6/9", "69");
    let (head, under) = match guarded.rsplit_once('/') {
        Some((h, u)) => (h, Some(u)),
        None => (guarded.as_str(), None),
    };
    let steps = degrees(key);
    let (mut root, tones);
    let numeral = match read_pc(head) {
        Some((pc, rest)) => {
            root = pc;
            tones = quality(rest, false).map_err(|e| fail(&e))?;
            false
        }
        None => {
            let (semis, small, rest) = read_numeral(head, &steps).ok_or_else(|| fail("it has no root"))?;
            root = (key.root + semis).rem_euclid(12);
            tones = quality(rest, small).map_err(|e| fail(&e))?;
            true
        }
    };
    let mut bass = None;
    if let Some(u) = under {
        if let Some((pc, "")) = read_pc(u) {
            bass = Some(pc);
        } else if let Some(n) = u.parse::<i64>().ok().filter(|n| [1, 3, 5, 7].contains(n)) {
            let of: &[i64] = match n {
                1 => &[0],
                3 => &[3, 4],
                5 => &[6, 7, 8],
                _ => &[9, 10, 11],
            };
            let t = tones.iter().find(|t| of.contains(t)).ok_or_else(|| fail(&format!("it has no {n} to put in the bass")))?;
            bass = Some((root + t).rem_euclid(12));
        } else if let Some((semis, small, "")) = read_numeral(u, &steps).filter(|_| numeral) {
            // V7/ii: the 5 chord of the key of ii
            let home = if small { MINOR } else { MAJOR };
            let (own, ..) = read_numeral(head, &home).ok_or_else(|| fail("it has no root"))?;
            root = (key.root + semis + own).rem_euclid(12);
        } else {
            return Err(fail(&format!("'{u}' after the slash is not a note, a 3, 5 or 7, or a numeral")));
        }
    }
    Ok(Chord { name: text.to_string(), root, tones, bass })
}

/// The chord by its letter: `Ebmaj7` for a chord written as `III` and a 7th.
pub fn letter_name(c: &Chord, flats: bool) -> String {
    format!("{}{}{}", pc_name(c.root, flats), suffix_of(&c.tones), c.bass.filter(|b| *b != c.root).map(|b| format!("/{}", pc_name(b, flats))).unwrap_or_default())
}

/// Whether a chord's text starts with a note letter, not a numeral.
pub fn by_letter(text: &str) -> bool {
    read_pc(text).is_some()
}

/// The chord as a numeral of the key: `i7`, `bVII`, `V7`.
pub fn numeral(c: &Chord, key: &Key) -> String {
    let steps = degrees(key);
    let semis = (c.root - key.root).rem_euclid(12);
    let small = c.minor();
    let suffix = suffix_of(&c.tones);
    let dim = suffix.starts_with("dim") || suffix == "m7b5";
    let (mark, k) = match steps.iter().position(|s| *s == semis) {
        Some(k) => ("", k),
        None if semis == 11 && dim => ("", 6),
        None => match semis {
            1 => ("b", 1),
            3 => ("b", 2),
            6 => ("#", 3),
            8 => ("b", 5),
            10 => ("b", 6),
            _ => ("n", MAJOR.iter().position(|s| *s == semis).unwrap_or(0)),
        },
    };
    let n = if small { NUMERALS[k].to_lowercase() } else { NUMERALS[k].to_string() };
    let tail = match suffix {
        "m7b5" => "ø7",
        "dim" => "o",
        "dim7" => "o7",
        s if small => s.strip_prefix('m').unwrap_or(s),
        s => s,
    };
    let over = c.bass.filter(|b| *b != c.root).and_then(|b| {
        let t = (b - c.root).rem_euclid(12);
        match t {
            3 | 4 => Some("/3"),
            6..=8 => Some("/5"),
            9..=11 => Some("/7"),
            _ => None,
        }
    });
    format!("{mark}{n}{tail}{}", over.unwrap_or(""))
}

/// Chord kinds `heard` can name, the plain ones first.
const KINDS: [(&str, &[i64]); 25] = [
    ("", &[0, 4, 7]),
    ("m", &[0, 3, 7]),
    ("5", &[0, 7]),
    ("7", &[0, 4, 7, 10]),
    ("m7", &[0, 3, 7, 10]),
    ("maj7", &[0, 4, 7, 11]),
    ("sus4", &[0, 5, 7]),
    ("sus2", &[0, 2, 7]),
    ("dim", &[0, 3, 6]),
    ("aug", &[0, 4, 8]),
    ("m7b5", &[0, 3, 6, 10]),
    ("dim7", &[0, 3, 6, 9]),
    ("6", &[0, 4, 7, 9]),
    ("m6", &[0, 3, 7, 9]),
    ("add9", &[0, 4, 7, 14]),
    ("madd9", &[0, 3, 7, 14]),
    ("9", &[0, 4, 7, 10, 14]),
    ("m9", &[0, 3, 7, 10, 14]),
    ("maj9", &[0, 4, 7, 11, 14]),
    ("7sus4", &[0, 5, 7, 10]),
    ("7b9", &[0, 4, 7, 10, 13]),
    ("7#9", &[0, 4, 7, 10, 15]),
    ("mmaj7", &[0, 3, 7, 11]),
    ("m11", &[0, 3, 7, 10, 14, 17]),
    ("maj7#11", &[0, 4, 7, 11, 18]),
];

fn suffix_of(tones: &[i64]) -> &'static str {
    let set = |t: &[i64]| t.iter().map(|x| x.rem_euclid(12)).collect::<BTreeSet<i64>>();
    let own = set(tones);
    // the same tones, else the richest kind that is wholly inside them
    KINDS
        .iter()
        .find(|(_, t)| set(t) == own)
        .or_else(|| KINDS.iter().filter(|(_, t)| set(t).is_subset(&own)).max_by_key(|(_, t)| t.len()))
        .map_or("", |(n, _)| *n)
}

/// A lowest note up to this one (B2) counts as the bass of the chord.
const DEEP: i64 = 47;

/// The chord that sounds, from how strongly each pitch class sounds and the lowest note (MIDI).
/// None for fewer than two pitch classes.
pub fn identify(weight: &[f64; 12], low: i64, flats: bool) -> Option<Chord> {
    // a low lowest note says what the root is; a pad with no bass under it may be any inversion
    let (bass, deep) = (low.rem_euclid(12), low <= DEEP);
    let all: f64 = weight.iter().sum();
    // a short passing note is not part of the chord
    let on: Vec<usize> = (0..12).filter(|p| all > 0.0 && weight[*p] / all >= 0.06).collect();
    if on.len() < 2 {
        return None;
    }
    let mut best: Option<(f64, i64, usize)> = None;
    for root in on.iter().map(|p| *p as i64) {
        for (k, (_, tones)) in KINDS.iter().enumerate() {
            let pcs: Vec<usize> = tones.iter().map(|t| (root + t).rem_euclid(12) as usize).collect();
            let inside: f64 = pcs.iter().map(|p| weight[*p]).sum::<f64>() / all;
            let missing = tones.iter().zip(&pcs).filter(|(_, p)| !on.contains(p)).map(|(t, _)| if [6, 7, 8].contains(t) { 0.12 } else { 0.3 }).sum::<f64>();
            let score = inside - missing + if root != bass { 0.0 } else if deep { 0.18 } else { 0.005 } - 0.012 * tones.len() as f64 - 0.001 * k as f64;
            if best.is_none_or(|(s, ..)| score > s + 1e-9) {
                best = Some((score, root, k));
            }
        }
    }
    let (_, root, k) = best?;
    let (suffix, tones) = KINDS[k];
    let slash = (deep && bass != root && tones.iter().any(|t| (root + t).rem_euclid(12) == bass)).then_some(bass);
    let name = format!("{}{suffix}{}", pc_name(root, flats), slash.map(|b| format!("/{}", pc_name(b, flats))).unwrap_or_default());
    Some(Chord { name, root, tones: tones.to_vec(), bass: slash })
}

// ---------------------------------------------------------------- chord text
/// One chord of a chord text: ticks from the start of the clip, and None for silence.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub start: i64,
    pub len: i64,
    pub chord: Option<Chord>,
}

/// `Am7 | F . . G | -` over the clip's bars: bars between `|`, the chords of a bar share it
/// evenly, `.` holds the chord before it and `-` is silence. A text shorter than the clip repeats.
/// `key_at` gives the key of a bar of the clip (0 is the first).
pub fn read_changes(text: &str, meter: &Meter, bars: i64, key_at: &dyn Fn(i64) -> Result<Key, String>) -> Result<Vec<Change>, String> {
    let rows: Vec<Vec<&str>> = text.trim().trim_matches('|').split('|').map(|b| b.split_whitespace().collect()).collect();
    if rows.iter().any(|r| r.is_empty()) {
        return Err("a bar of the chords is empty: write - for a silent bar and . to hold the chord before it".into());
    }
    if rows.len() as i64 > bars {
        return Err(format!("the chords are {} bars and the clip is {bars}", rows.len()));
    }
    let mut out: Vec<Change> = vec![];
    for bar in 0..bars {
        let row = &rows[(bar % rows.len() as i64) as usize];
        let (len, n) = (meter.len(bar), row.len() as i64);
        if len % n != 0 {
            return Err(format!("bar {}: {n} chords don't share a bar of {} beats evenly; hold one with .", bar + 1, len as f64 / TICKS_PER_BEAT as f64));
        }
        let key = key_at(bar)?;
        for (i, tok) in row.iter().enumerate() {
            let (start, step) = (meter.start(bar) + i as i64 * (len / n), len / n);
            match *tok {
                "." => match out.last_mut() {
                    Some(c) => c.len += step,
                    None => return Err("the chords start with '.', which has no chord to hold".into()),
                },
                "-" => out.push(Change { start, len: step, chord: None }),
                t => out.push(Change { start, len: step, chord: Some(parse(t, &key)?) }),
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- voicing
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// All voices within about an octave.
    Close,
    /// Spread over more than an octave, wide at the bottom.
    Open,
    /// Close, with the root (or the slash note) always lowest.
    Root,
    /// Root, 3rd and 7th.
    Shell,
    /// Root and 5th.
    Power,
}

pub const STYLES: [(&str, Style); 5] = [("close", Style::Close), ("open", Style::Open), ("root", Style::Root), ("shell", Style::Shell), ("power", Style::Power)];

/// The pitch classes to give `n` voices, as semitones above the root: all the tones when they
/// fit, without the 5th and then the root when they don't, doubled when voices are left.
fn shares(c: &Chord, n: usize, style: Style) -> Vec<Vec<i64>> {
    let pick = |of: &[i64]| c.tones.iter().find(|t| of.contains(t)).copied();
    let fifth = pick(&[6, 7, 8]);
    match style {
        Style::Power => {
            // a slash note goes under the root and its 5th
            let under = c.bass.map(|b| (b - c.root).rem_euclid(12)).filter(|b| ![0, 7].contains(b));
            let mut v: Vec<i64> = under.into_iter().collect();
            v.extend([0, fifth.unwrap_or(7)].into_iter().cycle().take(n - v.len()));
            return vec![v];
        }
        Style::Shell => {
            let third = pick(&[3, 4]).or(pick(&[2, 5]));
            let top = pick(&[10, 11]).or(pick(&[9])).or(fifth);
            // a chord of two tones doubles its root
            let mut v: Vec<i64> = [Some(0), third.or(fifth), top].into_iter().flatten().collect();
            if v.len() < 3 || v[1] == v[2] {
                v = vec![0, v[1], 0];
            }
            return vec![v];
        }
        _ => {}
    }
    let mut own = c.tones.clone();
    // the slash note is a voice of its own when it is not in the chord
    let under = c.bass.map(|b| (b - c.root).rem_euclid(12)).filter(|b| !own.iter().any(|t| t.rem_euclid(12) == *b));
    own.extend(under);
    let keep = |t: &i64| Some(*t) != under;
    while own.len() > n {
        // a plain 5th says least, then the root (the bass has it), then the 9th under an 11th or 13th
        let drop = own.iter().position(|t| *t == 7 && keep(t)).or_else(|| own.iter().position(|t| *t == 0 && c.bass != Some(c.root) && style != Style::Root)).or_else(|| own.iter().position(|t| *t == 14)).unwrap_or(own.len() - 1);
        own.remove(drop);
    }
    let mut out = vec![own];
    while out[0].len() < n {
        let doubles: Vec<i64> = [Some(0), fifth.filter(|f| *f == 7), pick(&[3, 4])].into_iter().flatten().collect();
        out = out.into_iter().flat_map(|v| doubles.iter().map(move |d| [v.clone(), vec![*d]].concat())).collect();
    }
    for v in &mut out {
        v.sort();
    }
    out.sort();
    out.dedup();
    out
}

/// The lowest note an interval sounds clean on; closer intervals need to be higher.
fn clean_from(semis: i64) -> i64 {
    match semis {
        0 => 0,
        1 | 2 => 52,
        3 => 48,
        4 => 46,
        5 | 6 => 43,
        7..=11 => 34,
        _ => 0,
    }
}

fn standing_cost(v: &[i64], c: &Chord, centre: f64) -> f64 {
    let mut cost = 0.12 * (v.iter().sum::<i64>() as f64 / v.len() as f64 - centre).abs();
    for w in v.windows(2) {
        cost += 0.8 * (clean_from(w[1] - w[0]) - w[0]).max(0) as f64;
    }
    for i in 0..v.len() {
        for j in i + 1..v.len() {
            // a minor 9th is harsh, except the b9 over its own root
            if (v[j] - v[i]) % 12 == 1 && v[j] - v[i] > 12 && !((v[i] - c.root).rem_euclid(12) == 0 && c.has(13)) {
                cost += 6.0;
            }
        }
    }
    if v.len() > 1 && v[v.len() - 1] - v[v.len() - 2] == 1 {
        cost += 3.0;
    }
    for t in [3, 4, 9, 10, 11] {
        let n = v.iter().filter(|m| (**m - c.root).rem_euclid(12) == t).count();
        if n > 1 && c.has(t) {
            cost += (n - 1) as f64 * if t <= 4 { 1.5 } else { 4.0 };
        }
    }
    cost
}

/// The voicings of one chord, the best first. A chord with too few tones for a close voicing in
/// `n` voices (a power chord in four) may spread an octave wider.
fn stand(c: &Chord, n: usize, style: Style, lo: i64, hi: i64) -> Vec<Vec<i64>> {
    let v = stand_in(c, n, style, lo, hi, 0);
    if v.is_empty() { stand_in(c, n, style, lo, hi, 12) } else { v }
}

fn stand_in(c: &Chord, n: usize, style: Style, lo: i64, hi: i64, wider: i64) -> Vec<Vec<i64>> {
    let n = if style == Style::Shell { 3 } else { n };
    let centre = (lo + hi) as f64 / 2.0;
    let lowest = c.bass.or((style == Style::Root || style == Style::Power).then_some(c.root));
    let (min_span, max_span) = match (style, n) {
        (Style::Open, _) => (13, 31),
        (Style::Power, _) => (7, 24),
        (Style::Shell, _) => (4, 19),
        (_, 0..=4) => (0, 12 + if lowest.is_some() { 4 } else { 0 }),
        (_, 5) => (0, 19),
        _ => (0, 24),
    };
    let max_span = max_span + wider;
    fn grow(v: &mut Vec<i64>, left: &[i64], hi: i64, max_span: i64, open: bool, out: &mut BTreeSet<Vec<i64>>) {
        if left.is_empty() {
            out.insert(v.clone());
            return;
        }
        let last = *v.last().unwrap();
        for i in 0..left.len() {
            if left[..i].contains(&left[i]) {
                continue;
            }
            let mut rest = left.to_vec();
            let pc = rest.remove(i);
            let up = (pc - last).rem_euclid(12);
            let near = last + if up == 0 { 12 } else { up };
            for m in [near, near + 12].into_iter().take(if open && v.len() == 1 { 2 } else { 1 }) {
                if m <= hi && m - v[0] <= max_span {
                    v.push(m);
                    grow(v, &rest, hi, max_span, open, out);
                    v.pop();
                }
            }
        }
    }
    let mut out = BTreeSet::new();
    for share in shares(c, n, style) {
        let pcs: Vec<i64> = share.iter().map(|t| (c.root + t).rem_euclid(12)).collect();
        for (i, pc) in pcs.iter().enumerate() {
            if lowest.is_some_and(|b| b != *pc) {
                continue;
            }
            let mut rest = pcs.clone();
            rest.remove(i);
            let mut m = lo + (pc - lo).rem_euclid(12);
            while m <= hi {
                grow(&mut vec![m], &rest, hi, max_span, style == Style::Open, &mut out);
                m += 12;
            }
        }
    }
    let mut v: Vec<(f64, Vec<i64>)> = out
        .into_iter()
        .filter(|v| v[v.len() - 1] - v[0] >= min_span)
        .map(|v| (standing_cost(&v, c, centre), v))
        .collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    v.truncate(160);
    v.into_iter().map(|x| x.1).collect()
}

/// What it costs to go from one voicing to the next: how far the voices move, voices that move in
/// parallel 5ths or octaves, and tones that don't go where they pull.
fn move_cost(a: &[i64], ca: &Chord, b: &[i64], cb: &Chord, parallels: bool) -> f64 {
    let n = a.len().min(b.len());
    let mut cost = 0.0;
    let falls_a_fifth = (cb.root - ca.root).rem_euclid(12) == 5;
    for i in 0..n {
        let d = b[i] - a[i];
        cost += d.abs() as f64 + (d.abs() - 4).max(0) as f64;
        if falls_a_fifth {
            let t = (a[i] - ca.root).rem_euclid(12);
            if t == 10 && ca.has(10) && !(-2..=0).contains(&d) {
                cost += 2.5;
            }
            if t == 4 && ca.has(4) && !(0..=1).contains(&d) {
                cost += if i == n - 1 { 2.5 } else { 1.0 };
            }
        }
        if parallels && d != 0 {
            for j in i + 1..n {
                let (p, q) = (a[j] - a[i], b[j] - b[i]);
                if p == q && (p % 12 == 7 || p % 12 == 0) {
                    cost += 4.0;
                }
            }
        }
    }
    cost + 0.5 * (b[b.len() - 1] - a[a.len() - 1]).abs() as f64
}

/// The notes for a row of chords, low to high, chosen together so the voices move as little as
/// they can. An error names the chord that does not fit between `lo` and `hi`.
pub fn voicing(chords: &[&Chord], voices: usize, style: Style, lo: i64, hi: i64) -> Result<Vec<Vec<i64>>, String> {
    let centre = (lo + hi) as f64 / 2.0;
    let sets: Vec<Vec<Vec<i64>>> = chords
        .iter()
        .map(|c| {
            let v = stand(c, voices, style, lo, hi);
            if v.is_empty() { Err(format!("'{}' doesn't fit between {} and {} in {voices} voices: give a wider range=", c.name, roll::midi_name(lo), roll::midi_name(hi))) } else { Ok(v) }
        })
        .collect::<Result<_, _>>()?;
    let mut costs: Vec<f64> = vec![];
    let mut from: Vec<Vec<usize>> = vec![];
    for (i, set) in sets.iter().enumerate() {
        let mut next = vec![];
        let mut back = vec![];
        for v in set {
            let own = standing_cost(v, chords[i], centre);
            if i == 0 {
                next.push(own);
                back.push(0);
                continue;
            }
            let (k, c) = sets[i - 1]
                .iter()
                .enumerate()
                .map(|(k, p)| (k, costs[k] + move_cost(p, chords[i - 1], v, chords[i], style != Style::Power)))
                .min_by(|x, y| x.1.total_cmp(&y.1))
                .unwrap();
            next.push(own + c);
            back.push(k);
        }
        costs = next;
        from.push(back);
    }
    let Some(mut k) = (0..costs.len()).min_by(|a, b| costs[*a].total_cmp(&costs[*b])) else { return Ok(vec![]) };
    let mut out = vec![];
    for i in (0..sets.len()).rev() {
        out.push(sets[i][k].clone());
        k = from[i][k];
    }
    out.reverse();
    Ok(out)
}

/// One step of a rhythm: ticks from the start of the clip, its length, and its velocity (None:
/// the part's own).
#[derive(Clone, Debug, PartialEq)]
pub struct Strike {
    pub start: i64,
    pub len: i64,
    pub vel: Option<u8>,
}

/// `x . . x . . x -` over the clip's bars: x strikes the chord, `.` holds it, `-` is silence,
/// `xv70` sets how hard. Bars are between `|` and repeat.
pub fn read_rhythm(text: &str, meter: &Meter, bars: i64) -> Result<Vec<Strike>, String> {
    let rows: Vec<Vec<&str>> = text.trim().trim_matches('|').split('|').map(|b| b.split_whitespace().collect()).collect();
    let mut out: Vec<Strike> = vec![];
    let mut open = false;
    for bar in 0..bars {
        let row = &rows[(bar % rows.len() as i64) as usize];
        let (len, n) = (meter.len(bar), row.len() as i64);
        if n == 0 || len % n != 0 {
            return Err(format!("rhythm: {n} steps don't share a bar of {} beats evenly", len as f64 / TICKS_PER_BEAT as f64));
        }
        for (i, tok) in row.iter().enumerate() {
            let (start, step) = (meter.start(bar) + i as i64 * (len / n), len / n);
            match *tok {
                "." => {
                    if let Some(s) = out.last_mut().filter(|_| open) {
                        s.len += step;
                    }
                }
                "-" => open = false,
                t => {
                    let vel = match t.strip_prefix('x') {
                        Some("") => None,
                        Some(v) => Some(v.strip_prefix('v').and_then(|v| v.parse::<u8>().ok()).filter(|v| (1..=127).contains(v)).ok_or_else(|| format!("rhythm: '{t}' is not x, xv1 to xv127, '.' or '-'"))?),
                        None => return Err(format!("rhythm: '{t}' is not x, xv1 to xv127, '.' or '-'")),
                    };
                    out.push(Strike { start, len: step, vel });
                    open = true;
                }
            }
        }
    }
    Ok(out)
}

/// The notes of a chord part. Without a rhythm, a note that two chords in a row share is held.
/// With one, each strike plays the chord of its moment, and a chord that changes under a held
/// strike is struck where it changes. Strong beats and the top voice are a little louder.
pub fn write_part(changes: &[Change], voiced: &[Vec<i64>], rhythm: Option<&[Strike]>, vel: u8, meter: &Meter, key: &Key, octave: i64) -> Vec<Note> {
    let note = |start: i64, len: i64, midi: i64, vel: i64| {
        let mut n = Note::plain(start, len, key.spell(midi, octave));
        n.vel = vel.clamp(1, 127) as u8;
        n
    };
    let loud = |start: i64, base: i64, top: bool| {
        let (_, at) = meter.bar_at(start);
        base + if at == 0 { 4 } else if at % TICKS_PER_BEAT == 0 { 0 } else { -8 } + if top { 6 } else { 0 }
    };
    let mut sounding = voiced.iter();
    let rows: Vec<(&Change, Option<&Vec<i64>>)> = changes.iter().map(|c| (c, c.chord.as_ref().and_then(|_| sounding.next()))).collect();
    let mut out: Vec<Note> = vec![];
    if let Some(r) = rhythm {
        for s in r {
            for (c, v) in rows.iter().filter_map(|(c, v)| v.map(|v| (c, v))) {
                let (a, b) = (s.start.max(c.start), (s.start + s.len).min(c.start + c.len));
                if a < b {
                    for (i, m) in v.iter().enumerate() {
                        let top = i + 1 == v.len();
                        out.push(note(a, b - a, *m, s.vel.map_or_else(|| loud(a, vel as i64, top), |x| x as i64)));
                    }
                }
            }
        }
        return out;
    }
    let mut held: BTreeMap<i64, usize> = BTreeMap::new();
    for (c, v) in rows {
        let mut now = BTreeMap::new();
        for (i, m) in v.into_iter().flatten().enumerate() {
            let at = match held.get(m) {
                Some(at) => {
                    out[*at].len += c.len;
                    *at
                }
                None => {
                    out.push(note(c.start, c.len, *m, loud(c.start, vel as i64, v.is_some_and(|v| i + 1 == v.len()))));
                    out.len() - 1
                }
            };
            now.insert(*m, at);
        }
        held = now;
    }
    out
}

// ---------------------------------------------------------------- what a song plays
/// One note as the song plays it, in beats from the song start.
#[derive(Clone, Debug)]
pub struct Sung {
    pub track: usize,
    pub start: f64,
    pub end: f64,
    pub midi: i64,
    pub vel: u8,
    /// Beats the track's swing plays it late. None when the voices of its text have different
    /// steps, so the step it is on can't be told here.
    pub late: Option<f64>,
}

pub struct Heard {
    pub tracks: Vec<String>,
    /// Sorted by start.
    pub notes: Vec<Sung>,
    /// Tracks that play audio clips, which this can't read.
    pub audio: Vec<String>,
    pub timing: Timing,
}

/// Every note of the song's pitched tracks. None when the song's patterns don't read.
pub fn read(song: &Song) -> Option<Heard> {
    let flat = crate::pattern::flat(song).ok()?;
    let timing = flat.timing();
    let mut h = Heard { tracks: vec![], notes: vec![], audio: vec![], timing };
    for t in flat.tracks.iter().filter(|t| t.kind == "track" && !t.mute) {
        if !crate::render_check::plays_pitches(&flat, &t.name) || crate::quality::is_drum(&flat, &t.name) {
            continue;
        }
        let clips: Vec<&Clip> = flat.clips.iter().filter(|c| c.track == t.name && !c.mute).collect();
        if clips.iter().any(|c| !c.is_note()) {
            h.audio.push(t.name.clone());
        }
        let id = h.tracks.len();
        let before = h.notes.len();
        for c in clips.into_iter().filter(|c| c.is_note()) {
            let (Ok(text), Ok(key)) = (roll::Text::read(c.notes.as_deref().unwrap_or("")), Key::parse(flat.clip_key(c))) else { continue };
            let (meter, feel) = (flat.clip_meter(c), flat.clip_feel(c));
            let cells = text.cells(0);
            let one_grid = (1..text.voice_count()).all(|v| text.cells(v) == cells);
            let (start, len) = crate::commands::repeats::clip_span(&h.timing, c);
            for n in text.played(&meter, 0, (len * TICKS_PER_BEAT as f64).round() as i64).iter().filter(|n| !n.mute) {
                let at = |t: i64| start + t as f64 / TICKS_PER_BEAT as f64;
                h.notes.push(Sung { track: id, start: at(n.start), end: at(n.start + n.len), midi: key.midi(&n.pitch, c.octave), vel: n.vel, late: one_grid.then(|| feel.delay(&meter, &cells, n.start)) });
            }
        }
        if h.notes.len() > before {
            h.tracks.push(t.name.clone());
        }
    }
    h.notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.midi.cmp(&b.midi)));
    Some(h)
}

/// A stretch of a bar and the chord that sounds in it (None: no chord, or one note).
#[derive(Clone, Debug)]
pub struct Span {
    pub bar: i64,
    pub from: f64,
    pub to: f64,
    pub chord: Option<Chord>,
    pub sounds: bool,
}

/// The chord of each half bar of bars `first` to `last`; a bar with one chord is one span.
pub fn spans(song: &Song, h: &Heard, first: i64, last: i64) -> Vec<Span> {
    let mut out: Vec<Span> = vec![];
    for bar in first..=last {
        let (a, b) = (h.timing.beat_at(bar as f64), h.timing.beat_at((bar + 1) as f64));
        let flats = uses_flats(song.key_at_bar(bar));
        let name = |from: f64, to: f64| -> (Option<Chord>, bool) {
            let on: Vec<(&Sung, f64)> = h.notes.iter().map(|n| (n, n.end.min(to) - n.start.max(from))).filter(|(_, d)| *d > 1e-6).collect();
            let Some(low) = on.iter().filter(|(_, d)| *d >= (to - from) * 0.2).map(|(n, _)| n.midi).min().or(on.iter().map(|(n, _)| n.midi).min()) else { return (None, false) };
            let mut w = [0.0; 12];
            for (n, d) in &on {
                w[n.midi.rem_euclid(12) as usize] += d * (0.4 + 0.6 * n.vel as f64 / 127.0);
            }
            (identify(&w, low, flats), true)
        };
        let whole = Span { bar, from: a, to: b, chord: None, sounds: false };
        let mid = (a + b) / 2.0;
        let halves = if (b - a).round() as i64 % 2 == 0 { vec![(a, mid), (mid, b)] } else { vec![(a, b)] };
        let named: Vec<(Option<Chord>, bool)> = halves.iter().map(|(x, y)| name(*x, *y)).collect();
        let same = named.len() == 1 || named[0].0.as_ref().map(|c| (c.root, c.minor())) == named[1].0.as_ref().map(|c| (c.root, c.minor()));
        if same {
            let (chord, sounds) = name(a, b);
            out.push(Span { chord, sounds, ..whole });
        } else {
            out.extend(halves.iter().zip(named).map(|((x, y), (chord, sounds))| Span { bar, from: *x, to: *y, chord, sounds }));
        }
    }
    out
}

/// Where a minor key's raised 7th belongs: under the chord on the 5th or on the raised 7th.
pub struct Leading(Vec<Span>);

impl Leading {
    pub fn read(song: &Song) -> Leading {
        Leading(read(song).map(|h| spans(song, &h, 1, song.info.bars)).unwrap_or_default())
    }

    /// The chord at `beat` is on the 5th or the raised 7th of the key on `root`.
    pub fn fits(&self, beat: f64, root: i64) -> bool {
        self.0.iter().find(|s| s.from <= beat + 1e-6 && beat < s.to - 1e-6).and_then(|s| s.chord.as_ref()).is_some_and(|c| {
            let up = (c.root - root).rem_euclid(12);
            up == 11 || (up == 7 && !c.minor())
        })
    }
}

/// Two tracks that hold notes a semitone or a minor 9th apart.
#[derive(Clone, Debug)]
pub struct Clash {
    pub bar: i64,
    /// `bar:beat` where the two notes meet.
    pub at: String,
    /// The note to move, and the note it rubs against: track, MIDI note.
    pub note: (usize, i64),
    pub against: (usize, i64),
    pub chord: String,
    /// Where to move it: the nearest notes of the chord without it.
    pub to: Vec<i64>,
}

/// The chord that every track but `track` plays from beat `from` to beat `to`.
pub fn chord_without(song: &Song, h: &Heard, track: &str, from: f64, to: f64) -> Option<Chord> {
    let mut w = [0.0; 12];
    let mut low = i64::MAX;
    for n in h.notes.iter().filter(|n| n.start < to - 1e-6 && n.end > from + 1e-6 && h.tracks[n.track] != track) {
        low = low.min(n.midi);
        w[n.midi.rem_euclid(12) as usize] += (n.end.min(to) - n.start.max(from)) * (0.4 + 0.6 * n.vel as f64 / 127.0);
    }
    let bar = h.timing.bar_at_beat(from + 1e-9).floor() as i64;
    identify(&w, low, uses_flats(song.key_at_bar(bar)))
}

const HELD: f64 = 0.5;

/// Notes of two tracks a semitone (or an octave and a semitone) apart, held together for half a
/// beat or more from a beat on. Left out: two notes that belong to the chord (the 7th beside the
/// root), a note that steps on within a beat, and a b9 over its own root.
pub fn clashes(song: &Song, h: &Heard, first: i64, last: i64) -> Vec<Clash> {
    let (lo, hi) = (h.timing.beat_at(first as f64), h.timing.beat_at((last + 1) as f64));
    let mut lines: Vec<Vec<&Sung>> = vec![vec![]; h.tracks.len()];
    for n in &h.notes {
        lines[n.track].push(n);
    }
    // the track goes on by step from this note
    let steps_on = |n: &Sung| lines[n.track].iter().any(|m| (m.start - n.end).abs() < 0.26 && (1..=2).contains(&(m.midi - n.midi).abs()));
    let mut out = vec![];
    for (i, a) in h.notes.iter().enumerate() {
        for b in h.notes[i + 1..].iter().take_while(|b| b.start < a.end) {
            let d = (a.midi - b.midi).abs();
            if a.track == b.track || d % 12 != 1 || d > 25 {
                continue;
            }
            let (from, to) = (a.start.max(b.start), a.end.min(b.end));
            if to - from < HELD - 1e-6 || from < lo - 1e-6 || from >= hi || (from - from.round()).abs() > 0.02 {
                continue;
            }
            if to - from <= 1.0 + 1e-6 && (steps_on(a) || steps_on(b)) {
                continue;
            }
            // the chord the rest of the tracks play here
            let mut w = [0.0; 12];
            let mut low = i64::MAX;
            for n in h.notes.iter().take_while(|n| n.start < to).filter(|n| n.end > from) {
                low = low.min(n.midi);
                w[n.midi.rem_euclid(12) as usize] += (n.end.min(to) - n.start.max(from)) * (0.4 + 0.6 * n.vel as f64 / 127.0);
            }
            let bar = h.timing.bar_at_beat(from + 1e-9).floor() as i64;
            let flats = uses_flats(song.key_at_bar(bar));
            let full = identify(&w, low, flats);
            let belongs = |c: &Chord, m: i64| c.pcs().contains(&m.rem_euclid(12));
            let (under, over) = if a.midi < b.midi { (a, b) } else { (b, a) };
            if let Some(c) = &full {
                let own_b9 = c.has(13) && under.midi.rem_euclid(12) == c.root;
                if own_b9 || (d == 1 && belongs(c, a.midi) && belongs(c, b.midi)) {
                    continue;
                }
            }
            // which of the two is the stranger: name the chord without each and see which fits
            let without = |x: &Sung| {
                let mut v = w;
                v[x.midi.rem_euclid(12) as usize] = 0.0;
                identify(&v, low, flats)
            };
            let odd = match &full {
                Some(c) if belongs(c, under.midi) && !belongs(c, over.midi) => over,
                Some(c) if belongs(c, over.midi) && !belongs(c, under.midi) => under,
                _ => over,
            };
            let other = if std::ptr::eq(odd, a) { b } else { a };
            let chord = without(odd).or(full.clone());
            let to_notes = chord.as_ref().map_or(vec![], |c| {
                let mut v: Vec<i64> = (odd.midi - 5..=odd.midi + 5).filter(|m| *m != odd.midi && belongs(c, *m)).collect();
                v.sort_by_key(|m| (m - odd.midi).abs());
                v.truncate(2);
                v
            });
            // both notes can belong to a chord on its root (Dbmaj7 with a Db over the C): name that chord.
            // Over another bass the note to move is what makes it that chord (an F over Am, Fmaj7/A).
            let both = full.filter(|c| low.rem_euclid(12) == c.root && belongs(c, a.midi) && belongs(c, b.midi));
            let chord = both.or(chord);
            let beat = 1.0 + from - h.timing.beat_at(bar as f64);
            out.push(Clash { bar, at: format!("{bar}:{}", crate::py::g(crate::py::round(beat, 2))), note: (odd.track, odd.midi), against: (other.track, other.midi), chord: chord.map(|c| c.name).unwrap_or_default(), to: to_notes });
        }
    }
    out
}

/// Bars in which two notes less than a 4th apart are held below C3.
pub fn muddy(h: &Heard, first: i64, last: i64) -> Vec<(i64, i64, i64)> {
    let mut out: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    let low: Vec<&Sung> = h.notes.iter().filter(|n| n.midi < 60).collect();
    for (i, a) in low.iter().enumerate() {
        for b in low[i + 1..].iter().take_while(|b| b.start < a.end) {
            let (x, y) = (a.midi.min(b.midi), a.midi.max(b.midi));
            let held = a.end.min(b.end) - b.start;
            let bar = h.timing.bar_at_beat(b.start + 1e-9).floor() as i64;
            if x < 47 && (1..=4).contains(&(y - x)) && held >= 1.0 - 1e-6 && (first..=last).contains(&bar) {
                out.entry(bar).or_insert((x, y));
            }
        }
    }
    out.into_iter().map(|(b, (x, y))| (b, x, y)).collect()
}

/// Bars in which one track swings a step that another plays straight: bar, swung track, straight track.
pub fn two_grooves(h: &Heard, first: i64, last: i64) -> Vec<(i64, usize, usize)> {
    let mut at: BTreeMap<i64, Vec<(usize, f64)>> = BTreeMap::new();
    for n in &h.notes {
        if let Some(late) = n.late {
            at.entry((n.start * TICKS_PER_BEAT as f64).round() as i64).or_default().push((n.track, late));
        }
    }
    let mut out: BTreeMap<i64, (usize, usize)> = BTreeMap::new();
    for (t, on) in at {
        let late = on.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        let early = on.iter().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        let bar = h.timing.bar_at_beat(t as f64 / TICKS_PER_BEAT as f64 + 1e-9).floor() as i64;
        if late.1 - early.1 > 0.03 && (first..=last).contains(&bar) {
            out.entry(bar).or_insert((late.0, early.0));
        }
    }
    out.into_iter().map(|(b, (x, y))| (b, x, y)).collect()
}

/// `9, 11-14, 20`, at most six groups.
pub fn bar_list(bars: &BTreeSet<i64>) -> String {
    let mut groups: Vec<(i64, i64)> = vec![];
    for b in bars {
        match groups.last_mut() {
            Some(g) if g.1 + 1 == *b => g.1 = *b,
            _ => groups.push((*b, *b)),
        }
    }
    let more = groups.len().saturating_sub(6);
    let text: Vec<String> = groups.iter().take(6).map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect();
    format!("{} {}{}", if bars.len() == 1 { "bar" } else { "bars" }, text.join(", "), if more > 0 { format!(" and {more} more places") } else { String::new() })
}

/// The clashes as lines, one for each pair of tracks, the most bars first.
pub fn clash_lines(song: &Song, h: &Heard, found: &[Clash]) -> Vec<(usize, String)> {
    let mut pairs: BTreeMap<(usize, usize), Vec<&Clash>> = BTreeMap::new();
    for c in found {
        pairs.entry((c.note.0.min(c.against.0), c.note.0.max(c.against.0))).or_default().push(c);
    }
    let mut out: Vec<(usize, String)> = pairs
        .into_values()
        .map(|v| {
            let bars: BTreeSet<i64> = v.iter().map(|c| c.bar).collect();
            let c = v[0];
            let flats = uses_flats(song.key_at_bar(c.bar));
            let to = c.to.iter().map(|m| note_name(*m, flats)).collect::<Vec<_>>().join(" or ");
            (
                bars.len(),
                format!(
                    "{} and {} clash in {}: at {} {} holds {} against {} on {}{}{}",
                    h.tracks[c.note.0],
                    h.tracks[c.against.0],
                    bar_list(&bars),
                    c.at,
                    h.tracks[c.note.0],
                    note_name(c.note.1, flats),
                    note_name(c.against.1, flats),
                    h.tracks[c.against.0],
                    if c.chord.is_empty() { String::new() } else { format!(" (chord {})", c.chord) },
                    if to.is_empty() { String::new() } else { format!("; {to} fits") },
                ),
            )
        })
        .collect();
    out.sort_by_key(|x| std::cmp::Reverse(x.0));
    out
}

pub const CLASHING: &str = "clashing notes";
pub const MUDDY: &str = "muddy low notes";
pub const GROOVES: &str = "two grooves";
pub const SAME_CHORDS: &str = "same chords all song";

/// `same chords all song`: at least this many bars with a chord, this share of them the chord of
/// 2, 4 or 8 bars before, and this many chords or fewer (one or two are a drone or a riff).
const SAME_BARS: usize = 24;
const SAME_SHARE: f64 = 0.75;
const SAME_KINDS: std::ops::RangeInclusive<usize> = 3..=5;

/// The chords of a song that goes round a few chords of its key from start to end, most played
/// first, and whether they are all plain triads. None when a chord comes from outside the key, a
/// section has its own key, or the chords change enough.
pub fn same_chords(song: &Song, spans: &[Span]) -> Option<(Vec<String>, bool)> {
    let key = Key::parse(&song.info.key).ok()?;
    if song.info.sections.iter().any(|s| !s.key.is_empty() && s.key != song.info.key) {
        return None;
    }
    let mut bars: BTreeMap<i64, Vec<(i64, bool)>> = BTreeMap::new();
    let mut count: BTreeMap<(i64, bool), usize> = BTreeMap::new();
    let (mut all, mut plain) = (0usize, 0usize);
    for s in spans {
        let Some(c) = &s.chord else { continue };
        let kind = (c.root, c.minor());
        bars.entry(s.bar).or_default().push(kind);
        *count.entry(kind).or_default() += 1;
        all += 1;
        plain += usize::from(["", "m", "5"].contains(&suffix_of(&c.tones)));
        // a raised 7th in a minor key's 5 chord is the usual one, not a surprise
        let leading = (key.root + 11).rem_euclid(12);
        if c.pcs().iter().any(|p| !key.in_scale(*p) && *p != leading) {
            return None;
        }
    }
    if bars.len() < SAME_BARS {
        return None;
    }
    let again = [2, 4, 8].iter().map(|k| bars.iter().filter(|(b, v)| bars.get(&(**b - k)) == Some(*v)).count()).max()?;
    let mut kinds: Vec<((i64, bool), usize)> = count.into_iter().filter(|(_, n)| n * 20 >= all).collect();
    if (again as f64) < SAME_SHARE * bars.len() as f64 || !SAME_KINDS.contains(&kinds.len()) {
        return None;
    }
    kinds.sort_by_key(|k| std::cmp::Reverse(k.1));
    let flats = uses_flats(&song.info.key);
    Some((kinds.iter().map(|((r, m), _)| format!("{}{}", pc_name(*r, flats), if *m { "m" } else { "" })).collect(), plain * 10 >= all * 9))
}

/// What `levels` and `done` say about the harmony. Each line stops `done` once and can be right
/// to leave: a rub, a thick low chord or two feels at once may be meant.
pub fn findings(song: &Song, range: Option<(i64, i64)>) -> Vec<Finding> {
    let Some(h) = read(song) else { return vec![] };
    let (first, last) = range.unwrap_or((1, song.info.bars));
    let mut out = vec![];
    let lines = clash_lines(song, &h, &clashes(song, &h, first, last));
    if lines.iter().map(|l| l.0).sum::<usize>() >= 2 {
        let shown: Vec<&str> = lines.iter().take(3).map(|l| l.1.as_str()).collect();
        let more = lines.len().saturating_sub(3);
        out.push(Finding::new(
            CLASHING,
            Tier::Once,
            8.6,
            format!("{}{}. Notes a semitone apart that are held together sound wrong unless they are meant: move the note to one that fits, or let it step on within a beat; keep it if the rub is the point (harmony lists the chord of every bar)", shown.join(". "), if more > 0 { format!(", and {more} more pairs of tracks") } else { String::new() }),
        ));
    }
    let mud = muddy(&h, first, last);
    if mud.len() >= 4 {
        let bars: BTreeSet<i64> = mud.iter().map(|m| m.0).collect();
        let (_, x, y) = mud[0];
        let flats = uses_flats(song.key_at_bar(mud[0].0));
        out.push(Finding::new(
            MUDDY,
            Tier::Once,
            6.0,
            format!("{}: notes closer than a 4th are held low ({} with {}), which blurs into a rumble. Spread them to a 5th or an octave, or move the upper one above C3; keep it if the weight is meant", bar_list(&bars), note_name(x, flats), note_name(y, flats)),
        ));
    }
    if let Some((chords, plain)) = range.is_none().then(|| same_chords(song, &spans(song, &h, first, last))).flatten() {
        out.push(Finding::new(
            SAME_CHORDS,
            Tier::Once,
            7.5,
            format!(
                "the song goes round {} from start to end{}, with no chord from outside {}, so no section moves the harmony and it sounds like many other songs. Give one section its own chords, or change one or two in the hook: a chord borrowed from the other mode, a V7 that leads to the next chord, a bass note held under changing chords (topic theory, \"Leave the key on purpose\"; chords <track> <bars> \"<chords>\" writes them). Keep it when the loop is the point of the style",
                chords.join(", "),
                if plain { ", all of them plain triads" } else { "" },
                song.info.key,
            ),
        ));
    }
    let grooves = two_grooves(&h, first, last);
    if grooves.len() >= 4 {
        let bars: BTreeSet<i64> = grooves.iter().map(|m| m.0).collect();
        let (_, x, y) = grooves[0];
        out.push(Finding::new(
            GROOVES,
            Tier::Once,
            6.2,
            format!("{}: {} swings and {} plays the same steps straight, so their notes land apart. Give both the same swing= (track set {} swing=), or keep it if two feels at once are meant", bar_list(&bars), h.tracks[x], h.tracks[y], h.tracks[y]),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: &str) -> Key {
        Key::parse(k).unwrap()
    }

    fn tones(t: &str) -> (i64, Vec<i64>) {
        let c = parse(t, &key("C major")).unwrap_or_else(|e| panic!("{e}"));
        (c.root, c.tones)
    }

    #[test]
    fn chord_names_read_as_their_tones() {
        for (t, root, want) in [
            ("C", 0, vec![0, 4, 7]),
            ("Am7", 9, vec![0, 3, 7, 10]),
            ("A-7", 9, vec![0, 3, 7, 10]),
            ("F#m7b5", 6, vec![0, 3, 6, 10]),
            ("Bbmaj9", 10, vec![0, 4, 7, 11, 14]),
            ("CM7", 0, vec![0, 4, 7, 11]),
            ("CΔ", 0, vec![0, 4, 7, 11]),
            ("Cmmaj7", 0, vec![0, 3, 7, 11]),
            ("Cm(maj7)", 0, vec![0, 3, 7, 11]),
            ("E7#9", 4, vec![0, 4, 7, 10, 15]),
            ("G7b9b13", 7, vec![0, 4, 7, 10, 13, 20]),
            ("Dsus4", 2, vec![0, 5, 7]),
            ("D7sus4", 2, vec![0, 5, 7, 10]),
            ("D9sus", 2, vec![0, 5, 7, 10, 14]),
            ("G5", 7, vec![0, 7]),
            ("Bdim7", 11, vec![0, 3, 6, 9]),
            ("Bø7", 11, vec![0, 3, 6, 10]),
            ("C+", 0, vec![0, 4, 8]),
            ("C6/9", 0, vec![0, 4, 7, 9, 14]),
            ("Cadd9", 0, vec![0, 4, 7, 14]),
            ("Cm11", 0, vec![0, 3, 7, 10, 14, 17]),
            ("C11", 0, vec![0, 7, 10, 14, 17]),
            ("Cmaj7#11", 0, vec![0, 4, 7, 11, 18]),
            ("G7alt", 7, vec![0, 4, 10, 13, 15, 20]),
        ] {
            assert_eq!(tones(t), (root, want), "{t}");
        }
        assert_eq!(parse("C/E", &key("C major")).unwrap().bass, Some(4));
        for t in ["H7", "Cfoo", "C/", "Am7/x", "", "C7/9"] {
            assert!(parse(t, &key("C major")).is_err(), "{t}");
        }
    }

    #[test]
    fn numerals_read_against_the_key() {
        let at = |t: &str, k: &str| {
            let c = parse(t, &key(k)).unwrap_or_else(|e| panic!("{e}"));
            (pc_name(c.root, true), c.tones)
        };
        assert_eq!(at("i7", "A minor"), ("A", vec![0, 3, 7, 10]));
        assert_eq!(at("VI", "A minor"), ("F", vec![0, 4, 7]));
        assert_eq!(at("bVI", "A minor"), ("F", vec![0, 4, 7]));
        assert_eq!(at("bVII", "C major"), ("Bb", vec![0, 4, 7]));
        assert_eq!(at("viio7", "A minor"), ("Ab", vec![0, 3, 6, 9]));
        assert_eq!(at("VII", "A minor"), ("G", vec![0, 4, 7]));
        assert_eq!(at("V7/ii", "C major"), ("A", vec![0, 4, 7, 10]));
        assert_eq!(at("V7/V", "C major"), ("D", vec![0, 4, 7, 10]));
        assert_eq!(at("iiø7", "C minor"), ("D", vec![0, 3, 6, 10]));
        assert_eq!(at("IV", "D dorian"), ("G", vec![0, 4, 7]));
        assert_eq!(at("iv", "A minor pentatonic"), ("D", vec![0, 3, 7]));
        assert_eq!(parse("I/3", &key("C major")).unwrap().bass, Some(4));
        for (t, k) in [("i7", "A minor"), ("bII", "A minor"), ("V7", "A minor"), ("ivm7", "C major"), ("viio7", "A minor"), ("IV/3", "C major")] {
            let c = parse(t, &key(k)).unwrap();
            let back = parse(&numeral(&c, &key(k)), &key(k)).unwrap();
            assert_eq!((back.root, back.tones, back.bass), (c.root, c.tones, c.bass), "{t} in {k}");
        }
    }

    fn voiced(text: &str, voices: usize, style: Style, lo: i64, hi: i64) -> (Vec<Chord>, Vec<Vec<i64>>) {
        let c: Vec<Chord> = text.split_whitespace().map(|t| parse(t, &key("C major")).unwrap()).collect();
        let v = voicing(&c.iter().collect::<Vec<_>>(), voices, style, lo, hi).unwrap();
        (c, v)
    }

    #[test]
    fn voices_hold_shared_notes_and_move_little() {
        let (_, v) = voiced("Am F C G", 3, Style::Close, 48, 74);
        for w in v.windows(2) {
            let moves: Vec<i64> = w[0].iter().zip(&w[1]).map(|(a, b)| (a - b).abs()).collect();
            assert!(moves.iter().sum::<i64>() <= 5 && moves.iter().all(|m| *m <= 3), "{v:?}");
        }
        // Am and F share two notes, F and C one
        let shared = |a: &[i64], b: &[i64]| a.iter().filter(|x| b.contains(x)).count();
        assert_eq!((shared(&v[0], &v[1]), shared(&v[1], &v[2])), (2, 1), "{v:?}");
    }

    #[test]
    fn a_dominant_goes_home() {
        let (c, v) = voiced("Dm7 G7 Cmaj7", 4, Style::Close, 48, 76);
        let (g, to) = (&v[1], &v[2]);
        let seventh = g.iter().position(|m| m % 12 == 5).unwrap();
        assert!((1..=2).contains(&(g[seventh] - to[seventh])), "the 7th falls: {v:?}");
        let third = g.iter().position(|m| m % 12 == 11).unwrap();
        assert!((0..=1).contains(&(to[third] - g[third])), "the leading note holds or rises: {v:?}");
        for (c, v) in c.iter().zip(&v) {
            let pcs: BTreeSet<i64> = v.iter().map(|m| m % 12).collect();
            assert!(c.pcs().iter().all(|p| pcs.contains(p)), "{} {v:?}", c.name);
        }
    }

    #[test]
    fn every_style_keeps_its_shape_and_range() {
        for (_, style) in STYLES {
            for text in ["Am9 Fmaj7 C/E E7b9 Am", "Cm Fm G7 Ab", "Ebmaj9 Bdim7 C7alt F#5 D13"] {
                let voices = if style == Style::Power { 3 } else { 4 };
                let (c, all) = voiced(text, voices, style, 45, 79);
                for (c, v) in c.iter().zip(&all) {
                    assert!(v.windows(2).all(|w| w[0] < w[1]) && v[0] >= 45 && *v.last().unwrap() <= 79, "{style:?} {v:?}");
                    let span = v.last().unwrap() - v[0];
                    match style {
                        Style::Open => assert!(span > 12, "{v:?}"),
                        Style::Close => assert!(span <= if c.tones.len() == 2 { 28 } else { 16 }, "{v:?}"),
                        Style::Root => assert_eq!(v[0].rem_euclid(12), c.bass.unwrap_or(c.root)),
                        Style::Power => assert!(v.iter().all(|m| [0, 6, 7, 8].contains(&(m - c.root).rem_euclid(12)) || c.bass == Some(m % 12)), "{v:?}"),
                        Style::Shell => assert_eq!(v.len(), 3),
                    }
                    if let Some(b) = c.bass {
                        assert_eq!(v[0].rem_euclid(12), b, "the slash note is lowest");
                    }
                }
            }
        }
        // the third and the seventh are never the notes left out
        let (_, v) = voiced("G13", 4, Style::Close, 48, 76);
        let pcs: Vec<i64> = v[0].iter().map(|m| (m - 7).rem_euclid(12)).collect();
        assert!(pcs.contains(&4) && pcs.contains(&10) && pcs.contains(&9), "{v:?}");
        let c = parse("Cm11", &key("C major")).unwrap();
        assert!(voicing(&[&c], 6, Style::Close, 60, 66).unwrap_err().contains("wider range"));
    }

    fn name_of(notes: &[i64], flats: bool) -> String {
        let mut w = [0.0; 12];
        for m in notes {
            w[m.rem_euclid(12) as usize] += 1.0;
        }
        identify(&w, notes[0], flats).map(|c| c.name).unwrap_or("none".into())
    }

    #[test]
    fn sounding_notes_get_the_name_a_player_gives_them() {
        for (notes, name) in [
            (vec![45, 60, 64, 69], "Am"),
            (vec![45, 60, 64, 67], "Am7"),
            (vec![36, 64, 67, 69], "C6"),
            (vec![48, 64, 67, 69], "Am7"),
            (vec![41, 57, 60, 64], "Fmaj7"),
            (vec![40, 60, 67, 72], "C/E"),
            (vec![43, 59, 62, 65], "G7"),
            (vec![38, 57, 62], "D5"),
            (vec![38, 55, 57, 62], "Dsus4"),
            (vec![47, 62, 65, 69], "Bm7b5"),
            (vec![45, 59, 60, 64, 67], "Am9"),
            (vec![40, 56, 59, 62, 65], "E7b9"),
            // two notes name a chord without its 5th
            (vec![48, 64], "C"),
            (vec![45, 60], "Am"),
        ] {
            assert_eq!(name_of(&notes, false), name, "{notes:?}");
        }
        assert_eq!(name_of(&[46, 62, 65], true), "Bb");
        assert_eq!(name_of(&[60, 72], false), "none");
        // what is written is what is read back
        for t in ["Am7", "Fmaj7", "C", "G7", "Dm", "E7b9", "Bdim7", "Gsus4", "Dm9", "Cmaj9", "F#m7b5"] {
            let c = parse(t, &key("C major")).unwrap();
            let mut v = voicing(&[&c], c.tones.len(), Style::Root, 48, 80).unwrap().remove(0);
            v.insert(0, 36 + c.root);
            assert_eq!(name_of(&v, false), t);
        }
    }

    #[test]
    fn chord_text_shares_bars_holds_and_rests() {
        let m = Meter::common();
        let k = |_| Ok(key("A minor"));
        let c = read_changes("i . . V7 | . -", &m, 4, &k).unwrap();
        let row: Vec<(i64, i64, String)> = c.iter().map(|c| (c.start, c.len, c.chord.as_ref().map_or("-".into(), |c| c.name.clone()))).collect();
        assert_eq!(row[..3], [(0, 144, "i".into()), (144, 48 + 96, "V7".into()), (288, 96, "-".into())]);
        assert_eq!(row.len(), 6, "the text repeats over the clip");
        for (t, why) in [(". | Am", "no chord to hold"), ("Am | | F", "is empty"), ("Am F C G Am", "evenly"), ("Am | F | C | G | Am", "5 bars")] {
            assert!(read_changes(t, &m, 4, &k).unwrap_err().contains(why), "{t}");
        }
        let r = read_rhythm("x . - xv70", &m, 1).unwrap();
        assert_eq!(r, [Strike { start: 0, len: 96, vel: None }, Strike { start: 144, len: 48, vel: Some(70) }]);
        assert!(read_rhythm("x y", &m, 1).is_err());
    }

    fn song(key: &str, tracks: &[(&str, &str, i64)]) -> Song {
        let mut t = format!("[song]\nname = \"s\"\nbpm = 120.0\nkey = \"{key}\"\nbars = 4\n\n[samples.tone]\nfrom = \"tone.wav\"\n\n");
        for (n, ..) in tracks {
            t.push_str(&format!("[[tracks]]\nname = \"{n}\"\n\n"));
        }
        for (n, notes, oct) in tracks {
            t.push_str(&format!("[[clips]]\ntrack = \"{n}\"\nbars = [1, 4]\nsample = \"tone\"\nnotes = \"{notes}\"\noctave = {oct}\n\n"));
        }
        Song::loads(&t, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn found(s: &Song) -> Vec<String> {
        let h = read(s).unwrap();
        clash_lines(s, &h, &clashes(s, &h, 1, 4)).into_iter().map(|l| l.1).collect()
    }

    #[test]
    fn the_tracks_together_make_the_chord() {
        // the bass alone has the root, the pad the rest
        let s = song("A minor", &[("bass", "1 | 6, | 3 | 7,", 2), ("pad", "3 | 1 | 5 | 2 ; 5 | 3 | 7 | 4", 4)]);
        let h = read(&s).unwrap();
        let names: Vec<String> = spans(&s, &h, 1, 4).iter().map(|x| x.chord.as_ref().map_or("-".into(), |c| c.name.clone())).collect();
        assert_eq!(names, ["Am", "F", "C", "G"]);
        assert!(found(&s).is_empty());
    }

    #[test]
    fn a_held_semitone_between_tracks_is_a_clash_and_its_fix_is_named() {
        // Am with a lead that sits on F over the pad's E for whole bars
        let s = song("A minor", &[("bass", "1", 2), ("pad", "1 ; 3 ; 5", 4), ("lead", "6", 5)]);
        let f = found(&s);
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].starts_with("lead and pad clash in bars 1-4: at 1:1 lead holds F6 against E5 on pad (chord Am"), "{}", f[0]);
        assert!(f[0].contains("E6 or A6 fits"), "{}", f[0]);
        assert_eq!(findings(&s, None).iter().map(|f| f.kind).collect::<Vec<_>>(), [CLASHING]);
    }

    #[test]
    fn passing_notes_sevenths_and_a_flat_ninth_are_not_clashes() {
        // F passes to E on the next beat
        assert!(found(&song("A minor", &[("pad", "1 ; 3 ; 5", 4), ("lead", "5 6 5 3", 5)])).is_empty());
        // the major 7th beside the root in Fmaj7
        assert!(found(&song("F major", &[("pad", "1 ; 3 ; 5", 4), ("lead", "7,", 4)])).is_empty());
        // E7b9: F over E
        assert!(found(&song("A minor", &[("pad", "5, ; n7, ; 2 ; 4", 4), ("lead", "6", 4)])).is_empty());
        // a short touch off the beat
        assert!(found(&song("A minor", &[("pad", "1 ; 3 ; 5", 4), ("lead", "1 . . 6 5 . . .", 5)])).is_empty());
    }

    /// `bars` bars of one pad, one line of note text for each voice.
    fn long_song(key: &str, notes: &str, bars: i64, extra: &str) -> Song {
        let t = format!("[song]\nname = \"s\"\nbpm = 120.0\nkey = \"{key}\"\nbars = {bars}\n{extra}\n[samples.tone]\nfrom = \"tone.wav\"\n\n[[tracks]]\nname = \"pad\"\n\n[[clips]]\ntrack = \"pad\"\nbars = [1, {bars}]\nsample = \"tone\"\nnotes = \"{notes}\"\noctave = 4\n\n");
        Song::loads(&t, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn kinds(s: &Song) -> Vec<&'static str> {
        findings(s, None).iter().map(|f| f.kind).collect()
    }

    #[test]
    fn four_chords_from_start_to_end_get_one_line_and_a_surprise_ends_it() {
        // Am F C G for 32 bars
        let four = "1 | 6, | 3, | 7, ; 3 | 1 | 5, | 2 ; 5 | 3 | 7, | 4";
        let s = long_song("A minor", four, 32, "");
        assert_eq!(kinds(&s), [SAME_CHORDS]);
        let line = &findings(&s, None)[0].line;
        assert!(line.contains("Am") && line.contains("all of them plain triads"), "{line}");
        // a part of the song is not judged, and neither is a short one
        assert!(findings(&s, Some((1, 32))).is_empty());
        assert!(kinds(&long_song("A minor", four, 16, "")).is_empty());
        // one chord for the whole song is a drone, not a progression
        assert!(kinds(&long_song("A minor", "1 ; 3 ; 5", 32, "")).is_empty());
        // a Bb in the fourth bar is from outside the key
        assert!(kinds(&long_song("A minor", "1 | 6, | 3, | b2 ; 3 | 1 | 5, | 4 ; 5 | 3 | 7, | 6", 32, "")).is_empty());
        // E major in A minor is the usual 5 chord
        assert_eq!(kinds(&long_song("A minor", "1 | 6, | 4, | 5, ; 3 | 1 | 6, | n7, ; 5 | 3 | 1 | 2", 32, "")), [SAME_CHORDS]);
    }

    #[test]
    fn the_raised_7th_is_in_the_key_over_the_5_chord_only() {
        use crate::render_check::notes_outside;
        // Am, then E7 with G#; then G# over Am
        let over_v = long_song("A minor", "1 | 5, ; 3 | n7, ; 5 | 2 ; . | 4", 2, "");
        assert!(notes_outside(&over_v, 1, 2).is_empty(), "{:?}", notes_outside(&over_v, 1, 2));
        let over_i = long_song("A minor", "1 | 1 ; 3 | 3 ; 5 | 5 ; . | n7", 2, "");
        assert_eq!(notes_outside(&over_i, 1, 2).iter().map(|o| o.count).sum::<usize>(), 1);
    }

    #[test]
    fn low_thirds_and_two_feels_are_found() {
        let s = song("A minor", &[("low", "1 ; 3", 1)]);
        assert_eq!(muddy(&read(&s).unwrap(), 1, 4).len(), 4);
        assert!(muddy(&read(&song("A minor", &[("low", "1 ; 5", 1)])).unwrap(), 1, 4).is_empty());
        let mut s = song("A minor", &[("keys", "1 3 5 3 1 3 5 3", 4), ("gtr", "1 1 1 1 1 1 1 1", 4)]);
        assert!(two_grooves(&read(&s).unwrap(), 1, 4).is_empty());
        s.clips[0].swing = Some(crate::song::Num::f(62.0));
        let g = two_grooves(&read(&s).unwrap(), 1, 4);
        assert_eq!((g.len(), g[0]), (4, (1, 0, 1)));
    }
}
