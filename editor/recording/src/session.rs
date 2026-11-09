//! Audio recording sessions: start position, punch in and out, loop recording, count-in.
//!
//! A `RecordPlan` says what to record. `Recorder::arm` takes the plan, `Recorder::start` seeks
//! the engine to the count-in and plays, and `Recorder::poll` (call it on the UI timer) reads
//! the output callback's ticks (`clock`) to find where in the input stream each take starts and
//! ends, and tells the writer thread. The recorder never touches the audio callbacks.
//!
//! **Timeline.** Everything the plan names is on the audible timeline: the frame the player
//! hears. A bar is a frame range through the tempo map (`RecordPlan::from_bars`, bars counted
//! from 1 as the song file counts them).
//!
//! **Takes.** A take holds the player's sound for the timeline range [start, end). The file
//! starts `latency` frames after the input frame the tick pairing gives for the range's first
//! frame, so the take lines up with the music (`latency`). A take reports `timeline_start` =
//! the range start: place the file's first frame there.
//!
//! **Pairing.** Each tick pairs the audible position with the input count. Their difference
//! moves by up to one input buffer from tick to tick (the two callbacks aren't in step), so the
//! recorder uses the median over the last 2 seconds of ticks. A take starts once 1 second of
//! ticks is in, and the writer's history (3 seconds) reaches back for the frames before that.
//!
//! **Punch.** With `punch = Some((in, out))` a take covers only that range. Without a punch the
//! take runs from `play_from` until `stop`.
//!
//! **Loop.** With `loop_range` the engine loops and every pass makes one take (a pass that
//! starts in the middle, like the first one when `play_from` is inside the loop, makes a
//! shorter take). With a punch inside the loop, each pass records the punch range.
//!
//! **Count-in.** The transport starts `count_in_bars` bars before `play_from`. The bars before
//! `play_from` play as the song has them (nothing, before bar 1), and the metronome (set it to
//! "count-in only") clicks. Recording starts at `play_from`.
//!
//! The engine wraps its playhead at the loop end, and the audible position trails the playhead
//! by the graph latency: after a wrap the position reads the loop start minus that latency while
//! the speakers still play the last frames of the pass. The recorder ends a pass when the
//! position reaches the loop start, so every pass covers the loop range on the timeline.

use crate::clock::{SyncEntry, SyncReader};
use crate::latency::LatencyState;
use crate::metronome;
use crate::writer::{FinishedFile, WavFormat, WriterCmd, WriterEvent, WriterThread};
use engine::{DeviceId, Engine, TempoMap};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Seconds of ticks the pairing median looks at.
const WINDOW_S: f64 = 2.0;
/// Seconds of ticks needed before a take starts. The writer keeps `HISTORY_S` of input, which
/// covers this plus the latency.
const MIN_S: f64 = 1.0;

#[derive(Clone, Debug)]
pub struct RecordPlan {
    /// Timeline frame where recording starts (and the music, after the count-in).
    pub play_from: i64,
    /// Timeline frame the transport starts at: `play_from` minus the count-in.
    pub transport_start: i64,
    pub count_in_bars: u32,
    /// Record only this range [in, out).
    pub punch: Option<(i64, i64)>,
    /// Loop range [a, b); every pass is a take.
    pub loop_range: Option<(i64, i64)>,
    pub folder: PathBuf,
    /// Files are `<name>_take001.wav` and so on.
    pub name: String,
    pub format: WavFormat,
    /// Write one channel (the left) instead of two.
    pub mono: bool,
}

impl RecordPlan {
    /// A plan from bars (1-based, as the song file counts them). `punch_bars` and `loop_bars`
    /// are first and last bar, both included.
    pub fn from_bars(tempo: &TempoMap, start_bar: i64, punch_bars: Option<(i64, i64)>, loop_bars: Option<(i64, i64)>, count_in_bars: u32, folder: &Path, name: &str) -> RecordPlan {
        let range = |(a, b): (i64, i64)| (tempo.frame_of_bar(a - 1), tempo.frame_of_bar(b));
        let play_from = tempo.frame_of_bar(start_bar - 1);
        RecordPlan::from_frames(tempo, play_from, punch_bars.map(range), loop_bars.map(range), count_in_bars, folder, name)
    }

