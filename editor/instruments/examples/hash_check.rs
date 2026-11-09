//! Renders every factory preset in 4 set-ups (as shipped; poly with 32 voices; FM from A into B;
//! a triangle third oscillator, square sub, noise, shaper, drive and a second filter) at 44.1, 48
//! and 96 kHz in 333-, 64- and 256-frame blocks, with notes, releases, pitch bend and the mod
//! wheel, and prints one hash of the samples per render. Two builds whose lists are the same
//! render the same samples bit for bit.
//!
//! Run from `editor/`: cargo run -p music-instruments --release --example hash_check > a.txt
//! Add `--plain` to render without the AVX2 unison code (it must print the same list).
use engine::{Device, Event, ProcessCtx, Transport};
use instruments::synth::{p, presets};
use instruments::Synth;

fn fnv(h: &mut u64, x: f32) {
    for b in x.to_bits().to_le_bytes() {
        *h ^= b as u64;
        *h = h.wrapping_mul(0x100000001b3);
    }
}

fn render(s: &mut Synth, sr: f64, block: usize, frames: usize) -> u64 {
    s.prepare(sr, block);
    let t = Transport { playing: true, frame: 0, sample_rate: sr, bpm: 128.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
    let z = vec![0f32; block];
    let (mut l, mut r) = (vec![0f32; block], vec![0f32; block]);
    let mut h = 0xcbf29ce484222325u64;
    let mut done = 0;
    let mut id = 1;
    while done < frames {
        let n = block.min(frames - done);
        let mut evs = vec![];
        // a note every 2000 frames, each held 9000 frames, keys walking; bends and wheel moves
        let mut f = done;
        while f < done + n {
            if f % 2000 == 0 {
                let key = 36 + ((f / 2000) * 7 % 40) as u8;
                evs.push(Event::NoteOn { offset: (f - done) as u32, key, velocity: 0.5 + ((f / 2000) % 5) as f32 * 0.1, channel: 0, id });
                id += 1;
            }
            if f % 2000 == 1000 && f > 9000 {
                let off_id = (f - 9000) / 2000 + 1;
                let key = 36 + ((off_id - 1) * 7 % 40) as u8;
                evs.push(Event::NoteOff { offset: (f - done) as u32, key, channel: 0, id: off_id as u32, velocity: 0.0 });
            }
            if f % 7000 == 3500 {
                evs.push(Event::PitchBend { offset: (f - done) as u32, channel: 0, value: ((f / 7000) as f32 * 0.37).sin() });
            }
            if f % 11000 == 5000 {
                evs.push(Event::Cc { offset: (f - done) as u32, channel: 0, cc: 1, value: ((f / 11000) % 3) as f32 * 0.4 });
            }
            f += 1;
        }
        s.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut l[..n], &mut r[..n]], sidechain: None, events: &evs, automation: &[], transport: &t });
        for k in 0..n {
            fnv(&mut h, l[k]);
            fnv(&mut h, r[k]);
        }
        done += n;
    }
    h
}

fn main() {
    let plain = std::env::args().any(|a| a == "--plain");
    for name in presets::NAMES {
        for variant in 0..4 {
            for (sr, block) in [(44100.0, 333usize), (48000.0, 64), (96000.0, 256)] {
                let mut s = Synth::preset(name).unwrap();
                match variant {
                    0 => {}
                    1 => {
                        s.set_param(p::MONO, 0.0);
                        s.set_param(p::VOICES, 32.0);
                    }
                    2 => {
                        s.set_param(p::MONO, 0.0);
                        s.set_param(p::osc(1, p::ON), 1.0);
                        s.set_param(p::osc(1, p::FM_FROM), 1.0);
                        s.set_param(p::osc(1, p::FM), 0.7);
                    }
                    _ => {
                        // other shapes, filters and the shaper
                        s.set_param(p::MONO, 0.0);
                        s.set_param(p::osc(2, p::ON), 1.0);
                        s.set_param(p::osc(2, p::SHAPE), 1.0);
                        s.set_param(p::osc(2, p::UNISON), 3.0);
                        s.set_param(p::SUB_LEVEL, 0.5);
                        s.set_param(p::SUB_SHAPE, 1.0);
                        s.set_param(p::NOISE, 0.2);
                        s.set_param(p::SHAPER, ((sr as usize / 1000) % 4 + 1) as f64);
                        s.set_param(p::SHAPER_DRIVE, 12.0);
                        s.set_param(p::F2_TYPE, ((block % 6) + 1) as f64);
                        s.set_param(p::F2_CUT, 900.0);
                        s.set_param(p::F1_DRIVE, 6.0);
                    }
                }
                s.set_simd(!plain);
                let h = render(&mut s, sr, block, 40000);
                println!("{name:<12} v{variant} {sr:>6} {block:>4} {h:016x}");
            }
        }
    }
}
