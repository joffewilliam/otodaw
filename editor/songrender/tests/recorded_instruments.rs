//! The recorded instruments in `<repo>/instruments` (built by tools/music/build_instruments.py,
//! docs/instrument_files.md), played through the app's own player:
//!
//! - every folder loads through the app's checks and every audio file decodes;
//! - every key in the range sounds (a kit: every key with a name);
//! - each key of a pitched instrument is within 10 cents of its pitch;
//! - no note at full velocity clips;
//! - where an instrument has dynamics, the loud layer is louder on every key and, averaged over
//!   the keys, brighter than the soft one (a kit's brightness is reported, not required);
//! - an instrument whose description says it sustains holds a 20 s note on every zone, and the
//!   joins of its loops have no level bump and no click;
//! - a kit names every key it plays, and the drum kit has the General MIDI keys 35 to 81;
//! - the definition says what the instrument sounds like (`[sound]`), so a search shows it
//!   without playing anything.
//!
//! The audio is not in the repository: with no built instrument the tests say so and pass.
//!
//! Run: cargo test -p music-songrender --test recorded_instruments
//!
//! Environment:
//! - `RECORDED_INSTRUMENTS`: the folder of instrument folders (default `<repo>/instruments`).
//! - `RECORDED_INSTRUMENTS_ONLY`: ids, comma separated.
//! - `RECORDED_INSTRUMENTS_REPORT`: a JSON file the results are written to.
//! - `RECORDED_INSTRUMENTS_PHRASES` and `RECORDED_INSTRUMENTS_DEMOS`: a JSON file of phrases
//!   (`[{id, file, notes: [[start s, length s, key, velocity 1-127]]}]`) and the folder their
//!   renders go to, 48 kHz 16-bit stereo WAV.
//! - `RECORDED_INSTRUMENTS_SOUNDS`: a JSON file. With it, `sounds_are_measured` plays the sound
//!   test's notes on each instrument and writes what it measured (`{<id>: {tone, attack_ms, ...}}`,
//!   the keys of `[sound]`); build_instruments.py writes them into the definitions.
//! - `RECORDED_INSTRUMENTS_HOLDS`: a JSON file. With it, the hold test plays every pitched
//!   instrument and writes how long a 20 s note sounds on each (`[{id, says, middle_s, least_s, ...}]`).

use engine::{Device, Event, ProcessCtx, Transport};
use music_model::instfile::{key_name, Def, Kind, Library};
use songrender::analysis::pitch::yin_pitch;
use songrender::instfile::{decode, device, Load};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SR: f64 = 48000.0;
const BLOCK: usize = 256;
/// Cents a key may be off.
const CENTS: f64 = 10.0;

fn folder() -> PathBuf {
    match std::env::var_os("RECORDED_INSTRUMENTS") {
        Some(p) => PathBuf::from(p),
        None => std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap().join("instruments"),
    }
}

/// The built instruments, or None (with a line that says so) when there is none.
fn built() -> Option<Library> {
    let dir = folder();
    let lib = Library::scan(&[dir.clone()]);
    if lib.defs.is_empty() && lib.errors.is_empty() {
        println!("skipped: no built instruments in {} (python tools/music/build_instruments.py builds them)", dir.display());
        return None;
    }
    Some(lib)
}

fn only() -> Option<Vec<String>> {
    std::env::var("RECORDED_INSTRUMENTS_ONLY").ok().filter(|s| !s.trim().is_empty()).map(|s| s.split(',').map(|x| x.trim().to_string()).collect())
}

/// One note: start and length in frames, key, velocity 0..1.
type Note = (usize, usize, u8, f32);

