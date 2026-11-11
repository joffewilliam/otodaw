//! The metronome and the input monitor as engine devices.

mod common;

use common::*;
use engine::device::{DeviceInfo, DeviceKind, ProcessCtx};
use engine::{render, Device, DeviceSlot, GraphSpec, NodeSpec, ParamInfo, RenderOptions, SigChange, TempoChange, TempoMap};
use recording::metronome::{self, Metronome};
use recording::monitor::{self, InputMonitor};
use recording::ring::{frame_ring, FrameProducer};
use recording::sim::SimConfig;
use std::sync::atomic::Ordering;

// ---------------------------------------------------------------------------------------------
// Metronome

const CLICK_LEN: usize = 1440;

fn render_metronome(tempo: &TempoMap, block: usize, setup: impl FnOnce(&mut Metronome), frames: i64) -> Vec<f32> {
    let mut m = Metronome::new(tempo.clone());
    setup(&mut m);
    let mut spec = GraphSpec::new(tempo.sample_rate(), block, tempo.clone());
    spec.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "click");
    n.instrument = Some(DeviceSlot::new(1, m));
    spec.nodes.push(n);
    let r = render(spec, &RenderOptions::frames(0, frames)).unwrap();
    assert_eq!(r.latency, 0);
    r.audio[0].clone()
}

/// The frames where a click begins: the first nonzero frame after silence.
fn onsets(x: &[f32]) -> Vec<usize> {
    let mut out = vec![];
    let mut i = 0;
    while i < x.len() {
        if x[i] != 0.0 {
            out.push(i);
            i += CLICK_LEN;
        } else {
            i += 1;
        }
    }
    out
}

fn peak(x: &[f32], at: usize) -> f32 {
    x[at..(at + CLICK_LEN).min(x.len())].iter().fold(0f32, |a, v| a.max(v.abs()))
}

fn crossings(x: &[f32], at: usize, n: usize) -> usize {
    x[at..at + n].windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count()
}

/// Every beat of every bar, from the tempo map alone: (frame, first beat of a bar).
fn expected_clicks(t: &TempoMap, bars: i64) -> Vec<(i64, bool)> {
    let mut v = vec![];
    for bar in 0..bars {
        let b0 = t.beat_of_bar(bar);
        let (num, den) = t.sig_at_beat(b0);
        for j in 0..num {
            let beat = b0 + j as f64 * 4.0 / den as f64;
            v.push((t.frame_of_beat(beat).round() as i64, j == 0));
        }
    }
    v
}

#[test]
fn the_clicks_land_on_the_beat_frames_to_the_sample() {
    // 4/4 at a tempo that does not divide the rate: the beats fall between frames
    let t = TempoMap::constant(48000.0, 97.3);
    let x = render_metronome(&t, 256, |_| {}, t.frame_of_bar(5));
    let want: Vec<usize> = expected_clicks(&t, 5).iter().map(|c| c.0 as usize).collect();
    assert_eq!(onsets(&x), want);
}

#[test]
fn the_clicks_follow_tempo_and_meter_changes() {
    let t = TempoMap::new(
        44100.0,
        &[TempoChange::step(0.0, 100.0), TempoChange::step(7.0, 143.0), TempoChange::step(15.5, 72.0)],
        &[SigChange { bar: 0, num: 3, den: 4 }, SigChange { bar: 2, num: 7, den: 8 }, SigChange { bar: 4, num: 4, den: 4 }],
    )
    .unwrap();
    let x = render_metronome(&t, 128, |_| {}, t.frame_of_bar(7));
    let want = expected_clicks(&t, 7);
    let got = onsets(&x);
    assert_eq!(got, want.iter().map(|c| c.0 as usize).collect::<Vec<_>>());
    // 3 + 3 + 7 + 7 + 4 + 4 + 4 clicks
    assert_eq!(want.len(), 32);
    // the first beat of each bar is the accent: the louder click
    let p: Vec<f32> = got.iter().map(|g| peak(&x, *g)).collect();
    for (k, (_, accent)) in want.iter().enumerate() {
        if *accent {
            assert!(p[k] > 0.2, "click {k} should be the accent: {}", p[k]);
        } else {
            assert!(p[k] < 0.17, "click {k} should be a plain beat: {}", p[k]);
        }
    }
}

