//! The channel arpeggiator: held notes become a run of single notes on a tempo-synced grid.
//!
//! `ArpSpec::pick` is the one rule for which key plays on step `n`; the song mapping uses it to
//! turn note clips into arpeggio notes (`songrender::mapping`), and `ArpLive` uses it for live
//! input (MIDI thru, auditioning) inside the node, so a played run and a rendered run follow the
//! same grid and the same pattern. Nothing here allocates once built.

use crate::device::Event;
use crate::time::TempoMap;

/// Most notes held at once; more are ignored.
pub const MAX_HELD: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Up,
    Down,
    UpDown,
    /// A seeded pick for every step: the same seed gives the same run.
    Random,
    /// The order the notes were pressed (the clip's note order for a clip).
    Played,
}

impl Mode {
    pub const NAMES: [&'static str; 5] = ["up", "down", "updown", "random", "played"];
    pub fn parse(s: &str) -> Option<Mode> {
        Some(match s {
            "up" => Mode::Up,
            "down" => Mode::Down,
            "updown" => Mode::UpDown,
            "random" => Mode::Random,
            "played" => Mode::Played,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// The arpeggiator's settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArpSpec {
    pub mode: Mode,
    /// A step in beats (quarter notes).
    pub rate: f64,
    /// How much of a step the note sounds, 0.05..1.
    pub gate: f64,
    /// 1..4
    pub octaves: u8,
    pub seed: u32,
}

/// A step length in beats from a note value: `1/16`, `1/8t` (triplet), `1/4d` (dotted).
pub fn parse_rate(s: &str) -> Option<f64> {
    let (body, k) = match s.as_bytes().last()? {
        b't' => (&s[..s.len() - 1], 2.0 / 3.0),
        b'd' => (&s[..s.len() - 1], 1.5),
        _ => (s, 1.0),
    };
    let (a, b) = body.split_once('/')?;
    if a != "1" {
        return None;
    }
    let n: u32 = b.parse().ok()?;
    if ![1, 2, 4, 8, 16, 32, 64].contains(&n) {
        return None;
    }
    Some(4.0 / n as f64 * k)
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

impl ArpSpec {
    /// The key that plays on step `n` (counted from the first step after the notes were
    /// pressed), and the held key it comes from. `held` is in the order the notes were pressed.
    pub fn pick(&self, held: &[u8], n: u64) -> Option<(u8, u8)> {
        let c = held.len().min(MAX_HELD);
        if c == 0 {
            return None;
        }
        let mut b = [0u8; MAX_HELD];
        b[..c].copy_from_slice(&held[..c]);
        let mut l = c;
        match self.mode {
            Mode::Down => b[..c].sort_unstable_by(|x, y| y.cmp(x)),
            Mode::Played => {}
            _ => b[..c].sort_unstable(),
        }
        // one entry per key
        let mut w = 0;
        for r in 0..l {
            if !b[..w].contains(&b[r]) {
                b[w] = b[r];
                w += 1;
            }
        }
        l = w;
        let oct = self.octaves.clamp(1, 4) as u64;
        let total = l as u64 * oct;
        let i = match self.mode {
            Mode::UpDown => {
                let period = if total <= 1 { 1 } else { 2 * total - 2 };
                let j = n % period;
                if j < total {
                    j
                } else {
                    period - j
                }
            }
            Mode::Random => splitmix(self.seed as u64 ^ n.wrapping_mul(0xD6E8_FEB8_6659_FD93)) % total,
            _ => n % total,
        };
        let (o, k) = if self.mode == Mode::Down { (oct - 1 - i / l as u64, i % l as u64) } else { (i / l as u64, i % l as u64) };
        let src = b[k as usize];
        let mut key = src as u32 + 12 * o as u32;
        while key > 127 {
            key -= 12;
        }
        Some((key as u8, src))
    }
}

#[derive(Clone, Copy)]
struct Held {
    key: u8,
    channel: u8,
    velocity: f32,
}

/// A note the arpeggiator has started and not yet ended.
#[derive(Clone, Copy)]
struct Playing {
    key: u8,
    channel: u8,
    id: u32,
    /// Timeline frame it ends on.
    off: i64,
}

const FIRST_ID: u32 = 0xA000_0000;

/// The arpeggiator for live input on one instrument. Held notes come in through `input`;
/// `run` writes the arpeggio notes of one block. The grid is the song's beats while the
/// transport plays and a free-running clock, on the same tempo map, while it is stopped.
pub struct ArpLive {
    spec: ArpSpec,
    held: [Held; MAX_HELD],
    nheld: usize,
    step: u64,
    fresh: bool,
    playing: Option<Playing>,
    next_id: u32,
    clock: i64,
}

impl ArpLive {
    pub fn new(spec: ArpSpec) -> ArpLive {
        ArpLive { spec, held: [Held { key: 0, channel: 0, velocity: 0.0 }; MAX_HELD], nheld: 0, step: 0, fresh: true, playing: None, next_id: FIRST_ID, clock: 0 }
    }
    pub fn spec(&self) -> &ArpSpec {
        &self.spec
    }
    /// Take a note event in. True: the arpeggiator has it (a note on or off); anything else
    /// is not its to take.
    pub fn input(&mut self, e: &Event) -> bool {
        match *e {
            Event::NoteOn { key, velocity, channel, .. } => {
                if self.nheld < MAX_HELD {
                    self.held[self.nheld] = Held { key, channel, velocity };
                    self.nheld += 1;
                }
                true
            }
            Event::NoteOff { key, channel, .. } => {
                if let Some(i) = (0..self.nheld).find(|&i| self.held[i].key == key && self.held[i].channel == channel) {
                    self.held.copy_within(i + 1..self.nheld, i);
                    self.nheld -= 1;
                }
                true
            }
            Event::AllNotesOff { .. } => {
                self.nheld = 0;
                false
            }
            _ => false,
        }
    }

    /// The arpeggio notes for the block of `n` frames. `at`: the timeline frame the block
    /// starts on while the transport plays (None: stopped).
    pub fn run(&mut self, tempo: &TempoMap, at: Option<i64>, n: usize, push: &mut impl FnMut(Event)) {
        let clock = at.unwrap_or(self.clock);
        self.clock = clock + n as i64;
        let end = clock + n as i64;
        let rate = self.spec.rate;
        if self.nheld == 0 {
            if let Some(p) = self.playing.take() {
                push(Event::NoteOff { offset: 0, key: p.key, channel: p.channel, id: p.id, velocity: 0.0 });
            }
            self.fresh = true;
            return;
        }
        let beat0 = tempo.beat_of_frame(clock as f64);
        let mut k = (beat0 / rate).floor() as i64 - 1;
        loop {
            let sf = tempo.frame_of_beat(k as f64 * rate).round() as i64;
            if sf >= end {
                break;
            }
            k += 1;
            if sf < clock {
                continue;
            }
            if let Some(p) = self.playing.take() {
                push(Event::NoteOff { offset: (p.off.clamp(clock, sf) - clock) as u32, key: p.key, channel: p.channel, id: p.id, velocity: 0.0 });
            }
            let mut keys = [0u8; MAX_HELD];
            for i in 0..self.nheld {
                keys[i] = self.held[i].key;
            }
            self.step = if self.fresh { 0 } else { self.step + 1 };
            self.fresh = false;
            let Some((key, src)) = self.spec.pick(&keys[..self.nheld], self.step) else { continue };
            let h = self.held[..self.nheld].iter().find(|h| h.key == src).copied().unwrap_or(self.held[0]);
            let id = self.next_id;
            self.next_id = if id == u32::MAX { FIRST_ID } else { id + 1 };
            let off = tempo.frame_of_beat((k - 1) as f64 * rate + self.spec.gate * rate).round() as i64;
            push(Event::NoteOn { offset: (sf - clock) as u32, key, velocity: h.velocity, channel: h.channel, id });
            self.playing = Some(Playing { key, channel: h.channel, id, off: off.max(sf + 1) });
        }
        if let Some(p) = self.playing {
            if p.off < end {
                push(Event::NoteOff { offset: (p.off.max(clock) - clock) as u32, key: p.key, channel: p.channel, id: p.id, velocity: 0.0 });
                self.playing = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(mode: Mode) -> ArpSpec {
        ArpSpec { mode, rate: 0.25, gate: 0.5, octaves: 1, seed: 7 }
    }

    fn run(s: &ArpSpec, held: &[u8], n: u64) -> Vec<u8> {
        (0..n).map(|i| s.pick(held, i).unwrap().0).collect()
    }

    #[test]
    fn rates() {
        assert_eq!(parse_rate("1/4"), Some(1.0));
        assert_eq!(parse_rate("1/16"), Some(0.25));
        assert_eq!(parse_rate("1/8t"), Some(0.5 * 2.0 / 3.0));
        assert_eq!(parse_rate("1/4d"), Some(1.5));
        assert_eq!(parse_rate("1/5"), None);
        assert_eq!(parse_rate("2/4"), None);
    }

    #[test]
    fn the_modes_walk_the_notes() {
        let held = [64, 60, 67];
        assert_eq!(run(&spec(Mode::Up), &held, 7), [60, 64, 67, 60, 64, 67, 60]);
        assert_eq!(run(&spec(Mode::Down), &held, 4), [67, 64, 60, 67]);
        assert_eq!(run(&spec(Mode::UpDown), &held, 8), [60, 64, 67, 64, 60, 64, 67, 64]);
        assert_eq!(run(&spec(Mode::Played), &held, 4), [64, 60, 67, 64]);
        let mut s = spec(Mode::Up);
        s.octaves = 2;
        assert_eq!(run(&s, &[60, 64], 5), [60, 64, 72, 76, 60]);
        s.mode = Mode::Down;
        assert_eq!(run(&s, &[60, 64], 5), [76, 72, 64, 60, 76]);
    }

    #[test]
    fn random_repeats_with_its_seed() {
        let held = [60, 64, 67, 71];
        let a = run(&spec(Mode::Random), &held, 32);
        assert_eq!(a, run(&spec(Mode::Random), &held, 32));
        let mut other = spec(Mode::Random);
        other.seed = 8;
        assert_ne!(a, run(&other, &held, 32));
        assert!(a.iter().all(|k| held.contains(k)));
        assert!(a.iter().collect::<std::collections::HashSet<_>>().len() > 1);
    }

    #[test]
    fn live_steps_land_on_the_grid() {
        let tempo = TempoMap::constant(48000.0, 120.0);
        let mut a = ArpLive::new(ArpSpec { mode: Mode::Up, rate: 0.5, gate: 0.5, octaves: 1, seed: 0 });
        for k in [60u8, 64] {
            a.input(&Event::NoteOn { offset: 0, key: k, velocity: 0.8, channel: 0, id: 1 });
        }
        let mut ev = vec![];
        // 120 bpm: a half beat is 12000 frames
        for blk in 0..10 {
            a.run(&tempo, Some(blk * 4800), 4800, &mut |e| ev.push((blk * 4800 + e.offset() as i64, e)));
        }
        let ons: Vec<(i64, u8)> = ev.iter().filter_map(|(t, e)| if let Event::NoteOn { key, .. } = e { Some((*t, *key)) } else { None }).collect();
        assert_eq!(ons, [(0, 60), (12000, 64), (24000, 60), (36000, 64)]);
        let offs: Vec<i64> = ev.iter().filter_map(|(t, e)| if let Event::NoteOff { .. } = e { Some(*t) } else { None }).collect();
        assert_eq!(offs, [6000, 18000, 30000, 42000]);
    }
}
