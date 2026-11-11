//! Listening demos of the generated percussion and keys: for each instrument a phrase at its
//! default settings and the same phrase at three other settings, as 48 kHz 16-bit stereo WAV
//! files, plus `demo_list.json` saying what each file is. Everything is dry (no reverb or
//! other effects).
//!
//! Run from `editor/`:
//!   cargo run -p music-instruments --release --example generated_percussion_keys_demo -- <folder>

use engine::{Device, Event, ProcessCtx, Transport};
use instruments::generated::percussion_keys as pk;
use std::path::Path;

const SR: f64 = 48000.0;

/// One note: start (s), key, velocity, length (s).
type Note = (f64, u8, f32, f64);

fn render(d: &mut dyn Device, notes: &[Note], seconds: f64) -> (Vec<f32>, Vec<f32>) {
    let block = 256;
    d.prepare(SR, block);
    let frames = (seconds * SR) as usize;
    let mut events: Vec<(usize, Event)> = vec![];
    for (i, &(at, key, velocity, len)) in notes.iter().enumerate() {
        let id = i as u32 + 1;
        events.push(((at * SR) as usize, Event::NoteOn { offset: 0, key, velocity, channel: 0, id }));
        events.push((((at + len) * SR) as usize, Event::NoteOff { offset: 0, key, channel: 0, id, velocity: 0.0 }));
    }
    let t = Transport { playing: true, frame: 0, sample_rate: SR, bpm: 120.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
    let z = vec![0f32; block];
    let (mut l, mut r) = (vec![0f32; block], vec![0f32; block]);
    let (mut out_l, mut out_r) = (Vec::with_capacity(frames), Vec::with_capacity(frames));
    let mut done = 0;
    while done < frames {
        let n = block.min(frames - done);
        let mut ev: Vec<Event> = events
            .iter()
            .filter(|(f, _)| *f >= done && *f < done + n)
            .map(|(f, e)| {
                let offset = (*f - done) as u32;
                match *e {
                    Event::NoteOn { key, velocity, channel, id, .. } => Event::NoteOn { offset, key, velocity, channel, id },
                    Event::NoteOff { key, channel, id, velocity, .. } => Event::NoteOff { offset, key, channel, id, velocity },
                    _ => unreachable!(),
                }
            })
            .collect();
        ev.sort_by_key(|e| (e.offset(), e.rank()));
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut l[..n], &mut r[..n]], sidechain: None, events: &ev, automation: &[], transport: &t });
        out_l.extend_from_slice(&l[..n]);
        out_r.extend_from_slice(&r[..n]);
        done += n;
    }
    // a short fade at the very end, for instruments still ringing there
    let fade = (0.08 * SR) as usize;
    for i in 0..fade.min(frames) {
        let g = i as f32 / fade as f32;
        out_l[frames - 1 - i] *= g;
        out_r[frames - 1 - i] *= g;
    }
    (out_l, out_r)
}

fn peak(x: &(Vec<f32>, Vec<f32>)) -> f32 {
    x.0.iter().chain(&x.1).fold(0f32, |m, v| m.max(v.abs()))
}

fn write(path: &Path, x: &(Vec<f32>, Vec<f32>), gain: f32) {
    let spec = hound::WavSpec { channels: 2, sample_rate: SR as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).expect("create the WAV file");
    for (a, b) in x.0.iter().zip(&x.1) {
        for v in [a, b] {
            w.write_sample((v * gain * 32767.0).round().clamp(-32768.0, 32767.0) as i16).unwrap();
        }
    }
    w.finalize().unwrap();
}

/// Notes low to high, a chord, then a short phrase with soft and loud notes: about 10 s.
fn pitched(rising: &[u8], chord: &[u8], tune: &[(u8, f32)], held: f64) -> Vec<Note> {
    let mut notes = vec![];
    for (i, k) in rising.iter().enumerate() {
        notes.push((0.38 * i as f64, *k, 0.75, held.min(0.34)));
    }
    let at = 0.38 * rising.len() as f64 + 0.3;
    for k in chord {
        notes.push((at, *k, 0.7, held.max(1.6)));
    }
    let start = at + 2.1;
    for (i, (k, v)) in tune.iter().enumerate() {
        notes.push((start + 0.3 * i as f64, *k, *v, held.min(0.27)));
    }
    notes
}

