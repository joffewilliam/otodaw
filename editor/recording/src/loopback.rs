//! Measuring the round-trip latency with a loopback cable.
//!
//! Connect an output of the sound device to an input. The measurement plays a short chirp from
//! the `LoopbackProbe` instrument at a known timeline frame, records the input like any take
//! (with no compensation), and finds the chirp in the take. Where it turns up, relative to
//! where it would be with no delay, is the compensation a take needs: it includes the device's
//! input and output latency, its buffers, and the offset between the input and output callbacks
//! that the recorder's pairing has (`session`), so it holds as long as the buffer sizes stay the
//! same. `LatencyState::set_round_trip` then replaces the device's reported values with it.
//!
//! Steps for the app:
//!
//! 1. Put a `LoopbackProbe` on a track of the graph, with the metronome and monitoring off.
//! 2. `LoopbackRun::start(...)`, then call `poll` on the timer until it returns.
//!
//! The probe plays at −12 dBFS by default. `find_burst` works on any two signals, so tests run
//! it on a simulated delay.

use crate::session::{RecordPlan, Recorder, RecorderEvent};
use crate::writer::read_take;
use engine::device::{load_params, save_params, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};
use engine::{Device, DeviceId, Engine, TempoMap};
use std::f64::consts::PI;
use std::path::Path;

pub const PARAM_FIRE: u32 = 0;
pub const PARAM_LEVEL: u32 = 1;
/// "Don't fire."
pub const NO_FIRE: f64 = -1.0e15;

const BURST_S: f64 = 0.020;
/// Seconds before the chirp, and seconds of take in all.
const LEAD_S: f64 = 0.25;
const TAKE_S: f64 = 1.0;

/// The chirp: a Hann-windowed sweep from 500 Hz to 16 kHz (at most 0.4 of the rate), peak 1.
pub fn probe_burst(sample_rate: f64) -> Vec<f32> {
    let n = (BURST_S * sample_rate).round() as usize;
    let (f0, f1) = (500.0, (16000.0f64).min(0.4 * sample_rate));
    let t_total = n as f64 / sample_rate;
    (0..n)
        .map(|i| {
            let t = i as f64 / sample_rate;
            let phase = 2.0 * PI * (f0 * t + (f1 - f0) * t * t / (2.0 * t_total));
            let w = 0.5 - 0.5 * (2.0 * PI * (i as f64 + 0.5) / n as f64).cos();
            (phase.sin() * w) as f32
        })
        .collect()
}

/// An instrument that plays the chirp once, starting at the timeline frame in `PARAM_FIRE`.
pub struct LoopbackProbe {
    burst: Vec<f32>,
    fire: f64,
    level_db: f64,
    /// Frames of the burst played so far (None: not playing).
    at: Option<usize>,
    next_frame: i64,
}

impl LoopbackProbe {
    pub fn new(sample_rate: f64) -> LoopbackProbe {
        LoopbackProbe { burst: probe_burst(sample_rate), fire: NO_FIRE, level_db: -12.0, at: None, next_frame: i64::MIN }
    }
    fn apply(&mut self, id: u32, v: f64) {
        match id {
            PARAM_FIRE => self.fire = v,
            PARAM_LEVEL => self.level_db = v.clamp(-60.0, -6.0),
            _ => {}
        }
    }
}

