//! The note tools of `roll`: chop, arp, strum, legato, humanize, transpose and flip. Each takes
//! the clip's notes (time order) and the picked note numbers and gives back the new notes list,
//! the notes it made or changed (the caller checks they fit the clip) and a line for the reply.
//! Nothing here is live random: humanize and arp's random order use a seed that is part of the
//! command line, so the same line always gives the same notes.

use super::*;
use std::collections::BTreeMap;

pub(super) struct Out {
    pub notes: Vec<Note>,
    pub touched: Vec<Note>,
    pub what: String,
}

fn s(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// splitmix64: a small seeded generator, the same on every machine.
pub(crate) struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0..n
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    /// -a..=a
    fn around(&mut self, a: i64) -> i64 {
        if a <= 0 {
            return 0;
        }
        self.below(2 * a as u64 + 1) as i64 - a
    }
}

pub(crate) fn seed_of(text: Option<&String>) -> CR<u64> {
    match text {
        None => Ok(1),
        Some(t) => py::strip(t).parse::<u64>().or_else(|_| bad(format!("seed '{t}': give a whole number, like 7"))),
    }
}

/// The picked notes that start together, two or more, in time order; each group low to high.
fn chords(notes: &[Note], w: &[usize], mid: &dyn Fn(&Note) -> i64) -> Vec<(i64, Vec<usize>)> {
    let mut by: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for &i in w {
        by.entry(notes[i].start).or_default().push(i);
    }
    by.into_iter()
        .filter(|(_, v)| v.len() > 1)
        .map(|(t, mut v)| {
            v.sort_by_key(|&i| (mid(&notes[i]), i));
            (t, v)
        })
        .collect()
}

fn without(notes: &[Note], w: &[usize]) -> Vec<Note> {
    notes.iter().enumerate().filter(|(i, _)| !w.contains(i)).map(|(_, n)| *n).collect()
}

