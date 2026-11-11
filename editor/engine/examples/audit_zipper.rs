//! Audit (temporary, untracked): zipper noise and clicks in the engine's own gain paths, through
//! the real-time path (`Engine` + `AudioSide`, 256-frame blocks at 48 kHz, as the live player runs).
//!
//!     cargo run -p music-engine --example audit_zipper

#[path = "audit_common/mod.rs"]
mod common;
use common::*;

use engine::automation::{Curve, Point, Shape};
use engine::devices::{Delay, Gain};
use engine::{AudioClip, AudioData, AudioSide, ClipSet, DeviceSlot, Engine, EngineConfig, GraphSpec, Lane, NodeId, NodeSpec, Output, SendSpec, Target, TempoMap};
use std::sync::Arc;

const BLOCK: usize = 256;
const LEN: usize = 20 * 48000;
/// The sweep starts here (1 s in) and lasts one second.
const S: usize = 48000;
const N: usize = 48000;

fn data(x: Vec<f32>) -> Arc<AudioData> {
    Arc::new(AudioData::mono(x))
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
fn run(eng: &mut Engine, audio: &mut AudioSide, frames: usize, cb: usize, mut at: impl FnMut(usize, &mut Engine)) -> [Vec<f32>; 2] {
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
    [l, r]
}

/// The value a control moving at `rate` updates a second holds at `frame` (None before the sweep
/// or when it did not change since the last callback).
struct Stepper {
    rate: f64,
    last: i64,
}
impl Stepper {
    fn new(rate: f64) -> Stepper {
        Stepper { rate, last: -1 }
    }
    /// 0..1 through the sweep, when a new update is due.
    fn due(&mut self, frame: usize) -> Option<f64> {
        if frame < S {
            return None;
        }
        let t = ((frame - S) as f64 / SR).min(1.0);
        let k = if self.rate <= 0.0 { frame as i64 } else { (t * self.rate).floor() as i64 };
        if k == self.last {
            return None;
        }
        self.last = k;
        Some(if self.rate <= 0.0 { t } else { (k as f64 / self.rate).min(1.0) })
    }
}

fn pan_l(p: f64) -> f64 {
    (1.0 - p).min(1.0)
}

fn main() {
    let rates: [(&str, f64); 3] = [("every 256-frame block (187.5 Hz)", 0.0), ("60 Hz (pointer events)", 60.0), ("30 Hz", 30.0)];
    println!("== sweeps over 1 s; sideband spacing = the update rate; 'ideal' = the same sweep applied per sample ==");
    for fc in [1000.0, 100.0] {
        let tone = sine(fc, 0.5, LEN);
        let src = data(tone.clone());
        let ideal_vol: Vec<f32> = (0..N).map(|i| tone[S + i] * 10f64.powf(-40.0 * (i as f64 / SR) / 20.0) as f32).collect();
        let ideal_pan: Vec<f32> = (0..N).map(|i| tone[S + i] * pan_l(-1.0 + 2.0 * i as f64 / SR) as f32).collect();
        println!("-- {fc} Hz tone --");
        for (name, rate) in rates {
            let spacing = if rate <= 0.0 { SR / BLOCK as f64 } else { rate };
            // track fader volume, moved live (Player::set_preview -> Engine::set_fader)
            let (mut eng, mut audio) = start(song(&src, |_, _| {}));
            let mut st = Stepper::new(rate);
            let out = run(&mut eng, &mut audio, S + N + BLOCK, BLOCK, |f, e| {
                if let Some(x) = st.due(f) {
                    e.set_fader(NodeId(1), (-40.0 * x) as f32, 0.0, false);
                }
            });
            row(&format!("track volume 0..-40 dB, set_fader {name}"), &compare(&out[0][S..S + N], &ideal_vol, fc, spacing));
            // track pan
            let (mut eng, mut audio) = start(song(&src, |_, n| n.pan = -1.0));
            let mut st = Stepper::new(rate);
            let out = run(&mut eng, &mut audio, S + N + BLOCK, BLOCK, |f, e| {
                if let Some(x) = st.due(f) {
                    e.set_fader(NodeId(1), 0.0, (-1.0 + 2.0 * x) as f32, false);
                }
            });
            row(&format!("track pan L..R (left ch), set_fader {name}"), &compare(&out[0][S..S + N], &ideal_pan, fc, spacing));
            // send level: the track goes out only through its send to a return
            let (mut eng, mut audio) = start(song(&src, |s, n| {
                n.output = Output::None;
                n.sends.push(SendSpec { to: NodeId(2), level_db: 0.0, pre_fader: false });
                s.nodes.push(NodeSpec::new(2, "ret"));
            }));
            let mut st = Stepper::new(rate);
            let out = run(&mut eng, &mut audio, S + N + BLOCK, BLOCK, |f, e| {
                if let Some(x) = st.due(f) {
                    e.set_send(NodeId(1), 0, (-40.0 * x) as f32);
                }
            });
            row(&format!("send level 0..-40 dB, set_send {name}"), &compare(&out[0][S..S + N], &ideal_vol, fc, spacing));
            // output gain after the master stage (Engine::set_master_gain)
            let (mut eng, mut audio) = start(song(&src, |_, _| {}));
            let mut st = Stepper::new(rate);
            let out = run(&mut eng, &mut audio, S + N + BLOCK, BLOCK, |f, e| {
                if let Some(x) = st.due(f) {
                    e.set_master_gain((-40.0 * x) as f32);
                }
            });
            row(&format!("master gain 0..-40 dB, set_master_gain {name}"), &compare(&out[0][S..S + N], &ideal_vol, fc, spacing));
        }
        // automation lanes: sample accurate
        let lin = |a: f32, b: f32| Curve::new(vec![Point { frame: S as i64, value: a, shape: Shape::Linear }, Point { frame: (S + N) as i64, value: b, shape: Shape::Linear }]).unwrap();
        for cb in [256usize, 480, 64] {
            let (mut eng, mut audio) = start(song(&src, |_, n| n.automation.push(Lane { target: Target::Volume, curve: lin(0.0, -40.0) })));
            let out = run(&mut eng, &mut audio, S + N + BLOCK, cb, |_, _| {});
            let r = compare(&out[0][S..S + N], &ideal_vol, fc, SR / BLOCK as f64);
            row(&format!("track volume automation lane, callback {cb}"), &r);
            println!("{:<58} difference from the ideal sweep: {:.1} dB", "", diff_db(&out[0][S..S + N], &ideal_vol));
        }
        let (mut eng, mut audio) = start(song(&src, |_, n| n.automation.push(Lane { target: Target::Pan, curve: lin(-1.0, 1.0) })));
        let out = run(&mut eng, &mut audio, S + N + BLOCK, BLOCK, |_, _| {});
        row("track pan automation lane", &compare(&out[0][S..S + N], &ideal_pan, fc, SR / BLOCK as f64));
        println!("{:<58} difference from the ideal sweep: {:.1} dB", "", diff_db(&out[0][S..S + N], &ideal_pan));
        // a Gain device insert with a lane and with set values every block
        let (mut eng, mut audio) = start(song(&src, |_, n| {
            n.inserts.push(DeviceSlot::new(7, Gain::new(0.0)));
            n.automation.push(Lane { target: Target::Param { device: engine::DeviceId(7), param: 0 }, curve: lin(0.0, -40.0) });
        }));
        let out = run(&mut eng, &mut audio, S + N + BLOCK, BLOCK, |_, _| {});
        row("Gain device (engine test device) gain lane", &compare(&out[0][S..S + N], &ideal_vol, fc, SR / BLOCK as f64));
        for (name, rate) in rates {
            let spacing = if rate <= 0.0 { SR / BLOCK as f64 } else { rate };
            let (mut eng, mut audio) = start(song(&src, |_, n| n.inserts.push(DeviceSlot::new(7, Gain::new(0.0)))));
            let mut st = Stepper::new(rate);
            let out = run(&mut eng, &mut audio, S + N + BLOCK, BLOCK, |f, e| {
                if let Some(x) = st.due(f) {
                    e.set_param(engine::DeviceId(7), 0, -40.0 * x);
                }
            });
            row(&format!("Gain device set_param {name}"), &compare(&out[0][S..S + N], &ideal_vol, fc, spacing));
        }
    }

    // ---------------------------------------------------------------- the gain a fader move makes
    println!("\n== gain trajectory of live moves (a clip of constant 1.0 shows the gain itself) ==");
    let one = data(vec![1.0; LEN]);
    for (name, rate) in rates {
        let (mut eng, mut audio) = start(song(&one, |_, _| {}));
        let mut st = Stepper::new(rate);
        let out = run(&mut eng, &mut audio, S + N + BLOCK, BLOCK, |f, e| {
            if let Some(x) = st.due(f) {
                e.set_fader(NodeId(1), (-12.0 * x) as f32, 0.0, false);
            }
        });
        let g = &out[0][S..S + N];
        let flat = g.windows(2).filter(|w| w[0] == w[1]).count();
        let (d2, _) = max_d2(g, 0, N);
        println!("volume 0..-12 dB over 1 s, {name}: gain holds still for {:.0} % of the frames; largest slope change {:.2e} per frame", 100.0 * flat as f64 / N as f64, d2);
    }

    // ---------------------------------------------------------------- toggles and jumps
    println!("\n== toggles and edits: peak sample-to-sample step (DC 1.0 clip; a 100 Hz tone at 0.5 has a natural step of 0.0065) ==");
    // a cosine: the bar lines (whole seconds at 120 BPM) land on its peaks, not its zero crossings
    let tone = data((0..LEN).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / SR).cos()) as f32).collect());
    let natural = max_step(&sine(100.0, 0.5, 48000), 0, 48000).0;
    let natural2 = max_d2(&sine(100.0, 0.5, 48000), 0, 48000).0;
    println!("natural 100 Hz tone: step {natural:.5}, second difference {natural2:.2e}");
    let report = |name: &str, dc: &[f32], tn: &[f32], a: usize, b: usize| {
        let (s1, at1) = max_step(dc, a, b);
        let (s2, _) = max_step(tn, a, b);
        let (k2, _) = max_d2(tn, a, b);
        println!("{name:<58} DC step {s1:.5} at frame {at1} | 100 Hz: step {s2:.5} ({:.1}x natural), 2nd diff {k2:.2e} ({:.0}x natural)", s2 / natural, k2 / natural2);
    };
    let both = |f: &dyn Fn(&Arc<AudioData>) -> Vec<f32>| -> (Vec<f32>, Vec<f32>) { (f(&one), f(&tone)) };

    // mute (solo makes the same call)
    let (d, t) = both(&|src| {
        let (mut eng, mut audio) = start(song(src, |_, _| {}));
        let o = run(&mut eng, &mut audio, 3 * 48000, BLOCK, |f, e| {
            if f == 48128 {
                e.set_fader(NodeId(1), 0.0, 0.0, true);
            }
            if f == 96000 {
                e.set_fader(NodeId(1), 0.0, 0.0, false);
            }
        });
        o[0].clone()
    });
    report("mute on, then off (set_fader; solo is the same call)", &d, &t, 40000, 3 * 48000);
    let fall = d[48128..].iter().position(|v| *v == 0.0).unwrap_or(0);
    println!("{:<58} mute reaches 0 after {fall} frames ({:.2} ms)", "", fall as f64 / 48.0);

    // a fader jump in one move (click on the fader track, or a value typed in)
    let (d, t) = both(&|src| {
        let (mut eng, mut audio) = start(song(src, |_, _| {}));
        let o = run(&mut eng, &mut audio, 2 * 48000, BLOCK, |f, e| {
            if f == 48128 {
                e.set_fader(NodeId(1), -40.0, 0.0, false);
            }
        });
        o[0].clone()
    });
    report("volume 0 -> -40 dB in one set_fader", &d, &t, 40000, 2 * 48000);

    // automation: a Hold step in volume
    let hold = Curve::new(vec![Point { frame: 0, value: 0.0, shape: Shape::Hold }, Point { frame: 48100, value: -12.0, shape: Shape::Hold }]).unwrap();
    let (d, t) = both(&|src| {
        let (mut eng, mut audio) = start(song(src, |_, n| n.automation.push(Lane { target: Target::Volume, curve: hold.clone() })));
        run(&mut eng, &mut audio, 2 * 48000, BLOCK, |_, _| {})[0].clone()
    });
    report("volume automation, Hold step 0 -> -12 dB", &d, &t, 40000, 2 * 48000);
    let (d, t) = both(&|src| {
        let (mut eng, mut audio) = start(song(src, |_, n| {
            n.inserts.push(DeviceSlot::new(7, Gain::new(0.0)));
            n.automation.push(Lane { target: Target::Param { device: engine::DeviceId(7), param: 0 }, curve: hold.clone() })
        }));
        run(&mut eng, &mut audio, 2 * 48000, BLOCK, |_, _| {})[0].clone()
    });
    report("device parameter automation, Hold step 0 -> -12 dB", &d, &t, 40000, 2 * 48000);

    // transport
    let (d, t) = both(&|src| {
        let (mut eng, mut audio) = start(song(src, |_, _| {}));
        run(&mut eng, &mut audio, 2 * 48000, BLOCK, |f, e| {
            if f == 48128 {
                e.stop();
            }
        })[0]
            .clone()
    });
    report("transport stop (audio clip)", &d, &t, 40000, 2 * 48000);
    let (d, t) = both(&|src| {
        let (mut eng, mut audio) = start(song(src, |_, _| {}));
        run(&mut eng, &mut audio, 2 * 48000, BLOCK, |f, e| {
            if f == 48128 {
                e.seek(200_123);
            }
        })[0]
            .clone()
    });
    report("seek while playing (audio clip)", &d, &t, 40000, 2 * 48000);
    let (d, t) = both(&|src| {
        let (mut eng, mut audio) = start(song(src, |_, _| {}));
        eng.set_loop(Some((10_000, 58_123)));
        run(&mut eng, &mut audio, 2 * 48000, BLOCK, |_, _| {})[0].clone()
    });
    report("loop wrap (audio clip, loop 10000..58123)", &d, &t, 40000, 2 * 48000);
    // play from stopped, in the middle of a clip (no clip fade there)
    let (d, t) = both(&|src| {
        let (mut eng, audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
        let mut audio = audio;
        eng.submit(song(src, |_, _| {})).unwrap();
        eng.seek(100_012);
        run(&mut eng, &mut audio, 48000, BLOCK, |f, e| {
            if f == 24064 {
                e.play();
            }
        })[0]
            .clone()
    });
    report("play from stopped, mid-clip", &d, &t, 20000, 48000);

    // clip edges
    for (name, fade) in [("no fade", 0u64), ("2 ms fades (the song's default)", 96)] {
        let (d, t) = both(&|src| {
            let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
            s.master.ceiling_dbtp = None;
            let mut n = NodeSpec::new(1, "t");
            let mut c = AudioClip::new(48_012, src.clone());
            c.offset = 1212; // a quarter period into the tone: the clip starts on a peak
            c.length = 24_000;
            c.fade_in = fade;
            c.fade_out = fade;
            n.clips = Arc::new(ClipSet { audio: vec![c], notes: vec![] });
            s.nodes.push(n);
            let (mut eng, mut audio) = start(s);
            run(&mut eng, &mut audio, 2 * 48000, BLOCK, |_, _| {})[0].clone()
        });
        report(&format!("clip start and end, {name}"), &d, &t, 40000, 2 * 48000);
    }
    // a looped clip's seam
    let (_, t) = both(&|src| {
        let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
        s.master.ceiling_dbtp = None;
        let mut n = NodeSpec::new(1, "t");
        let mut c = AudioClip::new(0, src.clone());
        c.length = 96_000;
        c.looped = Some((0, 10_120)); // not a whole number of periods
        n.clips = Arc::new(ClipSet { audio: vec![c], notes: vec![] });
        s.nodes.push(n);
        let (mut eng, mut audio) = start(s);
        run(&mut eng, &mut audio, 48000, BLOCK, |_, _| {})[0].clone()
    });
    let (s2, at) = max_step(&t, 1000, 48000);
    println!("{:<58} 100 Hz: step {s2:.5} ({:.1}x natural) at frame {at}", "looped audio clip, the loop seam (loop 0..10120)", s2 / natural);

    // graph switches while playing (a song edit): they land on the next bar line (frame 96000 at 120 BPM)
    let swap = |first: &dyn Fn(&mut NodeSpec), second: &dyn Fn(&mut NodeSpec)| -> (Vec<f32>, Vec<f32>) {
        both(&|src| {
            let (mut eng, mut audio) = start(song(src, |_, n| first(n)));
            run(&mut eng, &mut audio, 3 * 48000, BLOCK, |f, e| {
                if f == 48128 {
                    e.submit(song(src, |_, n| second(n))).unwrap();
                }
            })[0]
                .clone()
        })
    };
    let (d, t) = swap(&|n| n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0))), &|n| {
        let mut s = DeviceSlot::keep(7);
        s.bypass = true;
        n.inserts.push(s);
    });
    report("effect bypass on (kept device, slot bypass flag)", &d, &t, 90000, 3 * 48000);
    let (d, t) = swap(&|n| n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0))), &|n| {
        let mut s = DeviceSlot::new(8, Gain::new(-12.0));
        s.bypass = true;
        n.inserts.push(s);
    });
    report("effect bypass on (as the song maps it: a new device id)", &d, &t, 90000, 3 * 48000);
    let (d, t) = swap(
        &|n| {
            let mut s = DeviceSlot::new(7, Gain::new(-12.0));
            s.bypass = true;
            n.inserts.push(s);
        },
        &|n| n.inserts.push(DeviceSlot::new(8, Gain::new(-12.0))),
    );
    report("effect bypass off (a new device id)", &d, &t, 90000, 3 * 48000);
    let (d, t) = swap(&|n| n.inserts.push(DeviceSlot::new(7, Gain::new(0.0))), &|n| n.inserts.push(DeviceSlot::new(8, Gain::new(-12.0))));
    report("effect setting edited (device replaced, 0 -> -12 dB)", &d, &t, 90000, 3 * 48000);
    let (d, t) = swap(&|n| n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0))), &|_| {});
    report("effect removed (-12 dB gain device)", &d, &t, 90000, 3 * 48000);
    let (d, t) = swap(&|_| {}, &|n| n.inserts.push(DeviceSlot::new(7, Gain::new(-12.0))));
    report("effect added (-12 dB gain device)", &d, &t, 90000, 3 * 48000);
    let flat = |v: f32| Curve::new(vec![Point { frame: 0, value: v, shape: Shape::Linear }]).unwrap();
    let (d, t) = swap(&|n| n.automation.push(Lane { target: Target::Volume, curve: flat(0.0) }), &|n| n.automation.push(Lane { target: Target::Volume, curve: flat(-12.0) }));
    report("volume automation edited (0 -> -12 dB at the switch)", &d, &t, 90000, 3 * 48000);
    let (d, t) = swap(&|n| n.automation.push(Lane { target: Target::Volume, curve: flat(-12.0) }), &|_| {});
    report("volume automation removed (lane -12 dB, fader 0 dB)", &d, &t, 90000, 3 * 48000);
    let (d, t) = swap(&|_| {}, &|n| n.volume_db = -12.0);
    report("track volume changed in the song (0 -> -12 dB)", &d, &t, 90000, 3 * 48000);
    let (d, t) = swap(&|_| {}, &|n| n.mute = true);
    report("track muted in the song", &d, &t, 90000, 3 * 48000);
    let (d, t) = swap(&|_| {}, &|n| n.polarity = true);
    report("track polarity flipped in the song", &d, &t, 90000, 3 * 48000);
    // a removed track (ghost fade)
    let (d, t) = both(&|src| {
        let (mut eng, mut audio) = start(song(src, |_, _| {}));
        run(&mut eng, &mut audio, 3 * 48000, BLOCK, |f, e| {
            if f == 48128 {
                let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
                s.master.ceiling_dbtp = None;
                e.submit(s).unwrap();
            }
        })[0]
            .clone()
    });
    report("track removed", &d, &t, 90000, 3 * 48000);

    // play again while a delay tail rings (devices run on while stopped; play resets them)
    let burst: Vec<f32> = sine(100.0, 0.5, LEN).iter().enumerate().map(|(i, v)| if i < 40_000 { *v } else { 0.0 }).collect();
    let bsrc = data(burst);
    let (mut eng, mut audio) = start(song(&bsrc, |_, n| n.inserts.push(DeviceSlot::new(7, Delay::new(250.0, 0.8, 0.5)))));
    let o = run(&mut eng, &mut audio, 2 * 48000, BLOCK, |f, e| {
        if f == 43_008 {
            e.stop();
        }
        if f == 48_128 {
            e.seek(600_000);
            e.play();
        }
    });
    let (s2, at) = max_step(&o[0], 44_000, 2 * 48000);
    println!("{:<58} step {s2:.5} ({:.1}x natural) at frame {at}; level before {:.4}, after {:.4}", "play while a delay tail rings (tail cut by the reset)", s2 / natural, o[0][at - 1], o[0][at]);
}
