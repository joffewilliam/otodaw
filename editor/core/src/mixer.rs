//! The player's mixer: sums the worker's top-level output files with per-output gains, runs the
//! live master (gain, then the true-peak limiter), loops, and switches to a new set of files at the
//! next bar line at least 100 ms away with a 5 ms crossfade.
//!
//! `Mixer` has no threads and no clock: `process` fills a buffer, `handle` takes a control
//! message. The audio callback owns one (player.rs); tests and the offline check drive it directly.
//! Nothing in `process` or `handle` allocates or frees: sets and gain lists that are done with go
//! back to the control thread through the garbage channel.

use crate::limiter::{db2a, Limiter};
use crate::loudness::Momentary;
use crate::wav::WavFile;
use crossbeam_channel::Sender;
use engine::time::TempoMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

/// One top-level output: a group that feeds the master, a return, or a track outside a group.
pub struct Output {
    pub name: String,
    pub kind: String,
    pub file: WavFile,
    /// Fader, pan and mute the file was rendered with (the worker writes muted outputs unmuted).
    pub volume_db: f32,
    pub pan: f32,
    pub mute: bool,
    /// Volume or pan automation is baked in; only mute applies live.
    pub automated: bool,
}

/// The files of one render.
pub struct FileSet {
    pub id: u64,
    /// The song version the render was asked for.
    pub version: u64,
    pub outputs: Vec<Output>,
    pub sr: u32,
    pub frames: u64,
    /// Master gain in dB (applied before the limiter).
    pub master_db: f32,
}

/// Linear gain per output, left and right.
pub type Gains = Vec<[f32; 2]>;

/// The gain each output needs now so it sounds as the song file says, given what the file was
/// rendered with. Mute is live; volume and pan are live unless automation is baked in, or the
/// file was rendered panned hard to one side (that side is silent, so it must wait for a render).
pub fn live_gain(o: &Output, volume_db: f32, pan: f32, mute: bool) -> [f32; 2] {
    if mute {
        return [0.0, 0.0];
    }
    if o.automated {
        return [1.0, 1.0];
    }
    let g = db2a(volume_db - o.volume_db);
    let side = |p: f32, s: f32| (1.0 + s * p).min(1.0); // render.py: g*min(1, 1-pan), g*min(1, 1+pan)
    let ratio = |s: f32| {
        let was = side(o.pan, s);
        if was <= 0.0 {
            1.0
        } else {
            side(pan, s) / was
        }
    };
    [g * ratio(-1.0), g * ratio(1.0)]
}

/// Bar lines in frames. A song with one tempo and 4/4: bar i (0-based) starts at
/// round(i * bar_frames). A song with tempo or signature changes: at the frame its tempo map
/// gives for the bar.
#[derive(Clone, Debug)]
pub struct BarGrid {
    /// Frames of one bar at the song tempo in 4/4 (bar 1 of a song without signatures).
    pub bar_frames: f64,
    pub bars: u32,
    /// The song's tempo map at the mixer's sample rate; None: the plain formulas.
    map: Option<Arc<TempoMap>>,
}

impl PartialEq for BarGrid {
    fn eq(&self, o: &BarGrid) -> bool {
        self.bar_frames == o.bar_frames && self.bars == o.bars && self.map == o.map
    }
}

impl BarGrid {
    pub fn new(bpm: f64, bars: u32, sr: u32) -> BarGrid {
        BarGrid { bar_frames: 4.0 * 60.0 / bpm * sr as f64, bars, map: None }
    }

    /// A song with tempo changes or signatures. `bpm`: the song tempo (bar 1).
    pub fn with_map(bpm: f64, bars: u32, map: TempoMap) -> BarGrid {
        let sr = map.sample_rate();
        BarGrid { bar_frames: 4.0 * 60.0 / bpm * sr, bars, map: Some(Arc::new(map)) }
    }

    /// One tempo and 4/4 throughout.
    pub fn steady(&self) -> bool {
        self.map.is_none()
    }

    pub fn line(&self, i: u64) -> u64 {
        match &self.map {
            None => (i as f64 * self.bar_frames).round() as u64,
            Some(m) => m.frame_of_bar(i as i64).max(0) as u64,
        }
    }
    /// The first bar line at or after frame f.
    pub fn first_at_or_after(&self, f: u64) -> u64 {
        if let Some(m) = &self.map {
            return m.bar_line_at_or_after(f as i64).max(0) as u64;
        }
        let mut i = (f as f64 / self.bar_frames).floor().max(0.0) as u64;
        i = i.saturating_sub(1);
        loop {
            let x = self.line(i);
            if x >= f {
                return x;
            }
            i += 1;
        }
    }
    pub fn end(&self) -> u64 {
        self.line(self.bars as u64)
    }

    /// Quarter-note beats from the song start to a frame.
    pub fn beats_at(&self, frame: u64) -> f64 {
        match &self.map {
            None => frame as f64 / (self.bar_frames / 4.0),
            Some(m) => m.beat_of_frame(frame as f64),
        }
    }

    /// The bar (0-based) a beat position is in, and the beats into it.
    pub fn bar_of_beats(&self, beats: f64) -> (u64, f64) {
        match &self.map {
            None => {
                let bar = (beats / 4.0).floor();
                (bar as u64, beats - bar * 4.0)
            }
            Some(m) => {
                let (bar, in_bar) = m.bar_of_beat(beats);
                (bar.max(0) as u64, in_bar)
            }
        }
    }

    /// The bar (0-based) that starts nearest to a frame.
    pub fn nearest_bar(&self, frame: u64) -> u64 {
        match &self.map {
            None => (frame as f64 / self.bar_frames).round() as u64,
            Some(m) => {
                let (bar, in_bar) = m.bar_of_beat(m.beat_of_frame(frame as f64));
                let len = m.beat_of_bar(bar + 1) - m.beat_of_bar(bar);
                (if in_bar * 2.0 >= len { bar + 1 } else { bar }).max(0) as u64
            }
        }
    }
}

pub enum Msg {
    /// New files. The first set plays at once; later sets switch at the next bar line at least
    /// 100 ms away (at once while stopped).
    Load { set: Arc<FileSet>, gains: Gains },
    /// New live gains for the outputs of a set (ramped over 5 ms).
    Gains { set: u64, gains: Gains },
    Play,
    Stop,
    Toggle,
    /// Jump to a frame (5 ms crossfade while playing).
    Seek(u64),
    /// Loop frames a..b (b exclusive).
    Loop(u64, u64),
    Grid(BarGrid),
    /// Forget every set (another song opens). Send Stop first and let it fade.
    Reset,
}

/// Things the mixer is done with, freed on the control thread instead of the audio callback.
pub enum Garbage {
    Slot(Retired),
    Gains(Gains),
    Grid(BarGrid),
}

/// A set the mixer no longer plays, with its gain ramps.
pub struct Retired(Slot);

impl Retired {
    pub fn set(&self) -> &Arc<FileSet> {
        &self.0.set
    }
}

/// Most outputs of one set the meters cover (a song with more has no meter on the rest).
pub const METER_OUTPUTS: usize = 64;

