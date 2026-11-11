//! The processor: runs a graph block by block. The real-time engine and the offline render both
//! use it, so a render gives the numbers playback gives.
//!
//! Per block: each level of the graph runs in order (a level's nodes in parallel on the worker
//! pool when there are enough of them), then the master stage (gain, true-peak limiter) and the
//! metronome. Blocks split at the loop end and at the switch to a waiting graph.
//!
//! A new graph switches in at the next bar line at least 100 ms ahead (at once while stopped).
//! At the switch, devices the new graph keeps move over with their state, and everything that
//! differs crossfades over 5 ms, so an edit while the song plays makes no click:
//!
//! - a device that is replaced fades out beside its replacement;
//! - an insert that is new, or whose bypass went off, fades in from the dry signal; one that is
//!   bypassed or removed (the engine keeps it for the fade, `NodeSpec::leaving`) fades out to it;
//! - a node's changed clips crossfade;
//! - a fader, send, polarity or stereo separation whose automation lane was added, edited or
//!   removed crossfades from the old gain to the new one; a device parameter's edited lane
//!   crossfades its values;
//! - a removed node (a ghost the engine adds) fades out.
//!
//! Nothing here allocates or frees: graphs and devices that are done with go back to the control
//! thread.
//!
//! Devices run on while the transport is stopped, so tails ring out. A play from stopped clears
//! every device and delay line first (`reset_sound`), so it gives the numbers an offline render
//! from the same frame gives, whatever played or how long the transport stood still before. When
//! something still sounds, the output fades out over 5 ms first and the play starts on the frame
//! after the fade, 240 frames after the call at 48 kHz (a play out of silence starts at once). The audio clips already
//! under way at the start frame fade in over 5 ms.
//!
//! A fader, pan, send level or master gain set while the engine runs glides to its new value
//! (`smooth::Glide`); mute ramps over 5 ms.


use crate::device::{Device, Event, ParamLane, ProcessCtx};
use crate::graph::{db2a, fader_gains, From, Graph, Node, Slot, Stereo, Tap, MAX_LANES_PER_DEVICE};
use crate::limiter::Limiter;
use crate::pool::Pool;
use crate::smooth::Glide;
use crate::time::{TempoMap, Transport};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;

/// Things the audio thread is done with, freed on the control thread.
pub enum Garbage {
    Graph(Box<Graph>),
    Device(Box<dyn Device>),
    Limiter(Box<Limiter>),
}

pub(crate) enum Bin {
    Queue(rtrb::Producer<Garbage>),
    /// Offline: free right away.
    Drop,
}

/// Counters the audio side publishes (all relaxed atomics).
#[derive(Default)]
pub struct Shared {
    /// Audible timeline frame (the playhead minus the graph latency).
    pub position: AtomicI64,
    pub playing: AtomicBool,
    /// Generation of the graph that plays.
    pub live_generation: AtomicU64,
    /// Latency of the graph that plays, from the timeline to the output, in frames.
    pub live_latency: AtomicU64,
    pub swaps: AtomicU64,
    pub blocks: AtomicU64,
    /// Time of the last block and the slowest block since the engine started, in ns.
    pub last_ns: AtomicU64,
    pub max_ns: AtomicU64,
    /// Frames of the last process call.
    pub last_frames: AtomicU64,
    pub events_dropped: AtomicU64,
    pub devices_missing: AtomicU64,
    pub garbage_leaked: AtomicU64,
    /// Timeline frame a waiting graph switches in at, or -1 (none waiting, or it waits for the
    /// transport to play).
    pub pending_at: AtomicI64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum XKind {
    /// To a new graph (the old one is `retiring`).
    Swap,
    /// Seek or loop wrap: the clips at old_t fade out.
    Jump(i64),
    /// Transport stop: the clips at old_t fade out, nothing new starts.
    Stop(i64),
    /// Play from stopped at this frame: the clips already under way there fade in.
    Start(i64),
}

/// The fade of the output before a play from stopped resets the sound.
#[derive(Clone, Copy)]
struct Prefade {
    done: u32,
    len: u32,
    /// Play when the fade is done (false: a stop came in between; the sound is still reset).
    play: bool,
}

/// A play from stopped fades the output first when the last block's peak was above this
/// (-120 dBFS). Under it there is nothing to hear being cut.
const PREFADE_ABOVE: f32 = 1e-6;

#[derive(Clone, Copy)]
struct Xf {
    done: u32,
    len: u32,
    /// Frames the crossfade runs on after `len`: a switch's crossfade of a device that comes in
    /// late (`Slot::xf_off`) ends there.
    hold: u32,
    kind: XKind,
}

impl Xf {
    #[inline]
    fn w_new(&self, i: usize) -> f32 {
        ((self.done as f32 + i as f32) / self.len as f32).min(1.0)
    }

    /// `w_new` started `off` frames late: 0 up to `off`, then the same ramp.
    #[inline]
    fn w_from(&self, i: usize, off: u32) -> f32 {
        if off == 0 {
            return self.w_new(i);
        }
        let k = self.done as i64 + i as i64 - off as i64;
        if k <= 0 {
            0.0
        } else {
            (k as f32 / self.len as f32).min(1.0)
        }
    }
}

/// What every node needs to know about the block.
struct Blk {
    t: i64,
    n: usize,
    playing: bool,
    /// Seek, loop wrap or play start: notes off and chase.
    jump: bool,
    /// Transport stopped at this block: notes off.
    stop_notes: bool,
    xf: Option<Xf>,
    old: *const Graph,
    tempo: *const TempoMap,
    loop_range: Option<(i64, i64)>,
    dropped: *const AtomicU64,
}

struct JobCtx {
    g: *const Graph,
    base: usize,
    blk: *const Blk,
}

unsafe fn node_job(ctx: *const (), i: usize) {
    let c = &*(ctx as *const JobCtx);
    process_node(&*c.g, c.base + i, &*c.blk);
}

struct Metronome {
    on: bool,
    level: f32,
    phase: f64,
    inc: f64,
    env: f32,
    decay: f32,
}

impl Metronome {
    fn new() -> Metronome {
        Metronome { on: false, level: db2a(-20.0), phase: 0.0, inc: 0.0, env: 0.0, decay: 0.0 }
    }

