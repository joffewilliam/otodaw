//! Audio recording in the app (docs/recording.md, "In the app"): the input, the take session and
//! the song commands that place a take. The `recording` crate does the work on the audio and
//! writer threads; this module ties it to the live player.
//!
//! - `AudioHook` runs in the output callback, after the engine fills a block (`Port::process`):
//!   it ticks the input's `OutputSync` and notes the output latency. No allocation, no lock.
//! - `HookControl` hands the hook a new input's `OutputSync` (or takes it away) through a
//!   lock-free queue; the old one comes back to the control side to be dropped there.
//! - `GraphParts` puts the metronome and the input monitor on nodes of their own in the live
//!   graph (`Player::map_now` calls `add_nodes`).
//! - `Controller` runs one take session at a time on the control side: start, stop, cancel and
//!   `poll`. A session changes nothing in the song until it ends; then `Event::Finished` carries
//!   the takes, and `take_lines` makes the commands that add them as clips in one batch (one
//!   undo step per command). A cancelled or failed session deletes its files.

use music_model::changes::{Change, ChangesLog};
use music_model::timing::Timing;
use ::engine::{Device, DeviceId, DeviceSlot, Engine, GraphSpec, NodeSpec, Shared, TempoMap};
use recording::input::InputStats;
use recording::ring::FrameConsumer;
use recording::stream::{InputOptions, InputStream};
use recording::{ChannelMap, InputMonitor, LatencyState, Metronome, OutputSync, RecordPlan, Recorder, RecorderEvent, SyncReader, Take, WavFormat};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use recording::metronome::{PARAM_COUNT_IN_ONLY, PARAM_LEVEL as METRO_LEVEL, PARAM_ON as METRO_ON};
pub use recording::monitor::{PARAM_LEVEL as MONITOR_LEVEL, PARAM_MONITOR};
pub use ::engine::TempoMap as Tempo;

/// The metronome and the input monitor in the live graph (song devices count up from 1, the
/// master stage is `u64::MAX - 1`).
pub const METRO_DEV: DeviceId = DeviceId(u64::MAX - 2);
pub const MONITOR_DEV: DeviceId = DeviceId(u64::MAX - 3);
const METRO_NODE: u64 = u64::MAX - 20;
const MONITOR_NODE: u64 = u64::MAX - 21;

/// The input has sent nothing for this long: it is gone.
pub const STALL: Duration = Duration::from_millis(1000);
/// A session that has ended waits this long for its files.
const WRITE_WAIT: Duration = Duration::from_secs(10);
/// The monitor's delay and drift window, in frames (docs/recording.md, step 3).
const MONITOR_PRIME: usize = 512;
const MONITOR_WINDOW: usize = 2048;

// ------------------------------------------------------------------ the output callback's part

/// What the output callback ticks: the input's clock pair and its latency state.
pub struct HookItem {
    pub sync: OutputSync,
    pub latency: Arc<LatencyState>,
}

/// The output callback's side. Owned by `Port`.
pub struct AudioHook {
    rx: rtrb::Consumer<(usize, Option<HookItem>)>,
    back: rtrb::Producer<HookItem>,
    /// Slot 0: the audio input's clock. Slot 1: the MIDI input's clock (crate::midi).
    cur: [Option<HookItem>; 2],
}

/// The control side of the hook.
pub struct HookControl {
    tx: Mutex<rtrb::Producer<(usize, Option<HookItem>)>>,
    back: Mutex<rtrb::Consumer<HookItem>>,
}

pub fn hook_pair() -> (HookControl, AudioHook) {
    let (tx, rx) = rtrb::RingBuffer::new(8);
    let (btx, brx) = rtrb::RingBuffer::new(16);
    (HookControl { tx: Mutex::new(tx), back: Mutex::new(brx) }, AudioHook { rx, back: btx, cur: [None, None] })
}

impl AudioHook {
    /// After the engine filled `frames` frames. Never allocates, frees, locks or waits.
    pub fn after_block(&mut self, shared: &Shared, frames: usize) {
        while let Ok((slot, m)) = self.rx.pop() {
            let slot = slot.min(1);
            if let Some(old) = self.cur[slot].take() {
                if let Err(rtrb::PushError::Full(old)) = self.back.push(old) {
                    // the control side drains the queue before each change, so this does not
                    // happen; if it did, leaking beats freeing on the audio thread
                    std::mem::forget(old);
                }
            }
            self.cur[slot] = m;
        }
        for c in self.cur.iter_mut().flatten() {
            c.sync.tick(shared, frames);
        }
    }

    /// The device's time from this callback to the speakers, and the buffer in engine frames.
    pub fn note_output(&self, callback_to_playback: Option<Duration>, frames: usize) {
        for c in self.cur.iter().flatten() {
            c.latency.note_output_callback(callback_to_playback, frames);
        }
    }
}

impl HookControl {
    /// Give the callback a new input's clock pair (None: no input).
    pub fn set(&self, item: Option<HookItem>) {
        self.set_slot(0, item);
    }

    /// Give the callback the MIDI input's clock pair (None: no MIDI clock).
    pub fn set_midi(&self, item: Option<HookItem>) {
        self.set_slot(1, item);
    }

