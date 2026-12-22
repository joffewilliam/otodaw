//! The live player's control side and the port the sound device's callback runs.
//!
//! `Player` owns the engine's control side. It maps the song onto a graph whenever the song or
//! its ready samples change and submits it; the engine switches to it at the next bar line at
//! least 100 ms ahead (at once while stopped), keeping every device whose settings didn't change
//! (`DeviceSlot::keep`). Faders, pans, mutes and solo change at once through `set_fader`, so they
//! don't wait for the bar. `Port` is the audio side: the engine's graph with the master stage on
//! the master node, plus the output meters.
//!
//! Everything the audio thread touches is lock-free: the engine's queues and relaxed atomics.

use super::master::{LiveMaster, CEILING, GAIN};
use super::samples::{Builder, MasterFound, Note, Ready};
use crate::loudness::Momentary;
use crate::mixer::Shared as UiShared;
use crossbeam_channel::Receiver;
use engine::graph::{DeviceId, DeviceSlot, NodeId};
use engine::{AudioSide, EngineConfig};
use indexmap::IndexMap;
use music_model::song::Song;
use serde_json::{json, Value};
use songrender::mapping::{map_song, solo_mutes, Ids, MapOptions};
use songrender::samples::{Built, SampleSource};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const SR: f64 = 48000.0;
/// The engine's internal block: 5.3 ms at 48 kHz.
pub const BLOCK: usize = 256;
/// The master stage's device on the master node. Song devices count up from 1.
pub const MASTER_DEV: DeviceId = DeviceId(u64::MAX - 1);
/// `master_stage` starts at this ceiling.
pub const CEILING_DB: f64 = -1.25;
/// While samples build, map again at most this often.
const REMAP_EVERY: Duration = Duration::from_millis(250);
/// Note ids of the keys the piano roll plays (`play_key`): above every clip note id.
const KEY_NOTE_ID: u32 = 0xFFFF_FF00;

/// The audio side: the engine's graph, then the output meters. Owned by the device callback.
pub struct Port {
    side: AudioSide,
    eng: Arc<engine::Shared>,
    ui: Arc<UiShared>,
    momentary: Momentary,
    /// The recording input's clock (crate::recording).
    rec: crate::recording::AudioHook,
}

impl Port {
    /// Fill interleaved stereo at 48 kHz. Never allocates, locks or waits.
    pub fn process(&mut self, out: &mut [f32]) {
        self.side.process_interleaved(out, 2);
        self.rec.after_block(&self.eng, out.len() / 2);
        let peak = out.iter().fold(0f32, |m, x| m.max(x.abs()));
        if peak.is_finite() && peak > 0.0 {
            self.ui.meters.master.fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
        if let Some(l) = self.momentary.push(out) {
            self.ui.meters.lufs.store((l as f32).to_bits(), Ordering::Relaxed);
        }
        let pos = self.eng.position.load(Ordering::Relaxed).max(0) as u64;
        self.ui.pos.store(pos, Ordering::Relaxed);
        self.ui.playing.store(self.eng.playing.load(Ordering::Relaxed), Ordering::Relaxed);
        let p = self.eng.pending_at.load(Ordering::Relaxed);
        self.ui.pending_at.store(if p < 0 { u64::MAX } else { p as u64 }, Ordering::Relaxed);
        self.ui.played.fetch_add((out.len() / 2) as u64, Ordering::Relaxed);
    }

    /// Planar version for tests and offline captures.
    pub fn process_planar(&mut self, l: &mut [f32], r: &mut [f32]) {
        self.side.process(l, r);
        self.rec.after_block(&self.eng, l.len());
    }

    /// The device's time from this callback to the speakers and its buffer in engine frames,
    /// for the recording latency.
    pub fn note_output(&self, callback_to_playback: Option<Duration>, frames: usize) {
        self.rec.note_output(callback_to_playback, frames);
    }
}

/// A submitted graph: its engine generation, the song version it plays, and whether every
/// sample it needs was in it.
#[derive(Clone, Debug)]
struct Sent {
    generation: u64,
    version: u64,
    complete: bool,
    /// When the song version was read, and when the graph went to the engine.
    read_at: Instant,
    sent_at: Instant,
    map_ms: f64,
}

/// What the mapping takes from the builder: only what is ready.
struct ReadySource<'a> {
    ready: &'a Ready,
    /// The tempo of the song being mapped: a sample asked for with the song at another tempo
    /// (a clip after a tempo change, `SampleSongs`) is the one built at that tempo.
    bpm: f64,
}

impl ReadySource<'_> {
    fn name(&self, song: &Song, name: &str) -> String {
        let b = song.tempo();
        super::samples::ready_name(name, (b != self.bpm).then_some(b))
    }
}

impl SampleSource for ReadySource<'_> {
    fn get(&mut self, song: &Song, name: &str) -> Result<Arc<Built>, String> {
        let n = self.name(song, name);
        self.ready.samples.get(&n).map(|s| s.built.clone()).ok_or_else(|| format!("sample {name} is not built yet"))
    }
    fn root(&mut self, song: &Song, name: &str) -> Result<Option<f64>, String> {
        let n = self.name(song, name);
        self.ready.samples.get(&n).and_then(|s| s.root).ok_or_else(|| format!("sample {name} is not built yet"))
    }
}