    /// Add clicks for audible frames [a, a + n): accent on the bar, a click on every beat of
    /// the time signature.
    fn run(&mut self, tempo: &TempoMap, a: i64, l: &mut [f32], r: &mut [f32]) {
        let n = l.len();
        let sr = tempo.sample_rate();
        let mut k = 0usize;
        while k < n {
            // the next click at or after frame a + k
            let f = a + k as i64;
            let beat = tempo.beat_of_frame(f as f64);
            let (bar, in_bar) = tempo.bar_of_beat(beat);
            let (_, den) = tempo.sig_at_beat(beat);
            let unit = 4.0 / den as f64;
            let bar_start = beat - in_bar;
            let mut nb = (in_bar / unit).ceil() * unit;
            let mut accent = nb < 1e-9;
            let next_bar = tempo.beat_of_bar(bar + 1);
            if bar_start + nb >= next_bar - 1e-9 {
                nb = next_bar - bar_start;
                accent = true;
            }
            let cf = tempo.frame_of_beat(bar_start + nb).round() as i64;
            let cf = cf.max(f);
            let until = ((cf - a) as usize).min(n);
            self.voice(&mut l[k..until], &mut r[k..until]);
            k = until;
            if k < n && cf == a + k as i64 {
                self.phase = 0.0;
                self.inc = if accent { 1500.0 } else { 1000.0 } / sr;
                self.env = if accent { 1.0 } else { 0.6 };
                self.decay = (-1.0 / (0.015 * sr)).exp() as f32;
                self.voice(&mut l[k..k + 1], &mut r[k..k + 1]);
                k += 1;
            }
        }
    }

    fn voice(&mut self, l: &mut [f32], r: &mut [f32]) {
        if self.env < 1e-5 {
            return;
        }
        for i in 0..l.len() {
            let s = (2.0 * std::f64::consts::PI * self.phase).sin() as f32 * self.env * self.level;
            self.phase += self.inc;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            }
            self.env *= self.decay;
            l[i] += s;
            r[i] += s;
        }
    }
}

pub(crate) struct Processor {
    pub graph: Option<Box<Graph>>,
    retiring: Option<Box<Graph>>,
    pending: Option<Box<Graph>>,
    pending_at: Option<i64>,
    /// The switch frame comes after the next loop wrap.
    pending_after_wrap: bool,
    pub t: i64,
    pub playing: bool,
    pub loop_range: Option<(i64, i64)>,
    xf: Option<Xf>,
    jump_next: bool,
    stop_next: bool,
    master_gain_db: f32,
    /// Master gain in dB: `master_gain_db` plus the graph's master stage gain.
    master_gain: Glide,
    /// Frames processed since the engine started: the clock the glides measure their steps on.
    clock: u64,
    prefade: Option<Prefade>,
    /// Peak of the last block's output.
    last_peak: f32,
    metro: Metronome,
    pool: Option<Pool>,
    bin: Bin,
    stash: Vec<Garbage>,
    pub shared: Arc<Shared>,
    /// Mark this thread as audio code (for the allocation check); off for offline renders.
    rt: bool,
}

pub(crate) const MIN_AHEAD_S: f64 = 0.1;

impl Processor {
    pub fn new(bin: Bin, threads: usize, rt: bool) -> Processor {
        Processor {
            graph: None,
            retiring: None,
            pending: None,
            pending_at: None,
            pending_after_wrap: false,
            t: 0,
            playing: false,
            loop_range: None,
            xf: None,
            jump_next: false,
            stop_next: false,
            master_gain_db: 0.0,
            master_gain: Glide::db(0.0, 48000.0),
            clock: 0,
            prefade: None,
            last_peak: 0.0,
            metro: Metronome::new(),
            pool: (threads > 0).then(|| Pool::new(threads)),
            bin,
            stash: Vec::with_capacity(256),
            shared: Arc::new(Shared::default()),
            rt,
        }
    }

    fn throw(&mut self, g: Garbage) {
        match &mut self.bin {
            Bin::Drop => drop(g),
            Bin::Queue(q) => {
                if let Err(rtrb::PushError::Full(g)) = q.push(g) {
                    if self.stash.len() < self.stash.capacity() {
                        self.stash.push(g);
                    } else {
                        self.shared.garbage_leaked.fetch_add(1, Ordering::Relaxed);
                        std::mem::forget(g);
                    }
                }
            }
        }
    }

    fn flush_stash(&mut self) {
        if let Bin::Queue(q) = &mut self.bin {
            while let Some(g) = self.stash.pop() {
                if let Err(rtrb::PushError::Full(g)) = q.push(g) {
                    self.stash.push(g);
                    break;
                }
            }
        }
    }

    fn xf_len(&self) -> u32 {
        let sr = self.graph.as_ref().map(|g| g.sample_rate).unwrap_or(48000.0);
        (sr * 0.005).round() as u32
    }

    // ------------------------------------------------------------ control (called between blocks)

    pub fn set_graph(&mut self, g: Box<Graph>) {
        if let Some(p) = self.pending.take() {
            self.throw(Garbage::Graph(p));
        }
        self.pending = Some(g);
        if self.graph.is_none() || !self.playing {
            self.do_swap();
        } else {
            self.schedule_pending();
        }
    }

    fn schedule_pending(&mut self) {
        if let (Some(_), Some(g)) = (&self.pending, &self.graph) {
            let ahead = (MIN_AHEAD_S * g.sample_rate).round() as i64;
            let mut at = g.tempo.bar_line_at_or_after(self.t + ahead);
            if let Some((a, b)) = self.loop_range {
                if self.t < b && at >= b {
                    // past the loop end: the first bar line after the loop start, far enough on
                    let left = b - self.t;
                    let need = a + (ahead - left).max(0);
                    at = g.tempo.bar_line_at_or_after(need);
                    if at >= b {
                        at = a;
                    }
                    // the switch happens after the wrap: mark it in playback order
                    self.pending_at = Some(at);
                    self.pending_after_wrap = true;
                    return;
                }
            }
            self.pending_at = Some(at);
            self.pending_after_wrap = false;
        }
    }

    pub fn play(&mut self) {
        if self.playing {
            return;
        }
        if let Some(p) = self.prefade.as_mut() {
            p.play = true;
            return;
        }
        if self.graph.is_some() && self.last_peak > PREFADE_ABOVE {
            // something still sounds (a tail, a held note): fade it out, then start
            self.prefade = Some(Prefade { done: 0, len: self.xf_len(), play: true });
        } else {
            self.start();
        }
    }

    /// Start playing at `self.t`, from cleared devices.
    fn start(&mut self) {
        self.playing = true;
        self.jump_next = true;
        self.reset_sound();
        if self.graph.is_some() {
            self.xf = Some(Xf { done: 0, len: self.xf_len(), hold: 0, kind: XKind::Start(self.t) });
        }
        self.schedule_pending();
    }

    /// Clear everything that carries sound or a running count from block to block: device
    /// state (voices, tails, envelopes, phases), delay lines, held notes, the limiter, and any
    /// crossfade. Playback then starts as an offline render of the same graph does, whatever
    /// ran before: devices keep running while stopped (tails ring out, a sample-and-hold or an
    /// LFO keeps counting), so without this a play would depend on how long the transport
    /// stood still and on what played last.
    fn reset_sound(&mut self) {
        if self.xf.is_some() {
            self.end_xfade();
        }
        let Some(g) = self.graph.as_mut() else { return };
        for i in 0..g.nodes.len() {
            let n = unsafe { g.node_mut(i) };
            for s in n.slots.iter_mut() {
                if let Some(d) = s.dev.as_mut() {
                    d.reset();
                }
                if let Some(sc) = s.sc.as_mut() {
                    sc.delay.clear();
                }
            }
            for e in n.inputs.iter_mut() {
                e.delay.clear();
            }
            if let Some(b) = n.bus_in.as_mut() {
                b.delay.clear();
            }
            n.sounding.clear();
            for r in [&mut n.mute, &mut n.pol, &mut n.width] {
                let t = r.target;
                r.jump(t);
            }
            for r in [&mut n.vol, &mut n.pan_g] {
                let t = r.target;
                r.jump(t);
            }
            for s in n.sends.iter_mut() {
                let t = s.level.target;
                s.level.jump(t);
            }
        }
        if let Some(l) = g.limiter.as_mut() {
            l.reset();
        }
        let t = self.master_gain.target;
        self.master_gain.jump(t);
    }