    pub fn from_frames(tempo: &TempoMap, play_from: i64, punch: Option<(i64, i64)>, loop_range: Option<(i64, i64)>, count_in_bars: u32, folder: &Path, name: &str) -> RecordPlan {
        let beat = tempo.beat_of_frame(play_from as f64);
        let (num, den) = tempo.sig_at_beat(beat);
        let bar_beats = num as f64 * 4.0 / den as f64;
        let transport_start = if count_in_bars == 0 { play_from } else { tempo.frame_of_beat(beat - count_in_bars as f64 * bar_beats).round() as i64 };
        RecordPlan { play_from, transport_start, count_in_bars, punch, loop_range, folder: folder.to_path_buf(), name: name.to_string(), format: WavFormat::Float32, mono: false }
    }

    pub fn format(mut self, f: WavFormat) -> RecordPlan {
        self.format = f;
        self
    }
    pub fn mono(mut self, mono: bool) -> RecordPlan {
        self.mono = mono;
        self
    }
}

/// A recorded take.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub id: u32,
    pub path: PathBuf,
    /// The timeline frame of the file's first frame.
    pub timeline_start: i64,
    pub frames: u64,
    pub sample_rate: u32,
    pub channels: u16,
    /// 0 for the first pass of a loop recording, 1 for the next, and so on.
    pub pass: u32,
    /// The latency compensation applied to this take, in frames.
    pub latency_frames: i64,
    /// Input frames were lost while it recorded; the file has silence there.
    pub damaged: bool,
    /// Frames of the file that are silence because the input stream had not begun (or the
    /// writer's history did not reach back far enough).
    pub padded_frames: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RecorderEvent {
    /// A take began at this timeline frame.
    TakeStarted { id: u32, timeline_frame: i64 },
    TakeFinished(Take),
    /// The punch-out frame passed (without a loop, the session is over; stop the transport).
    PunchedOut,
    /// The transport stopped or jumped while recording (the take ended there).
    Interrupted,
    Failed(String),
}

struct ActiveRec {
    id: u32,
    latency: i64,
    start_timeline: i64,
    /// `woff` when the take began.
    start_woff: i64,
    /// The Start command has gone to the writer.
    started: bool,
}

struct Meta {
    start_timeline: i64,
    latency: i64,
    pass: u32,
    mono: bool,
    path: PathBuf,
}

struct State {
    plan: RecordPlan,
    /// Audible end of the previous playing tick.
    prev_end: Option<i64>,
    pass: u32,
    /// The punch range of this pass has been recorded.
    pass_done: bool,
    active: Option<ActiveRec>,
    over: bool,
    /// Added to the audible position to get the position as if the loop had not wrapped.
    woff: i64,
    /// Unwrapped position minus input count, per playing tick.
    window: VecDeque<(i64, u32)>,
    /// Frames the ticks in `window` cover.
    window_frames: i64,
    /// After a wrap, the reported position where the new pass begins: the loop start. Until
    /// then the speakers still play the end of the last pass (the graph latency).
    defer: Option<i64>,
}

impl State {
    fn median(&self) -> i64 {
        let mut v: Vec<i64> = self.window.iter().map(|w| w.0).collect();
        v.sort_unstable();
        v.get(v.len() / 2).copied().unwrap_or(0)
    }
}

pub struct Recorder {
    writer: WriterThread,
    sync: SyncReader,
    latency: Arc<LatencyState>,
    sample_rate: u32,
    state: Option<State>,
    metas: Vec<(u32, Meta)>,
    takes: Vec<Take>,
    next_id: u32,
    events: Vec<RecorderEvent>,
}

