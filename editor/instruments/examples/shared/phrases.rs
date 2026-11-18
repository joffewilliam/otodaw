//! A short phrase for each synth preset, played the way the sound is used: a bass line for a
//! bass, chords for a pad, a pattern for a drum. `render_presets` and `preset_demos` play them.

use engine::{Device, Event, ProcessCtx, Transport};
use instruments::synth::presets;

pub const SR: f64 = 48000.0;
const BLOCK: usize = 256;

/// (start beat, length in beats, key, velocity)
pub type Note = (f64, f64, u8, f32);

pub struct Phrase {
    pub notes: Vec<Note>,
    pub bpm: f64,
    /// Seconds to render: the phrase and the end of its last note.
    pub secs: f64,
}

fn ph(notes: Vec<Note>, bpm: f64, secs: f64) -> Phrase {
    Phrase { notes, bpm, secs }
}

/// Notes of the same length one after another, `step` beats apart. Key 0 is a rest.
fn line(start: f64, step: f64, len: f64, keys: &[u8], vel: impl Fn(usize) -> f32) -> Vec<Note> {
    keys.iter().enumerate().filter(|(_, k)| **k > 0).map(|(i, &k)| (start + i as f64 * step, len, k, vel(i))).collect()
}

fn chord(start: f64, len: f64, keys: &[u8], vel: f32) -> Vec<Note> {
    keys.iter().map(|&k| (start, len, k, vel)).collect()
}

fn join(parts: Vec<Vec<Note>>) -> Vec<Note> {
    parts.into_iter().flatten().collect()
}

/// A hit on key 60 at each (beat, velocity).
fn hits(at: &[(f64, f32)]) -> Vec<Note> {
    at.iter().map(|&(b, v)| (b, 0.1, 60, v)).collect()
}

const CM: [u8; 4] = [48, 55, 60, 63];
const AB: [u8; 4] = [44, 51, 56, 60];
const BB: [u8; 4] = [46, 53, 58, 62];
const F: [u8; 4] = [41, 53, 57, 60];
const C: [u8; 4] = [48, 55, 60, 64];
const G: [u8; 4] = [43, 55, 59, 62];
const AM: [u8; 4] = [45, 52, 57, 60];

/// Two chords of `len` beats each, then two more if `four`.
fn chords(set: &[[u8; 4]], len: f64, vel: f32) -> Vec<Note> {
    join(set.iter().enumerate().map(|(i, c)| chord(i as f64 * len, len, c, vel)).collect())
}

