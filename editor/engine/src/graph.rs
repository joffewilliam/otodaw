//! The processing graph. A `GraphSpec` says what to play: nodes (tracks, groups and returns are
//! all nodes), their clips, device chains, faders, outputs, sends, sidechains and automation.
//! `build` turns it into a `Graph` off the audio thread: it prepares new devices, works out
//! delay compensation and the processing order, and allocates every buffer the audio thread will
//! use, so running the graph never allocates.
//!
//! Signal flow in a node: inputs (other nodes' outputs and sends, delay-compensated) + its
//! instrument (fed by its note clips) + its audio clips -> inserts -> pre-fader tap -> fader
//! (volume, pan, mute) -> post-fader tap -> main output and sends. Polarity and stereo separation
//! sit between the inserts and the pre-fader tap, on a node that uses them. The master node feeds
//! the master stage (master gain, true-peak limiter). A node can also take one extra output of a
//! device on an earlier node as an input (`NodeSpec::bus_input`).

use crate::automation::Curve;
use crate::clip::{ClipSet, Clips, Sounding};
use crate::device::{Device, DeviceKind, Event, ParamInfo};
use crate::limiter::Limiter;
use crate::smooth::Glide;
use crate::time::TempoMap;
use std::cell::UnsafeCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Stable id of a node, chosen by the caller (the song model). Same id in the next graph = same
/// node, so its devices and sounding notes carry over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u64);

impl NodeId {
    pub const MASTER: NodeId = NodeId(u64::MAX);
}

/// Stable id of a device slot, chosen by the caller. `DeviceSource::Keep` in a new graph takes
/// the running device with this id, state and all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(pub u64);

pub enum DeviceSource {
    /// A new device instance (prepared by `build`).
    New(Box<dyn Device>),
    /// The device with this slot's id in the graph that is playing (or about to).
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    PreFader,
    PostFader,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SidechainSpec {
    pub from: NodeId,
    /// PreFader: the key's chain output, as render.py's sidechain reads it.
    pub tap: Tap,
}

pub struct DeviceSlot {
    pub id: DeviceId,
    pub device: DeviceSource,
    pub sidechain: Option<SidechainSpec>,
    pub bypass: bool,
}

impl DeviceSlot {
    pub fn new(id: u64, device: impl Device + 'static) -> DeviceSlot {
        DeviceSlot { id: DeviceId(id), device: DeviceSource::New(Box::new(device)), sidechain: None, bypass: false }
    }
    pub fn boxed(id: u64, device: Box<dyn Device>) -> DeviceSlot {
        DeviceSlot { id: DeviceId(id), device: DeviceSource::New(device), sidechain: None, bypass: false }
    }
    pub fn keep(id: u64) -> DeviceSlot {
        DeviceSlot { id: DeviceId(id), device: DeviceSource::Keep, sidechain: None, bypass: false }
    }
    pub fn sidechain(mut self, from: NodeId, tap: Tap) -> DeviceSlot {
        self.sidechain = Some(SidechainSpec { from, tap });
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Master,
    Node(NodeId),
    /// Nowhere (a track only used as a sidechain key, say).
    None,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SendSpec {
    pub to: NodeId,
    pub level_db: f32,
    pub pre_fader: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Fader volume in dB.
    Volume,
    /// Fader pan -1..1.
    Pan,
    /// Polarity, 0 (normal) to 1 (flipped); the gain is 1 - 2 * value.
    Polarity,
    /// Stereo separation in percent, -100 (mono) to 100 (twice the side signal).
    StereoSep,
    /// Level in dB of send k (index into `sends`).
    Send(usize),
    /// A device parameter (plain value).
    Param { device: DeviceId, param: u32 },
}

#[derive(Clone, Debug)]
pub struct Lane {
    pub target: Target,
    pub curve: Curve,
}

/// A node's input from one extra output of a device on another node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusInput {
    pub node: NodeId,
    pub device: DeviceId,
    /// 0 is the device's first extra output.
    pub bus: usize,
}

pub struct NodeSpec {
    pub id: NodeId,
    pub name: String,
    pub instrument: Option<DeviceSlot>,
    pub clips: Arc<ClipSet>,
    pub inserts: Vec<DeviceSlot>,
    pub volume_db: f32,
    pub pan: f32,
    pub mute: bool,
    /// Flip the polarity after the inserts.
    pub polarity: bool,
    /// Stereo separation in percent after the inserts: -100 mono, 0 off, 100 twice the side.
    pub stereo_sep: f32,
    /// Plays one extra output of a device on another node, delay-compensated. A device or bus that
    /// isn't there is silence.
    pub bus_input: Option<BusInput>,
    pub output: Output,
    pub sends: Vec<SendSpec>,
    pub automation: Vec<Lane>,
    /// An arpeggiator on the instrument's live input (MIDI thru, auditioning). Note clips are
    /// not run through it: the mapping writes their arpeggio into the clips (`arp.rs`).
    pub arp: Option<crate::arp::ArpSpec>,
    /// Set by the engine for a node that was removed: it fades out over the switch crossfade,
    /// then goes quiet.
    pub(crate) ghost: bool,
    /// Set by the engine: where the node's post-fader peak goes (`Engine::take_peaks`).
    pub(crate) meter: Option<Arc<std::sync::atomic::AtomicU32>>,
    /// Set by the engine: inserts of the graph before that this spec no longer has. They are in
    /// `inserts` once more (kept, bypassed), fade out over the switch crossfade, then go.
    pub(crate) leaving: Vec<DeviceId>,
}

impl NodeSpec {
    pub fn new(id: u64, name: &str) -> NodeSpec {
        NodeSpec {
            id: NodeId(id),
            name: name.to_string(),
            instrument: None,
            clips: Arc::new(ClipSet::default()),
            inserts: vec![],
            volume_db: 0.0,
            pan: 0.0,
            mute: false,
            polarity: false,
            stereo_sep: 0.0,
            bus_input: None,
            output: Output::Master,
            sends: vec![],
            automation: vec![],
            arp: None,
            ghost: false,
            meter: None,
            leaving: vec![],
        }
    }
    pub fn master() -> NodeSpec {
        let mut n = NodeSpec::new(NodeId::MASTER.0, "master");
        n.output = Output::None;
        n
    }

