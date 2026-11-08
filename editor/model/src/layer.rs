//! Layer and split tracks, and the channel arpeggiator's settings (docs/model.md, "Layer tracks"
//! and "Arpeggiator").
//!
//! A track with a `layer` list plays no sound of its own: its note clips play on the instrument
//! tracks it names, each with its own level and optional key and velocity range. A split is a
//! layer whose links have key ranges. The song file keeps both as plain tables on the track
//! (`layer = [{ track = "pad", db = -3.0, low = 36, high = 59 }]`), so the Python twin reads and
//! writes them untouched. Here they are checked and read as values.

use crate::edit::note_number;
use crate::py::PyVal;
use crate::song::{fail, Track, R};
use engine::arp::{parse_rate, ArpSpec, Mode};
use indexmap::IndexMap;

pub const LINK_KEYS: [&str; 6] = ["track", "db", "low", "high", "vel_low", "vel_high"];
pub const ARP_KEYS: [&str; 5] = ["mode", "rate", "gate", "octaves", "seed"];
pub const ARP_DEFAULTS: (&str, &str, f64, i64) = ("up", "1/16", 0.8, 1);
/// Lowest and highest level of a link, in dB.
pub const LEVEL_RANGE: (f64, f64) = (-60.0, 12.0);
pub const GATE_RANGE: (f64, f64) = (0.05, 1.0);

/// One child of a layer track.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub track: String,
    /// Level for this child: the notes' velocity is scaled by it.
    pub db: f64,
    pub low: u8,
    pub high: u8,
    pub vel_low: u8,
    pub vel_high: u8,
}

impl Link {
    pub fn new(track: &str) -> Link {
        Link { track: track.into(), db: 0.0, low: 0, high: 127, vel_low: 1, vel_high: 127 }
    }

    /// Whether a note (MIDI key, velocity 0..1) goes to this child.
    pub fn accepts(&self, key: u8, vel: f32) -> bool {
        let v = (vel * 127.0).round().clamp(0.0, 127.0) as u8;
        (self.low..=self.high).contains(&key) && (self.vel_low..=self.vel_high).contains(&v)
    }

    /// The velocity a note reaches the child with (0..1).
    pub fn velocity(&self, vel: f32) -> f32 {
        if self.db == 0.0 {
            return vel;
        }
        (vel as f64 * 10f64.powf(self.db / 20.0)).clamp(0.0, 1.0) as f32
    }

    /// The table the song file holds: the keys at their defaults are left out.
    pub fn to_dict(&self) -> IndexMap<String, PyVal> {
        let mut m = IndexMap::new();
        m.insert("track".to_string(), PyVal::Str(self.track.clone()));
        if self.db != 0.0 {
            m.insert("db".into(), PyVal::Float(self.db));
        }
        for (k, v, d) in [("low", self.low, 0), ("high", self.high, 127), ("vel_low", self.vel_low, 1), ("vel_high", self.vel_high, 127)] {
            if v != d {
                m.insert(k.into(), PyVal::Int(v as i64));
            }
        }
        m
    }

    pub fn from_dict(d: &PyVal, w: &str) -> R<Link> {
        let PyVal::Dict(m) = d else { return fail(w, "must be a table { track = <name>, ... }") };
        let mut bad: Vec<&String> = m.keys().filter(|k| !LINK_KEYS.contains(&k.as_str())).collect();
        bad.sort();
        if let Some(k) = bad.first() {
            return fail(w, &format!("unknown key {k}; allowed: {}", LINK_KEYS.join(", ")));
        }
        let Some(PyVal::Str(t)) = m.get("track") else { return fail(w, "missing track (the name of an instrument track)") };
        let mut l = Link::new(t);
        if let Some(v) = m.get("db") {
            l.db = match v.as_num() {
                Some(x) if (LEVEL_RANGE.0..=LEVEL_RANGE.1).contains(&x) => x,
                _ => return fail(&format!("{w} db"), &format!("must be a number from {} to {}", LEVEL_RANGE.0, LEVEL_RANGE.1)),
            };
        }
        for (k, slot) in [("low", &mut l.low), ("high", &mut l.high), ("vel_low", &mut l.vel_low), ("vel_high", &mut l.vel_high)] {
            if let Some(v) = m.get(k) {
                *slot = match v {
                    PyVal::Int(i) if (0..=127).contains(i) => *i as u8,
                    _ => return fail(&format!("{w} {k}"), "must be a whole number from 0 to 127"),
                };
            }
        }
        if l.low > l.high {
            return fail(w, &format!("low {} is above high {}", l.low, l.high));
        }
        if l.vel_low > l.vel_high {
            return fail(w, &format!("vel_low {} is above vel_high {}", l.vel_low, l.vel_high));
        }
        Ok(l)
    }
}

/// The links of a track, checked.
pub fn links(t: &Track) -> R<Vec<Link>> {
    t.layer.iter().enumerate().map(|(i, d)| Link::from_dict(&PyVal::Dict(d.clone()), &format!("track {} layer[{}]", t.name, i + 1))).collect()
}

