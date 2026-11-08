//! `PluginDevice`: a hosted plugin as an engine `Device`. It owns the plugin's audio side and
//! lives in the graph; its `PluginHandle` (handle.rs) stays on the control side.
//!
//! Audio thread (`process`, `reset`, `param`): no allocation, no locks, no pipe calls. The plugin
//! sits in a cell with an atomic busy flag. The audio thread only tries the flag; if the control
//! side holds it (a restart in progress), the block is silent. Control calls that must not stop
//! the sound (state, parameters, editor) go through the host's pipe with a `Remote` instead.
//!
//! Per block, `process`:
//! - turns note events into plugin note events, and `AllNotesOff` into note-offs for the notes
//!   it knows are held (so an effect's tail is not cut);
//! - turns set values (`Event::Param`, plain) into normalized parameter events at their frame;
//! - turns automation lanes into thinned parameter events (thin.rs);
//! - runs the plugin with the block's deadline; a missed deadline or a dead host gives silence
//!   and is counted;
//! - reads the plugin's own edits (its editor) into the value cache and the edit queue;
//! - watches latency and tail, and sends a notice when the latency changes.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use engine::{Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};
use plughost::{Deadline, EventKind, NoteExpression, ParamChange, Plugin, PluginRef, ProcessSetup, Remote, Status};

use crate::convert::ParamMap;
use crate::handle::PluginHandle;
use crate::thin::{thin, LaneState, Thinning};

/// Most plugin channels a device feeds or reads (more are ignored).
pub const MAX_CHANNELS: usize = 16;
/// Events per block sent to the plugin (the host's shared-memory limit).
pub const MAX_EVENTS: usize = plughost::shm::MAX_EVENTS;
const NOTICE_QUEUE: usize = 256;
const EDIT_QUEUE: usize = 16384;

/// How a plugin device runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeviceOptions {
    /// Offline render: the plugin runs in its offline mode, and each block waits for the plugin
    /// (up to `Plugin::offline_limit`, 30 s), so no block is lost.
    pub offline: bool,
    /// Real time: how long a block may wait for the plugin. None: half the block's length.
    pub deadline: Option<Duration>,
    /// Activate the plugin's first aux input as the device's sidechain (if it has one).
    pub sidechain: bool,
    /// Activate the plugin's other output buses: each is an extra output of the device.
    pub multi_out: bool,
    pub thinning: Thinning,
    /// Missed blocks in a row before a `Notice::Stalled`. None: 250 ms worth.
    pub stall_after: Option<u32>,
}

impl Default for DeviceOptions {
    fn default() -> DeviceOptions {
        DeviceOptions { offline: false, deadline: None, sidechain: false, multi_out: false, thinning: Thinning::default(), stall_after: None }
    }
}

impl DeviceOptions {
    pub fn offline() -> DeviceOptions {
        DeviceOptions { offline: true, ..DeviceOptions::default() }
    }
}

/// Something the control side should know about. Read them with `PluginHandle::poll`.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// The host process is gone. The device plays silence; `PluginHandle::restart` brings it
    /// back.
    Crashed { exit_code: Option<u32> },
    /// The plugin missed this many deadlines in a row (it hangs, or the machine is overloaded).
    /// The device plays silence for those blocks. A plugin that hangs needs a restart.
    Stalled { missed: u32 },
    /// The plugin reports a new latency. Delay compensation needs a new graph: call
    /// `Engine::set_device_latency` and submit the spec again, keeping the device.
    LatencyChanged { latency: u32 },
    /// `prepare` failed; the device plays silence.
    PrepareFailed { error: String },
    /// The plugin changed its parameters (values, or the list when `list_changed`). The value
    /// cache is read again. A changed list needs a new device to be automated by id.
    ParamsChanged { list_changed: bool },
    /// The plugin asks to be reloaded (`PluginHandle::restart` with a saved state).
    RestartRequested,
    EditorResized { width: u32, height: u32 },
}

/// A change made in the plugin itself (its editor, or its own processing), for automation
/// recording and the song file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamEdit {
    pub id: u32,
    pub kind: EditKind,
    /// Timeline frame of the change at this device (delay compensation applied).
    pub frame: i64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditKind {
    /// The user grabbed the control.
    Begin,
    Value { plain: f64, normalized: f64 },
    /// The user let go.
    End,
}