/// Play notes on a player from its start and return `frames` frames of both channels.
fn play(s: &mut instruments::Sampler, notes: &[Note], frames: usize) -> [Vec<f32>; 2] {
    s.reset();
    let mut events: Vec<(usize, Event)> = vec![];
    for (i, (start, len, key, vel)) in notes.iter().enumerate() {
        let id = i as u32 + 1;
        events.push((*start, Event::NoteOn { offset: 0, key: *key, velocity: *vel, channel: 0, id }));
        events.push((start + (*len).max(1), Event::NoteOff { offset: 0, key: *key, channel: 0, id, velocity: 0.0 }));
    }
    events.sort_by_key(|e| e.0);
    let (mut l, mut r, z) = (vec![0f32; BLOCK], vec![0f32; BLOCK], vec![0f32; BLOCK]);
    let mut out = [Vec::with_capacity(frames + BLOCK), Vec::with_capacity(frames + BLOCK)];
    let (mut frame, mut next) = (0usize, 0usize);
    while frame < frames {
        let mut now = vec![];
        while next < events.len() && events[next].0 < frame + BLOCK {
            let off = (events[next].0 - frame) as u32;
            now.push(match events[next].1.clone() {
                Event::NoteOn { key, velocity, channel, id, .. } => Event::NoteOn { offset: off, key, velocity, channel, id },
                Event::NoteOff { key, channel, id, velocity, .. } => Event::NoteOff { offset: off, key, channel, id, velocity },
                e => e,
            });
            next += 1;
        }
        l.iter_mut().for_each(|v| *v = 0.0);
        r.iter_mut().for_each(|v| *v = 0.0);
        let t = Transport { playing: true, frame: frame as i64, sample_rate: SR, bpm: 120.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
        s.process(ProcessCtx { frames: BLOCK, input: [&z, &z], output: [&mut l, &mut r], sidechain: None, events: &now, automation: &[], transport: &t });
        out[0].extend_from_slice(&l);
        out[1].extend_from_slice(&r);
        frame += BLOCK;
    }
    out[0].truncate(frames);
    out[1].truncate(frames);
    out
}

fn player(def: &Arc<Def>) -> (instruments::Sampler, Vec<String>) {
    let (mut s, _zones, problems) = device(def, Load::Now(&[]));
    s.prepare(SR, BLOCK);
    s.reset();
    (s, problems)
}

fn peak(x: &[Vec<f32>; 2]) -> f32 {
    x.iter().flat_map(|c| c.iter()).fold(0f32, |m, v| m.max(v.abs()))
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-10).log10()
}

fn mono(x: &[Vec<f32>; 2]) -> Vec<f64> {
    x[0].iter().zip(&x[1]).map(|(a, b)| (*a as f64 + *b as f64) * 0.5).collect()
}

/// The loudest `win` frames, RMS.
fn loudest(m: &[f64], win: usize) -> f64 {
    let w = win.min(m.len()).max(1);
    let mut cs = vec![0f64; m.len() + 1];
    for (i, v) in m.iter().enumerate() {
        cs[i + 1] = cs[i] + v * v;
    }
    let best = (0..=m.len() - w).map(|i| cs[i + w] - cs[i]).fold(0f64, f64::max);
    (best / w as f64).sqrt()
}

/// The spectral centroid in Hz of the 16384 frames from where the sound starts.
fn centroid(m: &[f64]) -> f64 {
    use rustfft::{num_complex::Complex, FftPlanner};
    const N: usize = 16384;
    let top = m.iter().fold(0f64, |a, v| a.max(v.abs()));
    let on = m.iter().position(|v| v.abs() > 0.1 * top).unwrap_or(0);
    let mut buf: Vec<Complex<f64>> = (0..N)
        .map(|i| {
            let v = m.get(on + i).copied().unwrap_or(0.0);
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / N as f64).cos();
            Complex::new(v * w, 0.0)
        })
        .collect();
    FftPlanner::new().plan_fft_forward(N).process(&mut buf);
    let (mut num, mut den) = (0f64, 0f64);
    for (i, c) in buf.iter().enumerate().take(N / 2).skip(1) {
        let hz = i as f64 * SR / N as f64;
        if !(30.0..=16000.0).contains(&hz) {
            continue;
        }
        let p = c.norm_sqr();
        num += hz * p;
        den += p;
    }
    if den > 0.0 { num / den } else { 0.0 }
}

/// A rendered note's pitch as a MIDI number: the mean of the frames near the median, read the
/// way build_instruments.py reads its sources (`pitch_of`). Frames more than 20 dB under the
/// loudest frame are not read: there the note has died away.
fn pitch_of(m: &[f64], key: f64) -> Option<f64> {
    let f = 440.0 * 2f64.powf((key - 69.0) / 12.0);
    let (fmin, fmax) = (f * 0.72, f * 1.4);
    let need = f64::max(0.2, 2.5 / fmin);
    let mut read: Vec<(f64, f64)> = vec![];
    for i in 0..14 {
        let start = 0.1 + 0.1 * i as f64;
        let (a, b) = ((start * SR) as usize, ((start + need) * SR) as usize);
        if b > m.len() {
            break;
        }
        if let Some(hz) = yin_pitch(m, SR, fmin, fmax, start, need, 0.12) {
            let rms = (m[a..b].iter().map(|v| v * v).sum::<f64>() / (b - a) as f64).sqrt();
            read.push((69.0 + 12.0 * (hz / 440.0).log2(), rms));
        }
    }
    let top = read.iter().fold(0f64, |t, r| t.max(r.1));
    let mut got: Vec<f64> = read.iter().filter(|r| r.1 >= 0.1 * top).map(|r| r.0).collect();
    if got.is_empty() {
        if let Some(hz) = yin_pitch(m, SR, fmin, fmax, 0.02, need, 0.12) {
            got.push(69.0 + 12.0 * (hz / 440.0).log2());
        }
    }
    if got.is_empty() {
        return None;
    }
    // vibrato swings round the note: the mean of the frames near the median
    got.sort_by(|a, b| a.total_cmp(b));
    let med = got[got.len() / 2];
    let near: Vec<f64> = got.iter().copied().filter(|g| (g - med).abs() <= 0.6).collect();
    Some(near.iter().sum::<f64>() / near.len() as f64)
}