#[test]
fn the_clicks_follow_a_tempo_ramp() {
    // 90 BPM, then 90 -> 160 over beats 8 .. 24, then 160; 7/8 from bar 3 (inside the ramp)
    let t = TempoMap::new(
        48000.0,
        &[TempoChange::step(0.0, 90.0), TempoChange::step(8.0, 90.0), TempoChange { beat: 24.0, bpm: 160.0, ramp: true }],
        &[SigChange { bar: 0, num: 4, den: 4 }, SigChange { bar: 3, num: 7, den: 8 }],
    )
    .unwrap();
    let x = render_metronome(&t, 333, |_| {}, t.frame_of_bar(9));
    let want = expected_clicks(&t, 9);
    assert_eq!(onsets(&x), want.iter().map(|c| c.0 as usize).collect::<Vec<_>>());
    // the beats get closer through the ramp
    let gaps: Vec<i64> = want.windows(2).map(|w| w[1].0 - w[0].0).collect();
    assert!(gaps[9] < gaps[8] && gaps[15] < gaps[9], "{gaps:?}");
    // and not by the block size
    assert!(render_metronome(&t, 17, |_| {}, t.frame_of_bar(9)) == x);
}

#[test]
fn the_output_does_not_depend_on_the_block_size() {
    let t = TempoMap::constant(48000.0, 133.0);
    let frames = t.frame_of_bar(3);
    let a = render_metronome(&t, 1024, |_| {}, frames);
    for block in [17, 64, 256, 333] {
        let b = render_metronome(&t, block, |_| {}, frames);
        assert!(a == b, "block {block} differs from block 1024");
    }
}

#[test]
fn the_first_beat_is_louder_and_higher() {
    let t = TempoMap::constant(48000.0, 120.0);
    let x = render_metronome(&t, 256, |_| {}, t.frame_of_bar(2));
    let on = onsets(&x);
    assert_eq!(on.len(), 8);
    // default level -12 dB: the accent is full, the other beats 60% (the fast decay keeps the
    // highest sample a little under the amplitude)
    let full = 10f32.powf(-12.0 / 20.0);
    let (pa, pb) = (peak(&x, on[0]), peak(&x, on[1]));
    assert!(pa > 0.85 * full && pa <= full, "{pa}");
    assert!(pb > 0.85 * 0.6 * full && pb <= 0.6 * full, "{pb}");
    // 1.6 kHz against 1 kHz: 32 and 20 zero crossings in 10 ms
    let (a, b) = (crossings(&x, on[0], 480), crossings(&x, on[1], 480));
    assert!((31..=33).contains(&a), "{a}");
    assert!((19..=21).contains(&b), "{b}");
    // the bar after the first starts with an accent again
    assert!((peak(&x, on[4]) - pa).abs() < 1e-6);
    assert!((peak(&x, on[5]) - pb).abs() < 1e-6);
}

#[test]
fn the_click_is_a_short_decaying_burst_that_ends_in_silence() {
    let t = TempoMap::constant(48000.0, 120.0);
    let x = render_metronome(&t, 256, |_| {}, 24000);
    // zero after 30 ms, until the next beat
    assert!(x[CLICK_LEN..24000].iter().all(|v| *v == 0.0));
    // it starts at the first frame and rises over the attack
    assert!(x[0] != 0.0);
    let early = x[..14].iter().fold(0f32, |a, v| a.max(v.abs()));
    assert!(early < peak(&x, 0), "the click should rise, not start at full level");
    // the energy in the last 10 ms is a small part of the first 10 ms
    let e = |a: usize, b: usize| x[a..b].iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
    assert!(e(CLICK_LEN - 480, CLICK_LEN) < 0.01 * e(0, 480));
}

#[test]
fn the_level_parameter_sets_the_click_level() {
    let t = TempoMap::constant(48000.0, 120.0);
    let quiet = render_metronome(&t, 256, |m| engine::Device::set_param(m, metronome::PARAM_LEVEL, -6.0), 1000);
    let normal = render_metronome(&t, 256, |_| {}, 1000);
    let ratio = peak(&quiet, 0) / peak(&normal, 0);
    assert!((ratio - 2f32).abs() < 0.01, "6 dB more should be twice the level: {ratio}");
    // the level is limited to the range the parameter declares
    let m = Metronome::new(t.clone());
    let info: Vec<ParamInfo> = m.params();
    let level = info.iter().find(|p| p.id == metronome::PARAM_LEVEL).unwrap();
    assert_eq!((level.min, level.max), (-60.0, 0.0));
}