/// Counts the device keeps (all relaxed atomics, read with `PluginHandle::stats`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeviceStats {
    /// Blocks the plugin processed.
    pub blocks: u64,
    /// Blocks that missed their deadline (silent).
    pub missed: u64,
    /// Blocks while the host was dead (silent).
    pub dead: u64,
    /// Blocks while the control side held the plugin, during a restart (silent).
    pub busy: u64,
    /// Blocks before a successful `prepare` (silent).
    pub not_prepared: u64,
    /// Events not sent because a block had more than `MAX_EVENTS`, or the host's buffer was full.
    pub dropped_events: u64,
    /// Edits and notices lost because the control side didn't read them in time.
    pub dropped_edits: u64,
    pub max_round_trip_ns: u64,
    pub last_plugin_ns: u64,
    pub restarts: u64,
}

#[derive(Default)]
pub(crate) struct AtomicStats {
    pub blocks: AtomicU64,
    pub missed: AtomicU64,
    pub dead: AtomicU64,
    pub busy: AtomicU64,
    pub not_prepared: AtomicU64,
    pub dropped_events: AtomicU64,
    pub dropped_edits: AtomicU64,
    pub max_round_trip_ns: AtomicU64,
    pub last_plugin_ns: AtomicU64,
}

/// The plugin, shared by the device and its handle, with an atomic busy flag.
pub(crate) struct PluginCell {
    busy: AtomicBool,
    plugin: UnsafeCell<Plugin>,
}

// The flag gives one thread at a time the plugin; `Plugin` is Send.
unsafe impl Sync for PluginCell {}

pub(crate) struct CellGuard<'a> {
    cell: &'a PluginCell,
}

impl std::ops::Deref for CellGuard<'_> {
    type Target = Plugin;
    fn deref(&self) -> &Plugin {
        unsafe { &*self.cell.plugin.get() }
    }
}

impl std::ops::DerefMut for CellGuard<'_> {
    fn deref_mut(&mut self) -> &mut Plugin {
        unsafe { &mut *self.cell.plugin.get() }
    }
}

impl Drop for CellGuard<'_> {
    fn drop(&mut self) {
        self.cell.busy.store(false, Ordering::Release);
    }
}

impl PluginCell {
    fn new(p: Plugin) -> PluginCell {
        PluginCell { busy: AtomicBool::new(false), plugin: UnsafeCell::new(p) }
    }
    /// Audio thread: the plugin, or None at once when the control side has it.
    #[inline]
    pub fn try_lock(&self) -> Option<CellGuard<'_>> {
        self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).ok().map(|_| CellGuard { cell: self })
    }
    /// Control side: waits while the audio thread runs a block (at most its deadline).
    pub fn lock(&self) -> CellGuard<'_> {
        let mut spins = 0u32;
        loop {
            if let Some(g) = self.try_lock() {
                return g;
            }
            spins += 1;
            if spins < 64 {
                std::hint::spin_loop();
            } else if spins < 256 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_micros(200));
            }
        }
    }
}

/// Control-side state (locked only off the audio thread).
pub(crate) struct Control {
    pub last_state: Option<Vec<u8>>,
    pub setup: Option<ProcessSetup>,
    pub last_error: Option<String>,
    /// The editor's parent window, to reopen it after a restart.
    pub editor_parent: Option<(u64, plughost::EditorFit)>,
}

/// What the device and its handle share.
pub(crate) struct Shared {
    pub map: ParamMap,
    /// Normalized value of each parameter, by list index (f64 bits).
    pub values: Box<[AtomicU64]>,
    pub cell: PluginCell,
    pub remote: Remote,
    pub plugin_ref: PluginRef,
    pub info: plughost::PluginInfo,
    pub stats: AtomicStats,
    /// Latency and tail the plugin last reported while processing.
    pub latency: AtomicU32,
    pub tail: AtomicU32,
    /// Set when the host is seen dead; cleared by a restart.
    pub crashed: AtomicBool,
    /// The crash notice went out (audio side or handle, whichever saw it first).
    pub crash_reported: AtomicBool,
    /// Bumped by each restart and state load: the device forgets what it sent.
    pub epoch: AtomicU64,
    pub restarts: AtomicU64,
    pub device_alive: AtomicBool,
    pub control: Mutex<Control>,
}

