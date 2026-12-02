//! MIDI export: a song's note clips and patterns as a Standard MIDI File (`export midi`, the
//! export dialog's MIDI file).
//!
//! Format 1, 480 ticks to a quarter note (as `compose.Song.export_midi` writes). The first track
//! carries the song's name, its tempo changes, its time signatures and its markers; then one
//! track per song track (plain tracks only, in the song's order), named like it. A tempo ramp is
//! written as a tempo event on each beat of the ramp, so it follows the curve in steps.
//!
//! What is written, for the bars `first..=last` (the first bar's start is tick 0):
//! - each note of a note clip, repeated to fill the clip and cut at its end and at the range,
//!   with the clip's octave and velocity (the clip's velocity times the note's); muted notes and
//!   muted clips are left out; a slide note holds the note before it up to its start;
//! - each hit of a pattern at every bar it is placed: a General MIDI drum note by the row's
//!   sample name (kick 36, snare 38, closed hat 42, ...) on channel 10, as long as the hit plays.
//!
//! Audio clips are not notes and are not written.

use crate::pattern;
use crate::roll;
use crate::song::{Song, Track};

/// Ticks to a quarter note.
pub const TICKS: i64 = 480;
/// The drum channel (channel 10, counted from 1).
const DRUMS: u8 = 9;

/// The file and what is in it.
#[derive(Debug, Clone)]
pub struct Midi {
    pub bytes: Vec<u8>,
    pub notes: usize,
    /// Tracks written after the first (the song's tracks).
    pub tracks: usize,
}

#[derive(Clone, Debug, PartialEq)]
struct N {
    /// Beats from the range start.
    start: f64,
    len: f64,
    key: u8,
    vel: u8,
    /// The note off velocity (0: the default).
    rel: u8,
    chan: u8,
}

/// General MIDI drum notes by words in a sample's name, then the free ones in this order.
const GM: [(&str, u8); 14] = [
    ("kick", 36), ("snare", 38), ("clap", 39), ("rim", 37), ("open", 46), ("hat", 42), ("hh", 42),
    ("tom", 45), ("crash", 49), ("ride", 51), ("cowbell", 56), ("shaker", 70), ("perc", 60), ("conga", 63),
];
const GM_FREE: [u8; 12] = [36, 38, 42, 46, 39, 37, 41, 43, 45, 49, 51, 56];

/// The MIDI note of each pattern row's sample on one track: by its name, else the next free note.
fn drum_key(name: &str, used: &mut Vec<(String, u8)>) -> u8 {
    if let Some((_, k)) = used.iter().find(|(n, _)| n == name) {
        return *k;
    }
    let low = name.to_lowercase();
    let by_name = GM.iter().find(|(w, _)| low.contains(w)).map(|(_, k)| *k).filter(|k| !used.iter().any(|(_, u)| u == k));
    let k = by_name
        .or_else(|| GM_FREE.iter().copied().find(|k| !used.iter().any(|(_, u)| u == k)))
        .unwrap_or(60 + used.len() as u8 % 60);
    used.push((name.to_string(), k));
    k
}

fn vlq(out: &mut Vec<u8>, mut v: u64) {
    let mut b = [0u8; 10];
    let mut n = 0;
    loop {
        b[n] = (v & 0x7f) as u8 | if n > 0 { 0x80 } else { 0 };
        n += 1;
        v >>= 7;
        if v == 0 {
            break;
        }
    }
    out.extend(b[..n].iter().rev());
}

/// One track's events: (tick, order at a tick, bytes after the delta time).
struct Events(Vec<(i64, u8, Vec<u8>)>);

impl Events {
    fn meta(&mut self, tick: i64, order: u8, kind: u8, data: &[u8]) {
        let mut e = vec![0xff, kind];
        vlq(&mut e, data.len() as u64);
        e.extend(data);
        self.0.push((tick, order, e));
    }
    /// The MTrk chunk, sorted by tick (stable, so events at a tick keep their order).
    fn chunk(mut self) -> Vec<u8> {
        self.0.sort_by_key(|e| (e.0, e.1));
        let mut body = vec![];
        let mut last = 0;
        for (t, _, e) in &self.0 {
            vlq(&mut body, (*t - last).max(0) as u64);
            last = *t;
            body.extend(e);
        }
        vlq(&mut body, 0);
        body.extend([0xff, 0x2f, 0x00]);
        let mut out = b"MTrk".to_vec();
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
        out
    }
}

fn tick(beats: f64) -> i64 {
    (beats * TICKS as f64).round() as i64
}

