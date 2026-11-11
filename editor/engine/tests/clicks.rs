//! No clicks and no zipper noise, by measurement, through the real-time path (`Engine` +
//! `AudioSide`, 256-frame blocks at 48 kHz, as the live player runs):
//! - a fader, pan, send level or master gain moved 30 or 60 times a second leaves sidebands under
//!   -70 dBc on a 1 kHz tone; one jump and a mute make no step;
//! - a jump in a gain lane is spread over the 2 ms before it, and a sweep still follows its
//!   curve exactly;
//! - play from stopped fades in, and fades a ringing tail out before it resets the devices;
//! - an effect bypassed, added, removed or replaced while playing crossfades;
//! - an automation lane added, edited or removed while playing crossfades;
//! - a clip with no fades that cuts into its sample, and a looped clip's seam, make no step.
//!
//! The measures are the audit's (`examples/audit_zipper.rs`): a clip of constant 1.0 shows the
//! gain itself, so its largest sample-to-sample step is the click; a 100 Hz tone shows the step
//! next to the tone's own.

#[path = "../examples/audit_common/mod.rs"]
mod common;
use common::*;

use engine::automation::{Curve, Point, Shape};
use engine::devices::{Delay, Gain};
use engine::{AudioClip, AudioData, AudioSide, ClipSet, DeviceId, DeviceSlot, Engine, EngineConfig, GraphSpec, Lane, NodeId, NodeSpec, Output, SendSpec, Target, TempoMap};
use std::sync::atomic::Ordering;
use std::sync::Arc;

const BLOCK: usize = 256;
const LEN: usize = 6 * 48000;
/// 5 ms.
const XF: usize = 240;

fn data(x: Vec<f32>) -> Arc<AudioData> {
    Arc::new(AudioData::mono(x))
}
fn one() -> Arc<AudioData> {
    data(vec![1.0; LEN])
}
/// A 100 Hz cosine at 0.5: the bar lines (whole seconds at 120 BPM) land on its peaks.
fn tone() -> Arc<AudioData> {
    data((0..LEN).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / SR).cos()) as f32).collect())
}
/// The largest sample-to-sample step of the 100 Hz tone itself.
fn natural() -> f32 {
    max_step(&sine(100.0, 0.5, 48000), 0, 48000).0
}

/// One track (node 1) playing `src` from frame 0 with no clip fades, no limiter.
fn song(src: &Arc<AudioData>, f: impl FnOnce(&mut GraphSpec, &mut NodeSpec)) -> GraphSpec {
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "t");
    n.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(0, src.clone())], notes: vec![] });
    f(&mut s, &mut n);
    s.nodes.push(n);
    s
}