pub fn phrase(name: &str) -> Phrase {
    let v = 0.9;
    let mf = 0.7;
    let accent = |every: usize| move |i: usize| if i % every == 0 { 1.0 } else { 0.6 };
    match name {
        // ------------------------------------------------------------------------------ bass
        "Sub" => ph(vec![(0.0, 1.5, 36, v), (1.75, 0.25, 36, v), (2.0, 1.0, 39, v), (3.0, 1.0, 34, v), (4.0, 1.5, 36, v), (5.75, 0.25, 48, v), (6.0, 2.0, 31, v)], 140.0, 4.0),
        // overlapping notes: legato glides
        "Reese" => ph(vec![(0.0, 4.1, 36, v), (4.0, 2.1, 34, v), (6.0, 2.0, 39, v)], 140.0, 4.2),
        "Growl" => ph(line(0.0, 0.5, 0.45, &[36, 36, 48, 36, 39, 36, 46, 36, 36, 36, 48, 36, 43, 41, 39, 36], |_| v), 140.0, 4.0),
        // a beat a hit with a gap before the next, so every hit starts its sweep again
        "Comb growl" => ph(line(0.0, 1.0, 0.9, &[40, 40, 43, 40, 38, 40, 41, 40], |_| v), 140.0, 4.0),
        "Synth bass 1" => ph(line(0.0, 0.5, 0.42, &[36, 0, 36, 48, 0, 36, 39, 41, 36, 0, 36, 48, 0, 46, 43, 39, 36, 0, 36, 48, 0, 36, 34, 31], accent(4)), 112.0, 6.6),
        "Synth bass 2" => ph(line(0.0, 0.25, 0.2, &[36, 0, 36, 36, 0, 48, 0, 36, 39, 0, 39, 36, 0, 46, 48, 0, 36, 0, 36, 36, 0, 48, 0, 36, 41, 0, 41, 43, 0, 46, 48, 0, 36, 0, 36, 36, 0, 48, 0, 36, 34, 0, 34, 36, 0, 39, 36, 0], accent(4)), 116.0, 6.5),
        // sixteenths with slides (the notes that overlap the next) and accents
        "Acid bass" => {
            let keys = [36u8, 36, 48, 36, 39, 36, 36, 46, 36, 48, 36, 36, 43, 36, 39, 41];
            let slide = [false, false, true, false, false, true, false, false, false, true, false, false, true, false, false, true];
            let hard = [true, false, false, true, false, false, true, false, false, false, true, false, false, true, false, false];
            let notes = (0..48).map(|i| (i as f64 * 0.25, if slide[i % 16] { 0.3 } else { 0.15 }, keys[i % 16], if hard[i % 16] { 1.0 } else { 0.55 })).collect();
            ph(notes, 126.0, 6.2)
        }
        "FM bass" => ph(line(0.0, 0.5, 0.4, &[36, 36, 0, 43, 36, 0, 46, 48, 34, 34, 0, 41, 34, 0, 43, 46, 36, 36, 0, 43, 36, 48, 46, 43], accent(4)), 118.0, 6.4),
        "808 bass" => ph(vec![(0.0, 2.5, 36, v), (2.5, 0.5, 36, mf), (3.0, 1.0, 39, v), (4.0, 2.5, 34, v), (6.5, 0.5, 34, mf), (7.0, 1.05, 41, v), (8.0, 3.0, 36, v)], 100.0, 7.0),
        // ------------------------------------------------------------------------------ lead
        "Lead" => ph(vec![(0.0, 1.05, 72, v), (1.0, 0.55, 75, v), (1.5, 0.55, 77, v), (2.0, 2.05, 79, v), (4.0, 1.0, 77, v), (5.0, 1.0, 75, v), (6.0, 2.0, 72, v)], 140.0, 4.2),
        "Choir lead" => ph(vec![(0.0, 2.05, 67, v), (2.0, 2.05, 70, v), (4.0, 4.0, 72, v)], 140.0, 4.4),
        "Square lead" | "Saw lead" | "Fifths lead" | "Sync lead" => ph(
            vec![(0.0, 0.5, 72, v), (0.5, 0.5, 75, mf), (1.0, 1.05, 79, v), (2.0, 0.55, 77, mf), (2.5, 0.55, 75, mf), (3.0, 1.0, 72, v), (4.0, 0.5, 70, mf), (4.5, 0.5, 72, mf), (5.0, 1.05, 75, v), (6.0, 0.55, 74, mf), (6.5, 0.55, 70, mf), (7.0, 3.0, 72, v)],
            120.0,
            6.0,
        ),
        "Calliope lead" | "Chiff lead" => ph(
            vec![(0.0, 0.5, 72, mf), (0.5, 0.5, 74, mf), (1.0, 0.5, 76, mf), (1.5, 0.5, 79, v), (2.0, 1.0, 76, mf), (3.0, 0.5, 74, mf), (3.5, 0.5, 72, mf), (4.0, 1.0, 74, v), (5.0, 0.5, 67, mf), (5.5, 0.5, 72, mf), (6.0, 0.5, 76, mf), (6.5, 0.5, 74, mf), (7.0, 3.0, 72, v)],
            112.0,
            6.2,
        ),
        // a riff, the way a distorted guitar plays one
        "Charang lead" => ph(vec![(0.0, 0.75, 64, v), (0.75, 0.75, 67, v), (1.5, 0.5, 69, v), (2.0, 1.55, 71, v), (3.5, 0.55, 69, mf), (4.0, 0.75, 67, v), (4.75, 0.75, 64, v), (5.5, 0.5, 62, mf), (6.0, 1.05, 64, v), (7.0, 3.0, 76, v)], 120.0, 6.0),
        "Voice lead" => ph(vec![(0.0, 1.55, 69, mf), (1.5, 0.55, 72, mf), (2.0, 2.0, 76, v), (4.0, 1.05, 74, mf), (5.0, 1.05, 72, mf), (6.0, 1.05, 69, mf), (7.0, 3.0, 72, v)], 110.0, 6.4),
        "Bass and lead" => ph(vec![(0.0, 0.5, 48, v), (0.5, 0.5, 48, mf), (1.0, 0.55, 60, v), (1.5, 0.55, 58, mf), (2.0, 1.0, 55, v), (3.0, 0.5, 51, mf), (3.5, 0.5, 53, mf), (4.0, 0.5, 48, v), (4.5, 0.5, 48, mf), (5.0, 0.55, 63, v), (5.5, 0.55, 62, mf), (6.0, 1.05, 60, v), (7.0, 3.0, 55, v)], 120.0, 6.0),
        "Hoover" => ph(vec![(0.0, 1.5, 55, v), (1.5, 0.5, 55, v), (2.0, 1.5, 58, v), (3.5, 0.5, 58, v), (4.0, 1.0, 60, v), (5.0, 1.0, 62, v), (6.0, 1.05, 58, v), (7.0, 4.0, 55, v)], 136.0, 5.6),
        // ------------------------------------------------------------------------------- pad
        "Pad" => ph(join(vec![chord(0.0, 4.0, &[48, 51, 55, 60], 0.7), chord(4.0, 4.0, &[44, 48, 51, 56], 0.7)]), 140.0, 5.5),
        "Warm pad" | "Sweep pad" | "Synth strings 2" | "Bowed pad" => ph(chords(&[CM, AB], 5.0, mf), 100.0, 7.5),
        "New age pad" | "Halo pad" => ph(chords(&[C, AM, F], 3.2, mf), 96.0, 7.5),
        "Choir pad" | "Synth voice" => ph(chords(&[AM, F, C], 3.0, mf), 90.0, 7.5),
        "Metallic pad" => ph(chords(&[CM, BB], 5.0, mf), 100.0, 7.5),
        "Synth strings 1" => ph(chords(&[CM, AB, BB, G], 2.5, 0.8), 100.0, 7.0),
        // ------------------------------------------------------------------------------ keys
        "Pluck" => ph(line(0.0, 0.5, 0.4, &[60, 63, 67, 70, 72, 70, 67, 63, 58, 62, 65, 70, 74, 70, 65, 62], accent(4)), 140.0, 4.2),
        "Arp pluck" => {
            let up = [60u8, 63, 67, 72, 75, 72, 67, 63, 56, 60, 63, 68, 72, 68, 63, 60, 58, 62, 65, 70, 74, 70, 65, 62];
            let keys: Vec<u8> = up.iter().chain(&up).copied().collect();
            ph(line(0.0, 0.25, 0.2, &keys, accent(4)), 128.0, 6.0)
        }
        // chords off the beat
        "Stab" => ph(join(vec![chord(0.5, 0.3, &CM, v), chord(1.5, 0.3, &CM, mf), chord(2.75, 0.3, &CM, v), chord(3.5, 0.3, &CM, mf), chord(4.5, 0.3, &AB, v), chord(5.5, 0.3, &AB, mf), chord(6.75, 0.3, &BB, v), chord(7.5, 0.3, &BB, mf), chord(8.5, 0.3, &CM, v), chord(9.5, 0.3, &CM, mf), chord(10.75, 0.3, &CM, v)]), 124.0, 6.0),
        "Polysynth" => ph(join(vec![chord(0.0, 0.9, &CM, v), chord(1.0, 0.4, &CM, mf), chord(1.5, 1.4, &CM, v), chord(3.0, 0.9, &AB, v), chord(4.0, 0.4, &AB, mf), chord(4.5, 1.4, &AB, v), chord(6.0, 0.9, &BB, v), chord(7.0, 0.4, &BB, mf), chord(7.5, 3.0, &CM, v)]), 116.0, 6.4),
        "Supersaw" => ph(join(vec![chord(0.0, 1.4, &CM, v), chord(1.5, 1.4, &CM, v), chord(3.0, 0.9, &CM, v), chord(4.0, 1.4, &AB, v), chord(5.5, 1.4, &AB, v), chord(7.0, 0.9, &BB, v), chord(8.0, 3.5, &CM, v)]), 128.0, 6.2),
        // a fanfare
        "Synth brass 1" => ph(join(vec![chord(0.0, 0.4, &C, v), chord(0.5, 0.4, &C, mf), chord(1.0, 1.9, &C, v), chord(3.0, 0.4, &F, v), chord(3.5, 0.4, &F, mf), chord(4.0, 1.9, &F, v), chord(6.0, 0.9, &G, v), chord(7.0, 3.5, &C, v)]), 112.0, 6.4),
        "Synth brass 2" => ph(chords(&[C, F, G, C], 2.5, 0.8), 100.0, 6.8),
        "Bell" => ph(vec![(0.0, 1.0, 72, v), (1.0, 1.0, 76, mf), (2.0, 1.0, 79, mf), (3.0, 2.0, 84, v), (5.0, 1.0, 83, mf), (6.0, 1.0, 79, mf), (7.0, 3.0, 72, v), (7.0, 3.0, 76, mf)], 108.0, 7.0),
        "Synth electric piano" => ph(join(vec![chord(0.0, 1.9, &[48, 55, 58, 63], mf), vec![(2.0, 0.5, 67, mf), (2.5, 0.5, 70, v), (3.0, 1.0, 72, mf)], chord(4.0, 1.9, &[44, 51, 55, 60], mf), vec![(6.0, 0.5, 67, mf), (6.5, 0.5, 63, mf), (7.0, 1.0, 60, v)], chord(8.0, 3.0, &[41, 53, 56, 60], mf)]), 96.0, 7.4),
        "Synth organ" => ph(join(vec![chord(0.0, 1.9, &C, mf), chord(2.0, 0.9, &F, mf), chord(3.0, 0.9, &G, mf), chord(4.0, 1.9, &AM, mf), chord(6.0, 0.9, &F, mf), chord(7.0, 0.9, &G, mf), chord(8.0, 3.0, &C, mf)]), 116.0, 6.2),
        // --------------------------------------------------------------------------- effects
        "Rain" => ph(line(0.0, 1.0, 2.5, &[60, 67, 72, 75, 68, 63, 70, 72, 67, 60], |i| if i % 2 == 0 { v } else { mf }), 110.0, 7.4),
        "Soundtrack" | "Goblins" => ph(chord(0.0, 10.0, &[36, 48, 55], 0.8), 120.0, 7.4),
        "Crystal" => ph(vec![(0.0, 1.0, 72, v), (1.0, 1.0, 79, mf), (2.0, 1.0, 84, v), (3.0, 1.0, 76, mf), (4.0, 1.0, 91, mf), (5.0, 1.0, 84, mf), (6.0, 1.0, 79, v), (7.0, 3.0, 72, mf)], 104.0, 7.0),
        "Atmosphere" => ph(line(0.0, 1.0, 2.0, &[48, 55, 60, 63, 67, 63, 60, 55], |i| if i % 4 == 0 { v } else { mf }), 110.0, 7.6),
        "Brightness" => ph(chords(&[C, G, AM, F], 2.5, 0.8), 104.0, 7.0),
        "Echoes" => ph(vec![(0.0, 4.0, 60, v), (4.0, 4.0, 67, v), (8.0, 4.0, 63, v)], 120.0, 7.4),
        "Sci-fi" => ph(vec![(0.0, 5.0, 48, mf), (0.0, 5.0, 60, mf), (5.0, 5.0, 55, mf), (5.0, 5.0, 67, mf)], 100.0, 7.4),
        "Noise riser" => ph(vec![(0.0, 9.6, 60, v)], 140.0, 4.4),
        "Noise downlifter" => ph(vec![(0.0, 10.0, 60, v)], 120.0, 6.0),
        "White noise sweep" => ph(vec![(0.0, 10.0, 60, mf)], 120.0, 6.4),
        "Laser zap" => ph(vec![(0.0, 0.5, 60, v), (1.0, 0.5, 60, v), (1.5, 0.5, 60, mf), (3.0, 0.5, 72, v), (4.0, 0.5, 60, v), (4.5, 0.5, 55, mf), (5.0, 0.5, 60, v), (6.0, 0.5, 48, v), (7.0, 0.5, 60, v), (7.25, 0.5, 64, mf), (7.5, 0.5, 67, mf), (8.0, 0.5, 72, v)], 100.0, 5.6),
        // ----------------------------------------------------------------------------- drums
        "Synth kick" => ph(hits(&[(0.0, 1.0), (1.0, 0.9), (2.0, 1.0), (2.75, 0.5), (3.0, 0.9), (4.0, 1.0), (5.0, 0.9), (6.0, 1.0), (6.5, 0.6), (7.0, 0.9), (7.5, 0.7), (8.0, 1.0), (9.0, 0.9), (10.0, 1.0)]), 120.0, 5.8),
        "Synth snare" => ph(hits(&[(1.0, 1.0), (2.75, 0.35), (3.0, 1.0), (5.0, 1.0), (6.5, 0.35), (7.0, 1.0), (7.5, 0.5), (7.75, 0.6), (9.0, 1.0), (10.0, 0.4), (10.25, 0.5), (10.5, 0.6), (10.75, 0.8), (11.0, 1.0)]), 120.0, 6.0),
        "Synth clap" => ph(hits(&[(1.0, 1.0), (3.0, 1.0), (5.0, 1.0), (6.5, 0.6), (7.0, 1.0), (9.0, 1.0), (10.5, 0.7), (11.0, 1.0)]), 120.0, 6.0),
        "Synth closed hat" => ph((0..44).map(|i| (i as f64 * 0.25, 0.1, 60, [1.0, 0.4, 0.7, 0.4][i % 4])).collect(), 120.0, 5.8),
        "Synth open hat" => ph(hits(&[(0.5, 0.9), (1.5, 0.9), (2.5, 0.9), (3.5, 1.0), (4.5, 0.9), (5.5, 0.9), (6.5, 0.9), (7.5, 1.0), (8.5, 0.9), (9.5, 0.9)]), 120.0, 5.8),
        // fills down the toms
        "Synth tom" => ph(
            vec![(0.0, 0.2, 67, v), (0.5, 0.2, 67, mf), (1.0, 0.2, 62, v), (1.5, 0.2, 62, mf), (2.0, 0.2, 57, v), (2.5, 0.2, 57, mf), (3.0, 0.2, 52, v), (4.0, 0.2, 67, v), (4.25, 0.2, 67, mf), (4.5, 0.2, 62, v), (4.75, 0.2, 62, mf), (5.0, 0.2, 57, v), (5.25, 0.2, 57, mf), (5.5, 0.2, 52, v), (5.75, 0.2, 52, mf), (6.0, 0.2, 48, v), (8.0, 0.2, 60, v), (8.5, 0.2, 55, v), (9.0, 0.2, 48, v)],
            120.0,
            6.0,
        ),
        // a preset without a phrase of its own: one for its group
        _ => match presets::info(name).map(|i| (i.group, i.key)) {
            Some(("Pad", _)) => ph(chords(&[CM, AB], 5.0, mf), 100.0, 7.5),
            Some(("Drums", key)) => ph((0..10).map(|i| (i as f64, 0.1, key, 0.9)).collect(), 120.0, 6.0),
            Some((_, key)) => ph(line(0.0, 1.0, 0.9, &[key, key + 3, key + 7, key + 12, key + 7, key + 3, key, key + 5, key + 3, key], |_| v), 120.0, 6.0),
            None => panic!("no preset {name}"),
        },
    }
}

