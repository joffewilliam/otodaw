//! Latency compensation for recorded takes.
//!
//! A sound played into the input reaches the computer later than the music the player heard:
//! the output buffer and the device delay what the player hears (output latency), and the
//! device and its buffer delay what the computer receives (input latency). A recorded take is
//! placed earlier on the timeline by the sum, plus a manual offset.
//!
//! Three sources, in order of trust:
//!
//! 1. The loopback measurement (`loopback`): the real round trip, measured with a cable from
//!    an output to an input. Set it with `set_round_trip`; it replaces the two device values.
//! 2. The device values: input latency from the capture time stamps of the input callbacks
//!    (`note_input_callback`), output latency from the play time stamps of the output
//!    callbacks (`note_output_callback`). Without time stamps, the buffer size.
//! 3. Nothing: zero.
//!
//! All values are in frames at the engine's rate. The state is shared by atomics, so the
//! audio callbacks can update it.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug)]
pub struct LatencyState {
    sample_rate: f64,
    input_frames: AtomicU64,
    output_frames: AtomicU64,
    has_round_trip: AtomicBool,
    round_trip_frames: AtomicI64,
    manual_frames: AtomicI64,
}

/// A snapshot of the state, for the settings screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Latency {
    pub input_frames: u32,
    pub output_frames: u32,
    /// Some: a loopback measurement is in use and replaces input and output.
    pub round_trip_frames: Option<i64>,
    pub manual_frames: i64,
}

impl Latency {
    /// Frames a take is placed earlier by (negative: later).
    pub fn total_frames(&self) -> i64 {
        self.round_trip_frames.unwrap_or(self.input_frames as i64 + self.output_frames as i64) + self.manual_frames
    }
}

impl LatencyState {
    pub fn new(sample_rate: f64) -> Arc<LatencyState> {
        Arc::new(LatencyState {
            sample_rate,
            input_frames: AtomicU64::new(0),
            output_frames: AtomicU64::new(0),
            has_round_trip: AtomicBool::new(false),
            round_trip_frames: AtomicI64::new(0),
            manual_frames: AtomicI64::new(0),
        })
    }

    pub fn get(&self) -> Latency {
        Latency {
            input_frames: self.input_frames.load(Ordering::Relaxed) as u32,
            output_frames: self.output_frames.load(Ordering::Relaxed) as u32,
            round_trip_frames: self.has_round_trip.load(Ordering::Relaxed).then(|| self.round_trip_frames.load(Ordering::Relaxed)),
            manual_frames: self.manual_frames.load(Ordering::Relaxed),
        }
    }

    pub fn total_frames(&self) -> i64 {
        self.get().total_frames()
    }

    pub fn set_input_frames(&self, frames: u32) {
        self.input_frames.store(frames as u64, Ordering::Relaxed);
    }
    pub fn set_output_frames(&self, frames: u32) {
        self.output_frames.store(frames as u64, Ordering::Relaxed);
    }
    /// A measured round trip (see `loopback`); `None` goes back to the device values.
    pub fn set_round_trip(&self, frames: Option<i64>) {
        if let Some(f) = frames {
            self.round_trip_frames.store(f, Ordering::Relaxed);
        }
        self.has_round_trip.store(frames.is_some(), Ordering::Relaxed);
    }
    /// The manual offset in frames (positive: takes are placed earlier).
    pub fn set_manual_frames(&self, frames: i64) {
        self.manual_frames.store(frames, Ordering::Relaxed);
    }
    pub fn set_manual_ms(&self, ms: f64) {
        self.set_manual_frames((ms / 1000.0 * self.sample_rate).round() as i64);
    }

    /// Report an input callback: the time between the capture of its first frame and the
    /// callback (`capture` to `callback` of cpal's `InputStreamTimestamp`), and the callback's
    /// size at the engine's rate. Without a time stamp pass `None`: the buffer is the estimate.
    /// Audio-thread safe.
    pub fn note_input_callback(&self, capture_to_callback: Option<Duration>, buffer_frames: usize) {
        self.input_frames.store(estimate(capture_to_callback, buffer_frames, self.sample_rate), Ordering::Relaxed);
    }

    /// Report an output callback: the time between the callback and the play time of its first
    /// frame (`callback` to `playback` of cpal's `OutputStreamTimestamp`), and its size.
    /// Audio-thread safe.
    pub fn note_output_callback(&self, callback_to_playback: Option<Duration>, buffer_frames: usize) {
        self.output_frames.store(estimate(callback_to_playback, buffer_frames, self.sample_rate), Ordering::Relaxed);
    }
}

/// The time stamp difference in frames, or the buffer when the host gives none (or gives less
/// than the buffer: a host that stamps the callback itself).
fn estimate(d: Option<Duration>, buffer_frames: usize, sr: f64) -> u64 {
    let from_stamp = d.map(|d| (d.as_secs_f64() * sr).round() as u64).unwrap_or(0);
    from_stamp.max(buffer_frames as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_is_device_values_plus_manual_until_a_measurement_replaces_them() {
        let l = LatencyState::new(96000.0);
        l.note_input_callback(Some(Duration::from_micros(5000)), 256); // 480 frames
        l.note_output_callback(None, 512);
        assert_eq!(l.get().input_frames, 480);
        assert_eq!(l.get().output_frames, 512);
        assert_eq!(l.total_frames(), 992);
        l.set_manual_ms(-1.0);
        assert_eq!(l.total_frames(), 992 - 96);
        l.set_round_trip(Some(1500));
        assert_eq!(l.total_frames(), 1500 - 96);
        l.set_round_trip(None);
        assert_eq!(l.total_frames(), 992 - 96);
    }
}