fn start(spec: GraphSpec) -> (Engine, AudioSide) {
    let (mut eng, audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(spec).unwrap();
    eng.play();
    (eng, audio)
}

/// Run `frames` in `cb`-frame callbacks; `at(frame, engine)` runs before each callback.
fn run(eng: &mut Engine, audio: &mut AudioSide, frames: usize, cb: usize, mut at: impl FnMut(usize, &mut Engine)) -> Vec<f32> {
    let mut l = vec![0f32; frames];
    let mut r = vec![0f32; frames];
    let mut done = 0;
    while done < frames {
        at(done, eng);
        let n = cb.min(frames - done);
        audio.process(&mut l[done..done + n], &mut r[done..done + n]);
        done += n;
        eng.poll();
    }
    l
}

/// A control swept over one second from frame 48000, sent `rate` times a second: the value
/// 0..1 when an update is due at `frame`.
struct Stepper {
    rate: f64,
    last: i64,
}
impl Stepper {
    fn due(&mut self, frame: usize) -> Option<f64> {
        if frame < 48000 {
            return None;
        }
        let t = ((frame - 48000) as f64 / SR).min(1.0);
        let k = (t * self.rate).floor() as i64;
        if k == self.last {
            return None;
        }
        self.last = k;
        Some((k as f64 / self.rate).min(1.0))
    }
}

/// Worst sideband (dBc) of a 1 kHz tone while `set` gets a sweep at `rate` updates a second,
/// through `cb`-frame device callbacks.
fn sideband(rate: f64, cb: usize, spec: GraphSpec, mut set: impl FnMut(&mut Engine, f64)) -> f64 {
    let (mut eng, mut audio) = start(spec);
    let mut st = Stepper { rate, last: -1 };
    let out = run(&mut eng, &mut audio, 2 * 48000 + 1024, cb, |f, e| {
        if let Some(x) = st.due(f) {
            set(e, x);
        }
    });
    // the sidebands are measured on the output alone; the reference argument is not used for them
    compare(&out[48000..96000], &out[48000..96000], 1000.0, rate).side_dbc
}

#[test]
fn a_fader_moved_30_or_60_times_a_second_makes_no_zipper_noise() {
    let src = data(sine(1000.0, 0.5, LEN));
    // device callbacks of 256 frames, 10 ms (480, a shared-mode Windows device) and 1024
    for (rate, cb) in [(30.0, 256), (60.0, 256), (30.0, 480), (60.0, 480), (30.0, 1024), (60.0, 1024)] {
        let vol = sideband(rate, cb, song(&src, |_, _| {}), |e, x| e.set_fader(NodeId(1), (-40.0 * x) as f32, 0.0, false));
        let pan = sideband(rate, cb, song(&src, |_, n| n.pan = -1.0), |e, x| e.set_fader(NodeId(1), 0.0, (-1.0 + 2.0 * x) as f32, false));
        let send = sideband(
            rate,
            cb,
            song(&src, |s, n| {
                n.output = Output::None;
                n.sends.push(SendSpec { to: NodeId(2), level_db: 0.0, pre_fader: false });
                s.nodes.push(NodeSpec::new(2, "ret"));
            }),
            |e, x| e.set_send(NodeId(1), 0, (-40.0 * x) as f32),
        );
        let master = sideband(rate, cb, song(&src, |_, _| {}), |e, x| e.set_master_gain((-40.0 * x) as f32));
        for (name, v) in [("volume", vol), ("pan", pan), ("send", send), ("master gain", master)] {
            println!("{name} at {rate} updates a second, {cb}-frame callbacks: sidebands at {v:.1} dBc");
            assert!(v < -70.0, "{name} at {rate} updates a second, {cb}-frame callbacks: sidebands at {v:.1} dBc");
        }
    }
}

#[test]
fn a_fader_jump_and_a_mute_make_no_step_and_come_soon() {
    let nat = natural();
    // mute: 5 ms
    let muted = |src: &Arc<AudioData>| {
        let (mut eng, mut audio) = start(song(src, |_, _| {}));
        run(&mut eng, &mut audio, 3 * 48000, BLOCK, |f, e| {
            if f == 48128 {
                e.set_fader(NodeId(1), 0.0, 0.0, true);
            }
            if f == 96000 {
                e.set_fader(NodeId(1), 0.0, 0.0, false);
            }
        })
    };
    let d = muted(&one());
    let silent = d[48128..].iter().position(|v| *v == 0.0).unwrap();
    assert!(silent <= BLOCK + XF, "mute reaches silence after {silent} frames");
    assert!(max_step(&d, 40000, 3 * 48000).0 < 1.05 / XF as f32);
    let t = muted(&tone());
    assert!(max_step(&t, 40000, 3 * 48000).0 < 1.05 * nat);
    // one jump of the fader: 30 ms, a straight line in dB
    let jumped = |src: &Arc<AudioData>| {
        let (mut eng, mut audio) = start(song(src, |_, _| {}));
        run(&mut eng, &mut audio, 2 * 48000, BLOCK, |f, e| {
            if f == 48128 {
                e.set_fader(NodeId(1), -40.0, 0.0, false);
            }
        })
    };
    let d = jumped(&one());
    let first = d[48000..].iter().position(|v| *v != 1.0).unwrap() + 48000;
    assert!(first <= 48128 + BLOCK, "the move starts at the next block, frame {first}");
    assert!((d[first + 1440] - 0.01).abs() < 1e-6, "at -40 dB 30 ms on: {}", d[first + 1440]);
    assert!(max_step(&d, 40000, 2 * 48000).0 < 0.004, "{}", max_step(&d, 40000, 2 * 48000).0);
    assert!(max_step(&jumped(&tone()), 40000, 2 * 48000).0 < 1.05 * nat);
}

#[test]
fn a_jump_in_a_volume_lane_is_spread_and_a_sweep_stays_exact() {
    let hold = |at: i64| Curve::new(vec![Point { frame: 0, value: 0.0, shape: Shape::Hold }, Point { frame: at, value: -12.0, shape: Shape::Hold }]).unwrap();
    let play = |src: &Arc<AudioData>, at: i64| {
        let (mut eng, mut audio) = start(song(src, |_, n| n.automation.push(Lane { target: Target::Volume, curve: hold(at) })));
        run(&mut eng, &mut audio, 2 * 48000, BLOCK, |_, _| {})
    };
    let d = play(&one(), 48100);
    let (step, at) = max_step(&d, 40000, 2 * 48000);
    // 12 dB over 96 frames along a half cosine in dB: 0.0139 at the steepest frame (unslewed:
    // 0.749 in one frame)
    assert!(step < 0.015, "largest step {step} at {at}");
    assert_eq!(d[48100 - 96], 1.0, "nothing moves before the 2 ms ahead of the jump");
    assert!(d[48100 - 95] < 1.0);
    assert!((d[48100] - 10f32.powf(-0.6)).abs() < 1e-6, "the new level at the jump: {}", d[48100]);
    // on the 100 Hz tone, at any phase: the gain's slope adds to the tone's own, to about 1.3
    // times it at most (unslewed: up to 57 times)
    for k in 0..8 {
        let jump = 48100 + k * 60;
        let t = max_step(&play(&tone(), jump), 40000, 2 * 48000).0 / natural();
        assert!(t < 1.4, "jump at frame {jump}: largest step {t:.2}x the tone's own");
    }

    // a sweep: the ideal one to float accuracy, the same for any callback size
    let wave = sine(1000.0, 0.5, LEN);
    let src = data(wave.clone());
    let lin = Curve::new(vec![Point { frame: 48000, value: 0.0, shape: Shape::Linear }, Point { frame: 96000, value: -40.0, shape: Shape::Linear }]).unwrap();
    let ideal: Vec<f32> = (0..48000).map(|i| wave[48000 + i] * 10f64.powf(-40.0 * (i as f64 / SR) / 20.0) as f32).collect();
    let mut first: Option<Vec<f32>> = None;
    for cb in [256usize, 480, 64] {
        let (mut eng, mut audio) = start(song(&src, |_, n| n.automation.push(Lane { target: Target::Volume, curve: lin.clone() })));
        let out = run(&mut eng, &mut audio, 2 * 48000 + BLOCK, cb, |_, _| {});
        let diff = diff_db(&out[48000..96000], &ideal);
        assert!(diff < -140.0, "callback {cb}: {diff:.1} dB from the ideal sweep");
        match &first {
            None => first = Some(out),
            Some(a) => assert!(a == &out, "callback {cb} gives other samples"),
        }
    }
}

#[test]
fn play_from_stopped_fades_in() {
    let play = |src: &Arc<AudioData>| {
        let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
        eng.submit(song(src, |_, _| {})).unwrap();
        eng.seek(100_012);
        run(&mut eng, &mut audio, 48000, BLOCK, |f, e| {
            if f == 24064 {
                e.play();
            }
        })
    };
    let d = play(&one());
    let (step, at) = max_step(&d, 20000, 48000);
    assert!(step < 1.05 / XF as f32, "largest step {step} at {at}");
    let first = d.iter().position(|v| *v != 0.0).unwrap();
    assert_eq!(d[first + XF], 1.0, "full level 5 ms after the first sound");
    assert!(max_step(&play(&tone()), 20000, 48000).0 < 1.05 * natural());
}

#[test]
fn a_clip_that_starts_at_the_play_frame_keeps_its_attack() {
    // play from the frame a clip starts at: no fade in (the clip plays its sample from the first
    // frame, so it has none of its own either)
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "t");
    n.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(9600, one())], notes: vec![] });
    s.nodes.push(n);
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(s).unwrap();
    eng.seek(9600);
    eng.play();
    let d = run(&mut eng, &mut audio, 4800, BLOCK, |_, _| {});
    assert_eq!(d[0], 1.0, "full level from the first frame");
}

