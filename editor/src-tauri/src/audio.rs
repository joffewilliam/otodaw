//! The sound device: the default output, fed by the player in its callback (the live engine, or
//! the file mixer with playback = "python"). The player runs at 48 kHz; a device Windows runs at
//! another rate gets converted audio.
//!
//! Two settings for tests, from the environment:
//!
//! - `MUSIC_EDITOR_OUTPUT_DB`: a gain in dB on everything the app plays (for example -30), so a
//!   test run stays quiet.
//! - `MUSIC_EDITOR_TAP`: a WAV file that gets what the app sends to the device (48 kHz stereo
//!   float, after the browser preview and the output gain), and next to it `<file>.json` with
//!   the callback timings: callbacks, the device buffer, the longest callback, and callbacks that
//!   took longer than their buffer lasts or came late (likely dropouts). Written on a thread of
//!   its own; the callback only copies into a preallocated queue.
//! - `MUSIC_EDITOR_TAP_DEVICE`: the same, after the conversion to the device's rate and
//!   channels: exactly what the device gets (with `MUSIC_EDITOR_MUTE`, what it would get).
//! The sound device: the chosen output (the Windows default unless `[audio] output` names one),
//! fed by the mixer in its callback. The player runs at 48 kHz; a device Windows runs at another
//! rate gets converted audio.
//!
//! The stream lives on its own thread, which also restarts it (`restart`, called by the settings
//! window when the output or the buffer changes). The mixer and the preview player stay in one
//! shared place, so a new stream picks them up where the old one left them: the song keeps its
//! position and a restart is a short gap, not a lost session.


use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{Receiver, Sender as TapSender, TrySendError};
use editor_core::browser::preview::PreviewMixer;
use editor_core::engine::{MixerPort, SR};
use editor_core::output::Output;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::cell::UnsafeCell;
use std::time::Instant;
use serde::Serialize;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// What the callback plays: the song's mixer, then the browser's preview on top.
struct Side {
    port: MixerPort,
    preview: PreviewMixer,
}

// Only one stream may use the side at a time. Restart drops the old stream first;
// the atomic also prevents access if a platform lets its final callback overlap.
struct SharedSide {
    busy: AtomicBool,
    side: UnsafeCell<Side>,
}
unsafe impl Sync for SharedSide {}
struct SideGuard<'a>(&'a SharedSide);
impl std::ops::Deref for SideGuard<'_> {
    type Target = Side;
    fn deref(&self) -> &Side { unsafe { &*self.0.side.get() } }
}
impl std::ops::DerefMut for SideGuard<'_> {
    fn deref_mut(&mut self) -> &mut Side { unsafe { &mut *self.0.side.get() } }
}
impl Drop for SideGuard<'_> {
    fn drop(&mut self) { self.0.busy.store(false, Ordering::Release); }
}
impl SharedSide {
    fn try_acquire(&self) -> Option<SideGuard<'_>> {
        self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).ok().map(|_| SideGuard(self))
    }
}

/// Which device and buffer to open. `None` is the Windows default device, and the device's own
/// buffer size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub device: Option<String>,
    pub buffer: Option<u32>,
}

impl Options {
    /// From the settings file (`[audio]`).
    pub fn from_settings() -> Options {
        match editor_core::settings::Settings::load() {
            Ok(s) => Options { device: s.audio.output, buffer: s.audio.buffer },
            Err(_) => Options::default(),
        }
    }
}

/// The stream that is open now.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Info {
    pub device: String,
    /// The device's rate. The player's own rate is 48000; another device rate is converted.
    pub rate: u32,
    pub channels: u16,
    /// Frames per buffer when one was asked for and the device took it; None: the device's own.
    pub buffer: Option<u32>,
}

/// One output device the settings window offers.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Device {
    pub name: String,
    pub default: bool,
    /// The buffer sizes the device takes, when it says.
    pub buffer_min: Option<u32>,
    pub buffer_max: Option<u32>,
}

enum Req {
    Restart(Options, Sender<Result<Info, String>>),
}

static CONTROL: OnceLock<Mutex<Sender<Req>>> = OnceLock::new();
static INFO: Mutex<Option<Info>> = Mutex::new(None);