impl Recorder {
    /// `capture` is the input stream's capture ring; the writer thread starts reading it now.
    pub fn new(sample_rate: u32, capture: crate::ring::FrameConsumer, sync: SyncReader, latency: Arc<LatencyState>) -> Recorder {
        Recorder { writer: WriterThread::spawn(sample_rate, capture), sync, latency, sample_rate, state: None, metas: vec![], takes: vec![], next_id: 1, events: vec![] }
    }

    pub fn latency(&self) -> &Arc<LatencyState> {
        &self.latency
    }

    /// Set the plan. Recording begins when the engine plays through the plan's range; use
    /// `start` to also play.
    pub fn arm(&mut self, plan: RecordPlan) {
        self.sync.clear();
        self.sync.set_loop(plan.loop_range);
        self.state = Some(State { plan, prev_end: None, pass: 0, pass_done: false, active: None, over: false, woff: 0, window: VecDeque::new(), window_frames: 0, defer: None });
    }

    /// Arm, then play from the count-in. `metronome` is the metronome device in the graph, if
    /// any: its count-in end is set to the recording start.
    pub fn start(&mut self, engine: &mut Engine, plan: RecordPlan, metronome: Option<DeviceId>) {
        if let Some(m) = metronome {
            engine.set_param(m, metronome::PARAM_COUNT_IN_END, plan.play_from as f64);
        }
        engine.set_loop(plan.loop_range);
        engine.seek(plan.transport_start);
        self.arm(plan);
        engine.play();
    }

    /// End the recording at the current position and stop the engine.
    pub fn stop(&mut self, engine: &mut Engine) {
        engine.stop();
        self.finish();
    }

    /// End the recording at the last position seen (the transport was stopped elsewhere).
    pub fn finish(&mut self) {
        while let Some(e) = self.sync.pop() {
            self.on_entry(e);
        }
        if let Some(mut st) = self.state.take() {
            if !st.over {
                if let Some(pe) = st.prev_end {
                    self.end_active(&mut st, pe);
                }
                st.over = true;
            }
            self.state = Some(st);
        }
    }

    /// True while a plan is armed and not over.
    pub fn recording(&self) -> bool {
        self.state.as_ref().map(|s| !s.over).unwrap_or(false)
    }

    /// True while a take is open.
    pub fn take_open(&self) -> bool {
        self.state.as_ref().map(|s| s.active.is_some()).unwrap_or(false)
    }

    /// Input frames the writer thread has consumed from the capture ring.
    pub fn writer_fed(&self) -> i64 {
        self.writer.fed()
    }

    /// All the takes finished so far.
    pub fn takes(&self) -> &[Take] {
        &self.takes
    }

    /// Remove a finished take from the list and delete its file.
    pub fn discard_take(&mut self, id: u32) {
        if let Some(k) = self.takes.iter().position(|t| t.id == id) {
            let t = self.takes.remove(k);
            let _ = std::fs::remove_file(&t.path);
        }
    }

    /// Read the ticks and the writer's answers. Returns what happened since the last call.
    pub fn poll(&mut self) -> Vec<RecorderEvent> {
        while let Some(e) = self.sync.pop() {
            self.on_entry(e);
        }
        while let Some(e) = self.writer.try_event() {
            match e {
                WriterEvent::Finished(f) => self.on_file(f),
                WriterEvent::Failed { id, message } => {
                    self.metas.retain(|(i, _)| *i != id);
                    self.events.push(RecorderEvent::Failed(message));
                }
            }
        }
        std::mem::take(&mut self.events)
    }

    fn on_file(&mut self, f: FinishedFile) {
        let Some(k) = self.metas.iter().position(|(i, _)| *i == f.id) else { return };
        let (_, m) = self.metas.remove(k);
        let take = Take {
            id: f.id,
            path: m.path,
            timeline_start: m.start_timeline,
            frames: f.frames,
            sample_rate: self.sample_rate,
            channels: if m.mono { 1 } else { 2 },
            pass: m.pass,
            latency_frames: m.latency,
            damaged: f.damaged,
            padded_frames: f.padded_frames,
        };
        self.takes.push(take.clone());
        self.events.push(RecorderEvent::TakeFinished(take));
    }

