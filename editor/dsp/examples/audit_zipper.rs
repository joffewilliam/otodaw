//! Audit (temporary, untracked): zipper noise and clicks in the built-in effects (`dsp`), run as
//! the engine runs them: 256-frame blocks at 48 kHz, automation as one value a frame, set values
//! (`Event::Param`) at the start of a block.
//!
//!     cargo run -p music-dsp --example audit_zipper

#[path = "audit_common/mod.rs"]
mod common;
use common::*;

use engine::device::{Device, Event, ParamLane, ProcessCtx};
use engine::time::Transport;

const S: usize = 48000;
const N: usize = 48000;

fn id(d: &dyn Device, name: &str) -> u32 {
    d.params().iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no parameter {name}")).id
}

fn make(name: &str, set: &[(&str, f64)]) -> Box<dyn Device> {
    let mut d = dsp::make(name, set).unwrap_or_else(|e| panic!("{e}"));
    d.prepare(SR, 4096);
    d
}

/// Run `x` (the same on both sides) through `d` in `block`-frame blocks. `lanes`: (id, one value
/// a frame). `ev(frame)`: events due at that frame (checked at every frame, sent at its offset).
fn run(d: &mut dyn Device, x: &[f32], block: usize, lanes: &[(u32, Vec<f32>)], ev: &mut dyn FnMut(usize) -> Option<(u32, f64)>, block_start_only: bool) -> [Vec<f32>; 2] {
    let n = x.len();
    let mut l = vec![0f32; n];
    let mut r = vec![0f32; n];
    let mut tr = Transport::default();
    tr.bpm = 120.0;
    tr.sample_rate = SR;
    tr.playing = true;
    let mut done = 0;
    while done < n {
        let k = block.min(n - done);
        let mut events = vec![];
        if block_start_only {
            if let Some((id, value)) = ev(done) {
                events.push(Event::Param { offset: 0, id, value });
            }
        } else {
            for i in 0..k {
                if let Some((id, value)) = ev(done + i) {
                    events.push(Event::Param { offset: i as u32, id, value });
                }
            }
        }
        let ls: Vec<ParamLane> = lanes.iter().map(|(id, v)| ParamLane { id: *id, values: &v[done..done + k] }).collect();
        tr.frame = done as i64;
        tr.beat = done as f64 / SR * 2.0;
        d.process(ProcessCtx { frames: k, input: [&x[done..done + k], &x[done..done + k]], output: [&mut l[done..done + k], &mut r[done..done + k]], sidechain: None, events: &events, automation: &ls, transport: &tr });
        done += k;
    }
    [l, r]
}

/// The sweep value at frame f: `a` before S, `b` after S + N.
fn sweep(a: f64, b: f64, log: bool, f: usize) -> f64 {
    let t = ((f as f64 - S as f64) / N as f64).clamp(0.0, 1.0);
    if log {
        a * (b / a).powf(t)
    } else {
        a + (b - a) * t
    }
}

struct Sweep {
    title: &'static str,
    fx: &'static str,
    set: &'static [(&'static str, f64)],
    param: &'static str,
    a: f64,
    b: f64,
    log: bool,
}

