//! The per-track render cache (docs/songrender.md, "The render cache").
//!
//! Each track, group and return keeps the pre-fader signal of its last render (the output of its
//! effects and duck, every frame the engine ran, pre-roll included) under a key: the hash of
//! everything that sets that signal. A node whose key is unchanged is not rendered again: it
//! plays its kept signal through its own fader, sends and output, so what it gives the rest of
//! the graph is what the full render gives, to the bit. Only the nodes whose key changed run
//! their clips, instrument and effects.
//!
//! What a node's key holds (`Keys`):
//!
//! - The render: the renderer version, sample rate, block size, tempo, song key, bar count, the
//!   bar range and its window (pre-roll start, output start, end, the start of the note history),
//!   and the duck origin. Solo is in the mutes (the faded keys).
//! - The node: its kind, effects, sidechain settings, its clips (and the content key of each
//!   clip's sample: the editor's chain key), and the automation of its effects.
//! - What feeds it, in the engine's input order: for each source, its faded key (below) and how
//!   it arrives (its main output, or a send and the send level). The sidechain key track's key,
//!   for a duck.
//!
//! A node's faded key is its key plus its fader: volume, pan, mute after solo, and their
//! automation. So a volume change re-renders what the track plays into (its group or the master,
//! and the returns it sends to), but not the track: its pre-fader signal is the same. A send
//! level change re-renders only that return.
//!
//! The kept signal is replayed by `Replay`, an effect that reports the node's whole latency
//! (input and chain), so every delay the engine works out is the one of the full render. A node
//! that plays from the cache has no inputs (the nodes that fed it are cut off from it; they feed
//! nothing else that renders, or they render themselves).

use crate::mapping::{solo_mutes, Mapped};
use engine::graph::{build_fresh, DeviceSlot, GraphSpec, NodeSpec, Output, Target};
use engine::{Device, DeviceInfo, DeviceKind, ParamInfo, ProcessCtx, Tail};
use music_model::song::Song;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// Bump when the mapping or the engine changes what a node renders.
pub const CACHE_VERSION: u32 = 1;

/// Frames per stored chunk of a kept signal.
const CHUNK: usize = 4096;

/// Device ids of the cache's own devices (the mapping counts up from 1).
const OWN_IDS: u64 = 1 << 62;

/// One chunk of a kept signal. A chunk where every sample is +0.0 keeps nothing, and a chunk with
/// left and right the same, bit for bit, keeps one side.
enum Chunk {
    Zero,
    Mono(Box<[f32]>),
    Stereo(Box<[f32]>, Box<[f32]>),
}

/// A kept pre-fader signal, in chunks of `CHUNK` frames (the last one may be shorter).
#[derive(Default)]
struct Signal {
    chunks: Vec<Chunk>,
    len: usize,
}

impl Signal {
    fn push(&mut self, l: &[f32], r: &[f32]) {
        let c = if l.iter().chain(r.iter()).all(|v| v.to_bits() == 0) {
            Chunk::Zero
        } else if l.iter().zip(r.iter()).all(|(a, b)| a.to_bits() == b.to_bits()) {
            Chunk::Mono(l.into())
        } else {
            Chunk::Stereo(l.into(), r.into())
        };
        self.chunks.push(c);
        self.len += l.len();
    }

    fn bytes(&self) -> usize {
        self.chunks
            .iter()
            .map(|c| match c {
                Chunk::Zero => 0,
                Chunk::Mono(m) => m.len() * 4,
                Chunk::Stereo(l, r) => (l.len() + r.len()) * 4,
            })
            .sum()
    }