    fn set_slot(&self, slot: usize, item: Option<HookItem>) {
        {
            let mut b = self.back.lock().unwrap();
            while b.pop().is_ok() {}
        }
        let _ = self.tx.lock().unwrap().push((slot, item));
    }

    /// Drop what the callback handed back.
    pub fn collect(&self) {
        let mut b = self.back.lock().unwrap();
        while b.pop().is_ok() {}
    }
}

// ------------------------------------------------------------------ the graph's part

/// The metronome and the monitor in the live graph. Off: the graph has neither.
#[derive(Default)]
pub struct GraphParts {
    pub on: bool,
    /// A MIDI take runs without a sound input: the graph has the metronome alone.
    pub take_click: bool,
    /// A new input's monitor ring, put on a new monitor device at the next mapping.
    pub monitor_ring: Option<FrameConsumer>,
    pub has_monitor: bool,
    /// The tempo map the metronome device was made with.
    metro_tempo: Option<TempoMap>,
    /// The metronome's settings so far. A tempo change makes a new device, which gets these.
    metro_params: Vec<(u32, f64)>,
}

impl GraphParts {
    /// Remember a metronome setting for the next new device.
    pub fn note_metro_param(&mut self, param: u32, value: f64) {
        self.metro_params.retain(|(p, _)| *p != param);
        self.metro_params.push((param, value));
    }

    fn new_metronome(&self, tempo: TempoMap) -> Metronome {
        let mut m = Metronome::new(tempo);
        for (p, v) in &self.metro_params {
            m.set_param(*p, *v);
        }
        m
    }

    /// Add the nodes to a mapped graph. `has` says which devices the engine has now.
    pub fn add_nodes(&mut self, spec: &mut GraphSpec, has: &dyn Fn(DeviceId) -> bool) {
        if !self.on && !self.take_click {
            return;
        }
        let mut c = NodeSpec::new(METRO_NODE, "metronome");
        let keep = has(METRO_DEV) && self.metro_tempo.as_ref() == Some(&spec.tempo);
        c.instrument = Some(if keep {
            DeviceSlot::keep(METRO_DEV.0)
        } else {
            self.metro_tempo = Some(spec.tempo.clone());
            DeviceSlot::new(METRO_DEV.0, self.new_metronome(spec.tempo.clone()))
        });
        spec.nodes.push(c);
        if !self.on {
            return;
        }
        if let Some(ring) = self.monitor_ring.take() {
            let mut m = NodeSpec::new(MONITOR_NODE, "input monitor");
            m.instrument = Some(DeviceSlot::new(MONITOR_DEV.0, InputMonitor::new(ring, MONITOR_PRIME, MONITOR_WINDOW)));
            spec.nodes.push(m);
            self.has_monitor = true;
        } else if self.has_monitor && has(MONITOR_DEV) {
            let mut m = NodeSpec::new(MONITOR_NODE, "input monitor");
            m.instrument = Some(DeviceSlot::keep(MONITOR_DEV.0));
            spec.nodes.push(m);
        }
    }
}

// ------------------------------------------------------------------ the input

/// One input device the panel offers.
#[derive(Clone, Debug, serde::Serialize, PartialEq)]
pub struct InputDevice {
    pub name: String,
    pub default: bool,
    pub channels: u16,
    pub rate: u32,
}

