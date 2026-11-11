//! The real-time engine: `Engine` lives on the control thread (UI, agent), `AudioSide` in the
//! sound device's callback. They talk through two lock-free queues: messages in, garbage out.
//!
//! `Engine::submit` builds a graph from a spec right here, off the audio thread, and sends it.
//! The audio side switches to it at the next bar line (at once while stopped). One graph is in
//! flight at a time; a newer spec submitted meanwhile waits, and an even newer one replaces it
//! (its new devices move over, so nothing a later spec keeps is lost).
//!
//! The audio side renders in fixed blocks of `block` frames and hands them out through a small
//! FIFO, so the device's callback size doesn't change the sound: playback gives the same numbers
//! as an offline render of the same graph.

use crate::clip::ClipSet;
use crate::graph::{build, BuildCtx, DeviceId, DeviceSlot, DeviceSource, Graph, GraphError, GraphSpec, NodeId, NodeSpec, Output, Registry};
use crate::process::{Bin, Garbage, Processor, Shared};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

pub(crate) enum Msg {
    Graph(Box<Graph>),
    Play,
    Stop,
    Seek(i64),
    Loop(Option<(i64, i64)>),
    Param { device: DeviceId, param: u32, value: f64 },
    Event { device: DeviceId, event: crate::device::Event },
    Fader { node: NodeId, volume_db: f32, pan: f32, mute: bool },
    Send { node: NodeId, index: usize, level_db: f32 },
    Metronome { on: bool, db: f32 },
    MasterGain(f32),
}

#[derive(Clone, Copy, Debug)]
pub struct EngineConfig {
    pub sample_rate: f64,
    /// Frames per internal block (also the devices' largest block).
    pub block: usize,
    /// Worker threads besides the audio thread (0: all on the audio thread).
    pub threads: usize,
}

impl Default for EngineConfig {
    fn default() -> EngineConfig {
        EngineConfig { sample_rate: 48000.0, block: 256, threads: 0 }
    }
}

/// The control side.
pub struct Engine {
    cfg: EngineConfig,
    tx: rtrb::Producer<Msg>,
    garbage: rtrb::Consumer<Garbage>,
    pub shared: Arc<Shared>,
    /// Devices of the last graph sent (live or about to be).
    sent_devices: Registry,
    /// Skeletons of the last sent graph's nodes, for removed-node fades.
    sent_nodes: Vec<NodeSpec>,
    sent_clips: HashMap<NodeId, Arc<ClipSet>>,
    sent_generation: u64,
    /// A built graph waiting for the one in flight to switch in, with its registry, skeletons
    /// and clips.
    queued: Option<(Box<Graph>, Registry, Vec<NodeSpec>, HashMap<NodeId, Arc<ClipSet>>)>,
    generation: u64,
    /// Last values set from the UI, per device parameter.
    params: HashMap<(DeviceId, u32), f64>,
    /// Post-fader peak of every node of the last spec (f32 bits), shared with the graphs.
    meters: HashMap<NodeId, Arc<AtomicU32>>,
}

/// The audio side, owned by the device callback (or a test).
pub struct AudioSide {
    rx: rtrb::Consumer<Msg>,
    proc: Processor,
    fifo: [Vec<f32>; 2],
    fifo_pos: usize,
    block: usize,
}

impl Engine {
    pub fn new(cfg: EngineConfig) -> (Engine, AudioSide) {
        let (tx, rx) = rtrb::RingBuffer::new(4096);
        let (gtx, grx) = rtrb::RingBuffer::new(1024);
        let proc = Processor::new(Bin::Queue(gtx), cfg.threads, true);
        let shared = proc.shared.clone();
        let b = cfg.block;
        (
            Engine {
                cfg,
                tx,
                garbage: grx,
                shared,
                sent_devices: Registry::new(),
                sent_nodes: vec![],
                sent_clips: HashMap::new(),
                sent_generation: 0,
                queued: None,
                generation: 0,
                params: HashMap::new(),
                meters: HashMap::new(),
            },
            AudioSide { rx, proc, fifo: [vec![0.0; b], vec![0.0; b]], fifo_pos: b, block: b },
        )
    }

    pub fn config(&self) -> EngineConfig {
        self.cfg
    }

    /// Whether a device id can be kept by the next spec.
    pub fn has_device(&self, id: DeviceId) -> bool {
        match &self.queued {
            Some((_, reg, _, _)) => reg.contains_key(&id),
            None => self.sent_devices.contains_key(&id),
        }
    }

