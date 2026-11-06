//! Writes takes to WAV files from the input stream.
//!
//! `WriterCore` is the whole logic and needs no thread: you feed it the input stream's stereo
//! frames in order and give it commands that name input frames ("start take 3 at frame
//! 480000", "stop it at 960000"). It keeps the last `HISTORY_S` seconds, so a start that is
//! already in the past (a negative latency offset, a late control thread) still gets its first
//! frames; frames from before the stream began, or from before the history, are written as
//! silence so the file keeps its length and its alignment. A take with no end yet stays
//! `LAG_S` behind the stream, so a stop that arrives a little late still finds its end
//! unwritten. `WriterThread` runs a core on its own thread, reading the capture ring.
//!
//! Files are 32-bit float or 24-bit integer WAV. The header is brought up to date once a
//! second, so a crash leaves a file that opens. A 24-bit file clips at full scale; float
//! files hold the input as it came.

use crate::ring::{Chunk, FrameConsumer};
use hound::{SampleFormat, WavSpec, WavWriter};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// How much past input the writer keeps for starts that are already behind it.
pub const HISTORY_S: f64 = 3.0;
/// How far a take with no end yet stays behind the stream, in seconds.
pub const LAG_S: f64 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavFormat {
    Float32,
    Int24,
}

#[derive(Clone, Debug)]
pub enum WriterCmd {
    /// Begin a take at input frame `index` (may be negative or in the past).
    Start { id: u32, path: PathBuf, index: i64, format: WavFormat, mono: bool },
    /// End take `id` before input frame `index` (exclusive); the file then holds
    /// `index - start` frames.
    Stop { id: u32, index: i64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct FinishedFile {
    pub id: u32,
    pub path: PathBuf,
    pub frames: u64,
    /// Frames were lost between the device and the writer inside this take (the file has
    /// silence there).
    pub damaged: bool,
    /// Frames of the take that came from before the writer's history or the stream's start;
    /// they are silence.
    pub padded_frames: u64,
    /// The take was cut short because the writer stopped before the requested end.
    pub cut_short: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WriterEvent {
    Finished(FinishedFile),
    Failed { id: u32, message: String },
}

struct Active {
    id: u32,
    path: PathBuf,
    /// Absolute input frame of the file's first frame, and of the next frame to write.
    start: i64,
    next: i64,
    end: Option<i64>,
    mono: bool,
    format: WavFormat,
    wav: Option<WavWriter<BufWriter<std::fs::File>>>,
    /// Runs of input frames [from, to) the file holds as silence because they were not available.
    padded_runs: Vec<(i64, i64)>,
    /// Stretches of input frames [from, to) the device lost.
    gaps: Vec<(i64, i64)>,
    since_flush: u64,
    cut_short: bool,
}

pub struct WriterCore {
    rate: u32,
    hist: Vec<f32>,
    hist_frames: i64,
    /// Frames of the input stream fed so far = absolute index of the next frame.
    fed: i64,
    takes: Vec<Active>,
    events: Vec<WriterEvent>,
    /// Losses within the history, for takes that start later and reach back over them.
    recent_gaps: Vec<(i64, i64)>,
}

impl WriterCore {
    pub fn new(sample_rate: u32) -> WriterCore {
        let hist_frames = (HISTORY_S * sample_rate as f64) as i64;
        WriterCore { rate: sample_rate, hist: vec![0.0; 2 * hist_frames as usize], hist_frames, fed: 0, takes: vec![], events: vec![], recent_gaps: vec![] }
    }

    /// Input frames fed so far.
    pub fn fed(&self) -> i64 {
        self.fed
    }

    pub fn take_events(&mut self) -> Vec<WriterEvent> {
        std::mem::take(&mut self.events)
    }

    /// Takes that are open.
    pub fn active_takes(&self) -> usize {
        self.takes.len()
    }

    pub fn command(&mut self, cmd: WriterCmd) {
        match cmd {
            WriterCmd::Start { id, path, index, format, mono } => {
                let spec = WavSpec {
                    channels: if mono { 1 } else { 2 },
                    sample_rate: self.rate,
                    bits_per_sample: if format == WavFormat::Int24 { 24 } else { 32 },
                    sample_format: if format == WavFormat::Int24 { SampleFormat::Int } else { SampleFormat::Float },
                };
                if let Some(dir) = path.parent() {
                    if let Err(e) = std::fs::create_dir_all(dir) {
                        self.events.push(WriterEvent::Failed { id, message: format!("{}: {e}", dir.display()) });
                        return;
                    }
                }
                match WavWriter::create(&path, spec) {
                    Ok(w) => {
                        let gaps = self.recent_gaps.iter().copied().filter(|g| g.1 > index).collect();
                        self.takes.push(Active { id, path, start: index, next: index, end: None, mono, format, wav: Some(w), padded_runs: vec![], gaps, since_flush: 0, cut_short: false });
                        let k = self.takes.len() - 1;
                        self.write_up_to(k, self.fed);
                        self.finish_done();
                    }
                    Err(e) => self.events.push(WriterEvent::Failed { id, message: format!("{}: {e}", path.display()) }),
                }
            }
            WriterCmd::Stop { id, index } => {
                let fed = self.fed;
                if let Some(k) = self.takes.iter().position(|t| t.id == id) {
                    self.takes[k].end = Some(index.max(self.takes[k].start));
                    self.write_up_to(k, fed);
                }
                self.finish_done();
            }
        }
    }

    /// Append stereo frames (interleaved) to the input stream.
    pub fn feed(&mut self, interleaved: &[f32]) {
        let n = interleaved.len() / 2;
        let h = self.hist_frames;
        for (i, f) in interleaved.chunks_exact(2).enumerate() {
            let slot = ((self.fed + i as i64) % h) as usize;
            self.hist[2 * slot] = f[0];
            self.hist[2 * slot + 1] = f[1];
        }
        self.fed += n as i64;
        let fed = self.fed;
        for k in 0..self.takes.len() {
            self.write_up_to(k, fed);
        }
        self.finish_done();
    }

    /// The device lost `lost` frames here: the stream continues after silence, and the takes
    /// that are recording are marked damaged.
    pub fn gap(&mut self, lost: u32) {
        let mut left = lost as usize;
        let zeros = vec![0f32; 2 * 4096];
        let g = (self.fed, self.fed + lost as i64);
        let keep_from = self.fed - self.hist_frames;
        self.recent_gaps.retain(|r| r.1 > keep_from);
        self.recent_gaps.push(g);
        for t in self.takes.iter_mut() {
            t.gaps.push(g);
        }
        while left > 0 {
            let n = left.min(4096);
            self.feed(&zeros[..2 * n]);
            left -= n;
        }
    }

    /// End every take at the frames fed so far.
    pub fn finish_all(&mut self) {
        let fed = self.fed;
        for t in self.takes.iter_mut() {
            t.cut_short = t.end.map(|e| e > fed).unwrap_or(false);
            t.end = Some(t.end.map(|e| e.min(fed)).unwrap_or(fed).max(t.start));
        }
        for k in 0..self.takes.len() {
            self.write_up_to(k, fed);
        }
        self.finish_done();
    }

    fn sample_at(&self, i: i64) -> Option<(f32, f32)> {
        if i < 0 || i < self.fed - self.hist_frames {
            return None;
        }
        let slot = (i % self.hist_frames) as usize;
        Some((self.hist[2 * slot], self.hist[2 * slot + 1]))
    }

    /// Write the take's frames from `next` up to `fed` (and its end, if set).
    fn write_up_to(&mut self, k: usize, fed: i64) {
        let lag = (LAG_S * self.rate as f64) as i64;
        let hi = match self.takes[k].end {
            Some(e) => fed.min(e),
            None => fed - lag,
        };
        let mut i = self.takes[k].next;
        if self.takes[k].wav.is_none() || i >= hi {
            return;
        }
        let mut failed: Option<String> = None;
        while i < hi {
            let s = self.sample_at(i);
            let (l, r) = s.unwrap_or((0.0, 0.0));
            let t = &mut self.takes[k];
            if s.is_none() {
                match t.padded_runs.last_mut() {
                    Some(run) if run.1 == i => run.1 = i + 1,
                    _ => t.padded_runs.push((i, i + 1)),
                }
            }
            let w = t.wav.as_mut().unwrap();
            let res = match t.format {
                WavFormat::Float32 => w.write_sample(l).and_then(|_| if t.mono { Ok(()) } else { w.write_sample(r) }),
                WavFormat::Int24 => w.write_sample(to_i24(l)).and_then(|_| if t.mono { Ok(()) } else { w.write_sample(to_i24(r)) }),
            };
            if let Err(e) = res {
                failed = Some(e.to_string());
                break;
            }
            i += 1;
        }
        let rate = self.rate as u64;
        let t = &mut self.takes[k];
        t.since_flush += (i - t.next).max(0) as u64;
        t.next = i;
        if failed.is_none() && t.since_flush >= rate {
            t.since_flush = 0;
            if let Err(e) = t.wav.as_mut().unwrap().flush() {
                failed = Some(e.to_string());
            }
        }
        if let Some(m) = failed {
            self.events.push(WriterEvent::Failed { id: t.id, message: format!("{}: {m}", t.path.display()) });
            t.wav = None;
        }
    }

    fn finish_done(&mut self) {
        let fed = self.fed;
        let mut k = 0;
        while k < self.takes.len() {
            let done = {
                let t = &self.takes[k];
                t.wav.is_none() || t.end.map(|e| t.next >= e && e <= fed).unwrap_or(false)
            };
            if done {
                let mut t = self.takes.remove(k);
                let mut frames = (t.next - t.start).max(0) as u64;
                // the part of the take that stays: [start, kept_end)
                let kept_end = t.end.map(|e| e.min(t.next)).unwrap_or(t.next).max(t.start);
                let overlap = |a: i64, b: i64| (b.min(kept_end) - a.max(t.start)).max(0);
                let padded: u64 = t.padded_runs.iter().map(|r| overlap(r.0, r.1) as u64).sum();
                let damaged = t.gaps.iter().any(|g| overlap(g.0, g.1) > 0);
                if let Some(w) = t.wav.take() {
                    let mut res = w.finalize().map_err(|e| e.to_string());
                    // The stop arrived after the file already ran past it (the writer was
                    // held up for longer than the lag): cut the file back to the stop.
                    if res.is_ok() {
                        if let Some(e) = t.end {
                            let keep = (e - t.start).max(0) as u64;
                            if keep < frames {
                                res = trim_wav(&t.path, keep);
                                frames = keep;
                            }
                        }
                    }
                    match res {
                        Ok(()) => self.events.push(WriterEvent::Finished(FinishedFile { id: t.id, path: t.path.clone(), frames, damaged, padded_frames: padded, cut_short: t.cut_short })),
                        Err(e) => self.events.push(WriterEvent::Failed { id: t.id, message: format!("{}: {e}", t.path.display()) }),
                    }
                }
            } else {
                k += 1;
            }
        }
    }
}

/// Rewrite a finished WAV file with only its first `frames` frames. Streams through a
/// temporary file next to it, then replaces the original.
pub fn trim_wav(path: &Path, frames: u64) -> Result<(), String> {
    let tmp = path.with_extension("wav.trim");
    let result = (|| -> Result<(), String> {
        let mut r = hound::WavReader::open(path).map_err(|e| e.to_string())?;
        let spec = r.spec();
        let n = frames * spec.channels as u64;
        let mut w = WavWriter::create(&tmp, spec).map_err(|e| e.to_string())?;
        match spec.sample_format {
            SampleFormat::Float => {
                for s in r.samples::<f32>().take(n as usize) {
                    w.write_sample(s.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                }
            }
            SampleFormat::Int => {
                for s in r.samples::<i32>().take(n as usize) {
                    w.write_sample(s.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                }
            }
        }
        w.finalize().map_err(|e| e.to_string())?;
        drop(r);
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// A signed 24-bit sample from a float.
pub fn to_i24(x: f32) -> i32 {
    (x.clamp(-1.0, 1.0) as f64 * 8388607.0).round() as i32
}

/// A `WriterCore` on its own thread, fed from the capture ring.
pub struct WriterThread {
    cmd: Sender<WriterCmd>,
    events: Receiver<WriterEvent>,
    fed: Arc<AtomicI64>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl WriterThread {
    pub fn spawn(sample_rate: u32, mut ring: FrameConsumer) -> WriterThread {
        let (cmd_tx, cmd_rx) = channel::<WriterCmd>();
        let (ev_tx, ev_rx) = channel::<WriterEvent>();
        let fed = Arc::new(AtomicI64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (fed2, stop2) = (fed.clone(), stop.clone());
        let join = std::thread::Builder::new()
            .name("recording-writer".into())
            .spawn(move || {
                let mut core = WriterCore::new(sample_rate);
                let mut buf = vec![0f32; 2 * 8192];
                loop {
                    let stopping = stop2.load(Ordering::Acquire);
                    while let Ok(c) = cmd_rx.try_recv() {
                        core.command(c);
                    }
                    let mut got = false;
                    loop {
                        match ring.read(&mut buf) {
                            Chunk::Frames(n) => {
                                core.feed(&buf[..2 * n]);
                                got = true;
                            }
                            Chunk::Gap(l) => {
                                core.gap(l);
                                got = true;
                            }
                            Chunk::Empty => break,
                        }
                    }
                    fed2.store(core.fed(), Ordering::Release);
                    for e in core.take_events() {
                        let _ = ev_tx.send(e);
                    }
                    if stopping && !got {
                        while let Ok(c) = cmd_rx.try_recv() {
                            core.command(c);
                        }
                        core.finish_all();
                        for e in core.take_events() {
                            let _ = ev_tx.send(e);
                        }
                        break;
                    }
                    if !got {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            })
            .expect("spawn the writer thread");
        WriterThread { cmd: cmd_tx, events: ev_rx, fed, stop, join: Some(join) }
    }

    pub fn send(&self, cmd: WriterCmd) {
        let _ = self.cmd.send(cmd);
    }
    pub fn try_event(&self) -> Option<WriterEvent> {
        self.events.try_recv().ok()
    }
    /// Input frames the writer has consumed.
    pub fn fed(&self) -> i64 {
        self.fed.load(Ordering::Acquire)
    }

    /// Stop the thread after it has written everything waiting; ends open takes.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for WriterThread {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Read a take back as stereo frames (a mono file comes back with both sides equal). For the
/// loopback analysis and tests.
pub fn read_take(path: &Path) -> Result<(Vec<[f32; 2]>, u32), String> {
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = r.spec();
    let ch = spec.channels as usize;
    let samples: Vec<f32> = match spec.sample_format {
        SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>(),
        SampleFormat::Int => {
            let scale = 1.0 / ((1i64 << (spec.bits_per_sample - 1)) - 1) as f32;
            r.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()
        }
    }
    .map_err(|e| format!("{}: {e}", path.display()))?;
    let frames = samples.chunks_exact(ch).map(|f| [f[0], f[ch.min(2) - 1]]).collect();
    Ok((frames, spec.sample_rate))
}