#[test]
fn play_fades_a_ringing_tail_out_before_the_reset() {
    let burst: Vec<f32> = sine(100.0, 0.5, LEN).iter().enumerate().map(|(i, v)| if i < 40_000 { *v } else { 0.0 }).collect();
    let (mut eng, mut audio) = start(song(&data(burst), |_, n| n.inserts.push(DeviceSlot::new(7, Delay::new(250.0, 0.8, 0.5)))));
    let o = run(&mut eng, &mut audio, 2 * 48000, BLOCK, |f, e| {
        if f == 43_008 {
            e.stop();
        }
        if f == 48_128 {
            e.seek(200_000);
            e.play();
        }
    });
    assert!(o[47_000..48_128].iter().any(|v| v.abs() > 0.1), "the tail rings when play comes");
    let (step, at) = max_step(&o, 44_000, 2 * 48000);
    assert!(step < 2.0 * natural(), "largest step {step} at {at}");
    // the tail is gone 5 ms and a block on, and the song plays from the new place (silence there)
    assert!(o[48_128 + BLOCK + XF + BLOCK..].iter().all(|v| *v == 0.0));
}

#[test]
fn a_play_while_a_tail_rings_starts_the_fade_after_the_call_whatever_the_callback_sizes() {
    let burst: Vec<f32> = sine(100.0, 0.5, LEN).iter().enumerate().map(|(i, v)| if i < 40_000 { *v } else { 0.0 }).collect();
    let spec = || song(&data(burst.clone()), |_, n| n.inserts.push(DeviceSlot::new(7, Delay::new(250.0, 0.8, 0.5))));
    // the play out of silence: what any play from frame 20000 must give
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(spec()).unwrap();
    eng.seek(20_000);
    eng.play();
    let want = run(&mut eng, &mut audio, 24_000, BLOCK, |_, _| {});
    // (a transport command takes effect at the audio side's next block: the play is sent on a
    // block boundary)
    for cb in [256usize, 17, 480, 1024] {
        let (mut eng, mut audio) = start(spec());
        let mut called = None;
        let o = run(&mut eng, &mut audio, 80_000, cb, |f, e| {
            if f >= 30_000 && f < 30_000 + cb {
                e.stop();
            }
            if called.is_none() && f >= 47_000 && f % BLOCK == 0 {
                called = Some(f);
                e.seek(20_000);
                e.play();
            }
        });
        let at = called.unwrap();
        assert!(o[at..at + XF].iter().any(|v| v.abs() > 0.01), "callback {cb}: the tail rings at the play");
        assert_eq!(o[at + XF - 1], 0.0, "callback {cb}: faded out");
        assert!(o[at + XF..at + XF + 24_000] == want[..], "callback {cb}: the play starts {XF} frames after the call, as from silence");
    }
}

