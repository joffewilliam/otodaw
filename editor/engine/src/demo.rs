//! Songs made in code, for the example, the tests and the performance check. The drum and bass
//! samples are synthesized here (no sample files needed).

use crate::automation::{Curve, Point, Shape};
use crate::clip::{AudioClip, AudioData, ClipSet, Note, NoteClip};
use crate::devices::{Delay, Ducker, Filter, FilterMode, Gain, LatencyDelay, Sampler, TestSynth, Wave};
use crate::graph::{DeviceSlot, GraphSpec, Lane, NodeId, NodeSpec, Output, SendSpec, Tap, Target};
use crate::time::TempoMap;
use std::sync::Arc;

fn lcg(s: &mut u64) -> f32 {
    *s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((*s >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
}

pub struct Kit {
    pub kick: Arc<AudioData>,
    pub snare: Arc<AudioData>,
    pub hat: Arc<AudioData>,
    /// A bass tone at MIDI key 36 (C2).
    pub bass: Arc<AudioData>,
}

/// Synthesized one-shots at `sr`.
pub fn kit(sr: f64) -> Kit {
    let n = |s: f64| (s * sr) as usize;
    let kick: Vec<f32> = (0..n(0.35))
        .scan(0f64, |ph, i| {
            let t = i as f64 / sr;
            let f = 45.0 + 110.0 * (-t * 30.0).exp();
            *ph += f / sr;
            Some(((2.0 * std::f64::consts::PI * *ph).sin() * (-t * 9.0).exp() * 0.9) as f32)
        })
        .collect();
    let mut seed = 11u64;
    let snare: Vec<f32> = (0..n(0.2))
        .map(|i| {
            let t = i as f64 / sr;
            let tone = (2.0 * std::f64::consts::PI * 190.0 * t).sin() * (-t * 25.0).exp();
            ((tone * 0.4 + lcg(&mut seed) as f64 * 0.5 * (-t * 18.0).exp()) * 0.8) as f32
        })
        .collect();
    let mut prev = 0f32;
    let hat: Vec<f32> = (0..n(0.06))
        .map(|i| {
            let t = i as f64 / sr;
            let x = lcg(&mut seed);
            let y = x - prev; // crude high pass
            prev = x;
            (y as f64 * 0.25 * (-t * 70.0).exp()) as f32
        })
        .collect();
    let f = 440.0 * 2f64.powf((36.0 - 69.0) / 12.0);
    let bass: Vec<f32> = (0..n(1.5))
        .map(|i| {
            let t = i as f64 / sr;
            let mut s = 0.0;
            for h in 1..12 {
                s += (2.0 * std::f64::consts::PI * f * h as f64 * t).sin() / h as f64;
            }
            (s * 0.35 * (-t * 0.8).exp()) as f32
        })
        .collect();
    Kit { kick: Arc::new(AudioData::mono(kick)), snare: Arc::new(AudioData::mono(snare)), hat: Arc::new(AudioData::mono(hat)), bass: Arc::new(AudioData::mono(bass)) }
}

/// Node and device ids of `small_song`.
pub mod ids {
    pub const DRUMS: u64 = 1;
    pub const BASS: u64 = 2;
    pub const MUSIC: u64 = 10;
    pub const ECHO: u64 = 20;
    pub const BASS_SAMPLER: u64 = 100;
    pub const BASS_FILTER: u64 = 101;
    pub const BASS_DUCK: u64 = 102;
    pub const ECHO_DELAY: u64 = 200;
    pub const DRUM_GAIN: u64 = 300;
}

/// A small song: drums from samples (kick, snare, hats as audio clips), a bass note clip into
/// the sampler, the bass ducked by the kick (sidechain), filtered with automated cutoff, in a
/// group; sends from drums and bass to a delay return; the master limiter.
///
/// `keep`: every device slot is `Keep` (a later graph of the same song). `variant` changes the
/// bass notes (a graph change to switch to).
pub fn small_song(sr: f64, block: usize, bpm: f64, bars: i64, variant: u32, keep: bool, kit: &Kit) -> GraphSpec {
    let tempo = TempoMap::constant(sr, bpm);
    let beat = |b: f64| tempo.frame_of_beat(b).round() as i64;
    let slot = |id: u64, d: Box<dyn crate::device::Device>| if keep { DeviceSlot::keep(id) } else { DeviceSlot::boxed(id, d) };
    let mut spec = GraphSpec::new(sr, block, tempo.clone());
    // drums
    let mut audio = vec![];
    for bar in 0..bars {
        for q in 0..4 {
            let b = (bar * 4 + q) as f64;
            if q == 0 || q == 2 {
                audio.push(AudioClip::new(beat(b), kit.kick.clone()));
            } else {
                audio.push(AudioClip::new(beat(b), kit.snare.clone()));
            }
            for e in 0..2 {
                let mut h = AudioClip::new(beat(b + e as f64 * 0.5), kit.hat.clone());
                h.gain = if e == 0 { 0.8 } else { 0.5 };
                audio.push(h);
            }
        }
    }
    let mut drums = NodeSpec::new(ids::DRUMS, "drums");
    drums.clips = Arc::new(ClipSet { audio, notes: vec![] });
    drums.inserts.push(slot(ids::DRUM_GAIN, Box::new(Gain::new(-2.0))));
    drums.sends.push(SendSpec { to: NodeId(ids::ECHO), level_db: -14.0, pre_fader: false });
    // bass
    let pattern: &[(f64, f64, u8)] = if variant == 0 { &[(0.0, 1.5, 36), (2.0, 0.5, 36), (3.0, 1.0, 39)] } else { &[(0.0, 0.75, 41), (1.0, 0.75, 43), (2.0, 2.0, 36)] };
    let mut notes = vec![];
    for bar in 0..bars {
        for &(s, l, k) in pattern {
            let b0 = (bar * 4) as f64 + s;
            notes.push(Note { start: beat(b0) as u64, length: (beat(b0 + l) - beat(b0)) as u64, key: k, velocity: 0.9, release: 0.0, channel: 0 });
        }
    }
    let mut bass = NodeSpec::new(ids::BASS, "bass");
    bass.instrument = Some(slot(ids::BASS_SAMPLER, Box::new(Sampler::new(kit.bass.clone(), 36.0))));
    bass.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, beat((bars * 4) as f64) as u64, notes)] });
    bass.inserts.push(slot(ids::BASS_FILTER, Box::new(Filter::new(FilterMode::LowPass, 400.0, 0.3))));
    bass.inserts.push(slot(ids::BASS_DUCK, Box::new(Ducker::new(8.0, 2.0, 120.0))).sidechain(NodeId(ids::DRUMS), Tap::PreFader));
    bass.output = Output::Node(NodeId(ids::MUSIC));
    bass.sends.push(SendSpec { to: NodeId(ids::ECHO), level_db: -18.0, pre_fader: false });
    let end = beat((bars * 4) as f64);
    bass.automation.push(Lane {
        target: Target::Param { device: crate::graph::DeviceId(ids::BASS_FILTER), param: 1 },
        curve: Curve::new(vec![Point { frame: 0, value: 200.0, shape: Shape::Curve(0.4) }, Point { frame: end, value: 3000.0, shape: Shape::Linear }]).unwrap(),
    });
    let mut music = NodeSpec::new(ids::MUSIC, "music");
    music.volume_db = -1.0;
    let mut echo = NodeSpec::new(ids::ECHO, "echo");
    echo.inserts.push(slot(ids::ECHO_DELAY, Box::new(Delay::new((60.0 / bpm * 750.0) as f32, 0.35, 1.0))));
    spec.nodes = vec![drums, bass, music, echo, NodeSpec::master()];
    spec
}