/// Levels the audio thread writes and the UI reads (docs/editor.md, the mixer view). Peaks are
/// f32 bits of values that are never negative, so `fetch_max` on the bits is a max on the floats.
/// The audio thread only does atomic stores and max; nothing allocates.
pub struct Meters {
    /// The id of the set the output peaks belong to.
    pub set: AtomicU64,
    /// Peak of each output of that set since the last `take`, after its fader, pan and mute.
    pub outs: [AtomicU32; METER_OUTPUTS],
    /// Peak of the mixer's output (after the limiter) since the last `take`.
    pub master: AtomicU32,
    /// Momentary loudness of the output in LUFS (f32 bits; -inf for silence).
    pub lufs: AtomicU32,
}

impl Default for Meters {
    fn default() -> Meters {
        Meters {
            set: AtomicU64::new(0),
            outs: std::array::from_fn(|_| AtomicU32::new(0)),
            master: AtomicU32::new(0),
            lufs: AtomicU32::new(f32::NEG_INFINITY.to_bits()),
        }
    }
}

/// What `Meters::take` read.
#[derive(Clone, Debug, PartialEq)]
pub struct Levels {
    pub set: u64,
    /// One peak (linear, 1.0 = full scale) per output of the set, in the set's order.
    pub outs: Vec<f32>,
    pub master: f32,
    /// Momentary LUFS; None while silent.
    pub lufs: Option<f32>,
}

impl Meters {
    /// Read the peaks and start them again from zero.
    pub fn take(&self) -> Levels {
        let take = |a: &AtomicU32| f32::from_bits(a.swap(0, Ordering::Relaxed));
        let lufs = f32::from_bits(self.lufs.load(Ordering::Relaxed));
        Levels {
            set: self.set.load(Ordering::Relaxed),
            outs: self.outs.iter().map(take).collect(),
            master: take(&self.master),
            lufs: lufs.is_finite().then_some(lufs),
        }
    }
}

/// What the UI reads while the mixer runs.
#[derive(Default)]
pub struct Shared {
    pub meters: Meters,
    pub pos: AtomicU64,
    pub playing: AtomicBool,
    pub set_id: AtomicU64,
    pub set_version: AtomicU64,
    /// Frame the waiting set switches at, or u64::MAX.
    pub pending_at: AtomicU64,
    pub pending_version: AtomicU64,
    pub loop_a: AtomicU64,
    pub loop_b: AtomicU64,
    /// Frames played since start (a clock for the offline check).
    pub played: AtomicU64,
    /// Number of switches to a new set done so far, and the frame of the last one.
    pub switches: AtomicU64,
    pub last_switch_at: AtomicU64,
    pub last_switch_played: AtomicU64,
    /// Playhead when the last waiting set arrived (its switch is the next bar line 100 ms on).
    pub scheduled_from: AtomicU64,
    /// Lowest limiter gain in the last block, as f32 bits.
    pub limiter_gain: AtomicU32,
}

#[derive(Clone, Copy, Debug)]
struct Ramp {
    from: f32,
    to: f32,
    k: u32,
    len: u32,
}

impl Ramp {
    fn fixed(v: f32) -> Ramp {
        Ramp { from: v, to: v, k: 0, len: 0 }
    }
    fn to(from: f32, to: f32, len: u32) -> Ramp {
        Ramp { from, to, k: 0, len }
    }
    #[inline]
    fn at(&self, i: u32) -> f32 {
        let k = self.k.saturating_add(i);
        if k >= self.len {
            self.to
        } else {
            self.from + (self.to - self.from) * (k as f32 / self.len as f32)
        }
    }
    fn now(&self) -> f32 {
        self.at(0)
    }
    fn advance(&mut self, n: u32) {
        self.k = self.k.saturating_add(n).min(self.len);
    }
    fn done(&self) -> bool {
        self.k >= self.len
    }
    /// Frames until the ramp ends.
    fn left(&self) -> u32 {
        self.len - self.k.min(self.len)
    }
}

struct Slot {
    set: Arc<FileSet>,
    gains: Vec<[Ramp; 2]>,
    master: f32,
}

#[derive(Clone, Copy)]
struct Voice {
    slot: usize,
    pos: u64,
    w: Ramp,
}

#[derive(Clone, Copy)]
struct Pending {
    slot: usize,
    wraps: u64,
    frame: u64,
}

const SLOTS: usize = 8;
const FADING: usize = 4;
const BLOCK: usize = 1024;

pub struct Mixer {
    pub sr: u32,
    xf: u32,
    min_ahead: u64,
    slots: [Option<Slot>; SLOTS],
    cur: Option<Voice>,
    fading: [Option<Voice>; FADING],
    pending: Option<Pending>,
    grid: BarGrid,
    loop_a: u64,
    loop_b: u64,
    wraps: u64,
    playing: bool,
    transport: Ramp,
    limiter: Limiter,
    scratch: Vec<f32>,
    voice_buf: Vec<f32>,
    momentary: Momentary,
    played: u64,
    switches: u64,
    pub shared: Arc<Shared>,
    garbage: Option<Sender<Garbage>>,
}

impl Mixer {
    pub fn new(sr: u32, ceiling_dbtp: f32, grid: BarGrid, garbage: Option<Sender<Garbage>>) -> Mixer {
        let shared = Arc::new(Shared::default());
        shared.pending_at.store(u64::MAX, Ordering::Relaxed);
        shared.limiter_gain.store(1f32.to_bits(), Ordering::Relaxed);
        let m = Mixer {
            sr,
            xf: ((sr as f64) * 0.005).round() as u32,
            min_ahead: ((sr as f64) * 0.1).ceil() as u64,
            slots: Default::default(),
            cur: None,
            fading: [None; FADING],
            pending: None,
            loop_a: 0,
            loop_b: grid.end(),
            grid,
            wraps: 0,
            playing: false,
            transport: Ramp::fixed(0.0),
            limiter: Limiter::new(sr, ceiling_dbtp),
            scratch: vec![0.0; 2 * BLOCK],
            voice_buf: vec![0.0; 2 * BLOCK],
            momentary: Momentary::new(sr),
            played: 0,
            switches: 0,
            shared,
            garbage,
        };
        m.publish();
        m
    }

    /// Crossfade length in frames (5 ms).
    pub fn xfade(&self) -> u32 {
        self.xf
    }

    /// Output delay of the limiter, in frames.
    pub fn latency(&self) -> usize {
        self.limiter.latency()
    }