#[test]
fn an_edit_while_stopped_makes_no_sound() {
    let (mut eng, mut audio) = start(song(&one(), |_, _| {}));
    let o = run(&mut eng, &mut audio, 48_000, BLOCK, |f, e| {
        if f == 10_240 {
            e.stop();
        }
        if f == 20_480 {
            // the clips change: playing, the old ones would fade out beside the new
            e.submit(song(&tone(), |_, _| {})).unwrap();
        }
    });
    assert!(o[10_240 + XF + BLOCK..].iter().all(|v| *v == 0.0), "sound while stopped");
}

/// Play `first`, hand in `second` at frame 48128 (it switches in at the bar line, frame 96000),
/// and give the largest step of a constant 1.0 and of the 100 Hz tone after frame 90000.
fn switch(first: &dyn Fn(&mut NodeSpec), second: &dyn Fn(&mut NodeSpec)) -> (f32, f32, Vec<f32>) {
    let go = |src: &Arc<AudioData>| {
        let (mut eng, mut audio) = start(song(src, |_, n| first(n)));
        let out = run(&mut eng, &mut audio, 3 * 48000, BLOCK, |f, e| {
            if f == 48128 {
                e.submit(song(src, |_, n| second(n))).unwrap();
            }
        });
        assert!(eng.settled());
        let sh = audio.shared();
        assert_eq!(sh.devices_missing.load(Ordering::Relaxed), 0);
        assert_eq!(sh.garbage_leaked.load(Ordering::Relaxed), 0);
        out
    };
    let d = go(&one());
    let t = go(&tone());
    (max_step(&d, 90000, 3 * 48000).0, max_step(&t, 90000, 3 * 48000).0, d)
}

/// 0.75 of gain (0 to -12 dB) over the 5 ms crossfade, with a margin.
const XF_STEP: f32 = 1.05 * 0.75 / XF as f32;
const G12: f32 = 0.251_188_64;