/// Cut each picked note into `parts` equal parts, or at every grid line it crosses.
pub(super) fn chop(notes: &[Note], w: &[usize], parts: Option<i64>, grid: Option<i64>) -> CR<Out> {
    if parts.is_some() && grid.is_some() {
        return bad("chop takes parts= or grid=, not both");
    }
    let parts = parts.unwrap_or(2);
    if grid.is_none() && !(2..=64).contains(&parts) {
        return bad("parts runs 2 to 64");
    }
    let mut out = without(notes, w);
    let mut touched = vec![];
    let mut cut = 0;
    for &i in w {
        let n = notes[i];
        let end = n.start + n.len;
        let mut points: Vec<i64> = match grid {
            Some(g) => (n.start / g + 1..).map(|k| k * g).take_while(|t| *t < end).collect(),
            None => {
                if n.len < parts {
                    return bad(format!("a note is too short to cut into {parts} parts"));
                }
                (1..parts).map(|k| n.start + (n.len * k + parts / 2) / parts).collect()
            }
        };
        points.dedup();
        let crossed = !points.is_empty();
        if crossed {
            cut += 1;
        }
        let mut a = n.start;
        let mut first = true;
        for t in points.into_iter().chain(std::iter::once(end)) {
            let p = Note { start: a, len: t - a, slide: n.slide && first, ..n };
            out.push(p);
            if crossed {
                touched.push(p);
            }
            a = t;
            first = false;
        }
    }
    if cut == 0 {
        return bad("no picked note crosses the grid");
    }
    let what = match grid {
        Some(g) => format!("chopped {cut} note{} at {}", s(cut), super::beats_text(g)),
        None => format!("chopped {cut} note{} into {parts} parts", s(cut)),
    };
    Ok(Out { notes: out, touched, what })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Dir {
    Up,
    Down,
    UpDown,
    Random,
}

pub(super) fn dir_of(text: Option<&String>, allow_random: bool) -> CR<Dir> {
    match text.map(|t| py::lower(py::strip(t))).as_deref() {
        None | Some("up") => Ok(Dir::Up),
        Some("down") => Ok(Dir::Down),
        Some("updown") if allow_random => Ok(Dir::UpDown),
        Some("random") if allow_random => Ok(Dir::Random),
        Some(t) => bad(format!("dir '{t}': use {}", if allow_random { "up, down, updown or random" } else { "up or down" })),
    }
}

/// Turn each chord (picked notes that start together) into a run of single notes, `rate` apart,
/// over the chord's length.
pub(super) fn arp(notes: &[Note], w: &[usize], mid: &dyn Fn(&Note) -> i64, dir: Dir, rate: i64, seed: u64) -> CR<Out> {
    let groups = chords(notes, w, mid);
    if groups.is_empty() {
        return bad("no picked notes start together; arp turns a chord into a run");
    }
    let mut rng = Rng::new(seed);
    let all: Vec<usize> = groups.iter().flat_map(|(_, v)| v.iter().copied()).collect();
    let mut out = without(notes, &all);
    let mut touched = vec![];
    for (start, v) in &groups {
        let end = v.iter().map(|&i| notes[i].start + notes[i].len).max().unwrap_or(*start);
        let n = v.len();
        let mut last = usize::MAX;
        let mut k = 0usize;
        let mut t = *start;
        while t < end {
            let j = match dir {
                Dir::Up => k % n,
                Dir::Down => n - 1 - k % n,
                Dir::UpDown => {
                    let c = if n == 2 { 2 } else { 2 * n - 2 };
                    let j = k % c;
                    if j < n { j } else { c - j }
                }
                Dir::Random => {
                    let mut j = rng.below(n as u64) as usize;
                    if j == last && n > 1 {
                        j = (j + 1 + rng.below(n as u64 - 1) as usize) % n;
                    }
                    j
                }
            };
            last = j;
            let src = notes[v[j]];
            let p = Note { start: t, len: rate.min(end - t), slide: false, ..src };
            out.push(p);
            touched.push(p);
            k += 1;
            t += rate;
        }
    }
    let what = format!(
        "arpeggiated {} chord{} {} at {}",
        groups.len(),
        s(groups.len()),
        match dir {
            Dir::Up => "up",
            Dir::Down => "down",
            Dir::UpDown => "up and down",
            Dir::Random => "in random order",
        },
        super::beats_text(rate)
    );
    Ok(Out { notes: out, touched, what })
}

/// Start the notes of each chord one after another, `by` apart, low to high (up) or high to
/// low (down). The notes keep their ends, so they get shorter.
pub(super) fn strum(notes: &[Note], w: &[usize], mid: &dyn Fn(&Note) -> i64, dir: Dir, by: i64) -> CR<Out> {
    if by <= 0 {
        return bad("by must be longer than 0");
    }
    let groups = chords(notes, w, mid);
    if groups.is_empty() {
        return bad("no picked notes start together; strum offsets the notes of a chord");
    }
    let mut out = notes.to_vec();
    let mut touched = vec![];
    for (_, v) in &groups {
        let order: Vec<usize> = if dir == Dir::Down { v.iter().rev().copied().collect() } else { v.clone() };
        for (k, &i) in order.iter().enumerate() {
            let shift = by * k as i64;
            if shift >= notes[i].len {
                return bad(format!("strum of {} is longer than a chord note", super::beats_text(by * (order.len() as i64 - 1))));
            }
            out[i].start += shift;
            out[i].len -= shift;
            touched.push(out[i]);
        }
    }
    let what = format!("strummed {} chord{} {} by {}", groups.len(), s(groups.len()), if dir == Dir::Down { "down" } else { "up" }, super::beats_text(by));
    Ok(Out { notes: out, touched, what })
}

/// Make each picked note run to the start of the next picked note that starts later.
pub(super) fn legato(notes: &[Note], w: &[usize]) -> CR<Out> {
    let mut starts: Vec<i64> = w.iter().map(|&i| notes[i].start).collect();
    starts.sort();
    starts.dedup();
    let mut out = notes.to_vec();
    let mut touched = vec![];
    for &i in w {
        if let Some(&next) = starts.iter().find(|&&t| t > notes[i].start) {
            if out[i].len != next - notes[i].start {
                out[i].len = next - notes[i].start;
                touched.push(out[i]);
            }
        }
    }
    let k = touched.len();
    Ok(Out { notes: out, touched, what: format!("legato on {k} note{}", s(k)) })
}

/// Move starts by up to `time` ticks either way and velocities by up to `vel`, with a seeded
/// generator. Starts stay inside [0, limit - len].
pub(super) fn humanize(notes: &[Note], w: &[usize], time: i64, vel: i64, seed: u64, limit: i64) -> CR<Out> {
    if time == 0 && vel == 0 {
        return bad("humanize needs time= or vel= above 0");
    }
    let mut rng = Rng::new(seed);
    let mut out = notes.to_vec();
    let mut touched = vec![];
    for &i in w {
        let dt = rng.around(time);
        let dv = rng.around(vel);
        let n = &mut out[i];
        n.start = (n.start + dt).clamp(0, (limit - n.len).max(0));
        n.vel = (n.vel as i64 + dv).clamp(1, 127) as u8;
        touched.push(*n);
    }
    let k = w.len();
    let mut how = vec![];
    if time > 0 {
        how.push(format!("start by up to {}", super::beats_text(time)));
    }
    if vel > 0 {
        how.push(format!("velocity by up to {vel}"));
    }
    Ok(Out { notes: out, touched, what: format!("humanized {k} note{}: {} (seed {seed})", s(k), how.join(", ")) })
}

/// Mirror the picked notes in pitch (around the middle of their range) or in time (inside the
/// span they cover). `mid` gives a note's MIDI number; `set_mid` puts a new one in.
pub(super) fn flip(notes: &[Note], w: &[usize], in_time: bool, mid: &dyn Fn(&Note) -> i64, set_mid: &dyn Fn(&mut Note, i64)) -> CR<Out> {
    let mut out = notes.to_vec();
    let mut touched = vec![];
    if in_time {
        let lo = w.iter().map(|&i| notes[i].start).min().unwrap_or(0);
        let hi = w.iter().map(|&i| notes[i].start + notes[i].len).max().unwrap_or(0);
        for &i in w {
            out[i].start = lo + hi - (notes[i].start + notes[i].len);
            touched.push(out[i]);
        }
    } else {
        let lo = w.iter().map(|&i| mid(&notes[i])).min().unwrap_or(0);
        let hi = w.iter().map(|&i| mid(&notes[i])).max().unwrap_or(0);
        for &i in w {
            let m = lo + hi - mid(&notes[i]);
            set_mid(&mut out[i], m);
            touched.push(out[i]);
        }
    }
    let k = w.len();
    Ok(Out { notes: out, touched, what: format!("flipped {k} note{} in {}", s(k), if in_time { "time" } else { "pitch" }) })
}