#[test]
fn the_metronome_can_be_switched_off() {
    let t = TempoMap::constant(48000.0, 120.0);
    let x = render_metronome(&t, 256, |m| engine::Device::set_param(m, metronome::PARAM_ON, 0.0), t.frame_of_bar(2));
    assert!(x.iter().all(|v| *v == 0.0));
}

#[test]
fn count_in_only_stops_the_clicks_at_the_count_in_end() {
    let t = TempoMap::constant(48000.0, 120.0);
    let end = t.frame_of_bar(2);
    let x = render_metronome(
        &t,
        256,
        |m| {
            engine::Device::set_param(m, metronome::PARAM_COUNT_IN_ONLY, 1.0);
            engine::Device::set_param(m, metronome::PARAM_COUNT_IN_END, end as f64);
        },
        t.frame_of_bar(5),
    );
    let got = onsets(&x);
    // the 8 clicks of bars 1 and 2, none from the frame the recording starts
    assert_eq!(got.len(), 8, "{got:?}");
    assert!(got.iter().all(|g| (*g as i64) < end));
    assert!(x[end as usize..].iter().all(|v| *v == 0.0));
    // with no count-in end set, "count-in only" is silent
    let y = render_metronome(&t, 256, |m| engine::Device::set_param(m, metronome::PARAM_COUNT_IN_ONLY, 1.0), t.frame_of_bar(2));
    assert!(y.iter().all(|v| *v == 0.0));
    // and with the option off the end frame is ignored
    let z = render_metronome(&t, 256, |m| engine::Device::set_param(m, metronome::PARAM_COUNT_IN_END, end as f64), t.frame_of_bar(5));
    assert_eq!(onsets(&z).len(), 20);
}

#[test]
fn a_click_on_the_count_in_end_frame_is_not_played() {
    let t = TempoMap::constant(48000.0, 120.0);
    // the end is the downbeat of bar 3 exactly
    let end = t.frame_of_bar(2);
    let x = render_metronome(
        &t,
        256,
        |m| {
            engine::Device::set_param(m, metronome::PARAM_COUNT_IN_ONLY, 1.0);
            engine::Device::set_param(m, metronome::PARAM_COUNT_IN_END, end as f64);
        },
        end + 3000,
    );
    assert!(x[end as usize..].iter().all(|v| *v == 0.0));
    assert!(x[end as usize - 24000..end as usize - 24000 + 100].iter().any(|v| *v != 0.0), "the last count-in beat should sound");
}

#[test]
fn the_state_round_trips() {
    let t = TempoMap::constant(48000.0, 120.0);
    let mut m = Metronome::new(t.clone());
    m.set_param(metronome::PARAM_LEVEL, -20.0);
    m.set_param(metronome::PARAM_COUNT_IN_ONLY, 1.0);
    m.set_param(metronome::PARAM_COUNT_IN_END, 123456.0);
    let s = m.state();
    let mut n = Metronome::new(t);
    n.load_state(&s).unwrap();
    for p in [metronome::PARAM_LEVEL, metronome::PARAM_ON, metronome::PARAM_COUNT_IN_ONLY, metronome::PARAM_COUNT_IN_END] {
        assert_eq!(m.param(p), n.param(p), "parameter {p}");
    }
    assert!(n.load_state(b"junk").is_err());
}

#[test]
fn the_engine_param_message_switches_the_click_while_playing() {
    // through the real engine: the metronome in the rig is "count-in only" with no end set, so
    // it is silent; turn the option off and it clicks, at the frames the tempo map gives
    let mut r = rig(SimConfig { loopback: false, ..SimConfig::default() });
    r.sim.keep_output = true;
    r.eng.set_param(METRO, metronome::PARAM_COUNT_IN_ONLY, 0.0);
    r.eng.set_param(METRO, metronome::PARAM_LEVEL, -6.0);
    r.eng.seek(0);
    r.eng.play();
    r.run(BAR as u64 * 2);
    // the music is there too: take it off to leave the click
    let out = &r.sim.output;
    let start = out.len() - 2 * BAR as usize;
    let click = |e: usize| out[start + e][0] - r.music[e];
    // the graph switches at a bar line and the engine fades in: look at bar 2
    let bar2 = BAR as usize;
    let near_beat: f32 = (0..800).map(|j| click(bar2 + j).abs()).fold(0.0, f32::max);
    let between: f32 = (3000..20000).map(|j| click(bar2 + j).abs()).fold(0.0, f32::max);
    assert!(near_beat > 0.1, "no click on the downbeat: {near_beat}");
    assert!(between < 1e-5, "sound between the clicks: {between}");
}