/// Single hits of each piece, soft then loud, then a two-bar groove with a fill.
fn kit() -> Vec<Note> {
    let mut n: Vec<Note> = vec![];
    for (i, key) in [36u8, 38, 42, 46, 45, 49, 56].iter().enumerate() {
        let at = 0.62 * i as f64;
        n.push((at, *key, 0.45, 0.1));
        n.push((at + 0.31, *key, 1.0, 0.1));
        // close the open hi-hat before the next piece
        if *key == 46 {
            n.push((at + 0.6, 44, 0.5, 0.1));
        }
    }
    // 120 beats a minute: an eighth is 0.25 s
    let start = 4.75;
    let e = 0.25;
    for bar in 0..2 {
        let b = start + bar as f64 * 2.0;
        let fill = bar == 1;
        for step in 0..8 {
            let at = b + step as f64 * e;
            if !(fill && step >= 6) {
                let open = step == 7 && !fill;
                n.push((at, if open { 46 } else { 42 }, if step % 2 == 0 { 0.8 } else { 0.5 }, 0.1));
            }
            if step == 0 || step == 3 || step == 4 {
                n.push((at, 36, if step == 3 { 0.7 } else { 0.95 }, 0.1));
            }
            if step == 2 || (step == 6 && !fill) {
                n.push((at, 38, 0.9, 0.1));
            }
            if step == 5 && bar == 0 {
                n.push((at, 56, 0.7, 0.1));
            }
        }
        if fill {
            // the fill: snare and tom in sixteenths, getting louder
            for (i, key) in [38u8, 38, 45, 45].iter().enumerate() {
                n.push((b + 6.0 * e + i as f64 * e / 2.0, *key, 0.6 + 0.12 * i as f32, 0.1));
            }
        }
    }
    let end = start + 4.0;
    n.push((end, 49, 1.0, 0.1));
    n.push((end, 36, 1.0, 0.1));
    n
}

fn cowbell() -> Vec<Note> {
    let mut n: Vec<Note> = vec![];
    // soft to loud, a row of tuned bells, then two bars of a bell pattern
    for (i, v) in [0.3f32, 0.5, 0.75, 1.0].iter().enumerate() {
        n.push((0.4 * i as f64, 60, *v, 0.1));
    }
    for (i, k) in [53u8, 57, 60, 64, 67].iter().enumerate() {
        n.push((2.0 + 0.35 * i as f64, *k, 0.8, 0.1));
    }
    let e = 0.25;
    for bar in 0..2 {
        for (step, v) in [(0, 1.0f32), (2, 0.6), (3, 0.9), (5, 0.6), (6, 1.0), (7, 0.5)] {
            n.push((4.3 + bar as f64 * 2.0 + step as f64 * e, 60, v, 0.1));
        }
    }
    n.push((8.3, 60, 1.0, 0.1));
    n
}

struct Demo {
    name: &'static str,
    file: &'static str,
    notes: Vec<Note>,
    seconds: f64,
    /// Three other settings: what they are in plain words, and the parameter values.
    variations: [(&'static str, Vec<(&'static str, f64)>); 3],
}