/// The strongest partial within `cents` of `hz` in a spectrum of magnitudes: (its frequency,
/// its power).
fn peak_near(mag: &[f64], hz_bin: f64, hz: f64, cents: f64) -> (f64, f64) {
    let a = (hz * 2f64.powf(-cents / 1200.0) / hz_bin) as usize;
    let b = (hz * 2f64.powf(cents / 1200.0) / hz_bin).ceil() as usize + 1;
    if a < 1 || b >= mag.len() - 1 {
        return (hz, 0.0);
    }
    let i = (a..b).fold(a, |best, i| if mag[i] > mag[best] { i } else { best });
    let (y0, y1, y2) = (mag[i - 1], mag[i], mag[i + 1]);
    let d = y0 - 2.0 * y1 + y2;
    let off = if d != 0.0 { (0.5 * (y0 - y2) / d).clamp(-0.5, 0.5) } else { 0.0 };
    ((i as f64 + off) * hz_bin, y1 * y1)
}

/// The pitch of a note whose period can't be read (a drum with a pitch, a tremolo, a very high
/// or low note), from its partials, the way build_instruments.py reads it (`partial_pitch`).
/// Of the note's first four harmonics, the lowest whose strongest partial within 6 semitones
/// holds 2% of the power of the four is the one read; `first_only` reads the note's own partial
/// whatever its power. The pitch is that partial's when it is within 80 cents of the harmonic,
/// else None: the sound's strongest partial there is another note's.
fn partial_pitch(m: &[f64], key: f64, first_only: bool) -> Option<f64> {
    use rustfft::{num_complex::Complex, FftPlanner};
    const N: usize = 1 << 18;
    let f = 440.0 * 2f64.powf((key - 69.0) / 12.0);
    let (a, b) = ((0.1 * SR) as usize, (1.6 * SR) as usize);
    let seg: &[f64] = if m.len() >= a + (0.25 * SR) as usize { &m[a..b.min(m.len())] } else { &m[..b.min(m.len())] };
    if seg.len() < 64 {
        return None;
    }
    let mut buf = vec![Complex::new(0.0, 0.0); N];
    for (i, v) in seg.iter().enumerate() {
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (seg.len() - 1) as f64).cos();
        buf[i] = Complex::new(v * w, 0.0);
    }
    FftPlanner::new().plan_fft_forward(N).process(&mut buf);
    let mag: Vec<f64> = buf[..N / 2].iter().map(|c| c.norm()).collect();
    let hz_bin = SR / N as f64;
    let hs: &[f64] = if first_only { &[1.0] } else { &[1.0, 2.0, 3.0, 4.0] };
    let found: Vec<(f64, f64)> = hs.iter().map(|h| peak_near(&mag, hz_bin, h * f, 600.0)).collect();
    let total: f64 = found.iter().map(|p| p.1).sum();
    if total <= 0.0 {
        return None;
    }
    for (h, (hz, pw)) in hs.iter().zip(&found) {
        if *pw >= 0.02 * total {
            let cents = 1200.0 * (hz / (h * f)).log2();
            return if cents.abs() <= 80.0 { Some(key + cents / 100.0) } else { None };
        }
    }
    None
}

/// A note's pitch as a MIDI number: its period when that reads within 0.95 semitone of the
/// key, else its partials, else what the period read. A pitched drum (a timpani) is read from
/// its own partial only: its other partials are not harmonics, so it has no period.
fn note_pitch(m: &[f64], key: f64, drum: bool) -> Option<f64> {
    if drum {
        return partial_pitch(m, key, true);
    }
    let p = pitch_of(m, key);
    if p.is_some_and(|p| (p - key).abs() <= 0.95) {
        return p;
    }
    match partial_pitch(m, key, false) {
        Some(alt) if (alt - key).abs() <= 0.8 => Some(alt),
        _ => p,
    }
}

/// The velocity (0..1) in the middle of each velocity layer a key has, soft to loud.
fn layer_vels(def: &Def, key: u8) -> Vec<f32> {
    let mut v: Vec<(u8, u8)> = def.zones.iter().filter(|z| z.keys.0 <= key && key <= z.keys.1).map(|z| z.vel).collect();
    v.sort_unstable();
    v.dedup();
    v.iter().map(|(a, b)| (*a as f32 + *b as f32) / 2.0 / 127.0).collect()
}

struct Row {
    id: String,
    loads: bool,
    keys_text: String,
    pitch_text: String,
    peak_text: String,
    dynamics_text: String,
    problems: Vec<String>,
}