/// The performance graph: `tracks` tracks with `inserts` effects each (filter with automated
/// cutoff, sidechain ducker, short delay, gain, then more filters), a third of them audio
/// clips, a third a saw synth playing chords, a third the sampler; spread over 3 groups, with 2
/// delay returns and the master limiter.
pub fn big(sr: f64, block: usize, tracks: usize, inserts: usize, bars: i64, kit: &Kit) -> GraphSpec {
    let tempo = TempoMap::constant(sr, 128.0);
    let beat = |b: f64| tempo.frame_of_beat(b).round() as i64;
    let end = beat((bars * 4) as f64);
    let mut spec = GraphSpec::new(sr, block, tempo.clone());
    let mut dev = 1000u64;
    let mut next = || {
        dev += 1;
        dev
    };
    for t in 0..tracks {
        let mut n = NodeSpec::new(t as u64 + 1, &format!("track {}", t + 1));
        match t % 3 {
            0 => {
                let smp = [&kit.kick, &kit.snare, &kit.hat][(t / 3) % 3].clone();
                let audio = (0..bars * 8).map(|k| AudioClip::new(beat(k as f64 * 0.5 + (t % 4) as f64 * 0.125), smp.clone())).collect();
                n.clips = Arc::new(ClipSet { audio, notes: vec![] });
            }
            1 => {
                n.instrument = Some(DeviceSlot::new(next(), TestSynth::new(Wave::Saw)));
                let mut notes = vec![];
                for bar in 0..bars {
                    for (j, k) in [48u8, 55, 60, 63].iter().enumerate() {
                        let b0 = (bar * 4) as f64 + j as f64 * 0.25;
                        notes.push(Note { start: beat(b0) as u64, length: (beat(b0 + 3.0) - beat(b0)) as u64, key: k + (t % 5) as u8, velocity: 0.6, release: 0.0, channel: 0 });
                    }
                }
                n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, end as u64, notes)] });
            }
            _ => {
                n.instrument = Some(DeviceSlot::new(next(), Sampler::new(kit.bass.clone(), 36.0)));
                let notes = (0..bars * 4).map(|b| Note { start: beat(b as f64) as u64, length: (beat(0.75)) as u64, key: 36 + (b % 7) as u8, velocity: 0.8, release: 0.0, channel: 0 }).collect();
                n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, end as u64, notes)] });
            }
        }
        for k in 0..inserts {
            let id = next();
            let slot = match k % 4 {
                0 => {
                    n.automation.push(Lane {
                        target: Target::Param { device: crate::graph::DeviceId(id), param: 1 },
                        curve: Curve::new(vec![Point { frame: 0, value: 300.0, shape: Shape::Smooth }, Point { frame: end, value: 8000.0, shape: Shape::Linear }]).unwrap(),
                    });
                    DeviceSlot::new(id, Filter::new(FilterMode::LowPass, 2000.0, 0.2))
                }
                1 if t != 0 => DeviceSlot::new(id, Ducker::new(4.0, 2.0, 100.0)).sidechain(NodeId(1), Tap::PreFader),
                2 => DeviceSlot::new(id, Delay::new(90.0, 0.2, 0.25)),
                _ => DeviceSlot::new(id, Gain::new(-1.0)),
            };
            n.inserts.push(slot);
        }
        n.volume_db = -12.0;
        n.output = Output::Node(NodeId(100 + (t % 3) as u64));
        n.sends.push(SendSpec { to: NodeId(200 + (t % 2) as u64), level_db: -20.0, pre_fader: false });
        if t % 5 == 0 {
            n.automation.push(Lane { target: Target::Volume, curve: Curve::new(vec![Point { frame: 0, value: -20.0, shape: Shape::Linear }, Point { frame: end, value: -10.0, shape: Shape::Linear }]).unwrap() });
        }
        spec.nodes.push(n);
    }
    for gi in 0..3 {
        let mut g = NodeSpec::new(100 + gi, &format!("group {}", gi + 1));
        g.inserts.push(DeviceSlot::new(next(), Filter::new(FilterMode::HighPass, 30.0, 0.0)));
        g.inserts.push(DeviceSlot::new(next(), Gain::new(0.0)));
        spec.nodes.push(g);
    }
    for ri in 0..2 {
        let mut r = NodeSpec::new(200 + ri, &format!("return {}", ri + 1));
        r.inserts.push(DeviceSlot::new(next(), Delay::new(if ri == 0 { 350.0 } else { 520.0 }, 0.4, 1.0)));
        r.inserts.push(DeviceSlot::new(next(), Filter::new(FilterMode::LowPass, 6000.0, 0.0)));
        spec.nodes.push(r);
    }
    let mut m = NodeSpec::master();
    m.inserts.push(DeviceSlot::new(next(), Gain::new(0.0)));
    spec.nodes.push(m);
    spec
}