fn main() {
    let total = S + N + 4096;
    let sweeps = [
        Sweep { title: "gain (Utility) db 0..-40 dB", fx: "gain", set: &[], param: "db", a: 0.0, b: -40.0, log: false },
        Sweep { title: "gain (Utility) pan -1..1", fx: "gain", set: &[], param: "pan", a: -1.0, b: 1.0, log: false },
        Sweep { title: "filter (ladder lp) cutoff 200..8000 Hz", fx: "filter", set: &[("cutoff", 200.0)], param: "cutoff", a: 200.0, b: 8000.0, log: true },
        Sweep { title: "filter (svf lp, res 0.3) cutoff 200..8000 Hz", fx: "filter", set: &[("cutoff", 200.0), ("type", 1.0), ("res", 0.3)], param: "cutoff", a: 200.0, b: 8000.0, log: true },
        Sweep { title: "eq bell 1 kHz gain 0..+12 dB", fx: "eq", set: &[("mode", 2.0), ("freq", 1000.0), ("q", 1.0)], param: "gain", a: 0.0, b: 12.0, log: false },
        Sweep { title: "eq bell +12 dB freq 200..8000 Hz", fx: "eq", set: &[("mode", 2.0), ("gain", 12.0), ("q", 2.0), ("freq", 200.0)], param: "freq", a: 200.0, b: 8000.0, log: true },
        Sweep { title: "eq low cut 24 dB freq 200..8000 Hz", fx: "eq", set: &[("mode", 0.0), ("freq", 200.0)], param: "freq", a: 200.0, b: 8000.0, log: true },
        Sweep { title: "sat drive 0..24 dB", fx: "sat", set: &[("drive", 0.0)], param: "drive", a: 0.0, b: 24.0, log: false },
        Sweep { title: "sat mix 0..1", fx: "sat", set: &[("drive", 12.0), ("mix", 0.0)], param: "mix", a: 0.0, b: 1.0, log: false },
        Sweep { title: "reverb wet 0..1", fx: "reverb", set: &[("wet", 0.0)], param: "wet", a: 0.0, b: 1.0, log: false },
        Sweep { title: "delay wet 0..1", fx: "delay", set: &[("wet", 0.0), ("time", 0.25)], param: "wet", a: 0.0, b: 1.0, log: false },
        Sweep { title: "comp makeup -24..0 dB (threshold 0)", fx: "comp", set: &[("threshold", 0.0), ("makeup", -24.0)], param: "makeup", a: -24.0, b: 0.0, log: false },
        Sweep { title: "midside side 0..-40 dB", fx: "midside", set: &[], param: "side", a: 0.0, b: -40.0, log: false },
    ];
    println!("== parameter sweeps over 1 s through each effect ==");
    println!("reference = the automation lane (one value a frame). 'blocks' = the lane run in 256-frame blocks against 7-frame blocks (0 = no dependence on the block size).");
    println!("'set values' = Event::Param at a block start, as a live knob would arrive, against the lane.");
    for fc in [1000.0, 100.0] {
        println!("-- {fc} Hz tone at 0.25 --");
        let x = sine(fc, 0.25, total);
        for s in &sweeps {
            let mut d = make(s.fx, s.set);
            let pid = id(&*d, s.param);
            let lane: Vec<f32> = (0..total).map(|f| sweep(s.a, s.b, s.log, f) as f32).collect();
            let lanes = [(pid, lane)];
            let reference = run(&mut *d, &x, 256, &lanes, &mut |_| None, true);
            let mut d2 = make(s.fx, s.set);
            let other = run(&mut *d2, &x, 7, &lanes, &mut |_| None, true);
            let block_diff = reference[0].iter().zip(&other[0]).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            // how rough is the lane-driven output itself: energy at the block rate lines
            let sp = spectrum(&reference[0][S..S + N]);
            let car = peak(&sp, fc, 30.0);
            let mut line = 0f64;
            for k in 1..=8 {
                for sg in [-1.0, 1.0] {
                    line = line.max(peak(&sp, fc + sg * k as f64 * 187.5, 2.0));
                }
            }
            println!("{:<46} lane: blocks 256 vs 7 max difference {:.1e}; level at carrier +-k*187.5 Hz {:.1} dBc", s.title, block_diff, db(line / car));
            for (name, rate) in [("every block", 0.0), ("60 Hz", 60.0), ("30 Hz", 30.0)] {
                let mut d3 = make(s.fx, s.set);
                let mut last = -1i64;
                let out = run(
                    &mut *d3,
                    &x,
                    256,
                    &[],
                    &mut |f| {
                        if f < S {
                            return None;
                        }
                        let t = ((f - S) as f64 / SR).min(1.0);
                        let k = if rate <= 0.0 { f as i64 } else { (t * rate).floor() as i64 };
                        if k == last {
                            return None;
                        }
                        last = k;
                        let at = if rate <= 0.0 { f } else { S + ((k as f64 / rate) * SR) as usize };
                        Some((pid, sweep(s.a, s.b, s.log, at)))
                    },
                    true,
                );
                let spacing = if rate <= 0.0 { 187.5 } else { rate };
                row(&format!("    set values {name}"), &compare(&out[0][S..S + N], &reference[0][S..S + N], fc, spacing));
            }
        }
    }

    // delay time: the lane against a true moving delay line
    println!("\n== delay time sweep (wet only, feedback 0, cuts wide open), 1 kHz tone ==");
    for (name, a, b) in [("0.25 -> 0.5 beats over 1 s", 0.25, 0.5), ("0.25 -> 0.26 beats over 1 s", 0.25, 0.26)] {
        let x = sine(1000.0, 0.25, total);
        let mut d = make("delay", &[("time", a), ("feedback", 0.0), ("wet", 1.0), ("lowcut", 20.0), ("highcut", 20000.0)]);
        let pid = id(&*d, "time");
        let lane: Vec<f32> = (0..total).map(|f| sweep(a, b, true, f) as f32).collect();
        let out = run(&mut *d, &x, 256, &[(pid, lane.clone())], &mut |_| None, true);
        // the ideal: the tone read at n - d(n), d in frames (0.5 s per beat at 120 BPM)
        let ideal: Vec<f32> = (0..total)
            .map(|n| {
                let dl = lane[n] as f64 * 0.5 * SR;
                (0.25 * (2.0 * std::f64::consts::PI * 1000.0 * (n as f64 - dl) / SR).sin()) as f32
            })
            .collect();
        let (st, at) = max_step(&out[0], S, S + N);
        let nat = max_step(&x, 1, 4800).0;
        println!("{name}: output against a true moving delay {:.1} dB; largest step {st:.4} ({:.1}x the tone's) at {at}; rms {:.1} dB (ideal {:.1} dB)", diff_db(&out[0][S..S + N], &ideal[S..S + N]), st / nat, rms_db(&out[0][S..S + N]), rms_db(&ideal[S..S + N]));
        // amplitude dips: the envelope in 5 ms windows
        let mut lo = f64::MAX;
        let mut hi = f64::MIN;
        for w in out[0][S..S + N].chunks(240) {
            let r = rms_db(w);
            lo = lo.min(r);
            hi = hi.max(r);
        }
        println!("    level in 5 ms windows through the sweep: {lo:.1} to {hi:.1} dB (a steady tone is {:.1} dB)", rms_db(&x[..4800]));
    }

    // ---------------------------------------------------------------- switches and jumps
    println!("\n== switches and jumps at frame 48000 (set value at its frame), 100 Hz cosine at 0.5 on both sides ==");
    println!("'x before' = the largest sample step after the change against the largest in the half second before it");
    let total = 2 * 48000;
    let x: Vec<f32> = (0..total).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / SR).cos()) as f32).collect();
    let cases: Vec<(&str, &str, Vec<(&str, f64)>, &str, f64)> = vec![
        ("gain db 0 -> -40 (set value, 10 ms ramp)", "gain", vec![], "db", -40.0),
        ("gain db 0 -> -40 (lane step)", "gain", vec![], "db~lane", -40.0),
        ("gain mono off -> on", "gain", vec![], "mono", 1.0),
        ("gain invert_l", "gain", vec![], "invert_l", 1.0),
        ("filter mode lp -> hp (ladder)", "filter", vec![("cutoff", 400.0)], "mode", 1.0),
        ("filter mode lp -> hp (svf)", "filter", vec![("cutoff", 400.0), ("type", 1.0)], "mode", 1.0),
        ("filter type ladder -> svf", "filter", vec![("cutoff", 400.0)], "type", 1.0),
        ("filter cutoff 8000 -> 200 Hz (set value)", "filter", vec![("cutoff", 8000.0)], "cutoff", 200.0),
        ("filter cutoff 8000 -> 200 Hz (lane step)", "filter", vec![("cutoff", 8000.0)], "cutoff~lane", 200.0),
        ("eq band mode bell +12 dB @100 Hz -> low shelf", "eq", vec![("mode", 2.0), ("freq", 100.0), ("gain", 12.0)], "mode", 3.0),
        ("eq band mode bell -> low cut", "eq", vec![("mode", 2.0), ("freq", 100.0), ("gain", 12.0)], "mode", 0.0),
        ("eq low cut 80 Hz slope 12 -> 48", "eq", vec![("mode", 0.0), ("freq", 80.0), ("slope", 12.0)], "slope", 48.0),
        ("eq band on -> off (bell +12 dB @100 Hz)", "eq", vec![("mode", 2.0), ("freq", 100.0), ("gain", 12.0)], "on", 0.0),
        ("eq gain +12 -> -12 dB (lane step)", "eq", vec![("mode", 2.0), ("freq", 100.0), ("gain", 12.0)], "gain~lane", -12.0),
        ("splitter b1_mute", "splitter", vec![], "b1_mute", 1.0),
        ("splitter bands 2 -> 3", "splitter", vec![], "bands", 3.0),
        ("comp lookahead 1 -> 5 ms", "comp", vec![], "lookahead", 5.0),
        ("comp detect", "comp", vec![("threshold", -30.0)], "detect", 1.0),
        ("gate lookahead 1 -> 5 ms", "gate", vec![], "lookahead", 5.0),
        ("sat curve 0 -> 2", "sat", vec![("drive", 12.0)], "curve", 2.0),
        ("sat level_match on -> off", "sat", vec![("drive", 12.0)], "level_match", 0.0),
        ("clip true_peak off -> on", "clip", vec![("drive", 6.0)], "true_peak", 1.0),
        ("phaser stages 4 -> 12", "phaser", vec![], "stages", 12.0),
        ("delay time 0.5 -> 0.25 beats (wet 1)", "delay", vec![("wet", 1.0), ("lowcut", 20.0)], "time", 0.25),
        ("delay time 0.5 -> 0.25 beats (lane step)", "delay", vec![("wet", 1.0), ("lowcut", 20.0)], "time~lane", 0.25),
        ("reverb predelay 10 -> 150 ms (wet 1)", "reverb", vec![("wet", 1.0), ("lowcut", 80.0)], "predelay", 150.0),
        ("reverb size 0.5 -> 0.85", "reverb", vec![("wet", 1.0), ("lowcut", 80.0)], "size", 0.85),
        ("plate predelay 0 -> 150 ms (wet 1)", "plate", vec![("wet", 1.0), ("lowcut", 20.0)], "predelay", 150.0),
        ("chorus delay 7 -> 30 ms", "chorus", vec![], "delay", 30.0),
        ("flanger delay 2 -> 10 ms", "flanger", vec![], "delay", 10.0),
        ("pitch semitones 0 -> 12", "pitch", vec![], "semitones", 12.0),
        ("convolution ir 2 -> 4", "convolution", vec![], "ir", 4.0),
        ("multiband bands 3 -> 4", "multiband", vec![], "bands", 4.0),
        ("multiband solo1", "multiband", vec![], "solo1", 1.0),
        ("multiband bypass1", "multiband", vec![], "bypass1", 1.0),
        ("tremolo shape sine -> square", "tremolo", vec![], "shape", 2.0),
        ("width amount 1 -> 0", "width", vec![], "amount", 0.0),
        ("crush bits 16 -> 4", "crush", vec![("bits", 16.0)], "bits", 4.0),
    ];
    for (title, fx, set, param, to) in cases {
        let mut d = match dsp::make(fx, &set) {
            Ok(d) => d,
            Err(e) => {
                println!("{title:<50} not run: {e}");
                continue;
            }
        };
        d.prepare(SR, 4096);
        let (pname, as_lane) = match param.strip_suffix("~lane") {
            Some(p) => (p, true),
            None => (param, false),
        };
        let Some(p) = d.params().into_iter().find(|p| p.name == pname) else {
            println!("{title:<50} not run: no parameter {pname}");
            continue;
        };
        let out = if as_lane {
            let from = d.param(p.id) as f32;
            let lane: Vec<f32> = (0..total).map(|f| if f < 48000 { from } else { to as f32 }).collect();
            run(&mut *d, &x, 256, &[(p.id, lane)], &mut |_| None, true)
        } else {
            run(&mut *d, &x, 256, &[], &mut |f| (f == 48000).then_some((p.id, to)), false)
        };
        let mut worst = (0f32, 0usize, 0f32, 0f32);
        for ch in 0..2 {
            let before = max_step(&out[ch], 24000, 47990).0.max(1e-6);
            let (after, at) = max_step(&out[ch], 47995, total);
            let k2b = max_d2(&out[ch], 24000, 47990).0.max(1e-7);
            let k2 = max_d2(&out[ch], 47995, total).0;
            if after / before > worst.0 {
                worst = (after / before, at, after, k2 / k2b);
            }
        }
        println!("{title:<50} step {:.5} at frame {} = {:>6.1}x before; second difference {:>7.1}x before", worst.2, worst.1, worst.0, worst.3);
    }
}