    pub fn stop(&mut self) {
        if self.playing {
            self.playing = false;
            self.stop_next = true;
            self.xf = Some(Xf { done: 0, len: self.xf_len(), hold: 0, kind: XKind::Stop(self.t) });
            if self.pending.is_some() {
                self.do_swap();
            }
        } else if let Some(p) = self.prefade.as_mut() {
            // the play that started the fade is called off
            p.play = false;
        }
    }

    pub fn seek(&mut self, frame: i64) {
        if self.playing {
            self.xf = Some(Xf { done: 0, len: self.xf_len(), hold: 0, kind: XKind::Jump(self.t) });
        }
        self.t = frame;
        self.jump_next = true;
        self.schedule_pending();
    }

    pub fn set_loop(&mut self, r: Option<(i64, i64)>) {
        self.loop_range = r.filter(|(a, b)| b > a);
        self.schedule_pending();
    }

    pub fn set_master_gain(&mut self, db: f32) {
        self.master_gain_db = crate::loudness::limit_master_gain(db as f64) as f32;
        let db = self.master_gain_db + self.graph.as_ref().map(|g| g.master_stage.gain_db).unwrap_or(0.0);
        if self.graph.is_some() {
            // also while stopped: a tail may be ringing (a play resets the glide to its target)
            self.master_gain.set(db, self.clock);
        } else {
            self.master_gain.jump(db);
        }
    }

    pub fn set_metronome(&mut self, on: bool, db: f32) {
        self.metro.on = on;
        self.metro.level = db2a(db.clamp(-60.0, 0.0));
    }