impl Shared {
    #[inline]
    pub fn value(&self, index: usize) -> f64 {
        f64::from_bits(self.values[index].load(Ordering::Relaxed))
    }
    #[inline]
    pub fn set_value(&self, index: usize, normalized: f64) {
        self.values[index].store(normalized.to_bits(), Ordering::Relaxed)
    }
    /// Read every value from the plugin (control side).
    pub fn refresh_values(&self) -> plughost::client::Result<bool> {
        let vals = self.remote.values()?;
        let same = vals.len() == self.map.len() && vals.iter().zip(&self.map.plugin).all(|(v, p)| v.0 == p.id);
        for (id, v) in vals {
            if let Some(i) = self.map.index(id) {
                self.set_value(i, v);
            }
        }
        Ok(same)
    }
    pub fn stats(&self) -> DeviceStats {
        let s = &self.stats;
        let l = |a: &AtomicU64| a.load(Ordering::Relaxed);
        DeviceStats {
            blocks: l(&s.blocks),
            missed: l(&s.missed),
            dead: l(&s.dead),
            busy: l(&s.busy),
            not_prepared: l(&s.not_prepared),
            dropped_events: l(&s.dropped_events),
            dropped_edits: l(&s.dropped_edits),
            max_round_trip_ns: l(&s.max_round_trip_ns),
            last_plugin_ns: l(&s.last_plugin_ns),
            restarts: l(&self.restarts),
        }
    }
}

/// Where the device's stereo input and the sidechain go among the plugin's flat channels.
#[derive(Clone, Copy, Debug, Default)]
struct Routing {
    main_in: usize,
    aux_in: usize,
    outs: usize,
}

/// A hosted VST3 or CLAP plugin in the engine graph.
pub struct PluginDevice {
    shared: Arc<Shared>,
    opts: DeviceOptions,
    kind: DeviceKind,
    takes_sidechain: bool,
    /// The flat output channels bus by bus: (channels, is the main bus).
    out_layout: Vec<(usize, bool)>,
    /// One stereo buffer per active output bus other than the main one.
    extra_bufs: Vec<[Vec<f32>; 2]>,
    deadline: Deadline,
    stall_after: u32,
    // audio-thread state, all sized before the device enters a graph
    keyed: Vec<(u64, plughost::Event)>,
    events: Vec<plughost::Event>,
    lanes: Vec<LaneState>,
    held: [u128; 16],
    /// Velocity and note id of each held note (channel * 128 + key), to start it again after a
    /// restart.
    held_info: Vec<(f32, i32)>,
    /// A restart happened and the plugin has not yet been given the held notes and the pedal.
    /// Cleared by the first block that reaches the plugin.
    replay: bool,
    /// Channels whose sustain pedal (CC 64) is down, as sent to the plugin.
    pedal: u16,
    routing: Routing,
    scratch: Vec<Vec<f32>>,
    zero: Vec<f32>,
    notices: rtrb::Producer<Notice>,
    edits: rtrb::Producer<ParamEdit>,
    missed_run: u32,
    seen_dead: bool,
    epoch: u64,
    last_latency: u32,
}

impl PluginDevice {
    /// Starts a host process for this plugin alone, loads it and wraps it.
    pub fn launch(host: plughost::HostOptions, plugin: PluginRef, opts: DeviceOptions) -> plughost::client::Result<(PluginDevice, PluginHandle)> {
        PluginDevice::new(Plugin::launch(host, plugin)?, opts)
    }

    /// Wraps a loaded plugin (prepared or not; the graph prepares it). Reads its parameters and
    /// their values.
    pub fn new(mut plugin: Plugin, opts: DeviceOptions) -> plughost::client::Result<(PluginDevice, PluginHandle)> {
        let params = plugin.params()?;
        let values = plugin.values()?;
        let map = ParamMap::new(params);
        let cache: Box<[AtomicU64]> = map.plugin.iter().map(|p| AtomicU64::new(p.default.to_bits())).collect();
        for (id, v) in values {
            if let Some(i) = map.index(id) {
                cache[i].store(v.to_bits(), Ordering::Relaxed);
            }
        }
        let info = plugin.info().clone();
        let kind = if info.kind == plughost::Kind::Instrument { DeviceKind::Instrument } else { DeviceKind::Effect };
        let has_aux = info.inputs.iter().any(|b| !b.main);
        let takes_sidechain = opts.sidechain && has_aux;
        let n = map.len();
        let remote = plugin.remote();
        let plugin_ref = plugin.plugin_ref().clone();
        let shared = Arc::new(Shared {
            map,
            values: cache,
            cell: PluginCell::new(plugin),
            remote,
            plugin_ref,
            info,
            stats: AtomicStats::default(),
            latency: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            crashed: AtomicBool::new(false),
            crash_reported: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            restarts: AtomicU64::new(0),
            device_alive: AtomicBool::new(true),
            control: Mutex::new(Control { last_state: None, setup: None, last_error: None, editor_parent: None }),
        });
        let (ntx, nrx) = rtrb::RingBuffer::new(NOTICE_QUEUE);
        let (etx, erx) = rtrb::RingBuffer::new(EDIT_QUEUE);
        let dev = PluginDevice {
            shared: shared.clone(),
            opts,
            kind,
            takes_sidechain,
            out_layout: vec![],
            extra_bufs: vec![],
            deadline: Deadline::Offline,
            stall_after: u32::MAX,
            keyed: Vec::with_capacity(MAX_EVENTS),
            events: Vec::with_capacity(MAX_EVENTS),
            lanes: vec![LaneState::NEW; n],
            held: [0; 16],
            held_info: vec![(0.0, -1); 16 * 128],
            replay: false,
            pedal: 0,
            routing: Routing::default(),
            scratch: vec![],
            zero: vec![],
            notices: ntx,
            edits: etx,
            missed_run: 0,
            seen_dead: false,
            epoch: 0,
            last_latency: 0,
        };
        Ok((dev, PluginHandle::new(shared, nrx, erx)))
    }