/// A graph whose paths have different latencies, for the delay compensation test: an impulse on
/// three tracks, one through a 100-frame latency device, one through 37 frames, one direct; one
/// sends to a return with a 10-frame device.
pub fn latency_graph(sr: f64, block: usize, at: i64) -> GraphSpec {
    let tempo = TempoMap::constant(sr, 120.0);
    let mut spec = GraphSpec::new(sr, block, tempo);
    spec.master.ceiling_dbtp = None;
    let imp = Arc::new(AudioData::mono(vec![0.25]));
    for (k, lat) in [(1u64, 100u32), (2, 37), (3, 0)] {
        let mut n = NodeSpec::new(k, &format!("t{k}"));
        n.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(at, imp.clone())], notes: vec![] });
        if lat > 0 {
            n.inserts.push(DeviceSlot::new(10 + k, LatencyDelay::new(lat)));
        }
        if k == 3 {
            n.sends.push(SendSpec { to: NodeId(50), level_db: 0.0, pre_fader: false });
        }
        spec.nodes.push(n);
    }
    let mut r = NodeSpec::new(50, "ret");
    r.inserts.push(DeviceSlot::new(60, LatencyDelay::new(10)));
    spec.nodes.push(r);
    spec.nodes.push(NodeSpec::master());
    spec
}