    /// The same node with every device kept (for the engine's removed-node fade).
    pub(crate) fn skeleton(&self) -> NodeSpec {
        let k = |s: &DeviceSlot| DeviceSlot { id: s.id, device: DeviceSource::Keep, sidechain: s.sidechain, bypass: s.bypass };
        NodeSpec {
            id: self.id,
            name: self.name.clone(),
            instrument: self.instrument.as_ref().map(k),
            clips: self.clips.clone(),
            inserts: self.inserts.iter().map(k).collect(),
            volume_db: self.volume_db,
            pan: self.pan,
            mute: self.mute,
            polarity: self.polarity,
            stereo_sep: self.stereo_sep,
            bus_input: self.bus_input,
            output: self.output,
            sends: self.sends.clone(),
            automation: self.automation.clone(),
            arp: None,
            ghost: false,
            meter: None,
            leaving: vec![],
        }
    }

    pub(crate) fn slots(&self) -> impl Iterator<Item = &DeviceSlot> {
        self.instrument.iter().chain(self.inserts.iter())
    }
}

/// What follows the master node: a gain, then a true-peak limiter (core's limiter).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MasterStage {
    pub gain_db: f32,
    /// Some(ceiling dBTP): run the limiter.
    pub ceiling_dbtp: Option<f32>,
}

impl Default for MasterStage {
    fn default() -> MasterStage {
        MasterStage { gain_db: 0.0, ceiling_dbtp: Some(-1.0) }
    }
}

pub struct GraphSpec {
    pub sample_rate: f64,
    pub max_block: usize,
    pub tempo: TempoMap,
    /// Every node, the master (NodeId::MASTER) included; one is added if missing.
    pub nodes: Vec<NodeSpec>,
    pub master: MasterStage,
}

impl GraphSpec {
    pub fn new(sample_rate: f64, max_block: usize, tempo: TempoMap) -> GraphSpec {
        GraphSpec { sample_rate, max_block, tempo, nodes: vec![], master: MasterStage::default() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphError(pub String);

impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GraphError {}

fn err<T>(s: impl Into<String>) -> Result<T, GraphError> {
    Err(GraphError(s.into()))
}

/// What the control side remembers about a device in the graph that plays (or is about to), so a
/// later graph can keep it without touching it.
#[derive(Clone, Debug)]
pub struct DeviceMeta {
    pub name: String,
    pub kind: DeviceKind,
    pub sidechain: bool,
    pub latency: u32,
    pub extra_outputs: usize,
    pub params: Vec<ParamInfo>,
    pub sample_rate: f64,
    pub max_block: usize,
}

pub type Registry = HashMap<DeviceId, DeviceMeta>;

// ------------------------------------------------------------------ the built graph

pub(crate) const MAX_EVENTS: usize = 1024;
pub(crate) const MAX_UI_EVENTS: usize = 256;
pub(crate) const MAX_SOUNDING: usize = 512;
pub(crate) const MAX_LANES_PER_DEVICE: usize = 32;

/// A fixed stereo delay (delay compensation on an edge). No allocation after `new`.
pub(crate) struct DelayLine {
    buf: [Vec<f32>; 2],
    d: usize,
    w: usize,
}

impl DelayLine {
    pub fn new(d: u32) -> DelayLine {
        let n = if d == 0 { 0 } else { d as usize };
        DelayLine { buf: [vec![0.0; n], vec![0.0; n]], d: d as usize, w: 0 }
    }
    /// dst += delayed(src).
    #[inline]
    pub fn add(&mut self, src: [&[f32]; 2], dst: [&mut [f32]; 2], gain: f32) {
        let n = dst[0].len();
        if self.d == 0 {
            for ch in 0..2 {
                for (o, x) in dst[ch].iter_mut().zip(&src[ch][..n]) {
                    *o += *x * gain;
                }
            }
            return;
        }
        let [dl, dr] = dst;
        for i in 0..n {
            let w = self.w;
            let (yl, yr) = (self.buf[0][w], self.buf[1][w]);
            self.buf[0][w] = src[0][i];
            self.buf[1][w] = src[1][i];
            self.w = if w + 1 == self.d { 0 } else { w + 1 };
            dl[i] += yl * gain;
            dr[i] += yr * gain;
        }
    }
    /// Take what is in flight in `old` (the same edge in the graph before a switch). With another
    /// delay: the newest frames of `old` that fit, with silence before them when `old` holds fewer
    /// than this line needs. Returns how many frames of its history this line lacks: its output
    /// is silence for that long. Copies into this line's own buffers: no allocation.
    pub fn carry(&mut self, old: &DelayLine) -> u32 {
        if self.d == 0 {
            return 0;
        }
        if self.d == old.d {
            for ch in 0..2 {
                self.buf[ch].copy_from_slice(&old.buf[ch]);
            }
            self.w = old.w;
            return 0;
        }
        // frame `a` back (1: the newest) goes where it is read `d - a` frames from now
        let have = self.d.min(old.d);
        self.w = 0;
        for ch in 0..2 {
            self.buf[ch].fill(0.0);
            for a in 1..=have {
                self.buf[ch][self.d - a] = old.buf[ch][(old.w + old.d - a) % old.d];
            }
        }
        (self.d - have) as u32
    }
    /// The delay in frames.
    pub fn frames(&self) -> u32 {
        self.d as u32
    }
    /// dst += delayed(src) * w(frame).
    #[inline]
    pub fn add_weighted(&mut self, src: [&[f32]; 2], dst: [&mut [f32]; 2], w: impl Fn(usize) -> f32) {
        let n = dst[0].len();
        let [dl, dr] = dst;
        if self.d == 0 {
            for i in 0..n {
                let g = w(i);
                dl[i] += src[0][i] * g;
                dr[i] += src[1][i] * g;
            }
            return;
        }
        for i in 0..n {
            let k = self.w;
            let (yl, yr) = (self.buf[0][k], self.buf[1][k]);
            self.buf[0][k] = src[0][i];
            self.buf[1][k] = src[1][i];
            self.w = if k + 1 == self.d { 0 } else { k + 1 };
            let g = w(i);
            dl[i] += yl * g;
            dr[i] += yr * g;
        }
    }
    /// Empty the line (audio thread).
    pub fn clear(&mut self) {
        for ch in 0..2 {
            self.buf[ch].fill(0.0);
        }
        self.w = 0;
    }
    /// dst = delayed(src).
    #[inline]
    pub fn copy(&mut self, src: [&[f32]; 2], dst: [&mut [f32]; 2]) {
        let [dl, dr] = dst;
        dl.fill(0.0);
        dr.fill(0.0);
        self.add(src, [dl, dr], 1.0);
    }
}

pub(crate) type Stereo = [Vec<f32>; 2];

fn stereo(n: usize) -> Stereo {
    [vec![0.0; n], vec![0.0; n]]
}

pub(crate) struct ScIn {
    pub src: usize,
    pub tap: Tap,
    pub delay: DelayLine,
    pub buf: Stereo,
    /// Set at a switch that changed this line's delay: see `InEdge::fade_from`. The index of
    /// the slot in the old node.
    pub fade_from: Option<usize>,
    pub late: u32,
}

pub(crate) struct Slot {
    pub id: DeviceId,
    pub dev: Option<Box<dyn Device>>,
    pub keep: bool,
    /// The device this slot replaced, faded out over the switch crossfade.
    pub fading: Option<Box<dyn Device>>,
    pub fading_started: bool,
    pub sc: Option<ScIn>,
    /// Latency of the devices before this one in the node.
    pub pre_lat: u32,
    /// The device's own latency.
    pub lat: u32,
    /// Set at a switch: the frames before the device's side of the switch crossfade starts to
    /// come in. A device that starts cold (new, or bypass off) puts out its first sound this many
    /// frames late; its side's weight stays 0 until then, so its start lands at weight 0.
    pub xf_off: u32,
    pub bypass: bool,
    /// Set at the switch to this graph: the slot's sound comes in or goes out over the switch
    /// crossfade. With `bypass`: the device runs on and fades to the dry signal (it was just
    /// bypassed or removed). Without: the dry signal fades to the device (new, or bypass off).
    pub xfade: bool,
    /// The spec no longer has this device: it is here to fade out (`xfade`), then it goes.
    pub leaving: bool,
    /// One stereo buffer per extra output of the device.
    pub extra: Vec<Stereo>,
    /// (parameter id, index into the node's lanes).
    pub lanes: Vec<(u32, usize)>,
    pub events: Vec<Event>,
    /// Set values from the UI, waiting for the next block.
    pub ui: Vec<Event>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum From {
    Main,
    Send(usize),
}

pub(crate) struct InEdge {
    pub src: usize,
    pub from: From,
    pub delay: DelayLine,
    /// Set at a switch that changed this edge's delay (a latency changed in the graph): the
    /// same edge in the old node, whose line runs on and fades out over the switch crossfade,
    /// as this one fades in.
    pub fade_from: Option<usize>,
    /// The frames this line's output is silent for after the switch (`DelayLine::carry`): its
    /// side of the crossfade starts that late.
    pub late: u32,
}

/// A delay-compensated read of one extra output of a slot on an earlier node.
pub(crate) struct BusIn {
    pub src: usize,
    pub slot: usize,
    pub bus: usize,
    pub delay: DelayLine,
    /// Set at a switch that changed this line's delay: see `InEdge::fade_from` (the old node's
    /// `bus_in`).
    pub fade: bool,
    pub late: u32,
}

pub(crate) struct LaneRt {
    pub target: Target,
    pub curve: Curve,
    /// Latency before the point the lane acts on, inside the node (its timeline lags by it).
    pub lat: u32,
    /// Frames a jump in the curve is spread over (`Curve::fill_slewed`), before the jump: 2 ms for the
    /// lanes that set a gain (volume, pan, send, polarity, stereo separation), 0 for a device
    /// parameter (the device smooths what it needs to).
    pub slew: u32,
    /// Set at the switch to this graph, for a device parameter's lane whose curve changed: the
    /// index of the lane it replaces in the old node. The values crossfade from that curve.
    pub from_old: Option<usize>,
    pub buf: Vec<f32>,
}

/// How long a jump in a gain lane takes, in seconds.
pub const LANE_SLEW_S: f64 = 0.002;

/// Linear ramp of a value (mute, polarity, stereo width: values that switch); `len` frames.
/// A fader, a pan and a send level glide (`smooth::Glide`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Ramp {
    pub cur: f32,
    pub target: f32,
    pub step: f32,
    pub left: u32,
    pub len: u32,
}

impl Ramp {
    pub fn new(v: f32, len: u32) -> Ramp {
        Ramp { cur: v, target: v, step: 0.0, left: 0, len: len.max(1) }
    }
    pub fn set(&mut self, v: f32) {
        if v == self.target {
            return;
        }
        self.target = v;
        self.left = self.len;
        self.step = (v - self.cur) / self.len as f32;
    }
    pub fn jump(&mut self, v: f32) {
        self.cur = v;
        self.target = v;
        self.left = 0;
    }
    #[inline]
    pub fn next(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.cur = if self.left == 0 { self.target } else { self.cur + self.step };
        }
        self.cur
    }
}

pub(crate) struct SendOut {
    pub to: usize,
    pub pre: bool,
    /// The level in dB.
    pub level: Glide,
    pub lane: Option<usize>,
    /// Set at the switch to this graph: the send's level source changed (a lane added, edited or
    /// removed), or the send is new. Its gain crossfades from `old` over the switch crossfade.
    pub xfade: bool,
    /// The same send (same destination, same tap) in the old node, at the switch.
    pub old: Option<usize>,
    pub buf: Stereo,
}

pub(crate) struct Node {
    pub id: NodeId,
    pub name: String,
    pub in_lat: u32,
    pub chain_lat: u32,
    pub clips: Arc<Clips>,
    /// The clips differ from the same node's clips in the graph before (checked at build
    /// against the previous spec; a node new to the graph counts as changed).
    pub clips_changed: bool,
    pub has_instrument: bool,
    pub slots: Vec<Slot>,
    pub inputs: Vec<InEdge>,
    pub bus_in: Option<BusIn>,
    pub out: Option<usize>,
    pub sends: Vec<SendOut>,
    pub lanes: Vec<LaneRt>,
    pub vol_lane: Option<usize>,
    pub pan_lane: Option<usize>,
    pub pol_lane: Option<usize>,
    pub sep_lane: Option<usize>,
    pub volume_db: f32,
    pub pan: f32,
    /// The fader as it moves: volume in dB and pan. At rest they are `volume_db` and `pan`.
    pub vol: Glide,
    pub pan_g: Glide,
    /// Set at the switch to this graph: a volume or pan lane was added, edited or removed. The
    /// fader gains crossfade from the old node's over the switch crossfade.
    pub fader_xf: bool,
    /// The same for a polarity or stereo separation lane.
    pub strip_xf: bool,
    /// `strip_stage` is on only for that crossfade.
    pub strip_temp: bool,
    pub mute: Ramp,
    /// Polarity gain, 1 or -1.
    pub pol: Ramp,
    /// Side gain, 0 to 2.
    pub width: Ramp,
    /// The node runs the polarity and stereo stage (it sets a value or has a lane).
    pub strip_stage: bool,
    pub a: Stereo,
    pub b: Stereo,
    pub pre: Stereo,
    pub post: Stereo,
    pub xf: Stereo,
    pub zero: Vec<f32>,
    pub sounding: Vec<Sounding>,
    pub arp: Option<crate::arp::ArpLive>,
    /// Send AllNotesOff and chase held notes at the next block.
    pub jump: bool,
    /// Set at a switch that moved `in_lat`: the node's timeline moved, so its audio clips and
    /// lanes crossfade from where they were in the old node.
    pub lat_moved: bool,
    /// Set at a switch that moved `in_lat` while playing: the timeline frame the old node had
    /// sent notes up to. Notes are sent from there on: none twice, none left out.
    pub notes_from: Option<i64>,
    pub ghost: bool,
    pub quiet: bool,
    /// Post-fader peak of each block, as f32 bits (`fetch_max`; values are never negative).
    pub meter: Option<Arc<std::sync::atomic::AtomicU32>>,
}

pub(crate) struct NodeCell(pub UnsafeCell<Node>);

// Each node is written by one thread at a time: the processor runs a level's nodes on different
// threads, and a node only reads nodes of earlier levels, which nobody writes during that level.
unsafe impl Sync for NodeCell {}

pub struct Graph {
    pub(crate) nodes: Vec<NodeCell>,
    /// Node index ranges of each level, in order. Nodes of one level don't depend on each other.
    pub(crate) levels: Vec<(usize, usize)>,
    pub(crate) ids: Vec<(NodeId, usize)>,
    pub(crate) devices: Vec<(DeviceId, usize, usize)>,
    pub(crate) master: usize,
    pub tempo: TempoMap,
    pub sample_rate: f64,
    pub max_block: usize,
    pub master_stage: MasterStage,
    pub(crate) limiter: Option<Box<Limiter>>,
    /// Frames from the timeline to the master output: delay compensation plus the limiter.
    pub latency: u32,
    pub(crate) generation: u64,
}

// The graph moves to the audio thread and back; its devices are Send.
unsafe impl Send for Graph {}

impl Graph {
    pub(crate) fn node(&self, i: usize) -> &Node {
        unsafe { &*self.nodes[i].0.get() }
    }
    #[allow(clippy::mut_from_ref)]
    pub(crate) unsafe fn node_mut(&self, i: usize) -> &mut Node {
        &mut *self.nodes[i].0.get()
    }
    pub(crate) fn index_of(&self, id: NodeId) -> Option<usize> {
        self.ids.binary_search_by(|p| p.0.cmp(&id)).ok().map(|k| self.ids[k].1)
    }
    pub(crate) fn device_at(&self, id: DeviceId) -> Option<(usize, usize)> {
        self.devices.binary_search_by(|p| p.0.cmp(&id)).ok().map(|k| (self.devices[k].1, self.devices[k].2))
    }
    pub fn node_ids(&self) -> Vec<NodeId> {
        (0..self.nodes.len()).map(|i| self.node(i).id).collect()
    }
    /// A node's latency from the timeline to its output.
    pub fn node_latency(&self, id: NodeId) -> Option<u32> {
        self.index_of(id).map(|i| {
            let n = self.node(i);
            n.in_lat + n.chain_lat
        })
    }
    pub fn node_name(&self, id: NodeId) -> Option<String> {
        self.index_of(id).map(|i| self.node(i).name.clone())
    }
    /// How many levels (steps that must run one after another) the graph has.
    pub fn levels_count(&self) -> usize {
        self.levels.len()
    }
}

/// Build options the engine passes: the registry of devices that can be kept, the previous
/// spec's clips (to see which changed) and the generation number.
pub(crate) struct BuildCtx<'a> {
    pub registry: &'a Registry,
    pub prev_clips: &'a HashMap<NodeId, Arc<ClipSet>>,
    pub generation: u64,
}

/// What `build` hands back besides the graph: metadata of every device in it (for the
/// registry), and the clip sets (for the next build's change check).
pub(crate) struct Built {
    pub graph: Graph,
    pub devices: Registry,
    pub clips: HashMap<NodeId, Arc<ClipSet>>,
}

struct SlotPlan {
    id: DeviceId,
    dev: Option<Box<dyn Device>>,
    kind: DeviceKind,
    takes_sc: bool,
    latency: u32,
    extra: usize,
    params: Vec<ParamInfo>,
    sc: Option<SidechainSpec>,
    bypass: bool,
}

/// Build a graph. Every new device is prepared here; kept devices must be in `ctx.registry`
/// with the same rate and block size.
pub(crate) fn build(mut spec: GraphSpec, ctx: &BuildCtx) -> Result<Built, GraphError> {
    let sr = spec.sample_rate;
    let mb = spec.max_block;
    if !(8000.0..=768000.0).contains(&sr) {
        return err(format!("sample rate {sr} is outside 8000..768000"));
    }
    if !(16..=8192).contains(&mb) {
        return err(format!("block size {mb} is outside 16..8192"));
    }
    if (spec.tempo.sample_rate() - sr).abs() > 1e-9 {
        return err("the tempo map's sample rate differs from the graph's");
    }
    if !spec.nodes.iter().any(|n| n.id == NodeId::MASTER) {
        spec.nodes.push(NodeSpec::master());
    }
    // ids
    let mut index: HashMap<NodeId, usize> = HashMap::new();
    for (i, n) in spec.nodes.iter().enumerate() {
        if index.insert(n.id, i).is_some() {
            return err(format!("node id {} is used twice", n.id.0));
        }
    }
    let nn = spec.nodes.len();
    let master_i = index[&NodeId::MASTER];
    if spec.nodes[master_i].output != Output::None {
        return err("the master node's output must be None (it feeds the master stage)");
    }
    // edges: (src, dst)
    let mut deps: Vec<Vec<usize>> = vec![vec![]; nn]; // deps[dst] = srcs
    for (i, n) in spec.nodes.iter().enumerate() {
        let name = &n.name;
        match n.output {
            Output::Master => {
                if i == master_i {
                    return err("the master node can't feed itself");
                }
                deps[master_i].push(i);
            }
            Output::Node(to) => {
                let Some(&j) = index.get(&to) else { return err(format!("{name}: output goes to node {}, which is not in the graph", to.0)) };
                if j == i {
                    return err(format!("{name}: output goes to itself"));
                }
                deps[j].push(i);
            }
            Output::None => {}
        }
        for s in &n.sends {
            let Some(&j) = index.get(&s.to) else { return err(format!("{name}: send goes to node {}, which is not in the graph", s.to.0)) };
            if j == i {
                return err(format!("{name}: send goes to itself"));
            }
            if !s.level_db.is_finite() {
                return err(format!("{name}: send level is not a number"));
            }
            deps[j].push(i);
        }
        for sl in n.slots() {
            if let Some(sc) = sl.sidechain {
                let Some(&j) = index.get(&sc.from) else { return err(format!("{name}: sidechain from node {}, which is not in the graph", sc.from.0)) };
                if j == i {
                    return err(format!("{name}: sidechain from itself"));
                }
                deps[i].push(j);
            }
        }
        if let Some(b) = n.bus_input {
            let Some(&j) = index.get(&b.node) else { return err(format!("{name}: plays an output of node {}, which is not in the graph", b.node.0)) };
            if j == i {
                return err(format!("{name}: plays its own output"));
            }
            deps[i].push(j);
        }
        if !(n.volume_db.is_finite() && n.pan.is_finite() && (-1.0..=1.0).contains(&n.pan)) {
            return err(format!("{name}: volume must be a number and pan -1..1"));
        }
        if !(n.stereo_sep.is_finite() && (-100.0..=100.0).contains(&n.stereo_sep)) {
            return err(format!("{name}: stereo separation must be -100..100"));
        }
    }
    // order (Kahn), levels
    let mut level = vec![usize::MAX; nn];
    let mut indeg: Vec<usize> = deps.iter().map(|d| d.len()).collect();
    let mut users: Vec<Vec<usize>> = vec![vec![]; nn];
    for (dst, ds) in deps.iter().enumerate() {
        for &s in ds {
            users[s].push(dst);
        }
    }
    let mut ready: Vec<usize> = (0..nn).filter(|&i| indeg[i] == 0).collect();
    let mut order = Vec::with_capacity(nn);
    while let Some(i) = ready.pop() {
        level[i] = deps[i].iter().map(|&s| level[s] + 1).max().unwrap_or(0);
        order.push(i);
        for &u in &users[i] {
            indeg[u] -= 1;
            if indeg[u] == 0 {
                ready.push(u);
            }
        }
    }
    if order.len() != nn {
        let stuck: Vec<&str> = (0..nn).filter(|&i| indeg[i] > 0).map(|i| spec.nodes[i].name.as_str()).collect();
        return err(format!("the routing has a loop through: {}", stuck.join(", ")));
    }
    // devices
    let mut seen_dev: HashSet<DeviceId> = HashSet::new();
    let mut plans: Vec<Vec<SlotPlan>> = Vec::with_capacity(nn);
    let mut has_inst = vec![false; nn];
    let mut out_meta: Registry = HashMap::new();
    for (i, n) in spec.nodes.iter_mut().enumerate() {
        let name = n.name.clone();
        let mut ps = vec![];
        has_inst[i] = n.instrument.is_some();
        let inst = n.instrument.take();
        let ins = std::mem::take(&mut n.inserts);
        for (k, sl) in inst.into_iter().chain(ins).enumerate() {
            if !seen_dev.insert(sl.id) {
                return err(format!("{name}: device id {} is used twice", sl.id.0));
            }
            let want = if k == 0 && has_inst[i] { DeviceKind::Instrument } else { DeviceKind::Effect };
            let plan = match sl.device {
                DeviceSource::New(mut d) => {
                    let info = d.info();
                    d.prepare(sr, mb);
                    let latency = d.latency();
                    let extra = d.extra_outputs();
                    let params = d.params();
                    out_meta.insert(sl.id, DeviceMeta { name: info.name.clone(), kind: info.kind, sidechain: info.sidechain, latency, extra_outputs: extra, params: params.clone(), sample_rate: sr, max_block: mb });
                    SlotPlan { id: sl.id, dev: Some(d), kind: info.kind, takes_sc: info.sidechain, latency, extra, params, sc: sl.sidechain, bypass: sl.bypass }
                }
                DeviceSource::Keep => {
                    let Some(m) = ctx.registry.get(&sl.id) else { return err(format!("{name}: device {} to keep is not in the playing graph", sl.id.0)) };
                    if m.sample_rate != sr || m.max_block != mb {
                        return err(format!("{name}: device {} was prepared for another rate or block size; make a new one", sl.id.0));
                    }
                    out_meta.insert(sl.id, m.clone());
                    SlotPlan { id: sl.id, dev: None, kind: m.kind, takes_sc: m.sidechain, latency: m.latency, extra: m.extra_outputs, params: m.params.clone(), sc: sl.sidechain, bypass: sl.bypass }
                }
            };
            if plan.kind != want {
                return err(format!("{name}: device {} is an {:?} in the {} slot", plan.id.0, plan.kind, if want == DeviceKind::Instrument { "instrument" } else { "effect" }));
            }
            if plan.sc.is_some() && !plan.takes_sc {
                return err(format!("{name}: device {} takes no sidechain", plan.id.0));
            }
            ps.push(plan);
        }
        plans.push(ps);
    }
    // latency, in order
    let mut in_lat = vec![0u32; nn];
    let mut chain_lat = vec![0u32; nn];
    // the latency at a device's extra outputs on its node: None when the device is absent or bypassed
    let bus_lat = |plans: &[Vec<SlotPlan>], in_lat: &[u32], j: usize, dev: DeviceId| -> Option<u32> {
        let p = plans[j].iter().position(|q| q.id == dev)?;
        let before: u32 = plans[j][..p].iter().filter(|q| !q.bypass).map(|q| q.latency).sum();
        (!plans[j][p].bypass).then_some(in_lat[j] + before + plans[j][p].latency)
    };
    for &i in &order {
        let n = &spec.nodes[i];
        let mut need = 0u32;
        if let Some(b) = n.bus_input {
            if let Some(l) = bus_lat(&plans, &in_lat, index[&b.node], b.device) {
                need = need.max(l);
            }
        }
        // inputs: srcs whose main output or a send lands here
        for (s, sn) in spec.nodes.iter().enumerate() {
            let feeds = match sn.output {
                Output::Master => i == master_i,
                Output::Node(to) => index[&to] == i,
                Output::None => false,
            } || sn.sends.iter().any(|x| index[&x.to] == i);
            if feeds {
                need = need.max(in_lat[s] + chain_lat[s]);
            }
        }
        let mut pre = 0u32;
        for p in &plans[i] {
            if let Some(sc) = p.sc {
                let s = index[&sc.from];
                let key = in_lat[s] + chain_lat[s];
                need = need.max(key.saturating_sub(pre));
            }
            if !p.bypass {
                pre += p.latency;
            }
        }
        let _ = n;
        in_lat[i] = need;
        chain_lat[i] = pre;
    }
    // where each bus input reads: (source node, slot, bus, delay)
    let mut bus_reads: Vec<Option<(usize, usize, usize, u32)>> = vec![None; nn];
    for i in 0..nn {
        if let Some(b) = spec.nodes[i].bus_input {
            let j = index[&b.node];
            if let (Some(k), Some(l)) = (plans[j].iter().position(|q| q.id == b.device), bus_lat(&plans, &in_lat, j, b.device)) {
                if b.bus < plans[j][k].extra {
                    bus_reads[i] = Some((j, k, b.bus, in_lat[i] - l));
                }
            }
        }
    }
    // order nodes by level (stable)
    let mut sorted: Vec<usize> = (0..nn).collect();
    sorted.sort_by_key(|&i| (level[i], i));
    let mut pos = vec![0usize; nn];
    for (k, &i) in sorted.iter().enumerate() {
        pos[i] = k;
    }
    let mut levels = vec![];
    let mut k = 0;
    while k < nn {
        let l = level[sorted[k]];
        let s = k;
        while k < nn && level[sorted[k]] == l {
            k += 1;
        }
        levels.push((s, k));
    }
    // RT nodes
    let xf_len = (sr * 0.005).round() as u32;
    let mut cells: Vec<Option<Node>> = (0..nn).map(|_| None).collect();
    let mut clip_out: HashMap<NodeId, Arc<ClipSet>> = HashMap::new();
    let mut plans_iter: Vec<Option<Vec<SlotPlan>>> = plans.into_iter().map(Some).collect();
    for i in 0..nn {
        let n = &spec.nodes[i];
        let name = n.name.clone();
        let clips = Clips::new((*n.clips).clone(), sr).map_err(|e| GraphError(format!("{name}: {e}")))?;
        if clips.has_notes() && !has_inst[i] {
            return err(format!("{name}: has note clips but no instrument"));
        }
        let clips_changed = match ctx.prev_clips.get(&n.id) {
            Some(p) => !(Arc::ptr_eq(p, &n.clips) || **p == *n.clips),
            None => true,
        };
        clip_out.insert(n.id, n.clips.clone());
        // lanes
        let mut lanes = vec![];
        let mut vol_lane = None;
        let mut pan_lane = None;
        let mut pol_lane = None;
        let mut sep_lane = None;
        let mut send_lanes: HashMap<usize, usize> = HashMap::new();
        let mut dev_lanes: HashMap<DeviceId, Vec<(u32, usize)>> = HashMap::new();
        let ps = plans_iter[i].take().unwrap();
        let gain_slew = (LANE_SLEW_S * sr).round() as u32;
        for ln in &n.automation {
            let li = lanes.len();
            let slew = if matches!(ln.target, Target::Param { .. }) { 0 } else { gain_slew };
            let (lat, curve) = match ln.target {
                Target::Volume => {
                    if vol_lane.replace(li).is_some() {
                        return err(format!("{name}: two volume lanes"));
                    }
                    (chain_lat[i], ln.curve.clone().clamped(-150.0, 24.0))
                }
                Target::Pan => {
                    if pan_lane.replace(li).is_some() {
                        return err(format!("{name}: two pan lanes"));
                    }
                    (chain_lat[i], ln.curve.clone().clamped(-1.0, 1.0))
                }
                Target::Polarity => {
                    if pol_lane.replace(li).is_some() {
                        return err(format!("{name}: two polarity lanes"));
                    }
                    (chain_lat[i], ln.curve.clone().clamped(0.0, 1.0))
                }
                Target::StereoSep => {
                    if sep_lane.replace(li).is_some() {
                        return err(format!("{name}: two stereo separation lanes"));
                    }
                    (chain_lat[i], ln.curve.clone().clamped(-100.0, 100.0))
                }
                Target::Send(s) => {
                    if s >= n.sends.len() {
                        return err(format!("{name}: automation of send {s}, which doesn't exist"));
                    }
                    if send_lanes.insert(s, li).is_some() {
                        return err(format!("{name}: two lanes for send {s}"));
                    }
                    (chain_lat[i], ln.curve.clone().clamped(-150.0, 24.0))
                }
                Target::Param { device, param } => {
                    let Some(p) = ps.iter().position(|p| p.id == device) else { return err(format!("{name}: automation of device {}, which is not on this node", device.0)) };
                    let Some(info) = ps[p].params.iter().find(|q| q.id == param) else { return err(format!("{name}: device {} has no parameter {param}", device.0)) };
                    let v = dev_lanes.entry(device).or_default();
                    if v.iter().any(|x| x.0 == param) {
                        return err(format!("{name}: two lanes for parameter {param} of device {}", device.0));
                    }
                    if v.len() >= MAX_LANES_PER_DEVICE {
                        return err(format!("{name}: more than {MAX_LANES_PER_DEVICE} automated parameters on one device"));
                    }
                    v.push((param, li));
                    let pre: u32 = ps[..p].iter().filter(|q| !q.bypass).map(|q| q.latency).sum();
                    (pre, ln.curve.clone().clamped(info.min as f32, info.max as f32))
                }
            };
            lanes.push(LaneRt { target: ln.target, curve, lat, slew, from_old: None, buf: vec![0.0; mb] });
        }
        // slots
        let mut slots = vec![];
        let mut pre = 0u32;
        for p in ps {
            let sc = match p.sc {
                Some(s) => {
                    let si = index[&s.from];
                    let key = in_lat[si] + chain_lat[si];
                    let d = in_lat[i] + pre - key;
                    Some(ScIn { src: pos[si], tap: s.tap, delay: DelayLine::new(d), buf: stereo(mb), fade_from: None, late: 0 })
                }
                None => None,
            };
            let lanes_of = dev_lanes.remove(&p.id).unwrap_or_default();
            let keep = p.dev.is_none();
            slots.push(Slot {
                id: p.id,
                dev: p.dev,
                keep,
                fading: None,
                fading_started: false,
                sc,
                pre_lat: pre,
                lat: p.latency,
                xf_off: 0,
                bypass: p.bypass,
                xfade: false,
                leaving: n.leaving.contains(&p.id),
                extra: (0..p.extra).map(|_| stereo(mb)).collect(),
                lanes: lanes_of,
                events: Vec::with_capacity(MAX_EVENTS),
                ui: Vec::with_capacity(MAX_UI_EVENTS),
            });
            if !p.bypass {
                pre += p.latency;
            }
        }
        // inputs, in spec order of their source
        let mut inputs = vec![];
        for (s, sn) in spec.nodes.iter().enumerate() {
            let main = match sn.output {
                Output::Master => i == master_i,
                Output::Node(to) => index[&to] == i,
                Output::None => false,
            };
            let feeds = main || sn.sends.iter().any(|x| index[&x.to] == i);
            if !feeds {
                continue;
            }
            let d = in_lat[i] - (in_lat[s] + chain_lat[s]);
            if main {
                inputs.push(InEdge { src: pos[s], from: From::Main, delay: DelayLine::new(d), fade_from: None, late: 0 });
            }
            for (k, x) in sn.sends.iter().enumerate() {
                if index[&x.to] == i {
                    inputs.push(InEdge { src: pos[s], from: From::Send(k), delay: DelayLine::new(d), fade_from: None, late: 0 });
                }
            }
        }
        let out = match n.output {
            Output::Master => Some(pos[master_i]),
            Output::Node(to) => Some(pos[index[&to]]),
            Output::None => None,
        };
        let sends = n
            .sends
            .iter()
            .enumerate()
            .map(|(k, s)| SendOut { to: pos[index[&s.to]], pre: s.pre_fader, level: Glide::db(s.level_db, sr), lane: send_lanes.get(&k).copied(), xfade: false, old: None, buf: stereo(mb) })
            .collect();
        cells[pos[i]] = Some(Node {
            id: n.id,
            name,
            in_lat: in_lat[i],
            chain_lat: chain_lat[i],
            clips: Arc::new(clips),
            clips_changed,
            has_instrument: has_inst[i],
            slots,
            inputs,
            bus_in: bus_reads[i].map(|(j, slot, bus, d)| BusIn { src: pos[j], slot, bus, delay: DelayLine::new(d), fade: false, late: 0 }),
            out,
            sends,
            lanes,
            vol_lane,
            pan_lane,
            pol_lane,
            sep_lane,
            volume_db: n.volume_db,
            pan: n.pan,
            vol: Glide::db(n.volume_db, sr),
            pan_g: Glide::new(n.pan, sr),
            fader_xf: false,
            strip_xf: false,
            strip_temp: false,
            mute: Ramp::new(if n.mute { 0.0 } else { 1.0 }, xf_len),
            pol: Ramp::new(if n.polarity { -1.0 } else { 1.0 }, xf_len),
            width: Ramp::new(1.0 + n.stereo_sep / 100.0, xf_len),
            strip_stage: n.polarity || n.stereo_sep != 0.0 || pol_lane.is_some() || sep_lane.is_some(),
            a: stereo(mb),
            b: stereo(mb),
            pre: stereo(mb),
            post: stereo(mb),
            xf: stereo(mb),
            zero: vec![0.0; mb],
            sounding: Vec::with_capacity(MAX_SOUNDING),
            arp: if has_inst[i] { n.arp.map(crate::arp::ArpLive::new) } else { None },
            jump: false,
            lat_moved: false,
            notes_from: None,
            ghost: n.ghost,
            quiet: false,
            meter: n.meter.clone(),
        });
    }
    let nodes: Vec<NodeCell> = cells.into_iter().map(|c| NodeCell(UnsafeCell::new(c.unwrap()))).collect();
    let mut ids: Vec<(NodeId, usize)> = spec.nodes.iter().enumerate().map(|(i, n)| (n.id, pos[i])).collect();
    ids.sort();
    let mut devices = vec![];
    for (k, c) in nodes.iter().enumerate() {
        let n = unsafe { &*c.0.get() };
        for (s, sl) in n.slots.iter().enumerate() {
            devices.push((sl.id, k, s));
        }
    }
    devices.sort();
    let limiter = spec.master.ceiling_dbtp.map(|c| Box::new(Limiter::new(sr.round() as u32, c)));
    if let Some(c) = spec.master.ceiling_dbtp {
        if !(-24.0..=0.0).contains(&c) {
            return err(format!("limiter ceiling {c} dBTP is outside -24..0"));
        }
    }
    let lim_lat = limiter.as_ref().map(|l| l.latency() as u32).unwrap_or(0);
    let latency = in_lat[master_i] + chain_lat[master_i] + lim_lat;
    // ghosts' devices are not kept by later graphs, nor are the inserts that fade out
    for n in spec.nodes.iter() {
        if n.ghost {
            for sl in n.slots() {
                out_meta.remove(&sl.id);
            }
        }
        for id in &n.leaving {
            out_meta.remove(id);
        }
    }
    Ok(Built {
        graph: Graph {
            nodes,
            levels,
            ids,
            devices,
            master: pos[master_i],
            tempo: spec.tempo,
            sample_rate: sr,
            max_block: mb,
            master_stage: spec.master,
            limiter,
            latency,
            generation: ctx.generation,
        },
        devices: out_meta,
        clips: clip_out,
    })
}

pub(crate) fn db2a(db: f32) -> f32 {
    if db <= -150.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

/// render.py's fader: g*min(1, 1-pan), g*min(1, 1+pan).
pub(crate) fn fader_gains(volume_db: f32, pan: f32) -> (f32, f32) {
    let g = db2a(volume_db);
    (g * (1.0 - pan).min(1.0), g * (1.0 + pan).min(1.0))
}

/// Build a graph with no previous one (offline renders, first graph).
pub fn build_fresh(spec: GraphSpec) -> Result<Graph, GraphError> {
    let reg = Registry::new();
    let prev = HashMap::new();
    build(spec, &BuildCtx { registry: &reg, prev_clips: &prev, generation: 1 }).map(|b| b.graph)
}