    pub fn options(&self) -> &DeviceOptions {
        &self.opts
    }

    fn notice(&mut self, n: Notice) {
        if self.notices.push(n).is_err() {
            self.shared.stats.dropped_edits.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[inline]
    fn push_event(keyed: &mut Vec<(u64, plughost::Event)>, dropped: &AtomicU64, offset: u32, rank: u64, e: plughost::Event) {
        if keyed.len() < keyed.capacity() {
            // sort key: frame, then `rank`, then arrival
            let key = ((offset as u64) << 35) | (rank << 32) | keyed.len() as u64;
            keyed.push((key, e));
        } else {
            dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// After a prepare: sends back any writable value the plugin changed while activating, so
    /// prepare never changes the plugin's settings. Control side.
    fn restore_values(&mut self, before: &[(u32, f64)]) {
        let sh = &*self.shared;
        let Ok(after) = sh.remote.values() else { return };
        let mut restored = 0;
        for (&(id, was), &(id2, now)) in before.iter().zip(&after) {
            let Some(i) = sh.map.index(id) else { continue };
            if id != id2 || !sh.map.writable(i) || (was - now).abs() < 1e-9 {
                continue;
            }
            if sh.remote.set_param(id, was).is_ok() {
                restored += 1;
            }
        }
        if restored > 0 {
            let _ = sh.refresh_values();
            for l in self.lanes.iter_mut() {
                *l = LaneState::NEW;
            }
        }
    }

    /// The block's events for the plugin, in order, into `self.events`.
    fn gather(&mut self, events: &[Event], automation: &[engine::ParamLane<'_>]) {
        let sh = &*self.shared;
        let dropped = &sh.stats.dropped_events;
        let keyed = &mut self.keyed;
        keyed.clear();
        // at one frame: note offs, parameters, channel controls (bend, CC, pressure), note ons,
        // then per-note values (they name a note that has started)
        // (before them all, at frame 0 of the first block after a restart: the pedal and the
        // notes still held, so a note off in this block still ends them)
        const REPLAY: u64 = 0;
        const OFF: u64 = 1;
        const PARAM: u64 = 2;
        const CHANNEL: u64 = 3;
        const ON: u64 = 4;
        const NOTE: u64 = 5;
        if self.replay {
            let mut p = self.pedal;
            while p != 0 {
                let ch = p.trailing_zeros() as u8;
                p &= p - 1;
                let k = EventKind::Cc { channel: ch, cc: engine::cc::SUSTAIN, value: 1.0 };
                Self::push_event(keyed, dropped, 0, REPLAY, plughost::Event { offset: 0, kind: k });
            }
            for (ch, bits) in self.held.iter().enumerate() {
                let mut b = *bits;
                while b != 0 {
                    let key = b.trailing_zeros() as u8;
                    b &= b - 1;
                    let (velocity, id) = self.held_info[ch * 128 + key as usize];
                    let k = EventKind::NoteOn { channel: ch as u8, key, velocity, note_id: id };
                    Self::push_event(keyed, dropped, 0, REPLAY, plughost::Event { offset: 0, kind: k });
                }
            }
        }
        for e in events {
            match *e {
                Event::NoteOn { offset, key, velocity, channel, id } => {
                    if key < 128 {
                        self.held[channel as usize & 15] |= 1u128 << key;
                        self.held_info[(channel as usize & 15) * 128 + key as usize] = (velocity, id as i32);
                    }
                    let k = EventKind::NoteOn { channel, key, velocity, note_id: id as i32 };
                    Self::push_event(keyed, dropped, offset, ON, plughost::Event { offset, kind: k });
                }
                Event::NoteOff { offset, key, channel, id, velocity } => {
                    if key < 128 {
                        self.held[channel as usize & 15] &= !(1u128 << key);
                    }
                    let k = EventKind::NoteOff { channel, key, velocity, note_id: id as i32 };
                    Self::push_event(keyed, dropped, offset, OFF, plughost::Event { offset, kind: k });
                }
                Event::AllNotesOff { offset } => {
                    for (ch, bits) in self.held.iter_mut().enumerate() {
                        let mut b = *bits;
                        while b != 0 {
                            let key = b.trailing_zeros() as u8;
                            b &= b - 1;
                            let k = EventKind::NoteOff { channel: ch as u8, key, velocity: 0.0, note_id: -1 };
                            Self::push_event(keyed, dropped, offset, OFF, plughost::Event { offset, kind: k });
                        }
                        *bits = 0;
                    }
                    // a held pedal would keep the released notes sounding
                    let mut p = self.pedal;
                    while p != 0 {
                        let ch = p.trailing_zeros() as u8;
                        p &= p - 1;
                        let k = EventKind::Cc { channel: ch, cc: engine::cc::SUSTAIN, value: 0.0 };
                        Self::push_event(keyed, dropped, offset, OFF, plughost::Event { offset, kind: k });
                    }
                    self.pedal = 0;
                }
                Event::PitchBend { offset, channel, value } => {
                    let k = EventKind::PitchBend { channel, value };
                    Self::push_event(keyed, dropped, offset, CHANNEL, plughost::Event { offset, kind: k });
                }
                // the built-in instruments' bend in semitones; a plugin gets the clip's bend as PitchBend
                Event::ClipBend { .. } => {}
                Event::Cc { offset, channel, cc, value } => {
                    if cc == engine::cc::SUSTAIN {
                        let bit = 1u16 << (channel & 15);
                        if value >= 0.5 {
                            self.pedal |= bit;
                        } else {
                            self.pedal &= !bit;
                        }
                    }
                    let k = EventKind::Cc { channel, cc, value };
                    Self::push_event(keyed, dropped, offset, CHANNEL, plughost::Event { offset, kind: k });
                }
                Event::ChannelPressure { offset, channel, value } => {
                    let k = EventKind::ChannelPressure { channel, value };
                    Self::push_event(keyed, dropped, offset, CHANNEL, plughost::Event { offset, kind: k });
                }
                Event::PolyPressure { offset, key, channel, id, value } => {
                    let k = EventKind::PolyPressure { channel, key, note_id: id as i32, value };
                    Self::push_event(keyed, dropped, offset, NOTE, plughost::Event { offset, kind: k });
                }
                Event::NoteExpression { offset, key, channel, id, kind, value } => {
                    let kind = match kind {
                        engine::Expression::Tuning => NoteExpression::Tuning,
                        engine::Expression::Volume => NoteExpression::Volume,
                        engine::Expression::Pan => NoteExpression::Pan,
                        engine::Expression::Brightness => NoteExpression::Brightness,
                        engine::Expression::Vibrato => NoteExpression::Vibrato,
                        engine::Expression::Expression => NoteExpression::Expression,
                    };
                    let k = EventKind::NoteExpression { channel, key, note_id: id as i32, kind, value };
                    Self::push_event(keyed, dropped, offset, NOTE, plughost::Event { offset, kind: k });
                }
                Event::Param { offset, id, value } => {
                    let Some(i) = sh.map.index(id) else { continue };
                    if !sh.map.writable(i) || automation.iter().any(|l| l.id == id) {
                        continue;
                    }
                    let v = sh.map.range(i).to_normalized(value);
                    sh.set_value(i, v);
                    self.lanes[i].sent_elsewhere(v);
                    Self::push_event(keyed, dropped, offset, PARAM, plughost::Event::param(offset, id, v));
                }
            }
        }
        let cfg = self.opts.thinning;
        for lane in automation {
            let Some(i) = sh.map.index(lane.id) else { continue };
            if !sh.map.writable(i) {
                continue;
            }
            let r = sh.map.range(i);
            let id = lane.id;
            let mut last = f64::NAN;
            thin(lane.values.iter().map(|&v| r.to_normalized(v as f64)), &mut self.lanes[i], r.stepped(), &cfg, |offset, v| {
                last = v;
                Self::push_event(keyed, dropped, offset, PARAM, plughost::Event::param(offset, id, v));
            });
            if !last.is_nan() {
                sh.set_value(i, last);
            }
        }
        // sort_unstable doesn't allocate; the keys are unique, so the order is stable
        keyed.sort_unstable_by_key(|x| x.0);
        self.events.clear();
        self.events.extend(keyed.iter().map(|x| x.1));
    }
}

#[inline]
fn silence(out: &mut [&mut [f32]; 2]) {
    out[0].fill(0.0);
    out[1].fill(0.0);
}

impl Device for PluginDevice {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: self.shared.info.name.clone(), kind: self.kind, sidechain: self.takes_sidechain }
    }

    fn params(&self) -> Vec<ParamInfo> {
        self.shared.map.engine.clone()
    }

    fn prepare(&mut self, sample_rate: f64, max_block: usize) {
        let setup = ProcessSetup { sample_rate, max_block: max_block as u32, offline: self.opts.offline, sidechain: self.takes_sidechain, multi_out: self.opts.multi_out };
        let block_time = Duration::from_secs_f64(max_block as f64 / sample_rate);
        self.deadline = if self.opts.offline { Deadline::Offline } else { Deadline::Within(self.opts.deadline.unwrap_or(block_time / 2)) };
        self.stall_after = self.opts.stall_after.unwrap_or(((0.25 * sample_rate / max_block as f64).ceil() as u32).max(1));
        // some plugins (Surge XT Effects) drop values set before their first activation
        let before = self.shared.remote.values().ok();
        let result = {
            let mut p = self.shared.cell.lock();
            p.prepare(setup).map(|_| (p.latency(), p.tail()))
        };
        if let (Ok(_), Some(before)) = (&result, before) {
            self.restore_values(&before);
        }
        self.zero = vec![0.0; max_block];
        let ac = |buses: &[plughost::BusInfo], main: bool| buses.iter().find(|b| b.main == main).map(|b| b.channels as usize).unwrap_or(0);
        let info = &self.shared.info;
        let main_in = ac(&info.inputs, true);
        let aux_in = if self.takes_sidechain {
            if main_in == 0 {
                // an instrument whose only input is the aux bus: ActiveBuses takes that one
                info.inputs.iter().find(|b| !b.main).map(|b| b.channels as usize).unwrap_or(0)
            } else {
                ac(&info.inputs, false)
            }
        } else {
            0
        };
        let main_out = info.outputs.iter().position(|b| b.main).or(if info.outputs.is_empty() { None } else { Some(0) });
        let outs = main_out.map(|m| info.outputs[m].channels as usize).unwrap_or(0);
        self.routing = Routing { main_in, aux_in, outs };
        // the flat output channels bus by bus: (channels, is the main bus)
        let active = plughost::protocol::ActiveBuses::new(info, self.takes_sidechain, self.opts.multi_out);
        self.out_layout = active.outputs.iter().map(|b| (b.1 as usize, Some(b.0) == main_out)).collect();
        self.extra_bufs = active.outputs.iter().filter(|b| Some(b.0) != main_out).map(|_| [vec![0.0; max_block], vec![0.0; max_block]]).collect();
        // scratch: two for mono mixes of the input and sidechain, the rest for channels past the first two of a bus
        let flat = (active.out_channels() as usize).min(MAX_CHANNELS);
        self.scratch = (0..2 + flat).map(|_| vec![0.0; max_block]).collect();
        self.missed_run = 0;
        let mut c = self.shared.control.lock().unwrap();
        c.setup = Some(setup);
        match result {
            Ok((lat, tail)) => {
                c.last_error = None;
                drop(c);
                self.shared.latency.store(lat, Ordering::Relaxed);
                self.shared.tail.store(tail, Ordering::Relaxed);
                self.last_latency = lat;
            }
            Err(e) => {
                let msg = format!("{}: prepare failed: {e}", self.shared.info.name);
                c.last_error = Some(msg.clone());
                drop(c);
                self.notice(Notice::PrepareFailed { error: msg });
            }
        }
    }

    fn latency(&self) -> u32 {
        self.shared.latency.load(Ordering::Relaxed)
    }

    fn tail(&self) -> Tail {
        match self.shared.tail.load(Ordering::Relaxed) {
            0 => Tail::None,
            u32::MAX => Tail::Infinite,
            n => Tail::Frames(n as u64),
        }
    }

    fn process(&mut self, ctx: ProcessCtx<'_>) {
        let ProcessCtx { frames: n, input, mut output, sidechain, events, automation, transport } = ctx;
        for b in self.extra_bufs.iter_mut() {
            b[0][..n].fill(0.0);
            b[1][..n].fill(0.0);
        }
        let shared = self.shared.clone();
        let sh = &*shared;
        let epoch = sh.epoch.load(Ordering::Acquire);
        if epoch != self.epoch {
            self.epoch = epoch;
            for l in self.lanes.iter_mut() {
                *l = LaneState::NEW;
            }
            // the restarted plugin has no notes: it gets the held ones again with the first block
            // that reaches it (a note off in between has already left `held`)
            self.replay = true;
            self.seen_dead = false;
            self.missed_run = 0;
        }
        self.gather(events, automation);
        let Some(mut p) = sh.cell.try_lock() else {
            sh.stats.busy.fetch_add(1, Ordering::Relaxed);
            silence(&mut output);
            return;
        };
        self.replay = false;
        let tr = plughost::Transport {
            playing: transport.playing as u32,
            ts_num: transport.sig_num,
            ts_den: transport.sig_den,
            _pad: 0,
            tempo: transport.bpm,
            sample_pos: transport.frame,
            beat_pos: transport.beat,
            bar_start: transport.bar_start_beat,
        };
        // inputs: the main bus takes the device input (an instrument's is silent), the aux bus
        // the sidechain; a mono bus gets the average of left and right
        let Routing { main_in, aux_in, outs } = self.routing;
        let main_src = if self.kind == DeviceKind::Instrument { None } else { Some(input) };
        let (mono_in, rest) = self.scratch.split_at_mut(1);
        let (mono_sc, extra) = rest.split_at_mut(1);
        let mono_in = &mut mono_in[0][..n];
        let mono_sc = &mut mono_sc[0][..n];
        for (mono, chans, src) in [(&mut *mono_in, main_in, main_src), (&mut *mono_sc, aux_in, sidechain)] {
            if chans == 1 {
                match src {
                    Some([l, r]) => {
                        for ((m, a), b) in mono.iter_mut().zip(l).zip(r) {
                            *m = 0.5 * (a + b);
                        }
                    }
                    None => mono.fill(0.0),
                }
            }
        }
        let (mono_in, mono_sc): (&[f32], &[f32]) = (mono_in, mono_sc);
        let zero = &self.zero[..n];
        let mut ins: [&[f32]; MAX_CHANNELS] = [&[]; MAX_CHANNELS];
        let mut ic = 0;
        for (chans, src, mono) in [(main_in, main_src, mono_in), (aux_in, sidechain, mono_sc)] {
            for k in 0..chans {
                if ic == MAX_CHANNELS {
                    break;
                }
                ins[ic] = match src {
                    Some(_) if chans == 1 => mono,
                    Some(s) if k < 2 => s[k],
                    _ => zero,
                };
                ic += 1;
            }
        }
        // outputs: the first two plugin channels write straight into the device output, more
        // go to scratch buffers and are dropped
        let oc = outs.min(MAX_CHANNELS);
        let [ol, or] = &mut output;
        let status = {
            let mut outv: [&mut [f32]; MAX_CHANNELS] = Default::default();
            let mut extra_it = extra.iter_mut();
            let mut k = 0;
            let (mut left, mut right) = (Some(&mut ol[..]), Some(&mut or[..]));
            let mut buses = self.extra_bufs.iter_mut();
            for &(channels, is_main) in self.out_layout.iter() {
                let (mut a, mut b): (Option<&mut [f32]>, Option<&mut [f32]>) = if is_main {
                    (left.take(), right.take())
                } else {
                    match buses.next() {
                        Some([x, y]) => (Some(&mut x[..n]), Some(&mut y[..n])),
                        None => (None, None),
                    }
                };
                for c in 0..channels {
                    if k == MAX_CHANNELS {
                        break;
                    }
                    let dst = match c {
                        0 => a.take(),
                        1 => b.take(),
                        _ => extra_it.next().map(|s| &mut s[..n]),
                    };
                    match dst {
                        Some(d) => outv[k] = d,
                        None => break,
                    }
                    k += 1;
                }
            }
            p.process(&ins[..ic], &mut outv[..k], &self.events, &tr, self.deadline)
        };
        match oc {
            0 => {
                ol.fill(0.0);
                or.fill(0.0);
            }
            1 => or.copy_from_slice(ol),
            _ => {}
        }
        // a mono extra bus plays on both sides
        let mut bus = 0;
        for &(channels, is_main) in self.out_layout.iter().filter(|x| !x.1) {
            let _ = is_main;
            if channels == 1 {
                let [x, y] = &mut self.extra_bufs[bus];
                y[..n].copy_from_slice(&x[..n]);
            }
            bus += 1;
        }
        match status {
            Status::Ok => {
                self.missed_run = 0;
            }
            Status::Missed => {
                self.missed_run = self.missed_run.saturating_add(1);
                if self.missed_run == self.stall_after {
                    let m = self.missed_run;
                    self.notice(Notice::Stalled { missed: m });
                }
            }
            Status::Dead => {
                if !self.seen_dead {
                    self.seen_dead = true;
                    sh.crashed.store(true, Ordering::Release);
                    if !sh.crash_reported.swap(true, Ordering::AcqRel) {
                        let code = p.exit_code();
                        self.notice(Notice::Crashed { exit_code: code });
                    }
                }
            }
            Status::NotPrepared => {
                sh.stats.not_prepared.fetch_add(1, Ordering::Relaxed);
            }
        }
        // the plugin's own edits: into the cache, and on to the control side
        let edits = &mut self.edits;
        let lanes = &mut self.lanes;
        let map = &sh.map;
        let dropped = &sh.stats.dropped_edits;
        p.param_changes(|c| {
            let e = match c {
                ParamChange::Begin { id } => ParamEdit { id, kind: EditKind::Begin, frame: transport.frame },
                ParamChange::End { id } => ParamEdit { id, kind: EditKind::End, frame: transport.frame },
                ParamChange::Value { id, value, offset } => {
                    let plain = match map.index(id) {
                        Some(i) => {
                            sh.set_value(i, value);
                            lanes[i].sent_elsewhere(value);
                            map.range(i).to_plain(value)
                        }
                        None => value,
                    };
                    ParamEdit { id, kind: EditKind::Value { plain, normalized: value }, frame: transport.frame + offset as i64 }
                }
            };
            if edits.push(e).is_err() {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
        });
        let st = p.stats();
        let lat = p.latency();
        let tail = p.tail();
        drop(p);
        let s = &sh.stats;
        s.blocks.store(st.blocks, Ordering::Relaxed);
        s.missed.store(st.missed, Ordering::Relaxed);
        s.dead.store(st.dead, Ordering::Relaxed);
        s.dropped_events.store(st.dropped_events, Ordering::Relaxed);
        s.max_round_trip_ns.store(st.max_round_trip_ns, Ordering::Relaxed);
        s.last_plugin_ns.store(st.last_plugin_ns, Ordering::Relaxed);
        sh.tail.store(tail, Ordering::Relaxed);
        if lat != self.last_latency {
            self.last_latency = lat;
            sh.latency.store(lat, Ordering::Relaxed);
            self.notice(Notice::LatencyChanged { latency: lat });
        }
    }

    fn extra_outputs(&self) -> usize {
        self.extra_bufs.len()
    }

    fn extra_output(&mut self, bus: usize, out: [&mut [f32]; 2]) {
        let [l, r] = out;
        match self.extra_bufs.get(bus) {
            Some([x, y]) => {
                let n = l.len();
                l.copy_from_slice(&x[..n]);
                r.copy_from_slice(&y[..n]);
            }
            None => {
                l.fill(0.0);
                r.fill(0.0);
            }
        }
    }

    fn reset(&mut self) {
        self.held = [0; 16];
        self.pedal = 0;
        if let Some(mut p) = self.shared.cell.try_lock() {
            p.reset();
        }
    }

    fn param(&self, id: u32) -> f64 {
        match self.shared.map.index(id) {
            Some(i) => self.shared.map.range(i).to_plain(self.shared.value(i)),
            None => 0.0,
        }
    }

    fn set_param(&mut self, id: u32, value: f64) {
        let Some(i) = self.shared.map.index(id) else { return };
        if !self.shared.map.writable(i) {
            return;
        }
        let v = self.shared.map.range(i).to_normalized(value);
        self.shared.set_value(i, v);
        self.lanes[i].sent_elsewhere(v);
        if let Err(e) = self.shared.remote.set_param(id, v) {
            self.shared.control.lock().unwrap().last_error = Some(format!("set parameter {id}: {e}"));
        }
    }

    fn save_state(&self) -> Vec<u8> {
        match self.shared.remote.save_state() {
            Ok(s) => {
                self.shared.control.lock().unwrap().last_state = Some(s.clone());
                s
            }
            Err(e) => {
                let mut c = self.shared.control.lock().unwrap();
                c.last_error = Some(format!("save state: {e}"));
                c.last_state.clone().unwrap_or_default()
            }
        }
    }

    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        self.shared.remote.load_state(data).map_err(|e| format!("{}: load state: {e}", self.shared.info.name))?;
        self.shared.control.lock().unwrap().last_state = Some(data.to_vec());
        let _ = self.shared.refresh_values();
        for l in self.lanes.iter_mut() {
            *l = LaneState::NEW;
        }
        Ok(())
    }
}

impl Drop for PluginDevice {
    fn drop(&mut self) {
        self.shared.device_alive.store(false, Ordering::Release);
    }
}