    /// A playing device reported a new latency (a plugin can change it while it runs). The
    /// engine reads a device's latency only when it builds a graph, so record it here, then
    /// submit the spec again (keeping the device) to redo delay compensation. False when the id
    /// is not in the playing or waiting graph.
    pub fn set_device_latency(&mut self, id: DeviceId, latency: u32) -> bool {
        let mut found = false;
        if let Some(m) = self.sent_devices.get_mut(&id) {
            m.latency = latency;
            found = true;
        }
        if let Some((_, reg, _, _)) = self.queued.as_mut() {
            if let Some(m) = reg.get_mut(&id) {
                m.latency = latency;
                found = true;
            }
        }
        found
    }

    /// Latency of a device as the next build will use it (None: not in the graph).
    pub fn device_latency(&self, id: DeviceId) -> Option<u32> {
        match &self.queued {
            Some((_, reg, _, _)) => reg.get(&id).map(|m| m.latency),
            None => self.sent_devices.get(&id).map(|m| m.latency),
        }
    }

    /// Build `spec` and send it to play from the next bar line. Errors leave the playing graph
    /// unchanged.
    pub fn submit(&mut self, mut spec: GraphSpec) -> Result<(), GraphError> {
        self.poll();
        if spec.sample_rate != self.cfg.sample_rate || spec.max_block != self.cfg.block {
            return Err(GraphError(format!("the spec is for {} Hz / {} frames; the engine runs {} Hz / {}", spec.sample_rate, spec.max_block, self.cfg.sample_rate, self.cfg.block)));
        }
        // A graph still waiting is replaced: its new devices go to this spec's kept slots.
        let mut spare: HashMap<DeviceId, Box<dyn crate::device::Device>> = HashMap::new();
        let mut spare_meta = Registry::new();
        if let Some((g, reg, _, _)) = self.queued.take() {
            let g = *g;
            for i in 0..g.nodes.len() {
                let n = unsafe { g.node_mut(i) };
                for s in n.slots.iter_mut() {
                    if let Some(d) = s.dev.take() {
                        spare.insert(s.id, d);
                        if let Some(m) = reg.get(&s.id) {
                            spare_meta.insert(s.id, m.clone());
                        }
                    }
                }
            }
        }
        // removed nodes fade out: add them back as ghosts that keep their devices
        let ids: HashSet<NodeId> = spec.nodes.iter().map(|n| n.id).collect();
        // every node meters its post-fader peak; a node keeps its meter from graph to graph
        self.meters.retain(|id, _| ids.contains(id));
        for n in spec.nodes.iter_mut() {
            n.meter = Some(self.meters.entry(n.id).or_insert_with(|| Arc::new(AtomicU32::new(0))).clone());
        }
        let mut used: HashSet<DeviceId> = spec.nodes.iter().flat_map(|n| n.slots().map(|s| s.id).collect::<Vec<_>>()).collect();
        for old in &self.sent_nodes {
            if ids.contains(&old.id) || old.id == NodeId::MASTER {
                continue;
            }
            let mut gh = old.skeleton();
            gh.ghost = true;
            gh.automation.clear();
            gh.sends.retain(|s| ids.contains(&s.to));
            if let Output::Node(to) = gh.output {
                if !ids.contains(&to) {
                    gh.output = Output::Master;
                }
            }
            let keep = |s: &DeviceSlot, used: &mut HashSet<DeviceId>| used.insert(s.id);
            let inst_ok = gh.instrument.as_ref().map(|s| keep(s, &mut used)).unwrap_or(true);
            if !inst_ok {
                gh.instrument = None;
                gh.clips = Arc::new(ClipSet { audio: gh.clips.audio.clone(), notes: vec![] });
            }
            let mut ins = vec![];
            for s in gh.inserts.drain(..) {
                if keep(&s, &mut used) {
                    ins.push(s);
                }
            }
            gh.inserts = ins;
            for s in gh.slots_mut() {
                if let Some(sc) = s.sidechain {
                    if !ids.contains(&sc.from) {
                        s.sidechain = None;
                    }
                }
            }
            spec.nodes.push(gh);
        }
        // removed inserts fade out: an insert the playing graph has on a node and this spec has
        // nowhere goes back in at its old place, kept and bypassed, marked as leaving. The audio
        // side fades it to the dry signal over the switch crossfade, then lets it go.
        for n in spec.nodes.iter_mut().filter(|n| !n.ghost) {
            let Some(old) = self.sent_nodes.iter().find(|o| o.id == n.id) else { continue };
            let mut at = 0;
            for os in &old.inserts {
                if let Some(p) = n.inserts.iter().position(|s| s.id == os.id) {
                    at = p + 1;
                    continue;
                }
                if os.bypass || used.contains(&os.id) || !self.sent_devices.contains_key(&os.id) {
                    continue;
                }
                used.insert(os.id);
                n.inserts.insert(at, DeviceSlot { id: os.id, device: DeviceSource::Keep, sidechain: None, bypass: true });
                n.leaving.push(os.id);
                at += 1;
            }
        }
        // kept slots whose device is in the replaced graph become new slots with that device
        let mut reg = self.sent_devices.clone();
        for n in spec.nodes.iter_mut() {
            for s in n.slots_mut() {
                if matches!(s.device, DeviceSource::Keep) {
                    if let Some(d) = spare.remove(&s.id) {
                        s.device = DeviceSource::New(d);
                    }
                }
            }
        }
        reg.extend(spare_meta);
        self.generation += 1;
        let built = build(spec, &BuildCtx { registry: &reg, prev_clips: &self.sent_clips, generation: self.generation })?;
        let skel: Vec<NodeSpec> = Vec::new();
        let g = Box::new(built.graph);
        let nodes = skeletons_of(&g, &built.clips, skel);
        if self.in_flight() {
            self.queued = Some((g, built.devices, nodes, built.clips));
        } else {
            self.send_graph(g, built.devices, nodes, built.clips);
        }
        Ok(())
    }