fn check(def: &Arc<Def>) -> Row {
    let mut problems: Vec<String> = vec![];
    let kit = def.kind == Kind::Kit;
    // every file decodes, and no zone's own peak passes full scale at the instrument's volume
    let mut files: Vec<&str> = def.zones.iter().map(|z| z.file.as_str()).collect();
    files.sort_unstable();
    files.dedup();
    let mut file_peak = std::collections::HashMap::new();
    for f in &files {
        match decode(&def.dir.join(f)) {
            Ok((ch, _)) => {
                file_peak.insert(f.to_string(), ch.iter().flat_map(|c| c.iter()).fold(0f32, |m, v| m.max(v.abs())) as f64);
            }
            Err(e) => problems.push(format!("file: {e}")),
        }
    }
    let loads = problems.is_empty();
    let mut top_db = -200f64;
    for z in &def.zones {
        if let Some(p) = file_peak.get(&z.file) {
            top_db = top_db.max(db(*p) + z.gain_db + def.gain_db);
        }
    }
    let (mut s, load_problems) = player(def);
    problems.extend(load_problems);

    // the keys: a kit's are the ones its zones cover, a pitched instrument's its range
    let keys: Vec<u8> = if kit {
        let mut k: Vec<u8> = def.zones.iter().flat_map(|z| z.keys.0..=z.keys.1).collect();
        k.sort_unstable();
        k.dedup();
        k
    } else {
        (def.range.0..=def.range.1).collect()
    };
    let hold = (0.4 * SR) as usize;
    let mut silent: Vec<u8> = vec![];
    let mut played_peak = 0f32;
    for &k in &keys {
        let soft = play(&mut s, &[(0, hold, k, 100.0 / 127.0)], (0.6 * SR) as usize);
        if peak(&soft) < 1e-3 {
            silent.push(k);
        }
        let full = play(&mut s, &[(0, hold, k, 1.0)], (0.6 * SR) as usize);
        played_peak = played_peak.max(peak(&full));
    }
    if !silent.is_empty() {
        problems.push(format!("silent keys: {}", silent.iter().take(8).map(|k| key_name(*k)).collect::<Vec<_>>().join(" ")));
    }
    let keys_text = format!("{} of {}", keys.len() - silent.len(), keys.len());
    let top = top_db.max(db(played_peak as f64));
    if top > 0.0 {
        problems.push(format!("clips at full velocity: {top:+.1} dBFS"));
    }
    let peak_text = format!("{top:.1} dBFS");

    // pitch: every key at mezzo-forte, and every other layer on the keys the files sound at
    let mut pitch_text = "-".to_string();
    if !kit {
        let (mut worst, mut worst_key, mut over, mut unread, mut read) = (0f64, 0u8, vec![], 0usize, 0usize);
        let roots: Vec<u8> = def.zones.iter().map(|z| (z.root.round() as u8).clamp(z.keys.0, z.keys.1)).collect();
        for &k in &keys {
            let mut vels = vec![80.0 / 127.0];
            if roots.contains(&k) {
                vels.extend(layer_vels(def, k));
            }
            for v in vels {
                let a = play(&mut s, &[(0, (1.8 * SR) as usize, k, v)], (1.8 * SR) as usize);
                match note_pitch(&mono(&a), k as f64, def.family == "drums") {
                    Some(p) => {
                        read += 1;
                        let c = (p - k as f64) * 100.0;
                        if c.abs() > worst.abs() {
                            worst = c;
                            worst_key = k;
                        }
                        if c.abs() > CENTS && !over.contains(&k) {
                            over.push(k);
                        }
                    }
                    None => unread += 1,
                }
            }
        }
        pitch_text = format!("{worst:+.1} cents ({})", key_name(worst_key));
        if unread > 0 {
            pitch_text += &format!(", {unread} of {} notes not readable", read + unread);
        }
        if !over.is_empty() {
            problems.push(format!("{} keys more than {CENTS} cents off: {}", over.len(), over.iter().take(8).map(|k| key_name(*k)).collect::<Vec<_>>().join(" ")));
        }
        if read == 0 {
            problems.push("no key's pitch could be read".into());
        }
    }

    // dynamics: the softest and the loudest layer of each key a file sounds at, with the
    // velocity sensitivity off so the level is the layer's own
    let mut dynamics_text = "one layer".to_string();
    let mut roots: Vec<u8> = def.zones.iter().map(|z| (z.root.round() as u8).clamp(z.keys.0, z.keys.1)).filter(|k| layer_vels(def, *k).len() > 1).collect();
    roots.sort_unstable();
    roots.dedup();
    if !roots.is_empty() {
        s.set_param(5, 0.0);
        let (mut louder, mut brighter, mut ratio_log) = (0usize, 0usize, 0f64);
        let mut quieter: Vec<u8> = vec![];
        for &k in &roots {
            let v = layer_vels(def, k);
            let len = (1.0 * SR) as usize;
            let a = mono(&play(&mut s, &[(0, len, k, v[0])], len));
            let b = mono(&play(&mut s, &[(0, len, k, *v.last().unwrap())], len));
            let win = if kit { 4800 } else { 19200 };
            if loudest(&b, win) > loudest(&a, win) {
                louder += 1;
            } else {
                quieter.push(k);
            }
            let (ca, cb) = (centroid(&a), centroid(&b));
            if cb > ca {
                brighter += 1;
            }
            if ca > 0.0 && cb > 0.0 {
                ratio_log += (cb / ca).ln();
            }
        }
        let mean_ratio = (ratio_log / roots.len() as f64).exp();
        dynamics_text = format!("louder {louder} of {n}, brighter {brighter} of {n} ({:+.0}% on average)", (mean_ratio - 1.0) * 100.0, n = roots.len());
        if !quieter.is_empty() {
            problems.push(format!("the loud layer is not louder on {}", quieter.iter().take(8).map(|k| key_name(*k)).collect::<Vec<_>>().join(" ")));
        }
        // a kit is only reported: brushes and cymbals hit harder ring lower, not brighter
        if !kit && mean_ratio <= 1.0 {
            problems.push(format!("the loud layer is not brighter on average ({brighter} of {} keys)", roots.len()));
        }
    }

    if kit {
        let unnamed: Vec<String> = keys.iter().filter(|k| !def.key_names.contains_key(k)).map(|k| key_name(*k)).collect();
        if !unnamed.is_empty() {
            problems.push(format!("keys with no name: {}", unnamed.join(" ")));
        }
        let empty: Vec<String> = def.key_names.keys().filter(|k| !keys.contains(k)).map(|k| key_name(*k)).collect();
        if !empty.is_empty() {
            problems.push(format!("names with no sound: {}", empty.join(" ")));
        }
        if def.id == "drum_kit" {
            let missing: Vec<String> = (35..=81u8).filter(|k| !keys.contains(k)).map(|k| k.to_string()).collect();
            if !missing.is_empty() {
                problems.push(format!("General MIDI keys missing: {}", missing.join(" ")));
            }
        }
    }
    if def.sound.is_none() {
        problems.push("the definition has no [sound] table (python tools/music/build_instruments.py --measure-only writes it)".into());
    }
    Row { id: def.id.clone(), loads, keys_text, pitch_text, peak_text, dynamics_text, problems }
}