pub fn input_devices() -> Result<Vec<InputDevice>, String> {
    match test_input_mode().as_deref() {
        Some("none") => return Ok(vec![]),
        Some(_) => return Ok(vec![InputDevice { name: "Test input".into(), default: true, channels: 2, rate: 48000 }]),
        None => {}
    }
    let mut v: Vec<InputDevice> = recording::stream::list_input_devices()?
        .into_iter()
        .map(|d| InputDevice { name: d.name, default: d.is_default, channels: d.max_channels, rate: d.default_rate })
        .collect();
    v.sort_by(|a, b| b.default.cmp(&a.default).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    v.dedup_by(|a, b| a.name == b.name);
    Ok(v)
}

/// What the controller needs from an open input: the real device (`open_input`) or the
/// simulated one in tests.
pub struct InputParts {
    pub capture: FrameConsumer,
    pub reader: SyncReader,
    pub latency: Arc<LatencyState>,
    pub received: Arc<AtomicU64>,
    pub stats: Arc<InputStats>,
    pub device: String,
    pub device_rate: u32,
    pub channels: ChannelMap,
    /// Keeps the device open. None for a simulated input.
    pub stream: Option<Box<dyn Send>>,
}

/// Open an input device. Returns the parts for the controller, the monitor ring for the graph
/// and the clock pair for the output callback.
pub fn open_input(device: Option<String>, channels: ChannelMap, engine_rate: u32, engine_block: usize) -> Result<(InputParts, FrameConsumer, HookItem), String> {
    if let Some(mode) = test_input_mode() {
        return open_test_input(&mode, channels, engine_rate, engine_block);
    }
    let latency = LatencyState::new(engine_rate as f64);
    let mut opts = InputOptions::new(engine_rate);
    opts.device = device;
    opts.channels = channels;
    let mut s = InputStream::open(&opts, latency.clone()).map_err(input_error)?;
    let (sync, reader) = s.sync(engine_block);
    let capture = s.capture.take().ok_or("The input has no capture ring.")?;
    let monitor = s.monitor.take().ok_or("The input has no monitor ring.")?;
    let parts = InputParts {
        capture,
        reader,
        latency: latency.clone(),
        received: s.received.clone(),
        stats: s.stats.clone(),
        device: s.info.device.clone(),
        device_rate: s.info.device_rate,
        channels,
        stream: Some(Box::new(s)),
    };
    Ok((parts, monitor, HookItem { sync, latency }))
}

/// A device error in words the panel shows. The device's own text goes to the log.
fn input_error(e: String) -> String {
    let l = e.to_lowercase();
    if l.contains("no sound input") {
        "No microphone found.".to_string()
    } else if l.contains("access") || l.contains("denied") || l.contains("0x80070005") {
        eprintln!("recording: input refused: {e}");
        "Windows blocked the microphone. Allow it in Windows privacy settings.".to_string()
    } else {
        eprintln!("recording: input failed: {e}");
        "The input didn't open. Pick another one.".to_string()
    }
}

/// `MUSIC_EDITOR_TEST_INPUT`: a stand-in for the sound device, so the app's checks need no
/// microphone. `tone` sends a steady voice-like tone, `stall` sends it for 1.5 s and then
/// nothing, `none` has no device, `denied` refuses like a device Windows has blocked.
fn test_input_mode() -> Option<String> {
    std::env::var("MUSIC_EDITOR_TEST_INPUT").ok().filter(|s| !s.is_empty())
}

/// The test input's thread; it ends when the input closes.
struct TestInput {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for TestInput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn open_test_input(mode: &str, channels: ChannelMap, rate: u32, block: usize) -> Result<(InputParts, FrameConsumer, HookItem), String> {
    match mode {
        "none" => return Err(input_error("no sound input".into())),
        "denied" => return Err(input_error("Access is denied. (0x80070005)".into())),
        _ => {}
    }
    let (capture_in, capture, _) = recording::ring::frame_ring(rate as usize * 20);
    let (monitor_in, monitor, _) = recording::ring::frame_ring(rate as usize);
    let mut proc = recording::InputProcessor::new(rate, rate, 2, channels, capture_in, monitor_in)?;
    let received = proc.received();
    let stats = proc.stats();
    let (sync, reader) = recording::sync_channel(received.clone(), 1 << 16, block);
    let latency = LatencyState::new(rate as f64);
    let stop = Arc::new(AtomicBool::new(false));
    let until = (mode == "stall").then(|| Instant::now() + Duration::from_millis(1500));
    let quit = stop.clone();
    let thread = std::thread::Builder::new()
        .name("test input".into())
        .spawn(move || {
            const FRAMES: usize = 480;
            let mut data = vec![0f32; FRAMES * 2];
            let (mut phase, step) = (0f64, 220.0 / rate as f64);
            let mut due = Instant::now();
            while !quit.load(Ordering::Acquire) {
                if until.is_none_or(|t| Instant::now() < t) {
                    for f in data.chunks_exact_mut(2) {
                        let v = (1..=8).map(|k| (std::f64::consts::TAU * phase * k as f64).sin() / k as f64).sum::<f64>() as f32 * 0.1;
                        phase = (phase + step).fract();
                        f[0] = v;
                        f[1] = v;
                    }
                    proc.process(&data);
                }
                due += Duration::from_secs_f64(FRAMES as f64 / rate as f64);
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
            }
        })
        .map_err(|e| e.to_string())?;
    let parts = InputParts {
        capture,
        reader,
        latency: latency.clone(),
        received,
        stats,
        device: "Test input".into(),
        device_rate: rate,
        channels,
        stream: Some(Box::new(TestInput { stop, thread: Some(thread) })),
    };
    Ok((parts, monitor, HookItem { sync, latency }))
}

// ------------------------------------------------------------------ the controller

/// What to record. Frames are on the audible timeline (bar 1 starts at 0).
#[derive(Clone, Debug)]
pub struct Request {
    pub track: String,
    /// Where the take files go (the project's samples folder).
    pub folder: PathBuf,
    pub tempo: TempoMap,
    pub play_from: i64,
    pub punch: Option<(i64, i64)>,
    pub loop_range: Option<(i64, i64)>,
    pub count_in_bars: u32,
    /// The metronome device, for the count-in end.
    pub metronome: Option<DeviceId>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    TakeStarted { frame: i64 },
    /// A take's file is complete (one per loop pass).
    TakeDone(Take),
    /// The session ended; add these takes to the song.
    Finished { track: String, takes: Vec<Take> },
    /// The session was cancelled; its files are deleted.
    Canceled,
    /// The session failed; its files are deleted.
    Failed(String),
    /// The input stopped sending sound while nothing recorded.
    InputLost(String),
}

/// What the panel shows.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Status {
    pub input: Option<String>,
    pub input_rate: u32,
    pub recording: bool,
    pub track: String,
    pub takes: usize,
    /// The latency the next take uses, in frames and its parts.
    pub latency_frames: i64,
    pub input_latency: u32,
    pub output_latency: u32,
    pub round_trip: Option<i64>,
    pub manual: i64,
    pub peak: f32,
    pub lost: bool,
}

struct Input {
    rec: Recorder,
    latency: Arc<LatencyState>,
    received: Arc<AtomicU64>,
    stats: Arc<InputStats>,
    device: String,
    device_rate: u32,
    mono: bool,
    _stream: Option<Box<dyn Send>>,
    last_rx: u64,
    last_rx_at: Instant,
    lost: bool,
}

struct Session {
    track: String,
    folder: PathBuf,
    prefix: String,
    pending: BTreeSet<u32>,
    takes: Vec<Take>,
    cancel: bool,
    failed: Option<String>,
    ended_at: Option<Instant>,
}

pub struct Controller {
    rate: u32,
    input: Option<Input>,
    session: Option<Session>,
    /// Set by a simulated clock in tests; else the wall clock.
    pub stall: Duration,
    peak: f32,
}

impl Controller {
    pub fn new(rate: u32) -> Controller {
        Controller { rate, input: None, session: None, stall: STALL, peak: 0.0 }
    }

    /// Use this input from now on. Refused while recording.
    pub fn attach(&mut self, p: InputParts) -> Result<(), String> {
        if self.session.is_some() {
            return Err("Stop recording first.".into());
        }
        let rec = Recorder::new(self.rate, p.capture, p.reader, p.latency.clone());
        let last_rx = p.received.load(Ordering::Acquire);
        self.input = Some(Input {
            rec,
            latency: p.latency,
            received: p.received,
            stats: p.stats,
            device: p.device,
            device_rate: p.device_rate,
            mono: p.channels.is_mono(),
            _stream: p.stream,
            last_rx,
            last_rx_at: Instant::now(),
            lost: false,
        });
        Ok(())
    }

    /// Close the input. Refused while recording.
    pub fn detach(&mut self) -> Result<(), String> {
        if self.session.is_some() {
            return Err("Stop recording first.".into());
        }
        self.input = None;
        Ok(())
    }

    pub fn has_input(&self) -> bool {
        self.input.is_some()
    }

    /// An input is open and sending sound.
    pub fn input_ready(&self) -> bool {
        self.input.as_ref().is_some_and(|i| !i.lost)
    }

    pub fn recording(&self) -> bool {
        self.session.is_some()
    }

    /// Input frames the writer has not read yet (tests wait on it, as hardware would give the
    /// writer the time between callbacks).
    pub fn writer_behind(&self) -> i64 {
        self.input.as_ref().map(|i| i.received.load(Ordering::Acquire) as i64 - i.rec.writer_fed()).unwrap_or(0)
    }

    pub fn latency(&self) -> Option<Arc<LatencyState>> {
        self.input.as_ref().map(|i| i.latency.clone())
    }

    /// Seek to the count-in, arm and play.
    pub fn start(&mut self, eng: &mut Engine, req: Request) -> Result<(), String> {
        if self.session.is_some() {
            return Err("Already recording.".into());
        }
        let inp = self.input.as_mut().ok_or("Pick an input first.")?;
        if inp.lost {
            return Err(format!("{} is not sending sound.", inp.device));
        }
        std::fs::create_dir_all(&req.folder).map_err(|e| format!("{}: {e}", req.folder.display()))?;
        let prefix = free_prefix(&req.folder, &req.track);
        let mut plan = RecordPlan::from_frames(&req.tempo, req.play_from, req.punch, req.loop_range, req.count_in_bars, &req.folder, &prefix).format(WavFormat::Int24);
        // one input channel makes a mono file
        plan.mono = inp.mono;
        inp.rec.start(eng, plan, req.metronome);
        self.session = Some(Session { track: req.track, folder: req.folder, prefix, pending: BTreeSet::new(), takes: vec![], cancel: false, failed: None, ended_at: None });
        Ok(())
    }

    /// Stop the transport; the takes so far go to the song when their files are complete.
    pub fn stop(&mut self, eng: &mut Engine) {
        if let (Some(inp), Some(_)) = (self.input.as_mut(), self.session.as_ref()) {
            inp.rec.stop(eng);
        }
    }

    /// Stop the transport and throw the session away: the song stays as it was and the files
    /// are deleted.
    pub fn cancel(&mut self, eng: &mut Engine) {
        let (Some(inp), Some(s)) = (self.input.as_mut(), self.session.as_mut()) else { return };
        s.cancel = true;
        inp.rec.stop(eng);
        for t in s.takes.drain(..) {
            inp.rec.discard_take(t.id);
        }
    }

    /// Call on a timer (about every 20 ms). `now` is the wall clock (a test passes its own).
    pub fn poll(&mut self, now: Instant) -> Vec<Event> {
        let mut out = vec![];
        let Some(inp) = self.input.as_mut() else { return out };
        self.peak = self.peak.max(inp.stats.take_peak());
        // the input stopped sending: a recording can't finish its files
        let rx = inp.received.load(Ordering::Acquire);
        if rx != inp.last_rx {
            inp.last_rx = rx;
            inp.last_rx_at = now;
            inp.lost = false;
        } else if !inp.lost && now.duration_since(inp.last_rx_at) >= self.stall {
            inp.lost = true;
            let why = format!("{} stopped sending sound.", inp.device);
            if let Some(s) = self.session.take() {
                // dropping the recorder ends its writer and closes the files
                self.input = None;
                remove_session_files(&s.folder, &s.prefix);
                out.push(Event::Failed(format!("{why} The take was not kept.")));
            } else {
                out.push(Event::InputLost(why));
            }
            return out;
        }
        let events = inp.rec.poll();
        let Some(s) = self.session.as_mut() else { return out };
        for e in events {
            match e {
                RecorderEvent::TakeStarted { id, timeline_frame } => {
                    s.pending.insert(id);
                    out.push(Event::TakeStarted { frame: timeline_frame });
                }
                RecorderEvent::TakeFinished(t) => {
                    s.pending.remove(&t.id);
                    if s.cancel || s.failed.is_some() {
                        inp.rec.discard_take(t.id);
                    } else {
                        out.push(Event::TakeDone(t.clone()));
                        s.takes.push(t);
                    }
                }
                RecorderEvent::Failed(m) => {
                    s.failed.get_or_insert(m);
                    // the takes recorded so far go too: the song gets all of a session or none
                    for t in s.takes.drain(..) {
                        inp.rec.discard_take(t.id);
                    }
                    s.pending.clear();
                }
                RecorderEvent::PunchedOut | RecorderEvent::Interrupted => {}
            }
        }
        if inp.rec.recording() {
            return out;
        }
        let ended = *s.ended_at.get_or_insert(now);
        let timed_out = now.duration_since(ended) >= WRITE_WAIT;
        if !s.pending.is_empty() && !timed_out {
            return out;
        }
        let s = self.session.take().unwrap();
        if s.cancel {
            remove_session_files(&s.folder, &s.prefix);
            out.push(Event::Canceled);
        } else if let Some(m) = s.failed {
            remove_session_files(&s.folder, &s.prefix);
            out.push(Event::Failed(format!("The take was not saved: {m}")));
        } else if timed_out {
            for t in &s.takes {
                inp.rec.discard_take(t.id);
            }
            remove_session_files(&s.folder, &s.prefix);
            out.push(Event::Failed("The take did not finish writing. It was not kept.".into()));
        } else {
            let mut takes = s.takes;
            takes.sort_by_key(|t| (t.pass, t.id));
            out.push(Event::Finished { track: s.track, takes });
        }
        out
    }

    /// The panel's view. The peak is the largest since the last call.
    pub fn status(&mut self) -> Status {
        let peak = std::mem::take(&mut self.peak);
        let mut st = Status { peak, ..Status::default() };
        if let Some(i) = self.input.as_ref() {
            let l = i.latency.get();
            st.input = Some(i.device.clone());
            st.input_rate = i.device_rate;
            st.latency_frames = l.total_frames();
            st.input_latency = l.input_frames;
            st.output_latency = l.output_frames;
            st.round_trip = l.round_trip_frames;
            st.manual = l.manual_frames;
            st.lost = i.lost;
            st.peak = st.peak.max(i.stats.take_peak());
        }
        if let Some(s) = self.session.as_ref() {
            st.recording = true;
            st.track = s.track.clone();
            st.takes = s.takes.len();
        }
        st
    }
}

/// `<track>_rec<n>`, with n the first number no file in `folder` uses.
fn free_prefix(folder: &Path, track: &str) -> String {
    let base: String = track.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    let base = if base.is_empty() { "take".to_string() } else { base };
    let names: Vec<String> = std::fs::read_dir(folder).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect()).unwrap_or_default();
    let mut n = 1;
    loop {
        let p = format!("{base}_rec{n}");
        let dash = format!("{p}_");
        if !names.iter().any(|f| f.starts_with(&dash)) {
            return p;
        }
        n += 1;
    }
}

