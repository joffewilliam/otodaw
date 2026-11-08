//! Sample preview: decode a file, fit it to the song's tempo and key, and play it through the
//! app's sound device next to the song.
//!
//! Three parts, none of them blocks the UI or the audio thread:
//! - `Previewer` is the control side. `play` and `stop` return at once; a worker thread decodes,
//!   converts to 48 kHz, stretches and tunes (cached), and queues the voice.
//! - `PreviewMixer` is the audio side. The device callback calls `mix` after the song's mixer
//!   (`src-tauri/src/audio.rs`). It adds the voice at the preview gain (-6 dB) and never
//!   allocates, locks or frees.
//! - `fit` works out the stretch ratio and the semitones from a library record and the song.

use super::library::{key_score, parse_key_query, Record};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender, TryRecvError};
use engine::{stretch::stretch, AudioData};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The player's rate. Voices are made at this rate.
pub const SR: u32 = 48000;
/// Previews are quiet by default.
pub const PREVIEW_GAIN_DB: f32 = -6.0;
/// A file longer than this plays its first part only.
pub const MAX_SECONDS: f64 = 60.0;
/// Fade in at the start of a voice, and fade out when it stops, in frames (1.3 ms, 10 ms).
const FADE_IN: u32 = 64;
const FADE_OUT: u32 = 480;
/// Decoded voices kept for a repeat click, in bytes.
const CACHE_BYTES: usize = 128 << 20;

// ------------------------------------------------------------------------------------ fit

/// What the song asks of a preview.
#[derive(Clone, Debug, PartialEq)]
pub struct SongRef {
    pub bpm: f64,
    /// `F minor`, `Bb`, ... (the song file's key). Empty: no key.
    pub key: String,
}

/// How to change a sample to fit the song.
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    /// Output length over input length (1: the tempo is kept).
    pub ratio: f64,
    /// Semitones, 0 when the key is kept.
    pub semitones: i32,
    /// A short description for the list (`140 to 120 BPM, +2 st`), empty when nothing changes.
    pub text: String,
}

impl Fit {
    pub fn none() -> Fit {
        Fit { ratio: 1.0, semitones: 0, text: String::new() }
    }
    pub fn changes_audio(&self) -> bool {
        (self.ratio - 1.0).abs() > 0.001 || self.semitones != 0
    }
}

/// The ratio that brings `sample_bpm` to `song_bpm`, taking the double-time or half-time reading
/// when it is nearer (a 140 loop in a 70 song plays as it is, like `find` ranks it).
fn tempo_ratio(sample_bpm: f64, song_bpm: f64) -> f64 {
    let r = sample_bpm / song_bpm;
    [r, r * 2.0, r / 2.0].into_iter().min_by(|a, b| a.ln().abs().partial_cmp(&b.ln().abs()).unwrap()).unwrap()
}

/// The shift in -6..=6 that brings pitch class `from` to `to`.
fn nearest_shift(from: i32, to: i32) -> i32 {
    (to - from + 6).rem_euclid(12) - 6
}

/// Semitones that bring a loop's key to the song's: its root onto the song's root, or onto the
/// root of the relative major or minor when that is nearer (or the loop's mode asks for it).
fn loop_shift(rec: &Record, qpc: i32, qmode: Option<&str>) -> i32 {
    let Some(root) = rec.key_root.as_deref() else { return 0 };
    let names = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let Some(spc) = names.iter().position(|n| *n == root).map(|p| p as i32) else { return 0 };
    let rel = |mode: &str| if mode == "minor" { (qpc + 3).rem_euclid(12) } else { (qpc + 9).rem_euclid(12) };
    let mut targets: Vec<i32> = vec![];
    match (rec.key_mode.as_deref(), qmode) {
        (Some(m), Some(q)) => targets.push(if m == q { qpc } else { rel(q) }),
        (Some(_), None) | (None, None) => {
            targets.push(qpc);
            targets.push(rel("minor"));
            targets.push(rel("major"));
        }
        (None, Some(q)) => {
            targets.push(qpc);
            targets.push(rel(q));
        }
    }
    targets.into_iter().map(|t| nearest_shift(spc, t)).min_by_key(|s| s.abs()).unwrap_or(0)
}

/// What to do to `rec` so it plays in the song's tempo and key. A sample with no tempo keeps its
/// speed; one with no key keeps its pitch; drums keep both.
pub fn fit(rec: &Record, song: &SongRef) -> Fit {
    let mut ratio = 1.0;
    let mut st = 0;
    let mut parts: Vec<String> = vec![];
    if rec.kind == "loop" {
        if let (Some(b), true) = (rec.bpm, song.bpm > 0.0) {
            if b > 0.0 {
                ratio = tempo_ratio(b, song.bpm);
                if (ratio - 1.0).abs() > 0.001 {
                    parts.push(format!("{} to {} BPM", fmt_g(b), fmt_g(song.bpm)));
                } else {
                    ratio = 1.0;
                }
            }
        }
    }
    if !song.key.is_empty() && rec.key_root.is_some() {
        if let Ok((qpc, qmode)) = parse_key_query(&song.key.replace("minor", "m").replace("major", "M")) {
            st = match rec.kind.as_str() {
                "one_shot" => {
                    let (s, t, _) = key_score(rec, qpc, qmode);
                    if s > 0.0 {
                        t.unwrap_or(0)
                    } else {
                        0
                    }
                }
                "loop" => loop_shift(rec, qpc, qmode),
                _ => 0,
            };
            if st != 0 {
                parts.push(format!("{st:+} st"));
            }
        }
    }
    Fit { ratio, semitones: st, text: parts.join(", ") }
}

fn fmt_g(v: f64) -> String {
    if (v - v.round()).abs() < 0.005 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

// ------------------------------------------------------------------------------------ decode

/// A decoded file: stereo at its own rate.
#[derive(Debug)]
pub struct Decoded {
    pub sr: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

/// Decode a WAV file (8, 16, 24 and 32-bit integer, 32-bit float; any number of channels, the
/// first two are used) and stop after `max_s` seconds.
pub fn decode_wav(path: &Path, max_s: f64) -> Result<Decoded, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{name}: {e}"))?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let max_frames = (max_s * spec.sample_rate as f64) as usize;
    let want = (r.duration() as usize).min(max_frames);
    let mut left = Vec::with_capacity(want);
    let mut right = Vec::with_capacity(want);
    let mut push = |frame: &[f32]| {
        left.push(frame[0]);
        right.push(if ch > 1 { frame[1] } else { frame[0] });
    };
    let mut frame = vec![0f32; ch];
    let mut i = 0usize;
    let mut done = 0usize;
    let mut each = |v: f32| {
        frame[i] = v;
        i += 1;
        if i == ch {
            i = 0;
            done += 1;
            push(&frame);
        }
        done < want
    };
    match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, 32) => {
            for s in r.samples::<f32>() {
                if !each(s.map_err(|e| format!("{name}: {e}"))?) {
                    break;
                }
            }
        }
        (hound::SampleFormat::Int, bits @ 8..=32) => {
            let k = 1.0 / (1u64 << (bits - 1)) as f32;
            for s in r.samples::<i32>() {
                if !each(s.map_err(|e| format!("{name}: {e}"))? as f32 * k) {
                    break;
                }
            }
        }
        (f, b) => return Err(format!("{name}: {b}-bit {f:?} audio can't be previewed")),
    }
    Ok(Decoded { sr: spec.sample_rate, left, right })
}

