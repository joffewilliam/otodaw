//! Shared test rig: the real engine, a simulated sound device with a loopback cable, the input
//! processor, and a recorder.
#![allow(dead_code)]

use engine::devices::Gain;
use engine::{AudioClip, AudioData, ClipSet, DeviceId, DeviceSlot, Engine, EngineConfig, GraphSpec, NodeSpec, TempoMap};
use recording::loopback::LoopbackProbe;
use recording::monitor::InputMonitor;
use recording::ring::frame_ring;
use recording::sim::{SimConfig, SimDevice};
use recording::writer::read_take;
use recording::{sync_channel, ChannelMap, InputProcessor, LatencyState, Metronome, Recorder, RecorderEvent, Take};
use std::path::Path;
use std::sync::Arc;

pub const SR: u32 = 48000;
pub const BPM: f64 = 120.0;
/// Frames in a bar at 120 BPM in 4/4.
pub const BAR: i64 = 96000;
pub const PROBE: DeviceId = DeviceId(10);
pub const METRO: DeviceId = DeviceId(11);
pub const MONITOR: DeviceId = DeviceId(12);

pub struct Rig {
    pub eng: Engine,
    pub sim: SimDevice,
    pub rec: Recorder,
    pub lat: Arc<LatencyState>,
    pub tempo: TempoMap,
    /// The music the engine plays (mono), from timeline frame 0.
    pub music: Vec<f32>,
    pub dir: tempfile::TempDir,
    pub events: Vec<RecorderEvent>,
    /// Input frames the simulated device has produced.
    pub received: Arc<std::sync::atomic::AtomicU64>,
    /// The MIDI clock on the ticks; take it for a MIDI test.
    pub midi_clock: Option<recording::timeline::MidiClock>,
}

pub fn noise(n: usize, seed: u32) -> Vec<f32> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.6
        })
        .collect()
}

pub fn rig(cfg: SimConfig) -> Rig {
    rig_with(cfg, 6, false)
}

/// `bars` of music; `monitor` adds an input monitor device.
pub fn rig_with(cfg: SimConfig, bars: i64, monitor: bool) -> Rig {
    rig_full(cfg, bars, monitor, None)
}

/// The same with a performer playing into the input.
pub fn rig_full(cfg: SimConfig, bars: i64, monitor: bool, performer: Option<recording::sim::Performer>) -> Rig {
    let sr = SR as f64;
    let (mut eng, audio) = Engine::new(EngineConfig { sample_rate: sr, block: 256, threads: 0 });
    let tempo = TempoMap::constant(sr, BPM);
    let music = noise((bars * BAR) as usize, 7);
    let mut spec = GraphSpec::new(sr, 256, tempo.clone());
    spec.master.ceiling_dbtp = None;
    let mut m = NodeSpec::new(1, "music");
    m.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(0, Arc::new(AudioData::mono(music.clone())))], notes: vec![] });
    m.inserts.push(DeviceSlot::new(20, Gain::new(0.0)));
    spec.nodes.push(m);
    let mut p = NodeSpec::new(2, "probe");
    p.instrument = Some(DeviceSlot::new(PROBE.0, LoopbackProbe::new(sr)));
    spec.nodes.push(p);
    let mut c = NodeSpec::new(3, "click");
    let mut metro = Metronome::new(tempo.clone());
    engine::Device::set_param(&mut metro, recording::metronome::PARAM_COUNT_IN_ONLY, 1.0);
    c.instrument = Some(DeviceSlot::new(METRO.0, metro));
    spec.nodes.push(c);

    let (cap_p, cap_c, _) = frame_ring(SR as usize * 40);
    let (mon_p, mon_c, _) = frame_ring(SR as usize);
    let proc = InputProcessor::new(SR, SR, 2, ChannelMap::Stereo { left: 0, right: 1 }, cap_p, mon_p).unwrap();
    let received = proc.received();
    let (mut out_sync, reader) = sync_channel(received.clone(), 1 << 16, 256);
    let midi_clock = Some(recording::timeline::MidiClock::new(out_sync.tap(1 << 16), SR));
    if monitor {
        let mut mo = NodeSpec::new(4, "monitor");
        mo.instrument = Some(DeviceSlot::new(MONITOR.0, InputMonitor::new(mon_c, 512, 1024)));
        spec.nodes.push(mo);
    }
    eng.submit(spec).unwrap();
    let lat = LatencyState::new(sr);
    let rec = Recorder::new(SR, cap_c, reader, lat.clone());
    let mut sim = SimDevice::new(cfg, audio, proc, out_sync, SR);
    if let Some(p) = performer {
        sim = sim.performer(p);
    }
    sim.run(4096);
    Rig { eng, sim, rec, lat, tempo, music, dir: tempfile::tempdir().unwrap(), events: vec![], received, midi_clock }
}