    fn in_flight(&self) -> bool {
        self.sent_generation != 0 && self.shared.live_generation.load(Ordering::Relaxed) != self.sent_generation
    }

    fn send_graph(&mut self, g: Box<Graph>, reg: Registry, nodes: Vec<NodeSpec>, clips: HashMap<NodeId, Arc<ClipSet>>) {
        self.sent_generation = g.generation;
        self.sent_devices = reg;
        self.sent_nodes = nodes;
        self.sent_clips = clips;
        self.push(Msg::Graph(g));
    }

    fn push(&mut self, m: Msg) {
        let mut m = m;
        // the queue holds 4096 messages; if the audio side is not running it can fill
        loop {
            match self.tx.push(m) {
                Ok(()) => return,
                Err(rtrb::PushError::Full(back)) => {
                    m = back;
                    self.poll();
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        }
    }

    /// Free what the audio side is done with, and send a waiting graph once the one in flight
    /// has switched in. Call it often (the UI timer does).
    pub fn poll(&mut self) {
        while let Ok(g) = self.garbage.pop() {
            drop(g);
        }
        if !self.in_flight() {
            if let Some((g, reg, nodes, clips)) = self.queued.take() {
                self.send_graph(g, reg, nodes, clips);
            }
        }
    }

    /// True when the newest submitted graph is the one playing.
    pub fn settled(&self) -> bool {
        self.queued.is_none() && !self.in_flight()
    }

    pub fn play(&mut self) {
        self.push(Msg::Play);
    }
    pub fn stop(&mut self) {
        self.push(Msg::Stop);
    }
    pub fn seek(&mut self, frame: i64) {
        self.push(Msg::Seek(frame));
    }
    pub fn set_loop(&mut self, range: Option<(i64, i64)>) {
        self.push(Msg::Loop(range));
    }
    /// A set value for a playing device, smoothed by the device. A device that is new in a
    /// graph not sent yet takes the value there.
    pub fn set_param(&mut self, device: DeviceId, param: u32, value: f64) {
        self.params.insert((device, param), value);
        if let Some((g, _, _, _)) = &self.queued {
            if let Some((n, s)) = g.device_at(device) {
                // the graph isn't on the audio side yet
                let slot = unsafe { &mut g.node_mut(n).slots[s] };
                if slot.dev.is_some() {
                    if slot.ui.len() < slot.ui.capacity() {
                        slot.ui.push(crate::device::Event::Param { offset: 0, id: param, value });
                    }
                    return;
                }
            }
        }
        self.push(Msg::Param { device, param, value });
    }
    /// A live event for a device that is playing: notes, pitch bend, CC, pressure, note
    /// expressions (MIDI input, auditioning). It plays at the start of the next block; the
    /// offset is ignored. Values are clamped to their ranges.
    pub fn send_event(&mut self, device: DeviceId, event: crate::device::Event) {
        self.push(Msg::Event { device, event });
    }
    /// The last value set from the UI (None: never set; the device has its built value).
    pub fn param_set(&self, device: DeviceId, param: u32) -> Option<f64> {
        self.params.get(&(device, param)).copied()
    }
    pub fn set_fader(&mut self, node: NodeId, volume_db: f32, pan: f32, mute: bool) {
        self.push(Msg::Fader { node, volume_db, pan, mute });
    }
    pub fn set_send(&mut self, node: NodeId, index: usize, level_db: f32) {
        self.push(Msg::Send { node, index, level_db });
    }
    pub fn set_metronome(&mut self, on: bool, db: f32) {
        self.push(Msg::Metronome { on, db });
    }
    /// Master gain on top of the graph's master stage gain.
    pub fn set_master_gain(&mut self, db: f32) {
        self.push(Msg::MasterGain(db));
    }
    /// The post-fader peak (linear, the largest of both sides) of each node of the last spec
    /// since the last call, and start them again from zero.
    pub fn take_peaks(&self) -> Vec<(NodeId, f32)> {
        self.meters.iter().map(|(id, m)| (*id, f32::from_bits(m.swap(0, Ordering::Relaxed)))).collect()
    }

    /// The generation of the last graph submitted (`Shared::live_generation` reaches it when that
    /// graph plays). Each successful `submit` gives a new one.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn position(&self) -> i64 {
        self.shared.position.load(Ordering::Relaxed)
    }
    pub fn playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }
}