/// What `[sound]` holds for `def`, measured now. None when no test note sounded.
fn measured(def: &Arc<Def>) -> Option<serde_json::Value> {
    let f = songrender::instfile::measure(def).unwrap_or_else(|e| panic!("{}: {e}", def.id));
    if !f.sounds {
        return None;
    }
    let round = |x: f64, to: f64| (x * to).round() / to;
    let mut v = serde_json::json!({ "tone": f.tone, "attack_ms": f.attack_ms, "sustains": f.sustains, "decay_ms": f.decay_ms, "mean_hz": round(f.mean_hz, 10.0), "noise": round(f.noise, 1000.0), "low": f.low, "high": f.high });
    // only an instrument whose notes end with their recordings has it
    if f.hold_ms > 0 {
        v["hold_ms"] = f.hold_ms.into();
    }
    if !f.pitch.is_empty() {
        v["pitch"] = f.pitch.clone().into();
        v["off_semis"] = f.off_semis.into();
        v["off_cents"] = round(f.off_cents, 10.0).into();
    }
    Some(v)
}

#[test]
fn sounds_are_measured() {
    let Some(file) = std::env::var_os("RECORDED_INSTRUMENTS_SOUNDS") else { return };
    let Some(lib) = built() else { return };
    let only = only();
    let defs: Vec<&Arc<Def>> = lib.defs.iter().filter(|d| only.as_ref().is_none_or(|o| o.contains(&d.id))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(serde_json::Map::new());
    let silent = std::sync::Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(2).clamp(1, 8);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(def) = defs.get(i) else { break };
                match measured(def) {
                    Some(v) => {
                        println!("{}: {v}", def.id);
                        done.lock().unwrap().insert(def.id.clone(), v);
                    }
                    None => silent.lock().unwrap().push(def.id.clone()),
                }
            });
        }
    });
    std::fs::write(file, serde_json::to_string_pretty(&serde_json::Value::Object(done.into_inner().unwrap())).unwrap()).unwrap();
    let silent = silent.into_inner().unwrap();
    assert!(silent.is_empty(), "no test note sounded on: {}", silent.join(", "));
}

