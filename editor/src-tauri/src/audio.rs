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

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{Receiver, Sender, TrySendError};
use editor_core::browser::preview::PreviewMixer;
use editor_core::engine::{MixerPort, SR};
use editor_core::resample::Resampler;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Start the device on its own thread (the stream lives there). Returns the device name and rate,
/// or why there is no sound.
///
/// `preview` (the browser's sample preview) is added to the output after the song's player, so a
/// preview is not limited or changed by the song's master.
pub fn start(port: MixerPort, preview: PreviewMixer) -> Result<(String, u32), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("audio-device".into())
        .spawn(move || match open(port, preview) {
            Ok((stream, name, rate)) => {
                let _ = tx.send(Ok((name, rate)));
                // keep the stream alive for the life of the app
                loop {
                    std::thread::park();
                    let _ = &stream;
                }
            }
            Err(e) => {
                let _ = tx.send(Err(e));
            }
        })
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())?
}

fn open(port: MixerPort, preview: PreviewMixer) -> Result<(cpal::Stream, String, u32), String> {
    let host = cpal::default_host();
    let dev = host.default_output_device().ok_or("No sound output")?;
    let name = dev.name().unwrap_or_else(|_| "sound output".into());
    let configs: Vec<_> = dev.supported_output_configs().map_err(|e| format!("{name}: {e}"))?.collect();
    let usable = |c: &&cpal::SupportedStreamConfigRange| c.sample_format() == cpal::SampleFormat::F32 && c.channels() >= 2;
    // 48 kHz when the device takes it, else the device's own rate with conversion
    let cfg = match configs.iter().filter(usable).filter(|c| c.min_sample_rate().0 <= SR && SR <= c.max_sample_rate().0).min_by_key(|c| c.channels()) {
        Some(c) => c.with_sample_rate(cpal::SampleRate(SR)).config(),
        None => {
            let c = configs.iter().filter(usable).min_by_key(|c| c.channels()).ok_or_else(|| format!("{name} has no stereo float output"))?;
            c.with_max_sample_rate().config()
        }
    };
    let ch = cfg.channels as usize;
    let rate = cfg.sample_rate.0;
    let mut tmp = vec![0f32; 2 * 4096];
    let mut rs = (rate != SR).then(|| Resampler::new(SR, rate));
    let gain = output_gain();
    if gain != 1.0 {
        eprintln!("sound: output gain {:.1} dB (MUSIC_EDITOR_OUTPUT_DB)", 20.0 * gain.log10());
    }
    let mut out = Out { port, preview, gain, tap: Tap::from_env(rate) };
    let stream = dev
        .build_output_stream(
            &cfg,
            move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                let t0 = Instant::now();
                // the delay between this callback and the sound, for the preview timing
                let ts = info.timestamp();
                if let Some(d) = ts.playback.duration_since(&ts.callback) {
                    out.preview.set_latency(d);
                }
                let frames = data.len() / ch;
                if let Some(rs) = rs.as_mut() {
                    rs.process(data, ch, |buf| out.fill(buf));
                } else if ch == 2 {
                    out.fill(data);
                } else {
                    let mut done = 0;
                    while done < frames {
                        let n = (frames - done).min(4096);
                        out.fill(&mut tmp[..2 * n]);
                        for i in 0..n {
                            let f = &mut data[(done + i) * ch..(done + i + 1) * ch];
                            f.fill(0.0);
                            f[0] = tmp[2 * i];
                            f[1] = tmp[2 * i + 1];
                        }
                        done += n;
                    }
                }
                if let Some(t) = out.tap.as_mut() {
                    t.timing(t0, frames);
                }
            },
            |e| eprintln!("sound output: {e}"),
            None,
        )
        .map_err(|e| format!("{name}: {e}"))?;
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    Ok((stream, name, rate))
}

/// What the callback plays: the song, then the preview, then the test gain and the tap, as
/// interleaved stereo at 48 kHz.
struct Out {
    port: MixerPort,
    preview: PreviewMixer,
    gain: f32,
    tap: Option<TapSide>,
}

impl Out {
    fn fill(&mut self, buf: &mut [f32]) {
        self.port.process(buf);
        self.preview.mix(buf);
        if self.gain != 1.0 {
            let g = self.gain;
            buf.iter_mut().for_each(|x| *x *= g);
        }
        if let Some(t) = self.tap.as_mut() {
            t.push(buf);
        }
    }
}

/// MUSIC_EDITOR_OUTPUT_DB as a gain (1.0 when unset or not a number).
fn output_gain() -> f32 {
    match std::env::var("MUSIC_EDITOR_OUTPUT_DB").ok().and_then(|v| v.trim().parse::<f32>().ok()) {
        Some(db) if db.is_finite() && db <= 0.0 => 10f32.powf(db / 20.0),
        _ => 1.0,
    }
}