struct Inner {
    engine: engine::Engine,
    /// Jobs sent to the sample builder, counted (`Ready::passed`).
    seq: u64,
    /// A sound option playing in place of the song (docs/editor.md part 6, "Play"), and one
    /// waiting for its samples: until they are all built the graph plays on as it is, so a
    /// switch between options has no gap and never mixes two options.
    aud_on: Option<Arc<Song>>,
    aud_wait: Option<(Arc<Song>, u64)>,
    /// The window's loop from before the first option played, put back when it stops.
    aud_loop: Option<Option<(i64, i64)>>,
    /// `prebuild` calls for the open song, counted (`Ready::pre_taken`).
    pre_sent: u64,
    ids: Ids,
    /// Opened songs, counted (a sample build belongs to one).
    song_n: u64,
    path: Option<PathBuf>,
    song: Option<Arc<Song>>,
    version: u64,
    read_at: Instant,
    /// Track name -> node, from the last mapping.
    nodes: IndexMap<String, NodeId>,
    /// Track name -> its instrument device (a built-in or hosted plugin), from the last mapping.
    instruments: HashMap<String, DeviceId>,
    /// Keys the piano roll holds down: (device, key).
    keys_down: Vec<(DeviceId, u8)>,
    /// Built-in instrument values set on the playing device without the song (`preview_param`):
    /// (device, parameter). The song's value goes back on them when the song changes.
    previewed: Vec<(DeviceId, u32)>,
    sent: VecDeque<Sent>,
    /// The newest version playing, and the newest playing with all its samples.
    live_version: u64,
    complete_version: u64,
    needs_map: bool,
    last_map: Instant,
    solo: Vec<String>,
    /// Fader or pan values that replace the song's while a fader is dragged.
    over: HashMap<String, (Option<f64>, Option<f64>)>,
    /// A released drag holds until the song has the new value (or this time passes).
    over_until: Option<Instant>,
    over_song_version: u64,
    master_gain_db: f64,
    master_ceiling_db: f64,
    master_known: bool,
    /// Why the song's whole-song render found no master level (cleared when one is found).
    master_error: Option<String>,
    loop_range: Option<(i64, i64)>,
    take_transport: bool,
    error: String,
    events: Vec<String>,
    /// The metronome and the input monitor (crate::recording).
    rec: crate::recording::GraphParts,
}

/// The control side. Every method takes `&self`; it is shared by the editor's control thread
/// and the window's commands.
pub struct Player {
    inner: Mutex<Inner>,
    pub eng: Arc<engine::Shared>,
    pub ui: Arc<UiShared>,
    builder: Builder,
    notes: Receiver<Note>,
    /// Where the master levels found by renders are kept, per song file.
    cache: PathBuf,
    /// Hands the recording input's clock to the port.
    pub rec_hook: crate::recording::HookControl,
}

/// What the window's status line shows about the live engine.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Status {
    pub live_version: u64,
    pub complete_version: u64,
    pub settled: bool,
    pub samples_done: usize,
    pub samples_total: usize,
    pub building: String,
    /// Samples whose source file is missing.
    pub missing: Vec<String>,
    /// The last finished pass: samples it built (not read from the cache), and its seconds.
    pub last_built: usize,
    pub last_pass_s: f64,
    pub master_db: Option<f64>,
    /// Why no master level was found for this song (the last found level, or none, plays).
    pub master_error: Option<String>,
    pub latency: u64,
    pub error: String,
}

impl Player {
    /// Start the engine and the sample builder. `repo` is the code folder, `tools` the
    /// song model's tools folder; `cache` a folder for the master levels. The engine runs `threads` workers besides the audio thread.
    pub fn start(repo: &Path, tools: &Path, cache: &Path, threads: usize) -> Result<(Player, Port), String> {
        Player::start_with(repo, tools, cache, threads, None)
    }