fn demos() -> Vec<Demo> {
    let soft_loud = |keys: &[u8]| -> Vec<(u8, f32)> { keys.iter().enumerate().map(|(i, k)| (*k, [0.3, 0.45, 0.95, 0.4, 1.0, 0.35, 0.6, 1.0, 0.3, 0.9][i % 10])).collect() };
    vec![
        Demo {
            name: "marimba",
            file: "marimba",
            notes: pitched(&[36, 43, 48, 55, 60, 67, 72, 84], &[48, 55, 60, 64], &soft_loud(&[60, 64, 67, 72, 71, 67, 64, 62, 60, 48]), 0.3),
            seconds: 10.5,
            variations: [
                ("Soft mallets, struck in the middle of the bar", vec![("Mallet hardness", 0.12), ("Strike position", 0.0)]),
                ("Hard mallets, struck towards the end of the bar", vec![("Mallet hardness", 0.95), ("Strike position", 0.55)]),
                ("No resonator tubes, bars damped to half their ring", vec![("Resonators", 0.0), ("Bar damping", 2.0)]),
            ],
        },
        Demo {
            name: "xylophone",
            file: "xylophone",
            notes: pitched(&[65, 72, 77, 84, 89, 96, 101, 108], &[72, 76, 79, 84], &soft_loud(&[84, 88, 91, 96, 95, 91, 88, 86, 84, 72]), 0.3),
            seconds: 10.0,
            variations: [
                ("Soft rubber mallets", vec![("Mallet hardness", 0.15)]),
                ("The hardest mallets, struck towards the end of the bar", vec![("Mallet hardness", 1.0), ("Strike position", 0.5)]),
                ("No resonator tubes, bars damped to less than half their ring", vec![("Resonators", 0.0), ("Bar damping", 2.5)]),
            ],
        },
        Demo {
            name: "vibraphone",
            file: "vibraphone",
            notes: pitched(&[53, 57, 60, 65, 69, 72, 77, 84], &[57, 60, 64, 67], &soft_loud(&[69, 72, 76, 79, 77, 72, 69, 67, 65, 57]), 0.9),
            seconds: 10.5,
            variations: [
                ("Motor off, soft mallets", vec![("Motor speed", 0.0), ("Mallet hardness", 0.15)]),
                ("Motor fast and deep (7 turns a second)", vec![("Motor speed", 7.0), ("Motor depth", 1.0)]),
                ("Hard mallets, motor off, resonator tubes mostly shut", vec![("Mallet hardness", 0.95), ("Motor speed", 0.0), ("Resonators", 0.2)]),
            ],
        },
        Demo {
            name: "cowbell",
            file: "cowbell",
            notes: cowbell(),
            seconds: 9.5,
            variations: [
                ("A large low bell with a long ring (7 semitones down)", vec![("Tune", -7.0), ("Decay", 1.8)]),
                ("A small high bell struck with a soft beater (7 semitones up)", vec![("Tune", 7.0), ("Stick hardness", 0.15)]),
                ("Held in the hand so it hardly rings, hard stick", vec![("Decay", 0.25), ("Stick hardness", 0.95)]),
            ],
        },
        Demo {
            name: "drum kit",
            file: "drum_kit",
            notes: kit(),
            seconds: 11.5,
            variations: [
                (
                    "Tight and high: small drums tuned up and short, hard beater, tight snare wires, 13 inch hi-hats closed hard, a thin 15 inch crash",
                    vec![("Kick tune", 3.0), ("Kick decay", 0.5), ("Kick beater", 0.9), ("Snare tune", 3.0), ("Snare decay", 0.7), ("Snare tension", 0.85), ("Snare wires", 0.9), ("Hi-hat size", 13.0), ("Hi-hat tightness", 0.9), ("Tom tune", 4.0), ("Tom decay", 0.6), ("Crash size", 15.0), ("Crash thickness", 0.1)],
                ),
                (
                    "Big and low: drums tuned down and ringing, felt beater, loose snare wires, 15 inch hi-hats closed loosely, a heavy 19 inch crash",
                    vec![("Kick tune", -3.0), ("Kick decay", 1.7), ("Kick beater", 0.2), ("Snare tune", -3.0), ("Snare decay", 1.5), ("Snare tension", 0.25), ("Hi-hat size", 15.0), ("Hi-hat tightness", 0.15), ("Hi-hat open decay", 1.6), ("Tom tune", -4.0), ("Tom decay", 1.6), ("Crash size", 19.0), ("Crash thickness", 0.85)],
                ),
                (
                    "Soft sticks and a soft felt beater, snare wires nearly off, a thin 18 inch crash",
                    vec![("Stick hardness", 0.1), ("Kick beater", 0.0), ("Kick tune", 2.0), ("Kick decay", 1.3), ("Snare wires", 0.15), ("Crash size", 18.0), ("Crash thickness", 0.15)],
                ),
            ],
        },
        Demo {
            name: "tine electric piano",
            file: "tine_electric_piano",
            notes: pitched(&[28, 36, 43, 48, 55, 60, 67, 76, 84], &[48, 55, 58, 62, 65], &soft_loud(&[60, 63, 65, 67, 70, 67, 65, 63, 60, 48]), 0.9),
            seconds: 10.5,
            variations: [
                ("Bell-like: tine in line with the pickup, pickup far away, hard hammer tips", vec![("Tine position", 0.08), ("Pickup distance", 0.85), ("Hammer hardness", 0.95)]),
                ("Bark: pickup very close, tine well off its line", vec![("Pickup distance", 0.05), ("Tine position", 0.6), ("Hammer hardness", 0.6)]),
                ("Mellow with side-to-side tremolo: soft hammer tips, tremolo 5.5 times a second and deep", vec![("Hammer hardness", 0.05), ("Tremolo depth", 0.8), ("Tremolo speed", 5.5)]),
            ],
        },
        Demo {
            name: "drawbar organ",
            file: "drawbar_organ",
            notes: pitched(&[36, 43, 48, 55, 60, 67, 72, 84], &[48, 52, 55, 60, 64], &soft_loud(&[60, 63, 65, 66, 67, 70, 72, 70, 67, 60]), 0.9),
            seconds: 10.0,
            variations: [
                ("First three drawbars out, percussion on the third harmonic, strong key click, speaker slow", vec![("Percussion", 2.0), ("Key click", 0.85)]),
                (
                    "Every drawbar out, more amplifier drive, speaker fast",
                    vec![("Drawbar 4", 8.0), ("Drawbar 2 2/3", 8.0), ("Drawbar 2", 8.0), ("Drawbar 1 3/5", 8.0), ("Drawbar 1 1/3", 8.0), ("Drawbar 1", 8.0), ("Drive", 0.55), ("Rotary speaker", 2.0)],
                ),
                ("Only the lowest and highest drawbars and the 8 foot one half out, no key click, no drive, speaker off", vec![("Drawbar 5 1/3", 0.0), ("Drawbar 8", 4.0), ("Drawbar 1", 8.0), ("Key click", 0.0), ("Drive", 0.0), ("Rotary speaker", 0.0)]),
            ],
        },
    ]
}