/// The notes of the song's note clips on `track`, in beats from `win0`, cut to `win0..win1`.
fn clip_notes(song: &Song, track: &str, chan: u8, win0: f64, win1: f64) -> Result<Vec<N>, String> {
    let tm = song.timing();
    let mut out = vec![];
    for c in song.clips.iter().filter(|c| c.track == track && c.is_note() && !c.mute) {
        if song.clip_key(c).is_empty() {
            return Err("set the song key first (song key=\"F minor\"): the note text is scale degrees".into());
        }
        let key = roll::Key::parse(song.clip_key(c))?;
        let feel = song.clip_feel(c);
        let text = roll::Text::read(c.notes.as_deref().unwrap_or(""))?;
        let meter = song.clip_meter(c);
        let c0 = tm.beat_at(c.bars[0] as f64) + c.beat.v - 1.0;
        let clip_beats = match c.beats {
            Some(b) => b.v,
            None => tm.beat_at((c.bars[1] + 1) as f64) - c0,
        };
        let nb = text.bars();
        let tpb = roll::TICKS_PER_BEAT as f64;
        for vi in 0..text.voice_count() {
            let cells = text.cells(vi);
            let mut line: Vec<N> = vec![];
            let mut rep = 0i64;
            loop {
                // each pass of the text on the bars it lands on (in 4/4, rep * bars * 4 beats)
                let p0 = meter.start(rep * nb);
                let pat0 = p0 as f64 / tpb;
                if pat0 >= clip_beats - 1e-9 {
                    break;
                }
                for e in &text.lay(vi, &meter, rep * nb) {
                    let b0 = pat0 + (e.start - p0) as f64 / tpb;
                    if b0 >= clip_beats - 1e-9 {
                        break;
                    }
                    if e.mute {
                        continue;
                    }
                    let (b1, d) = feel.place(&meter, &cells, e, b0, clip_beats);
                    if b1 >= clip_beats - 1e-9 {
                        break;
                    }
                    let pitch = key.midi(&e.pitch, c.octave);
                    if !(0..=127).contains(&pitch) {
                        return Err(format!("note clip on {}: note {pitch} is outside MIDI 0..127", c.track));
                    }
                    if e.slide {
                        if let Some(p) = line.last_mut() {
                            if p.start + p.len < c0 + b1 - win0 {
                                p.len = c0 + b1 - win0 - p.start;
                            }
                        }
                    }
                    let vel = (c.velocity as f64 / 127.0 * feel.velocity(&meter, &cells, e) as f64).round().clamp(1.0, 127.0) as u8;
                    line.push(N { start: c0 + b1 - win0, len: d, key: pitch as u8, vel, rel: e.rel, chan });
                }
                rep += 1;
            }
            out.extend(line);
        }
    }
    cut(out, win1 - win0)
}

/// Notes cut to `0..len` beats: the ones that end before 0 or start after `len` go.
fn cut(notes: Vec<N>, len: f64) -> Result<Vec<N>, String> {
    Ok(notes
        .into_iter()
        .filter_map(|mut n| {
            let end = (n.start + n.len).min(len);
            if n.start < 0.0 {
                n.start = 0.0;
            }
            n.len = end - n.start;
            (n.start < len - 1e-9 && n.len > 1e-9).then_some(n)
        })
        .collect())
}

/// The hits of the song's patterns on `track`, as drum notes.
fn pattern_notes(song: &Song, track: &str, win0: f64, win1: f64) -> Result<Vec<N>, String> {
    let tm = song.timing();
    let mut out = vec![];
    let mut used: Vec<(String, u8)> = vec![];
    for p in &song.patterns {
        let hits = pattern::hits(p)?;
        for &at in &p.placed {
            let clips = pattern::clips_at(p, at)?;
            for (h, c) in hits.iter().zip(&clips) {
                let row = &p.rows[h.row];
                if row.track != track {
                    continue;
                }
                let key = drum_key(&row.sample, &mut used);
                let start = tm.beat_at(c.bars[0] as f64) + c.beat.v - 1.0 - win0;
                out.push(N { start, len: c.beats.map(|b| b.v).unwrap_or(h.len), key, vel: h.vel.max(1), rel: 0, chan: DRUMS });
            }
        }
        for c in song.clips.iter().filter(|c| c.pattern == p.name) {
            for (h, a) in pattern::hits_of_clip(song, &tm, c)? {
                if p.rows[h.row].track != track {
                    continue;
                }
                let key = drum_key(&p.rows[h.row].sample, &mut used);
                let start = tm.beat_at(a.bars[0] as f64) + a.beat.v - 1.0 - win0;
                out.push(N { start, len: a.beats.map(|b| b.v).unwrap_or(h.len), key, vel: h.vel.max(1), rel: 0, chan: DRUMS });
            }
        }
    }
    cut(out, win1 - win0)
}