#[test]
fn every_recorded_instrument_loads_sounds_in_tune_and_does_not_clip() {
    let Some(lib) = built() else { return };
    let only = only();
    let mut rows: Vec<Row> = vec![];
    // a folder the app would leave out
    for e in &lib.errors {
        rows.push(Row { id: e.split(':').next().unwrap_or("").to_string(), loads: false, keys_text: "-".into(), pitch_text: "-".into(), peak_text: "-".into(), dynamics_text: "-".into(), problems: vec![format!("not loaded: {e}")] });
    }
    // several instruments at a time: each has its own player
    let defs: Vec<&Arc<Def>> = lib.defs.iter().filter(|d| only.as_ref().is_none_or(|o| o.contains(&d.id))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(2).clamp(1, 8);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(def) = defs.get(i) else { break };
                let row = check(def);
                println!("{}: keys {}, pitch {}, peak {}, dynamics {}{}", row.id, row.keys_text, row.pitch_text, row.peak_text, row.dynamics_text, if row.problems.is_empty() { String::new() } else { format!(" PROBLEMS: {}", row.problems.join("; ")) });
                done.lock().unwrap().push(row);
            });
        }
    });
    let mut checked = done.into_inner().unwrap();
    checked.sort_by(|a, b| a.id.cmp(&b.id));
    rows.extend(checked);
    if let Some(file) = std::env::var_os("RECORDED_INSTRUMENTS_REPORT") {
        let json: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| serde_json::json!({ "id": r.id, "loads": r.loads, "keys_text": r.keys_text, "pitch_text": r.pitch_text, "peak_text": r.peak_text, "dynamics_text": r.dynamics_text, "problems": r.problems, "pass": r.problems.is_empty() }))
            .collect();
        std::fs::write(file, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    }
    let bad: Vec<String> = rows.iter().filter(|r| !r.problems.is_empty()).map(|r| format!("{}: {}", r.id, r.problems.join("; "))).collect();
    assert!(bad.is_empty(), "{} instruments have problems:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn demo_phrases_render() {
    let (Some(phrases), Some(out)) = (std::env::var_os("RECORDED_INSTRUMENTS_PHRASES"), std::env::var_os("RECORDED_INSTRUMENTS_DEMOS")) else { return };
    let Some(lib) = built() else { return };
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).unwrap();
    let only = only();
    let list: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(phrases).unwrap()).unwrap();
    for ph in list.as_array().unwrap() {
        let id = ph["id"].as_str().unwrap();
        if only.as_ref().is_some_and(|o| !o.iter().any(|x| x == id)) {
            continue;
        }
        let def = lib.get(id).unwrap_or_else(|| panic!("{id} is not built"));
        let notes: Vec<Note> = ph["notes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| ((n[0].as_f64().unwrap() * SR) as usize, (n[1].as_f64().unwrap() * SR) as usize, n[2].as_u64().unwrap() as u8, n[3].as_f64().unwrap() as f32 / 127.0))
            .collect();
        let end = notes.iter().map(|n| n.0 + n.1).max().unwrap_or(0);
        // the notes and up to 2.5 s for the last one to ring out
        let frames = end + (2.5 * SR) as usize;
        let (mut s, problems) = player(def);
        assert!(problems.is_empty(), "{id}: {problems:?}");
        let mut a = play(&mut s, &notes, frames);
        let fade = (0.4 * SR) as usize;
        for c in a.iter_mut() {
            for i in 0..fade {
                c[frames - fade + i] *= 1.0 - i as f32 / fade as f32;
            }
        }
        let p = peak(&a);
        assert!(p > 1e-3, "{id}: the phrase is silent");
        // a chord at full velocity may pass full scale: the file is then lowered to -1 dBFS
        let scale = if p > 0.891 { 0.891 / p } else { 1.0 };
        let spec = hound::WavSpec { channels: 2, sample_rate: 48000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(out.join(ph["file"].as_str().unwrap()), spec).unwrap();
        for i in 0..frames {
            for c in &a {
                w.write_sample((c[i] * scale * 32767.0).round().clamp(-32768.0, 32767.0) as i16).unwrap();
            }
        }
        w.finalize().unwrap();
        println!("{id}: {:.1} s, peak {:.1} dBFS{}", frames as f64 / SR, db(p as f64), if scale < 1.0 { format!(", lowered {:.1} dB", -db(scale as f64)) } else { String::new() });
    }
}

// ---------------------------------------------------------------- held notes

/// A held note of the hold test: 20 s.
const HOLD_S: f64 = 20.0;
/// The level from 18 to 19 s is within this many dB of the level from 2 to 3 s.
const HOLD_DB: f64 = 6.0;
/// Every 100 ms stretch within 0.3 s of a loop's join has a level at most this many dB outside
/// the levels of the note away from the joins (their 2nd to 98th percentile).
const JOIN_BUMP_DB: f64 = 2.0;
/// No step from one frame to the next within 3 ms of a join is larger than this times the
/// largest step of the note away from the joins.
const JOIN_CLICK: f64 = 1.5;

struct HoldRow {
    id: String,
    name: String,
    /// What the description says: "sustains", "holds 5.9 s" or "fades".
    says: String,
    /// Seconds a 20 s note sounds: on C4 (the middle key when C4 is out of range), and the
    /// shortest of the notes of all zones. 20 = to the end.
    middle_s: f64,
    least_s: f64,
    looped: usize,
    zones: usize,
    joins: usize,
    problems: Vec<String>,
}

/// Seconds until the note in `m` has ended: the end of the last 50 ms that is within 40 dB of
/// its loudest 400 ms.
fn sounds_for(m: &[f64]) -> f64 {
    let top = loudest(m, (0.4 * SR) as usize);
    let w = (0.05 * SR) as usize;
    let last = m.chunks(w).rposition(|c| (c.iter().map(|v| v * v).sum::<f64>() / c.len() as f64).sqrt() >= top * 0.01);
    last.map_or(0.0, |i| (((i + 1) * w).min(m.len())) as f64 / SR)
}

fn rms_db(m: &[f64]) -> f64 {
    db((m.iter().map(|v| v * v).sum::<f64>() / m.len().max(1) as f64).sqrt())
}

/// A 20 s note on every zone of `def`, each on the key its file sounds at. `strict`: the
/// description says it sustains, so every zone must loop.
fn hold_row(def: &Arc<Def>, strict: bool) -> HoldRow {
    let says = match &def.sound {
        Some(f) if f.sustains && f.hold_ms == 0 => "sustains".to_string(),
        Some(f) if f.sustains => format!("holds {:.1} s", f.hold_ms as f64 / 1000.0),
        Some(_) => "fades".to_string(),
        None => "-".to_string(),
    };
    let (mut s, mut problems) = player(def);
    let frames = (HOLD_S * SR) as usize;
    let middle_key = if def.range.0 <= 60 && 60 <= def.range.1 { 60 } else { ((def.range.0 as u16 + def.range.1 as u16) / 2) as u8 };
    let middle_s = sounds_for(&mono(&play(&mut s, &[(0, frames, middle_key, 80.0 / 127.0)], frames)));
    // the zones by key and velocity range: the round-robin slots of one play in turn
    type Group<'a> = ((u8, u8), (u8, u8), Vec<&'a music_model::instfile::ZoneDef>);
    let mut groups: Vec<Group> = vec![];
    for z in def.zones.iter().filter(|z| !z.one_shot) {
        match groups.iter_mut().find(|g| g.0 == z.keys && g.1 == z.vel) {
            Some(g) => g.2.push(z),
            None => groups.push((z.keys, z.vel, vec![z])),
        }
    }
    let (mut least_s, mut looped, mut zones, mut joins) = (HOLD_S, 0usize, 0usize, 0usize);
    let mut rates: std::collections::HashMap<&str, f64> = std::collections::HashMap::new();
    for (keys, vel, mut slots) in groups {
        slots.sort_by_key(|z| z.rr);
        for (turn, z) in slots.iter().enumerate() {
            zones += 1;
            let key = (z.root.round() as u8).clamp(keys.0, keys.1);
            let v = ((vel.0 as f32 + vel.1 as f32) / 2.0 / 127.0).max(1.0 / 127.0);
            // short notes take the turns before this slot's; each has 1.5 s to end
            let gap = (1.5 * SR) as usize;
            let mut notes: Vec<Note> = (0..turn).map(|i| (i * gap, (0.02 * SR) as usize, key, v)).collect();
            let start = turn * gap;
            notes.push((start, frames, key, v));
            let all = mono(&play(&mut s, &notes, start + frames));
            let m = &all[start..];
            let what = format!("{} ({})", key_name(key), z.file);
            let held = sounds_for(m);
            least_s = least_s.min(held);
            let Some((ls, le)) = z.loop_frames else {
                if strict {
                    problems.push(format!("{what} has no loop: its note ends after {held:.1} s"));
                }
                continue;
            };
            looped += 1;
            let at = |sec: f64| (sec * SR) as usize;
            let (early, late) = (rms_db(&m[at(2.0)..at(3.0)]), rms_db(&m[at(18.0)..at(19.0)]));
            if (late - early).abs() > HOLD_DB {
                problems.push(format!("{what}: the level at 18-19 s is {:+.1} dB from the level at 2-3 s (at most {HOLD_DB})", late - early));
            }
            // where the loop joins: its end, then every time round
            let rate = *rates.entry(z.file.as_str()).or_insert_with(|| decode(&def.dir.join(&z.file)).map(|d| d.1).unwrap_or(SR));
            let ratio = rate / SR * 2f64.powf(((key as f64 - z.root) * 100.0 + z.tune) / 1200.0);
            let (first, round) = (le as f64 / ratio, (le - ls) as f64 / ratio);
            let mut at_joins: Vec<usize> = vec![];
            let mut t = first;
            while t < (HOLD_S - 0.5) * SR && round >= 1.0 {
                at_joins.push(t as usize);
                t += round;
            }
            joins += at_joins.len();
            let (w, hop, near) = (at(0.1), at(0.05), at(0.3));
            let near_join = |i: usize| at_joins.iter().any(|j| i + w + near > *j && i < *j + near);
            let levels: Vec<(usize, f64)> = (at(1.0)..at(HOLD_S - 0.5) - w).step_by(hop).map(|i| (i, rms_db(&m[i..i + w]))).collect();
            let mut away: Vec<f64> = levels.iter().filter(|(i, _)| !near_join(*i)).map(|l| l.1).collect();
            // a loop shorter than the stretches left out has nothing away from its joins: its
            // joins are then held against the whole note
            if away.len() < 20 {
                away = levels.iter().map(|l| l.1).collect();
            }
            away.sort_by(|a, b| a.total_cmp(b));
            let (lo, hi) = (away[away.len() * 2 / 100], away[(away.len() * 98 / 100).min(away.len() - 1)]);
            let worst = levels.iter().filter(|(i, _)| near_join(*i)).map(|(_, l)| (l - hi).max(lo - l)).fold(0f64, f64::max);
            if worst > JOIN_BUMP_DB {
                problems.push(format!("{what}: the level moves {worst:.1} dB at a join of its loop (at most {JOIN_BUMP_DB})"));
            }
            let click = at(0.003);
            let at_join = |i: usize| at_joins.iter().any(|j| i + click >= *j && i <= *j + click);
            let (mut jump, mut usual) = (0f64, 0f64);
            for i in at(1.0)..at(HOLD_S - 0.5) {
                let step = (m[i + 1] - m[i]).abs();
                if at_join(i) {
                    jump = jump.max(step);
                } else {
                    usual = usual.max(step);
                }
            }
            if jump > JOIN_CLICK * usual {
                problems.push(format!("{what}: a click at a join of its loop ({:.1} times the largest step away from the joins, at most {JOIN_CLICK})", jump / usual.max(1e-12)));
            }
        }
    }
    HoldRow { id: def.id.clone(), name: def.name.clone(), says, middle_s, least_s, looped, zones, joins, problems }
}

