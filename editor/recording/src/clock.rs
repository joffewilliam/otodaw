//! Ties the input stream to the engine's timeline.
//!
//! The input callback counts the frames it has produced (`received`, at the engine's rate). The
//! output callback, right after the engine fills a block, calls `OutputSync::tick`: it records
//! the engine's audible position and the input count at that instant. Both counts advance one
//! frame per frame, so between two ticks any timeline frame maps to an input frame by
//! subtraction. The control thread reads the ticks (`SyncReader`) and works out where a take
//! starts and ends in the input stream.
//!
//! The pairing is only as exact as the two callbacks are in step: an input callback that runs
//! just before or just after the output callback moves the pairing by up to one input buffer.
//! That error is constant while the buffer sizes are, and the loopback measurement
//! (`loopback`) measures it together with the device latency, so the measured round trip
//! includes it.
//!
//! The engine renders in blocks of its own size and hands the callback frames out of a FIFO, so
//! `Shared::position` is the end of the last rendered block, ahead of the last frame the
//! callback delivered by up to a block. The tick counts the frames delivered since the first
//! callback and takes the difference off, so `pos_end` is the position of the callback's last
//! delivered frame whatever the callback size is.
//!
//! The tick pushes 40 bytes into a lock-free queue and does nothing else.

use engine::Shared;
use std::sync::atomic::{fence, AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// One output callback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SyncEntry {
    /// The engine's audible timeline frame after the callback (the playhead minus the graph
    /// latency). The callback's first frame was `pos_end - frames`.
    pub pos_end: i64,
    /// Frames in the callback.
    pub frames: u32,
    /// Input frames produced so far, at the engine's rate, when the callback ended.
    pub received: u64,
    pub playing: bool,
    /// The playing graph's latency in frames. A loop wraps at the loop range minus this.
    pub graph_latency: u32,
    /// Nanoseconds since `now_ns` started, when the callback ended.
    pub ns: u64,
}

/// Nanoseconds on a clock shared by all threads (monotonic, starts at the first call).
pub fn now_ns() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// Create the pair: the output callback's end and the control thread's end. `engine_block` is
/// the engine's block size (`EngineConfig::block`); the output callback must call `tick` for
/// every callback from the first one.
pub fn sync_channel(received: Arc<AtomicU64>, capacity: usize, engine_block: usize) -> (OutputSync, SyncReader) {
    let (tx, rx) = rtrb::RingBuffer::new(capacity);
    now_ns();
    let looping = Arc::new(LoopCell::default());
    (
        OutputSync { tx, taps: Vec::new(), received, lost: Arc::new(AtomicU64::new(0)), block: engine_block.max(1) as u64, delivered: 0, virtual_clock: None, looping: looping.clone(), last_end: None },
        SyncReader { rx, looping },
    )
}

/// The loop range the engine plays, shared between the control thread (which sets it) and the
/// tick (which needs it to place the end of a callback when the loop wraps inside an engine
/// block).
#[derive(Default)]
struct LoopCell {
    /// Odd while a write is in progress.
    seq: AtomicU64,
    on: AtomicBool,
    a: AtomicI64,
    b: AtomicI64,
}

impl LoopCell {
    fn set(&self, r: Option<(i64, i64)>) {
        self.seq.fetch_add(1, Ordering::AcqRel);
        match r {
            Some((a, b)) => {
                self.a.store(a, Ordering::Relaxed);
                self.b.store(b, Ordering::Relaxed);
                self.on.store(true, Ordering::Relaxed);
            }
            None => self.on.store(false, Ordering::Relaxed),
        }
        self.seq.fetch_add(1, Ordering::Release);
    }

    /// The range, or `None` when there is none or it is being written.
    fn get(&self) -> Option<(i64, i64)> {
        let s1 = self.seq.load(Ordering::Acquire);
        if s1 & 1 == 1 {
            return None;
        }
        let (on, a, b) = (self.on.load(Ordering::Relaxed), self.a.load(Ordering::Relaxed), self.b.load(Ordering::Relaxed));
        fence(Ordering::Acquire);
        if self.seq.load(Ordering::Relaxed) != s1 {
            return None;
        }
        on.then_some((a, b))
    }
}