    /// `start` with a hook the sample builder calls before each build (tests).
    pub fn start_with(repo: &Path, tools: &Path, cache: &Path, threads: usize, hook: Option<Arc<dyn super::samples::BuildHook>>) -> Result<(Player, Port), String> {
        let (engine, side) = engine::Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads });
        let eng = engine.shared.clone();
        let ui = Arc::new(UiShared::default());
        ui.pending_at.store(u64::MAX, Ordering::Relaxed);
        let (ntx, nrx) = crossbeam_channel::unbounded();
        let render_threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(4).saturating_sub(2).clamp(1, 4);
        let builder = Builder::start_with(repo.to_path_buf(), tools.to_path_buf(), render_threads, ntx, hook)?;
        let inner = Inner {
            engine,
            seq: 0,
            aud_on: None,
            aud_wait: None,
            aud_loop: None,
            pre_sent: 0,
            ids: Ids::new(),
            song_n: 0,
            path: None,
            song: None,
            version: 0,
            read_at: Instant::now(),
            nodes: IndexMap::new(),
            instruments: HashMap::new(),
            keys_down: vec![],
            previewed: vec![],
            sent: VecDeque::new(),
            live_version: 0,
            complete_version: 0,
            needs_map: false,
            last_map: Instant::now() - REMAP_EVERY,
            solo: vec![],
            over: HashMap::new(),
            over_until: None,
            over_song_version: 0,
            master_gain_db: 0.0,
            master_ceiling_db: CEILING_DB,
            master_known: false,
            master_error: None,
            loop_range: None,
            take_transport: false,
            error: String::new(),
            events: vec![],
            rec: Default::default(),
        };
        let (rec_hook, rec) = crate::recording::hook_pair();
        let port = Port { side, eng: eng.clone(), ui: ui.clone(), momentary: Momentary::new(SR as u32), rec };
        let _ = std::fs::create_dir_all(cache);
        Ok((Player { inner: Mutex::new(inner), eng, ui, builder, notes: nrx, cache: cache.to_path_buf(), rec_hook }, port))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap()
    }

    // ------------------------------------------------------------------ songs

    /// A song opened (or another one): stop, forget the last song's graph and samples, and start
    /// building this one's.
    pub fn open(&self, path: &Path, version: u64, song: Song) {
        let song = Arc::new(song);
        let mut s = self.lock();
        s.engine.stop();
        s.song_n += 1;
        s.aud_on = None;
        s.aud_wait = None;
        s.aud_loop = None;
        s.pre_sent = 0;
        s.ids = Ids::new();
        s.path = Some(path.to_path_buf());
        s.song = Some(song.clone());
        s.version = version;
        s.read_at = Instant::now();
        s.nodes.clear();
        s.instruments.clear();
        s.keys_down.clear();
        s.previewed.clear();
        s.sent.clear();
        s.live_version = 0;
        s.complete_version = 0;
        s.solo.clear();
        s.over.clear();
        s.over_until = None;
        s.error.clear();
        s.needs_map = true;
        // the level the last render found, until this song's render finds it again
        let (g, c, known) = match self.cached_master(path) {
            Some((g, c)) => (g, c, true),
            None => (0.0, CEILING_DB, false),
        };
        s.master_gain_db = g;
        s.master_ceiling_db = c;
        s.master_known = known;
        s.master_error = None;
        s.take_transport = false;
        s.loop_range = None;
        s.engine.set_loop(None);
        s.engine.seek(0);
        self.ui.loop_a.store(0, Ordering::Relaxed);
        self.ui.loop_b.store(0, Ordering::Relaxed);
        let n = s.song_n;
        // a graph with the song's tracks right away (no samples yet: silent clips), so meters,
        // faders and the transport work while samples build
        let _ = self.map_now(&mut s);
        s.seq += 1;
        let seq = s.seq;
        drop(s);
        let _ = self.builder.tx.send(super::samples::Job::Open { song: n, version, seq, data: song });
    }

    /// The song is closed: stop and play nothing.
    pub fn close(&self) {
        let mut s = self.lock();
        s.engine.stop();
        s.song_n += 1;
        s.aud_on = None;
        s.aud_wait = None;
        s.aud_loop = None;
        s.song = None;
        s.path = None;
        s.nodes.clear();
        s.instruments.clear();
        s.keys_down.clear();
        s.previewed.clear();
        s.sent.clear();
        s.needs_map = false;
        let mut empty = engine::GraphSpec::new(SR, BLOCK, engine::TempoMap::constant(SR, 120.0));
        empty.nodes.push(engine::NodeSpec::master());
        let _ = s.engine.submit(empty);
    }

    /// A new version of the open song (an edit, an agent's batch, a shell command). Faders,
    /// pans and mutes change at once; the rest plays from the next bar.
    pub fn song_changed(&self, version: u64, song: Song) {
        let song = Arc::new(song);
        let mut s = self.lock();
        if s.song.is_none() {
            return;
        }
        s.song = Some(song.clone());
        s.version = version;
        s.read_at = Instant::now();
        // a failed master render tries again on this version
        s.master_error = None;
        // a released fader drag has reached the song
        if s.over_until.is_some() {
            s.over.clear();
            s.over_until = None;
        }
        s.over_song_version = version;
        s.solo.retain(|n| song.has_track(n));
        if s.aud_on.is_some() || s.aud_wait.is_some() {
            // a sound option plays: the window asks for it again on the new song
            return;
        }
        self.apply_faders(&mut s);
        let _ = self.map_now(&mut s);
        self.restore_previews(&mut s);
        self.build(s, song);
    }

    /// Hand `song` to the sample builder as the next job.
    fn build(&self, mut s: std::sync::MutexGuard<'_, Inner>, song: Arc<Song>) -> u64 {
        s.seq += 1;
        let (n, version, seq) = (s.song_n, s.version, s.seq);
        drop(s);
        let _ = self.builder.tx.send(super::samples::Job::Song { song: n, version, seq, data: song });
        seq
    }

    // ------------------------------------------------------------------ sound options

    /// Play `song` (the open song with a sound option in it) in place of the song, looping
    /// frames a..b. It starts once its samples are built; until then what plays goes on, so a
    /// switch from another option is at a bar line with no gap. Starts the transport, at `a`
    /// when the playhead is outside the loop.
    pub fn audition(&self, song: Song, a: i64, b: i64) {
        let song = Arc::new(song);
        let mut s = self.lock();
        if s.song.is_none() {
            return;
        }
        if s.aud_loop.is_none() {
            s.aud_loop = Some(s.loop_range);
        }
        let r = (b > a).then_some((a, b));
        s.loop_range = r;
        s.engine.set_loop(r);
        self.ui.loop_a.store(a.max(0) as u64, Ordering::Relaxed);
        self.ui.loop_b.store(b.max(0) as u64, Ordering::Relaxed);
        let pos = self.ui.pos.load(Ordering::Relaxed) as i64;
        if pos < a || pos >= b {
            s.engine.seek(a);
            self.ui.pos.store(a.max(0) as u64, Ordering::Relaxed);
        }
        if !self.eng.playing.load(Ordering::Relaxed) {
            s.engine.play();
        }
        s.aud_wait = Some((song.clone(), s.seq + 1));
        self.build(s, song);
    }

    /// The options of the open offers to build in the background (docs/editor.md part 6): replaces
    /// the options wanted before, so an offer that is picked, dropped or offered again stops
    /// building what it no longer wants. Never blocks: the builder takes it after the song's own
    /// jobs, one sample at a time.
    /// -> the call's number, for `prebuild_settled`.
    pub fn prebuild(&self, want: Vec<super::samples::PreOffer>) -> u64 {
        let mut s = self.lock();
        s.pre_sent += 1;
        let (song, n) = (s.song_n, s.pre_sent);
        let _ = self.builder.tx.send(super::samples::Job::Prebuild { song, want });
        n
    }

    /// Whether the builder has taken prebuild call `n` and every option it wants is built or
    /// failed.
    pub fn prebuild_settled(&self, n: u64) -> bool {
        let song = self.lock().song_n;
        let r = self.builder.ready.lock().unwrap();
        r.song == song && r.pre_taken >= n && r.pre.iter().all(|e| matches!(e.2, super::samples::PreState::Ready | super::samples::PreState::Failed(_)))
    }

    /// How each wanted option's background build stands: (offer, option number, state).
    pub fn prebuild_states(&self) -> Vec<(String, i64, super::samples::PreState)> {
        let n = self.lock().song_n;
        let r = self.builder.ready.lock().unwrap();
        if r.song == n {
            r.pre.clone()
        } else {
            vec![]
        }
    }

    /// Stop the sound option: stop the transport, put the window's loop back and play the song
    /// as it is again.
    pub fn audition_stop(&self) {
        let mut s = self.lock();
        if s.aud_on.is_none() && s.aud_wait.is_none() {
            return;
        }
        s.engine.stop();
        s.aud_on = None;
        s.aud_wait = None;
        if let Some(r) = s.aud_loop.take() {
            s.loop_range = r;
            s.engine.set_loop(r);
            let (a, b) = r.unwrap_or((0, 0));
            self.ui.loop_a.store(a.max(0) as u64, Ordering::Relaxed);
            self.ui.loop_b.store(b.max(0) as u64, Ordering::Relaxed);
        }
        let Some(song) = s.song.clone() else { return };
        self.apply_faders(&mut s);
        let _ = self.map_now(&mut s);
        self.restore_previews(&mut s);
        self.build(s, song);
    }

    /// The sound option's state: None (the song plays), "waiting" (its samples build) or
    /// "playing".
    pub fn audition_state(&self) -> Option<&'static str> {
        let s = self.lock();
        if s.aud_wait.is_some() {
            Some("waiting")
        } else if s.aud_on.is_some() {
            Some("playing")
        } else {
            None
        }
    }

    /// What the graph plays: the sound option, else the song.
    fn playing(s: &Inner) -> Option<Arc<Song>> {
        s.aud_on.clone().or_else(|| s.song.clone())
    }

    /// Map the song and submit the graph. Errors leave the playing graph as it is.
    fn map_now(&self, s: &mut Inner) -> Result<(), String> {
        let Some(song) = Self::playing(s) else { return Ok(()) };
        let t0 = Instant::now();
        s.needs_map = false;
        s.last_map = t0;
        let guard = self.builder.ready.lock().unwrap();
        let empty = Ready::default();
        let ready: &Ready = if guard.song == s.song_n { &guard } else { &empty };
        // clips whose sample isn't built yet stay silent
        let mut play = music_model::pattern::flat(&song)?.into_owned();
        let mut silent = 0;
        let timing = song.timing();
        for c in play.clips.iter_mut() {
            let name = super::samples::clip_ready_name(&song, &timing, c);
            if !c.mute && !c.sample.is_empty() && ready.get(&name, c.is_note()).is_none() {
                c.mute = true;
                silent += 1;
            }
        }
        // a built-in instrument plays without the samples that aren't built yet; its device is
        // made again once they are (its slot key has the samples)
        for p in play.plugins.values_mut().filter(|p| p.is_builtin()) {
            let root = p.id == "builtin:sampler";
            for n in p.samples.iter_mut().filter(|n| !n.is_empty()) {
                if ready.get(n, root).is_none() {
                    n.clear();
                    silent += 1;
                }
            }
        }
        let complete = silent == 0 && ready.complete >= s.version;
        let solo: Vec<String> = s.solo.iter().filter(|n| play.has_track(n)).cloned().collect();
        let opts = MapOptions { sample_rate: SR, max_block: BLOCK, origin: 0, solo, offline: false };
        let Inner { engine, ids, .. } = s;
        let keep = |id: DeviceId| engine.has_device(id);
        let mapped = map_song(&play, ids, &mut ReadySource { ready, bpm: play.tempo() }, &opts, &keep);
        drop(guard);
        let mut mapped = match mapped {
            Ok(m) => m,
            Err(e) => {
                s.error = e.clone();
                s.events.push(format!("live: the song doesn't map: {e}"));
                return Err(e);
            }
        };
        // the master stage on the master node, kept from graph to graph
        let master = if s.engine.has_device(MASTER_DEV) {
            DeviceSlot::keep(MASTER_DEV.0)
        } else {
            DeviceSlot::new(MASTER_DEV.0, LiveMaster::new(s.master_gain_db, s.master_ceiling_db))
        };
        if let Some(m) = mapped.spec.nodes.iter_mut().find(|n| n.id == NodeId::MASTER) {
            m.inserts.push(master);
        }
        {
            let Inner { engine, rec, .. } = &mut *s;
            rec.add_nodes(&mut mapped.spec, &|id| engine.has_device(id));
        }
        let map_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let instruments: HashMap<String, DeviceId> = mapped
            .nodes
            .iter()
            .filter(|(name, _)| play.instrument(name).is_some())
            .filter_map(|(name, id)| {
                let n = mapped.spec.nodes.iter().find(|n| n.id == *id)?;
                n.instrument.as_ref().map(|i| (name.clone(), i.id))
            })
            .collect();
        if let Err(e) = s.engine.submit(mapped.spec) {
            s.error = e.0.clone();
            s.events.push(format!("live: the graph doesn't build: {}", e.0));
            return Err(e.0);
        }
        // changed values of kept built-in instruments, set on the playing device
        for (dev, id, v) in mapped.params {
            s.engine.set_param(dev, id, v);
        }
        s.error.clear();
        s.nodes = mapped.nodes;
        s.instruments = instruments;
        let generation = s.engine.generation();
        let sent = Sent { generation, version: s.version, complete, read_at: s.read_at, sent_at: Instant::now(), map_ms };
        s.events.push(format!(
            "live: v{} to the engine ({map_ms:.1} ms mapping, {:.1} ms building, {silent} clips wait for samples)",
            s.version,
            sent.sent_at.duration_since(t0).as_secs_f64() * 1000.0 - map_ms
        ));
        s.sent.push_back(sent);
        while s.sent.len() > 64 {
            s.sent.pop_front();
        }
        Ok(())
    }

    /// Set every node's fader from the song, the drag previews and solo, at once.
    fn apply_faders(&self, s: &mut Inner) {
        let Some(song) = Self::playing(s) else { return };
        let solo: Vec<String> = s.solo.iter().filter(|n| song.has_track(n)).cloned().collect();
        let out = solo_mutes(&song, &solo).unwrap_or_default();
        for t in &song.tracks {
            let Some(&id) = s.nodes.get(&t.name) else { continue };
            let (v, p) = s.over.get(&t.name).copied().unwrap_or((None, None));
            let vol = v.unwrap_or(t.volume_db.v) as f32;
            let pan = p.unwrap_or(t.pan.v) as f32;
            s.engine.set_fader(id, vol, pan, t.mute || out.contains(&t.name));
        }
    }

    // ------------------------------------------------------------------ the control loop

    /// Call often (the editor's control loop does, every 25 ms at most): frees what the audio
    /// side is done with, takes new samples and the master level, and maps again when needed.
    /// Returns what happened, for the event log.
    pub fn tick(&self) -> Vec<String> {
        let mut s = self.lock();
        s.engine.poll();
        if !s.take_transport && s.loop_range.is_none() && s.engine.playing() {
            if let Some(end) = s.song.as_deref().map(song_end) {
                // Leave the same effect tail as the offline render before parking the playhead.
                let tail = (songrender::render::TAIL_S * SR).round() as i64;
                if s.engine.position() >= end + tail {
                    s.engine.stop();
                    s.engine.seek(end);
                }
            }
        }
        // a playing plugin changed its latency: record it and build the graph again, keeping the
        // device, so the delay compensation lines it up as an offline render does
        for (dev, lat) in songrender::plugins::take_latency_changes() {
            if s.engine.device_latency(dev).is_some_and(|l| l != lat) && s.engine.set_device_latency(dev, lat) {
                s.events.push(format!("live: device {} latency now {lat} frames", dev.0));
                s.needs_map = true;
            }
        }
        // after the latency changes: both check the plugin devices, and the notes that check
        // finds show in this tick, not one tick late together with the next tick's
        for note in songrender::plugins::take_notes() {
            s.error = note.clone();
            s.events.push(format!("live: {note}"));
        }
        while let Ok(n) = self.notes.try_recv() {
            match n {
                Note::Samples => s.needs_map = true,
                Note::Master(m) => self.take_master(&mut s, m),
                Note::MasterFailed(song, why) if song == s.song_n => {
                    s.events.push(format!("live: master level: {why}"));
                    s.master_error = Some(why);
                }
                Note::MasterFailed(..) => {}
                Note::Error(e) => {
                    s.events.push(format!("live: {e}"));
                    s.error = e;
                }
            }
        }
        // a sound option whose samples are all built now plays (from the next bar line)
        if let Some((song, seq)) = s.aud_wait.clone() {
            let done = {
                let r = self.builder.ready.lock().unwrap();
                r.song == s.song_n && r.passed >= seq
            };
            if done {
                s.aud_on = Some(song);
                s.aud_wait = None;
                s.events.push("live: the sound option plays".into());
                self.apply_faders(&mut s);
                let _ = self.map_now(&mut s);
                self.restore_previews(&mut s);
            }
        }
        // while an option waits, the graph keeps the samples it has: no remap
        if s.needs_map && s.aud_wait.is_none() && s.last_map.elapsed() >= REMAP_EVERY {
            let _ = self.map_now(&mut s);
        }
        // which version plays now
        let live = self.eng.live_generation.load(Ordering::Relaxed);
        let mut switched = vec![];
        while let Some(f) = s.sent.front() {
            if f.generation > live {
                break;
            }
            let f = s.sent.pop_front().unwrap();
            switched.push(f);
        }
        for f in switched {
            s.live_version = s.live_version.max(f.version);
            if f.complete {
                s.complete_version = s.complete_version.max(f.version);
                self.ui.set_version.store(s.complete_version, Ordering::Relaxed);
            }
            let now = Instant::now();
            s.events.push(format!(
                "live: v{} plays{} ({:.0} ms after the song was read: {:.1} ms mapping, then {:.0} ms to the bar line)",
                f.version,
                if f.complete { "" } else { " (some samples still building)" },
                now.duration_since(f.read_at).as_secs_f64() * 1000.0,
                f.map_ms,
                now.duration_since(f.sent_at).as_secs_f64() * 1000.0
            ));
        }
        if let Some(t) = s.over_until {
            if Instant::now() >= t {
                s.over.clear();
                s.over_until = None;
                self.apply_faders(&mut s);
            }
        }
        std::mem::take(&mut s.events)
    }

    fn take_master(&self, s: &mut Inner, m: MasterFound) {
        if m.song != s.song_n {
            return;
        }
        s.events.push(format!("live: master {:+.2} dB, ceiling {:.2} dBTP (render of the whole song, {:.1} s)", m.gain_db, m.ceiling_db, m.seconds));
        s.master_gain_db = m.gain_db;
        s.master_ceiling_db = m.ceiling_db;
        s.master_known = true;
        s.master_error = None;
        s.engine.set_param(MASTER_DEV, CEILING, m.ceiling_db);
        s.engine.set_param(MASTER_DEV, GAIN, m.gain_db);
        if let Some(p) = s.path.clone() {
            self.store_master(&p, m.gain_db, m.ceiling_db);
        }
    }

    fn cache_file(&self) -> PathBuf {
        self.cache.join("master_levels.json")
    }

    fn cached_master(&self, song: &Path) -> Option<(f64, f64)> {
        let t = std::fs::read_to_string(self.cache_file()).ok()?;
        let v: Value = serde_json::from_str(&t).ok()?;
        let e = &v[song.to_string_lossy().as_ref()];
        // a level stored before the master gain had a limit can be far outside it
        Some((engine::loudness::limit_master_gain(e["gain_db"].as_f64()?), e["ceiling_db"].as_f64()?))
    }

    fn store_master(&self, song: &Path, gain_db: f64, ceiling_db: f64) {
        let f = self.cache_file();
        let mut v: Value = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}));
        v[song.to_string_lossy().as_ref()] = json!({ "gain_db": gain_db, "ceiling_db": ceiling_db });
        let tmp = f.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(&v).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &f);
        }
    }

    // ------------------------------------------------------------------ recording

    /// Run `f` on the engine's control side (the recorder seeks, loops, plays and stops it).
    pub fn with_engine<R>(&self, f: impl FnOnce(&mut engine::Engine) -> R) -> R {
        let mut s = self.lock();
        s.take_transport = true;
        f(&mut s.engine)
    }

    /// Put the metronome and the input monitor in the graph (`on`), with a new input's monitor
    /// ring when one opened. Maps again at once.
    pub fn set_record_parts(&self, on: bool, monitor_ring: Option<recording::ring::FrameConsumer>) {
        let mut s = self.lock();
        s.rec.on = on;
        if monitor_ring.is_some() {
            s.rec.monitor_ring = monitor_ring;
        }
        if !on {
            s.rec.monitor_ring = None;
            s.rec.has_monitor = false;
        }
        let _ = self.map_now(&mut s);
    }

    /// Play (or let go of) `key` on a track's instrument, as the piano roll's keyboard does:
    /// at the next block, stopped or playing. False when the track has no instrument device.
    pub fn play_key(&self, track: &str, key: u8, velocity: f32, on: bool) -> bool {
        use engine::device::Event;
        let mut s = self.lock();
        // the track's own instrument, or the children of a layer track with their ranges
        let targets: Vec<(DeviceId, Option<music_model::layer::Link>)> = match s.instruments.get(track).copied() {
            Some(d) => vec![(d, None)],
            None => layer_of(&s, track).into_iter().map(|(d, l)| (d, Some(l))).collect(),
        };
        if targets.is_empty() {
            return false;
        }
        let key = key.min(127);
        // ids above the clip notes' range, one per key
        let id = KEY_NOTE_ID + key as u32;
        let velocity = velocity.clamp(0.0, 1.0);
        for (dev, link) in targets {
            if on {
                let v = match &link {
                    Some(l) if !l.accepts(key, velocity) => continue,
                    Some(l) => l.velocity(velocity),
                    None => velocity,
                };
                if s.keys_down.contains(&(dev, key)) {
                    s.engine.send_event(dev, Event::NoteOff { offset: 0, key, channel: 0, id, velocity: 0.0 });
                } else {
                    s.keys_down.push((dev, key));
                }
                s.engine.send_event(dev, Event::NoteOn { offset: 0, key, velocity: v, channel: 0, id });
            } else {
                s.keys_down.retain(|k| *k != (dev, key));
                s.engine.send_event(dev, Event::NoteOff { offset: 0, key, channel: 0, id, velocity: 0.0 });
            }
        }
        true
    }

    /// Play a pitch bend, controller or pressure event on a track's instrument, as `play_key`
    /// plays a key (the track's own instrument, or every child of a layer track): at the next
    /// block, stopped or playing. False when the track has no instrument device.
    pub fn play_control(&self, track: &str, event: engine::device::Event) -> bool {
        let mut s = self.lock();
        let targets: Vec<DeviceId> = match s.instruments.get(track).copied() {
            Some(d) => vec![d],
            None => layer_of(&s, track).into_iter().map(|(d, _)| d).collect(),
        };
        for &dev in &targets {
            s.engine.send_event(dev, event);
        }
        !targets.is_empty()
    }

    /// Set parameter `id` of the track's built-in instrument on the playing device at once,
    /// without the song: a knob is heard while it is dragged. The value is clamped to the
    /// parameter's range (and to its whole steps, for one that takes steps). It holds until the
    /// song changes, which puts the song's value back (or the value the song now has). False
    /// when the track has no built-in instrument in the playing graph, the instrument has no
    /// parameter `id`, or the value is not a number.
    pub fn preview_param(&self, track: &str, id: u32, value: f64) -> bool {
        let mut s = self.lock();
        let Some(dev) = s.instruments.get(track).copied() else { return false };
        let Some(song) = Self::playing(&s) else { return false };
        let Some(kind) = song.instrument(track).filter(|p| p.is_builtin()).and_then(|p| music_model::builtin::kind_of(&p.id)) else { return false };
        let Some(v) = music_model::builtin::params(kind).iter().find(|q| q.id == id).and_then(|q| clamp_param(q, value)) else { return false };
        s.engine.set_param(dev, id, v);
        if !s.previewed.contains(&(dev, id)) {
            s.previewed.push((dev, id));
        }
        true
    }

    /// The song changed (or the sound option did): every value `preview_param` set goes back to
    /// the value the playing song has. Call after `map_now`, so a value the song now sets
    /// differently is sent once more (the same value), never the old one.
    fn restore_previews(&self, s: &mut Inner) {
        if s.previewed.is_empty() {
            return;
        }
        let Some(song) = Self::playing(s) else {
            s.previewed.clear();
            return;
        };
        for (dev, id) in std::mem::take(&mut s.previewed) {
            // the device's track in the graph now; a device that is gone needs nothing
            let Some(track) = s.instruments.iter().find(|(_, d)| **d == dev).map(|(t, _)| t.clone()) else { continue };
            let Some(p) = song.instrument(&track).filter(|p| p.is_builtin()) else { continue };
            if let Some((_, v)) = music_model::builtin::values(p).into_iter().find(|x| x.0 == id) {
                s.engine.set_param(dev, id, v);
            }
        }
    }

    /// The instruments a layer track plays in the playing graph, with the range each takes
    /// (empty: the track is not a layer).
    pub fn layer_devices(&self, track: &str) -> Vec<(DeviceId, music_model::layer::Link)> {
        layer_of(&self.lock(), track)
    }

    /// The instrument device of a track in the playing graph (None: the track plays samples, or
    /// is not in the graph).
    pub fn instrument_device(&self, track: &str) -> Option<DeviceId> {
        self.lock().instruments.get(track).copied()
    }

    /// Play a live event on a device (MIDI thru). It sounds at the start of the next block.
    pub fn send_event(&self, device: DeviceId, event: engine::Event) {
        self.lock().engine.send_event(device, event);
    }

    /// The engine's audible position, in frames.
    pub fn position(&self) -> i64 {
        self.lock().engine.position()
    }

    /// The metronome joins the graph for a take that has no sound input (a MIDI take), or goes
    /// again (`on` false) unless a sound input keeps it. Maps again at once.
    pub fn set_take_click(&self, on: bool) {
        let mut s = self.lock();
        if s.rec.take_click == on {
            return;
        }
        s.rec.take_click = on;
        let _ = self.map_now(&mut s);
    }

    /// The click for a take, audio or MIDI: with the metronome on it clicks all through; off,
    /// only the count-in clicks (nothing without a count-in).
    pub fn click_for_take(&self, metronome: bool, count_in_bars: u32) {
        use ::recording::metronome::{PARAM_COUNT_IN_ONLY, PARAM_ON};
        self.set_device_param(crate::recording::METRO_DEV, PARAM_COUNT_IN_ONLY, if metronome { 0.0 } else { 1.0 });
        self.set_device_param(crate::recording::METRO_DEV, PARAM_ON, if metronome || count_in_bars > 0 { 1.0 } else { 0.0 });
    }

    /// The click as the panel's metronome switch has it, after a take.
    pub fn click_after_take(&self, metronome: bool) {
        use ::recording::metronome::{PARAM_COUNT_IN_ONLY, PARAM_ON};
        self.set_device_param(crate::recording::METRO_DEV, PARAM_COUNT_IN_ONLY, 0.0);
        self.set_device_param(crate::recording::METRO_DEV, PARAM_ON, if metronome { 1.0 } else { 0.0 });
    }

    /// Set a metronome or monitor parameter.
    pub fn set_device_param(&self, device: DeviceId, param: u32, value: f64) {
        let mut s = self.lock();
        if device == crate::recording::METRO_DEV {
            s.rec.note_metro_param(param, value);
        }
        s.engine.set_param(device, param, value);
    }

    /// The song's loop as the window set it (the recorder changes the engine's for a take).
    pub fn song_loop(&self) -> Option<(i64, i64)> {
        self.lock().loop_range
    }

    /// Give the engine the window's loop again after a take.
    pub fn restore_loop(&self) {
        let mut s = self.lock();
        s.take_transport = false;
        let r = s.loop_range;
        s.engine.set_loop(r);
    }

    // ------------------------------------------------------------------ transport

    pub fn toggle(&self) {
        let mut s = self.lock();
        if self.eng.playing.load(Ordering::Relaxed) {
            s.engine.stop();
        } else {
            start_playback(&mut s);
        }
    }

    pub fn play(&self) {
        start_playback(&mut self.lock());
    }

    pub fn stop(&self) {
        self.lock().engine.stop();
    }

    pub fn seek(&self, frame: u64) {
        let mut s = self.lock();
        s.engine.seek(frame as i64);
        self.ui.pos.store(frame, Ordering::Relaxed);
    }

    /// Loop frames a..b (b exclusive); an empty range plays on without a loop.
    pub fn set_loop(&self, a: u64, b: u64) {
        let mut s = self.lock();
        let r = (b > a).then_some((a as i64, b as i64));
        s.loop_range = r;
        s.engine.set_loop(r);
        self.ui.loop_a.store(a, Ordering::Relaxed);
        self.ui.loop_b.store(b, Ordering::Relaxed);
    }

    /// Output gain after the master stage, for listening tests (−30 dB keeps a test quiet).
    pub fn set_output_gain(&self, db: f32) {
        self.lock().engine.set_master_gain(db);
    }

    // ------------------------------------------------------------------ the mixer view

    /// Solo these tracks (any track, group or return; empty: no solo). Heard at once.
    pub fn set_solo(&self, names: Vec<String>) {
        let mut s = self.lock();
        s.solo = names;
        self.apply_faders(&mut s);
        // the next graph carries the same mutes
        s.needs_map = true;
    }

    /// Hear a fader or pan drag before it is in the song.
    pub fn set_preview(&self, name: &str, volume_db: Option<f64>, pan: Option<f64>) {
        let mut s = self.lock();
        s.over.insert(name.to_string(), (volume_db, pan));
        s.over_until = None;
        self.apply_faders(&mut s);
    }

    /// The drag ended: its value holds until the song has it (the window sends the command
    /// first), or for a second if no command comes.
    pub fn clear_preview(&self) {
        let mut s = self.lock();
        if s.over.is_empty() {
            return;
        }
        s.over_until = Some(Instant::now() + Duration::from_secs(1));
    }

    /// Peaks since the last call: every track, group and return after its fader, the master
    /// after the master stage, and the master's momentary loudness (null while silent).
    pub fn levels(&self) -> Value {
        let s = self.lock();
        let peaks: HashMap<NodeId, f32> = s.engine.take_peaks().into_iter().collect();
        let outs: serde_json::Map<String, Value> = s.nodes.iter().map(|(n, id)| (n.clone(), json!(peaks.get(id).copied().unwrap_or(0.0)))).collect();
        let m = self.ui.meters.take();
        json!({ "set": s.live_version, "outputs": outs, "master": m.master, "lufs": m.lufs })
    }

    pub fn status(&self) -> Status {
        let s = self.lock();
        let r = self.builder.ready.lock().unwrap();
        let mine = r.song == s.song_n;
        Status {
            live_version: s.live_version,
            complete_version: s.complete_version,
            settled: s.engine.settled() && !s.needs_map,
            samples_done: if mine { r.done } else { 0 },
            samples_total: if mine { r.total } else { 0 },
            building: if mine { r.building.clone() } else { String::new() },
            missing: if mine { r.missing.clone() } else { vec![] },
            last_built: if mine { r.last_built } else { 0 },
            last_pass_s: if mine { r.last_pass_s } else { 0.0 },
            master_db: s.master_known.then_some(s.master_gain_db),
            master_error: s.master_error.clone(),
            latency: self.eng.live_latency.load(Ordering::Relaxed),
            error: s.error.clone(),
        }
    }

    /// The song version the newest graph was mapped from, and whether a graph waits to switch in.
    pub fn version(&self) -> u64 {
        self.lock().version
    }

    pub fn node_ids(&self) -> IndexMap<String, NodeId> {
        self.lock().nodes.clone()
    }

    /// The built sample files for the waveforms, when they changed since the last call.
    pub fn take_files(&self, seen: &mut u64) -> Option<Vec<crate::peaks::SampleFile>> {
        let s = self.lock();
        let r = self.builder.ready.lock().unwrap();
        if r.song != s.song_n || r.files_n == *seen {
            return None;
        }
        *seen = r.files_n;
        Some(r.files.iter().map(|(n, (f, e))| crate::peaks::SampleFile { name: n.clone(), file: Some(f.clone()), source: None, edits: *e }).collect())
    }

    pub fn master_settings(&self) -> (f64, f64, bool) {
        let s = self.lock();
        (s.master_gain_db, s.master_ceiling_db, s.master_known)
    }
}