    /// A set value for a device in the playing graph, or new in the graph waiting to switch in
    /// (smoothed by the device).
    pub fn set_param(&mut self, dev: crate::graph::DeviceId, id: u32, value: f64) {
        let playing = self.graph.as_ref().and_then(|g| g.device_at(dev).map(|(n, s)| (g, n, s)));
        let waiting = || self.pending.as_ref().and_then(|g| g.device_at(dev).map(|(n, s)| (g, n, s)));
        let Some((g, n, s)) = playing.or_else(waiting) else { return };
        let slot = unsafe { &mut g.node_mut(n).slots[s] };
        if slot.bypass {
            // a bypassed device doesn't run: its set values wait for it, one per parameter
            if let Some(e) = slot.ui.iter_mut().find(|e| matches!(e, Event::Param { id: i, .. } if *i == id)) {
                *e = Event::Param { offset: 0, id, value };
                return;
            }
        }
        if slot.ui.len() < slot.ui.capacity() {
            slot.ui.push(Event::Param { offset: 0, id, value });
        } else {
            self.shared.events_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A live event (MIDI input, the piano roll's audition) for a device in the playing graph,
    /// at the start of the next block.
    pub fn send_event(&mut self, dev: crate::graph::DeviceId, e: Event) {
        let Some(g) = &self.graph else { return };
        if let Some((n, s)) = g.device_at(dev) {
            let slot = unsafe { &mut g.node_mut(n).slots[s] };
            if slot.ui.len() < slot.ui.capacity() {
                slot.ui.push(e.sanitized().at(0));
            } else {
                self.shared.events_dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn set_fader(&mut self, node: crate::graph::NodeId, volume_db: f32, pan: f32, mute: bool) {
        let Some(g) = &self.graph else { return };
        if let Some(i) = g.index_of(node) {
            let n = unsafe { g.node_mut(i) };
            if volume_db.is_nan() || pan.is_nan() {
                return;
            }
            n.volume_db = volume_db;
            n.pan = pan.clamp(-1.0, 1.0);
            n.vol.set(volume_db, self.clock);
            n.pan_g.set(n.pan, self.clock);
            n.mute.set(if mute { 0.0 } else { 1.0 });
        }
    }

    pub fn set_send(&mut self, node: crate::graph::NodeId, index: usize, level_db: f32) {
        let Some(g) = &self.graph else { return };
        if let Some(i) = g.index_of(node) {
            let n = unsafe { g.node_mut(i) };
            if let Some(s) = n.sends.get_mut(index) {
                if !level_db.is_nan() {
                    s.level.set(level_db, self.clock);
                }
            }
        }
    }

    /// Switch to the waiting graph now.
    fn do_swap(&mut self) {
        let Some(mut new) = self.pending.take() else { return };
        self.pending_at = None;
        let xf_len = (new.sample_rate * 0.005).round() as u32;
        // with nothing sounding yet the master level is set at once, not faded from the old one
        let first = self.graph.is_none() || !self.playing;
        if let Some(mut old) = self.graph.take() {
            if old.tempo != new.tempo {
                self.t = old.tempo.remap_frame(self.t, &new.tempo);
                if let Some((a, b)) = self.loop_range {
                    self.loop_range = Some((old.tempo.remap_frame(a, &new.tempo), old.tempo.remap_frame(b, &new.tempo)));
                }
            }
            let clock = self.clock;
            // the latest a device's side of the crossfade starts (`Slot::xf_off`)
            let mut hold = 0u32;
            for i in 0..new.nodes.len() {
                let nn = unsafe { new.node_mut(i) };
                let mut new_inst = false;
                let first_effect = nn.has_instrument as usize;
                for (k, slot) in nn.slots.iter_mut().enumerate() {
                    let insert = k >= first_effect;
                    match old.device_at(slot.id) {
                        Some((on, os)) => {
                            let oslot = unsafe { &mut old.node_mut(on).slots[os] };
                            let was_bypassed = oslot.bypass;
                            let od = oslot.dev.take();
                            // an insert whose bypass changed fades between the dry signal and the device
                            slot.xfade = insert && was_bypassed != slot.bypass;
                            if slot.keep {
                                slot.dev = od;
                                // set values that arrived for the old graph and weren't played yet
                                for e in oslot.ui.drain(..) {
                                    if slot.ui.len() < slot.ui.capacity() {
                                        slot.ui.push(e);
                                    }
                                }
                            } else if let Some(od) = od {
                                if insert && was_bypassed {
                                    // it made no sound: nothing to fade out
                                    self.throw(Garbage::Device(od));
                                } else {
                                    // the new device starts cold: its sound comes in once it is through it
                                    slot.xf_off = slot.lat;
                                    slot.fading = Some(od);
                                    slot.fading_started = false;
                                    if k == 0 && nn.has_instrument {
                                        new_inst = true;
                                    }
                                }
                            }
                        }
                        None => {
                            if slot.keep {
                                self.shared.devices_missing.fetch_add(1, Ordering::Relaxed);
                            } else if k == 0 && nn.has_instrument {
                                new_inst = true;
                            } else {
                                // a new insert fades in from the dry signal
                                slot.xfade = !slot.bypass;
                            }
                        }
                    }
                    if slot.xfade && !slot.bypass {
                        // the device comes in from the dry signal: a new one, or a kept one out of
                        // bypass (reset when it went into it) starts cold; its first sound comes
                        // `lat` frames late, at weight 0
                        slot.xf_off = slot.lat;
                    }
                    if slot.xfade || slot.fading.is_some() {
                        hold = hold.max(slot.xf_off);
                    }
                }
                // A removed insert right before a new one, either with latency: the old device
                // fades out beside the new one in its slot, as a replaced device does, so both
                // sides line up in time. Each faded to or from the dry signal instead, the dry
                // signal between them would be out of line by their latency. (With no latency
                // both ways line up, and the new device keeps getting the old one's output faded
                // to the dry signal, as before.)
                for k in first_effect..nn.slots.len().saturating_sub(1) {
                    let (l, r) = nn.slots.split_at_mut(k + 1);
                    let (gone, new_s) = (&mut l[k], &mut r[0]);
                    let latent = gone.lat > 0 || new_s.lat > 0;
                    if latent && gone.leaving && gone.xfade && gone.dev.is_some() && new_s.xfade && !new_s.bypass && !new_s.keep && new_s.fading.is_none() {
                        new_s.fading = gone.dev.take();
                        new_s.fading_started = false;
                        new_s.xfade = false;
                        gone.xfade = false;
                    }
                }
                match old.index_of(nn.id) {
                    Some(oi) => {
                        let on = old.node(oi);
                        // What is in flight on the delay-compensated edges goes on playing. A
                        // latency that changed in the graph changes a line's delay: the signal
                        // through it moves in time, so the old line runs on and fades out as the
                        // new one fades in, its side late by the history it lacks.
                        for k in 0..nn.inputs.len() {
                            let src = new.node(nn.inputs[k].src).id;
                            let send = matches!(nn.inputs[k].from, From::Send(_));
                            if let Some(j) = on.inputs.iter().position(|o| old.node(o.src).id == src && matches!(o.from, From::Send(_)) == send) {
                                let oe = &on.inputs[j];
                                // each old line runs for one new one
                                let taken = nn.inputs[..k].iter().any(|x| x.fade_from == Some(j));
                                let e = &mut nn.inputs[k];
                                e.late = e.delay.carry(&oe.delay);
                                if e.delay.frames() != oe.delay.frames() && !taken {
                                    e.fade_from = Some(j);
                                    hold = hold.max(e.late);
                                }
                            }
                        }
                        if let (Some(b), Some(ob)) = (nn.bus_in.as_mut(), on.bus_in.as_ref()) {
                            if new.node(b.src).id == old.node(ob.src).id && b.bus == ob.bus {
                                b.late = b.delay.carry(&ob.delay);
                                if b.delay.frames() != ob.delay.frames() {
                                    b.fade = true;
                                    hold = hold.max(b.late);
                                }
                            }
                        }
                        for slot in nn.slots.iter_mut() {
                            let Some(sc) = slot.sc.as_mut() else { continue };
                            let src = new.node(sc.src).id;
                            if let Some(os) = on.slots.iter().position(|o| o.id == slot.id) {
                                if let Some(osc) = on.slots[os].sc.as_ref() {
                                    if old.node(osc.src).id == src && osc.tap == sc.tap {
                                        sc.late = sc.delay.carry(&osc.delay);
                                        if sc.delay.frames() != osc.delay.frames() {
                                            sc.fade_from = Some(os);
                                            hold = hold.max(sc.late);
                                        }
                                    }
                                }
                            }
                        }
                        // The node's timeline moved (a latency changed in the graph): its audio
                        // clips and lanes crossfade from where they were, and its notes go on from
                        // where they were sent up to.
                        nn.lat_moved = nn.in_lat != on.in_lat;
                        if nn.lat_moved && self.playing && nn.has_instrument {
                            nn.notes_from = Some(self.t - on.in_lat as i64);
                        }
                        nn.sounding.clear();
                        for s in on.sounding.iter().take(nn.sounding.capacity()) {
                            nn.sounding.push(*s);
                        }
                        if nn.has_instrument && (nn.clips_changed || new_inst) {
                            nn.jump = true;
                        }
                        // A lane that was added, edited or removed: the gain crossfades from the
                        // old node's to this one's (which starts at its target). The same lanes
                        // as before: the fader goes on from where it is.
                        let moved = nn.lat_moved;
                        let differs = |a: Option<usize>, b: Option<usize>, nl: &[crate::graph::LaneRt]| match (a, b) {
                            (None, None) => false,
                            (Some(x), Some(y)) => moved || nl[x].curve != on.lanes[y].curve,
                            _ => true,
                        };
                        nn.fader_xf = differs(nn.vol_lane, on.vol_lane, &nn.lanes) || differs(nn.pan_lane, on.pan_lane, &nn.lanes);
                        nn.strip_xf = differs(nn.pol_lane, on.pol_lane, &nn.lanes) || differs(nn.sep_lane, on.sep_lane, &nn.lanes);
                        if !nn.fader_xf {
                            nn.vol.carry(&on.vol, clock);
                            nn.pan_g.carry(&on.pan_g, clock);
                        }
                        carry_ramp(&mut nn.mute, &on.mute);
                        if nn.strip_xf {
                            // the stage runs for the crossfade even when this graph needs none
                            nn.strip_temp = !nn.strip_stage;
                            nn.strip_stage = true;
                        } else {
                            carry_ramp(&mut nn.pol, &on.pol);
                            carry_ramp(&mut nn.width, &on.width);
                        }
                        for k in 0..nn.sends.len() {
                            let to = new.node(nn.sends[k].to).id;
                            let pre = nn.sends[k].pre;
                            let oj = on.sends.iter().position(|o| old.node(o.to).id == to && o.pre == pre);
                            let xfade = match oj {
                                Some(j) => differs(nn.sends[k].lane, on.sends[j].lane, &nn.lanes),
                                // a new send comes in from silence
                                None => true,
                            };
                            let a = &mut nn.sends[k];
                            a.old = oj;
                            a.xfade = xfade;
                            if let (Some(j), false) = (oj, xfade) {
                                a.level.carry(&on.sends[j].level, clock);
                            }
                        }
                        // a device parameter's lane with a new curve: its values crossfade
                        for ln in nn.lanes.iter_mut() {
                            if matches!(ln.target, crate::graph::Target::Param { .. }) {
                                ln.from_old = on.lanes.iter().position(|o| o.target == ln.target).filter(|&j| moved || on.lanes[j].curve != ln.curve);
                            }
                        }
                    }
                    None => {
                        nn.jump = nn.has_instrument;
                        // a new node starts as it is: nothing to fade from
                        for slot in nn.slots.iter_mut() {
                            slot.xfade = false;
                        }
                    }
                }
            }
            if new.master_stage.ceiling_dbtp == old.master_stage.ceiling_dbtp {
                std::mem::swap(&mut new.limiter, &mut old.limiter);
            }
            if let Some(r) = self.retiring.take() {
                self.throw(Garbage::Graph(r));
            }
            self.retiring = Some(old);
            self.xf = Some(Xf { done: 0, len: xf_len, hold, kind: XKind::Swap });
        } else {
            for i in 0..new.nodes.len() {
                let nn = unsafe { new.node_mut(i) };
                nn.jump = nn.has_instrument;
            }
        }
        let gen = new.generation;
        self.shared.live_latency.store(new.latency as u64, Ordering::Relaxed);
        let mut mg = Glide::db(self.master_gain_db + new.master_stage.gain_db, new.sample_rate);
        if !first {
            mg.carry(&self.master_gain, self.clock);
        }
        self.master_gain = mg;
        self.graph = Some(new);
        self.shared.live_generation.store(gen, Ordering::Relaxed);
        self.shared.swaps.fetch_add(1, Ordering::Relaxed);
    }

    fn end_xfade(&mut self) {
        self.xf = None;
        if let Some(r) = self.retiring.take() {
            self.throw(Garbage::Graph(r));
        }
        let Some(g) = self.graph.take() else { return };
        for i in 0..g.nodes.len() {
            let n = unsafe { g.node_mut(i) };
            if n.ghost {
                n.quiet = true;
            }
            for s in n.slots.iter_mut() {
                if let Some(d) = s.fading.take() {
                    self.throw(Garbage::Device(d));
                }
                if let Some(sc) = s.sc.as_mut() {
                    sc.fade_from = None;
                    sc.late = 0;
                }
                if s.xfade {
                    s.xfade = false;
                    if s.leaving {
                        // faded out: the removed insert goes
                        if let Some(d) = s.dev.take() {
                            self.throw(Garbage::Device(d));
                        }
                    } else if s.bypass {
                        // faded out into bypass: it starts clean when the bypass goes off
                        if let Some(d) = s.dev.as_mut() {
                            d.reset();
                        }
                    }
                }
            }
            n.fader_xf = false;
            n.strip_xf = false;
            n.lat_moved = false;
            for e in n.inputs.iter_mut() {
                e.fade_from = None;
                e.late = 0;
            }
            if let Some(b) = n.bus_in.as_mut() {
                b.fade = false;
                b.late = 0;
            }
            if n.strip_temp {
                n.strip_temp = false;
                n.strip_stage = false;
            }
            for s in n.sends.iter_mut() {
                s.xfade = false;
            }
            for l in n.lanes.iter_mut() {
                l.from_old = None;
            }
        }
        self.graph = Some(g);
    }

    // ------------------------------------------------------------ audio

    /// Fill out (planar stereo, any length).
    pub fn process(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        if self.rt {
            crate::rt::enter();
        }
        let start = std::time::Instant::now();
        self.flush_stash();
        let n = out_l.len();
        let mut done = 0;
        while done < n {
            if let Some(p) = self.prefade {
                if p.done >= p.len {
                    // the output has faded out: clear the sound, and play if that is still
                    // wanted, from the next frame (so the play comes the fade's length after
                    // the call, whatever the callback sizes)
                    self.prefade = None;
                    if p.play {
                        self.start();
                    } else {
                        self.reset_sound();
                    }
                }
            }
            let Some(g) = self.graph.as_ref() else {
                out_l[done..].fill(0.0);
                out_r[done..].fill(0.0);
                break;
            };
            let mut len = (n - done).min(g.max_block);
            if let Some(p) = self.prefade {
                len = len.min((p.len - p.done) as usize);
            }
            if self.playing {
                if let Some(at) = self.pending_at {
                    if !self.pending_after_wrap {
                        if at <= self.t {
                            self.do_swap();
                            continue;
                        }
                        len = len.min((at - self.t) as usize);
                    }
                }
                if let Some((_, b)) = self.loop_range {
                    if self.t < b {
                        len = len.min((b - self.t) as usize);
                    }
                }
            } else if self.pending.is_some() {
                self.do_swap();
                continue;
            }
            self.run_block(&mut out_l[done..done + len], &mut out_r[done..done + len]);
            done += len;
            if self.playing {
                self.t += len as i64;
                if let Some((a, b)) = self.loop_range {
                    if self.t == b {
                        self.xf = Some(Xf { done: 0, len: self.xf_len(), hold: 0, kind: XKind::Jump(self.t) });
                        self.t = a;
                        self.jump_next = true;
                        if self.pending_after_wrap {
                            self.pending_after_wrap = false;
                        } else {
                            self.schedule_pending();
                        }
                    }
                }
            }
        }
        let lat = self.graph.as_ref().map(|g| g.latency as i64).unwrap_or(0);
        self.shared.position.store(self.t - if self.playing { lat } else { 0 }, Ordering::Relaxed);
        self.shared.playing.store(self.playing, Ordering::Relaxed);
        self.shared.pending_at.store(if self.pending.is_some() { self.pending_at.unwrap_or(-1) } else { -1 }, Ordering::Relaxed);
        let ns = start.elapsed().as_nanos() as u64;
        self.shared.last_ns.store(ns, Ordering::Relaxed);
        self.shared.max_ns.fetch_max(ns, Ordering::Relaxed);
        self.shared.last_frames.store(n as u64, Ordering::Relaxed);
        self.shared.blocks.fetch_add(1, Ordering::Relaxed);
        if self.rt {
            crate::rt::leave();
        }
    }

    fn run_block(&mut self, out_l: &mut [f32], out_r: &mut [f32]) {
        let n = out_l.len();
        let gp: *mut Graph = &mut **self.graph.as_mut().unwrap();
        let g: &Graph = unsafe { &*gp };
        let blk = Blk {
            t: self.t,
            n,
            playing: self.playing,
            jump: std::mem::take(&mut self.jump_next),
            stop_notes: std::mem::take(&mut self.stop_next),
            xf: self.xf,
            old: self.retiring.as_ref().map(|b| &**b as *const Graph).unwrap_or(std::ptr::null()),
            tempo: &g.tempo,
            loop_range: self.loop_range,
            dropped: &self.shared.events_dropped,
        };
        for &(s, e) in &g.levels {
            if e - s >= 2 && self.pool.is_some() {
                let ctx = JobCtx { g: gp, base: s, blk: &blk };
                unsafe { self.pool.as_mut().unwrap().run(e - s, node_job, &ctx as *const JobCtx as *const ()) };
            } else {
                for i in s..e {
                    unsafe { process_node(&*gp, i, &blk) };
                }
            }
        }
        // master stage
        let m = g.node(g.master);
        // the limiter is only touched here, on this thread, while no worker runs
        let lim = unsafe { &mut (*gp).limiter };
        let gliding = self.master_gain.active();
        let at_rest = db2a(self.master_gain.cur);
        for i in 0..n {
            let a = if gliding { db2a(self.master_gain.next()) } else { at_rest };
            let (l, r) = (m.post[0][i] * a, m.post[1][i] * a);
            let (l, r) = match lim {
                Some(x) => x.process(l, r),
                None => (l, r),
            };
            out_l[i] = l;
            out_r[i] = r;
        }
        if let Some(p) = self.prefade.as_mut() {
            // the fade before a play from stopped: down to 0, then silence until the play starts
            for i in 0..n {
                let g = 1.0 - ((p.done as f32 + i as f32 + 1.0) / p.len as f32).min(1.0);
                out_l[i] *= g;
                out_r[i] *= g;
            }
            p.done = p.done.saturating_add(n as u32);
        }
        let mut pk = 0f32;
        for i in 0..n {
            pk = pk.max(out_l[i].abs()).max(out_r[i].abs());
        }
        self.last_peak = pk;
        self.clock += n as u64;
        if self.metro.on && self.playing {
            let a = self.t - g.latency as i64;
            self.metro.run(&g.tempo, a, out_l, out_r);
        }
        if let Some(mut x) = self.xf {
            x.done += n as u32;
            if x.done >= x.len + x.hold {
                self.end_xfade();
            } else {
                self.xf = Some(x);
            }
        }
    }

    /// A node's post-fader output of the last block (offline stems).
    pub fn node_post(&self, idx: usize) -> &Stereo {
        &self.graph.as_ref().unwrap().node(idx).post
    }
}

fn carry_ramp(new: &mut crate::graph::Ramp, old: &crate::graph::Ramp) {
    let target = new.target;
    new.cur = old.cur;
    new.target = old.cur;
    new.left = 0;
    new.set(target);
}

#[inline]
fn sort_events(ev: &mut [Event]) {
    // insertion sort, stable: by offset, then offs before ons
    for i in 1..ev.len() {
        let mut j = i;
        while j > 0 {
            let (a, b) = (&ev[j - 1], &ev[j]);
            if (a.offset(), a.rank()) > (b.offset(), b.rank()) {
                ev.swap(j - 1, j);
                j -= 1;
            } else {
                break;
            }
        }
    }
}

fn split<'a>(s: &'a mut Stereo, n: usize) -> [&'a mut [f32]; 2] {
    let [l, r] = s;
    [&mut l[..n], &mut r[..n]]
}

fn view(s: &Stereo, n: usize) -> [&[f32]; 2] {
    [&s[0][..n], &s[1][..n]]
}

/// Run one device slot: input -> output, with its fading predecessor mixed in during a switch.
/// `old`: the same node in the graph being switched from, during a switch's crossfade.
#[allow(clippy::too_many_arguments)]
unsafe fn run_slot(slot: &mut Slot, g: &Graph, b: &Blk, lanes_rt: &[crate::graph::LaneRt], input: [&[f32]; 2], output: [&mut [f32]; 2], xfb: &mut Stereo, ts: i64, notes_off_for_fading: bool, old: Option<&mut Node>) {
    let n = b.n;
    let Some(dev) = slot.dev.as_mut() else {
        // a kept device that was not there: pass the audio through
        let [ol, or] = output;
        ol.copy_from_slice(input[0]);
        or.copy_from_slice(input[1]);
        for e in slot.extra.iter_mut() {
            e[0][..n].fill(0.0);
            e[1][..n].fill(0.0);
        }
        return;
    };
    let mut lanes: [ParamLane; MAX_LANES_PER_DEVICE] = [ParamLane { id: 0, values: &[] }; MAX_LANES_PER_DEVICE];
    for (k, &(id, li)) in slot.lanes.iter().enumerate() {
        lanes[k] = ParamLane { id, values: &lanes_rt[li].buf[..n] };
    }
    let lanes = &lanes[..slot.lanes.len()];
    let sc: Option<[&[f32]; 2]> = match slot.sc.as_mut() {
        Some(sc) => {
            let src = g.node(sc.src);
            let tap = match sc.tap {
                Tap::PreFader => &src.pre,
                Tap::PostFader => &src.post,
            };
            let [bl, br] = &mut sc.buf;
            match (b.xf.filter(|x| x.kind == XKind::Swap), sc.fade_from, old) {
                (Some(x), Some(os), Some(on)) => {
                    // the line's delay changed: from the old line to this one
                    let late = sc.late;
                    bl[..n].fill(0.0);
                    br[..n].fill(0.0);
                    sc.delay.add_weighted(view(tap, n), [&mut bl[..n], &mut br[..n]], |k| x.w_from(k, late));
                    if let Some(osc) = on.slots[os].sc.as_mut() {
                        osc.delay.add_weighted(view(tap, n), [&mut bl[..n], &mut br[..n]], |k| 1.0 - x.w_from(k, late));
                    }
                }
                _ => sc.delay.copy(view(tap, n), [&mut bl[..n], &mut br[..n]]),
            }
            Some(view(&sc.buf, n))
        }
        None => None,
    };
    let mut tr = Transport::default();
    (*b.tempo).transport_at(ts - slot.pre_lat as i64, b.playing, &mut tr);
    tr.loop_range = b.loop_range;
    let [ol, or] = output;
    dev.process(ProcessCtx { frames: n, input, output: [&mut *ol, &mut *or], sidechain: sc, events: &slot.events, automation: lanes, transport: &tr });
    for (k, e) in slot.extra.iter_mut().enumerate() {
        let [l, r] = e;
        dev.extra_output(k, [&mut l[..n], &mut r[..n]]);
    }
    if let (Some(f), Some(x)) = (slot.fading.as_mut(), b.xf) {
        // the new device starts late by its latency: the old one fades out as it comes in
        let late = slot.xf_off;
        let off = [Event::AllNotesOff { offset: 0 }];
        let ev: &[Event] = if !slot.fading_started && notes_off_for_fading { &off } else { &[] };
        slot.fading_started = true;
        let [xl, xr] = xfb;
        f.process(ProcessCtx { frames: n, input, output: [&mut xl[..n], &mut xr[..n]], sidechain: sc, events: ev, automation: lanes, transport: &tr });
        for i in 0..n {
            let w = x.w_from(i, late);
            ol[i] = xl[i] + (ol[i] - xl[i]) * w;
            or[i] = xr[i] + (or[i] - xr[i]) * w;
        }
    }
}

/// Process node i for the block. Reads only nodes of earlier levels.
unsafe fn process_node(g: &Graph, i: usize, b: &Blk) {
    let node: &mut Node = g.node_mut(i);
    let n = b.n;
    if node.quiet {
        for s in [&mut node.pre, &mut node.post] {
            s[0][..n].fill(0.0);
            s[1][..n].fill(0.0);
        }
        for s in node.sends.iter_mut() {
            s.buf[0][..n].fill(0.0);
            s.buf[1][..n].fill(0.0);
        }
        return;
    }
    let Node { in_lat, clips, clips_changed, lat_moved, notes_from, has_instrument, slots, inputs, bus_in, sends, lanes, vol_lane, pan_lane, pol_lane, sep_lane, vol, pan_g, fader_xf, strip_xf, mute, pol, width, strip_stage, a, b: bb, pre, post, xf: xfb, zero, sounding, jump, ghost, id, meter, arp, .. } = node;
    let ts = b.t - *in_lat as i64;
    let xf = b.xf;
    // a switch to a new graph is crossfading, and this node was in the old one (the old graph is
    // not run any more: only this node touches its own old node, for the lines that fade out)
    let swap_x: Option<Xf> = xf.filter(|x| x.kind == XKind::Swap && !b.old.is_null());
    let mut old_mut: Option<&mut Node> = match swap_x {
        Some(_) => {
            let old = &*b.old;
            old.index_of(*id).map(|oi| old.node_mut(oi))
        }
        None => None,
    };
    // inputs
    a[0][..n].fill(0.0);
    a[1][..n].fill(0.0);
    for e in inputs.iter_mut() {
        let src = g.node(e.src);
        let sb = match e.from {
            From::Main => &src.post,
            From::Send(k) => &src.sends[k].buf,
        };
        match (swap_x, e.fade_from, old_mut.as_deref_mut()) {
            (Some(x), Some(j), Some(on)) => {
                // the edge's delay changed: from the old line to this one
                let late = e.late;
                e.delay.add_weighted(view(sb, n), split(a, n), |k| x.w_from(k, late));
                on.inputs[j].delay.add_weighted(view(sb, n), split(a, n), |k| 1.0 - x.w_from(k, late));
            }
            _ => e.delay.add(view(sb, n), split(a, n), 1.0),
        }
    }
    if let Some(bi) = bus_in.as_mut() {
        // the source is on an earlier level, and it filled this buffer in this block
        let sb = &g.node(bi.src).slots[bi.slot].extra[bi.bus];
        match (swap_x, bi.fade, old_mut.as_deref_mut().and_then(|on| on.bus_in.as_mut())) {
            (Some(x), true, Some(ob)) => {
                let late = bi.late;
                bi.delay.add_weighted(view(sb, n), split(a, n), |k| x.w_from(k, late));
                ob.delay.add_weighted(view(sb, n), split(a, n), |k| 1.0 - x.w_from(k, late));
            }
            _ => bi.delay.add(view(sb, n), split(a, n), 1.0),
        }
    }
    // automation
    for ln in lanes.iter_mut() {
        ln.curve.fill_slewed(ts - ln.lat as i64, &mut ln.buf[..n], ln.slew);
        if let (Some(j), Some(x), Some(on)) = (ln.from_old, swap_x, old_mut.as_deref()) {
            // an edited lane of a device parameter: from the old curve's values to the new one's
            let o = &on.lanes[j];
            let t0 = b.t - on.in_lat as i64 - o.lat as i64;
            for k in 0..n {
                let w = x.w_new(k);
                let ov = o.curve.value_at(t0 + k as i64);
                ln.buf[k] = ov + (ln.buf[k] - ov) * w;
            }
        }
    }
    let lanes: &[crate::graph::LaneRt] = lanes;
    // which buffer holds the signal: false = a, true = bb
    let mut in_b = false;
    let mut first_effect = 0;
    if *has_instrument {
        first_effect = 1;
        let slot = &mut slots[0];
        slot.events.clear();
        let dropped = &*b.dropped;
        {
            let ev = &mut slot.events;
            let mut push = |e: Event| {
                if ev.len() < ev.capacity() {
                    ev.push(e);
                } else {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
            };
            let jumped = b.jump || *jump;
            if b.stop_notes || jumped {
                push(Event::AllNotesOff { offset: 0 });
                sounding.clear();
            }
            // the timeline moved at a switch: notes go on from where they were sent up to
            let from = match notes_from.take() {
                Some(f) if b.playing && !jumped => f,
                _ => ts,
            };
            if b.playing {
                if jumped {
                    clips.chase(ts, sounding, &mut push);
                    clips.chase_controls(ts, &mut push);
                }
                if from >= ts + n as i64 {
                    // all of this block was sent before the switch: only the offs
                    clips.note_events_from(ts, n, ts + n as i64, sounding, &mut push);
                    *notes_from = Some(from);
                } else {
                    clips.note_events_from(ts, n, from, sounding, &mut push);
                }
            }
            match arp.as_mut() {
                Some(ap) => {
                    // live input goes through the arpeggiator; everything else passes
                    for e in slot.ui.drain(..) {
                        if !ap.input(&e) || matches!(e, Event::AllNotesOff { .. }) {
                            push(e);
                        }
                    }
                    ap.run(&*b.tempo, if b.playing && !jumped { Some(ts) } else { None }, n, &mut push);
                }
                None => {
                    for e in slot.ui.drain(..) {
                        push(e);
                    }
                }
            }
        }
        *jump = false;
        sort_events(&mut slot.events);
        let swap_notes = matches!(xf, Some(Xf { kind: XKind::Swap, .. }));
        run_slot(slot, g, b, lanes, [&zero[..n], &zero[..n]], split(bb, n), xfb, ts, swap_notes, old_mut.as_deref_mut());
        for ch in 0..2 {
            for (o, x) in bb[ch][..n].iter_mut().zip(&a[ch][..n]) {
                *o += *x;
            }
        }
        in_b = true;
    } else {
        *jump = false;
    }
    // audio clips
    {
        let cur = if in_b { &mut *bb } else { &mut *a };
        let [cl, cr] = cur;
        let (cl, cr) = (&mut cl[..n], &mut cr[..n]);
        let fade_new = match xf {
            // clips that changed, or a timeline that moved: from the old node's
            Some(Xf { kind: XKind::Swap, .. }) => *clips_changed || *lat_moved,
            Some(Xf { kind: XKind::Jump(_), .. }) => true,
            _ => false,
        };
        if b.playing {
            match xf {
                Some(x) if fade_new => clips.add_audio(ts, cl, cr, &|k| x.w_new(k)),
                // a play from stopped: the clips under way at the start frame fade in
                Some(x @ Xf { kind: XKind::Start(t0), .. }) => clips.add_audio_begun(ts, cl, cr, &|k| x.w_new(k), t0 - *in_lat as i64),
                _ => clips.add_audio(ts, cl, cr, &|_| 1.0),
            }
        }
        if let Some(x) = xf {
            match x.kind {
                // (stopped, no clip plays, the old ones neither)
                XKind::Swap if (*clips_changed || *lat_moved) && b.playing => {
                    if let Some(on) = old_mut.as_deref() {
                        on.clips.add_audio(b.t - on.in_lat as i64, cl, cr, &|k| 1.0 - x.w_new(k));
                    }
                }
                XKind::Jump(old_t) | XKind::Stop(old_t) => {
                    let ot = old_t + x.done as i64 - *in_lat as i64;
                    clips.add_audio(ot, cl, cr, &|k| 1.0 - x.w_new(k));
                }
                _ => {}
            }
        }
    }
    // inserts
    for slot in slots[first_effect..].iter_mut() {
        // the slot's sound comes in or goes out over a switch's crossfade
        let fade = if slot.xfade { swap_x } else { None };
        if slot.bypass && fade.is_none() {
            continue;
        }
        slot.events.clear();
        for e in slot.ui.drain(..) {
            slot.events.push(e);
        }
        let (src, dst) = if in_b { (&*bb, &mut *a) } else { (&*a, &mut *bb) };
        run_slot(slot, g, b, lanes, view(src, n), split(dst, n), xfb, ts, false, old_mut.as_deref_mut());
        if let Some(x) = fade {
            let to_dry = slot.bypass;
            // a device coming in starts late by its latency; the dry signal comes in at once
            let off = if to_dry { 0 } else { slot.xf_off };
            for ch in 0..2 {
                for k in 0..n {
                    // w: the weight of what the slot is from now on (dry when bypassed)
                    let w = x.w_from(k, off);
                    let (dry, wet) = (src[ch][k], dst[ch][k]);
                    dst[ch][k] = if to_dry { wet + (dry - wet) * w } else { dry + (wet - dry) * w };
                }
            }
        }
        in_b = !in_b;
    }
    let old_node: Option<&Node> = old_mut.as_deref();
    // pre-fader tap
    {
        let cur = if in_b { &*bb } else { &*a };
        pre[0][..n].copy_from_slice(&cur[0][..n]);
        pre[1][..n].copy_from_slice(&cur[1][..n]);
    }
    // polarity and stereo separation, before the tap the sends and keys read
    if *strip_stage {
        let [pl, pr] = pre;
        let from_old = if *strip_xf { swap_x.zip(old_node) } else { None };
        for k in 0..n {
            let mut g_pol = pol_lane.map(|l| 1.0 - 2.0 * lanes[l].buf[k]).unwrap_or_else(|| pol.next());
            let mut w = sep_lane.map(|l| 1.0 + lanes[l].buf[k] / 100.0).unwrap_or_else(|| width.next());
            if let Some((x, on)) = from_old {
                // a polarity or separation lane was added, edited or removed: from the old values
                let t = b.t + k as i64 - on.in_lat as i64;
                let og = on.pol_lane.map(|l| 1.0 - 2.0 * lane_at(on, l, t)).unwrap_or(on.pol.cur);
                let ow = on.sep_lane.map(|l| 1.0 + lane_at(on, l, t) / 100.0).unwrap_or(on.width.cur);
                let wn = x.w_new(k);
                g_pol = og + (g_pol - og) * wn;
                w = ow + (w - ow) * wn;
            }
            let m = 0.5 * (pl[k] + pr[k]);
            let s = 0.5 * (pl[k] - pr[k]) * w;
            pl[k] = (m + s) * g_pol;
            pr[k] = (m - s) * g_pol;
        }
    }
    // fader
    let ghost_fade = *ghost && xf.is_some();
    let ghost_w = |k: usize| if ghost_fade { 1.0 - xf.unwrap().w_new(k) } else { 1.0 };
    let fader_from_old = if *fader_xf { swap_x.zip(old_node) } else { None };
    if vol_lane.is_some() || pan_lane.is_some() || vol.active() || pan_g.active() || fader_from_old.is_some() {
        // the fader moves: a lane, a glide to a value just set, or the crossfade after an edit
        for k in 0..n {
            let v = vol_lane.map(|l| lanes[l].buf[k]).unwrap_or_else(|| vol.next());
            let p = pan_lane.map(|l| lanes[l].buf[k]).unwrap_or_else(|| pan_g.next());
            let (mut gl, mut gr) = fader_gains(v, p);
            if let Some((x, on)) = fader_from_old {
                // a volume or pan lane was added, edited or removed: from the old gains
                let t = b.t + k as i64 - on.in_lat as i64;
                let ov = on.vol_lane.map(|l| lane_at(on, l, t)).unwrap_or(on.vol.cur);
                let op = on.pan_lane.map(|l| lane_at(on, l, t)).unwrap_or(on.pan_g.cur);
                let (ol, or) = fader_gains(ov, op);
                let w = x.w_new(k);
                gl = ol + (gl - ol) * w;
                gr = or + (gr - or) * w;
            }
            let m = mute.next() * ghost_w(k);
            post[0][k] = pre[0][k] * gl * m;
            post[1][k] = pre[1][k] * gr * m;
        }
    } else {
        let (gl, gr) = fader_gains(vol.cur, pan_g.cur);
        for k in 0..n {
            let m = mute.next() * ghost_w(k);
            post[0][k] = pre[0][k] * gl * m;
            post[1][k] = pre[1][k] * gr * m;
        }
    }
    // meter: the post-fader peak (f32 bits of a value >= 0, so a max on the bits is a max on the floats)
    if let Some(m) = meter.as_ref() {
        let mut pk = 0f32;
        for k in 0..n {
            pk = pk.max(post[0][k].abs()).max(post[1][k].abs());
        }
        if pk > 0.0 {
            m.fetch_max(pk.to_bits(), Ordering::Relaxed);
        }
    }
    // sends
    for s in sends.iter_mut() {
        let src = if s.pre { &*pre } else { &*post };
        let [sl, sr] = &mut s.buf;
        let from_old = if s.xfade { swap_x.zip(old_node) } else { None };
        if s.lane.is_none() && !s.level.active() && from_old.is_none() {
            // at rest
            let level = db2a(s.level.cur);
            for k in 0..n {
                let gk = level * ghost_w(k);
                sl[k] = src[0][k] * gk;
                sr[k] = src[1][k] * gk;
            }
            continue;
        }
        for k in 0..n {
            let mut gk = match s.lane {
                Some(li) => db2a(lanes[li].buf[k]),
                None => db2a(s.level.next()),
            };
            if let Some((x, on)) = from_old {
                // the send's lane was added, edited or removed, or the send is new (from silence)
                let og = match s.old.and_then(|j| on.sends.get(j)) {
                    Some(o) => match o.lane {
                        Some(l) => db2a(lane_at(on, l, b.t + k as i64 - on.in_lat as i64)),
                        None => db2a(o.level.cur),
                    },
                    None => 0.0,
                };
                let w = x.w_new(k);
                gk = og + (gk - og) * w;
            }
            gk *= ghost_w(k);
            sl[k] = src[0][k] * gk;
            sr[k] = src[1][k] * gk;
        }
    }
}

/// The value of lane `l` of a node of the old graph at the node's frame `t` (during a switch's
/// crossfade; the old graph's buffers are not filled any more).
#[inline]
fn lane_at(on: &Node, l: usize, t: i64) -> f32 {
    let ln = &on.lanes[l];
    ln.curve.value_at(t - ln.lat as i64)
}
