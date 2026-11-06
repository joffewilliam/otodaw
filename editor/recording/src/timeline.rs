//! Putting a time stamp on the song's timeline.
//!
//! A MIDI event carries the time the input callback saw it (`clock::now_ns`, the clock the
//! output ticks use). The ticks (`SyncEntry`) say where the engine was at the end of each output
//! callback. `MidiClock` turns the pair into a timeline frame:
//!
//! - The output callbacks run in bursts, so one tick is only roughly "now". Over a stretch where
//!   the transport plays on without a jump, the audible position grows one frame per frame of
//!   the device clock, so `first frame of the callback - time * rate` is a constant; the median
//!   of that over the last 64 ticks is steady and ignores a late callback. The line it gives is
//!   the position of the frame that starts to play `output latency` after that time.
//! - A seek or a stop ends a stretch (a segment); an event is placed by the segment that covers
//!   its time. A loop that wraps does not end the segment: the position is unwrapped (as
//!   `session::Recorder` does) and folded into the loop afterwards, with the pass number.
//! - The result is the position at that time; what the player hears then is the position
//!   minus the output latency (`LatencyState::output_frames`), which `midi_record` takes off.
//!
//! An event newer than the latest tick is `Pending`: the next tick settles it.

use crate::clock::{SyncEntry, SyncReader};
use std::collections::VecDeque;

const SAMPLES: usize = 64;
const MAX_SEGMENTS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resolved {
    /// The event happened at this audible timeline frame, in this pass of the loop (0 without
    /// a loop).
    At { frame: i64, pass: u32 },
    /// The event is newer than the newest tick.
    Pending,
    /// The transport was not playing then.
    Stopped,
}

#[derive(Clone, Debug)]
struct Seg {
    t_from: f64,
    t_to: f64,
    /// Unwrapped audible position minus time * rate.
    c: f64,
    loop_range: Option<(i64, i64)>,
}

struct Cur {
    samples: VecDeque<f64>,
    prev_end: i64,
    woff: i64,
}

pub struct MidiClock {
    reader: Option<SyncReader>,
    rate: f64,
    loop_range: Option<(i64, i64)>,
    segs: VecDeque<Seg>,
    cur: Option<Cur>,
    last_ns: f64,
}

fn median(v: &VecDeque<f64>) -> f64 {
    let mut a: Vec<f64> = v.iter().copied().collect();
    a.sort_by(|x, y| x.partial_cmp(y).unwrap());
    a[a.len() / 2]
}

impl MidiClock {
    /// `reader` is a tap of the output ticks (`OutputSync::tap`).
    pub fn new(reader: SyncReader, sample_rate: u32) -> MidiClock {
        let mut c = MidiClock::without_reader(sample_rate);
        c.reader = Some(reader);
        c
    }

    /// A clock you feed with `push` yourself.
    pub fn without_reader(sample_rate: u32) -> MidiClock {
        let sr = sample_rate as f64;
        MidiClock { reader: None, rate: sr / 1e9, loop_range: None, segs: VecDeque::new(), cur: None, last_ns: f64::MIN }
    }

    /// The loop range of the transport (timeline frames, as given to `Engine::set_loop`). Set
    /// it before playing.
    pub fn set_loop(&mut self, range: Option<(i64, i64)>) {
        self.loop_range = range;
        if let Some(r) = &self.reader {
            r.set_loop(range);
        }
    }

    /// Read the ticks that have arrived.
    pub fn update(&mut self) {
        let mut v = vec![];
        if let Some(r) = self.reader.as_mut() {
            while let Some(e) = r.pop() {
                v.push(e);
            }
        }
        for e in v {
            self.push(e);
        }
    }

    /// Time stamp (ns) of the newest tick.
    pub fn latest_ns(&self) -> Option<u64> {
        (self.last_ns > f64::MIN).then(|| self.last_ns as u64)
    }

    fn close_cur(&mut self, t_to: f64) {
        if self.cur.take().is_some() {
            if let Some(s) = self.segs.back_mut() {
                s.t_to = t_to;
            }
        }
    }