// ---------------------------------------------------------------------------------------------
// Input monitor

/// A pass-through effect that pushes `extra` frames into the monitor's ring on every block,
/// after the monitor has read its share: a stand-in for an input clock that runs fast (or slow).
/// With `sine` set, `extra` is refilled each block with the next frames of a 440 Hz sine at 0.5,
/// from frame `sine`.
struct Feeder {
    producer: FrameProducer,
    extra: Vec<f32>,
    sine: Option<u64>,
}

/// Frames `from..from + n` of the 440 Hz sine at 0.5, interleaved stereo.
fn sine_frames(from: u64, n: usize) -> Vec<f32> {
    (from..from + n as u64).flat_map(|t| [sine_at(t), sine_at(t)]).collect()
}

fn sine_at(t: u64) -> f32 {
    0.5 * (std::f64::consts::TAU * 440.0 * t as f64 / 48000.0).sin() as f32
}

/// The largest step from one frame to the next of the 440 Hz sine at 0.5.
const SINE_STEP: f32 = 0.5 * std::f32::consts::TAU * 440.0 / 48000.0;

fn largest_step(x: &[f32]) -> f32 {
    x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max)
}

impl Device for Feeder {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Feeder".into(), kind: DeviceKind::Effect, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![]
    }
    fn prepare(&mut self, _sr: f64, _max_block: usize) {}
    fn process(&mut self, ctx: ProcessCtx<'_>) {
        let n = ctx.frames;
        ctx.output[0][..n].copy_from_slice(&ctx.input[0][..n]);
        ctx.output[1][..n].copy_from_slice(&ctx.input[1][..n]);
        if let Some(t) = self.sine.as_mut() {
            for (i, f) in self.extra.chunks_exact_mut(2).enumerate() {
                f[0] = sine_at(*t + i as u64);
                f[1] = f[0];
            }
            *t += (self.extra.len() / 2) as u64;
        }
        self.producer.push(&self.extra);
    }
    fn reset(&mut self) {}
    fn param(&self, _id: u32) -> f64 {
        0.0
    }
    fn set_param(&mut self, _id: u32, _value: f64) {}
    fn save_state(&self) -> Vec<u8> {
        vec![]
    }
    fn load_state(&mut self, _data: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

fn render_monitor(mon: InputMonitor, feeder: Option<Feeder>, frames: i64) -> Vec<f32> {
    let sr = 48000.0;
    let mut spec = GraphSpec::new(sr, 256, TempoMap::constant(sr, 120.0));
    spec.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "monitor");
    n.instrument = Some(DeviceSlot::new(1, mon));
    if let Some(f) = feeder {
        n.inserts.push(DeviceSlot::new(2, f));
    }
    spec.nodes.push(n);
    render(spec, &RenderOptions::frames(0, frames)).unwrap().audio[0].clone()
}

/// A ramp whose value tells the frame number.
fn ramp(from: usize, to: usize) -> Vec<f32> {
    (from..to).flat_map(|i| [i as f32 / 65536.0, -(i as f32) / 65536.0]).collect()
}

#[test]
fn the_monitor_starts_with_the_prime_delay_and_passes_the_input_unchanged() {
    let (mut p, c, _) = frame_ring(65536);
    p.push(&ramp(0, 20000));
    let mut mon = InputMonitor::new(c, 512, 1024);
    mon.set_param(monitor::PARAM_MONITOR, 1.0);
    let stats = mon.stats();
    let out = render_monitor(mon, None, 256 * 6);
    // the first read leaves `prime` frames in the ring: it starts at frame 20000 - 512 - 256
    let first = 20000 - 512 - 256;
    // after the 5 ms gain ramp the output is the input, sample for sample, up to the 1 ms
    // (48-frame) fade-out before the ring runs dry
    for j in 300..720 {
        let want = (first + j) as f32 / 65536.0;
        assert_eq!(out[j], want, "output frame {j}");
    }
    // the fade goes down to silence with no step
    assert!(out[720..768].windows(2).all(|w| w[1] < w[0]));
    assert!(out[767] < 0.3 / 48.0, "{}", out[767]);
    // the ring ran dry after that: one underrun, then silence
    assert_eq!(stats.underruns.load(Ordering::Relaxed), 1);
    assert!(out[768..].iter().all(|v| *v == 0.0));
}