/// Decode an MP3, AIFF, FLAC or Ogg Vorbis file (symphonia) and stop after `max_s` seconds. The
/// first two channels are used.
fn decode_other(path: &Path, ext: &str, max_s: f64) -> Result<Decoded, String> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::errors::Error;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;

    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let fail = |e: &dyn std::fmt::Display| format!("{name}: {e}");
    let file = std::fs::File::open(path).map_err(|e| fail(&e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let mut format = symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).map_err(|e| fail(&e))?;
    let track = format.default_track(TrackType::Audio).ok_or_else(|| fail(&"it has no sound"))?;
    let track_id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or_else(|| fail(&"it has no sound"))?;
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default()).map_err(|e| fail(&e))?;

    let (mut left, mut right): (Vec<f32>, Vec<f32>) = (vec![], vec![]);
    let mut sr = 0u32;
    let mut max_frames = usize::MAX;
    let mut buf: Vec<f32> = vec![];
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) | Err(Error::ResetRequired) => break,
            // a file that breaks half way plays what was read
            Err(e) if left.is_empty() => return Err(fail(&e)),
            Err(_) => break,
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(b) => {
                let ch = b.spec().channels().count().max(1);
                if sr == 0 {
                    sr = b.spec().rate();
                    max_frames = (max_s * sr as f64) as usize;
                }
                buf.resize(b.samples_interleaved(), 0.0);
                b.copy_to_slice_interleaved(&mut buf);
                for f in buf.chunks_exact(ch) {
                    left.push(f[0]);
                    right.push(if ch > 1 { f[1] } else { f[0] });
                }
                if left.len() >= max_frames {
                    break;
                }
            }
            Err(Error::DecodeError(_)) | Err(Error::IoError(_)) => continue,
            Err(e) if left.is_empty() => return Err(fail(&e)),
            Err(_) => break,
        }
    }
    if left.is_empty() || sr == 0 {
        return Err(fail(&"it has no sound"));
    }
    left.truncate(max_frames);
    right.truncate(max_frames);
    Ok(Decoded { sr, left, right })
}

/// The length of an audio file in seconds, from its header where it has one (WAV, and the
/// containers that state their frame count), else by decoding it (up to 15 minutes).
pub fn audio_seconds(path: &Path) -> Result<f64, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "wav" || ext == "wave" {
        if let Ok(r) = hound::WavReader::open(path) {
            let sr = r.spec().sample_rate;
            if sr > 0 {
                return Ok(r.duration() as f64 / sr as f64);
            }
        }
    } else {
        use symphonia::core::formats::probe::Hint;
        use symphonia::core::formats::{FormatOptions, TrackType};
        use symphonia::core::io::MediaSourceStream;
        use symphonia::core::meta::MetadataOptions;
        if let Ok(file) = std::fs::File::open(path) {
            let mss = MediaSourceStream::new(Box::new(file), Default::default());
            let mut hint = Hint::new();
            hint.with_extension(&ext);
            if let Ok(format) = symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()) {
                if let Some(t) = format.default_track(TrackType::Audio) {
                    let sr = t.codec_params.as_ref().and_then(|p| p.audio()).and_then(|a| a.sample_rate);
                    if let (Some(n), Some(sr)) = (t.num_frames, sr) {
                        if sr > 0 && n > 0 {
                            return Ok(n as f64 / sr as f64);
                        }
                    }
                }
            }
        }
    }
    let d = decode_file(path, 900.0)?;
    Ok(d.left.len() as f64 / d.sr.max(1) as f64)
}

/// Decode by file type: WAV, MP3, AIFF, FLAC and Ogg.
pub fn decode_file(path: &Path, max_s: f64) -> Result<Decoded, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "wav" | "wave" => decode_wav(path, max_s),
        "mp3" | "aif" | "aiff" | "aifc" | "flac" | "ogg" => decode_other(path, &ext, max_s),
        e => Err(format!("{} files can't be previewed yet", e.to_uppercase())),
    }
}

/// Convert to 48 kHz.
pub fn to_48k(d: Decoded) -> (Vec<f32>, Vec<f32>) {
    if d.sr == SR {
        return (d.left, d.right);
    }
    let n_in = d.left.len();
    let n_out = (n_in as f64 * SR as f64 / d.sr as f64).round() as usize;
    let mut rs = crate::resample::Resampler::new(d.sr, SR);
    let (mut l, mut r) = (vec![0f32; n_out], vec![0f32; n_out]);
    let mut pos = 0usize;
    let mut out = vec![0f32; 2 * 1024];
    let mut done = 0usize;
    while done < n_out {
        let n = (n_out - done).min(1024);
        let o = &mut out[..2 * n];
        rs.process(o, 2, |buf| {
            for f in buf.chunks_exact_mut(2) {
                // past the end the source is silence, so the filter tail rings out
                f[0] = d.left.get(pos).copied().unwrap_or(0.0);
                f[1] = d.right.get(pos).copied().unwrap_or(0.0);
                pos += 1;
            }
        });
        for i in 0..n {
            l[done + i] = o[2 * i];
            r[done + i] = o[2 * i + 1];
        }
        done += n;
    }
    (l, r)
}

// ------------------------------------------------------------------------------------ voices

