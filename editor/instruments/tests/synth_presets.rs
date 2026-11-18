//! Every synth preset is played and measured against what its name promises: its pitch, how it
//! starts, whether it holds or fades, how bright it is, how much of it is noise, how loud it is
//! next to the others, what velocity and the mod wheel do, that it starts and ends without a
//! click and that no key makes its filter ring out of hand. `WANT` is the table: a change that
//! breaks a preset fails here.
//!
//! Run: cargo test -p music-instruments --test synth_presets -- --nocapture   (prints the table)

mod common;
use common::measure::{self as ms, Measured};
use engine::Device;
use instruments::synth::{p, presets, Synth};

/// The velocity of a mezzo-forte note.
const MF: f32 = 0.7;
/// The loudness of a mezzo-forte note on a preset's own key (K-weighted, loudest 100 ms), and
/// how far from it a preset may be.
const LOUD: f64 = -20.0;
const LOUD_TOL: f64 = 1.0;
/// The eight presets that were there before the others keep the level they had, because songs
/// that use them were mixed with it: their loudness, to stay within half a dB.
const KEPT: [(&str, f64); 8] =
    [("Sub", -9.2), ("Reese", -16.9), ("Growl", -13.2), ("Lead", -19.5), ("Choir lead", -24.3), ("Pad", -21.1), ("Pluck", -24.2), ("Noise riser", -19.8)];