/// The tempo events from the range start: (beat from the start, microseconds to a quarter note).
/// A ramp is a step on each beat of it, at the tempo half way through the step.
fn tempo_events(song: &Song, win0: f64, win1: f64) -> Vec<(f64, f64)> {
    let tm = song.timing();
    let mut ev: Vec<(f64, f64)> = vec![(win0, tm.bpm_at_beat(win0 + 1e-9))];
    let mut prev_bar = 1;
    for m in &song.tempos {
        let end = tm.beat_at(m.bar as f64);
        if m.ramp {
            let mut b = tm.beat_at(prev_bar as f64);
            while b < end - 1e-9 {
                let top = (b + 1.0).min(end);
                ev.push((b, tm.bpm_at_beat((b + top) / 2.0)));
                b += 1.0;
            }
        }
        ev.push((end, tm.bpm_at_beat(end + 1e-9)));
        prev_bar = m.bar;
    }
    ev.retain(|(b, _)| *b >= win0 - 1e-9 && *b < win1 - 1e-9);
    ev.sort_by(|a, b| a.0.total_cmp(&b.0));
    // one event a tick (the last), and none that repeats the tempo before it
    let mut out: Vec<(i64, u32)> = vec![];
    for (b, bpm) in ev {
        let t = tick(b - win0);
        let us = (60_000_000.0 / bpm).round() as u32;
        if out.last().map(|l| l.0 == t).unwrap_or(false) {
            out.pop();
        }
        if out.last().map(|l| l.1 != us).unwrap_or(true) {
            out.push((t, us));
        }
    }
    out.into_iter().map(|(t, us)| (t as f64 / TICKS as f64, us as f64)).collect()
}

/// Write bars `first..=last` of the song as a MIDI file.
pub fn export(song: &Song, first: i64, last: i64) -> Result<Midi, String> {
    if first < 1 || last < first || last > song.info.bars {
        return Err(format!("bars {first}-{last} are not in the song (1-{})", song.info.bars));
    }
    let tm = song.timing();
    let (win0, win1) = (tm.beat_at(first as f64), tm.beat_at((last + 1) as f64));
    let flat = pattern::flat(song)?;

    // the first track: name, tempo, time signature, markers
    let mut head = Events(vec![]);
    head.meta(0, 0, 0x03, song.info.name.as_bytes());
    for (b, us) in tempo_events(song, win0, win1) {
        let us = us as u32;
        head.meta(tick(b), 1, 0x51, &us.to_be_bytes()[1..]);
    }
    let sig = |tick_at: i64, n: u32, d: u32, head: &mut Events| {
        let dd = d.max(1).trailing_zeros() as u8;
        head.meta(tick_at, 1, 0x58, &[n.min(255) as u8, dd, 24, 8]);
    };
    let (n0, d0) = tm.sig_at_bar(first);
    sig(0, n0, d0, &mut head);
    for m in song.sigs.iter().filter(|m| m.bar > first && m.bar <= last) {
        sig(tick(tm.beat_at(m.bar as f64) - win0), m.num as u32, m.den as u32, &mut head);
    }
    for m in song.markers.iter().filter(|m| m.bar >= first && m.bar <= last) {
        head.meta(tick(tm.beat_at(m.bar as f64) - win0), 2, 0x06, m.name.as_bytes());
    }

    let plain: Vec<&Track> = song.tracks.iter().filter(|t| t.kind == "track").collect();
    let mut chunks = vec![head.chunk()];
    let mut total = 0;
    let mut chan = 0u8;
    for t in &plain {
        let drums = song.instrument(&t.name).map(|p| p.id == "builtin:drums").unwrap_or(false);
        let ch = if drums {
            DRUMS
        } else {
            if chan == DRUMS {
                chan += 1;
            }
            let c = chan;
            chan = (chan + 1) % 16;
            c
        };
        let mut notes = clip_notes(&flat, &t.name, ch, win0, win1)?;
        notes.extend(pattern_notes(song, &t.name, win0, win1)?);
        total += notes.len();
        let mut ev = Events(vec![]);
        ev.meta(0, 0, 0x03, t.name.as_bytes());
        for n in &notes {
            let (on, off) = (tick(n.start), tick(n.start + n.len).max(tick(n.start) + 1));
            ev.0.push((on, 2, vec![0x90 | n.chan, n.key, n.vel]));
            // a note off goes before the note on of the same tick, so a repeated key sounds again
            ev.0.push((off, 1, vec![0x80 | n.chan, n.key, n.rel]));
        }
        chunks.push(ev.chunk());
    }

    let mut bytes = b"MThd".to_vec();
    bytes.extend(6u32.to_be_bytes());
    bytes.extend(1u16.to_be_bytes());
    bytes.extend((chunks.len() as u16).to_be_bytes());
    bytes.extend((TICKS as u16).to_be_bytes());
    for c in chunks {
        bytes.extend(c);
    }
    Ok(Midi { bytes, notes: total, tracks: plain.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_length_numbers() {
        let mut v = vec![];
        for (n, want) in [(0u64, vec![0u8]), (127, vec![0x7f]), (128, vec![0x81, 0x00]), (480, vec![0x83, 0x60]), (0x0fff_ffff, vec![0xff, 0xff, 0xff, 0x7f])] {
            v.clear();
            vlq(&mut v, n);
            assert_eq!(v, want, "{n}");
        }
    }

    #[test]
    fn drum_notes_by_name_then_free() {
        let mut used = vec![];
        assert_eq!(drum_key("kick_56", &mut used), 36);
        assert_eq!(drum_key("snare_a", &mut used), 38);
        assert_eq!(drum_key("kick_56", &mut used), 36);
        assert_eq!(drum_key("weird", &mut used), 42);
        // a second kick sample takes a free note
        assert_eq!(drum_key("kick_b", &mut used), 46);
    }
}
