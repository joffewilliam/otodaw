//! Audit (temporary, untracked): zipper noise and clicks in the instruments (Synth, Sampler).
//!
//!     cargo run -p music-instruments --example audit_zipper

#[path = "audit_zipper_common/mod.rs"]
#[allow(dead_code)]
mod common;
use common::*;

use engine::{Device, Event, ParamLane, ProcessCtx, Transport};
use instruments::{SampleBuf, Sampler, Synth, Zone};
use std::sync::Arc;

const BLOCK: usize = 256;
const N: usize = 3 * 48000;
const A: usize = 48000; // sweep start
const B: usize = 96000; // sweep end

fn transport() -> Transport {
    Transport { playing: true, frame: 0, sample_rate: SR, bpm: 120.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() }
}

/// Render N frames in `block`-frame blocks. `events` are (frame, event); `lanes` are whole-run
/// per-frame values.
fn render(d: &mut dyn Device, block: usize, events: &[(usize, Event)], lanes: &[(u32, Vec<f32>)]) -> [Vec<f32>; 2] {
    d.prepare(SR, block);
    let t = transport();
    let mut l = vec![0f32; N];
    let mut r = vec![0f32; N];
    let z = vec![0f32; block];
    let mut ev: Vec<(usize, Event)> = events.to_vec();
    ev.sort_by_key(|(f, e)| (*f, e.rank()));
    let (mut done, mut k) = (0, 0);
    while done < N {
        let n = block.min(N - done);
        let mut evs = vec![];
        while k < ev.len() && ev[k].0 < done + n {
            evs.push(ev[k].1.at((ev[k].0.max(done) - done) as u32));
            k += 1;
        }
        let ls: Vec<ParamLane> = lanes.iter().map(|(id, v)| ParamLane { id: *id, values: &v[done..done + n] }).collect();
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut l[done..done + n], &mut r[done..done + n]], sidechain: None, events: &evs, automation: &ls, transport: &t });
        done += n;
    }
    [l, r]
}

/// The swept value at frame f: `a` before A, `b` after B, a straight line between.
fn sweep(f: usize, a: f64, b: f64) -> f64 {
    let x = ((f as f64 - A as f64) / (B - A) as f64).clamp(0.0, 1.0);
    a + (b - a) * x
}

fn lane(a: f64, b: f64) -> Vec<f32> {
    (0..N).map(|f| sweep(f, a, b) as f32).collect()
}

/// `Event::Param` every `every` frames through the sweep (block aligned to what the engine does:
/// the event lands at the start of a block).
fn sets(id: u32, a: f64, b: f64, every: f64) -> Vec<(usize, Event)> {
    let mut v = vec![];
    let mut t = A as f64;
    while t <= B as f64 + every {
        let f = ((t as usize) / BLOCK) * BLOCK;
        v.push((f, Event::Param { offset: 0, id, value: sweep(t as usize, a, b) }));
        t += every;
    }
    v
}

fn note(key: u8) -> (usize, Event) {
    (0, Event::NoteOn { offset: 0, key, velocity: 1.0, channel: 0, id: 1 })
}

fn win(x: &[f32]) -> &[f32] {
    &x[A - 16384..]
}

fn report(name: &str, actual: &[f32], ideal: &[f32], fc: f64) {
    for (what, sp) in [("block 187.5 Hz", 187.5), ("control 3 kHz", 3000.0)] {
        let r = compare(win(actual), win(ideal), fc, sp);
        row(&format!("{name} [{what}]"), &r);
    }
}

fn synth() -> Synth {
    let mut s = Synth::new();
    for (n, v) in [("A shape", 0.0), ("Gain", 0.0)] {
        match s.param_id(n) {
            Some(id) => s.handle_param(id, v),
            None => println!("synth: no parameter {n}"),
        }
    }
    s
}

trait SetNow {
    fn handle_param(&mut self, id: u32, v: f64);
}
impl SetNow for Synth {
    fn handle_param(&mut self, id: u32, v: f64) {
        self.set_param(id, v);
    }
}
impl SetNow for Sampler {
    fn handle_param(&mut self, id: u32, v: f64) {
        self.set_param(id, v);
    }
}

fn sampler(data: Vec<f32>) -> Sampler {
    let mut s = Sampler::new();
    s.set_zones(vec![Zone::new(Arc::new(SampleBuf::mono(data, SR)), 60.0)]);
    for (n, v) in [("Attack", 0.0), ("Interpolation", 0.0)] {
        if let Some(id) = s.param_id(n) {
            s.handle_param(id, v);
        }
    }
    s
}