pub struct OutputSync {
    tx: rtrb::Producer<SyncEntry>,
    /// More readers of the same ticks (the MIDI clock).
    taps: Vec<rtrb::Producer<SyncEntry>>,
    received: Arc<AtomicU64>,
    lost: Arc<AtomicU64>,
    block: u64,
    /// Frames delivered by all the callbacks so far.
    delivered: u64,
    /// A clock a simulated device sets, instead of `now_ns`.
    virtual_clock: Option<Arc<AtomicU64>>,
    looping: Arc<LoopCell>,
    /// `pos_end` of the last tick while the transport played.
    last_end: Option<i64>,
}

impl OutputSync {
    fn time(&self) -> u64 {
        match &self.virtual_clock {
            Some(c) => c.load(Ordering::Acquire),
            None => now_ns(),
        }
    }

    /// Stamp the ticks with this clock instead of the real one: for a simulated device that
    /// runs faster than real time (`sim::SimDevice`).
    pub fn use_clock(&mut self, clock: Arc<AtomicU64>) {
        self.virtual_clock = Some(clock);
    }

    /// Call it from the output callback right after `AudioSide::process*` filled `frames`
    /// frames. Audio thread safe.
    pub fn tick(&mut self, shared: &Shared, frames: usize) {
        self.delivered += frames as u64;
        // frames of the last rendered block that the callbacks have not delivered yet
        let held = ((self.block - self.delivered % self.block) % self.block) as i64;
        let position = shared.position.load(Ordering::Relaxed);
        let playing = shared.playing.load(Ordering::Relaxed);
        let graph_latency = shared.live_latency.load(Ordering::Relaxed) as u32;
        let mut pos_end = position - held;
        if playing {
            // A block that wraps the loop inside puts the end of the block after the loop start,
            // while the frames the callback delivered can still be before the loop end.
            if let Some((a, b)) = self.looping.get() {
                let (la, lb) = (a - graph_latency as i64, b - graph_latency as i64);
                if held > 0 && lb > la && pos_end < la && position >= la {
                    let wrapped = pos_end + (lb - la);
                    if self.last_end.map(|e| e + frames as i64 == wrapped).unwrap_or(false) {
                        pos_end = wrapped;
                    }
                }
            }
            self.last_end = Some(pos_end);
        } else {
            self.last_end = None;
        }
        let e = SyncEntry {
            pos_end,
            frames: frames as u32,
            received: self.received.load(Ordering::Acquire),
            playing,
            graph_latency,
            ns: self.time(),
        };
        self.tick_entry(e);
    }

    /// The same with values given (for a host that doesn't use `engine::Shared`, and tests).
    /// `pos_end` is the position after the last frame the callback delivered.
    pub fn tick_values(&mut self, pos_end: i64, playing: bool, graph_latency: u32, frames: usize) {
        let e = SyncEntry {
            pos_end,
            frames: frames as u32,
            received: self.received.load(Ordering::Acquire),
            playing,
            graph_latency,
            ns: self.time(),
        };
        self.tick_entry(e);
    }

    fn tick_entry(&mut self, e: SyncEntry) {
        engine::rt::enter();
        if self.tx.push(e).is_err() {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
        for t in self.taps.iter_mut() {
            let _ = t.push(e);
        }
        engine::rt::leave();
    }

    /// Another reader of the same ticks, for `MidiClock`. Call it before the `OutputSync` goes
    /// to the audio thread.
    pub fn tap(&mut self, capacity: usize) -> SyncReader {
        let (tx, rx) = rtrb::RingBuffer::new(capacity);
        self.taps.push(tx);
        SyncReader { rx, looping: self.looping.clone() }
    }

    /// Entries lost because the control thread didn't read them.
    pub fn lost(&self) -> u64 {
        self.lost.load(Ordering::Relaxed)
    }
}

pub struct SyncReader {
    rx: rtrb::Consumer<SyncEntry>,
    looping: Arc<LoopCell>,
}

impl SyncReader {
    /// Tell the tick the loop range the engine plays (`Engine::set_loop`), so it can place the
    /// end of a callback when the loop wraps inside an engine block. `Recorder` and
    /// `MidiRecorder` set it when they arm.
    pub fn set_loop(&self, range: Option<(i64, i64)>) {
        self.looping.set(range);
    }

    pub fn pop(&mut self) -> Option<SyncEntry> {
        self.rx.pop().ok()
    }
    /// Drop everything waiting.
    pub fn clear(&mut self) {
        while self.rx.pop().is_ok() {}
    }
}