/// Presets set under that level, by this many dB. In a drum part the clap and the hats sit under
/// the kick and the snare, and a hat as loud as a kick over 100 ms would peak near full scale.
/// The two shortest pitched sounds are over well inside 100 ms, so at the full level their peaks
/// would stand 7 dB above a held sound's, and a chord of stabs would clip.
const QUIETER: [(&str, f64); 5] = [("Arp pluck", 4.0), ("Stab", 6.0), ("Synth clap", 3.0), ("Synth closed hat", 6.0), ("Synth open hat", 4.0)];
/// Seconds a test note is held, and rendered after it.
const HOLD: f64 = 6.0;
const TAIL: f64 = 5.5;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// A held note keeps sounding: 6 seconds in it is within 12 dB of its loudest and has never
    /// fallen to a tenth.
    Holds,
    /// A held note falls to a tenth of its top level within this many milliseconds (from, to).
    Fades(f64, f64),
    /// A held note grows: it is louder at its end than a quarter in.
    Swells,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wheel {
    Brighter,
    Darker,
    Vibrato,
    /// The tone changes some other way.
    Timbre,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Voices {
    /// One voice, with glide.
    Mono,
    /// Eight voices or more.
    Poly,
    /// A drum hit: a few voices, no glide.
    Hit,
}

struct Want {
    name: &'static str,
    /// Semitones above the key where the pitch is checked (within 5 cents). None: no pitch to check.
    pitch: Option<i32>,
    /// Milliseconds to half the peak (from, to).
    attack: (f64, f64),
    shape: Shape,
    /// Mean frequency in Hz (from, to).
    centroid: (f64, f64),
    /// Share of the energy under 300 Hz (from, to).
    low: (f64, f64),
    /// How much is noise, 0 to 1 (from, to).
    noise: (f64, f64),
    wheel: Wheel,
    voices: Voices,
}

#[allow(clippy::too_many_arguments)]
const fn w(name: &'static str, pitch: Option<i32>, attack: (f64, f64), shape: Shape, centroid: (f64, f64), low: (f64, f64), noise: (f64, f64), wheel: Wheel, voices: Voices) -> Want {
    Want { name, pitch, attack, shape, centroid, low, noise, wheel, voices }
}

use Shape::{Fades, Holds, Swells};
use Voices::{Hit, Mono, Poly};
use Wheel::{Brighter, Darker, Timbre, Vibrato};

const ANY: (f64, f64) = (0.0, 1.0);
const TONE: (f64, f64) = (0.0, 0.12);
const BASS: (f64, f64) = (0.5, 1.0);

/// What each preset has to measure as, on its own key at mezzo-forte.
const WANT: [Want; presets::COUNT] = [
    w("Sub", Some(0), (0.0, 20.0), Holds, (40.0, 200.0), (0.95, 1.0), TONE, Brighter, Mono),
    w("Reese", Some(0), (0.0, 30.0), Holds, (100.0, 800.0), BASS, TONE, Brighter, Mono),
    w("Growl", Some(0), (0.0, 30.0), Holds, (150.0, 2500.0), ANY, (0.0, 0.25), Brighter, Mono),
    w("Comb growl", Some(0), (60.0, 220.0), Holds, (2500.0, 7000.0), ANY, (0.0, 0.25), Timbre, Mono),
    w("Synth bass 1", Some(0), (0.0, 20.0), Holds, (80.0, 500.0), (0.7, 1.0), TONE, Brighter, Mono),
    w("Synth bass 2", Some(0), (0.0, 20.0), Holds, (150.0, 1200.0), BASS, TONE, Brighter, Mono),
    w("Acid bass", Some(0), (0.0, 20.0), Holds, (100.0, 1200.0), BASS, TONE, Brighter, Mono),
    w("FM bass", Some(0), (0.0, 20.0), Holds, (60.0, 600.0), (0.7, 1.0), TONE, Brighter, Mono),
    w("808 bass", Some(0), (0.0, 20.0), Fades(1200.0, 4000.0), (40.0, 300.0), (0.9, 1.0), TONE, Brighter, Mono),
    w("Lead", Some(0), (0.0, 20.0), Holds, (1200.0, 5000.0), (0.0, 0.2), TONE, Brighter, Mono),
    w("Choir lead", Some(0), (20.0, 150.0), Holds, (500.0, 2500.0), (0.0, 0.5), TONE, Brighter, Mono),
    w("Square lead", Some(0), (0.0, 20.0), Holds, (1000.0, 4500.0), (0.0, 0.2), TONE, Vibrato, Mono),
    w("Saw lead", Some(0), (0.0, 20.0), Holds, (1200.0, 5000.0), (0.0, 0.2), TONE, Vibrato, Mono),
    w("Calliope lead", Some(0), (5.0, 60.0), Holds, (500.0, 4000.0), (0.0, 0.2), (0.0, 0.2), Vibrato, Mono),
    w("Chiff lead", Some(0), (0.0, 20.0), Holds, (700.0, 3500.0), (0.0, 0.2), TONE, Vibrato, Mono),
    w("Charang lead", Some(0), (0.0, 20.0), Holds, (1200.0, 6000.0), (0.0, 0.6), TONE, Vibrato, Mono),
    w("Voice lead", Some(0), (10.0, 120.0), Holds, (500.0, 2500.0), (0.0, 0.2), TONE, Vibrato, Mono),
    w("Fifths lead", Some(0), (0.0, 20.0), Holds, (1200.0, 5000.0), (0.0, 0.2), TONE, Vibrato, Mono),
    w("Bass and lead", Some(0), (0.0, 20.0), Holds, (300.0, 2500.0), (0.3, 1.0), TONE, Brighter, Mono),
    w("Sync lead", Some(0), (0.0, 20.0), Holds, (1500.0, 7000.0), (0.0, 0.2), TONE, Timbre, Mono),
    w("Hoover", Some(0), (0.0, 40.0), Holds, (700.0, 4000.0), (0.0, 0.8), TONE, Darker, Mono),
    w("Pad", Some(0), (150.0, 900.0), Holds, (500.0, 2500.0), (0.0, 0.7), TONE, Brighter, Poly),
    w("Warm pad", Some(0), (150.0, 900.0), Holds, (150.0, 700.0), (0.4, 1.0), TONE, Brighter, Poly),
    w("New age pad", Some(0), (30.0, 300.0), Holds, (400.0, 2500.0), (0.0, 0.8), TONE, Brighter, Poly),
    w("Choir pad", Some(0), (100.0, 700.0), Holds, (400.0, 2000.0), (0.0, 0.8), TONE, Timbre, Poly),
    w("Bowed pad", Some(0), (200.0, 1200.0), Holds, (300.0, 2000.0), (0.0, 0.9), (0.0, 0.2), Brighter, Poly),
    w("Metallic pad", Some(0), (100.0, 800.0), Holds, (500.0, 4000.0), (0.0, 0.8), TONE, Timbre, Poly),
    w("Halo pad", Some(0), (150.0, 900.0), Holds, (400.0, 4500.0), (0.0, 0.9), (0.02, 0.4), Timbre, Poly),
    w("Sweep pad", Some(0), (100.0, 1500.0), Holds, (200.0, 2500.0), (0.0, 0.9), TONE, Brighter, Poly),
    w("Synth strings 1", Some(0), (20.0, 200.0), Holds, (800.0, 3500.0), (0.0, 0.6), TONE, Brighter, Poly),
    w("Synth strings 2", Some(0), (60.0, 500.0), Holds, (400.0, 2000.0), (0.0, 0.9), TONE, Brighter, Poly),
    w("Synth voice", Some(0), (20.0, 250.0), Holds, (300.0, 1800.0), (0.0, 0.9), TONE, Timbre, Poly),
    w("Pluck", Some(0), (0.0, 15.0), Fades(60.0, 500.0), (400.0, 3000.0), (0.0, 0.9), TONE, Brighter, Poly),
    w("Arp pluck", Some(0), (0.0, 15.0), Fades(30.0, 200.0), (500.0, 4000.0), (0.0, 0.8), TONE, Brighter, Poly),
    w("Stab", Some(0), (0.0, 15.0), Fades(60.0, 350.0), (600.0, 4000.0), (0.0, 0.7), TONE, Brighter, Poly),
    w("Polysynth", Some(0), (0.0, 20.0), Holds, (500.0, 3000.0), (0.0, 0.85), TONE, Brighter, Poly),
    w("Supersaw", Some(0), (0.0, 20.0), Holds, (1200.0, 5000.0), (0.0, 0.7), TONE, Brighter, Poly),
    w("Synth brass 1", Some(0), (5.0, 80.0), Holds, (600.0, 3000.0), (0.0, 0.7), TONE, Brighter, Poly),
    w("Synth brass 2", Some(0), (20.0, 150.0), Holds, (300.0, 1500.0), (0.0, 0.95), TONE, Brighter, Poly),
    w("Bell", Some(0), (0.0, 15.0), Fades(600.0, 3500.0), (600.0, 4000.0), (0.0, 0.2), TONE, Timbre, Poly),
    w("Synth electric piano", Some(0), (0.0, 15.0), Fades(800.0, 4000.0), (250.0, 1500.0), (0.2, 1.0), TONE, Timbre, Poly),
    w("Synth organ", Some(0), (0.0, 20.0), Holds, (200.0, 1200.0), (0.3, 1.0), TONE, Vibrato, Poly),
    w("Rain", Some(0), (0.0, 20.0), Holds, (1200.0, 6000.0), (0.0, 0.6), TONE, Darker, Poly),
    w("Soundtrack", Some(0), (300.0, 2500.0), Holds, (150.0, 2000.0), (0.2, 1.0), TONE, Brighter, Poly),
    w("Crystal", Some(0), (0.0, 15.0), Fades(200.0, 1600.0), (800.0, 6000.0), (0.0, 0.2), TONE, Timbre, Poly),
    w("Atmosphere", Some(0), (0.0, 20.0), Holds, (250.0, 1500.0), (0.2, 1.0), TONE, Brighter, Poly),
    w("Brightness", Some(0), (0.0, 20.0), Holds, (2500.0, 9000.0), (0.0, 0.2), TONE, Timbre, Poly),
    w("Goblins", Some(0), (300.0, 2500.0), Holds, (150.0, 1500.0), (0.2, 1.0), (0.0, 0.2), Brighter, Poly),
    w("Echoes", Some(0), (0.0, 20.0), Fades(1500.0, 5500.0), (300.0, 2000.0), (0.0, 0.9), TONE, Brighter, Poly),
    w("Sci-fi", Some(0), (50.0, 600.0), Holds, (500.0, 5000.0), (0.0, 0.8), (0.0, 0.2), Timbre, Poly),
    w("Noise riser", None, (1000.0, 4000.0), Swells, (1500.0, 12000.0), (0.0, 0.2), (0.5, 1.0), Timbre, Poly),
    w("Noise downlifter", None, (0.0, 60.0), Fades(1000.0, 4500.0), (1500.0, 9000.0), (0.0, 0.3), (0.5, 1.0), Timbre, Poly),
    w("White noise sweep", None, (50.0, 1500.0), Holds, (1000.0, 8000.0), (0.0, 0.2), (0.7, 1.0), Timbre, Poly),
    w("Laser zap", None, (0.0, 15.0), Fades(40.0, 300.0), (800.0, 8000.0), (0.0, 0.6), ANY, Timbre, Poly),
    w("Synth kick", None, (0.0, 15.0), Fades(80.0, 400.0), (30.0, 300.0), (0.85, 1.0), ANY, Timbre, Hit),
    w("Synth snare", None, (0.0, 10.0), Fades(40.0, 250.0), (1500.0, 9000.0), (0.0, 0.5), (0.4, 1.0), Timbre, Hit),
    w("Synth clap", None, (0.0, 20.0), Fades(60.0, 350.0), (1000.0, 5000.0), (0.0, 0.1), (0.7, 1.0), Brighter, Hit),
    w("Synth closed hat", None, (0.0, 10.0), Fades(10.0, 80.0), (7000.0, 16000.0), (0.0, 0.02), (0.6, 1.0), Darker, Hit),
    w("Synth open hat", None, (0.0, 10.0), Fades(150.0, 600.0), (7000.0, 16000.0), (0.0, 0.02), (0.6, 1.0), Darker, Hit),
    w("Synth tom", Some(-12), (0.0, 15.0), Fades(80.0, 450.0), (60.0, 800.0), (0.6, 1.0), (0.0, 0.3), Brighter, Hit),
];

/// (brighter, darker): the first has the higher mean frequency.
const BRIGHTER_THAN: [(&str, &str); 9] = [
    ("Synth bass 2", "Synth bass 1"),
    ("Acid bass", "Sub"),
    ("Synth strings 1", "Synth strings 2"),
    ("Synth brass 1", "Synth brass 2"),
    ("Pad", "Warm pad"),
    ("Brightness", "Warm pad"),
    ("Brightness", "Supersaw"),
    ("Supersaw", "Polysynth"),
    ("Synth closed hat", "Synth snare"),
];

/// (longer, shorter): the first takes longer to fade while held.
const LONGER_THAN: [(&str, &str); 5] = [("Pluck", "Arp pluck"), ("Synth open hat", "Synth closed hat"), ("Bell", "Crystal"), ("808 bass", "Synth kick"), ("Synth electric piano", "Pluck")];

/// (noisier, cleaner).
const NOISIER_THAN: [(&str, &str); 3] = [("Halo pad", "Choir pad"), ("Calliope lead", "Square lead"), ("Synth snare", "Synth tom")];

/// Short sounds whose filter closes through the note: the filter turns the phase as it passes, which
/// reads as a pitch that is not the oscillators'. Their pitch is measured with the filters off and
/// the note held at full level, so there is time to average over the beating of their detuned parts.
const PITCH_WITH_FILTERS_OFF: [&str; 3] = ["Pluck", "Arp pluck", "Stab"];

/// Seconds a preset's pitch is left to settle before it is measured (a pitch drop at the hit).
fn settle(name: &str) -> f64 {
    match name {
        "808 bass" => 0.12,
        "Synth tom" => 0.12,
        "Hoover" => 0.4,
        "Comb growl" => 0.4,
        _ => 0.05,
    }
}

struct Row {
    m: Measured,
    soft: f64,
    hard: f64,
    wheel: Measured,
    /// The highest peak (linear) and loudness over keys two octaves each way at full velocity,
    /// wheel down and up.
    worst_peak: f64,
    worst_loud: f64,
}

fn play(name: &str, key: u8, vel: f32, wheel: f32, hold: f64, tail: f64) -> [Vec<f32>; 2] {
    let mut s = Synth::preset(name).unwrap();
    ms::note(&mut s, key, vel, wheel, hold, tail)
}

fn row(want: &Want) -> Row {
    let info = presets::info(want.name).unwrap();
    let hz = want.pitch.map(|semis| ms::hz_of(info.key, semis));
    let m = ms::measure(&play(want.name, info.key, MF, 0.0, HOLD, TAIL), HOLD, hz, settle(want.name));
    let mut m = m;
    let mut wheel = ms::measure(&play(want.name, info.key, MF, 1.0, HOLD, TAIL), HOLD, hz, settle(want.name));
    if PITCH_WITH_FILTERS_OFF.contains(&want.name) {
        let off = [(p::F1_TYPE, 0.0), (p::F2_TYPE, 0.0), (p::env(0, 2), 1.0)];
        for (to, wh) in [(&mut m, 0.0), (&mut wheel, 1.0)] {
            let mut s = Synth::preset(want.name).unwrap();
            let x = ms::note_with(&mut s, &off, info.key, MF, wh, HOLD, 0.5);
            to.pitch = ms::measure(&x, HOLD, hz, settle(want.name)).pitch;
        }
    }
    let soft = ms::loudness(&play(want.name, info.key, 0.3, 0.0, HOLD, 0.5));
    let hard = ms::loudness(&play(want.name, info.key, 1.0, 0.0, HOLD, 0.5));
    let (mut worst_peak, mut worst_loud) = (0f64, f64::MIN);
    for d in [-24i32, -12, 0, 12, 24] {
        for wh in [0.0, 1.0] {
            let x = play(want.name, (info.key as i32 + d) as u8, 1.0, wh, HOLD, 0.5);
            assert!(x.iter().flatten().all(|v| v.is_finite()), "{}: not finite", want.name);
            worst_peak = worst_peak.max(ms::peak(&x));
            worst_loud = worst_loud.max(ms::loudness(&x));
        }
    }
    Row { m, soft, hard, wheel, worst_peak, worst_loud }
}

fn rows() -> Vec<Row> {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(16);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: Vec<std::sync::Mutex<Option<Row>>> = WANT.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if k >= WANT.len() {
                    break;
                }
                *out[k].lock().unwrap() = Some(row(&WANT[k]));
            });
        }
    });
    out.into_iter().map(|r| r.into_inner().unwrap().unwrap()).collect()
}