fn start_playback(s: &mut Inner) {
    s.take_transport = false;
    if s.loop_range.is_none() && s.song.as_deref().is_some_and(|song| s.engine.position() >= song_end(song)) {
        s.engine.seek(0);
    }
    s.engine.play();
}

/// The frame after the song's last bar.
pub fn song_end(song: &Song) -> i64 {
    if song.need_tempo().is_err() {
        return (SR * 60.0) as i64;
    }
    (song.bar_time((song.info.bars + 1) as f64) * SR).round() as i64
}

/// `value` inside the range of parameter `q`, on a whole step for a parameter that takes steps;
/// None when it is not a number.
pub fn clamp_param(q: &music_model::seams::PluginParamDesc, value: f64) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let (lo, hi) = (q.min.min(q.max), q.max.max(q.min));
    let v = value.clamp(lo, hi);
    if q.steps > 0 && hi > lo {
        let step = (hi - lo) / q.steps as f64;
        return Some((lo + ((v - lo) / step).round() * step).clamp(lo, hi));
    }
    Some(v)
}

/// The children of a layer track that have an instrument in the playing graph.
fn layer_of(s: &Inner, track: &str) -> Vec<(DeviceId, music_model::layer::Link)> {
    let Some(song) = s.song.as_ref() else { return vec![] };
    let Ok(t) = song.track(track) else { return vec![] };
    let Ok(links) = music_model::layer::links(t) else { return vec![] };
    links.into_iter().filter_map(|l| s.instruments.get(&l.track).copied().map(|d| (d, l))).collect()
}