    pub fn push(&mut self, e: SyncEntry) {
        let frames = e.frames as i64;
        let ns = e.ns as f64;
        self.last_ns = ns;
        // a segment spans the time of its first tick up to the time of the first tick after it
        if !e.playing {
            self.close_cur(ns);
            return;
        }
        let (p1, p0) = (e.pos_end, e.pos_end - frames);
        // how this tick follows the one before it
        enum Shape {
            Fresh,
            One,
            WrapInside(i64, i64),
            WrapAtEnd(i64, i64),
        }
        let shape = match &self.cur {
            None => Shape::Fresh,
            Some(c) if c.prev_end == p0 => Shape::One,
            Some(c) => match self.loop_range {
                Some((a, b)) => {
                    let (la, lb) = (a - e.graph_latency as i64, b - e.graph_latency as i64);
                    let k = lb - c.prev_end;
                    if k > 0 && k < frames && p1 == la + (frames - k) {
                        Shape::WrapInside(la, lb)
                    } else if k == frames && p1 == la {
                        Shape::WrapAtEnd(la, lb)
                    } else {
                        Shape::Fresh
                    }
                }
                None => Shape::Fresh,
            },
        };
        if let Shape::Fresh = shape {
            self.close_cur(ns);
            self.cur = Some(Cur { samples: VecDeque::new(), prev_end: p0, woff: 0 });
            self.segs.push_back(Seg { t_from: ns, t_to: f64::MAX, c: 0.0, loop_range: self.loop_range.map(|(a, b)| (a - e.graph_latency as i64, b - e.graph_latency as i64)) });
            while self.segs.len() > MAX_SEGMENTS {
                self.segs.pop_front();
            }
        }
        let cur = self.cur.as_mut().unwrap();
        let unwrapped_end = match shape {
            Shape::Fresh | Shape::One => p1 + cur.woff,
            Shape::WrapInside(la, lb) => {
                let u = p1 + cur.woff + (lb - la);
                cur.woff += lb - la;
                u
            }
            Shape::WrapAtEnd(la, lb) => {
                let u = lb + cur.woff;
                cur.woff += lb - la;
                u
            }
        };
        cur.prev_end = p1;
        // the position of the callback's first frame at the callback's time
        cur.samples.push_back((unwrapped_end - frames) as f64 - ns * self.rate);
        while cur.samples.len() > SAMPLES {
            cur.samples.pop_front();
        }
        let c = median(&cur.samples);
        if let Some(s) = self.segs.back_mut() {
            s.c = c;
        }
    }

    /// The loop range of the newest segment as the audible timeline has it (the loop range
    /// minus the graph latency).
    pub fn audible_loop(&self) -> Option<(i64, i64)> {
        self.segs.back().and_then(|s| s.loop_range)
    }

    /// Where an event stamped `ns` falls on the timeline.
    pub fn resolve(&self, ns: u64) -> Resolved {
        if ns as f64 > self.last_ns {
            return Resolved::Pending;
        }
        self.place(ns)
    }

    /// The same, but an event newer than the newest tick is placed by the segment that is
    /// playing (for the end of a recording, when no more ticks will tell).
    pub fn resolve_or_extrapolate(&self, ns: u64) -> Resolved {
        if ns as f64 > self.last_ns {
            return match (&self.cur, self.segs.back()) {
                (Some(_), Some(s)) => self.at(s, ns as f64),
                _ => Resolved::Stopped,
            };
        }
        self.place(ns)
    }

    fn place(&self, ns: u64) -> Resolved {
        let t = ns as f64;
        // newest first
        let Some(s) = self.segs.iter().rev().find(|s| t >= s.t_from && t < s.t_to) else {
            return Resolved::Stopped;
        };
        self.at(s, t)
    }

    fn at(&self, s: &Seg, t: f64) -> Resolved {
        let u = s.c + t * self.rate;
        match s.loop_range {
            Some((la, lb)) if lb > la && u >= la as f64 => {
                let l = (lb - la) as f64;
                let rel = u - la as f64;
                let mut pass = (rel / l).floor();
                let mut frame = (la as f64 + rel - pass * l).round() as i64;
                if frame >= lb {
                    frame -= lb - la;
                    pass += 1.0;
                }
                Resolved::At { frame, pass: pass as u32 }
            }
            _ => Resolved::At { frame: u.round() as i64, pass: 0 },
        }
    }
}