    pub fn pos(&self) -> u64 {
        self.cur.map(|v| v.pos).unwrap_or(0)
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Frame the waiting set will switch at (None: no set waiting).
    pub fn pending_at(&self) -> Option<u64> {
        self.pending.map(|p| p.frame)
    }

    fn throw(&self, g: Garbage) {
        if let Some(tx) = &self.garbage {
            let _ = tx.try_send(g); // a full channel frees here; it holds 256, so that doesn't happen
        }
    }

    fn active(&self) -> bool {
        self.playing || !self.transport.done() || self.transport.now() > 0.0
    }

    fn free_unused_slots(&mut self) {
        for i in 0..SLOTS {
            if self.slots[i].is_none() {
                continue;
            }
            let used = self.cur.map_or(false, |v| v.slot == i)
                || self.fading.iter().flatten().any(|v| v.slot == i)
                || self.pending.map_or(false, |p| p.slot == i);
            if !used {
                let s = self.slots[i].take().unwrap();
                self.throw(Garbage::Slot(Retired(s)));
            }
        }
    }

    fn new_slot(&mut self, set: Arc<FileSet>, gains: Gains) -> Option<usize> {
        let i = (0..SLOTS).find(|&i| self.slots[i].is_none())?;
        let ramps = gains.iter().map(|g| [Ramp::fixed(g[0]), Ramp::fixed(g[1])]).collect();
        self.throw(Garbage::Gains(gains));
        let master = db2a(set.master_db);
        self.slots[i] = Some(Slot { set, gains: ramps, master });
        Some(i)
    }

    /// The end of the stretch the current voice is in: the loop end, or the song end when
    /// the playhead is past the loop.
    fn end_for(&self, pos: u64) -> u64 {
        if self.loop_b == 0 {
            self.grid.end().max(pos + 1)
        } else if pos < self.loop_b {
            self.loop_b
        } else {
            self.grid.end().max(pos + 1)
        }
    }

    /// The next bar line at least 100 ms ahead of pos in playback order: (wraps, frame).
    fn next_switch(&self, pos: u64) -> (u64, u64) {
        let end = self.end_for(pos);
        let f = self.grid.first_at_or_after(pos + self.min_ahead);
        if f < end {
            return (self.wraps, f);
        }
        let need = self.loop_a + self.min_ahead.saturating_sub(end - pos);
        let f = self.grid.first_at_or_after(need);
        if f < self.loop_b {
            (self.wraps + 1, f)
        } else {
            (self.wraps + 1, self.loop_a)
        }
    }

    fn start_voice(&mut self, slot: usize, pos: u64) {
        let audible = self.active();
        if let Some(mut old) = self.cur.take() {
            if audible {
                old.w = Ramp::to(old.w.now(), 0.0, self.xf);
                if let Some(free) = self.fading.iter_mut().find(|v| v.is_none()) {
                    *free = Some(old);
                } else {
                    // all fade slots busy: replace the quietest
                    let q = (0..FADING)
                        .min_by(|&a, &b| {
                            let wa = self.fading[a].unwrap().w.now();
                            let wb = self.fading[b].unwrap().w.now();
                            wa.partial_cmp(&wb).unwrap()
                        })
                        .unwrap();
                    self.fading[q] = Some(old);
                }
            }
        }
        if !audible {
            self.fading = [None; FADING];
        }
        let w = if audible { Ramp::to(0.0, 1.0, self.xf) } else { Ramp::fixed(1.0) };
        self.cur = Some(Voice { slot, pos, w });
        self.free_unused_slots();
    }

    fn reschedule(&mut self) {
        if let (Some(p), Some(c)) = (self.pending, self.cur) {
            let (wraps, frame) = self.next_switch(c.pos);
            self.pending = Some(Pending { slot: p.slot, wraps, frame });
        }
    }

    fn do_switch(&mut self, slot: usize, pos: u64) {
        self.start_voice(slot, pos);
        self.switches += 1;
        self.shared.last_switch_at.store(pos, Ordering::Relaxed);
        self.shared.last_switch_played.store(self.played, Ordering::Relaxed);
    }

    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Load { set, gains } => {
                let Some(slot) = self.new_slot(set, gains) else { return };
                match self.cur {
                    None => {
                        self.cur = Some(Voice { slot, pos: self.loop_a.min(self.grid.end().saturating_sub(1)), w: Ramp::fixed(1.0) });
                        self.switches += 1;
                    }
                    Some(c) if !self.active() => {
                        self.pending = None;
                        self.do_switch(slot, c.pos);
                    }
                    Some(c) => {
                        let (wraps, frame) = self.next_switch(c.pos);
                        self.shared.scheduled_from.store(c.pos, Ordering::Relaxed);
                        self.pending = Some(Pending { slot, wraps, frame });
                    }
                }
                self.free_unused_slots();
            }
            Msg::Gains { set, gains } => {
                let xf = self.xf;
                for s in self.slots.iter_mut().flatten() {
                    if s.set.id == set {
                        for (r, g) in s.gains.iter_mut().zip(gains.iter()) {
                            for ch in 0..2 {
                                r[ch] = Ramp::to(r[ch].now(), g[ch], xf);
                            }
                        }
                    }
                }
                self.throw(Garbage::Gains(gains));
            }
            Msg::Play => {
                if self.cur.is_some() && !self.playing {
                    if self.loop_b == 0 && self.cur.is_some_and(|v| v.pos >= self.grid.end()) {
                        self.handle(Msg::Seek(0));
                    }
                    self.playing = true;
                    self.transport = Ramp::to(self.transport.now(), 1.0, self.xf);
                }
            }
            Msg::Stop => {
                if self.playing {
                    self.playing = false;
                    self.transport = Ramp::to(self.transport.now(), 0.0, self.xf);
                }
            }
            Msg::Toggle => {
                let m = if self.playing { Msg::Stop } else { Msg::Play };
                self.handle(m);
            }
            Msg::Seek(f) => {
                let f = f.min(self.grid.end().saturating_sub(1));
                if let Some(c) = self.cur {
                    // a waiting set is taken at once: the jump's crossfade covers it
                    let slot = self.pending.take().map(|p| p.slot).unwrap_or(c.slot);
                    let had_pending = slot != c.slot;
                    self.start_voice(slot, f);
                    if had_pending {
                        self.switches += 1;
                    }
                }
            }
            Msg::Loop(a, b) => {
                if b <= a {
                    self.loop_a = 0;
                    self.loop_b = 0;
                    self.reschedule();
                    self.publish();
                    return;
                }
                let end = self.grid.end();
                let b = b.min(end).max(1);
                let a = a.min(b - 1);
                self.loop_a = a;
                self.loop_b = b;
                if let Some(c) = self.cur {
                    if c.pos >= b {
                        let slot = self.pending.take().map(|p| p.slot).unwrap_or(c.slot);
                        self.start_voice(slot, a);
                    }
                }
                self.reschedule();
            }
            Msg::Grid(g) => {
                let end = g.end();
                let old = std::mem::replace(&mut self.grid, g);
                self.throw(Garbage::Grid(old));
                if self.loop_b > end {
                    self.loop_b = end;
                }
                if self.loop_a >= self.loop_b {
                    self.loop_a = 0;
                }
                self.reschedule();
            }
            Msg::Reset => {
                self.cur = None;
                self.fading = [None; FADING];
                self.pending = None;
                self.playing = false;
                self.transport = Ramp::fixed(0.0);
                self.wraps = 0;
                self.loop_a = 0;
                self.loop_b = 0;
                self.free_unused_slots();
            }
        }
        self.publish();
    }

    fn publish(&self) {
        let s = &self.shared;
        s.pos.store(self.pos(), Ordering::Relaxed);
        s.playing.store(self.playing, Ordering::Relaxed);
        if let Some(c) = self.cur {
            if let Some(sl) = &self.slots[c.slot] {
                s.set_id.store(sl.set.id, Ordering::Relaxed);
                s.set_version.store(sl.set.version, Ordering::Relaxed);
            }
        } else {
            s.set_id.store(0, Ordering::Relaxed);
        }
        match self.pending {
            Some(p) => {
                s.pending_at.store(p.frame, Ordering::Relaxed);
                if let Some(sl) = &self.slots[p.slot] {
                    s.pending_version.store(sl.set.version, Ordering::Relaxed);
                }
            }
            None => s.pending_at.store(u64::MAX, Ordering::Relaxed),
        }
        s.loop_a.store(self.loop_a, Ordering::Relaxed);
        s.loop_b.store(self.loop_b, Ordering::Relaxed);
        s.played.store(self.played, Ordering::Relaxed);
        s.switches.store(self.switches, Ordering::Relaxed);
    }

    /// Add one voice's frames v.pos.. into acc (interleaved, n frames), weighted by its fade.
    /// `meters`: the current voice reports each output's peak there (the fading voices don't).
    fn add_voice(slots: &[Option<Slot>; SLOTS], v: &Voice, n: usize, acc: &mut [f32], tmp: &mut [f32], meters: Option<&Meters>) {
        let Some(s) = &slots[v.slot] else { return };
        let tmp = &mut tmp[..2 * n];
        tmp.iter_mut().for_each(|x| *x = 0.0);
        if let Some(m) = meters {
            // another set's outputs may be in other places: its peaks start again
            if m.set.load(Ordering::Relaxed) != s.set.id {
                m.outs.iter().for_each(|a| a.store(0, Ordering::Relaxed));
                m.set.store(s.set.id, Ordering::Relaxed);
            }
        }
        for (k, (o, g)) in s.set.outputs.iter().zip(s.gains.iter()).enumerate() {
            let fixed = g[0].done() && g[1].done();
            if fixed && g[0].to == 0.0 && g[1].to == 0.0 {
                continue;
            }
            let b = o.file.bytes(v.pos, n);
            let mut peak = 0f32;
            if fixed {
                let (gl, gr) = (g[0].to, g[1].to);
                for (i, fr) in b.chunks_exact(8).enumerate() {
                    let l = f32::from_le_bytes([fr[0], fr[1], fr[2], fr[3]]) * gl;
                    let r = f32::from_le_bytes([fr[4], fr[5], fr[6], fr[7]]) * gr;
                    tmp[2 * i] += l;
                    tmp[2 * i + 1] += r;
                    peak = peak.max(l.abs()).max(r.abs());
                }
            } else {
                for (i, fr) in b.chunks_exact(8).enumerate() {
                    let l = f32::from_le_bytes([fr[0], fr[1], fr[2], fr[3]]) * g[0].at(i as u32);
                    let r = f32::from_le_bytes([fr[4], fr[5], fr[6], fr[7]]) * g[1].at(i as u32);
                    tmp[2 * i] += l;
                    tmp[2 * i + 1] += r;
                    peak = peak.max(l.abs()).max(r.abs());
                }
            }
            if let (Some(m), true) = (meters, k < METER_OUTPUTS) {
                if peak.is_finite() {
                    m.outs[k].fetch_max(peak.to_bits(), Ordering::Relaxed);
                }
            }
        }
        let m = s.master;
        if v.w.done() {
            let k = v.w.to * m;
            for i in 0..2 * n {
                acc[i] += tmp[i] * k;
            }
        } else {
            for i in 0..n {
                let k = v.w.at(i as u32) * m;
                acc[2 * i] += tmp[2 * i] * k;
                acc[2 * i + 1] += tmp[2 * i + 1] * k;
            }
        }
    }

    /// Fill `out` (interleaved stereo) with the next frames.
    pub fn process(&mut self, out: &mut [f32]) {
        let n_all = out.len() / 2;
        let mut done = 0usize;
        let mut lim_min = 1f32;
        while done < n_all {
            let mut seg = (n_all - done).min(BLOCK);
            let active = self.active() && self.cur.is_some();
            if active {
                let c = self.cur.unwrap();
                let end = self.end_for(c.pos);
                seg = seg.min((end - c.pos) as usize);
                if let Some(p) = self.pending {
                    if p.wraps == self.wraps && p.frame > c.pos {
                        seg = seg.min((p.frame - c.pos) as usize);
                    }
                }
                if !self.playing && !self.transport.done() {
                    seg = seg.min(self.transport.left().max(1) as usize);
                }
                // mix the voices (the buffers are taken out of self for the block, not reallocated)
                let mut acc_buf = std::mem::take(&mut self.scratch);
                let mut tmp = std::mem::take(&mut self.voice_buf);
                let acc = &mut acc_buf[..2 * seg];
                acc.iter_mut().for_each(|x| *x = 0.0);
                Self::add_voice(&self.slots, &c, seg, acc, &mut tmp, Some(&self.shared.meters));
                for v in self.fading.iter().flatten() {
                    Self::add_voice(&self.slots, v, seg, acc, &mut tmp, None);
                }
                if !(self.transport.done() && self.transport.to == 1.0) {
                    for i in 0..seg {
                        let t = self.transport.at(i as u32);
                        acc[2 * i] *= t;
                        acc[2 * i + 1] *= t;
                    }
                }
                // advance
                let s32 = seg as u32;
                self.transport.advance(s32);
                for sl in self.slots.iter_mut().flatten() {
                    for g in sl.gains.iter_mut() {
                        g[0].advance(s32);
                        g[1].advance(s32);
                    }
                }
                if let Some(v) = self.cur.as_mut() {
                    v.pos += seg as u64;
                    v.w.advance(s32);
                }
                let mut freed = false;
                for f in self.fading.iter_mut() {
                    if let Some(v) = f.as_mut() {
                        v.pos += seg as u64;
                        v.w.advance(s32);
                        if v.w.done() {
                            *f = None;
                            freed = true;
                        }
                    }
                }
                self.played += seg as u64;
                // events at the new position: a waiting set's bar line, the loop end, the stop
                let pos = self.cur.unwrap().pos;
                if let Some(p) = self.pending {
                    if p.wraps == self.wraps && p.frame == pos {
                        self.pending = None;
                        self.do_switch(p.slot, pos);
                    }
                }
                if pos >= end && self.loop_b == 0 {
                    self.playing = false;
                    self.transport = Ramp::fixed(0.0);
                    if let Some(p) = self.pending.take() {
                        self.start_voice(p.slot, pos);
                    }
                } else if pos >= end {
                    self.wraps += 1;
                    let slot = match self.pending {
                        Some(p) if p.wraps == self.wraps && p.frame == self.loop_a => {
                            self.pending = None;
                            self.switches += 1;
                            self.shared.last_switch_at.store(self.loop_a, Ordering::Relaxed);
                            self.shared.last_switch_played.store(self.played, Ordering::Relaxed);
                            p.slot
                        }
                        _ => self.cur.unwrap().slot,
                    };
                    self.start_voice(slot, self.loop_a);
                }
                if !self.playing && self.transport.done() {
                    self.fading = [None; FADING];
                    freed = true;
                }
                if freed {
                    self.free_unused_slots();
                }
                // the master's limiter
                for i in 0..seg {
                    let (l, r) = self.limiter.process(acc[2 * i], acc[2 * i + 1]);
                    out[2 * (done + i)] = l;
                    out[2 * (done + i) + 1] = r;
                }
                self.scratch = acc_buf;
                self.voice_buf = tmp;
            } else {
                for i in 0..seg {
                    let (l, r) = self.limiter.process(0.0, 0.0);
                    out[2 * (done + i)] = l;
                    out[2 * (done + i) + 1] = r;
                }
            }
            lim_min = lim_min.min(self.limiter.take_min_gain());
            done += seg;
        }
        self.shared.limiter_gain.store(lim_min.to_bits(), Ordering::Relaxed);
        // the master meters read what leaves the mixer
        let peak = out.iter().fold(0f32, |m, x| m.max(x.abs()));
        if peak.is_finite() {
            self.shared.meters.master.fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
        if let Some(l) = self.momentary.push(out) {
            self.shared.meters.lufs.store((l as f32).to_bits(), Ordering::Relaxed);
        }
        self.publish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wav::write_f32_stereo;
    use std::path::PathBuf;

    const SR: u32 = 48000;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("me_mix_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    struct Src {
        lr: Vec<f32>,
        vol: f32,
        pan: f32,
        mute: bool,
        automated: bool,
    }
    fn src(lr: Vec<f32>) -> Src {
        Src { lr, vol: 0.0, pan: 0.0, mute: false, automated: false }
    }

    /// Interleaved stereo of n frames from f(frame) -> (l, r).
    fn signal(n: usize, f: impl Fn(usize) -> (f32, f32)) -> Vec<f32> {
        (0..n).flat_map(|i| {
            let (l, r) = f(i);
            [l, r]
        })
        .collect()
    }
    fn sine(hz: f32, amp: f32) -> impl Fn(usize) -> (f32, f32) {
        move |i| {
            let s = (2.0 * std::f32::consts::PI * hz * i as f32 / SR as f32).sin() * amp;
            (s, -s * 0.5)
        }
    }

    fn set(d: &Tmp, id: u64, srcs: &[Src], master_db: f32) -> Arc<FileSet> {
        let mut v = vec![];
        let mut frames = 0;
        for (k, o) in srcs.iter().enumerate() {
            let p = d.0.join(format!("o{k}_{id}.wav"));
            write_f32_stereo(&p, &o.lr, SR).unwrap();
            frames = frames.max((o.lr.len() / 2) as u64);
            v.push(Output {
                name: format!("o{k}"),
                kind: "group".into(),
                file: WavFile::open(&p).unwrap(),
                volume_db: o.vol,
                pan: o.pan,
                mute: o.mute,
                automated: o.automated,
            });
        }
        Arc::new(FileSet { id, version: id, outputs: v, sr: SR, frames, master_db })
    }

    fn unity(s: &FileSet) -> Gains {
        s.outputs.iter().map(|_| [1.0, 1.0]).collect()
    }

    fn grid(bars: u32) -> BarGrid {
        BarGrid::new(140.0, bars, SR)
    }

    /// The mixer with a recording of everything it played. Its limiter never acts (the ceiling
    /// is far above the test signals), so the recording is the mix, delayed by the latency.
    struct Rig {
        m: Mixer,
        out: Vec<f32>,
        lat: usize,
        chunk: usize,
    }
    impl Rig {
        fn new(g: BarGrid) -> Rig {
            let m = Mixer::new(SR, 60.0, g, None);
            let lat = m.latency();
            Rig { m, out: vec![], lat, chunk: 0 }
        }
        /// Process n frames in uneven chunks.
        fn run(&mut self, mut n: usize) {
            let sizes = [333usize, 512, 97, 1024, 2048, 1];
            while n > 0 {
                let c = sizes[self.chunk % sizes.len()].min(n);
                self.chunk += 1;
                let mut b = vec![0f32; 2 * c];
                self.m.process(&mut b);
                self.out.extend_from_slice(&b);
                n -= c;
            }
        }
        /// Run until the playhead is at frame `pos` (no loop wrap on the way).
        fn run_to(&mut self, pos: u64) {
            let now = self.m.pos();
            assert!(pos >= now);
            self.run((pos - now) as usize);
            assert_eq!(self.m.pos(), pos);
        }
        /// Frames processed so far (the index of the next one).
        fn n(&self) -> usize {
            self.out.len() / 2
        }
        /// Mixer frame i, limiter delay removed.
        fn at(&self, i: usize) -> (f32, f32) {
            let j = i + self.lat;
            (self.out[2 * j], self.out[2 * j + 1])
        }
        /// Run the limiter's delay out so every processed frame can be read with at().
        fn flush(&mut self) {
            self.run(self.lat);
        }
    }

    fn frame(lr: &[f32], i: u64) -> (f32, f32) {
        let i = i as usize;
        if 2 * i + 1 < lr.len() {
            (lr[2 * i], lr[2 * i + 1])
        } else {
            (0.0, 0.0)
        }
    }

    fn close(a: (f32, f32), b: (f32, f32), tol: f32) -> bool {
        (a.0 - b.0).abs() <= tol && (a.1 - b.1).abs() <= tol
    }

    /// Start playing set s from frame `from`; returns the mixer frame index where `from` plays,
    /// after the 5 ms start fade has passed.
    fn start(r: &mut Rig, s: &Arc<FileSet>, from: u64) -> usize {
        r.m.handle(Msg::Load { set: s.clone(), gains: unity(s) });
        r.m.handle(Msg::Seek(from));
        r.m.handle(Msg::Play);
        let at = r.n();
        r.run(r.m.xfade() as usize);
        at
    }

    #[test]
    fn mixes_outputs_with_live_gains_and_the_master_gain() {
        let d = tmp("mix");
        let n = 20000;
        let a = signal(n, sine(440.0, 0.2));
        let b = signal(n, |i| (i as f32 * 1e-5, -(i as f32) * 2e-5));
        let c = signal(n, sine(97.0, 0.3));
        let mut sa = src(a.clone());
        sa.vol = -6.0; // rendered at -6 dB, the song now says 0 dB: +6 dB live
        let mut sb = src(b.clone());
        sb.pan = 0.0; // rendered centred, the song now says pan 0.5
        let sc = src(c.clone()); // muted now
        let s = set(&d, 1, &[sa, sb, sc], -3.0);
        let gains: Gains = vec![
            live_gain(&s.outputs[0], 0.0, 0.0, false),
            live_gain(&s.outputs[1], 0.0, 0.5, false),
            live_gain(&s.outputs[2], 0.0, 0.0, true),
        ];
        assert!((gains[0][0] - db2a(6.0)).abs() < 1e-6 && gains[0][0] == gains[0][1]);
        assert_eq!(gains[1], [0.5, 1.0]);
        assert_eq!(gains[2], [0.0, 0.0]);
        let mut r = Rig::new(grid(4));
        r.m.handle(Msg::Load { set: s.clone(), gains: gains.clone() });
        r.m.handle(Msg::Play);
        r.run(n);
        r.flush();
        let m = db2a(-3.0);
        let xf = r.m.xfade() as usize;
        for i in 0..n {
            let t = if i < xf { i as f32 / xf as f32 } else { 1.0 };
            let (al, ar) = frame(&a, i as u64);
            let (bl, br) = frame(&b, i as u64);
            let want = ((al * gains[0][0] + bl * gains[1][0]) * m * t, (ar * gains[0][1] + br * gains[1][1]) * m * t);
            assert!(close(r.at(i), want, 1e-6), "frame {i}: {:?} vs {want:?}", r.at(i));
        }
    }

    #[test]
    fn live_gain_rules() {
        let d = tmp("rules");
        let mut hard = src(vec![0.0; 4]);
        hard.pan = -1.0;
        let mut auto = src(vec![0.0; 4]);
        auto.automated = true;
        let mut quiet = src(vec![0.0; 4]);
        quiet.vol = -12.0;
        quiet.pan = 0.25;
        let s = set(&d, 1, &[hard, auto, quiet], 0.0);
        // a file rendered hard left has a silent right side: it can't be panned live
        assert_eq!(live_gain(&s.outputs[0], 0.0, 0.0, false), [1.0, 1.0]);
        // automation baked in: only mute is live
        assert_eq!(live_gain(&s.outputs[1], -20.0, 0.7, false), [1.0, 1.0]);
        assert_eq!(live_gain(&s.outputs[1], -20.0, 0.7, true), [0.0, 0.0]);
        // as rendered: unity
        let g = live_gain(&s.outputs[2], -12.0, 0.25, false);
        assert!((g[0] - 1.0).abs() < 1e-6 && (g[1] - 1.0).abs() < 1e-6, "{g:?}");
        // pan 0.25 -> 0: left was 0.75, now 1
        let g = live_gain(&s.outputs[2], -12.0, 0.0, false);
        assert!((g[0] - 1.0 / 0.75).abs() < 1e-6 && (g[1] - 1.0).abs() < 1e-6, "{g:?}");
    }

    #[test]
    fn switch_lands_on_the_next_bar_line_with_a_linear_crossfade() {
        let d = tmp("switch");
        let g = grid(4);
        let n = g.end() as usize + 1000;
        let a = signal(n, sine(220.0, 0.25));
        let b = signal(n, sine(330.0, 0.5));
        let sa = set(&d, 1, &[src(a.clone())], 0.0);
        let sb = set(&d, 2, &[src(b.clone())], 0.0);
        let mut r = Rig::new(g.clone());
        let i0 = start(&mut r, &sa, 0);
        r.run_to(100_000);
        r.m.handle(Msg::Load { set: sb.clone(), gains: unity(&sb) });
        let bar = g.line(2);
        assert_eq!(bar, 164_571);
        assert_eq!(r.m.pending_at(), Some(bar), "the next bar line at least 100 ms ahead");
        r.run_to(200_000);
        r.flush();
        assert_eq!(r.m.pending_at(), None);
        assert_eq!(r.m.shared.last_switch_at.load(Ordering::Relaxed), bar);
        let xf = r.m.xfade() as u64;
        assert_eq!(xf, 240);
        for pos in 101_000..200_000u64 {
            let got = r.at(i0 + pos as usize);
            let (fa, fb) = (frame(&a, pos), frame(&b, pos));
            let want = if pos < bar {
                fa
            } else if pos >= bar + xf {
                fb
            } else {
                let k = (pos - bar) as f32 / xf as f32;
                (fa.0 * (1.0 - k) + fb.0 * k, fa.1 * (1.0 - k) + fb.1 * k)
            };
            assert!(close(got, want, 1e-6), "pos {pos}: {got:?} vs {want:?}");
        }
    }

    #[test]
    fn switch_to_the_same_audio_changes_nothing() {
        let d = tmp("same");
        let g = grid(4);
        let n = g.end() as usize;
        let a = signal(n, sine(1234.5, 0.7));
        let sa = set(&d, 1, &[src(a.clone())], -1.5);
        let sb = set(&d, 2, &[src(a.clone())], -1.5);
        let mut r = Rig::new(g.clone());
        let i0 = start(&mut r, &sa, 0);
        r.run_to(50_000);
        r.m.handle(Msg::Load { set: sb.clone(), gains: unity(&sb) });
        r.run_to(120_000);
        r.flush();
        assert_eq!(r.m.shared.last_switch_at.load(Ordering::Relaxed), g.line(1));
        let m = db2a(-1.5);
        let mut worst = 0f32;
        for pos in 1000..120_000u64 {
            let got = r.at(i0 + pos as usize);
            let w = frame(&a, pos);
            worst = worst.max((got.0 - w.0 * m).abs()).max((got.1 - w.1 * m).abs());
        }
        assert!(worst < 1e-6, "largest difference {worst}");
    }

    #[test]
    fn crossfade_between_levels_has_no_step() {
        let d = tmp("dc");
        let g = grid(4);
        let n = g.end() as usize;
        let sa = set(&d, 1, &[src(vec![0.5; 2 * n])], 0.0);
        let sb = set(&d, 2, &[src(vec![-0.5; 2 * n])], 0.0);
        let mut r = Rig::new(g.clone());
        let i0 = start(&mut r, &sa, 0);
        r.run_to(30_000);
        r.m.handle(Msg::Load { set: sb.clone(), gains: unity(&sb) });
        r.run_to(100_000);
        r.flush();
        let mut step = 0f32;
        for pos in 1000..99_000usize {
            let (x, y) = (r.at(i0 + pos), r.at(i0 + pos + 1));
            step = step.max((y.0 - x.0).abs());
        }
        assert!(step <= 1.0 / 240.0 + 1e-6, "largest step between frames {step}");
        assert_eq!(r.at(i0 + 99_000), (-0.5, -0.5));
    }

    #[test]
    fn bar_line_under_100_ms_away_waits_for_the_next_one() {
        let d = tmp("close");
        let g = grid(4);
        let n = g.end() as usize;
        let sa = set(&d, 1, &[src(vec![0.1; 2 * n])], 0.0);
        let sb = set(&d, 2, &[src(vec![0.2; 2 * n])], 0.0);
        let mut r = Rig::new(g.clone());
        start(&mut r, &sa, 0);
        r.run_to(g.line(1) - 4799); // 4799 frames < 100 ms
        r.m.handle(Msg::Load { set: sb.clone(), gains: unity(&sb) });
        assert_eq!(r.m.pending_at(), Some(g.line(2)));
        r.m.handle(Msg::Load { set: sb.clone(), gains: unity(&sb) }); // a newer one replaces it
        let mut r2 = Rig::new(g.clone());
        start(&mut r2, &sa, 0);
        r2.run_to(g.line(1) - 4800); // exactly 100 ms
        r2.m.handle(Msg::Load { set: sb.clone(), gains: unity(&sb) });
        assert_eq!(r2.m.pending_at(), Some(g.line(1)));
    }

    #[test]
    fn switch_after_the_loop_wraps() {
        let d = tmp("wrap");
        let g = grid(4);
        let n = g.end() as usize;
        let a = signal(n, |i| (i as f32 * 1e-6, 0.3));
        let b = signal(n, |i| (-(i as f32) * 1e-6, -0.3));
        let sa = set(&d, 1, &[src(a.clone())], 0.0);
        let sb = set(&d, 2, &[src(b.clone())], 0.0);
        let xf = 240u64;
        // the loop start is the next bar line in playback order, far enough away: switch at the wrap
        let mut r = Rig::new(g.clone());
        r.m.handle(Msg::Loop(0, g.line(2)));
        let i0 = start(&mut r, &sa, 0);
        let before = g.line(2) - 10_000;
        r.run_to(before);
        r.m.handle(Msg::Load { set: sb.clone(), gains: unity(&sb) });
        assert_eq!(r.m.pending_at(), Some(0));
        r.run(20_000);
        assert_eq!(r.m.pos(), 10_000);
        r.flush();
        let wrap_i = i0 + g.line(2) as usize;
        for k in 0..2000u64 {
            let got = r.at(wrap_i + k as usize);
            let (fa, fb) = (frame(&a, g.line(2) + k), frame(&b, k));
            let want = if k >= xf {
                fb
            } else {
                let t = k as f32 / xf as f32;
                (fa.0 * (1.0 - t) + fb.0 * t, fa.1 * (1.0 - t) + fb.1 * t)
            };
            assert!(close(got, want, 1e-6), "k {k}: {got:?} vs {want:?}");
        }
        // the loop end is under 100 ms away: the next bar line after the loop start
        let mut r = Rig::new(g.clone());
        r.m.handle(Msg::Loop(0, g.line(2)));
        start(&mut r, &sa, 0);
        r.run_to(g.line(2) - 2000);
        r.m.handle(Msg::Load { set: sb.clone(), gains: unity(&sb) });
        assert_eq!(r.m.pending_at(), Some(g.line(1)));
        r.run(2000 + g.line(1) as usize + 10);
        assert_eq!(r.m.shared.last_switch_at.load(Ordering::Relaxed), g.line(1));
    }

    #[test]
    fn loop_wraps_on_the_exact_frame_with_a_crossfade() {
        let d = tmp("loop");
        let g = grid(4);
        let n = g.end() as usize + 48000;
        let a = signal(n, |i| (i as f32 * 1e-6, -(i as f32) * 1e-6));
        let sa = set(&d, 1, &[src(a.clone())], 0.0);
        let (la, lb) = (g.line(1), g.line(3));
        let len = lb - la;
        let mut r = Rig::new(g.clone());
        r.m.handle(Msg::Loop(la, lb));
        let from = lb - 1000;
        let i0 = start(&mut r, &sa, from);
        let total = 2 * len as usize + 5000;
        r.run(total - r.m.xfade() as usize);
        assert_eq!(r.m.pos(), la + (from - la + total as u64) % len);
        r.flush();
        let xf = r.m.xfade() as u64;
        // first wrap 1000 frames after the start
        let w = i0 + 1000;
        for k in 0..3000u64 {
            let got = r.at(w + k as usize);
            let (old, new) = (frame(&a, lb + k), frame(&a, la + k));
            let want = if k >= xf {
                new
            } else {
                let t = k as f32 / xf as f32;
                (old.0 * (1.0 - t) + new.0 * t, old.1 * (1.0 - t) + new.1 * t)
            };
            assert!(close(got, want, 1e-6), "k {k}: {got:?} vs {want:?}");
        }
        // second wrap one loop length later
        let got = r.at(w + len as usize + 500);
        assert!(close(got, frame(&a, la + 500), 1e-6));
    }

    #[test]
    fn a_playhead_past_the_loop_jumps_into_it_when_the_loop_is_set() {
        let d = tmp("past");
        let g = grid(4);
        let n = g.end() as usize;
        let sa = set(&d, 1, &[src(vec![0.1; 2 * n])], 0.0);
        let mut r = Rig::new(g.clone());
        start(&mut r, &sa, g.line(3));
        r.m.handle(Msg::Loop(g.line(0), g.line(1)));
        r.run(10);
        assert_eq!(r.m.pos(), 10);
    }

    #[test]
    fn stop_fades_out_and_holds_the_position() {
        let d = tmp("stop");
        let g = grid(4);
        let n = g.end() as usize;
        let sa = set(&d, 1, &[src(vec![0.4; 2 * n])], 0.0);
        let mut r = Rig::new(g.clone());
        let i0 = start(&mut r, &sa, 0);
        r.run_to(10_000);
        r.m.handle(Msg::Stop);
        r.run(5000);
        assert!(!r.m.playing());
        assert_eq!(r.m.pos(), 10_240, "the position moves on only through the 5 ms fade");
        r.flush();
        let mut step = 0f32;
        for i in i0 + 9000..i0 + 11_000 {
            step = step.max((r.at(i + 1).0 - r.at(i).0).abs());
        }
        assert!(step <= 0.4 / 240.0 + 1e-6, "{step}");
        assert_eq!(r.at(i0 + 10_300), (0.0, 0.0));
    }

    #[test]
    fn a_gain_change_ramps_over_5_ms() {
        let d = tmp("gain");
        let g = grid(4);
        let n = g.end() as usize;
        let sa = set(&d, 7, &[src(vec![0.5; 2 * n])], 0.0);
        let mut r = Rig::new(g.clone());
        let i0 = start(&mut r, &sa, 0);
        r.run_to(5000);
        r.m.handle(Msg::Gains { set: 7, gains: vec![[0.0, 2.0]] });
        r.run(2000);
        r.flush();
        assert_eq!(r.at(i0 + 4999), (0.5, 0.5));
        assert_eq!(r.at(i0 + 5000 + 240), (0.0, 1.0));
        let mut step = 0f32;
        for i in i0 + 4990..i0 + 5300 {
            step = step.max((r.at(i + 1).0 - r.at(i).0).abs()).max((r.at(i + 1).1 - r.at(i).1).abs());
        }
        assert!(step <= 0.5 / 240.0 + 1e-6, "{step}");
    }

    #[test]
    fn a_jump_takes_a_waiting_set_at_once() {
        let d = tmp("seek");
        let g = grid(4);
        let n = g.end() as usize;
        let sa = set(&d, 1, &[src(vec![0.1; 2 * n])], 0.0);
        let sb = set(&d, 2, &[src(vec![0.2; 2 * n])], 0.0);
        let mut r = Rig::new(g.clone());
        let i0 = start(&mut r, &sa, 0);
        r.run_to(1000);
        r.m.handle(Msg::Load { set: sb.clone(), gains: unity(&sb) });
        assert!(r.m.pending_at().is_some());
        r.m.handle(Msg::Seek(g.line(2)));
        assert_eq!(r.m.pending_at(), None);
        r.run(1000);
        assert_eq!(r.m.pos(), g.line(2) + 1000);
        r.flush();
        assert_eq!(r.at(i0 + 1000 + 500), (0.2, 0.2));
    }

    #[test]
    fn meters_read_each_output_after_its_fader() {
        let d = tmp("meters");
        let n = 24000;
        // output 0 peaks at 0.5, output 1 at 0.25, output 2 at 0.8 but is muted
        let s = set(&d, 5, &[src(signal(n, |i| (if i == 777 { 0.5 } else { 0.1 }, 0.0))), src(signal(n, |i| (0.0, if i == 1500 { -0.25 } else { 0.05 }))), src(signal(n, |_| (0.8, 0.8)))], 0.0);
        let gains: Gains = vec![[1.0, 1.0], [2.0, 2.0], [0.0, 0.0]];
        let mut r = Rig::new(grid(4));
        r.m.handle(Msg::Load { set: s.clone(), gains });
        r.m.handle(Msg::Play);
        r.run(n);
        let lv = r.m.shared.meters.take();
        assert_eq!(lv.set, 5);
        assert!((lv.outs[0] - 0.5).abs() < 1e-6, "{:?}", lv.outs);
        assert!((lv.outs[1] - 0.5).abs() < 1e-6, "the fader doubles the 0.25 peak: {:?}", lv.outs);
        assert_eq!(lv.outs[2], 0.0, "a muted output reads nothing");
        assert_eq!(lv.outs[3], 0.0, "no output there");
        assert!(lv.master > 0.499 && lv.master < 1.0, "master {}", lv.master);
        // reading starts the peaks again: the next read holds only what played since
        r.m.handle(Msg::Stop);
        r.run(r.m.xfade() as usize + 5000);
        let lv = r.m.shared.meters.take();
        assert!(lv.outs[0] < 0.2 && lv.outs[1] < 0.2, "{:?}", lv.outs);
    }

    #[test]
    fn meters_follow_a_gain_change_and_the_set_that_plays() {
        let d = tmp("meters2");
        let n = 48000;
        let a = set(&d, 1, &[src(signal(n, |_| (0.4, 0.4))), src(signal(n, |_| (0.1, 0.1)))], 0.0);
        let b = set(&d, 2, &[src(signal(n, |_| (0.2, 0.2)))], 0.0);
        let mut r = Rig::new(grid(4));
        r.m.handle(Msg::Load { set: a.clone(), gains: unity(&a) });
        r.m.handle(Msg::Play);
        r.run(4000);
        r.m.shared.meters.take();
        r.m.handle(Msg::Gains { set: 1, gains: vec![[0.5, 0.5], [1.0, 1.0]] });
        r.run(4000);
        let lv = r.m.shared.meters.take();
        assert_eq!(lv.set, 1);
        assert!((lv.outs[0] - 0.4).abs() < 1e-6, "the 5 ms ramp is over by the end: {:?}", lv.outs);
        r.run(4000);
        let lv = r.m.shared.meters.take();
        assert!((lv.outs[0] - 0.2).abs() < 1e-6 && (lv.outs[1] - 0.1).abs() < 1e-6, "{:?}", lv.outs);
        // a new set takes over: the meters say which set they read and start from zero
        r.m.handle(Msg::Load { set: b.clone(), gains: unity(&b) });
        r.m.handle(Msg::Seek(0));
        r.run(6000);
        let lv = r.m.shared.meters.take();
        assert_eq!(lv.set, 2);
        assert!((lv.outs[0] - 0.2).abs() < 1e-6 && lv.outs[1] == 0.0, "{:?}", lv.outs);
    }

    #[test]
    fn the_master_meter_reads_the_loudness_of_the_output() {
        let d = tmp("lufs");
        let n = 48000 * 2;
        let s = set(&d, 1, &[src(signal(n, |i| {
            let v = 0.25 * (2.0 * std::f32::consts::PI * 997.0 * i as f32 / SR as f32).sin();
            (v, v)
        }))], 0.0);
        let mut r = Rig::new(BarGrid::new(120.0, 2, SR));
        assert_eq!(r.m.shared.meters.take().lufs, None, "silent before anything plays");
        r.m.handle(Msg::Load { set: s.clone(), gains: unity(&s) });
        r.m.handle(Msg::Play);
        r.run(48000);
        let lv = r.m.shared.meters.take();
        // 0.25 is 12 dB under full scale in both channels: -12 LUFS
        let l = lv.lufs.expect("a reading after a second of sound");
        assert!((l + 12.04).abs() < 0.3, "{l}");
        assert!((lv.master - 0.25).abs() < 0.01, "{}", lv.master);
        r.m.handle(Msg::Stop);
        r.run(48000);
        assert_eq!(r.m.shared.meters.take().lufs, None, "silent again after the tone stops");
    }

    #[test]
    fn bar_grid_lines() {
        let g = grid(86);
        assert_eq!(g.line(0), 0);
        assert_eq!(g.line(1), 82_286);
        assert_eq!(g.first_at_or_after(1), 82_286);
        assert_eq!(g.first_at_or_after(82_286), 82_286);
        assert_eq!(g.first_at_or_after(82_287), 164_571);
        assert_eq!(g.end(), (86.0f64 * 240.0 / 140.0 * 48000.0).round() as u64);
    }

    /// 120 bpm; a 7/8 bar from bar 2 (3.5 beats); 60 bpm from bar 3.
    fn changing_grid(bars: u32) -> BarGrid {
        use music_model::song::Num;
        use music_model::timing::{engine_map, SigMark, TempoMark};
        let m = engine_map(SR as f64, 120.0, &[TempoMark { bar: 3, bpm: Num::i(60), ramp: false }], &[SigMark { bar: 2, num: 7, den: 8 }]).unwrap();
        BarGrid::with_map(120.0, bars, m)
    }

    #[test]
    fn bar_grid_follows_tempo_and_signature_changes() {
        use music_model::timing::Timing;
        let g = changing_grid(8);
        assert!(!g.steady());
        // 2 s, 1.75 s, then 3.5 s bars
        assert_eq!([g.line(0), g.line(1), g.line(2), g.line(3)], [0, 96000, 180000, 348000]);
        assert_eq!(g.first_at_or_after(1), 96000);
        assert_eq!(g.first_at_or_after(96000), 96000);
        assert_eq!(g.first_at_or_after(96001), 180000);
        assert_eq!(g.first_at_or_after(180001), 348000);
        assert_eq!(changing_grid(3).end(), 348000);
        // the same bar lines as the song's timing
        let t = Timing::new(
            120.0,
            &[music_model::timing::TempoMark { bar: 3, bpm: music_model::song::Num::i(60), ramp: false }],
            &[music_model::timing::SigMark { bar: 2, num: 7, den: 8 }],
        )
        .unwrap();
        for bar in 1..=6 {
            let want = (t.bar_time(bar as f64) * SR as f64).round() as u64;
            assert_eq!(g.line(bar as u64 - 1), want, "bar {bar}");
        }
        assert_eq!(g.nearest_bar(100000), 1);
        assert_eq!(g.nearest_bar(170000), 2);
        // a steady grid is still the plain one
        assert!(grid(4).steady());
        assert_eq!(grid(4).nearest_bar(82_286), 1);
    }
}
