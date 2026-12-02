//! The options of `clip copy` that change the notes of the copies: `steps=`, `octave=`, `thin=`
//! (with `seed=`) and `flip`. `NoteChange::KEYS` and `FLAGS` are the words the command takes,
//! `parse` reads them and `apply` changes a list of copied clips, so any command that makes copies
//! can share them. The results are ordinary note text.

use super::repeats::key_at;
use super::roll::{seed_of, Rng};
use super::*;
use crate::roll::{self, Key, Meter, Note, Roll, TICKS_PER_BEAT};
use crate::song::Clip;

pub(super) struct NoteChange {
    steps: i64,
    octave: i64,
    thin: Option<f64>,
    seed: u64,
    flip: bool,
}

/// Lowest and highest base octave of a note clip.
const OCTAVES: (i64, i64) = (-1, 8);

fn whole(text: &str, what: &str, lo: i64, hi: i64) -> CR<i64> {
    match py::strip(text).trim_start_matches('+').parse::<i64>() {
        Ok(v) if (lo..=hi).contains(&v) => Ok(v),
        _ => bad(format!("{what} '{text}': give a whole number from {lo} to {hi}")),
    }
}

/// A clip's text, read, with what its copy's key and length need.
struct Copy {
    roll: Roll,
    key: Key,
    /// The bars the copy's note text lands on.
    meter: Meter,
    /// Notes that start at or after this tick are past the end of the clip and don't play.
    limit: i64,
}