/// Render `secs` seconds of a device playing `phrase` at `bpm`: the two channels, the device's
/// latency taken off.
pub fn play(d: &mut dyn Device, phrase: &[Note], bpm: f64, secs: f64) -> (Vec<f32>, Vec<f32>) {
    d.prepare(SR, BLOCK);
    let spb = SR * 60.0 / bpm;
    let mut ev: Vec<(usize, Event)> = vec![];
    for (i, &(b, len, key, vel)) in phrase.iter().enumerate() {
        let id = i as u32 + 1;
        ev.push(((b * spb) as usize, Event::NoteOn { offset: 0, key, velocity: vel, channel: 0, id }));
        ev.push((((b + len) * spb) as usize, Event::NoteOff { offset: 0, key, channel: 0, id, velocity: 0.0 }));
    }
    // offs before ons on the same frame, so legato overlaps stay legato only when they overlap
    ev.sort_by_key(|(f, e)| (*f, matches!(e, Event::NoteOn { .. })));
    let frames = (secs * SR) as usize;
    let (mut l, mut r) = (vec![0f32; frames], vec![0f32; frames]);
    let z = vec![0f32; BLOCK];
    let mut done = 0;
    let mut k = 0;
    while done < frames {
        let n = BLOCK.min(frames - done);
        let mut evs = vec![];
        while k < ev.len() && ev[k].0 < done + n {
            let off = (ev[k].0 - done) as u32;
            evs.push(match ev[k].1 {
                Event::NoteOn { key, velocity, channel, id, .. } => Event::NoteOn { offset: off, key, velocity, channel, id },
                Event::NoteOff { key, channel, id, velocity, .. } => Event::NoteOff { offset: off, key, channel, id, velocity },
                e => e,
            });
            k += 1;
        }
        let t = Transport { playing: true, frame: done as i64, sample_rate: SR, bpm, beat: done as f64 / spb, bar: (done as f64 / spb / 4.0) as i64, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut l[done..done + n], &mut r[done..done + n]], sidechain: None, events: &evs, automation: &[], transport: &t });
        done += n;
    }
    // drop the device latency so the first note starts at 0
    let lat = d.latency() as usize;
    (l[lat..].to_vec(), r[lat..].to_vec())
}
