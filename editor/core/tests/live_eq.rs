//! The multi-band `eq` effect in a song's `fx` list (docs/dsp.md, `eq`; docs/model.md, "eq"):
//! a song with only the old single-band strings renders to the same bits as before the bands
//! existed, an 8-band eq plays live as offline to the frame, and the band values can be automated.
//! The input is the song's noise hat at -22 dBFS and nothing is played aloud.
//!
//! Run: cargo test --release -p music-editor-core --test live_eq

mod common;
use common::live::*;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

/// 4 bars at 120 bpm: the noise hat looped over bars 1 to 3 on one track with `fx`, and `lanes`
/// (automation tables) on it.
fn song(fx: &str, lanes: &str) -> String {
    format!(
        r#"[song]
name = "eq_bands"
bpm = 120.0
key = "C minor"
bars = 4

[samples.h]
from = "hat.wav"

[[tracks]]
name = "a"
volume_db = -12.0
fx = [{fx}]

[[clips]]
track = "a"
bars = [1, 3]
sample = "h"
loop = true
{lanes}"#
    )
}

fn lane(fx: usize, param: &str, points: &str) -> String {
    format!("\n[[automation]]\ntrack = \"a\"\nparam = \"{param}\"\nfx = {fx}\npoints = [{points}]\n")
}

/// FNV-1a over the bits of every sample, both channels.
fn hash(a: &[Vec<f32>; 2]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for ch in a {
        for v in ch {
            for b in v.to_bits().to_le_bytes() {
                h = (h ^ b as u64).wrapping_mul(0x100000001b3);
            }
        }
    }
    h
}

fn offline(text: &str, master: bool) -> [Vec<f32>; 2] {
    let rig = Rig::new("eq_off", text);
    let song = rig.song(text);
    let mut ed = rig.editor();
    render(&song, &mut ed, master).audio
}

/// Live against offline to the frame; returns the offline render.
fn check(tag: &str, fx: &str, lanes: &str) -> [Vec<f32>; 2] {
    let text = song(fx, lanes);
    let mut rig = Rig::new(tag, &text);
    rig.ready(1);
    let parsed = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&parsed, &mut ed, true);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("{tag}: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 5 * 48000, "{tag}: only {n} frames compared");
    assert_eq!(worst, 0.0, "{tag}: live and offline differ from frame {first:?}");
    assert!(rms(&r.audio[0][48000..5 * 48000]) > 1e-4, "{tag}: the output is silent");
    r.audio
}

/// The level of the difference between two renders, in dB of the second one's level.
fn diff_db(a: &[Vec<f32>; 2], b: &[Vec<f32>; 2]) -> f64 {
    let (from, to) = (48000, 5 * 48000);
    let d: Vec<f32> = (from..to).map(|i| a[0][i] - b[0][i]).collect();
    20.0 * (rms(&d) / rms(&b[0][from..to])).max(1e-12).log10()
}

/// Every form the single-band `eq` strings take in songs written before the bands existed.
const OLD: &str = concat!(
    "\"eq lowcut 120Hz\", \"eq bell 400Hz -3dB q=2\", \"eq lowshelf 200Hz 2dB\", \"eq highshelf 6kHz -4dB q=1\", ",
    "\"eq highcut 9kHz slope=12\", \"eq lowcut 60Hz slope=48 bypass\", \"eq bell 2kHz 3dB q=0.5\", \"eq\""
);

#[test]
fn a_song_with_only_old_eq_strings_renders_to_the_same_bits() {
    // The premaster and the mastered render of OLD, with and without an automated frequency and
    // gain. The hat loops, so the engine's loop seam smoothing (`engine::clip::LOOP_SEAM_S`)
    // changes the bits, as do the matched eq filters and the master's hold and 8x clipper.
    let lanes = lane(1, "freq", "[1.0, 60.0], [3.0, 400.0]") + &lane(2, "gain", "[1.0, -3.0], [3.0, 0.0]");
    let got = [
        hash(&offline(&song(OLD, ""), false)),
        hash(&offline(&song(OLD, ""), true)),
        hash(&offline(&song(OLD, &lanes), false)),
        hash(&offline(&song(OLD, &lanes), true)),
    ];
    println!("old eq hashes: {got:016x?}");
    assert_eq!(got, GOLDEN, "an old eq song renders differently");
}

