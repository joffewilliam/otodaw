//! A lock-free ring of stereo frames between the sound device's callback (one producer) and a
//! reader thread (one consumer). Built on `rtrb`.
//!
//! When the ring is full the producer drops the frames that don't fit, never blocks, and tells
//! the consumer where the gap is, so the reader can keep its frame count in step with the
//! device (`Chunk::Gap`). The gap list is a second small ring; if even that fills, the loss is
//! counted in `RingStats::unmarked_lost` and the reader's count is off by that many frames.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Counters shared by both ends. Relaxed atomics.
#[derive(Default, Debug)]
pub struct RingStats {
    /// Frames the producer had to drop because the ring was full.
    pub dropped: AtomicU64,
    /// Frames dropped whose gap marker did not fit in the gap list.
    pub unmarked_lost: AtomicU64,
    /// Frames pushed into the ring.
    pub pushed: AtomicU64,
}

#[derive(Clone, Copy, Debug)]
struct Gap {
    /// Frames accepted by the producer before the gap.
    at: u64,
    lost: u32,
}

pub struct FrameProducer {
    data: rtrb::Producer<f32>,
    gaps: rtrb::Producer<Gap>,
    pushed: u64,
    /// Frames dropped since the last accepted frames, not yet put in the gap list.
    pending_lost: u64,
    stats: Arc<RingStats>,
}

pub struct FrameConsumer {
    data: rtrb::Consumer<f32>,
    gaps: rtrb::Consumer<Gap>,
    next_gap: Option<Gap>,
    consumed: u64,
    stats: Arc<RingStats>,
}

/// What the consumer got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chunk {
    /// This many frames were copied into the buffer.
    Frames(usize),
    /// The producer dropped this many frames here; the stream continues after them.
    Gap(u32),
    /// Nothing waiting.
    Empty,
}

/// A ring that holds `frames` stereo frames.
pub fn frame_ring(frames: usize) -> (FrameProducer, FrameConsumer, Arc<RingStats>) {
    let (dp, dc) = rtrb::RingBuffer::new(frames * 2);
    let (gp, gc) = rtrb::RingBuffer::new(1024);
    let stats = Arc::new(RingStats::default());
    (
        FrameProducer { data: dp, gaps: gp, pushed: 0, pending_lost: 0, stats: stats.clone() },
        FrameConsumer { data: dc, gaps: gc, next_gap: None, consumed: 0, stats: stats.clone() },
        stats,
    )
}

impl FrameProducer {
    /// Push interleaved stereo frames; whatever doesn't fit is dropped. Returns the frames
    /// accepted. No allocation, no locks.
    ///
    /// Dropped frames are added up and put in the gap list when the next frames get in, ahead
    /// of them, so the list holds one entry per stretch of loss however many pushes it took.
    /// The reader sees the gap just before the first frames that follow it. A loss at the very
    /// end of a stream (nothing is accepted after it) is counted in `RingStats::dropped` only.
    pub fn push(&mut self, interleaved: &[f32]) -> usize {
        let frames = interleaved.len() / 2;
        let room = self.data.slots() / 2;
        let n = frames.min(room);
        if n > 0 {
            if self.pending_lost > 0 {
                self.publish_gap();
            }
            if let Ok(chunk) = self.data.write_chunk_uninit(n * 2) {
                chunk.fill_from_iter(interleaved[..n * 2].iter().copied());
            }
            self.pushed += n as u64;
            self.stats.pushed.fetch_add(n as u64, Ordering::Relaxed);
        }
        if n < frames {
            let lost = (frames - n) as u64;
            self.stats.dropped.fetch_add(lost, Ordering::Relaxed);
            self.pending_lost += lost;
        }
        n
    }

    /// Frames that fit now.
    pub fn free(&self) -> usize {
        self.data.slots() / 2
    }

    fn publish_gap(&mut self) {
        let lost = self.pending_lost;
        self.pending_lost = 0;
        // a loss longer than u32 frames (a day of audio) is split
        let mut left = lost;
        while left > 0 {
            let part = left.min(u32::MAX as u64);
            if self.gaps.push(Gap { at: self.pushed, lost: part as u32 }).is_err() {
                self.stats.unmarked_lost.fetch_add(part, Ordering::Relaxed);
            }
            left -= part;
        }
    }
}