fn bypassed(mut s: DeviceSlot) -> DeviceSlot {
    s.bypass = true;
    s
}

#[test]
fn an_effect_bypassed_while_playing_crossfades() {
    let nat = natural();
    let cases: [(&str, &dyn Fn(&mut NodeSpec), &dyn Fn(&mut NodeSpec), f32); 4] = [
        ("bypass on, the device kept", &|n| n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0))), &|n| n.inserts.push(bypassed(DeviceSlot::keep(7))), 1.0),
        ("bypass on, a new device", &|n| n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0))), &|n| n.inserts.push(bypassed(DeviceSlot::new(8, Gain::new(-12.0)))), 1.0),
        ("bypass off, the device kept", &|n| n.inserts.push(bypassed(DeviceSlot::new(7, Gain::new(-12.0)))), &|n| n.inserts.push(DeviceSlot::keep(7)), G12),
        ("bypass off, a new device", &|n| n.inserts.push(bypassed(DeviceSlot::new(7, Gain::new(-12.0)))), &|n| n.inserts.push(DeviceSlot::new(8, Gain::new(-12.0))), G12),
    ];
    for (name, a, b, end) in cases {
        let (dc, tn, d) = switch(a, b);
        assert!(dc < XF_STEP, "{name}: step {dc}");
        assert!(tn < 1.05 * nat, "{name}: step on the tone {tn}");
        assert!((d[96000 + XF + 8] - end).abs() < 1e-6, "{name}: level after the fade {}", d[96000 + XF + 8]);
        assert!((d[95999] - (1.0 + G12 - end)).abs() < 1e-6, "{name}: level before the switch {}", d[95999]);
    }
}

#[test]
fn an_effect_added_removed_or_replaced_while_playing_crossfades() {
    let nat = natural();
    let cases: [(&str, &dyn Fn(&mut NodeSpec), &dyn Fn(&mut NodeSpec), f32, f32); 3] = [
        ("added", &|_| {}, &|n| n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0))), 1.0, G12),
        ("removed", &|n| n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0))), &|_| {}, G12, 1.0),
        ("replaced", &|n| n.inserts.push(DeviceSlot::new(7, Gain::new(0.0))), &|n| n.inserts.push(DeviceSlot::new(8, Gain::new(-12.0))), 1.0, G12),
    ];
    for (name, a, b, from, to) in cases {
        let (dc, tn, d) = switch(a, b);
        assert!(dc < XF_STEP, "{name}: step {dc}");
        assert!(tn < 1.05 * nat, "{name}: step on the tone {tn}");
        assert!((d[95999] - from).abs() < 1e-6 && (d[96000 + XF + 8] - to).abs() < 1e-6, "{name}: {} then {}", d[95999], d[96000 + XF + 8]);
    }
}

#[test]
fn a_removed_effect_is_gone_from_the_graphs_that_follow() {
    // remove the insert, then hand in two more songs: the faded-out device does not come back
    let src = data(vec![1.0; 8 * 48000]);
    let (mut eng, mut audio) = start(song(&src, |_, n| n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0)))));
    // bar lines are every 96000 frames
    let out = run(&mut eng, &mut audio, 7 * 48000, BLOCK, |f, e| {
        if f == 48128 {
            e.submit(song(&src, |_, _| {})).unwrap();
        }
        if f == 96000 + 12800 {
            e.submit(song(&src, |_, n| n.volume_db = -6.0)).unwrap();
        }
        if f == 192000 + 12800 {
            // the same id again is a new device
            e.submit(song(&src, |_, n| {
                n.volume_db = -6.0;
                n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0)));
            }))
            .unwrap();
        }
    });
    assert!(eng.settled());
    assert!((out[150_000] - 1.0).abs() < 1e-6);
    assert!((out[250_000] - 10f32.powf(-0.3)).abs() < 1e-5, "{}", out[250_000]);
    assert!((out[300_000] - 10f32.powf(-0.3) * G12).abs() < 1e-5, "{}", out[300_000]);
    assert!(max_step(&out, 40000, out.len()).0 < XF_STEP);
    let sh = audio.shared();
    assert_eq!(sh.devices_missing.load(Ordering::Relaxed), 0);
    assert_eq!(sh.garbage_leaked.load(Ordering::Relaxed), 0);
}