/// Audio ready to play: stereo at 48 kHz.
pub struct Buf {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl Buf {
    pub fn frames(&self) -> usize {
        self.left.len()
    }
    fn bytes(&self) -> usize {
        self.frames() * 8
    }
}

struct Voice {
    buf: Arc<Buf>,
    seq: u64,
    pos: usize,
    looping: bool,
    gain: f32,
    /// Fade multiplier now, and its step per frame (positive: in, negative: out).
    env: f32,
    step: f32,
    started: bool,
}

enum Msg {
    /// Start a voice. `total` is the length of the finished audio in frames: `buf` may be only its
    /// first part (`Swap` follows).
    Play { buf: Arc<Buf>, seq: u64, looping: bool, gain_db: f32, total: usize },
    /// Replace the audio of voice `seq` with a longer part of the same audio, at the same place.
    Swap { buf: Arc<Buf>, seq: u64, looping: bool, total: usize },
    Stop,
}

/// The change from a part to a longer part (or the whole) is a crossfade of this many frames. The
/// parts are the same audio (the stretch of a start is the start of the stretch), so it is a safety
/// for a swap that comes late.
const SWAP_FADE: usize = 240;

/// What the audio side tells the control side.
pub struct Shared {
    epoch: Instant,
    /// Sequence number of the voice that has played its first block, and when (µs from `epoch`).
    started_seq: AtomicU64,
    started_us: AtomicU64,
    /// The device's output delay, from the stream's timestamps (µs).
    device_us: AtomicU32,
    playing: AtomicBool,
    /// The playing voice's position and length in frames.
    pos: AtomicU64,
    len: AtomicU64,
    /// Bumped by `stop` and by every `play`; a request older than this is dropped.
    generation: AtomicU64,
}

impl Shared {
    fn us(&self) -> u64 {
        self.epoch.elapsed().as_micros() as u64
    }
}

/// The audio side. Lives in the device callback.
pub struct PreviewMixer {
    rx: Receiver<Msg>,
    garbage: Sender<Arc<Buf>>,
    cur: Option<Voice>,
    fading: Option<Voice>,
    shared: Arc<Shared>,
}

impl PreviewMixer {
    /// The device's delay between this callback and the sound (`playback - callback` of the
    /// stream timestamps).
    pub fn set_latency(&self, d: Duration) {
        self.shared.device_us.store(d.as_micros().min(u32::MAX as u128) as u32, Ordering::Relaxed);
    }

    fn throw(&self, v: Voice) {
        let _ = self.garbage.try_send(v.buf);
    }