    fn unique_path(plan: &RecordPlan, n: u32) -> PathBuf {
        let mut n = n;
        loop {
            let p = plan.folder.join(format!("{}_take{:03}.wav", plan.name, n));
            if !p.exists() {
                return p;
            }
            n += 1;
        }
    }

    fn send_start(&mut self, st: &mut State) {
        let med = st.median();
        let Some(a) = st.active.as_mut() else { return };
        if a.started {
            return;
        }
        a.started = true;
        let idx = a.start_timeline + a.start_woff - med + a.latency;
        let path = self.metas.iter().find(|(i, _)| *i == a.id).map(|(_, m)| m.path.clone()).unwrap();
        self.writer.send(WriterCmd::Start { id: a.id, path, index: idx, format: st.plan.format, mono: st.plan.mono });
    }

    /// End the open take before audible timeline frame `x` of the current pass.
    fn end_active(&mut self, st: &mut State, x: i64) {
        self.send_start(st);
        let med = st.median();
        if let Some(a) = st.active.take() {
            let idx = x + st.woff - med + a.latency;
            self.writer.send(WriterCmd::Stop { id: a.id, index: idx });
        }
    }

    fn on_entry(&mut self, e: SyncEntry) {
        let Some(mut st) = self.state.take() else { return };
        if !st.over {
            self.on_entry_state(&mut st, e);
        }
        self.state = Some(st);
    }

    fn on_entry_state(&mut self, st: &mut State, e: SyncEntry) {
        if !e.playing {
            // the transport stopped: a take that was running ends at the last playing tick
            if st.active.is_some() {
                if let Some(pe) = st.prev_end {
                    self.end_active(st, pe);
                }
                self.events.push(RecorderEvent::Interrupted);
                st.over = true;
            } else if st.prev_end.is_some() {
                // stopped before the take began (in the count-in, or before a punch): the
                // session ends with nothing to keep, or the app stays armed with no way to tell
                self.events.push(RecorderEvent::Interrupted);
                st.over = true;
            }
            st.prev_end = None;
            return;
        }
        let frames = e.frames as i64;
        let rate = self.sample_rate as f64;
        let (p1, q1) = (e.pos_end, e.received as i64);
        let p0 = p1 - frames;
        // The tick is one stretch, or two when the loop wrapped inside it, or one stretch
        // followed by a wrap at its very end.
        enum Shape {
            One,
            WrapInside(i64, i64),
            WrapAtEnd(i64, i64),
            Jump,
        }
        let shape = match st.prev_end {
            None => Shape::One,
            Some(pe) if pe == p0 => Shape::One,
            Some(pe) => match st.plan.loop_range {
                Some((a, b)) => {
                    let (la, lb) = (a - e.graph_latency as i64, b - e.graph_latency as i64);
                    let k = lb - pe;
                    if k > 0 && k < frames && p1 == la + (frames - k) {
                        Shape::WrapInside(la, lb)
                    } else if k == frames && p1 == la {
                        Shape::WrapAtEnd(la, lb)
                    } else {
                        Shape::Jump
                    }
                }
                None => Shape::Jump,
            },
        };
        // the pairing of this tick, on the timeline as if the loop had not wrapped
        let push = |st: &mut State, unwrapped_end: i64| {
            st.window.push_back((unwrapped_end - q1, frames as u32));
            st.window_frames += frames;
            let cap = (WINDOW_S * rate) as i64;
            while st.window_frames > cap && st.window.len() > 1 {
                let (_, f) = st.window.pop_front().unwrap();
                st.window_frames -= f as i64;
            }
        };
        match shape {
            Shape::One => {
                push(st, p1 + st.woff);
                self.stretch(st, p0, p1);
            }
            Shape::WrapInside(la, lb) => {
                let pe = st.prev_end.unwrap();
                push(st, p1 + st.woff + (lb - la));
                self.stretch(st, pe, lb);
                self.wrap(st, la, lb, e.graph_latency as i64);
                self.stretch(st, la, p1);
            }
            Shape::WrapAtEnd(la, lb) => {
                let pe = st.prev_end.unwrap();
                push(st, lb + st.woff);
                self.stretch(st, pe, lb);
                self.wrap(st, la, lb, e.graph_latency as i64);
            }
            Shape::Jump => {
                // a seek: a running take ends where the stream was, and the session is over
                if st.active.is_some() {
                    if let Some(pe) = st.prev_end {
                        self.end_active(st, pe);
                    }
                    self.events.push(RecorderEvent::Interrupted);
                    st.over = true;
                    return;
                }
                st.window.clear();
                st.window_frames = 0;
                st.woff = 0;
                st.defer = None;
                push(st, p1);
                self.segment(st, p0, p1, 0);
            }
        }
        if st.window_frames as f64 >= MIN_S * rate {
            self.send_start(st);
        }
        st.prev_end = Some(p1);
    }