fn json(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn main() {
    let folder = std::env::args().nth(1).expect("name the folder to write into");
    let folder = Path::new(&folder);
    std::fs::create_dir_all(folder).expect("create the folder");
    let mut list = vec![];
    for demo in demos() {
        let make = |settings: &[(&str, f64)]| {
            let mut d = pk::make(demo.name).unwrap();
            for (name, value) in settings {
                let id = d.params().iter().find(|p| p.name == *name).unwrap_or_else(|| panic!("{}: no parameter {name}", demo.name)).id;
                d.set_param(id, *value);
            }
            render(d.as_mut(), &demo.notes, demo.seconds)
        };
        let phrase = make(&[]);
        // one gain for the instrument's four files (the phrase peaks 3 dB under full scale), so
        // a setting that is louder or quieter is heard as that; turned down only to keep a
        // louder setting from clipping
        let gain = 0.708 / peak(&phrase).max(1e-6);
        let file = format!("{}_phrase.wav", demo.file);
        write(&folder.join(&file), &phrase, gain);
        println!("{file}: peak {:.1} dB before gain", 20.0 * peak(&phrase).log10());
        list.push(format!("  {{ \"file\": {}, \"instrument\": {}, \"what\": {} }}", json(&file), json(demo.name), json("The phrase at the default settings")));
        for (i, (words, settings)) in demo.variations.iter().enumerate() {
            let x = make(settings);
            let g = gain.min(0.98 / peak(&x).max(1e-6));
            let file = format!("{}_variation_{}.wav", demo.file, i + 1);
            write(&folder.join(&file), &x, g);
            let values: Vec<String> = settings.iter().map(|(n, v)| format!("{n} {v}")).collect();
            println!("{file}: peak {:.1} dB before gain{}", 20.0 * peak(&x).log10(), if g < gain { " (turned down to fit)" } else { "" });
            list.push(format!(
                "  {{ \"file\": {}, \"instrument\": {}, \"what\": {}, \"settings\": {}, \"values\": {} }}",
                json(&file),
                json(demo.name),
                json(&format!("The same phrase, variation {}", i + 1)),
                json(words),
                json(&values.join(", "))
            ));
        }
    }
    std::fs::write(folder.join("demo_list.json"), format!("[\n{}\n]\n", list.join(",\n"))).expect("write demo_list.json");
    println!("wrote {} files and demo_list.json to {}", list.len(), folder.display());
}