fn of<'a>(rows: &'a [Row], name: &str) -> &'a Row {
    &rows[WANT.iter().position(|w| w.name == name).unwrap_or_else(|| panic!("no preset {name} in the table"))]
}

#[test]
fn every_preset_measures_as_its_name_promises() {
    assert_eq!(WANT.iter().map(|w| w.name).collect::<Vec<_>>(), presets::NAMES, "the table has every preset, in the presets' order");
    let rows = rows();
    let mut bad: Vec<String> = vec![];
    println!("{:<18} {:>3} {:>6} {:>6} {:>7} {:>6} {:>7} {:>7} {:>5} {:>5} {:>6} {:>5} {:>6} {:>6} {:>6} {:>6}", "preset", "key", "loud", "peak", "attack", "end", "fade", "centr", "low", "noise", "cents", "vel", "wh.cen", "wh.vib", "wh.chg", "worst");
    for (want, r) in WANT.iter().zip(&rows) {
        let info = presets::info(want.name).unwrap();
        let m = &r.m;
        let mut fail = |what: String| bad.push(format!("{}: {what}", want.name));
        let cents = m.pitch.map(|p| p.0);
        let wobble = m.pitch.map(|p| p.1).unwrap_or(0.0);
        let wheel_wobble = r.wheel.pitch.map(|p| p.1).unwrap_or(0.0);
        let change = ms::band_change(&m.bands, &r.wheel.bands);
        println!(
            "{:<18} {:>3} {:>6.1} {:>6.1} {:>7.1} {:>6.1} {:>7} {:>7.0} {:>5.2} {:>5.2} {:>6} {:>5.1} {:>6.2} {:>6.1} {:>6.2} {:>6.1}",
            want.name,
            info.key,
            m.loud,
            m.peak_db,
            m.attack_ms,
            m.end_db,
            m.fade_ms.map(|f| format!("{f:.0}")).unwrap_or_else(|| "-".into()),
            m.centroid,
            m.low,
            m.noise,
            cents.map(|c| format!("{c:.1}")).unwrap_or_else(|| "-".into()),
            r.hard - r.soft,
            r.wheel.centroid / m.centroid,
            wheel_wobble,
            change,
            ms::db(r.worst_peak),
        );
        // level
        let (level, tol) = match KEPT.iter().find(|k| k.0 == want.name) {
            Some(k) => (k.1, 0.5),
            None => (LOUD - QUIETER.iter().find(|q| q.0 == want.name).map(|q| q.1).unwrap_or(0.0), LOUD_TOL),
        };
        if (m.loud - level).abs() > tol {
            fail(format!("loudness {:.1} dB, not within {tol} dB of {level} (gain {:+.1} dB would do it)", m.loud, level - m.loud));
        }
        // pitch
        match (want.pitch, m.pitch) {
            (Some(_), Some((c, _))) if c.abs() <= 5.0 => {}
            (Some(_), Some((c, _))) => fail(format!("{c:.1} cents off pitch")),
            (Some(_), None) => fail("no pitch where one is expected".into()),
            (None, _) => {}
        }
        // how it starts
        if m.attack_ms < want.attack.0 || m.attack_ms > want.attack.1 {
            fail(format!("attack {:.1} ms, not {} to {}", m.attack_ms, want.attack.0, want.attack.1));
        }
        // how it holds
        match want.shape {
            Holds if m.end_db < -12.0 || m.fade_ms.is_some() => fail(format!("does not hold: {:.1} dB at the end of a held note", m.end_db)),
            Fades(lo, hi) => match m.fade_ms {
                Some(f) if f >= lo && f <= hi => {}
                Some(f) => fail(format!("fades in {f:.0} ms, not {lo} to {hi}")),
                None => fail("does not fade while held".into()),
            },
            Swells if m.early_db > -6.0 => fail(format!("does not swell: a quarter in it is {:.1} dB against its end", m.early_db)),
            _ => {}
        }
        // tone
        if m.centroid < want.centroid.0 || m.centroid > want.centroid.1 {
            fail(format!("mean frequency {:.0} Hz, not {} to {}", m.centroid, want.centroid.0, want.centroid.1));
        }
        if m.low < want.low.0 || m.low > want.low.1 {
            fail(format!("{:.2} of its energy is under 300 Hz, not {} to {}", m.low, want.low.0, want.low.1));
        }
        if m.noise < want.noise.0 || m.noise > want.noise.1 {
            fail(format!("noise {:.2}, not {} to {}", m.noise, want.noise.0, want.noise.1));
        }
        // velocity: a hard note is louder than a soft one, by a sensible amount
        let vel = r.hard - r.soft;
        if !(1.5..=16.0).contains(&vel) {
            fail(format!("velocity 1 is {vel:.1} dB above velocity 0.3, not 1.5 to 16"));
        }
        // the mod wheel
        let ratio = r.wheel.centroid / m.centroid;
        match want.wheel {
            // a sound that fades can read duller with the filter open, because more of its dull
            // end gets through: there the energy above 1500 Hz has to grow instead
            Brighter if ratio < 1.08 && !(matches!(want.shape, Fades(..)) && r.wheel.high > 1.5 * m.high) => {
                fail(format!("the mod wheel does not brighten it (mean frequency x{ratio:.2}, energy above 1500 Hz x{:.2})", r.wheel.high / m.high.max(1e-30)))
            }
            Darker if ratio > 0.93 => fail(format!("the mod wheel does not darken it (mean frequency x{ratio:.2})")),
            Vibrato if wheel_wobble < 12.0 || wheel_wobble < wobble + 8.0 => fail(format!("the mod wheel brings no vibrato (pitch moves {wheel_wobble:.1} cents, {wobble:.1} without)")),
            Timbre if change < 0.05 => fail(format!("the mod wheel changes the tone by {change:.3} only")),
            _ => {}
        }
        if want.wheel != Vibrato && want.pitch.is_some() {
            match r.wheel.pitch {
                Some((c, _)) if c.abs() <= 5.0 => {}
                _ => fail("the mod wheel takes it off pitch".into()),
            }
        }
        // clicks: it starts from nothing, ends in nothing, and the release makes no step bigger
        // than the note had
        if m.first > 0.35 {
            fail(format!("starts with a jump: {:.2} of the peak in the first quarter millisecond", m.first));
        }
        if m.last > 1e-4 {
            fail(format!("still sounding {TAIL} s after the key is up ({:.1e})", m.last));
        }
        if m.release_step > (1.25 * m.hold_step).max(0.004) {
            fail(format!("the release steps by {:.4}, the held note by {:.4}", m.release_step, m.hold_step));
        }
        // resonance: no key or wheel position sends it over full scale or far above its level
        if r.worst_peak >= 1.0 {
            fail(format!("peaks at {:.1} dBFS on some key at full velocity", ms::db(r.worst_peak)));
        }
        if r.worst_loud > m.loud + 13.0 {
            fail(format!("some key at full velocity is {:.1} dB louder than its own key at mezzo-forte", r.worst_loud - m.loud));
        }
        // voices and glide
        let s = Synth::preset(want.name).unwrap();
        let (mono, voices, glide) = (s.param(p::MONO) >= 0.5, s.param(p::VOICES), s.param(p::GLIDE));
        match want.voices {
            Mono if !(mono && glide > 0.0) => fail("should be mono with glide".into()),
            Poly if mono || voices < 8.0 => fail("should have 8 voices or more".into()),
            Hit if mono || glide > 0.0 => fail("a hit: no glide, more than one voice".into()),
            _ => {}
        }
    }
    for (a, b) in BRIGHTER_THAN {
        let (x, y) = (of(&rows, a).m.centroid, of(&rows, b).m.centroid);
        if x <= y * 1.1 {
            bad.push(format!("{a} ({x:.0} Hz) should be brighter than {b} ({y:.0} Hz)"));
        }
    }
    for (a, b) in LONGER_THAN {
        let (x, y) = (of(&rows, a).m.fade_ms.unwrap_or(f64::MAX), of(&rows, b).m.fade_ms.unwrap_or(f64::MAX));
        if x <= y * 1.2 {
            bad.push(format!("{a} ({x:.0} ms) should take longer to fade than {b} ({y:.0} ms)"));
        }
    }
    for (a, b) in NOISIER_THAN {
        let (x, y) = (of(&rows, a).m.noise, of(&rows, b).m.noise);
        if x <= y + 0.01 {
            bad.push(format!("{a} (noise {x:.2}) should be noisier than {b} ({y:.2})"));
        }
    }
    assert!(bad.is_empty(), "{} problems:\n  {}", bad.len(), bad.join("\n  "));
}