/// Delete `<prefix>_take*.wav` in `folder` (a cancelled or failed session's files).
fn remove_session_files(folder: &Path, prefix: &str) {
    let start = format!("{prefix}_take");
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with(&start) && n.ends_with(".wav") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ------------------------------------------------------------------ the song commands

/// A beat count as the command line writes it: up to 6 decimals, no trailing zeros.
fn num(x: f64) -> String {
    let s = format!("{:.6}", (x * 1e6).round() / 1e6);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// A place in beats as `bar` or `bar:beat` (4 beats a bar, as the playlist writes it).
pub fn point_text(p: f64) -> String {
    let p = ((p.max(0.0)) * 1e6).round() / 1e6;
    let mut bar = (p / 4.0 + 1e-9).floor() as i64 + 1;
    let mut beat = ((p - (bar - 1) as f64 * 4.0 + 1.0) * 1e6).round() / 1e6;
    if beat >= 5.0 - 1e-9 {
        bar += 1;
        beat = 1.0;
    }
    if beat == 1.0 { bar.to_string() } else { format!("{bar}:{}", num(beat)) }
}

/// A place in beats from the song start as `bar` or `bar:beat` on the song's timing: bars of
/// its signatures, beats are quarter notes. A steady song is `point_text`.
pub fn point_text_on(p: f64, t: &Timing) -> String {
    if t.steady() {
        return point_text(p);
    }
    let p = ((p.max(0.0)) * 1e6).round() / 1e6;
    let bar = t.bar_at_beat(p + 1e-9).floor() as i64;
    let beat = ((p - t.beat_at(bar as f64) + 1.0) * 1e6).round() / 1e6;
    if beat == 1.0 { bar.to_string() } else { format!("{bar}:{}", num(beat)) }
}

/// The commands that add finished takes to the song, for one batch: a song sample per file
/// (`samples/<file>`), and a clip per take on `track` where the take starts. With several loop
/// passes, the last one plays and the others are muted clips under it; the clips of one session are
/// takes of one group (`take=<group>:<number>`). `track_exists`: false
/// adds the track first. `taken`: song sample names already in use. `timing`: the song's tempo
/// changes and signatures; `rate`: the frame rate of the take positions.
pub fn take_lines(track: &str, track_exists: bool, timing: &Timing, rate: u32, takes: &[Take], taken: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut lines = vec![];
    if takes.is_empty() {
        return lines;
    }
    if !track_exists {
        lines.push(format!("track add {}", crate::daw::quote(track)));
    }
    // beats from the song start to a frame; the plain formula for a steady song
    let beats_of = |frames: f64| {
        if timing.steady() {
            frames / rate as f64 * timing.bpm() / 60.0
        } else {
            timing.time_beat(frames / rate as f64)
        }
    };
    let last = takes.len() - 1;
    let mut names: Vec<String> = vec![];
    // the passes of one session share a group: the file name without `_take<number>`
    let group = {
        let base = crate::project::sample_name(&takes[0].path);
        match base.rfind("_take") {
            Some(i) if base[i + 5..].chars().all(|c| c.is_ascii_digit()) => base[..i].to_string(),
            _ => base,
        }
    };
    for (k, t) in takes.iter().enumerate() {
        let file = t.path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        let base = crate::project::sample_name(&t.path);
        let mut name = base.clone();
        let mut n = 2;
        while taken(&name) || names.contains(&name) {
            name = format!("{base}_{n}");
            n += 1;
        }
        names.push(name.clone());
        lines.push(format!("sample {name} {}", crate::daw::quote(&format!("samples/{file}"))));
        let mut clip = format!(
            "clip {} {} {name} beats={} fade_in=0ms fade_out=0ms",
            crate::daw::quote(track),
            point_text_on(beats_of(t.timeline_start as f64), timing),
            num(if timing.steady() { beats_of(t.frames as f64) } else { beats_of((t.timeline_start + t.frames as i64) as f64) - beats_of(t.timeline_start as f64) })
        );
        if takes.len() > 1 {
            clip.push_str(&format!(" take={group}:{}", k + 1));
        }
        if k != last {
            clip.push_str(" mute");
        }
        lines.push(clip);
    }
    lines
}

/// The hand edit that places the take, including a fresh project's transport tempo.
pub fn take_edit_lines(song: &music_model::song::Song, track: &str, rate: u32, takes: &[Take]) -> Vec<String> {
    if takes.is_empty() {
        return vec![];
    }
    let timing = song.timing();
    let taken = |name: &str| song.samples.contains_key(name) || song.clips.iter().any(|c| c.sample == name);
    let mut lines = Vec::new();
    if song.info.bpm.is_none_or(|bpm| bpm.v == 0.0) {
        lines.push(format!("song bpm={}", song.tempo()));
    }
    lines.extend(mute_under(song, track, &timing, take_span(rate, takes)));
    lines.extend(take_lines(track, song.has_track(track), &timing, rate, takes, &taken));
    lines
}

/// Where a batch of takes lies on the song's timeline: first and last moment, in seconds.
pub fn take_span(rate: u32, takes: &[Take]) -> (f64, f64) {
    let at = |frames: f64| frames / rate as f64;
    let from = takes.iter().map(|t| t.timeline_start as f64).fold(f64::INFINITY, f64::min);
    let to = takes.iter().map(|t| t.timeline_start as f64 + t.frames as f64).fold(f64::NEG_INFINITY, f64::max);
    (at(from), at(to))
}

/// The commands that mute the audio clips of `track` that sound during `span` (seconds), so a
/// second try doesn't play on top of the first. They go before `take_lines`, in the same batch.
pub fn mute_under(song: &music_model::song::Song, track: &str, timing: &Timing, span: (f64, f64)) -> Vec<String> {
    song.clips_on(track)
        .into_iter()
        .filter(|(_, c)| {
            let (a, b) = music_model::song::clip_span_on(timing, c);
            !c.is_note() && !c.is_pattern() && !c.mute && a < span.1 - 1e-6 && span.0 < b - 1e-6
        })
        .map(|(i, c)| {
            let at = if c.beat.v == 1.0 { c.bars[0].to_string() } else { format!("{}:{}", c.bars[0], num(c.beat.v)) };
            format!("clip set {} {at} clip={i} mute", crate::daw::quote(track))
        })
        .collect()
}

/// The line for the changes log that tells an agent about a finished recording: the track, where
/// the take that plays starts, and its sample. `changes` shows it with the commands that added it.
fn take_note(track: &str, timing: &Timing, rate: u32, takes: &[Take], sample: &str) -> Option<Change> {
    let t = takes.last()?;
    let seconds = t.timeline_start as f64 / rate as f64;
    let beat = if timing.steady() { seconds * timing.bpm() / 60.0 } else { timing.time_beat(seconds) };
    let place = point_text_on(beat, timing);
    let length = t.frames as f64 / rate as f64;
    let more = if takes.len() > 1 { format!(" ({} takes, the last one plays)", takes.len()) } else { String::new() };
    let text = format!("new recorded take on track {track} at bar {place}, {length:.1} s, sample {sample}{more}");
    Some(Change { subject: format!("track {track}"), detail: "new recorded take".into(), text, touched: vec![format!("track:{track}")] })
}

/// Tell the changes log that a recording went into the song. `lines` are the `take_lines` that
/// added it; their last sample is the take that plays.
pub fn log_takes(logs: &Path, track: &str, timing: &Timing, rate: u32, takes: &[Take], lines: &[String]) {
    let sample = lines.iter().rev().find_map(|l| l.strip_prefix("sample ")?.split(' ').next()).unwrap_or_default();
    if let Some(c) = take_note(track, timing, rate, takes, sample) {
        ChangesLog::new(logs).add(crate::session::USER, &format!("record {track}"), &[c]);
    }
}

/// The bars of a 1-based bar range as frames [a, b) on a tempo map.
pub fn bar_range(tempo: &TempoMap, first: i64, last: i64) -> (i64, i64) {
    (tempo.frame_of_bar(first - 1), tempo.frame_of_bar(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tempo_change_keeps_the_metronome_as_it_was_set() {
        let mut parts = GraphParts::default();
        let tempo = TempoMap::constant(48000.0, 140.0);
        assert_eq!(parts.new_metronome(tempo.clone()).param(METRO_ON), 1.0);
        parts.note_metro_param(METRO_ON, 1.0);
        parts.note_metro_param(METRO_ON, 0.0);
        parts.note_metro_param(METRO_LEVEL, -20.0);
        let m = parts.new_metronome(tempo);
        assert_eq!(m.param(METRO_ON), 0.0);
        assert_eq!(m.param(METRO_LEVEL), -20.0);
    }

    #[test]
    fn places_read_as_the_playlist_writes_them() {
        assert_eq!(point_text(0.0), "1");
        assert_eq!(point_text(4.0), "2");
        assert_eq!(point_text(5.5), "2:2.5");
        assert_eq!(point_text(3.9999999), "2");
        assert_eq!(point_text(1.0 / 3.0), "1:1.333333");
        assert_eq!(num(8.0), "8");
        assert_eq!(num(0.1234567), "0.123457");
    }

    #[test]
    fn a_new_take_mutes_only_the_audio_it_plays_over() {
        let song = music_model::song::Song::loads(
            "[song]\nname = \"x\"\nbpm = 120.0\nkey = \"A minor\"\nbars = 16\n\n[samples.a]\nfrom = \"a.wav\"\n\n[[tracks]]\nname = \"vox\"\n\n[[tracks]]\nname = \"other\"\n\n\
             [[clips]]\ntrack = \"vox\"\nbars = [3, 4]\nsample = \"a\"\n\n\
             [[clips]]\ntrack = \"vox\"\nbars = [3, 3]\nsample = \"a\"\nmute = true\n\n\
             [[clips]]\ntrack = \"vox\"\nbars = [9, 9]\nsample = \"a\"\n\n\
             [[clips]]\ntrack = \"other\"\nbars = [3, 3]\nsample = \"a\"\n",
            None,
        )
        .unwrap();
        let timing = song.timing();
        // 120 BPM: a bar is 2 s, so bars 2 and 3
        assert_eq!(mute_under(&song, "vox", &timing, (2.0, 6.0)), ["clip set \"vox\" 3 clip=0 mute"]);
        // ends where the clip starts: nothing to mute
        assert!(mute_under(&song, "vox", &timing, (2.0, 4.0)).is_empty());
    }

    #[test]
    fn take_lines_add_a_sample_and_a_clip_per_take_and_mute_all_but_the_last_pass() {
        let take = |id: u32, pass: u32, start: i64, frames: u64| Take {
            id,
            path: PathBuf::from(format!("C:/p/samples/vox_rec1_take{id:03}.wav")),
            timeline_start: start,
            frames,
            sample_rate: 48000,
            channels: 2,
            pass,
            latency_frames: 0,
            damaged: false,
            padded_frames: 0,
        };
        // 120 BPM: a beat is 24000 frames
        let t = [take(1, 0, 96000, 192000), take(2, 1, 96000, 192000)];
        let steady = Timing::new(120.0, &[], &[]).unwrap();
        let l = take_lines("vox", true, &steady, 48000, &t, &|n| n == "vox_rec1_take001");
        assert_eq!(
            l,
            [
                "sample vox_rec1_take001_2 \"samples/vox_rec1_take001.wav\"",
                "clip \"vox\" 2 vox_rec1_take001_2 beats=8 fade_in=0ms fade_out=0ms take=vox_rec1:1 mute",
                "sample vox_rec1_take002 \"samples/vox_rec1_take002.wav\"",
                "clip \"vox\" 2 vox_rec1_take002 beats=8 fade_in=0ms fade_out=0ms take=vox_rec1:2",
            ]
        );
        let l = take_lines("new one", false, &steady, 48000, &t[..1], &|_| false);
        assert_eq!(l[0], "track add \"new one\"");
        assert!(take_lines("vox", true, &steady, 48000, &[], &|_| false).is_empty());
    }

    #[test]
    fn take_lines_follow_tempo_changes_and_a_7_8_bar() {
        use music_model::song::Num;
        use music_model::timing::{SigMark, TempoMark};
        // 120 bpm; a 7/8 bar from bar 2 (3.5 beats, 1.75 s); 60 bpm from bar 3 (3.5 s a bar):
        // bar 2 starts at 2 s (beat 4), bar 3 at 3.75 s (beat 7.5)
        let t = Timing::new(120.0, &[TempoMark { bar: 3, bpm: Num::i(60), ramp: false }], &[SigMark { bar: 2, num: 7, den: 8 }]).unwrap();
        let take = |id: u32, start: i64, frames: u64| Take {
            id,
            path: PathBuf::from(format!("C:/p/samples/v_rec1_take{id:03}.wav")),
            timeline_start: start,
            frames,
            sample_rate: 48000,
            channels: 2,
            pass: 0,
            latency_frames: 0,
            damaged: false,
            padded_frames: 0,
        };
        let takes = [
            // 3 s: beat 6, two beats into the 7/8 bar; 2 s long ends at 5 s (beat 8.75 after the tempo change)
            take(1, 3 * 48000, 2 * 48000),
            // the bar 3 line, 4 s = 4 beats at 60 bpm
            take(2, 180000, 4 * 48000),
            // 5.75 s: 2 s after the bar 3 line = 2 beats in, half a second long
            take(3, 276000, 24000),
        ];
        let l = take_lines("v", true, &t, 48000, &takes, &|_| false);
        let clips: Vec<&String> = l.iter().filter(|x| x.starts_with("clip")).collect();
        assert_eq!(
            clips,
            [
                "clip \"v\" 2:3 v_rec1_take001 beats=2.75 fade_in=0ms fade_out=0ms take=v_rec1:1 mute",
                "clip \"v\" 3 v_rec1_take002 beats=4 fade_in=0ms fade_out=0ms take=v_rec1:2 mute",
                "clip \"v\" 3:3 v_rec1_take003 beats=0.5 fade_in=0ms fade_out=0ms take=v_rec1:3",
            ]
        );
        // the places read back to the same beats on the timing
        assert_eq!(t.beat_at(2.0) + 2.0, 6.0);
        assert_eq!(t.beat_at(3.0) + 2.0, t.time_beat(5.75));
        assert_eq!(point_text_on(3.5, &t), "1:4.5");
        assert_eq!(point_text_on(7.4999999, &t), "3");
        // a steady song is the plain places
        let steady = Timing::new(120.0, &[], &[]).unwrap();
        assert_eq!(point_text_on(5.5, &steady), "2:2.5");
    }

    #[test]
    fn take_lines_follow_a_tempo_ramp() {
        use music_model::song::Num;
        use music_model::timing::TempoMark;
        // 60 -> 120 bpm over bars 1-2 (8 beats, k = 7.5 BPM a beat): beat b is at
        // 60 / k ln(1 + k b / 60) s, and the beat at t s is 60 / k (exp(k t / 60) - 1)
        let t = Timing::new(60.0, &[TempoMark { bar: 3, bpm: Num::i(120), ramp: true }], &[]).unwrap();
        let k: f64 = 7.5;
        let secs = |b: f64| 60.0 / k * (k * b / 60.0).ln_1p();
        let beat = |s: f64| 60.0 / k * (k * s / 60.0).exp_m1();
        // a take from the frame nearest the bar 2 line (beat 4), 1 s long
        let start = (secs(4.0) * 48000.0).round() as i64;
        let take = Take {
            id: 1,
            path: PathBuf::from("C:/p/samples/v_rec1_take001.wav"),
            timeline_start: start,
            frames: 48000,
            sample_rate: 48000,
            channels: 2,
            pass: 0,
            latency_frames: 0,
            damaged: false,
            padded_frames: 0,
        };
        let l = take_lines("v", true, &t, 48000, &[take], &|_| false);
        let s0 = start as f64 / 48000.0;
        // the frame is a little past the bar line (under half a frame): bar 2 beat 1.00001
        let place = format!("2:{}", num(beat(s0) - 3.0));
        assert!(place.starts_with("2:1.0000"), "{place}");
        let want = format!("clip \"v\" {place} v_rec1_take001 beats={} fade_in=0ms fade_out=0ms", num(beat(s0 + 1.0) - beat(s0)));
        assert_eq!(l.iter().find(|x| x.starts_with("clip")).unwrap(), &want);
    }

    #[test]
    fn the_session_prefix_skips_used_numbers() {
        let d = std::env::temp_dir().join(format!("rec_prefix_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(free_prefix(&d, "Lead Vox"), "lead_vox_rec1");
        std::fs::write(d.join("lead_vox_rec1_take001.wav"), b"x").unwrap();
        assert_eq!(free_prefix(&d, "Lead Vox"), "lead_vox_rec2");
        remove_session_files(&d, "lead_vox_rec1");
        assert_eq!(free_prefix(&d, "Lead Vox"), "lead_vox_rec1");
        let _ = std::fs::remove_dir_all(&d);
    }
}