/// A key as a number or a note name (`C4` is 60).
pub fn parse_key(s: &str) -> Result<u8, String> {
    if let Ok(n) = s.parse::<i64>() {
        return if (0..=127).contains(&n) { Ok(n as u8) } else { Err(format!("key {n} is outside 0..127")) };
    }
    let n = note_number(s)?;
    if (0..=127).contains(&n) {
        Ok(n as u8)
    } else {
        Err(format!("{s} is outside the MIDI keys (C-1 to G9)"))
    }
}

/// An arpeggiator's settings as the song file keeps them.
pub fn arp_dict(mode: &str, rate: &str, gate: f64, octaves: i64, seed: i64) -> IndexMap<String, PyVal> {
    let mut m = IndexMap::new();
    m.insert("mode".to_string(), PyVal::Str(mode.into()));
    m.insert("rate".to_string(), PyVal::Str(rate.into()));
    m.insert("gate".to_string(), PyVal::Float(gate));
    m.insert("octaves".to_string(), PyVal::Int(octaves));
    if mode == "random" {
        m.insert("seed".to_string(), PyVal::Int(seed));
    }
    m
}

/// The track's arpeggiator, checked (None: off).
pub fn arp_of(t: &Track) -> R<Option<ArpSpec>> {
    if t.arp.is_empty() {
        return Ok(None);
    }
    let w = format!("track {} arp", t.name);
    let d = PyVal::Dict(t.arp.clone());
    let PyVal::Dict(m) = &d else { unreachable!() };
    let mut bad: Vec<&String> = m.keys().filter(|k| !ARP_KEYS.contains(&k.as_str())).collect();
    bad.sort();
    if let Some(k) = bad.first() {
        return fail(&w, &format!("unknown key {k}; allowed: {}", ARP_KEYS.join(", ")));
    }
    let mode = match m.get("mode") {
        Some(PyVal::Str(s)) => Mode::parse(s).ok_or_else(|| format!("{w}: mode '{s}': use {}", Mode::NAMES.join(", ")))?,
        None => Mode::Up,
        Some(_) => return fail(&w, &format!("mode must be one of {}", Mode::NAMES.join(", "))),
    };
    let rate = match m.get("rate") {
        Some(PyVal::Str(s)) => parse_rate(s).ok_or_else(|| format!("{w}: rate '{s}': use a note value like 1/16, 1/8t (triplet) or 1/4d (dotted); 1/1 to 1/64"))?,
        None => parse_rate(ARP_DEFAULTS.1).unwrap(),
        Some(_) => return fail(&w, "rate must be a note value like 1/16"),
    };
    let gate = match m.get("gate") {
        Some(v) => match v.as_num() {
            Some(x) if (GATE_RANGE.0..=GATE_RANGE.1).contains(&x) => x,
            _ => return fail(&w, &format!("gate must be a number from {} to {}", GATE_RANGE.0, GATE_RANGE.1)),
        },
        None => ARP_DEFAULTS.2,
    };
    let octaves = match m.get("octaves") {
        Some(PyVal::Int(i)) if (1..=4).contains(i) => *i as u8,
        None => 1,
        Some(_) => return fail(&w, "octaves must be a whole number from 1 to 4"),
    };
    let seed = match m.get("seed") {
        Some(PyVal::Int(i)) if (0..=u32::MAX as i64).contains(i) => *i as u32,
        None => 0,
        Some(_) => return fail(&w, "seed must be a whole number from 0 to 4294967295"),
    };
    Ok(Some(ArpSpec { mode, rate, gate, octaves, seed }))
}

/// The tracks a layer track plays: instrument tracks, not layers themselves.
pub fn check_layer(song: &crate::song::Song, t: &Track) -> R<()> {
    let w = format!("track {}", t.name);
    if t.layer.is_empty() {
        return Ok(());
    }
    if t.kind != "track" {
        return fail(&w, &format!("a {} track can't be a layer; only plain tracks can", t.kind));
    }
    if !t.instrument.is_empty() {
        return fail(&w, "a layer track has no instrument of its own; layer another track on it instead");
    }
    if !t.frozen.is_empty() {
        return fail(&w, "a layer track can't be frozen");
    }
    if !t.arp.is_empty() {
        return fail(&w, "a layer track has no arpeggiator; put it on the tracks it plays");
    }
    let mut seen: Vec<String> = vec![];
    for l in links(t)? {
        let c = song.track(&l.track).map_err(|_| format!("{w} layer: no track '{}'", l.track))?;
        if c.name == t.name {
            return fail(&w, "can't layer a track on itself");
        }
        if c.kind != "track" || c.instrument.is_empty() {
            return fail(&w, &format!("layer: {} has no instrument; only instrument tracks can be layered (track set {} instrument=synth)", c.name, c.name));
        }
        if !c.layer.is_empty() {
            return fail(&w, &format!("layer: {} is a layer itself; layers don't nest", c.name));
        }
        if !c.frozen.is_empty() {
            return fail(&w, &format!("layer: {} is frozen; unfreeze it first", c.name));
        }
        if seen.contains(&l.track) {
            return fail(&w, &format!("layer: {} is in the layer twice", l.track));
        }
        seen.push(l.track);
    }
    Ok(())
}