#[test]
fn an_automation_lane_added_edited_or_removed_while_playing_crossfades() {
    let nat = natural();
    let flat = |v: f32| Curve::new(vec![Point { frame: 0, value: v, shape: Shape::Linear }]).unwrap();
    let vol = |v: f32| Lane { target: Target::Volume, curve: flat(v) };
    let par = |v: f32| Lane { target: Target::Param { device: DeviceId(7), param: 0 }, curve: flat(v) };
    let send = |v: f32| Lane { target: Target::Send(0), curve: flat(v) };
    let cases: [(&str, &dyn Fn(&mut NodeSpec), &dyn Fn(&mut NodeSpec), f32, f32); 6] = [
        ("volume lane edited", &|n| n.automation.push(vol(0.0)), &|n| n.automation.push(vol(-12.0)), 1.0, G12),
        ("volume lane removed", &|n| n.automation.push(vol(-12.0)), &|_| {}, G12, 1.0),
        ("volume lane added", &|_| {}, &|n| n.automation.push(vol(-12.0)), 1.0, G12),
        (
            "pan lane added",
            &|_| {},
            &|n| n.automation.push(Lane { target: Target::Pan, curve: flat(1.0) }),
            1.0,
            0.0,
        ),
        (
            "device parameter lane edited",
            &|n| {
                n.inserts.push(DeviceSlot::new(7, Gain::new(0.0)));
                n.automation.push(par(0.0));
            },
            &|n| {
                n.inserts.push(DeviceSlot::keep(7));
                n.automation.push(par(-12.0));
            },
            1.0,
            G12,
        ),
        (
            "send lane edited",
            &|n| {
                n.sends.push(SendSpec { to: NodeId::MASTER, level_db: -90.0, pre_fader: false });
                n.automation.push(send(-90.0));
            },
            &|n| {
                n.sends.push(SendSpec { to: NodeId::MASTER, level_db: -90.0, pre_fader: false });
                n.automation.push(send(-12.0));
            },
            1.0,
            1.0 + G12,
        ),
    ];
    for (name, a, b, from, to) in cases {
        let (dc, tn, d) = switch(a, b);
        // a device parameter's value crossfades (here in dB, so the gain is steepest at the top:
        // 12 dB over 240 frames is 0.0058 a frame); the others crossfade the gain
        assert!(dc < 1.4 / XF as f32, "{name}: step {dc}");
        assert!(tn < 1.05 * nat * from.max(to), "{name}: step on the tone {tn}");
        assert!((d[95999] - from).abs() < 1e-4 && (d[96000 + XF + 8] - to).abs() < 1e-4, "{name}: {} then {}", d[95999], d[96000 + XF + 8]);
    }
}

#[test]
fn clip_edges_and_a_loop_seam_make_no_step() {
    let nat = natural();
    // a clip with no fades that starts and ends on a peak of the tone
    let edges = |src: &Arc<AudioData>| {
        let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
        s.master.ceiling_dbtp = None;
        let mut n = NodeSpec::new(1, "t");
        let mut c = AudioClip::new(48_012, src.clone());
        c.offset = 960;
        c.length = 24_000;
        n.clips = Arc::new(ClipSet { audio: vec![c], notes: vec![] });
        s.nodes.push(n);
        let (mut eng, mut audio) = start(s);
        run(&mut eng, &mut audio, 2 * 48000, BLOCK, |_, _| {})
    };
    let d = edges(&one());
    assert!(max_step(&d, 40000, 2 * 48000).0 < 1.01 / 24.0, "0.5 ms fades: {}", max_step(&d, 40000, 2 * 48000).0);
    let t = edges(&tone());
    // 0.5 at the edge over 24 frames
    assert!(max_step(&t, 40000, 2 * 48000).0 < 1.05 * 0.5 / 24.0, "{}", max_step(&t, 40000, 2 * 48000).0);
    // a loop that is not a whole number of periods
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "t");
    let mut c = AudioClip::new(0, tone());
    c.length = 96_000;
    c.looped = Some((0, 10_120));
    n.clips = Arc::new(ClipSet { audio: vec![c], notes: vec![] });
    s.nodes.push(n);
    let (mut eng, mut audio) = start(s);
    let o = run(&mut eng, &mut audio, 48000, BLOCK, |_, _| {});
    let (step, at) = max_step(&o, 1000, 48000);
    assert!(step < 1.3 * nat, "largest step {step} at {at}");
}