#[test]
fn the_monitor_skips_ahead_when_the_input_clock_runs_fast() {
    let (mut p, c, _) = frame_ring(1 << 17);
    // 256 frames in the ring at the start: it primes after 2 blocks of feeding
    p.push(&ramp(0, 700));
    let mut mon = InputMonitor::new(c, 512, 1024);
    mon.set_param(monitor::PARAM_MONITOR, 1.0);
    let stats = mon.stats();
    // the feeder adds 300 frames more than the monitor reads, each block
    let extra = ramp(700, 700 + 556);
    let out = render_monitor(mon, Some(Feeder { producer: p, extra: extra.clone(), sine: None }), 256 * 80);
    assert!(stats.skipped.load(Ordering::Relaxed) > 0, "the monitor never skipped");
    // the delay stays within prime + window + a block
    assert!(stats.fill.load(Ordering::Relaxed) <= 512 + 1024 + 256, "fill {}", stats.fill.load(Ordering::Relaxed));
    // it keeps playing: no underrun after it first started
    assert_eq!(stats.underruns.load(Ordering::Relaxed), 0);
    assert!(out[256 * 20..].iter().any(|v| *v != 0.0));
}

#[test]
fn a_skip_ahead_crossfades_with_no_click() {
    let (mut p, c, _) = frame_ring(1 << 17);
    p.push(&sine_frames(0, 700));
    let mut mon = InputMonitor::new(c, 512, 1024);
    mon.set_param(monitor::PARAM_MONITOR, 1.0);
    let stats = mon.stats();
    // 307 frames a block more than the monitor reads: it skips about every 4 blocks (by a
    // number of frames that is not a whole number of the sine's periods)
    let out = render_monitor(mon, Some(Feeder { producer: p, extra: vec![0.0; 2 * 563], sine: Some(700) }), 256 * 80);
    assert!(stats.skipped.load(Ordering::Relaxed) > 5000, "skipped {}", stats.skipped.load(Ordering::Relaxed));
    assert_eq!(stats.underruns.load(Ordering::Relaxed), 0);
    // a jump to another place in the sine would step by up to 1.0
    let step = largest_step(&out[256 * 4..]);
    println!("skip ahead: largest step {step:.4} ({:.2}x the sine's own)", step / SINE_STEP);
    assert!(step < 1.6 * SINE_STEP, "largest step {step} ({:.2}x the sine's own)", step / SINE_STEP);
}

#[test]
fn running_dry_and_starting_again_fade_with_no_click() {
    let (p, c, _) = frame_ring(1 << 17);
    let mut mon = InputMonitor::new(c, 512, 1024);
    mon.set_param(monitor::PARAM_MONITOR, 1.0);
    let stats = mon.stats();
    // 200 frames a block, the monitor reads 256: it runs dry, waits, starts again, many times
    let out = render_monitor(mon, Some(Feeder { producer: p, extra: vec![0.0; 2 * 200], sine: Some(0) }), 256 * 200);
    assert!(stats.underruns.load(Ordering::Relaxed) >= 5, "underruns {}", stats.underruns.load(Ordering::Relaxed));
    let step = largest_step(&out);
    println!("run dry and start again: largest step {step:.4} ({:.2}x the sine's own)", step / SINE_STEP);
    assert!(step < 1.6 * SINE_STEP, "largest step {step} ({:.2}x the sine's own)", step / SINE_STEP);
}

fn sine(freq: f64, amp: f32) -> recording::sim::Performer {
    Box::new(move |t| {
        let s = amp * (std::f64::consts::TAU * freq * t as f64 / 48000.0).sin() as f32;
        [s, -s]
    })
}

/// Noise that is the same for the same frame: lets a test find a frame's input in the output.
fn hash_noise(t: u64) -> f32 {
    let mut x = t.wrapping_mul(0x9E3779B97F4A7C15).wrapping_add(0x1234567);
    x ^= x >> 29;
    x = x.wrapping_mul(0xBF58476D1CE4E5B9);
    x ^= x >> 32;
    ((x & 0xFFFFFF) as f32 / (1u32 << 24) as f32 - 0.5) * 0.8
}

fn quiet_cfg() -> SimConfig {
    SimConfig { loopback: false, ..SimConfig::default() }
}