fn skeletons_of(g: &Graph, clips: &HashMap<NodeId, Arc<ClipSet>>, mut out: Vec<NodeSpec>) -> Vec<NodeSpec> {
    // Rebuild what a ghost needs from the built graph: ids, routing, clips, device ids.
    for i in 0..g.nodes.len() {
        let n = g.node(i);
        if n.ghost {
            continue;
        }
        let mut s = NodeSpec::new(n.id.0, &n.name);
        s.clips = clips.get(&n.id).cloned().unwrap_or_default();
        s.volume_db = n.volume_db;
        s.pan = n.pan;
        s.mute = n.mute.target == 0.0;
        s.output = match n.out {
            Some(o) if o == g.master => Output::Master,
            Some(o) => Output::Node(g.node(o).id),
            None => Output::None,
        };
        s.sends = n.sends.iter().map(|x| crate::graph::SendSpec { to: g.node(x.to).id, level_db: x.level.target, pre_fader: x.pre }).collect();
        for (k, sl) in n.slots.iter().enumerate() {
            // an insert that fades out is gone from the next graph
            if sl.leaving {
                continue;
            }
            let d = DeviceSlot {
                id: sl.id,
                device: DeviceSource::Keep,
                sidechain: sl.sc.as_ref().map(|sc| crate::graph::SidechainSpec { from: g.node(sc.src).id, tap: sc.tap }),
                bypass: sl.bypass,
            };
            if k == 0 && n.has_instrument {
                s.instrument = Some(d);
            } else {
                s.inserts.push(d);
            }
        }
        out.push(s);
    }
    out
}

impl NodeSpec {
    pub(crate) fn slots_mut(&mut self) -> impl Iterator<Item = &mut DeviceSlot> {
        self.instrument.iter_mut().chain(self.inserts.iter_mut())
    }
}

impl AudioSide {
    fn handle(&mut self) {
        while let Ok(m) = self.rx.pop() {
            let p = &mut self.proc;
            match m {
                Msg::Graph(g) => p.set_graph(g),
                Msg::Play => p.play(),
                Msg::Stop => p.stop(),
                Msg::Seek(f) => p.seek(f),
                Msg::Loop(r) => p.set_loop(r),
                Msg::Param { device, param, value } => p.set_param(device, param, value),
                Msg::Event { device, event } => p.send_event(device, event),
                Msg::Fader { node, volume_db, pan, mute } => p.set_fader(node, volume_db, pan, mute),
                Msg::Send { node, index, level_db } => p.set_send(node, index, level_db),
                Msg::Metronome { on, db } => p.set_metronome(on, db),
                Msg::MasterGain(db) => p.set_master_gain(db),
            }
        }
    }

    /// Fill interleaved stereo `out` (the device callback). Never allocates or blocks.
    pub fn process_interleaved(&mut self, out: &mut [f32], channels: usize) {
        crate::rt::enter();
        let frames = out.len() / channels;
        let mut k = 0;
        while k < frames {
            if self.fifo_pos == self.block {
                self.handle();
                let [l, r] = &mut self.fifo;
                self.proc.process(l, r);
                self.fifo_pos = 0;
            }
            let take = (self.block - self.fifo_pos).min(frames - k);
            for j in 0..take {
                let f = &mut out[(k + j) * channels..(k + j + 1) * channels];
                f[0] = self.fifo[0][self.fifo_pos + j];
                if channels > 1 {
                    f[1] = self.fifo[1][self.fifo_pos + j];
                    for x in f[2..].iter_mut() {
                        *x = 0.0;
                    }
                }
            }
            self.fifo_pos += take;
            k += take;
        }
        crate::rt::leave();
    }

    /// Fill planar stereo.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        crate::rt::enter();
        let frames = l.len();
        let mut k = 0;
        while k < frames {
            if self.fifo_pos == self.block {
                self.handle();
                let [fl, fr] = &mut self.fifo;
                self.proc.process(fl, fr);
                self.fifo_pos = 0;
            }
            let take = (self.block - self.fifo_pos).min(frames - k);
            l[k..k + take].copy_from_slice(&self.fifo[0][self.fifo_pos..self.fifo_pos + take]);
            r[k..k + take].copy_from_slice(&self.fifo[1][self.fifo_pos..self.fifo_pos + take]);
            self.fifo_pos += take;
            k += take;
        }
        crate::rt::leave();
    }

    pub fn shared(&self) -> Arc<Shared> {
        self.proc.shared.clone()
    }
}