fn gain_of_db(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

fn pan_l(p: f64) -> f64 {
    ((p + 1.0) * std::f64::consts::FRAC_PI_4).cos() * std::f64::consts::SQRT_2
}

fn main() {
    // ---------------- Synth, sine, key 83 (987.77 Hz) and key 43 (98.0 Hz) ----------------
    for (key, fc) in [(83u8, 987.7666), (43u8, 97.9989)] {
        println!("\n== Synth, sine, key {key} ({fc:.1} Hz) ==");
        let steady = render(&mut synth(), BLOCK, &[note(key)], &[]);
        let gid = synth().param_id("Gain").unwrap();
        let pid = synth().param_id("Pan").unwrap();
        let ideal_g: Vec<f32> = steady[0].iter().enumerate().map(|(f, x)| (*x as f64 * gain_of_db(sweep(f, 0.0, -40.0))) as f32).collect();
        let ideal_p: Vec<f32> = steady[0].iter().enumerate().map(|(f, x)| (*x as f64 * pan_l(sweep(f, -1.0, 1.0)) / pan_l(0.0)) as f32).collect();
        let o = render(&mut synth(), BLOCK, &[note(key)], &[(gid, lane(0.0, -40.0))]);
        report("Gain 0..-40 dB, lane", &o[0], &ideal_g, fc);
        let o7 = render(&mut synth(), 7, &[note(key)], &[(gid, lane(0.0, -40.0))]);
        println!("   same lane in 7-frame blocks: difference {:.1} dB", diff_db(&o[0], &o7[0]));
        for (nm, every) in [("every block", 256.0), ("60 Hz", 800.0), ("30 Hz", 1600.0)] {
            let mut ev = sets(gid, 0.0, -40.0, every);
            ev.push(note(key));
            let o = render(&mut synth(), BLOCK, &ev, &[]);
            report(&format!("Gain 0..-40 dB, set {nm}"), &o[0], &ideal_g, fc);
        }
        let o = render(&mut synth(), BLOCK, &[note(key)], &[(pid, lane(-1.0, 1.0))]);
        report("Pan L..R, lane (left ch)", &o[0], &ideal_p, fc);
        for (nm, every) in [("every block", 256.0), ("60 Hz", 800.0), ("30 Hz", 1600.0)] {
            let mut ev = sets(pid, -1.0, 1.0, every);
            ev.push(note(key));
            let o = render(&mut synth(), BLOCK, &ev, &[]);
            report(&format!("Pan L..R, set {nm} (left ch)"), &o[0], &ideal_p, fc);
        }
        // toggles
        let nat = max_step(&steady[0], A, B).0;
        let mut ev = vec![note(key), (A, Event::Param { offset: 0, id: gid, value: -12.0 })];
        let o = render(&mut synth(), BLOCK, &ev, &[]);
        println!("Gain jump 0 -> -12 dB by set: step {:.2}x natural, 2nd diff {:.2}x", max_step(&o[0], A - 10, A + 4800).0 / nat, max_d2(&o[0], A - 10, A + 4800).0 / max_d2(&steady[0], A, B).0);
        ev[1] = (A, Event::Param { offset: 0, id: pid, value: 1.0 });
        let o = render(&mut synth(), BLOCK, &ev, &[]);
        println!("Pan jump 0 -> 1 by set (right ch): step {:.2}x natural, 2nd diff {:.2}x", max_step(&o[1], A - 10, A + 4800).0 / nat, max_d2(&o[1], A - 10, A + 4800).0 / max_d2(&steady[0], A, B).0);
        let mut step_lane = vec![0f32; N];
        step_lane[A + 5..].iter_mut().for_each(|x| *x = 1.0);
        let o = render(&mut synth(), BLOCK, &[note(key)], &[(pid, step_lane)]);
        println!("Pan lane step 0 -> 1 (right ch): step {:.2}x natural, 2nd diff {:.2}x", max_step(&o[1], A - 10, A + 4800).0 / nat, max_d2(&o[1], A - 10, A + 4800).0 / max_d2(&steady[0], A, B).0);
    }

    // ---------------- Synth filter cutoff and resonance, saw 98 Hz ----------------
    println!("\n== Synth, sine 987.8 Hz through filter 1, cutoff swept 200 Hz..8 kHz (no ideal; absolute sidebands) ==");
    {
        let mk = || {
            let mut s = synth();
            for (n, v) in [("Filter 1 cutoff", 200.0), ("Filter 1 resonance", 0.3)] {
                let id = s.param_id(n).unwrap();
                s.handle_param(id, v);
            }
            s
        };
        let cid = mk().param_id("Filter 1 cutoff").unwrap();
        let rid = mk().param_id("Filter 1 resonance").unwrap();
        // log sweep
        let ln: Vec<f32> = (0..N).map(|f| (200.0 * (40f64).powf(sweep(f, 0.0, 1.0))) as f32).collect();
        let o = render(&mut mk(), BLOCK, &[note(83)], &[(cid, ln.clone())]);
        let o7 = render(&mut mk(), 7, &[note(83)], &[(cid, ln)]);
        report("cutoff lane", &o[0], &o7[0], 987.7666);
        println!("   256 vs 7-frame blocks: difference {:.1} dB", diff_db(&o[0], &o7[0]));
        for (nm, every) in [("every block", 256.0), ("60 Hz", 800.0), ("30 Hz", 1600.0)] {
            let mut ev: Vec<(usize, Event)> = sets(cid, 0.0, 1.0, every).into_iter().map(|(f, e)| match e {
                Event::Param { id, value, .. } => (f, Event::Param { offset: 0, id, value: 200.0 * 40f64.powf(value) }),
                e => (f, e),
            }).collect();
            ev.push(note(83));
            let s = render(&mut mk(), BLOCK, &ev, &[]);
            report(&format!("cutoff set {nm} (ideal = lane)"), &s[0], &o[0], 987.7666);
        }
        // resonance sweep at cutoff 1 kHz
        let mk2 = || {
            let mut s = mk();
            s.handle_param(cid, 1000.0);
            s
        };
        let steady = render(&mut mk2(), BLOCK, &[note(83)], &[]);
        let o = render(&mut mk2(), BLOCK, &[note(83)], &[(rid, lane(0.0, 0.9))]);
        report("resonance 0..0.9 lane, cutoff 1 kHz (ideal = steady)", &o[0], &steady[0], 987.7666);
        let (s, at) = max_d2(&o[0], A, B);
        println!("   largest 2nd difference {:.5} at {at} (frame mod 16 = {}), steady {:.5}", s, at % 16, max_d2(&steady[0], A, B).0);
    }

    // ---------------- Synth pitch bend ----------------
    println!("\n== Synth pitch bend 0 -> +1 (2 semitones), sent every block ==");
    {
        let mut ev = vec![note(83)];
        let mut f = A;
        while f <= B {
            ev.push((f, Event::PitchBend { offset: 0, channel: 0, value: sweep(f, 0.0, 1.0) as f32 }));
            f += BLOCK;
        }
        let o = render(&mut synth(), BLOCK, &ev, &[]);
        // rising zero crossings with linear interpolation -> period per cycle
        let x = &o[0];
        let mut zc = vec![];
        for i in A - 2000..B + 2000 {
            if x[i - 1] < 0.0 && x[i] >= 0.0 {
                zc.push(i as f64 - 1.0 + (-x[i - 1] as f64) / (x[i] as f64 - x[i - 1] as f64));
            }
        }
        let per: Vec<f64> = zc.windows(2).map(|w| w[1] - w[0]).collect();
        let mut worst = 0f64;
        for w in per.windows(3) {
            worst = worst.max((w[2] - 2.0 * w[1] + w[0]).abs());
        }
        let total = per[0] - per[per.len() - 1];
        println!("period {:.4} -> {:.4} frames over {} cycles; ideal change per cycle {:.6}; worst cycle-to-cycle change of the change {:.6} frames", per[0], per[per.len() - 1], per.len(), total / per.len() as f64, worst);
        println!("largest sample step vs steady: {:.2}x; 2nd diff {:.2}x", max_step(x, A, B).0 / max_step(x, 20000, 40000).0, max_d2(x, A, B).0 / max_d2(x, 20000, 40000).0);
        // a single full jump of the bend
        let o = render(&mut synth(), BLOCK, &[note(83), (A, Event::PitchBend { offset: 0, channel: 0, value: 1.0 })], &[]);
        println!("bend jump 0 -> 1 in one event: step {:.2}x steady, 2nd diff {:.2}x", max_step(&o[0], A - 10, A + 4800).0 / max_step(&o[0], 20000, 40000).0, max_d2(&o[0], A - 10, A + 4800).0 / max_d2(&o[0], 20000, 40000).0);
    }

    // ---------------- Synth voice steal / retrigger / note off ----------------
    println!("\n== Synth notes: steal, retrigger, release ==");
    {
        let mk = |voices: f64, rel: f64, att: f64| {
            let mut s = synth();
            for (n, v) in [("Voices", voices), ("Amp release", rel), ("Amp attack", att)] {
                match s.param_id(n) {
                    Some(id) => s.handle_param(id, v),
                    None => println!("synth: no parameter {n}"),
                }
            }
            s
        };
        let steady = render(&mut mk(16.0, 50.0, 1.0), BLOCK, &[note(43)], &[]);
        let nat = max_step(&steady[0], A, B).0;
        let natd2 = max_d2(&steady[0], A, B).0;
        // the steal lands on a peak of the 98 Hz tone: find one near A
        let pk = (A..A + 600).max_by(|a, b| steady[0][*a].abs().partial_cmp(&steady[0][*b].abs()).unwrap()).unwrap();
        let on2 = |key: u8| (pk, Event::NoteOn { offset: 0, key, velocity: 1.0, channel: 0, id: 2 });
        let o = render(&mut mk(1.0, 50.0, 1.0), BLOCK, &[note(43), on2(19)], &[]);
        println!("Voices=1, new note (key 19, 24.5 Hz) steals the 98 Hz voice at its peak: step {:.2}x natural, 2nd diff {:.1}x; level 2 ms after {:.4}, 6 ms after {:.4}", max_step(&o[0], pk - 4, pk + 2000).0 / nat, max_d2(&o[0], pk - 4, pk + 2000).0 / natd2, o[0][pk + 96], o[0][pk + 288]);
        let o = render(&mut mk(16.0, 50.0, 1.0), BLOCK, &[note(43), (pk, Event::NoteOn { offset: 0, key: 43, velocity: 1.0, channel: 0, id: 2 })], &[]);
        println!("same key again while held (16 voices): step {:.2}x natural, 2nd diff {:.1}x", max_step(&o[0], pk - 4, pk + 2000).0 / nat, max_d2(&o[0], pk - 4, pk + 2000).0 / natd2);
        let off = (pk, Event::NoteOff { offset: 0, key: 43, channel: 0, id: 1, velocity: 0.0 });
        for rel in [0.0, 1.0, 50.0] {
            let o = render(&mut mk(16.0, rel, 1.0), BLOCK, &[note(43), off], &[]);
            println!("note off at a peak, release {rel} ms: step {:.2}x natural, 2nd diff {:.1}x", max_step(&o[0], pk - 4, pk + 4800).0 / nat, max_d2(&o[0], pk - 4, pk + 4800).0 / natd2);
        }
        for att in [0.0, 1.0] {
            let o = render(&mut mk(16.0, 50.0, att), BLOCK, &[note(43)], &[]);
            println!("note on, attack {att} ms: first samples {:?}; step {:.2}x natural", &o[0][..4], max_step(&o[0], 0, 480).0 / nat);
        }
        let o = render(&mut mk(16.0, 50.0, 1.0), BLOCK, &[note(43), (pk, Event::AllNotesOff { offset: 0 })], &[]);
        println!("AllNotesOff at a peak: step {:.2}x natural, 2nd diff {:.1}x", max_step(&o[0], pk - 4, pk + 4800).0 / nat, max_d2(&o[0], pk - 4, pk + 4800).0 / natd2);
    }

    // ---------------- Sampler ----------------
    println!("\n== Sampler: DC sample of 1.0 (stairs show directly) and a 1 kHz sine sample ==");
    {
        let dc = || sampler(vec![1.0; N + 48000]);
        let tone = || sampler(sine(1000.0, 0.5, N + 48000));
        let gid = dc().param_id("Gain").unwrap();
        let pid = dc().param_id("Pan").unwrap();
        let steady_dc = render(&mut dc(), BLOCK, &[note(60)], &[]);
        println!("DC steady level L {:.5} R {:.5}", steady_dc[0][A], steady_dc[1][A]);
        let o = render(&mut dc(), BLOCK, &[note(60)], &[(pid, lane(-1.0, 1.0))]);
        let ideal_step = (0..48000).map(|i| (pan_l(sweep(A + i + 1, -1.0, 1.0)) - pan_l(sweep(A + i, -1.0, 1.0))).abs()).fold(0.0, f64::max) * steady_dc[0][A] as f64;
        let (s, at) = max_step(&o[0], A + 100, B - 100);
        let flat = (A + 100..B - 100).filter(|&i| o[0][i] == o[0][i - 1]).count();
        println!("Pan lane L..R on DC (left ch): largest step {:.6} at {at} (frame mod 16 = {}); ideal per-sample step {:.6} ({:.1}x); frames with no change {:.0} %", s, at % 16, ideal_step, s as f64 / ideal_step, 100.0 * flat as f64 / 47800.0);
        let o = render(&mut dc(), BLOCK, &[note(60)], &[(gid, lane(0.0, -40.0))]);
        let ideal_step = (0..2000).map(|i| (gain_of_db(sweep(A + i + 1, 0.0, -40.0)) - gain_of_db(sweep(A + i, 0.0, -40.0))).abs()).fold(0.0, f64::max) * steady_dc[0][A] as f64;
        let (s, at) = max_step(&o[0], A + 100, B - 100);
        let flat = (A + 100..B - 100).filter(|&i| o[0][i] == o[0][i - 1]).count();
        println!("Gain lane 0..-40 dB on DC: largest step {:.6} at {at} (frame mod 16 = {}); ideal per-sample step {:.6} ({:.1}x); frames with no change {:.0} %", s, at % 16, ideal_step, s as f64 / ideal_step, 100.0 * flat as f64 / 47800.0);

        let steady = render(&mut tone(), BLOCK, &[note(60)], &[]);
        let ideal_g: Vec<f32> = steady[0].iter().enumerate().map(|(f, x)| (*x as f64 * gain_of_db(sweep(f, 0.0, -40.0))) as f32).collect();
        let ideal_p: Vec<f32> = steady[0].iter().enumerate().map(|(f, x)| (*x as f64 * pan_l(sweep(f, -1.0, 1.0)) / pan_l(0.0)) as f32).collect();
        let o = render(&mut tone(), BLOCK, &[note(60)], &[(gid, lane(0.0, -40.0))]);
        report("Sampler Gain 0..-40 dB, lane", &o[0], &ideal_g, 1000.0);
        let o = render(&mut tone(), BLOCK, &[note(60)], &[(pid, lane(-1.0, 1.0))]);
        report("Sampler Pan L..R, lane (left ch)", &o[0], &ideal_p, 1000.0);
        for (nm, every) in [("every block", 256.0), ("60 Hz", 800.0), ("30 Hz", 1600.0)] {
            let mut ev = sets(gid, 0.0, -40.0, every);
            ev.push(note(60));
            let o = render(&mut tone(), BLOCK, &ev, &[]);
            report(&format!("Sampler Gain 0..-40 dB, set {nm}"), &o[0], &ideal_g, 1000.0);
            let mut ev = sets(pid, -1.0, 1.0, every);
            ev.push(note(60));
            let o = render(&mut tone(), BLOCK, &ev, &[]);
            report(&format!("Sampler Pan L..R, set {nm} (left ch)"), &o[0], &ideal_p, 1000.0);
        }
        // steal on DC
        let one_voice = || {
            let mut s = dc();
            let id = s.param_id("Voices").unwrap();
            s.handle_param(id, 1.0);
            s
        };
        let o = render(&mut one_voice(), BLOCK, &[note(60), (A, Event::NoteOn { offset: 0, key: 60, velocity: 0.25, channel: 0, id: 2 })], &[]);
        let (s, at) = max_step(&o[0], A - 4, A + 2000);
        println!("Voices=1, DC note stolen by a quieter DC note: largest step {:.5} at +{} frames; level before {:.4}, +96 {:.4}, +192 {:.4}, +480 {:.4}", s, at - A, o[0][A - 1], o[0][A + 96], o[0][A + 192], o[0][A + 480]);
        for rel in [0.0, 30.0] {
            let mut d = dc();
            let id = d.param_id("Release").unwrap();
            d.handle_param(id, rel);
            let o = render(&mut d, BLOCK, &[note(60), (A, Event::NoteOff { offset: 0, key: 60, channel: 0, id: 1, velocity: 0.0 })], &[]);
            let (s, at) = max_step(&o[0], A - 4, A + 4800);
            println!("DC note off, release {rel} ms: largest step {:.5} at +{} frames", s, at as i64 - A as i64);
        }
        for att in [0.0, 0.5] {
            let mut d = dc();
            let id = d.param_id("Attack").unwrap();
            d.handle_param(id, att);
            let o = render(&mut d, BLOCK, &[note(60)], &[]);
            println!("DC note on, attack {att} ms: first samples {:?}", &o[0][..5]);
        }
    }
}