/// The pitch of the wave's second half cycle (between its first two zero crossings), in Hz.
fn first_hz(x: &[Vec<f32>; 2]) -> f64 {
    let at: Vec<usize> = x[0].windows(2).enumerate().filter(|(_, w)| (w[0] < 0.0) != (w[1] < 0.0)).map(|(k, _)| k).take(2).collect();
    ms::SR / (2.0 * (at[1] - at[0]) as f64)
}

/// Zero crossings of the left channel in frames `from..to`, as a frequency in Hz.
fn crossings_hz(x: &[Vec<f32>; 2], from: usize, to: usize) -> f64 {
    let n = x[0][from..to].windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
    n as f64 / 2.0 / ((to - from) as f64 / ms::SR)
}

#[test]
fn the_drum_presets_sound_the_same_on_every_key() {
    for name in ["Synth kick", "Synth snare", "Synth clap", "Synth closed hat", "Synth open hat"] {
        // Each key has its own noise, and a short burst of noise is never the same twice: the
        // mean over eight keys next to each other, in bands an octave wide.
        let around = |key: u8| {
            let all: Vec<Measured> = (key..key + 8).map(|k| ms::measure(&play(name, k, MF, 0.0, 1.5, 1.0), 1.5, None, 0.0)).collect();
            let mut bands = vec![0f64; 10];
            for m in &all {
                for (b, c) in bands.iter_mut().zip(m.bands.chunks(3)) {
                    *b += c.iter().sum::<f64>() / all.len() as f64;
                }
            }
            (bands, all.iter().map(|m| m.loud).sum::<f64>() / all.len() as f64)
        };
        let (low, mid, high) = (around(30), around(56), around(92));
        for (what, other) in [("keys 30 to 37", &low), ("keys 92 to 99", &high)] {
            let change = ms::band_change(&mid.0, &other.0);
            println!("{name}: {what} against keys 56 to 63: tone {change:.3}, level {:+.2} dB", other.1 - mid.1);
            assert!(change < 0.08, "{name}: {what} differ from keys 56 to 63 in tone by {change:.3}");
            assert!((other.1 - mid.1).abs() < 0.5, "{name}: {what} are {:.1} dB, keys 56 to 63 {:.1} dB", other.1, mid.1);
        }
    }
    // the tom is the one drum that follows the key
    let tom = |key: u8| ms::measure(&play("Synth tom", key, MF, 0.0, 1.5, 1.0), 1.5, None, 0.0).centroid;
    assert!(tom(67) > 1.3 * tom(55), "Synth tom: a higher key is a higher tom");
}