    /// Add the voice to `out` (interleaved stereo at 48 kHz).
    pub fn mix(&mut self, out: &mut [f32]) {
        loop {
            match self.rx.try_recv() {
                Ok(Msg::Play { buf, seq, looping, gain_db, total }) => {
                    if let Some(old) = self.cur.take() {
                        let mut old = old;
                        old.step = -old.env.max(1e-6) / FADE_OUT as f32;
                        if let Some(prev) = self.fading.replace(old) {
                            self.throw(prev);
                        }
                    }
                    let gain = 10f32.powf(gain_db / 20.0);
                    self.shared.len.store(total.max(buf.frames()) as u64, Ordering::Relaxed);
                    self.cur = Some(Voice { buf, seq, pos: 0, looping, gain, env: 0.0, step: 1.0 / FADE_IN as f32, started: false });
                    self.shared.playing.store(true, Ordering::Relaxed);
                }
                Ok(Msg::Swap { buf, seq, looping, total }) => {
                    // only the voice that is still playing (not one that was stopped or replaced)
                    let live = self.cur.as_ref().map_or(false, |v| v.seq == seq && v.step >= 0.0);
                    if !live {
                        let _ = self.garbage.try_send(buf);
                        continue;
                    }
                    let old = self.cur.take().unwrap();
                    let new = Voice { buf, seq, pos: old.pos, looping, gain: old.gain, env: 0.0, step: 1.0 / SWAP_FADE as f32, started: true };
                    // the old part fades out over the same frames; the new one fades in
                    let mut old = old;
                    old.step = -old.env.max(1e-6) / SWAP_FADE as f32;
                    old.looping = false;
                    if let Some(prev) = self.fading.replace(old) {
                        self.throw(prev);
                    }
                    self.shared.len.store(total.max(new.buf.frames()) as u64, Ordering::Relaxed);
                    self.cur = Some(new);
                }
                Ok(Msg::Stop) => {
                    if let Some(v) = self.cur.as_mut() {
                        v.step = -v.env.max(1e-6) / FADE_OUT as f32;
                    }
                }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        if self.cur.is_none() && self.fading.is_none() {
            return;
        }
        let frames = out.len() / 2;
        let now = self.shared.us();
        for slot in 0..2 {
            let v = if slot == 0 { self.fading.as_mut() } else { self.cur.as_mut() };
            let Some(v) = v else { continue };
            if slot == 1 && !v.started {
                v.started = true;
                self.shared.started_us.store(now, Ordering::Relaxed);
                self.shared.started_seq.store(v.seq, Ordering::Release);
            }
            let n = v.buf.frames();
            let mut finished = false;
            for f in 0..frames {
                if v.pos >= n {
                    if v.looping && n > 0 {
                        v.pos = 0;
                    } else {
                        finished = true;
                        break;
                    }
                }
                v.env = (v.env + v.step).clamp(0.0, 1.0);
                if v.step < 0.0 && v.env <= 0.0 {
                    finished = true;
                    break;
                }
                if v.step > 0.0 && v.env >= 1.0 {
                    v.step = 0.0;
                }
                let g = v.gain * v.env;
                out[2 * f] = (out[2 * f] + v.buf.left[v.pos] * g).clamp(-1.0, 1.0);
                out[2 * f + 1] = (out[2 * f + 1] + v.buf.right[v.pos] * g).clamp(-1.0, 1.0);
                v.pos += 1;
            }
            if slot == 1 {
                self.shared.pos.store(v.pos as u64, Ordering::Relaxed);
            }
            if finished {
                let done = if slot == 0 { self.fading.take() } else { self.cur.take() };
                if let Some(d) = done {
                    self.throw(d);
                }
            }
        }
        if self.cur.is_none() {
            self.shared.playing.store(false, Ordering::Relaxed);
        }
    }
}

// ------------------------------------------------------------------------------------ control

/// A preview to play.
#[derive(Clone, Debug)]
pub struct Request {
    pub id: String,
    pub path: PathBuf,
    pub fit: Fit,
    pub looping: bool,
    pub gain_db: f32,
}

/// What the control side reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The first block of the voice went to the device.
    Started(Started),
    Failed { id: String, error: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Started {
    pub id: String,
    /// Decode, convert, stretch and tune, in ms (0 for a voice already in the cache).
    pub prep_ms: f64,
    /// From the voice being queued to the callback that plays it, in ms.
    pub queue_ms: f64,
    /// The device's output delay, in ms (0 when the stream doesn't say).
    pub device_ms: f64,
    /// `play` to sound: prep + queue + device.
    pub total_ms: f64,
    pub cached: bool,
    pub seconds: f64,
}

struct Job {
    req: Request,
    t0: Instant,
    gen: u64,
}

/// The control side. Cheap to clone.
#[derive(Clone)]
pub struct Previewer {
    jobs: Sender<Job>,
    audio: Sender<Msg>,
    shared: Arc<Shared>,
}

struct Cache {
    items: VecDeque<((PathBuf, u64, i32), Arc<Buf>)>,
    bytes: usize,
}

impl Cache {
    fn get(&mut self, k: &(PathBuf, u64, i32)) -> Option<Arc<Buf>> {
        let i = self.items.iter().position(|(key, _)| key == k)?;
        let it = self.items.remove(i)?;
        let b = it.1.clone();
        self.items.push_back(it);
        Some(b)
    }
    fn put(&mut self, k: (PathBuf, u64, i32), b: Arc<Buf>) {
        self.bytes += b.bytes();
        self.items.push_back((k, b));
        while self.bytes > CACHE_BYTES && self.items.len() > 1 {
            if let Some((_, old)) = self.items.pop_front() {
                self.bytes -= old.bytes();
            }
        }
    }
}

/// Make the two sides. `on_event` runs on the worker thread.
pub fn new(on_event: impl Fn(Event) + Send + 'static) -> (Previewer, PreviewMixer) {
    let shared = Arc::new(Shared {
        epoch: Instant::now(),
        started_seq: AtomicU64::new(0),
        started_us: AtomicU64::new(0),
        device_us: AtomicU32::new(0),
        playing: AtomicBool::new(false),
        pos: AtomicU64::new(0),
        len: AtomicU64::new(0),
        generation: AtomicU64::new(0),
    });
    let (atx, arx) = bounded::<Msg>(16);
    let (gtx, grx) = bounded::<Arc<Buf>>(32);
    let (jtx, jrx) = unbounded::<Job>();
    let mixer = PreviewMixer { rx: arx, garbage: gtx, cur: None, fading: None, shared: shared.clone() };
    let sh = shared.clone();
    let audio = atx.clone();
    std::thread::Builder::new()
        .name("preview".into())
        .spawn(move || worker(jrx, atx, grx, sh, on_event))
        .expect("the preview thread starts");
    (Previewer { jobs: jtx, audio, shared }, mixer)
}

impl Previewer {
    /// Start a preview. Returns at once; the sound follows when the file is ready.
    pub fn play(&self, req: Request) {
        let gen = self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.jobs.send(Job { req, t0: Instant::now(), gen });
    }

    /// Stop the preview, also one still being prepared.
    pub fn stop(&self) {
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        let _ = self.audio.try_send(Msg::Stop);
    }

    pub fn playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    /// Position and length of the voice in seconds.
    pub fn position(&self) -> (f64, f64) {
        (self.shared.pos.load(Ordering::Relaxed) as f64 / SR as f64, self.shared.len.load(Ordering::Relaxed) as f64 / SR as f64)
    }
}

/// The first part of a long file that needs a stretch or a tune is this long (source seconds); the
/// sound starts when that part is ready.
const FIRST_PART_S: usize = 3;

/// The source frames of the parts a file of `n` frames is made ready in. Each part is the start of
/// the file; the last is the whole. A part is four times the one before, so a part is ready well
/// before the one playing has run out. A short file is one part.
fn plan_stages(n: usize) -> Vec<usize> {
    let mut v = vec![];
    let mut s = FIRST_PART_S * SR as usize;
    while s + s / 2 < n {
        v.push(s);
        s *= 4;
    }
    v.push(n);
    v
}

/// The stretch and tune of the first `n` frames of `base`. The stretch of a start is the start of
/// the stretch of the whole, up to the last few thousand frames, so a longer part can replace a
/// shorter one while it plays.
fn fit_part(base: &Buf, n: usize, fit: &Fit) -> Result<Arc<Buf>, String> {
    let data = AudioData::stereo(base.left[..n].to_vec(), base.right[..n].to_vec());
    let s = stretch(&data, fit.ratio, fit.semitones as f64, SR as f64)?;
    Ok(Arc::new(Buf { left: s.left().to_vec(), right: s.right().to_vec() }))
}

type Key = (PathBuf, u64, i32);

/// What `prepare` made.
enum Prepared {
    /// All of it.
    Whole { buf: Arc<Buf>, cached: bool },
    /// The first part; `rest` are the source sizes of the parts still to make.
    Part { first: Arc<Buf>, base: Arc<Buf>, rest: Vec<usize>, total: usize },
}

fn prepare(req: &Request, raw: &Mutex<Cache>, fitted: &Mutex<Cache>) -> Result<Prepared, String> {
    let key: Key = (req.path.clone(), req.fit.ratio.to_bits(), req.fit.semitones);
    if let Some(b) = fitted.lock().unwrap().get(&key) {
        return Ok(Prepared::Whole { buf: b, cached: true });
    }
    let raw_key: Key = (req.path.clone(), 1f64.to_bits(), 0);
    let cached_raw = raw.lock().unwrap().get(&raw_key);
    let was_cached = cached_raw.is_some();
    let base = match cached_raw {
        Some(b) => b,
        None => {
            let (l, r) = to_48k(decode_file(&req.path, MAX_SECONDS)?);
            if l.is_empty() {
                return Err("The file is empty.".into());
            }
            let b = Arc::new(Buf { left: l, right: r });
            raw.lock().unwrap().put(raw_key, b.clone());
            b
        }
    };
    if !req.fit.changes_audio() {
        return Ok(Prepared::Whole { buf: base, cached: was_cached });
    }
    let stages = plan_stages(base.frames());
    let first = fit_part(&base, stages[0], &req.fit)?;
    if stages.len() == 1 {
        fitted.lock().unwrap().put(key, first.clone());
        return Ok(Prepared::Whole { buf: first, cached: false });
    }
    let total = (base.frames() as f64 * req.fit.ratio).round() as usize;
    Ok(Prepared::Part { first, base, rest: stages[1..].to_vec(), total })
}

/// The longer parts of a voice that started from its first part.
struct Upgrade {
    base: Arc<Buf>,
    rest: Vec<usize>,
    fit: Fit,
    key: Key,
    looping: bool,
    seq: u64,
    gen: u64,
    total: usize,
}

/// Makes the longer parts, one voice at a time (the newest request first), and sends each to the
/// audio side. Work for a voice that was stopped or replaced is dropped between parts.
fn upgrader(jobs: Receiver<Upgrade>, audio: Sender<Msg>, fitted: Arc<Mutex<Cache>>, sh: Arc<Shared>) {
    while let Ok(mut up) = jobs.recv() {
        while let Ok(newer) = jobs.try_recv() {
            up = newer;
        }
        let last = up.rest.len() - 1;
        for (i, n) in up.rest.iter().enumerate() {
            if up.gen != sh.generation.load(Ordering::SeqCst) {
                break;
            }
            let Ok(buf) = fit_part(&up.base, *n, &up.fit) else { break };
            if i == last {
                fitted.lock().unwrap().put(up.key.clone(), buf.clone());
            }
            if up.gen != sh.generation.load(Ordering::SeqCst) {
                break;
            }
            let mut msg = Msg::Swap { buf, seq: up.seq, looping: up.looping && i == last, total: up.total };
            // the audio side takes messages every block; wait a little if its queue is full
            for _ in 0..50 {
                match audio.try_send(msg) {
                    Ok(()) => break,
                    Err(crossbeam_channel::TrySendError::Full(m)) => {
                        msg = m;
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => return,
                }
            }
        }
    }
}

fn worker(jobs: Receiver<Job>, audio: Sender<Msg>, garbage: Receiver<Arc<Buf>>, sh: Arc<Shared>, on_event: impl Fn(Event)) {
    let raw = Mutex::new(Cache { items: VecDeque::new(), bytes: 0 });
    let fitted = Arc::new(Mutex::new(Cache { items: VecDeque::new(), bytes: 0 }));
    let (utx, urx) = unbounded::<Upgrade>();
    {
        let (a, f, s) = (audio.clone(), fitted.clone(), sh.clone());
        std::thread::Builder::new().name("preview-parts".into()).spawn(move || upgrader(urx, a, f, s)).expect("the preview parts thread starts");
    }
    let mut seq = 0u64;
    while let Ok(mut job) = jobs.recv() {
        // only the newest request matters
        while let Ok(newer) = jobs.try_recv() {
            job = newer;
        }
        while garbage.try_recv().is_ok() {}
        if job.gen != sh.generation.load(Ordering::SeqCst) {
            continue;
        }
        let t_prep = Instant::now();
        let prepared = match prepare(&job.req, &raw, &fitted) {
            Ok(x) => x,
            Err(error) => {
                on_event(Event::Failed { id: job.req.id.clone(), error });
                continue;
            }
        };
        let prep_ms = t_prep.elapsed().as_secs_f64() * 1000.0;
        if job.gen != sh.generation.load(Ordering::SeqCst) {
            continue; // stopped, or another click, while it was being prepared
        }
        seq += 1;
        let queued = Instant::now();
        let (buf, cached, looping, total, more) = match prepared {
            Prepared::Whole { buf, cached } => {
                let total = buf.frames();
                (buf, cached, job.req.looping, total, None)
            }
            Prepared::Part { first, base, rest, total } => (first, false, false, total, Some((base, rest))),
        };
        let seconds = total as f64 / SR as f64;
        if audio.try_send(Msg::Play { buf, seq, looping, gain_db: job.req.gain_db, total }).is_err() {
            on_event(Event::Failed { id: job.req.id.clone(), error: "The sound output isn't taking audio.".into() });
            continue;
        }
        // wait for the device callback that plays the first block
        let deadline = Instant::now() + Duration::from_millis(1500);
        while sh.started_seq.load(Ordering::Acquire) != seq {
            if Instant::now() > deadline || job.gen != sh.generation.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        if sh.started_seq.load(Ordering::Acquire) == seq {
            // the instant of the callback that played the first block
            let callback = sh.epoch + Duration::from_micros(sh.started_us.load(Ordering::Relaxed));
            let ms = |a: Instant, b: Instant| b.saturating_duration_since(a).as_secs_f64() * 1000.0;
            let queue_ms = ms(queued, callback);
            let device_ms = sh.device_us.load(Ordering::Relaxed) as f64 / 1000.0;
            let total_ms = ms(job.t0, callback) + device_ms;
            on_event(Event::Started(Started { id: job.req.id.clone(), prep_ms, queue_ms, device_ms, total_ms, cached, seconds }));
        }
        if let Some((base, rest)) = more {
            let key: Key = (job.req.path.clone(), job.req.fit.ratio.to_bits(), job.req.fit.semitones);
            let _ = utx.send(Upgrade { base, rest, fit: job.req.fit.clone(), key, looping: job.req.looping, seq, gen: job.gen, total });
        }
    }
}

/// Drive a mixer the way a device does: blocks of `block` frames every `block / 48000` s, until
/// `stop` is set. For tests and the timing check without a sound card.
pub fn run_fake_device(mut mixer: PreviewMixer, block: usize, stop: Arc<AtomicBool>, sink: Arc<Mutex<Vec<f32>>>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let period = Duration::from_secs_f64(block as f64 / SR as f64);
        let mut next = Instant::now();
        let mut buf = vec![0f32; 2 * block];
        mixer.set_latency(period * 2);
        while !stop.load(Ordering::Relaxed) {
            buf.fill(0.0);
            mixer.mix(&mut buf);
            sink.lock().unwrap().extend_from_slice(&buf);
            next += period;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn rec(kind: &str, ty: &str, bpm: Option<f64>, key: Option<(&str, Option<&str>)>) -> Record {
        Record {
            id: "p/x".into(),
            name: "x".into(),
            pack: "p".into(),
            kind: kind.into(),
            ty: Some(ty.into()),
            bpm,
            key_root: key.map(|k| k.0.to_string()),
            key_mode: key.and_then(|k| k.1.map(String::from)),
            ai_ok: true,
            ..Default::default()
        }
    }

    fn song(bpm: f64, key: &str) -> SongRef {
        SongRef { bpm, key: key.into() }
    }

    #[test]
    fn a_loop_follows_the_song_tempo() {
        let f = fit(&rec("loop", "drum_loop", Some(140.0), None), &song(120.0, "F minor"));
        assert!((f.ratio - 140.0 / 120.0).abs() < 1e-9);
        assert_eq!((f.semitones, f.text.as_str()), (0, "140 to 120 BPM"));
        // a loop at the song's tempo is not touched
        assert!(!fit(&rec("loop", "drum_loop", Some(120.0), None), &song(120.0, "")).changes_audio());
        // double time: a 140 loop in a 70 song plays as it is
        let f = fit(&rec("loop", "drum_loop", Some(140.0), None), &song(70.0, ""));
        assert_eq!(f.ratio, 1.0);
        // half time: a 70 loop in a 140 song
        assert_eq!(fit(&rec("loop", "drum_loop", Some(70.0), None), &song(140.0, "")).ratio, 1.0);
        // 100 into 140 stretches (0.714) rather than doubling (1.43): 1.43 and 0.714 are equally far
        let f = fit(&rec("loop", "music_loop", Some(100.0), None), &song(140.0, ""));
        assert!(f.ratio > 0.7 && f.ratio < 1.45);
    }

    #[test]
    fn a_one_shot_is_tuned_to_the_song_key() {
        // an F one-shot in F minor stays; in G minor it goes up 2
        let r = rec("one_shot", "808", None, Some(("F", None)));
        assert_eq!(fit(&r, &song(140.0, "F minor")).semitones, 0);
        assert_eq!(fit(&r, &song(140.0, "G minor")).semitones, 2);
        assert_eq!(fit(&r, &song(140.0, "G minor")).text, "+2 st");
        // the nearest way: F down to E is -1
        let f = fit(&r, &song(140.0, "E minor"));
        assert_eq!(f.semitones, -1);
        // no key in the song, or none in the sample: nothing changes
        assert_eq!(fit(&r, &song(140.0, "")), Fit::none());
        assert_eq!(fit(&rec("one_shot", "kick", None, None), &song(140.0, "G minor")), Fit::none());
        // the relative key is a match
        let a = rec("one_shot", "bass", None, Some(("D", Some("minor"))));
        assert_eq!(fit(&a, &song(140.0, "F major")).semitones, 0);
    }

    #[test]
    fn a_loop_moves_to_the_nearest_compatible_key() {
        // an A minor loop in an F minor song: same mode, so the root goes to the root: A to F is -4
        let l = rec("loop", "music_loop", Some(120.0), Some(("A", Some("minor"))));
        assert_eq!(fit(&l, &song(120.0, "F minor")).semitones, 5 - 9);
        // a loop with no mode: nearest of the song's root and the relative root
        let l = rec("loop", "music_loop", Some(120.0), Some(("A", None)));
        assert_eq!(fit(&l, &song(120.0, "F minor")).semitones, -1);
        // same key: no shift
        let l = rec("loop", "music_loop", Some(120.0), Some(("F", Some("minor"))));
        assert_eq!(fit(&l, &song(120.0, "F minor")).semitones, 0);
        // a major loop in a minor song goes to the relative major: C major in A minor stays
        let l = rec("loop", "music_loop", Some(120.0), Some(("C", Some("major"))));
        assert_eq!(fit(&l, &song(120.0, "A minor")).semitones, 0);
    }

    fn write_wav(path: &Path, sr: u32, ch: u16, bits: u16, f: impl Fn(usize) -> f32, frames: usize) {
        let spec = hound::WavSpec { channels: ch, sample_rate: sr, bits_per_sample: bits, sample_format: if bits == 32 { hound::SampleFormat::Float } else { hound::SampleFormat::Int } };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for n in 0..frames {
            for c in 0..ch {
                let v = f(n) * if c == 1 { -1.0 } else { 1.0 };
                if bits == 32 {
                    w.write_sample(v).unwrap();
                } else {
                    w.write_sample((v * ((1i64 << (bits - 1)) - 1) as f32) as i32).unwrap();
                }
            }
        }
        w.finalize().unwrap();
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("browser_preview_{}_{}", name, std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sine(hz: f64, sr: f64) -> impl Fn(usize) -> f32 {
        move |n| (0.5 * (2.0 * std::f64::consts::PI * hz * n as f64 / sr).sin()) as f32
    }

    #[test]
    fn wav_files_decode_in_every_common_format() {
        let d = tmp("decode");
        for (name, ch, bits) in [("m16", 1u16, 16u16), ("s16", 2, 16), ("s24", 2, 24), ("f32", 2, 32), ("m8", 1, 8)] {
            let p = d.join(format!("{name}.wav"));
            write_wav(&p, 44100, ch, bits, sine(1000.0, 44100.0), 4410);
            let x = decode_wav(&p, 10.0).unwrap();
            assert_eq!((x.sr, x.left.len()), (44100, 4410), "{name}");
            let peak = x.left.iter().fold(0f32, |m, v| m.max(v.abs()));
            assert!((peak - 0.5).abs() < if bits == 8 { 0.02 } else { 0.001 }, "{name}: peak {peak}");
            // a mono file plays on both sides; a stereo file keeps its sides
            let want = if ch == 1 { 1.0 } else { -1.0 };
            assert!((x.right[20] / x.left[20] - want).abs() < 0.02 || x.left[20].abs() < 0.01, "{name}");
        }
        // only the first max_s seconds
        let x = decode_wav(&d.join("s16.wav"), 0.05).unwrap();
        assert_eq!(x.left.len(), 2205);
        assert!(decode_file(&d.join("nothing.mp3"), 1.0).unwrap_err().starts_with("nothing.mp3:"));
        assert!(decode_wav(&d.join("nothing.wav"), 1.0).is_err());
        assert_eq!(decode_file(&d.join("x.xyz"), 1.0).unwrap_err(), "XYZ files can't be previewed yet");
    }

    #[test]
    fn audio_seconds_from_the_header_or_by_decoding() {
        let d = tmp("seconds");
        let p = d.join("a.wav");
        write_wav(&p, 44100, 2, 24, sine(500.0, 44100.0), 66150);
        assert!((audio_seconds(&p).unwrap() - 1.5).abs() < 1e-9);
        let a = d.join("b.aiff");
        write_aiff(&a, 24000, sine(500.0, 48000.0));
        assert!((audio_seconds(&a).unwrap() - 0.5).abs() < 1e-3);
        assert!(audio_seconds(&d.join("none.mp3")).is_err());
    }

    /// A 16-bit big-endian stereo AIFF at 48 kHz.
    fn write_aiff(path: &Path, frames: usize, f: impl Fn(usize) -> f32) {
        let mut data = vec![];
        for n in 0..frames {
            let v = (f(n) * 32767.0) as i16;
            data.extend_from_slice(&v.to_be_bytes());
            data.extend_from_slice(&(-v).to_be_bytes());
        }
        let mut comm = vec![];
        comm.extend_from_slice(&2i16.to_be_bytes());
        comm.extend_from_slice(&(frames as u32).to_be_bytes());
        comm.extend_from_slice(&16i16.to_be_bytes());
        // 48000 as an 80-bit extended float
        comm.extend_from_slice(&[0x40, 0x0E, 0xBB, 0x80, 0, 0, 0, 0, 0, 0]);
        let mut ssnd = vec![0u8; 8];
        ssnd.extend_from_slice(&data);
        let mut body = b"AIFF".to_vec();
        body.extend_from_slice(b"COMM");
        body.extend_from_slice(&(comm.len() as u32).to_be_bytes());
        body.extend_from_slice(&comm);
        body.extend_from_slice(b"SSND");
        body.extend_from_slice(&(ssnd.len() as u32).to_be_bytes());
        body.extend_from_slice(&ssnd);
        let mut file = b"FORM".to_vec();
        file.extend_from_slice(&(body.len() as u32).to_be_bytes());
        file.extend_from_slice(&body);
        std::fs::write(path, file).unwrap();
    }

    #[test]
    fn an_aiff_file_decodes_with_both_sides() {
        let d = tmp("aiff");
        let p = d.join("a.aif");
        write_aiff(&p, 4800, sine(1000.0, 48000.0));
        let x = decode_file(&p, 10.0).unwrap();
        assert_eq!((x.sr, x.left.len(), x.right.len()), (48000, 4800, 4800));
        let peak = x.left.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.001, "peak {peak}");
        assert!((x.right[20] + x.left[20]).abs() < 1e-3);
        // only the first max_s seconds
        assert_eq!(decode_file(&p, 0.01).unwrap().left.len(), 480);
        // a file that isn't audio says so
        let bad = d.join("bad.aif");
        std::fs::write(&bad, b"not audio at all, just some text").unwrap();
        assert!(decode_file(&bad, 1.0).unwrap_err().starts_with("bad.aif:"));
    }

    /// The library's own MP3 files (skipped when the tools folder or its index is missing).
    #[test]
    fn the_librarys_mp3_files_decode() {
        use crate::browser::library::Library;
        let Ok(st) = crate::settings::Settings::load() else {
            eprintln!("SKIPPED: no settings file");
            return;
        };
        let index = Library::index_path(&st.tools);
        let Ok(lib) = Library::load(&index) else {
            eprintln!("SKIPPED: no sample index at {}", index.display());
            return;
        };
        let mp3: Vec<&str> = lib.records.iter().filter_map(|r| r.path.as_deref()).filter(|p| p.to_lowercase().ends_with(".mp3") && Path::new(p).exists()).collect();
        if mp3.is_empty() {
            eprintln!("SKIPPED: no mp3 files in the library");
            return;
        }
        for p in &mp3 {
            let x = decode_file(Path::new(p), 60.0).unwrap_or_else(|e| panic!("{p}: {e}"));
            let peak = x.left.iter().fold(0f32, |m, v| m.max(v.abs()));
            assert!(x.left.len() > 100 && x.sr >= 8000 && peak > 0.001 && peak <= 1.5, "{p}: {} frames at {} Hz, peak {peak}", x.left.len(), x.sr);
        }
        eprintln!("{} mp3 files decode", mp3.len());
    }

    #[test]
    fn a_file_is_converted_to_48k() {
        let d = tmp("rate");
        let p = d.join("a.wav");
        write_wav(&p, 44100, 2, 16, sine(1000.0, 44100.0), 44100);
        let (l, r) = to_48k(decode_wav(&p, 10.0).unwrap());
        assert_eq!(l.len(), 48000);
        assert_eq!(r.len(), 48000);
        let want = sine(1000.0, 48000.0);
        let err = (200..l.len() - 200).map(|n| (l[n] - want(n)).abs()).fold(0f32, f32::max);
        assert!(err < 2e-3, "max error {err}");
    }

    /// Run a fake device and collect what it plays.
    struct Rig {
        pv: Previewer,
        events: mpsc::Receiver<Event>,
        stop: Arc<AtomicBool>,
        sink: Arc<Mutex<Vec<f32>>>,
        dev: Option<std::thread::JoinHandle<()>>,
    }

    impl Rig {
        fn new(block: usize) -> Rig {
            let (tx, rx) = mpsc::channel();
            let tx = Mutex::new(tx);
            let (pv, mixer) = new(move |e| {
                let _ = tx.lock().unwrap().send(e);
            });
            let stop = Arc::new(AtomicBool::new(false));
            let sink = Arc::new(Mutex::new(vec![]));
            let dev = Some(run_fake_device(mixer, block, stop.clone(), sink.clone()));
            Rig { pv, events: rx, stop, sink, dev }
        }
        fn wait(&self) -> Event {
            self.events.recv_timeout(Duration::from_secs(10)).expect("an event")
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(d) = self.dev.take() {
                let _ = d.join();
            }
        }
    }

    fn req(id: &str, p: &Path, fit: Fit, looping: bool) -> Request {
        Request { id: id.into(), path: p.to_path_buf(), fit, looping, gain_db: PREVIEW_GAIN_DB }
    }

    #[test]
    fn a_preview_plays_at_minus_6_db_and_stops_with_a_fade() {
        let d = tmp("play");
        let p = d.join("tone.wav");
        write_wav(&p, 48000, 2, 16, |_| 0.8, 48000);
        let rig = Rig::new(512);
        rig.pv.play(req("a", &p, Fit::none(), false));
        let Event::Started(s) = rig.wait() else { panic!("not started") };
        assert_eq!(s.id, "a");
        assert!(!s.cached);
        std::thread::sleep(Duration::from_millis(100));
        {
            let out = rig.sink.lock().unwrap();
            let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
            // 0.8 at -6 dB = 0.401
            assert!((peak - 0.8 * 10f32.powf(-6.0 / 20.0)).abs() < 0.005, "peak {peak}");
        }
        assert!(rig.pv.playing());
        rig.pv.stop();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!rig.pv.playing());
        let out = rig.sink.lock().unwrap();
        let last = out.iter().rposition(|v| v.abs() > 0.1).unwrap();
        let tail = out[last..].iter().position(|v| v.abs() < 1e-4).unwrap() / 2;
        assert!(tail < 600, "the voice fades out in about 10 ms, {tail} frames");
        // the right channel is the left, as the file is two equal channels of 0.8 (right is inverted by write_wav)
        assert!(out[2 * (last / 2) + 1].abs() > 0.1);
    }

    #[test]
    fn a_new_click_replaces_the_voice_and_a_stop_cancels_a_pending_one() {
        let d = tmp("replace");
        let a = d.join("a.wav");
        let b = d.join("b.wav");
        write_wav(&a, 48000, 1, 16, |_| 0.5, 96000);
        write_wav(&b, 48000, 1, 16, |_| 0.25, 96000);
        let rig = Rig::new(256);
        rig.pv.play(req("a", &a, Fit::none(), false));
        assert!(matches!(rig.wait(), Event::Started(s) if s.id == "a"));
        rig.pv.play(req("b", &b, Fit::none(), false));
        assert!(matches!(rig.wait(), Event::Started(s) if s.id == "b"));
        // after the crossfade only b is left: 0.25 at -6 dB (wait for the output, not a fixed time)
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let last = {
                let out = rig.sink.lock().unwrap();
                out[out.len() - 2]
            };
            if (last - 0.25 * 0.5012).abs() < 0.005 {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "tail {last}");
            std::thread::sleep(Duration::from_millis(5));
        }
        // play then stop at once: nothing starts
        rig.pv.play(req("c", &a, Fit::none(), false));
        rig.pv.stop();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while rig.pv.playing() {
            assert!(std::time::Instant::now() < deadline, "still playing after stop");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(rig.events.try_recv().is_err());
        assert!(!rig.pv.playing());
    }

    #[test]
    fn a_loop_repeats_and_a_missing_file_reports() {
        let d = tmp("loop");
        let p = d.join("l.wav");
        write_wav(&p, 48000, 1, 16, |n| if n < 100 { 0.9 } else { 0.0 }, 4800);
        let rig = Rig::new(512);
        rig.pv.play(req("l", &p, Fit::none(), true));
        assert!(matches!(rig.wait(), Event::Started(_)));
        std::thread::sleep(Duration::from_millis(400));
        {
            let out = rig.sink.lock().unwrap();
            // 4800 frames is 100 ms: about 4 bursts in 400 ms
            let bursts = out.chunks(2).collect::<Vec<_>>().windows(2).filter(|w| w[0][0].abs() < 0.01 && w[1][0].abs() > 0.1).count();
            assert!(bursts >= 3, "{bursts} bursts");
        }
        assert!(rig.pv.playing());
        rig.pv.stop();
        rig.pv.play(req("gone", &d.join("none.wav"), Fit::none(), false));
        match rig.wait() {
            Event::Failed { id, error } => {
                assert_eq!(id, "gone");
                assert!(error.contains("none.wav"), "{error}");
            }
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn a_fitted_loop_is_stretched_and_a_repeat_click_comes_from_the_cache() {
        let d = tmp("fit");
        let p = d.join("loop.wav");
        write_wav(&p, 48000, 2, 16, sine(220.0, 48000.0), 96000);
        let rig = Rig::new(256);
        let fit = Fit { ratio: 1.25, semitones: 2, text: String::new() };
        rig.pv.play(req("x", &p, fit.clone(), false));
        let Event::Started(s) = rig.wait() else { panic!() };
        assert!((s.seconds - 2.5).abs() < 0.01, "{} s", s.seconds);
        assert!(!s.cached);
        rig.pv.play(req("x", &p, fit, false));
        let Event::Started(s2) = rig.wait() else { panic!() };
        assert!(s2.cached);
        assert!(s2.prep_ms < s.prep_ms + 5.0);
        // the same file without the fit reuses the decoded audio
        rig.pv.play(req("x", &p, Fit::none(), false));
        let Event::Started(s3) = rig.wait() else { panic!() };
        assert!((s3.seconds - 2.0).abs() < 0.01);
    }

    #[test]
    fn a_long_file_is_made_ready_in_growing_parts() {
        let s = SR as usize;
        assert_eq!(plan_stages(2 * s), [2 * s]);
        assert_eq!(plan_stages(4 * s), [4 * s]);
        assert_eq!(plan_stages(9 * s), [3 * s, 9 * s]);
        assert_eq!(plan_stages(27 * s), [3 * s, 12 * s, 27 * s]);
        assert_eq!(plan_stages(60 * s), [3 * s, 12 * s, 60 * s]);
        // every part is the start of the file and the last is all of it
        for n in [1, 1000, 4 * s, 5 * s, 20 * s, 60 * s] {
            let p = plan_stages(n);
            assert_eq!(*p.last().unwrap(), n);
            assert!(p.windows(2).all(|w| w[0] < w[1]));
        }
    }

    #[test]
    fn a_long_file_starts_from_its_first_part_and_goes_on_in_the_whole() {
        let d = tmp("parts");
        let p = d.join("long.wav");
        let noise = |n: usize| (((n * 2654435761usize) >> 7) % 2000) as f32 / 4000.0 - 0.25 + 0.2 * (n as f32 * 0.02).sin();
        write_wav(&p, 48000, 2, 16, noise, 288000);
        let fit = Fit { ratio: 1.2, semitones: -2, text: String::new() };
        let (l, r) = to_48k(decode_file(&p, 60.0).unwrap());
        let want = fit_part(&Buf { left: l, right: r }, 288000, &fit).unwrap();
        let rig = Rig::new(256);
        rig.pv.play(req("long", &p, fit.clone(), false));
        let Event::Started(s) = rig.wait() else { panic!("not started") };
        assert!((s.seconds - 7.2).abs() < 0.01, "{} s", s.seconds);
        assert!(!s.cached);
        // the first part is 3 s of the file, 3.6 s of sound: play past its end
        let t = Instant::now();
        let first = |out: &[f32]| out.iter().position(|v| v.abs() > 1e-9).map(|i| i / 2);
        loop {
            {
                let out = rig.sink.lock().unwrap();
                if first(&out).map_or(false, |f| out.len() / 2 >= f + 192000) {
                    break;
                }
            }
            assert!(t.elapsed() < Duration::from_secs(10), "the sound stopped");
            std::thread::sleep(Duration::from_millis(50));
        }
        let out = rig.sink.lock().unwrap();
        // the device runs before the click: the voice starts at the first sound
        let f0 = first(&out).unwrap();
        let g = 10f32.powf(PREVIEW_GAIN_DB / 20.0);
        // after the fade-in, every frame is the whole file's stretch at -6 dB, also across the swap
        let worst = (200..192000).map(|i| (out[2 * (f0 + i)] - g * want.left[i]).abs()).fold(0f32, f32::max);
        assert!(worst < 2e-4, "differs from the whole stretch by {worst}");
        drop(out);
        // a repeat click is the finished audio from the cache
        rig.pv.stop();
        rig.pv.play(req("long", &p, fit, false));
        let Event::Started(s2) = rig.wait() else { panic!("not started") };
        assert!(s2.cached, "the whole stretch is cached once the last part is made");
        assert!(s2.prep_ms < 5.0, "{} ms", s2.prep_ms);
    }

    /// Time from play to first sound for the library's real files, with the song at 128 BPM in
    /// F minor. Prints the times (run: cargo test -p music-editor-core preview_times -- --ignored
    /// --nocapture); the numbers depend on the machine, so nothing is asserted.
    #[test]
    #[ignore]
    fn preview_times_of_real_files() {
        use crate::browser::library::Library;
        let st = crate::settings::Settings::load().expect("settings");
        let lib = Library::load(&Library::index_path(&st.tools)).expect("index");
        let song = SongRef { bpm: 128.0, key: "F minor".into() };
        let mut loops = vec![];
        let mut shots = vec![];
        for r in lib.records.iter().filter(|r| r.path.as_deref().map_or(false, |p| p.to_lowercase().ends_with(".wav") && Path::new(p).exists())) {
            if r.kind == "loop" && r.bpm.is_some() && loops.len() < 6 && r.length_s.unwrap_or(0.0) > 8.0 && r.length_s.unwrap_or(0.0) < 40.0 {
                loops.push(r);
            } else if r.kind == "one_shot" && r.key_root.is_some() && shots.len() < 6 {
                shots.push(r);
            }
        }
        let rig = Rig::new(256);
        for r in loops.iter().chain(shots.iter()) {
            let f = fit(r, &song);
            rig.pv.play(req(&r.id, Path::new(r.path.as_deref().unwrap()), f.clone(), r.kind == "loop"));
            let Event::Started(s) = rig.wait() else { panic!() };
            eprintln!("{:>8} {:6.1} s  fit [{}]  prep {:7.1} ms  total {:7.1} ms", r.kind, r.length_s.unwrap_or(0.0), f.text, s.prep_ms, s.total_ms);
        }
    }
}