impl Rig {
    /// The simulated clock runs far faster than real time. Real hardware gives the writer
    /// thread the time between callbacks; give it the same here, so a test never depends on
    /// how busy the machine is.
    pub fn let_writer_catch_up(&self) {
        use std::sync::atomic::Ordering;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while (self.received.load(Ordering::Acquire) as i64) - self.rec.writer_fed() > 2048 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
    }

    /// Run the clock in steps, polling the recorder, until `done` or `frames` have passed.
    pub fn run_until(&mut self, frames: u64, mut done: impl FnMut(&Rig) -> bool) {
        let mut left = frames;
        while left > 0 {
            let step = left.min(1024);
            self.sim.run(step);
            self.let_writer_catch_up();
            left -= step;
            self.events.extend(self.rec.poll());
            self.eng.poll();
            if done(self) {
                return;
            }
        }
    }

    pub fn run(&mut self, frames: u64) {
        self.run_until(frames, |_| false);
    }

    /// Keep running (up to `max` frames) until `n` takes have finished.
    pub fn wait_takes(&mut self, n: usize, max: u64) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut left = max;
        while self.rec.takes().len() < n && left > 0 && std::time::Instant::now() < deadline {
            let step = 1024.min(left);
            self.sim.run(step);
            self.let_writer_catch_up();
            left -= step;
            self.events.extend(self.rec.poll());
            // let the writer thread work
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// The loopback measurement; returns the measured frames.
    pub fn measure(&mut self) -> Result<i64, String> {
        use recording::loopback::LoopbackRun;
        let dir = self.dir.path().to_path_buf();
        let mut run = LoopbackRun::start(&mut self.rec, &mut self.eng, &self.tempo, PROBE, 0, &dir);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            self.sim.run(1024);
            self.let_writer_catch_up();
            self.eng.poll();
            if let Some(r) = run.poll(&mut self.rec) {
                self.eng.stop();
                self.sim.run(4096);
                self.events.extend(self.rec.poll());
                self.events.clear();
                return r.map(|m| m.frames);
            }
            if std::time::Instant::now() > deadline {
                return Err("timed out".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

/// The engine fades the sound in over 5 ms when it plays from stopped; a take that starts where
/// the transport started has the music faded in over its first frames.
pub const PLAY_FADE_IN: usize = 240;

/// Compare a take with the music: take frame i should be `k * music[start + shift + i]` for one
/// gain k. Returns the largest error after the first `skip` frames.
pub fn alignment_error(t: &Take, music: &[f32], shift: i64, skip: usize) -> f32 {
    let (k, err) = fit(t, music, shift, skip);
    assert!(k > 0.2 && k < 1.5, "the take does not hold the music (gain {k})");
    err
}

/// The best gain of the music in the take at this shift, and the largest error with that gain.
pub fn fit(t: &Take, music: &[f32], shift: i64, skip: usize) -> (f32, f32) {
    let (frames, rate) = read_take(&t.path).unwrap();
    assert_eq!(rate, SR);
    let at = |i: usize| -> Option<f32> {
        let m = t.timeline_start + shift + i as i64;
        (m >= 0 && (m as usize) < music.len()).then(|| music[m as usize])
    };
    let (mut num, mut den) = (0f64, 0f64);
    for i in skip..frames.len() {
        if let Some(m) = at(i) {
            num += frames[i][0] as f64 * m as f64;
            den += (m as f64).powi(2);
        }
    }
    let k = (num / den.max(1e-12)) as f32;
    let mut err = 0f32;
    for i in skip..frames.len() {
        if let Some(m) = at(i) {
            err = err.max((frames[i][0] - k * m).abs());
        }
    }
    (k, err)
}

/// The shift in `-max..=max` at which the take best matches the music (the largest
/// correlation over a 20000-frame excerpt from the middle of the take).
pub fn best_shift(t: &Take, music: &[f32], max: i64) -> i64 {
    let (frames, _) = read_take(&t.path).unwrap();
    let from = frames.len() / 2;
    let to = (from + 20000).min(frames.len());
    let mut best = (f64::MIN, 0i64);
    for s in -max..=max {
        let (mut num, mut a, mut b) = (0f64, 0f64, 0f64);
        for i in from..to {
            let m = music[(t.timeline_start + s + i as i64) as usize] as f64;
            let x = frames[i][0] as f64;
            num += x * m;
            a += x * x;
            b += m * m;
        }
        let c = num / (a * b).sqrt().max(1e-12);
        if c > best.0 {
            best = (c, s);
        }
    }
    best.1
}

pub fn must_finish(path: &Path) {
    assert!(path.exists(), "{} was not written", path.display());
}