#[test]
fn the_kick_and_the_808_bass_drop_in_pitch_at_the_hit() {
    // the kick: from a click far above to about 49 Hz
    let x = play("Synth kick", 60, MF, 0.0, 1.0, 0.5);
    let (early, late) = (first_hz(&x), crossings_hz(&x, 4800, 14400));
    assert!((42.0..=58.0).contains(&late), "Synth kick: {late:.0} Hz from 100 ms on, not about 49");
    assert!(early > 3.0 * late, "Synth kick: starts at {early:.0} Hz, settles at {late:.0} Hz");
    // the 808 bass: a short drop into the note
    let x = play("808 bass", 36, MF, 0.0, 1.0, 0.5);
    let (early, late) = (first_hz(&x), crossings_hz(&x, 9600, 38400));
    assert!((late - ms::hz_of(36, 0)).abs() < 2.0, "808 bass: {late:.1} Hz once settled");
    assert!(early > 1.15 * late, "808 bass: starts at {early:.0} Hz, settles at {late:.0} Hz");
}

#[test]
fn the_clap_is_a_few_bursts_and_then_a_tail() {
    let x = play("Synth clap", 60, MF, 0.0, 1.0, 0.5);
    // the level in 3 ms windows every half millisecond
    let e = ms::envelope(&x, 144, 24);
    let top = e.iter().fold(0f64, |m, v| m.max(*v));
    // a burst: the level comes up through 0.6 of the top after it was under 0.3 of it
    let (mut bursts, mut down, mut last) = (0, true, 0);
    for (k, v) in e.iter().enumerate() {
        if down && *v > 0.6 * top {
            bursts += 1;
            down = false;
            last = k;
        } else if !down && *v < 0.3 * top {
            down = true;
        }
    }
    let line: Vec<String> = e.iter().step_by(4).take(60).map(|v| format!("{:.0}", ms::db(*v / top))).collect();
    println!("Synth clap, dB every 2 ms: {}", line.join(" "));
    assert!((3..=5).contains(&bursts), "Synth clap: {bursts} bursts, not 3 to 5");
    let last_ms = last as f64 * 0.5;
    assert!((15.0..=60.0).contains(&last_ms), "Synth clap: the last burst starts {last_ms:.0} ms in, not 15 to 60");
    // the tail after the last burst rings on: 40 ms later it is still above a tenth of the top
    assert!(e[last + 80] > 0.1 * top, "Synth clap: no tail after the last burst");
}