impl NoteChange {
    pub const KEYS: [&'static str; 6] = ["track", "clip", "steps", "octave", "thin", "seed"];
    pub const FLAGS: [&'static str; 1] = ["flip"];

    /// The change the options ask for, or None when they ask for none. `copy` is false for
    /// `clip move`, which refuses them.
    pub fn parse(x: &Args, copy: bool) -> CR<Option<NoteChange>> {
        let asked = ["steps", "octave", "thin", "seed"].iter().any(|k| x.kv.contains_key(*k)) || x.fl.contains("flip");
        if !asked {
            return Ok(None);
        }
        if !copy {
            return bad("steps=, octave=, thin=, seed= and flip are for clip copy");
        }
        if x.kv.contains_key("seed") && !x.kv.contains_key("thin") {
            return bad("seed= goes with thin=");
        }
        let thin = match x.kv.get("thin") {
            None => None,
            Some(v) => Some(num(v, "thin", &["%"], Some(0.0), Some(100.0))?),
        };
        Ok(Some(NoteChange {
            steps: x.kv.get("steps").map(|v| whole(v, "steps", -48, 48)).transpose()?.unwrap_or(0),
            octave: x.kv.get("octave").map(|v| whole(v, "octave", -9, 9)).transpose()?.unwrap_or(0),
            thin,
            seed: seed_of(x.kv.get("seed"))?,
            flip: x.fl.contains("flip"),
        }))
    }

    /// Change the copies, each already at its destination. Returns the line that says what changed.
    pub fn apply(&self, song: &Song, copies: &mut [Clip], every_track: bool) -> CR<String> {
        if every_track {
            // `*` takes the audio and the patterns along as they are; only the notes change
            let mut notes: Vec<Clip> = copies.iter().filter(|c| c.is_note()).cloned().collect();
            if notes.is_empty() {
                return bad("steps=, octave=, thin= and flip change notes; no note clips start in those bars");
            }
            let said = self.apply(song, &mut notes, false)?;
            for (c, n) in copies.iter_mut().filter(|c| c.is_note()).zip(notes) {
                *c = n;
            }
            return Ok(said);
        }
        let tm = song.timing();
        if let Some(c) = copies.iter().find(|c| !c.is_note()) {
            let kind = if c.is_pattern() { "a pattern" } else { "an audio" };
            return bad(format!("steps=, octave=, thin= and flip change notes; the {} clip at bar {} is {kind} clip", c.track, c.bars[0]));
        }
        let mut read = vec![];
        for c in copies.iter() {
            let Some(key) = key_at(song, c) else {
                return bad("note clips need the song key: song key=\"F minor\"");
            };
            let meter = song.clip_meter(c);
            let r = roll::parse_on(c.notes.as_deref().unwrap_or(""), &meter, roll::Fit::Loaded).map_err(|e| CmdError::Bad(format!("notes: {e}")))?;
            let limit = (super::cmds::clip_len(&tm, c) * TICKS_PER_BEAT as f64).round() as i64;
            read.push(Copy { roll: Roll { bars: r.bars, notes: roll::sorted(&r.notes, &key, c.octave) }, key, meter, limit });
        }
        let mut said = vec![];
        if self.steps != 0 {
            said.push(format!("steps={}", self.steps));
        }
        if self.octave != 0 {
            said.push(format!("octave={}", self.octave));
        }
        if let Some(p) = self.thin {
            let (mut gone, mut total) = (0, 0);
            for r in read.iter_mut() {
                let (kept, removed, of) = thin(&r.roll.notes, &r.meter, r.limit, p, self.seed);
                r.roll.notes = kept;
                gone += removed;
                total += of;
            }
            said.push(format!("thin={} (removed {gone} of {total} notes)", py::g(p)));
        }
        if self.flip {
            flip(copies, &mut read, &tm);
            said.push("flip".to_string());
        }
        for (c, r) in copies.iter_mut().zip(read.iter_mut()) {
            let oct = c.octave + self.octave;
            if !(OCTAVES.0..=OCTAVES.1).contains(&oct) {
                return bad(format!("octave={}: the {} clip at bar {} would be at octave {oct}; octaves run {} to {}", self.octave, c.track, c.bars[0], OCTAVES.0, OCTAVES.1));
            }
            for n in r.roll.notes.iter_mut() {
                // the pitch in the old octave, moved, then read at the new one: only the base changes
                n.pitch = r.key.step(&n.pitch, c.octave, self.steps);
                if !(0..=127).contains(&r.key.midi(&n.pitch, oct)) {
                    return bad(format!("a note of the {} clip at bar {} would go past the MIDI range (C-1 to G9)", c.track, c.bars[0]));
                }
            }
            c.octave = oct;
            c.notes = Some(roll::write_on(&r.meter, r.roll.bars, &roll::sorted(&r.roll.notes, &r.key, oct), &[]));
        }
        Ok(format!("changed the copies: {}", said.join(" ")))
    }
}

/// How firmly a tick sits in its bar (`meter`): the first beat, the other beats, the eighths, the rest.
fn firmness(meter: &Meter, start: i64) -> u32 {
    let t = meter.bar_at(start).1;
    match () {
        _ if t == 0 => 3,
        _ if t % TICKS_PER_BEAT == 0 => 2,
        _ if t % (TICKS_PER_BEAT / 2) == 0 => 1,
        _ => 0,
    }
}

/// How much velocity and place count against the seeded nudge: one step of firmness is worth a
/// quarter of the full velocity range, the nudge at most a tenth of it.
const FIRM_WEIGHT: f64 = 0.25;
const NUDGE: f64 = 0.1;

/// Remove `percent` of the notes that play (the ones before `limit`), the weakest and most
/// off-beat first. The first note of each bar stays. Returns the notes kept (in the same order),
/// how many went and how many could have.
fn thin(notes: &[Note], meter: &Meter, limit: i64, percent: f64, seed: u64) -> (Vec<Note>, usize, usize) {
    let playing: Vec<usize> = (0..notes.len()).filter(|&i| notes[i].start < limit).collect();
    let want = (playing.len() as f64 * percent / 100.0).round() as usize;
    // the first note of a bar; of a chord there, the strongest
    let mut firsts: BTreeSet<usize> = BTreeSet::new();
    let mut per_bar: std::collections::BTreeMap<i64, usize> = std::collections::BTreeMap::new();
    for &i in &playing {
        let bar = meter.bar_at(notes[i].start).0;
        match per_bar.get(&bar) {
            Some(&j) if (notes[j].start, -(notes[j].vel as i64)) <= (notes[i].start, -(notes[i].vel as i64)) => {}
            _ => {
                per_bar.insert(bar, i);
            }
        }
    }
    firsts.extend(per_bar.values());
    let mut rng = Rng::new(seed);
    let mut ranked: Vec<(f64, usize)> = playing
        .iter()
        .filter(|i| !firsts.contains(i))
        .map(|&i| {
            let nudge = (rng.next() >> 11) as f64 / (1u64 << 53) as f64 * NUDGE;
            (notes[i].vel as f64 / 127.0 + firmness(meter, notes[i].start) as f64 * FIRM_WEIGHT + nudge, i)
        })
        .collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let gone: BTreeSet<usize> = ranked.iter().take(want).map(|x| x.1).collect();
    let kept = notes.iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, n)| *n).collect();
    (kept, gone.len(), playing.len())
}