// Taken again when the eq's filters became the matched ones (`dsp::biquad::matched`) and the
// master changed (the limiter holds its gain 20 ms before the release, the bus clipper runs at
// 8x), both on purpose.
const GOLDEN: [u64; 4] = [0x6a182d09541e0f9a, 0x0d6d1781fd4cc734, 0x7bacb5124ea035b6, 0x30c8fa8410325e8f];

/// Eight bands of every type, with two switched off.
const EIGHT: &str = concat!(
    "\"eq lowcut 60Hz slope=48 b2_on=1 b2_mode=lowshelf b2_freq=120Hz b2_gain=3dB b3_on=1 b3_freq=300Hz b3_gain=-6dB b3_q=2 ",
    "b4_on=1 b4_mode=notch b4_freq=800Hz b4_q=6 b5_on=1 b5_freq=2kHz b5_gain=3dB b5_q=0.8 b6_mode=bell b6_freq=3500Hz b6_gain=-24dB ",
    "b7_on=1 b7_mode=highshelf b7_freq=7kHz b7_gain=-4dB b8_on=1 b8_mode=highcut b8_freq=14kHz b8_slope=12\""
);

#[test]
fn eight_bands_play_live_as_offline_and_change_the_sound() {
    let r = check("eq_eight", EIGHT, "");
    let dry = offline(&song("", ""), true);
    let db = diff_db(&r, &dry);
    println!("eight bands: difference to the dry render {db:.1} dB");
    assert!(db > -20.0, "the eq changed the sound by only {db} dB");
}

#[test]
fn each_band_changes_the_sound_and_a_band_that_is_off_does_not() {
    let flat = offline(&song("\"eq\"", ""), false);
    for (name, fx) in [
        ("b2 bell", "\"eq b2_on=1 b2_mode=bell b2_freq=400Hz b2_gain=-12dB b2_q=1\""),
        ("b3 low shelf", "\"eq b3_on=1 b3_mode=lowshelf b3_freq=600Hz b3_gain=-12dB\""),
        ("b4 high shelf", "\"eq b4_on=1 b4_mode=highshelf b4_freq=2kHz b4_gain=-12dB\""),
        ("b5 low cut", "\"eq b5_on=1 b5_mode=lowcut b5_freq=2kHz b5_slope=24\""),
        ("b6 high cut", "\"eq b6_on=1 b6_mode=highcut b6_freq=1kHz b6_slope=24\""),
        ("b7 notch", "\"eq b7_on=1 b7_mode=notch b7_freq=3kHz b7_q=0.5\""),
        ("b8 bell", "\"eq b8_on=1 b8_mode=bell b8_freq=9kHz b8_gain=-12dB\""),
    ] {
        let a = offline(&song(fx, ""), false);
        let db = diff_db(&a, &flat);
        println!("{name}: {db:.1} dB against a flat eq");
        assert!(db > -30.0, "{name}: no change in the sound ({db} dB)");
        // the same band set but not switched on is the flat eq to the bit
        let off = fx.replace("_on=1", "_on=0");
        assert_eq!(hash(&offline(&song(&off, ""), false)), hash(&flat), "{name}: a band that is off changed the sound");
    }
}

#[test]
fn band_values_automate_live_and_offline() {
    // frequency, gain and Q of bands 2 and 3, and the on switch of band 4, move over the song
    let fx = concat!(
        "\"eq b2_on=1 b2_mode=bell b2_freq=300Hz b2_gain=-9dB b2_q=1 b3_on=1 b3_mode=highshelf b3_freq=3kHz b3_gain=-6dB ",
        "b4_mode=bell b4_freq=1kHz b4_gain=-12dB b4_q=2\""
    );
    let lanes = lane(1, "b2_freq", "[1.0, 100.0], [3.0, 4000.0]")
        + &lane(1, "b2_q", "[1.0, 0.3], [3.0, 8.0]")
        + &lane(1, "b3_gain", "[1.0, -24.0], [3.0, 3.0]")
        + &lane(1, "b4_on", "[1.0, 0.0], [2.0, 0.0], [2.5, 1.0]");
    let r = check("eq_automated", fx, &lanes);
    let still = offline(&song(fx, ""), true);
    let db = diff_db(&r, &still);
    println!("automated bands: difference to the same eq with no automation {db:.1} dB");
    assert!(db > -30.0, "the automation changed the sound by only {db} dB");
}