// ---------------------------------------------------------------------- the test tap

/// Frames per chunk the callback hands to the writer.
const CHUNK: usize = 1024;

struct Chunk {
    n: usize,
    data: [f32; 2 * CHUNK],
}

/// Callback timings, written by the callback, read by the writer.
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
    /// Chunks the writer couldn't keep up with (missing from the WAV).
    dropped: AtomicU64,
}

/// The callback's side of the tap.
struct TapSide {
    tx: Sender<Chunk>,
    cur: Chunk,
    t: Arc<Timings>,
    rate: u32,
    last: Option<Instant>,
}

struct Tap;

impl Tap {
    fn from_env(rate: u32) -> Option<TapSide> {
        let path = PathBuf::from(std::env::var("MUSIC_EDITOR_TAP").ok().filter(|v| !v.is_empty())?);
        // 64 chunks of 21 ms: over a second of slack for the writer
        let (tx, rx) = crossbeam_channel::bounded::<Chunk>(64);
        let t = Arc::new(Timings { min_buffer: AtomicU64::new(u64::MAX), ..Timings::default() });
        let t2 = t.clone();
        let p2 = path.clone();
        let started = std::thread::Builder::new().name("audio-tap".into()).spawn(move || {
            if let Err(e) = write_tap(&p2, rx, &t2, rate) {
                eprintln!("sound tap {}: {e}", p2.display());
            }
        });
        if started.is_err() {
            return None;
        }
        eprintln!("sound: tap to {}", path.display());
        Some(TapSide { tx, cur: Chunk { n: 0, data: [0.0; 2 * CHUNK] }, t, rate, last: None })
    }
}

impl TapSide {
    /// Copy interleaved stereo into chunks; a full chunk goes to the writer (never waits).
    fn push(&mut self, buf: &[f32]) {
        let mut i = 0;
        while i < buf.len() / 2 {
            let n = (CHUNK - self.cur.n).min(buf.len() / 2 - i);
            self.cur.data[2 * self.cur.n..2 * (self.cur.n + n)].copy_from_slice(&buf[2 * i..2 * (i + n)]);
            self.cur.n += n;
            i += n;
            if self.cur.n == CHUNK {
                let full = std::mem::replace(&mut self.cur, Chunk { n: 0, data: [0.0; 2 * CHUNK] });
                if let Err(TrySendError::Full(_)) = self.tx.try_send(full) {
                    self.t.dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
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
fn write_tap(path: &std::path::Path, rx: Receiver<Chunk>, t: &Timings, rate: u32) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(&wav_header(0))?;
    let mut frames: u64 = 0;
    let mut last = Instant::now();
    let mut bytes = Vec::with_capacity(8 * CHUNK);
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(c) => {
                bytes.clear();
                for x in &c.data[..2 * c.n] {
                    bytes.extend_from_slice(&x.to_le_bytes());
                }
                f.write_all(&bytes)?;
                frames += c.n as u64;
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
        if last.elapsed() >= Duration::from_secs(1) {
            last = Instant::now();
            let pos = f.stream_position()?;
            f.seek(SeekFrom::Start(0))?;
            f.write_all(&wav_header(frames))?;
            f.seek(SeekFrom::Start(pos))?;
            f.flush()?;
            let calls = t.callbacks.load(Ordering::Relaxed);
            let min_b = t.min_buffer.load(Ordering::Relaxed);
            let stats = serde_json::json!({
                "device_rate": rate,
                "tap_rate": SR,
                "tap_frames": frames,
                "callbacks": calls,
                "device_frames": t.frames.load(Ordering::Relaxed),
                "buffer_frames": [if min_b == u64::MAX { 0 } else { min_b }, t.max_buffer.load(Ordering::Relaxed)],
                "max_callback_ms": t.max_ns.load(Ordering::Relaxed) as f64 / 1e6,
                "over_budget": t.over.load(Ordering::Relaxed),
                "late": t.late.load(Ordering::Relaxed),
                "dropped_chunks": t.dropped.load(Ordering::Relaxed),
            });
            let mut js = path.as_os_str().to_owned();
            js.push(".json");
            let _ = std::fs::write(PathBuf::from(js), serde_json::to_string_pretty(&stats).unwrap_or_default());
        }
    }
    Ok(())
}

fn wav_header(frames: u64) -> [u8; 44] {
    let data = (frames * 8).min(u32::MAX as u64 - 36) as u32;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&3u16.to_le_bytes()); // IEEE float
    h[22..24].copy_from_slice(&2u16.to_le_bytes());
    h[24..28].copy_from_slice(&SR.to_le_bytes());
    h[28..32].copy_from_slice(&(SR * 8).to_le_bytes());
    h[32..34].copy_from_slice(&8u16.to_le_bytes());
    h[34..36].copy_from_slice(&32u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}