/// Play the copies' note sequence backwards in pitch: every note keeps its place, length and
/// velocity and takes the pitch of the note at the same distance from the other end. Copies are
/// taken in song order, so a phrase split over several clips reverses as one phrase.
fn flip(copies: &[Clip], read: &mut [Copy], tm: &crate::timing::Timing) {
    let mut order: Vec<usize> = (0..copies.len()).collect();
    order.sort_by(|&a, &b| super::cmds::clip_start(tm, &copies[a]).total_cmp(&super::cmds::clip_start(tm, &copies[b])));
    let mut slots: Vec<(usize, usize)> = vec![];
    for &c in &order {
        let (notes, limit) = (&read[c].roll.notes, read[c].limit);
        slots.extend((0..notes.len()).filter(|&i| notes[i].start < limit).map(|i| (c, i)));
    }
    let pitches: Vec<i64> = slots.iter().map(|&(c, i)| read[c].key.midi(&read[c].roll.notes[i].pitch, copies[c].octave)).collect();
    for (&(c, i), m) in slots.iter().zip(pitches.iter().rev()) {
        let oct = copies[c].octave;
        let p = read[c].key.spell(*m, oct);
        read[c].roll.notes[i].pitch = p;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roll::{Note, Pitch};

    fn note(start: i64, vel: u8, degree: i64) -> Note {
        let mut n = Note::plain(start, 12, Pitch { degree, alter: 0, octave: 0, explicit: false });
        n.vel = vel;
        n
    }

    #[test]
    fn thin_takes_the_weakest_off_beat_notes_and_keeps_the_first_of_each_bar() {
        let notes: Vec<Note> = vec![
            note(0, 30, 1),   // first of the bar, weak: stays
            note(24, 100, 2), // off the beat
            note(48, 100, 3), // on the beat
            note(60, 40, 4),  // off the beat and weak: goes first
            note(96, 100, 5),
        ];
        let (kept, gone, of) = thin(&notes, &Meter::common(), 192, 20.0, 1);
        assert_eq!((gone, of, kept.len()), (1, 5, 4));
        assert!(!kept.iter().any(|n| n.start == 60), "{kept:?}");
        // even at 100% each bar keeps its first note
        let (kept, gone, _) = thin(&notes, &Meter::common(), 192, 100.0, 1);
        assert_eq!((gone, kept.len(), kept[0].start), (4, 1, 0));
    }

    #[test]
    fn thin_is_the_same_every_time_and_the_seed_changes_it() {
        let notes: Vec<Note> = (0..32).map(|i| note(i * 6, 100, 1 + i % 7)).collect();
        let a = thin(&notes, &Meter::common(), 192, 50.0, 1).0;
        assert_eq!(a, thin(&notes, &Meter::common(), 192, 50.0, 1).0);
        assert_ne!(a, thin(&notes, &Meter::common(), 192, 50.0, 2).0);
    }

    #[test]
    fn thin_leaves_notes_past_the_clip_out_of_the_count() {
        let notes = vec![note(0, 100, 1), note(24, 100, 2), note(192, 100, 3), note(216, 100, 4)];
        let (kept, gone, of) = thin(&notes, &Meter::common(), 192, 100.0, 1);
        assert_eq!((gone, of, kept.len()), (1, 2, 3));
    }
}