impl Device for LoopbackProbe {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Loopback probe".into(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![ParamInfo::new(PARAM_FIRE, "Fire at", "frames", NO_FIRE, 1.0e15, NO_FIRE), ParamInfo::new(PARAM_LEVEL, "Level", "dB", -60.0, -6.0, -12.0)]
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.burst = probe_burst(sample_rate);
    }
    fn tail(&self) -> Tail {
        Tail::Frames(self.burst.len() as u64)
    }
    fn process(&mut self, ctx: ProcessCtx<'_>) {
        for e in ctx.events {
            if let Event::Param { id, value, .. } = *e {
                self.apply(id, value);
            }
        }
        let n = ctx.frames;
        let [ol, or] = ctx.output;
        ol[..n].fill(0.0);
        or[..n].fill(0.0);
        let tr = ctx.transport;
        if tr.frame != self.next_frame {
            self.at = None;
        }
        self.next_frame = tr.frame + n as i64;
        if !tr.playing {
            return;
        }
        let mut from = 0usize;
        if self.at.is_none() && self.fire > NO_FIRE {
            let f = self.fire as i64;
            if f >= tr.frame && f < tr.frame + n as i64 {
                from = (f - tr.frame) as usize;
                self.at = Some(0);
                self.fire = NO_FIRE;
            }
        }
        if let Some(mut k) = self.at {
            let g = 10f64.powf(self.level_db / 20.0) as f32;
            let mut i = from;
            while i < n && k < self.burst.len() {
                let s = self.burst[k] * g;
                ol[i] = s;
                or[i] = s;
                i += 1;
                k += 1;
            }
            self.at = if k < self.burst.len() { Some(k) } else { None };
        }
    }
    fn reset(&mut self) {
        self.at = None;
        self.next_frame = i64::MIN;
    }
    fn param(&self, id: u32) -> f64 {
        match id {
            PARAM_FIRE => self.fire,
            PARAM_LEVEL => self.level_db,
            _ => 0.0,
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        self.apply(id, value);
    }
    fn save_state(&self) -> Vec<u8> {
        save_params(b"LPBK", self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(b"LPBK", self, data)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatencyMeasurement {
    /// Frames the burst arrived after `expected_at`.
    pub frames: i64,
    /// The normalized correlation at the match, 0 to 1.
    pub confidence: f32,
}

/// Find `burst` in `capture` (mono). `expected_at` is the frame where it would begin with no
/// delay. The match is the best normalized cross-correlation; it must reach 0.5 and beat any
/// match farther than a burst length away by a clear margin.
pub fn find_burst(capture: &[f32], burst: &[f32], expected_at: usize) -> Result<LatencyMeasurement, String> {
    let k = burst.len();
    if k == 0 || capture.len() < k {
        return Err("the recording is shorter than the test signal".into());
    }
    let be: f64 = burst.iter().map(|v| (*v as f64).powi(2)).sum();
    let mut prefix = vec![0f64; capture.len() + 1];
    for (i, v) in capture.iter().enumerate() {
        prefix[i + 1] = prefix[i] + (*v as f64).powi(2);
    }
    let n = capture.len() - k + 1;
    let mut ncc = vec![0f32; n];
    for (i, out) in ncc.iter_mut().enumerate() {
        let e = prefix[i + k] - prefix[i];
        if e < 1e-12 {
            continue;
        }
        let mut dot = 0f32;
        for (a, b) in capture[i..i + k].iter().zip(burst) {
            dot += a * b;
        }
        *out = (dot as f64 / (be * e).sqrt()) as f32;
    }
    let (best, &peak) = ncc.iter().enumerate().max_by(|a, b| a.1.partial_cmp(b.1).unwrap()).unwrap();
    if peak < 0.5 {
        return Err(format!("the test signal was not found in the input (best match {:.2}); check the cable and the input level", peak));
    }
    let second = ncc.iter().enumerate().filter(|(i, _)| (*i as i64 - best as i64).unsigned_abs() as usize > k).map(|(_, v)| *v).fold(0f32, f32::max);
    if second > 0.7 * peak {
        return Err(format!("the input has another match about as strong as the test signal ({:.2} against {:.2}); a quiet room and a clean loop are needed", second, peak));
    }
    Ok(LatencyMeasurement { frames: best as i64 - expected_at as i64, confidence: peak })
}

/// A measurement in progress.
pub struct LoopbackRun {
    fire_offset: usize,
    burst: Vec<f32>,
    saved_manual: i64,
    saved_round_trip: Option<i64>,
    take_seen: bool,
    done: bool,
}

impl LoopbackRun {
    /// Start: record one second from `start_frame` with no compensation and fire the probe a
    /// quarter second in. The engine must be running its callbacks. `tempo` is the song's
    /// (the plan needs it only for the count-in, which is 0 here).
    pub fn start(rec: &mut Recorder, engine: &mut Engine, tempo: &TempoMap, probe: DeviceId, start_frame: i64, folder: &Path) -> LoopbackRun {
        let sr = tempo.sample_rate();
        let lat = rec.latency().clone();
        let saved = lat.get();
        lat.set_manual_frames(0);
        lat.set_round_trip(Some(0));
        let fire_offset = (LEAD_S * sr).round() as usize;
        let len = (TAKE_S * sr).round() as i64;
        engine.set_param(probe, PARAM_FIRE, (start_frame + fire_offset as i64) as f64);
        let plan = RecordPlan::from_frames(tempo, start_frame, Some((start_frame, start_frame + len)), None, 0, folder, "loopback").mono(true);
        rec.start(engine, plan, None);
        LoopbackRun { fire_offset, burst: probe_burst(sr), saved_manual: saved.manual_frames, saved_round_trip: saved.round_trip_frames, take_seen: false, done: false }
    }

    /// Call on the timer. `None` while recording; then the result. On success the recorder's
    /// latency uses the measured round trip. Stop the engine after the result.
    pub fn poll(&mut self, rec: &mut Recorder) -> Option<Result<LatencyMeasurement, String>> {
        if self.done {
            return None;
        }
        for ev in rec.poll() {
            match ev {
                RecorderEvent::TakeFinished(t) => {
                    self.take_seen = true;
                    self.done = true;
                    let lat = rec.latency().clone();
                    lat.set_manual_frames(self.saved_manual);
                    let res = read_take(&t.path).and_then(|(frames, _)| {
                        let mono: Vec<f32> = frames.iter().map(|f| f[0]).collect();
                        find_burst(&mono, &self.burst, self.fire_offset)
                    });
                    match &res {
                        Ok(m) => lat.set_round_trip(Some(m.frames)),
                        Err(_) => lat.set_round_trip(self.saved_round_trip),
                    }
                    rec.discard_take(t.id);
                    return Some(res);
                }
                RecorderEvent::Failed(m) => {
                    self.done = true;
                    let lat = rec.latency().clone();
                    lat.set_manual_frames(self.saved_manual);
                    lat.set_round_trip(self.saved_round_trip);
                    return Some(Err(m));
                }
                RecorderEvent::Interrupted => {
                    self.done = true;
                    let lat = rec.latency().clone();
                    lat.set_manual_frames(self.saved_manual);
                    lat.set_round_trip(self.saved_round_trip);
                    return Some(Err("the transport stopped during the measurement".into()));
                }
                _ => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture_with_delay(burst: &[f32], len: usize, at: usize, noise: f32) -> Vec<f32> {
        let mut seed = 12345u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let mut v: Vec<f32> = (0..len).map(|_| noise * rnd()).collect();
        for (i, b) in burst.iter().enumerate() {
            v[at + i] += 0.3 * b;
        }
        v
    }

    #[test]
    fn finds_the_burst_at_a_simulated_delay() {
        let b = probe_burst(96000.0);
        for &delay in &[0usize, 1, 37, 960, 4801, 20000] {
            let cap = capture_with_delay(&b, 96000, 24000 + delay, 0.02);
            let m = find_burst(&cap, &b, 24000).unwrap();
            assert_eq!(m.frames, delay as i64, "delay {delay}");
            assert!(m.confidence > 0.9);
        }
    }

    #[test]
    fn a_missing_burst_is_an_error_not_a_guess() {
        let b = probe_burst(48000.0);
        let cap = capture_with_delay(&[], 48000, 0, 0.05);
        let e = find_burst(&cap, &b, 12000).unwrap_err();
        assert!(e.contains("not found"), "{e}");
        // silence
        assert!(find_burst(&vec![0.0; 48000], &b, 0).is_err());
    }

    #[test]
    fn two_equal_bursts_are_refused() {
        let b = probe_burst(48000.0);
        let mut cap = capture_with_delay(&b, 48000, 10000, 0.0);
        for (i, v) in b.iter().enumerate() {
            cap[30000 + i] += 0.3 * v;
        }
        assert!(find_burst(&cap, &b, 10000).unwrap_err().contains("another match"));
    }
}