#[cfg(test)]
mod tests {
    use super::clamp_param;
    use music_model::seams::PluginParamDesc;

    fn param(min: f64, max: f64, steps: u32) -> PluginParamDesc {
        PluginParamDesc { id: 0, name: "p".into(), unit: String::new(), min, max, default: min, steps, read_only: false, group: String::new() }
    }

    #[test]
    fn a_previewed_value_is_kept_inside_the_range() {
        let gain = param(-60.0, 12.0, 0);
        assert_eq!(clamp_param(&gain, -12.5), Some(-12.5));
        assert_eq!(clamp_param(&gain, 100.0), Some(12.0));
        assert_eq!(clamp_param(&gain, -1000.0), Some(-60.0));
        assert_eq!(clamp_param(&gain, f64::NAN), None);
        assert_eq!(clamp_param(&gain, f64::INFINITY), None);
    }

    #[test]
    fn a_value_with_steps_goes_to_the_nearest_step() {
        // five choices, 0..4
        let table = param(0.0, 4.0, 4);
        assert_eq!(clamp_param(&table, 2.4), Some(2.0));
        assert_eq!(clamp_param(&table, 2.6), Some(3.0));
        assert_eq!(clamp_param(&table, 9.0), Some(4.0));
        // a switch
        let switch = param(0.0, 1.0, 1);
        assert_eq!(clamp_param(&switch, 0.7), Some(1.0));
        assert_eq!(clamp_param(&switch, -3.0), Some(0.0));
    }
}