    /// Frames `pos..pos + ol.len()` into `ol`, `or`; silence past the end.
    fn read(&self, pos: usize, ol: &mut [f32], or: &mut [f32]) {
        let n = ol.len();
        let mut i = 0;
        while i < n {
            let j = pos + i;
            let (k, off) = (j / CHUNK, j % CHUNK);
            let take = (CHUNK - off).min(n - i);
            let (dl, dr) = (&mut ol[i..i + take], &mut or[i..i + take]);
            match self.chunks.get(k) {
                Some(Chunk::Mono(m)) if off < m.len() => {
                    let t = take.min(m.len() - off);
                    dl[..t].copy_from_slice(&m[off..off + t]);
                    dr[..t].copy_from_slice(&m[off..off + t]);
                    dl[t..].fill(0.0);
                    dr[t..].fill(0.0);
                }
                Some(Chunk::Stereo(l, r)) if off < l.len() => {
                    let t = take.min(l.len() - off);
                    dl[..t].copy_from_slice(&l[off..off + t]);
                    dr[..t].copy_from_slice(&r[off..off + t]);
                    dl[t..].fill(0.0);
                    dr[t..].fill(0.0);
                }
                _ => {
                    dl.fill(0.0);
                    dr.fill(0.0);
                }
            }
            i += take;
        }
    }
}

type Slot = Arc<Mutex<Option<Signal>>>;

/// The recordings of one render, to keep with `RenderCache::collect` once the graph is gone.
pub struct Taps(Vec<(String, String, u32, Slot)>);

/// Records the signal it passes through, unchanged. Hands it over when the graph is dropped.
struct Tap {
    cur: [Vec<f32>; 2],
    sig: Signal,
    out: Slot,
}

impl Tap {
    fn new(out: Slot) -> Tap {
        Tap { cur: [Vec::with_capacity(CHUNK), Vec::with_capacity(CHUNK)], sig: Signal::default(), out }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        if !self.cur[0].is_empty() {
            let [l, r] = std::mem::take(&mut self.cur);
            self.sig.push(&l, &r);
        }
        if let Ok(mut g) = self.out.lock() {
            *g = Some(std::mem::take(&mut self.sig));
        }
    }
}