/// The open stream, for the settings window. None while there is no sound.
pub fn info() -> Option<Info> {
    INFO.lock().unwrap().clone()
}


/// Start the device on its own thread (the stream lives there). Returns the device name and rate,
/// or why there is no sound.
///
/// `preview` (the browser's sample preview) is added to the output after the song's player, so a
/// preview is not limited or changed by the song's master.
pub fn start(port: MixerPort, preview: PreviewMixer) -> Result<(String, u32), String> {
    let side = Arc::new(SharedSide { busy: AtomicBool::new(false), side: UnsafeCell::new(Side { port, preview }) });
    let (tx, rx) = channel();
    let (req_tx, req_rx) = channel::<Req>();
    let first = Options::from_settings();
    std::thread::Builder::new()
        .name("audio-device".into())
        .spawn(move || {
            let mut cur = first.clone();
            let mut stream = match open(&side, &cur) {
                Ok((s, info)) => {
                    *INFO.lock().unwrap() = Some(info.clone());
                    let _ = tx.send(Ok((info.device.clone(), info.rate)));
                    Some(s)
                }
                // a named device that is gone: the default one plays instead, as the settings say
                Err(e) if cur.device.is_some() => {
                    eprintln!("sound: {e}; using the default output");
                    cur.device = None;
                    match open(&side, &cur) {
                        Ok((s, info)) => {
                            *INFO.lock().unwrap() = Some(info.clone());
                            let _ = tx.send(Ok((info.device.clone(), info.rate)));
                            Some(s)
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            None
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    None
                }
            };
            while let Ok(Req::Restart(opts, reply)) = req_rx.recv() {
                // the old stream stops first: two streams would fight over the mixer
                drop(stream.take());
                *INFO.lock().unwrap() = None;
                let r = match open(&side, &opts) {
                    Ok((s, info)) => {
                        stream = Some(s);
                        cur = opts;
                        *INFO.lock().unwrap() = Some(info.clone());
                        Ok(info)
                    }
                    Err(e) => {
                        // the sound the app had keeps playing
                        if let Ok((s, info)) = open(&side, &cur) {
                            stream = Some(s);
                            *INFO.lock().unwrap() = Some(info);
                        }
                        Err(e)
                    }
                };
                let _ = reply.send(r);
            }
        })
        .map_err(|e| e.to_string())?;
    let _ = CONTROL.set(Mutex::new(req_tx));
    rx.recv().map_err(|e| e.to_string())?
}

/// Open the stream again on `opts`. On failure the old output is opened again and the error says
/// why the new one did not.
pub fn restart(opts: Options) -> Result<Info, String> {
    let tx = CONTROL.get().ok_or("There is no sound output to restart.")?.lock().unwrap().clone();
    let (reply, rx) = channel();
    tx.send(Req::Restart(opts, reply)).map_err(|_| "The sound thread stopped.".to_string())?;
    rx.recv_timeout(Duration::from_secs(15)).map_err(|_| "The sound device did not answer.".to_string())?
}

fn usable(c: &cpal::SupportedStreamConfigRange) -> bool {
    c.sample_format() == cpal::SampleFormat::F32 && c.channels() >= 2
}

/// The output devices that take stereo float, the default one marked.
pub fn devices() -> Vec<Device> {

    let host = cpal::default_host();
    let default = host.default_output_device().and_then(|d| d.name().ok());
    let mut out: Vec<Device> = vec![];
    for d in host.output_devices().into_iter().flatten() {
        let Ok(name) = d.name() else { continue };
        let Ok(cfgs) = d.supported_output_configs() else { continue };
        let cfgs: Vec<_> = cfgs.filter(usable).collect();
        if cfgs.is_empty() || out.iter().any(|x| x.name == name) {
            continue;
        }
        let (mut lo, mut hi) = (None, None);
        for c in &cfgs {
            if let cpal::SupportedBufferSize::Range { min, max } = c.buffer_size() {
                lo = Some(lo.map_or(*min, |l: u32| l.min(*min)));
                hi = Some(hi.map_or(*max, |h: u32| h.max(*max)));
            }
        }
        out.push(Device { default: default.as_deref() == Some(name.as_str()), name, buffer_min: lo, buffer_max: hi });
    }
    out.sort_by(|a, b| b.default.cmp(&a.default).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

fn open(side: &Arc<SharedSide>, opts: &Options) -> Result<(cpal::Stream, Info), String> {
    let host = cpal::default_host();
    let dev = match &opts.device {
        None => host.default_output_device().ok_or("No sound output")?,
        Some(want) => host
            .output_devices()
            .map_err(|e| e.to_string())?
            .find(|d| d.name().is_ok_and(|n| &n == want))
            .ok_or_else(|| format!("{want} is not available."))?,
    };
    let name = dev.name().unwrap_or_else(|_| "sound output".into());
    let configs: Vec<_> = dev.supported_output_configs().map_err(|e| format!("{name}: {e}"))?.collect();
    // 48 kHz when the device takes it, else the device's own rate with conversion
    let (mut cfg, range) = match configs.iter().filter(|c| usable(c)).filter(|c| c.min_sample_rate().0 <= SR && SR <= c.max_sample_rate().0).min_by_key(|c| c.channels()) {
        Some(c) => (c.with_sample_rate(cpal::SampleRate(SR)).config(), c.buffer_size().clone()),
        None => {
            let c = configs.iter().filter(|c| usable(c)).min_by_key(|c| c.channels()).ok_or_else(|| format!("{name} has no stereo float output"))?;
            (c.with_max_sample_rate().config(), c.buffer_size().clone())
        }
    };
    // the buffer: the size asked for, kept inside what the device takes
    let mut buffer = None;
    if let (Some(n), cpal::SupportedBufferSize::Range { min, max }) = (opts.buffer, &range) {
        let n = n.clamp(*min, *max);
        cfg.buffer_size = cpal::BufferSize::Fixed(n);
        buffer = Some(n);
    }
    let ch = cfg.channels as usize;
    let rate = cfg.sample_rate.0;
    let mut output = Output::new(rate, ch, output_gain());
    let shared = side.clone();
    let mute = muted();
    let mut tap = Taps::from_env(rate, ch);

    let stream = dev
        .build_output_stream(
            &cfg,
            move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                // The only other owner of the mixer is a restart, which drops the old stream first,
                // so the atomic guard is free; if callbacks overlap, this buffer is silence.
                let Some(mut guard) = shared.try_acquire() else {
                    data.fill(0.0);
                    return;
                };
                let Side { port, preview } = &mut *guard;
                let t0 = Instant::now();

                // the delay between this callback and the sound, for the preview timing
                let ts = info.timestamp();
                let to_speakers = ts.playback.duration_since(&ts.callback);
                if let Some(d) = to_speakers {
                    preview.set_latency(d);
                }
                let frames = data.len() / ch;
                // the recording latency: this callback's time to the speakers, in 48 kHz frames
                port.note_output(to_speakers, (frames as u64 * SR as u64 / rate as u64) as usize);
                match tap.as_mut() {
                    Some(t) => {
                        output.fill(data, &mut |b: &mut [f32]| port.process(b), preview, &mut |b: &[f32]| t.before(b));
                        t.after(data);
                        t.timing(t0, frames);
                    }
                    None => output.fill(data, &mut |b: &mut [f32]| port.process(b), preview, &mut |_: &[f32]| {}),
                }
                if mute {
                    data.fill(0.0);
                }
            },
            |e| eprintln!("sound output: {e}"),
            None,
        )
        .map_err(|e| format!("{name}: {e}"))?;
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    Ok((stream, Info { device: name, rate, channels: cfg.channels, buffer }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_list_names_each_device_once_and_marks_the_default() {
        let d = devices();
        let mut names: Vec<&str> = d.iter().map(|x| x.name.as_str()).collect();
        let n = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), n, "{d:?}");
        assert!(d.iter().filter(|x| x.default).count() <= 1);
        if let Some(first) = d.first() {
            assert!(first.default || d.iter().all(|x| !x.default), "the default device comes first: {d:?}");
        }
    }

    #[test]
    fn restart_before_start_says_why() {
        // no stream was started in this test process
        if CONTROL.get().is_none() {
            assert_eq!(restart(Options::default()).unwrap_err(), "There is no sound output to restart.");
        }
    }
}

/// True when MUSIC_EDITOR_MUTE is set to anything but "" or "0": the window plays nothing to the
/// speakers (agents and tests running the app). The test taps still get the audio.
pub fn muted() -> bool {
    std::env::var("MUSIC_EDITOR_MUTE").map(|v| !v.is_empty() && v != "0").unwrap_or(false)
}

/// MUSIC_EDITOR_OUTPUT_DB as a gain (1.0 when unset or not a number).
fn output_gain() -> f32 {
    match std::env::var("MUSIC_EDITOR_OUTPUT_DB").ok().and_then(|v| v.trim().parse::<f32>().ok()) {
        Some(db) if db.is_finite() && db <= 0.0 => 10f32.powf(db / 20.0),
        _ => 1.0,
    }
}


// ---------------------------------------------------------------------- the test taps

/// Room in a chunk the callback hands to a writer, in floats. A tap fills 1024 frames of its
/// channels, or as many whole frames as fit.
const CHUNK: usize = 8192;

struct Chunk {
    /// Floats filled.
    n: usize,
    data: [f32; CHUNK],
}

impl Chunk {
    fn empty() -> Chunk {
        Chunk { n: 0, data: [0.0; CHUNK] }
    }
}

/// Callback timings, written by the callback, read by the writers.
#[derive(Default)]
struct Timings {
    callbacks: AtomicU64,
    frames: AtomicU64,
    min_buffer: AtomicU64,
    max_buffer: AtomicU64,
    /// The longest callback, in nanoseconds.
    max_ns: AtomicU64,
    /// Callbacks that took longer than their buffer lasts.
    over: AtomicU64,
    /// Callbacks that came more than 1.5 buffers after the one before (the device likely ran dry).
    late: AtomicU64,
}

/// One WAV the callback copies into.
struct TapSide {
    tx: TapSender<Chunk>,
    cur: Chunk,
    /// Floats in a full chunk: whole frames, so a dropped chunk can't shift the channels.
    cap: usize,
    /// Chunks the writer couldn't keep up with (missing from the WAV).
    dropped: Arc<AtomicU64>,
}

impl TapSide {
    /// A writer thread for `path`: interleaved float at `rate` with `ch` channels.
    fn start(path: PathBuf, rate: u32, ch: usize, t: Arc<Timings>, device_rate: u32) -> Option<TapSide> {
        // 64 chunks of 1024 stereo frames: over a second of slack for the writer
        let (tx, rx) = crossbeam_channel::bounded::<Chunk>(64);
        let dropped = Arc::new(AtomicU64::new(0));
        let d2 = dropped.clone();
        let p2 = path.clone();
        let started = std::thread::Builder::new().name("audio-tap".into()).spawn(move || {
            if let Err(e) = write_tap(&p2, rx, &t, &d2, rate, ch, device_rate) {
                eprintln!("sound tap {}: {e}", p2.display());
            }
        });
        if started.is_err() {
            return None;
        }
        eprintln!("sound: tap to {}", path.display());
        let cap = (1024 * ch).min(CHUNK) / ch * ch;
        Some(TapSide { tx, cur: Chunk::empty(), cap, dropped })
    }

    /// Copy interleaved floats into chunks; a full chunk goes to the writer (never waits).
    fn push(&mut self, buf: &[f32]) {
        let mut i = 0;
        while i < buf.len() {
            let n = (self.cap - self.cur.n).min(buf.len() - i);
            self.cur.data[self.cur.n..self.cur.n + n].copy_from_slice(&buf[i..i + n]);
            self.cur.n += n;
            i += n;
            if self.cur.n == self.cap {
                let full = std::mem::replace(&mut self.cur, Chunk::empty());
                if let Err(TrySendError::Full(_)) = self.tx.try_send(full) {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
}

/// The callback's side of the taps: before the conversion (`MUSIC_EDITOR_TAP`), after it
/// (`MUSIC_EDITOR_TAP_DEVICE`), and the timings.
struct Taps {
    before: Option<TapSide>,
    after: Option<TapSide>,
    t: Arc<Timings>,
    rate: u32,
    last: Option<Instant>,
}

impl Taps {
    fn from_env(rate: u32, ch: usize) -> Option<Taps> {
        let path = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty()).map(PathBuf::from);
        let (b, a) = (path("MUSIC_EDITOR_TAP"), path("MUSIC_EDITOR_TAP_DEVICE"));
        if b.is_none() && a.is_none() {
            return None;
        }
        let t = Arc::new(Timings { min_buffer: AtomicU64::new(u64::MAX), ..Timings::default() });
        let before = b.and_then(|p| TapSide::start(p, SR, 2, t.clone(), rate));
        let after = a.and_then(|p| TapSide::start(p, rate, ch, t.clone(), rate));
        Some(Taps { before, after, t, rate, last: None })
    }

    /// 48 kHz stereo, before the conversion.
    fn before(&mut self, buf: &[f32]) {
        if let Some(s) = self.before.as_mut() {
            s.push(buf);
        }
    }

    /// The device buffer.
    fn after(&mut self, buf: &[f32]) {
        if let Some(s) = self.after.as_mut() {
            s.push(buf);
        }
    }

    fn timing(&mut self, t0: Instant, frames: usize) {
        let now = Instant::now();
        let took = now.duration_since(t0).as_nanos() as u64;
        let budget = frames as f64 / self.rate as f64 * 1e9;
        let t = &self.t;
        t.callbacks.fetch_add(1, Ordering::Relaxed);
        t.frames.fetch_add(frames as u64, Ordering::Relaxed);
        t.min_buffer.fetch_min(frames as u64, Ordering::Relaxed);
        t.max_buffer.fetch_max(frames as u64, Ordering::Relaxed);
        t.max_ns.fetch_max(took, Ordering::Relaxed);
        if took as f64 > budget {
            t.over.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(l) = self.last {
            if t0.duration_since(l).as_nanos() as f64 > 1.5 * budget {
                t.late.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.last = Some(t0);
    }
}

/// The writer: a 32-bit float WAV with its sizes kept current, and the timings once a second.
fn write_tap(path: &std::path::Path, rx: Receiver<Chunk>, t: &Timings, dropped: &AtomicU64, rate: u32, ch: usize, device_rate: u32) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(&wav_header(0, rate, ch))?;
    let mut floats: u64 = 0;
    let mut last = Instant::now();
    let mut bytes = Vec::with_capacity(4 * CHUNK);
    loop {
        let done = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(c) => {
                bytes.clear();
                for x in &c.data[..c.n] {
                    bytes.extend_from_slice(&x.to_le_bytes());
                }
                f.write_all(&bytes)?;
                floats += c.n as u64;
                false
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => false,
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => true,
        };
        if done || last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            let frames = floats / ch as u64;
            let pos = f.stream_position()?;
            f.seek(SeekFrom::Start(0))?;
            f.write_all(&wav_header(frames, rate, ch))?;
            f.seek(SeekFrom::Start(pos))?;
            f.flush()?;
            let calls = t.callbacks.load(Ordering::Relaxed);
            let min_b = t.min_buffer.load(Ordering::Relaxed);
            let stats = serde_json::json!({
                "device_rate": device_rate,
                "tap_rate": rate,
                "tap_channels": ch,
                "tap_frames": frames,
                "callbacks": calls,
                "device_frames": t.frames.load(Ordering::Relaxed),
                "buffer_frames": [if min_b == u64::MAX { 0 } else { min_b }, t.max_buffer.load(Ordering::Relaxed)],
                "max_callback_ms": t.max_ns.load(Ordering::Relaxed) as f64 / 1e6,
                "over_budget": t.over.load(Ordering::Relaxed),
                "late": t.late.load(Ordering::Relaxed),
                "dropped_chunks": dropped.load(Ordering::Relaxed),
            });
            let mut js = path.as_os_str().to_owned();
            js.push(".json");
            let _ = std::fs::write(PathBuf::from(js), serde_json::to_string_pretty(&stats).unwrap_or_default());
        }
        if done {
            break;
        }
    }
    Ok(())
}

fn wav_header(frames: u64, rate: u32, ch: usize) -> [u8; 44] {
    let block = 4 * ch as u32;
    let data = (frames * block as u64).min(u32::MAX as u64 - 36) as u32;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&3u16.to_le_bytes()); // IEEE float
    h[22..24].copy_from_slice(&(ch as u16).to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * block).to_le_bytes());
    h[32..34].copy_from_slice(&(block as u16).to_le_bytes());
    h[34..36].copy_from_slice(&32u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}