/// Every instrument whose description says it sustains holds a 20 s note on every zone: the
/// level at 18 to 19 s is within 6 dB of the level at 2 to 3 s, and no join of a loop has a
/// level bump or a click. `RECORDED_INSTRUMENTS_HOLDS` names a JSON file: with it, every pitched
/// instrument is played and how long its notes sound is written there.
#[test]
fn an_instrument_that_says_it_sustains_holds_a_long_note() {
    let Some(lib) = built() else { return };
    let only = only();
    let report = std::env::var_os("RECORDED_INSTRUMENTS_HOLDS");
    let says_sustains = |d: &Def| d.sound.as_ref().is_some_and(|f| f.sustains && f.hold_ms == 0);
    let defs: Vec<&Arc<Def>> = lib.defs.iter().filter(|d| d.kind == Kind::Pitched && only.as_ref().is_none_or(|o| o.contains(&d.id)) && (report.is_some() || says_sustains(d))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(2).clamp(1, 8);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(def) = defs.get(i) else { break };
                let row = hold_row(def, says_sustains(def));
                println!("{}: says {}, C4 sounds {:.1} s, shortest note {:.1} s, {} of {} zones loop, {} joins{}", row.id, row.says, row.middle_s, row.least_s, row.looped, row.zones, row.joins, if row.problems.is_empty() { String::new() } else { format!(" PROBLEMS: {}", row.problems.join("; ")) });
                done.lock().unwrap().push(row);
            });
        }
    });
    let mut rows = done.into_inner().unwrap();
    rows.sort_by(|a, b| a.id.cmp(&b.id));
    if let Some(file) = report {
        let json: Vec<serde_json::Value> = rows
            .iter()
            .map(|r| serde_json::json!({ "id": r.id, "name": r.name, "says": r.says, "middle_s": (r.middle_s * 10.0).round() / 10.0, "least_s": (r.least_s * 10.0).round() / 10.0, "looped": r.looped, "zones": r.zones, "joins": r.joins, "problems": r.problems }))
            .collect();
        std::fs::write(file, serde_json::to_string_pretty(&json).unwrap()).unwrap();
    }
    let bad: Vec<String> = rows.iter().filter(|r| r.says == "sustains" && !r.problems.is_empty()).map(|r| format!("{}: {}", r.id, r.problems.join("; "))).collect();
    println!("{} instruments say they sustain", rows.iter().filter(|r| r.says == "sustains").count());
    assert!(bad.is_empty(), "{} instruments that say they sustain don't hold a clean {HOLD_S} s note:\n{}", bad.len(), bad.join("\n"));
}