impl Device for Tap {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "cache tap".into(), kind: DeviceKind::Effect, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![]
    }
    fn prepare(&mut self, _: f64, _: usize) {}
    fn process(&mut self, c: ProcessCtx<'_>) {
        let [ol, or] = c.output;
        let (il, ir) = (&c.input[0][..c.frames], &c.input[1][..c.frames]);
        ol.copy_from_slice(il);
        or.copy_from_slice(ir);
        let mut i = 0;
        while i < c.frames {
            let take = (CHUNK - self.cur[0].len()).min(c.frames - i);
            self.cur[0].extend_from_slice(&il[i..i + take]);
            self.cur[1].extend_from_slice(&ir[i..i + take]);
            i += take;
            if self.cur[0].len() == CHUNK {
                self.sig.push(&self.cur[0], &self.cur[1]);
                self.cur[0].clear();
                self.cur[1].clear();
            }
        }
    }
    fn reset(&mut self) {}
    fn param(&self, _: u32) -> f64 {
        0.0
    }
    fn set_param(&mut self, _: u32, _: f64) {}
    fn save_state(&self) -> Vec<u8> {
        vec![]
    }
    fn load_state(&mut self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// Plays a kept pre-fader signal, frame for frame from the render start, with the latency of
/// the node it stands in for. Past the end of the signal: silence (only frames after the output
/// range get there).
struct Replay {
    rec: Arc<Signal>,
    pos: usize,
    latency: u32,
}

impl Device for Replay {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "cache replay".into(), kind: DeviceKind::Effect, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![]
    }
    fn prepare(&mut self, _: f64, _: usize) {}
    fn latency(&self) -> u32 {
        self.latency
    }
    fn tail(&self) -> Tail {
        Tail::None
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let [ol, or] = c.output;
        self.rec.read(self.pos, &mut ol[..c.frames], &mut or[..c.frames]);
        self.pos += c.frames;
    }
    fn reset(&mut self) {}
    fn param(&self, _: u32) -> f64 {
        0.0
    }
    fn set_param(&mut self, _: u32, _: f64) {}
    fn save_state(&self) -> Vec<u8> {
        vec![]
    }
    fn load_state(&mut self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// The render that the keys are for.
#[derive(Clone, Debug)]
pub struct Window {
    pub first: i64,
    pub last: i64,
    /// render::window: pre-roll start, output start, end (frames).
    pub a0: i64,
    pub aout: i64,
    pub a1: i64,
    /// Where the engine starts (render::history_start).
    pub start: i64,
    pub sample_rate: f64,
    pub max_block: usize,
    pub solo: Vec<String>,
}

fn hex(h: Sha256) -> String {
    format!("{:x}", h.finalize())
}

/// Every node's key and output key for one render.
pub struct Keys {
    pub key: HashMap<String, String>,
    pub out: HashMap<String, String>,
}

/// The tempo changes and time signatures in the render key ("" for a steady song, so its keys
/// stay as they were).
fn tempo_marks_key(song: &Song) -> String {
    let mut s = String::new();
    for t in &song.tempos {
        s.push_str(&format!(" t{}={}{}", t.bar, t.bpm.v, if t.ramp { "r" } else { "" }));
    }
    for g in &song.sigs {
        s.push_str(&format!(" s{}={}/{}", g.bar, g.num, g.den));
    }
    // note text follows the signatures since this mark; renders cached before it laid every text
    // bar as 4 beats. Songs with no signatures keep their keys.
    if !song.sigs.is_empty() {
        s.push_str(" notes-follow-bars");
    }
    s
}

/// Work out the keys. `content(sample)`: the content key of a clip's sample.
pub fn keys(song: &Song, w: &Window, content: &mut dyn FnMut(&str) -> Result<String, String>) -> Result<Keys, String> {
    let global = format!(
        "v{CACHE_VERSION}|sr {}|block {}|bpm {:?}|tempo {}{}|key {:?}|bars {}|range {}-{}|win {} {} {} {}",
        w.sample_rate,
        w.max_block,
        song.info.bpm.map(|b| b.v),
        song.tempo(),
        tempo_marks_key(song),
        song.info.key,
        song.info.bars,
        w.first,
        w.last,
        w.a0,
        w.aout,
        w.a1,
        w.start
    );
    let muted = solo_mutes(song, &w.solo)?;
    let mut contents: HashMap<String, String> = HashMap::new();
    let mut ks = Keys { key: HashMap::new(), out: HashMap::new() };
    let mut busy: HashSet<String> = HashSet::new();
    for t in &song.tracks {
        key_of(song, &t.name, &global, &muted, &mut contents, content, &mut ks, &mut busy)?;
    }
    Ok(ks)
}

#[allow(clippy::too_many_arguments)]
fn key_of(
    song: &Song,
    name: &str,
    global: &str,
    muted: &HashSet<String>,
    contents: &mut HashMap<String, String>,
    content: &mut dyn FnMut(&str) -> Result<String, String>,
    ks: &mut Keys,
    busy: &mut HashSet<String>,
) -> Result<String, String> {
    if let Some(k) = ks.key.get(name) {
        return Ok(k.clone());
    }
    if !busy.insert(name.to_string()) {
        return Err(format!("track {name} feeds itself"));
    }
    let t = song.track(name)?.clone();
    let mut h = Sha256::new();
    h.update(global.as_bytes());
    h.update(format!("\n{}|{}|fx {:?}|sc {:?}\n", t.name, t.kind, t.fx, t.sidechain).as_bytes());
    if !t.frozen.is_empty() {
        let ck = content(&t.frozen)?;
        h.update(format!("frozen {ck}\n").as_bytes());
    }
    // a layer or an arpeggiator changes what the track plays (the keys of songs without them stay as they were)
    if !t.layer.is_empty() || !t.arp.is_empty() {
        h.update(format!("layer {:?} arp {:?}\n", t.layer, t.arp).as_bytes());
    }
    if t.kind == "track" {
        for l in song.tracks.iter().filter(|l| !l.mute && l.layer.iter().any(|k| k.get("track").and_then(|v| v.as_str()) == Some(t.name.as_str()))) {
            h.update(format!("layered by {} {:?}\n", l.name, l.layer).as_bytes());
            for c in song.clips.iter().filter(|c| c.track == l.name) {
                h.update(format!("layer clip {c:?}\n").as_bytes());
                h.update(song.clip_note_stamp(c).as_bytes());
            }
        }
    }
    if t.kind == "track" {
        for c in song.clips.iter().filter(|c| c.track == t.name) {
            h.update(format!("clip {c:?}\n").as_bytes());
            h.update(song.clip_note_stamp(c).as_bytes());
            if !c.mute {
                let ck = match contents.get(&c.sample) {
                    Some(k) => k.clone(),
                    None => {
                        let k = content(&c.sample)?;
                        contents.insert(c.sample.clone(), k.clone());
                        k
                    }
                };
                h.update(format!("sample {ck}\n").as_bytes());
            }
        }
    }
    for a in song.play_lanes().iter().filter(|a| a.track == t.name && a.fx.is_some()) {
        h.update(format!("auto {a:?}\n").as_bytes());
    }
    // the duck reads the key track's pre-fader signal
    if !t.sidechain.is_empty() {
        if let Some(from) = t.sc_from() {
            if song.has_track(&from) {
                let k = key_of(song, &from, global, muted, contents, content, ks, busy)?;
                h.update(format!("sc key {from} {k}{}\n", strip_tag(song, &from)).as_bytes());
            }
        }
    }
    // an effect or plugin keyed by another track
    let plugin_keys: Vec<String> = song.plugin_uses().into_iter().filter(|u| u.1 == t.name).filter_map(|u| song.plugins.get(&u.0).map(|p| p.key_from.clone())).filter(|k| !k.is_empty()).collect();
    for from in t.fx.iter().filter_map(|f| music_model::fx::key_of(f).map(|k| k.to_string())).chain(plugin_keys) {
        if song.has_track(&from) {
            let k = key_of(song, &from, global, muted, contents, content, ks, busy)?;
            h.update(format!("fx key {from} {k}{}\n", strip_tag(song, &from)).as_bytes());
        }
    }
    // a strip that plays a plugin's extra output
    if let Some((plugin, bus)) = t.output_source() {
        if let Some(src) = song.plugin_track(&plugin) {
            let k = key_of(song, &src, global, muted, contents, content, ks, busy)?;
            h.update(format!("output of {plugin} bus {bus} on {src} {k}\n").as_bytes());
        }
    }
    // inputs, in the engine's order: by source in song order; each edge is the source's faded
    // signal plus how it gets here (its main output, or a send and its level)
    for s in &song.tracks {
        let main = s.kind != "return" && s.group == t.name;
        let send = s.sends.get(&t.name);
        if main || send.is_some() {
            let o = out_of(song, &s.name, global, muted, contents, content, ks, busy)?;
            // a pre-fader send is marked; the keys of post-fader sends stay as they were
            let pre = if send.is_some() && s.pre_sends.contains(&t.name) { " pre" } else { "" };
            h.update(format!("in {} main {main} send {send:?}{pre} {o}\n", s.name).as_bytes());
        }
    }
    let k = hex(h);
    busy.remove(name);
    ks.key.insert(name.to_string(), k.clone());
    Ok(k)
}

#[allow(clippy::too_many_arguments)]
fn out_of(
    song: &Song,
    name: &str,
    global: &str,
    muted: &HashSet<String>,
    contents: &mut HashMap<String, String>,
    content: &mut dyn FnMut(&str) -> Result<String, String>,
    ks: &mut Keys,
    busy: &mut HashSet<String>,
) -> Result<String, String> {
    if let Some(k) = ks.out.get(name) {
        return Ok(k.clone());
    }
    let k = key_of(song, name, global, muted, contents, content, ks, busy)?;
    let t = song.track(name)?;
    let mut h = Sha256::new();
    h.update(k.as_bytes());
    h.update(format!("|vol {:?}|pan {:?}|mute {}\n", t.volume_db, t.pan, t.mute || muted.contains(name)).as_bytes());
    if t.polarity || t.stereo_sep.v != 0.0 {
        h.update(format!("|polarity {}|stereo {:?}\n", t.polarity, t.stereo_sep).as_bytes());
    }
    for a in song.play_lanes().iter().filter(|a| a.track == t.name && a.fx.is_none()) {
        h.update(format!("auto {a:?}\n").as_bytes());
    }
    let o = hex(h);
    ks.out.insert(name.to_string(), o.clone());
    Ok(o)
}

/// What a track's polarity and stereo separation add to the signal a key reads ("" when unused,
/// so the keys of songs without them stay as they were).
fn strip_tag(song: &Song, name: &str) -> String {
    let Ok(t) = song.track(name) else { return String::new() };
    let lanes: Vec<_> = song.play_lanes().into_iter().filter(|a| a.track == t.name && a.fx.is_none() && (a.param == "polarity" || a.param == "stereo_sep")).collect();
    if !t.polarity && t.stereo_sep.v == 0.0 && lanes.is_empty() {
        return String::new();
    }
    format!(" strip {} {:?} {lanes:?}", t.polarity, t.stereo_sep)
}

struct Entry {
    key: String,
    /// The node's latency from the timeline to its output (input and chain).
    latency: u32,
    rec: Arc<Signal>,
}

/// What one render did with the cache.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CacheUse {
    /// Nodes that ran their clips and effects.
    pub rendered: Vec<String>,
    /// Nodes that played their kept signal.
    pub replayed: Vec<String>,
}

/// The kept pre-fader signals, one per track, group and return (the last render of each).
#[derive(Default)]
pub struct RenderCache {
    entries: HashMap<String, Entry>,
}

/// A graph ready to render, and what to collect from it afterwards.
pub struct Prepared {
    pub graph: engine::Graph,
    taps: Taps,
    pub used: CacheUse,
}

impl RenderCache {
    pub fn new() -> RenderCache {
        RenderCache::default()
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Tracks with a kept signal.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Bytes of audio kept.
    pub fn bytes(&self) -> usize {
        self.entries.values().map(|e| e.rec.bytes()).sum()
    }

    /// Turn the mapped song into the graph to render: nodes with a kept signal under their key
    /// replay it; the others render and are recorded.
    pub fn prepare(&mut self, mapped: Mapped, keys: &Keys) -> Result<Prepared, String> {
        // a strip that plays a plugin's extra output, and the track that hosts the plugin, always
        // run: a replay would not run the plugin
        let live: HashSet<engine::NodeId> = mapped.spec.nodes.iter().filter_map(|n| n.bus_input.map(|b| [n.id, b.node])).flatten().collect();
        let Mapped { spec, nodes, .. } = mapped;
        let GraphSpec { sample_rate, max_block, tempo, nodes: specs, master } = spec;
        let name_of: HashMap<engine::NodeId, String> = nodes.iter().map(|(n, id)| (*id, n.clone())).collect();
        let replay: HashSet<engine::NodeId> = nodes
            .iter()
            .filter(|(n, id)| !live.contains(*id) && matches!((self.entries.get(*n), keys.key.get(*n)), (Some(e), Some(k)) if e.key == *k))
            .map(|(_, id)| *id)
            .collect();
        let mut used = CacheUse::default();
        let mut taps = vec![];
        let mut out_specs = Vec::with_capacity(specs.len());
        for (i, mut n) in specs.into_iter().enumerate() {
            // what feeds a replayed node is cut off from it
            if let Output::Node(to) = n.output {
                if replay.contains(&to) {
                    n.output = Output::None;
                }
            }
            if n.sends.iter().any(|s| replay.contains(&s.to)) {
                let mut map: Vec<Option<usize>> = vec![];
                let mut kept = vec![];
                for s in n.sends.drain(..) {
                    if replay.contains(&s.to) {
                        map.push(None);
                    } else {
                        map.push(Some(kept.len()));
                        kept.push(s);
                    }
                }
                n.sends = kept;
                n.automation = n
                    .automation
                    .into_iter()
                    .filter_map(|mut l| match l.target {
                        Target::Send(k) => map[k].map(|j| {
                            l.target = Target::Send(j);
                            l
                        }),
                        _ => Some(l),
                    })
                    .collect();
            }
            let Some(name) = name_of.get(&n.id).cloned() else {
                // the master
                out_specs.push(n);
                continue;
            };
            let dev_id = OWN_IDS + i as u64;
            if replay.contains(&n.id) {
                let e = &self.entries[&name];
                let mut r = NodeSpec::new(n.id.0, &n.name);
                r.volume_db = n.volume_db;
                r.pan = n.pan;
                r.mute = n.mute;
                r.polarity = n.polarity;
                r.stereo_sep = n.stereo_sep;
                r.output = n.output;
                r.sends = n.sends;
                r.automation = n.automation.into_iter().filter(|l| !matches!(l.target, Target::Param { .. })).collect();
                r.inserts = vec![DeviceSlot::new(dev_id, Replay { rec: e.rec.clone(), pos: 0, latency: e.latency })];
                used.replayed.push(name);
                out_specs.push(r);
            } else {
                let slot = Arc::new(Mutex::new(None));
                n.inserts.push(DeviceSlot::new(dev_id, Tap::new(slot.clone())));
                taps.push((name.clone(), keys.key.get(&name).cloned().unwrap_or_default(), n.id.0 as u32, slot));
                used.rendered.push(name);
                out_specs.push(n);
            }
        }
        let spec = GraphSpec { sample_rate, max_block, tempo, nodes: out_specs, master };
        let graph = build_fresh(spec).map_err(|e| format!("render: {e}"))?;
        // a replayed node must sit where the full render puts it
        for (n, id) in &nodes {
            if replay.contains(id) {
                let want = self.entries[n].latency;
                let got = graph.node_latency(*id).unwrap_or(u32::MAX);
                if got != want {
                    return Err(format!("render cache: {n} replays with latency {got}, kept with {want}"));
                }
            }
        }
        // the latency each recorded node has now
        let taps = taps
            .into_iter()
            .map(|(name, key, id, slot)| {
                let lat = graph.node_latency(engine::NodeId(id as u64)).unwrap_or(0);
                (name, key, lat, slot)
            })
            .collect();
        let taps = Taps(taps);
        Ok(Prepared { graph, taps, used })
    }

    /// After the render (the graph is gone): keep what the rendered nodes recorded.
    pub fn collect(&mut self, taps: Taps) -> Result<(), String> {
        for (name, key, latency, slot) in taps.0 {
            let rec = slot.lock().map_err(|_| "render cache: a recording was lost".to_string())?.take().ok_or_else(|| format!("render cache: no recording of {name}"))?;
            self.entries.insert(name, Entry { key, latency, rec: Arc::new(rec) });
        }
        Ok(())
    }

    /// Drop the kept signals of tracks no longer in the song.
    pub fn retain(&mut self, names: &HashSet<String>) {
        self.entries.retain(|k, _| names.contains(k));
    }
}

impl Prepared {
    pub fn into_parts(self) -> (engine::Graph, Taps, CacheUse) {
        (self.graph, self.taps, self.used)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_reads_back_bit_for_bit() {
        // silent, mono, stereo and -0.0 chunks, a short last chunk; read at odd offsets and sizes
        let n = 3 * CHUNK + 777;
        let l: Vec<f32> = (0..n).map(|i| if i < CHUNK { 0.0 } else if i == CHUNK + 5 { -0.0 } else { (i as f32 * 0.01).sin() }).collect();
        let r: Vec<f32> = (0..n).map(|i| if i < 2 * CHUNK { l[i] } else { l[i] * 0.5 }).collect();
        let mut s = Signal::default();
        for k in (0..n).step_by(CHUNK) {
            let e = (k + CHUNK).min(n);
            s.push(&l[k..e], &r[k..e]);
        }
        assert!(matches!(s.chunks[0], Chunk::Zero));
        assert!(matches!(s.chunks[1], Chunk::Mono(_)));
        assert!(matches!(s.chunks[2], Chunk::Stereo(..)));
        assert_eq!(s.bytes(), CHUNK * 4 + (CHUNK + 777) * 8);
        for (pos, len) in [(0, n + 100), (CHUNK - 3, 7), (2 * CHUNK + 100, CHUNK + 900), (n - 10, 37), (n + 5, 12)] {
            let (mut a, mut b) = (vec![1.0f32; len], vec![1.0f32; len]);
            s.read(pos, &mut a, &mut b);
            for i in 0..len {
                let (wl, wr) = if pos + i < n { (l[pos + i], r[pos + i]) } else { (0.0, 0.0) };
                assert_eq!((a[i].to_bits(), b[i].to_bits()), (wl.to_bits(), wr.to_bits()), "frame {}", pos + i);
            }
        }
    }
}