impl FrameConsumer {
    /// Copy up to `out.len() / 2` frames into `out`, stopping at a gap. Call again for the next
    /// piece.
    pub fn read(&mut self, out: &mut [f32]) -> Chunk {
        if self.next_gap.is_none() {
            self.next_gap = self.gaps.pop().ok();
        }
        let mut want = out.len() / 2;
        if let Some(g) = self.next_gap {
            if g.at <= self.consumed {
                self.next_gap = None;
                return Chunk::Gap(g.lost);
            }
            want = want.min((g.at - self.consumed) as usize);
        }
        let n = want.min(self.data.slots() / 2);
        if n == 0 {
            return Chunk::Empty;
        }
        let chunk = self.data.read_chunk(n * 2).expect("slots counted");
        let (a, b) = chunk.as_slices();
        out[..a.len()].copy_from_slice(a);
        out[a.len()..a.len() + b.len()].copy_from_slice(b);
        chunk.commit_all();
        self.consumed += n as u64;
        Chunk::Frames(n)
    }

    /// Frames waiting.
    pub fn available(&self) -> usize {
        self.data.slots() / 2
    }

    pub fn stats(&self) -> &Arc<RingStats> {
        &self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_come_out_in_order_and_whole() {
        let (mut p, mut c, _) = frame_ring(100);
        let src: Vec<f32> = (0..60).map(|i| i as f32).collect();
        assert_eq!(p.push(&src), 30);
        let mut out = [0f32; 80];
        assert_eq!(c.read(&mut out), Chunk::Frames(30));
        assert_eq!(&out[..60], &src[..]);
        assert_eq!(c.read(&mut out), Chunk::Empty);
    }

    #[test]
    fn wrapping_around_the_end_keeps_the_order() {
        let (mut p, mut c, _) = frame_ring(8);
        let mut out = [0f32; 16];
        let mut next = 0f32;
        for _ in 0..50 {
            let data: Vec<f32> = (0..10).map(|i| next + i as f32).collect();
            assert_eq!(p.push(&data), 5);
            next += 10.0;
            let Chunk::Frames(n) = c.read(&mut out) else { panic!() };
            assert_eq!(n, 5);
            for (i, v) in out[..10].iter().enumerate() {
                assert_eq!(*v, next - 10.0 + i as f32);
            }
        }
    }

    #[test]
    fn a_full_ring_drops_and_marks_the_gap() {
        let (mut p, mut c, stats) = frame_ring(4);
        assert_eq!(p.push(&[1.0; 12]), 4); // 6 frames offered, 4 fit
        assert_eq!(stats.dropped.load(Ordering::Relaxed), 2);
        let mut out = [0f32; 16];
        assert_eq!(c.read(&mut out), Chunk::Frames(4));
        // the gap is announced with the frames that follow it
        assert_eq!(c.read(&mut out), Chunk::Empty);
        assert_eq!(p.push(&[2.0; 4]), 2);
        assert_eq!(c.read(&mut out), Chunk::Gap(2));
        assert_eq!(c.read(&mut out), Chunk::Frames(2));
        assert_eq!(c.read(&mut out), Chunk::Empty);
    }

    #[test]
    fn many_drops_in_a_row_make_one_gap() {
        let (mut p, mut c, stats) = frame_ring(4);
        assert_eq!(p.push(&[1.0; 8]), 4);
        for _ in 0..5000 {
            assert_eq!(p.push(&[9.0; 6]), 0);
        }
        assert_eq!(stats.dropped.load(Ordering::Relaxed), 3 * 5000);
        let mut out = [0f32; 16];
        assert_eq!(c.read(&mut out), Chunk::Frames(4));
        assert_eq!(p.push(&[3.0; 2]), 1);
        assert_eq!(c.read(&mut out), Chunk::Gap(15000));
        assert_eq!(c.read(&mut out), Chunk::Frames(1));
        assert_eq!(stats.unmarked_lost.load(Ordering::Relaxed), 0);
    }
}