    /// The engine wrapped its playhead from the loop end back to the start. The reported
    /// position jumps to `la` (the loop start minus the graph latency) at once, but the speakers
    /// play the last `latency` frames of the pass first, so the next pass begins at reported
    /// `la + latency`: the loop start.
    fn wrap(&mut self, st: &mut State, la: i64, lb: i64, latency: i64) {
        st.woff += lb - la;
        if latency <= 0 {
            self.cross(st, la);
        } else {
            st.defer = Some(la + latency);
        }
    }

    /// The next pass begins at reported position `x`.
    fn cross(&mut self, st: &mut State, x: i64) {
        self.end_active(st, x);
        st.pass += 1;
        st.pass_done = false;
        st.defer = None;
    }

    /// Reported positions [p0, p1): before a pending pass start they are the end of the last
    /// pass (one loop length later on the timeline), after it the new pass.
    fn stretch(&mut self, st: &mut State, p0: i64, p1: i64) {
        let period = st.plan.loop_range.map(|(a, b)| b - a).unwrap_or(0);
        match st.defer {
            Some(a) if p0 < a => {
                self.segment(st, p0, p1.min(a), period);
                if p1 >= a {
                    self.cross(st, a);
                    if p1 > a {
                        self.segment(st, a, p1, 0);
                    }
                }
            }
            Some(a) => {
                self.cross(st, a);
                self.segment(st, p0, p1, 0);
            }
            None => self.segment(st, p0, p1, 0),
        }
    }

    /// One continuous stretch of reported positions [p0, p1); `shift` turns them into timeline
    /// frames (the plan's frames).
    fn segment(&mut self, st: &mut State, p0: i64, p1: i64, shift: i64) {
        if st.pass_done || st.over {
            return;
        }
        let (t0, t1) = (p0 + shift, p1 + shift);
        let lower = match st.plan.punch {
            Some((i, _)) => i,
            None if st.pass == 0 => st.plan.play_from,
            None => i64::MIN,
        };
        let upper = st.plan.punch.map(|(_, o)| o).unwrap_or(i64::MAX);
        if st.active.is_none() {
            let lo = t0.max(lower);
            let hi = t1.min(upper);
            if lo >= hi {
                return;
            }
            let lat = self.latency.total_frames();
            let id = self.next_id;
            self.next_id += 1;
            let path = Self::unique_path(&st.plan, id);
            self.metas.push((id, Meta { start_timeline: lo, latency: lat, pass: st.pass, mono: st.plan.mono, path }));
            // the input index is reported position + woff; lo is shift frames past the reported one
            st.active = Some(ActiveRec { id, latency: lat, start_timeline: lo, start_woff: st.woff - shift, started: false });
            self.events.push(RecorderEvent::TakeStarted { id, timeline_frame: lo });
        }
        if upper <= t1 && upper != i64::MAX {
            self.end_active(st, upper - shift);
            self.events.push(RecorderEvent::PunchedOut);
            st.pass_done = true;
            if st.plan.loop_range.is_none() {
                st.over = true;
            }
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.writer.shutdown();
    }
}