#[test]
fn a_monitor_that_is_off_makes_no_sound_and_holds_no_input() {
    let mut r = rig_full(quiet_cfg(), 2, true, Some(sine(440.0, 0.5)));
    r.sim.keep_output = true;
    let before = r.sim.output.len();
    r.run(48000);
    let out = &r.sim.output[before..];
    assert!(out.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
}

#[test]
fn a_monitor_that_is_on_plays_the_live_input_a_fixed_delay_late() {
    let mut r = rig_full(quiet_cfg(), 2, true, Some(Box::new(|t| {
        let s = hash_noise(t);
        [s, -s]
    })));
    // output index i is simulated frame t0 + i
    let t0 = r.sim.t as usize;
    r.sim.keep_output = true;
    let before = r.sim.output.len();
    r.eng.set_param(MONITOR, monitor::PARAM_MONITOR, 1.0);
    r.run(48000);
    let out = r.sim.output[before..].to_vec();
    // The delay: the output at output frame i is the input at input frame i + t0 - d.
    let mut found = None;
    for d in 0..4000usize {
        let same = (30000..32000).all(|i| out[i][0] == hash_noise((i + t0 - d) as u64));
        if same {
            found = Some(d);
            break;
        }
    }
    let d = found.expect("the output is not the input at any delay up to 4000 frames");
    // at least the prime, and no more than the prime and the two callbacks
    assert!((512..=512 + 512 + 512).contains(&d), "delay {d}");
    // the right side carries the right channel
    assert!((out[31000][1] + out[31000][0]).abs() < 1e-9);
    // and the delay is the same ten seconds later
    r.run(480000);
    let n = r.sim.output.len();
    let late = &r.sim.output;
    assert!((n - 2000..n - 1000).all(|i| late[i][0] == hash_noise((i + t0 - d) as u64)), "the delay moved");
}

#[test]
fn the_monitor_level_scales_the_output() {
    let mut r = rig_full(quiet_cfg(), 2, true, Some(sine(440.0, 0.5)));
    r.sim.keep_output = true;
    r.eng.set_param(MONITOR, monitor::PARAM_MONITOR, 1.0);
    r.run(24000);
    let a = r.sim.output.len();
    r.run(24000);
    let loud = r.sim.output[a..].iter().fold(0f32, |m, f| m.max(f[0].abs()));
    r.eng.set_param(MONITOR, monitor::PARAM_LEVEL, -6.0);
    r.run(24000);
    let b = r.sim.output.len();
    r.run(24000);
    let soft = r.sim.output[b..].iter().fold(0f32, |m, f| m.max(f[0].abs()));
    assert!((loud - 0.5).abs() < 0.01, "{loud}");
    assert!((soft / loud - 0.5012).abs() < 0.01, "{}", soft / loud);
}

#[test]
fn switching_the_monitor_off_fades_without_a_click() {
    let mut r = rig_full(quiet_cfg(), 2, true, Some(sine(440.0, 0.5)));
    r.sim.keep_output = true;
    r.eng.set_param(MONITOR, monitor::PARAM_MONITOR, 1.0);
    r.run(24000);
    let a = r.sim.output.len();
    r.eng.set_param(MONITOR, monitor::PARAM_MONITOR, 0.0);
    r.run(24000);
    let out = &r.sim.output[a..];
    // a 440 Hz sine at 0.5 changes by at most 0.03 per frame; a hard cut would jump by 0.5
    let worst = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
    assert!(worst < 0.04, "the output jumps by {worst}");
    // and it ends in silence
    assert!(out[out.len() - 4000..].iter().all(|f| f[0] == 0.0));
    assert!(out.iter().any(|f| f[0] != 0.0));
}

#[test]
fn the_monitor_state_round_trips() {
    let (_, c, _) = frame_ring(1024);
    let mut m = InputMonitor::new(c, 256, 256);
    m.set_param(monitor::PARAM_MONITOR, 1.0);
    m.set_param(monitor::PARAM_LEVEL, -9.5);
    let s = m.save_state();
    let (_, c2, _) = frame_ring(1024);
    let mut n = InputMonitor::new(c2, 256, 256);
    n.load_state(&s).unwrap();
    assert_eq!(n.param(monitor::PARAM_MONITOR), 1.0);
    assert_eq!(n.param(monitor::PARAM_LEVEL), -9.5);
}
