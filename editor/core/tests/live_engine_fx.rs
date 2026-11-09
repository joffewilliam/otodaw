//! The engine's own effects in a song's `fx` list (limiter, flanger, phaser, pitch with formant),
//! live and offline: the live player nulls against the offline render to the frame, the effect
//! changes the sound, and an automated value (an automation lane on the effect) plays the same
//! live and offline. The input is a steady -20 dBFS tone and nothing is played aloud.
//!
//! Run: cargo test -p music-editor-core --test live_engine_fx

mod common;
use common::live::*;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

/// 4 bars at 120 bpm: the -20 dBFS tone looped over bars 1 to 3 on one track with `fx`, and
/// `lanes` (automation tables) on it.
fn song(fx: &str, lanes: &str) -> String {
    format!(
        r#"[song]
name = "engine_fx"
bpm = 120.0
key = "C minor"
bars = 4

[samples.t]
from = "tone.wav"

[[tracks]]
name = "a"
fx = [{fx}]

[[clips]]
track = "a"
bars = [1, 3]
sample = "t"
loop = true
{lanes}"#
    )
}

fn lane(fx: usize, param: &str, points: &str) -> String {
    format!("\n[[automation]]\ntrack = \"a\"\nparam = \"{param}\"\nfx = {fx}\npoints = [{points}]\n")
}

/// Render offline with the master stage; returns the audio.
fn offline(rig: &Rig, text: &str) -> [Vec<f32>; 2] {
    let song = rig.song(text);
    let mut ed = rig.editor();
    render(&song, &mut ed, true).audio
}

/// Live against offline to the frame; returns the level of the difference between the offline
/// render and the dry render (the same song with no effects), in dB of the dry level (-240 when
/// they are the same to the bit).
fn check(tag: &str, fx: &str, lanes: &str) -> f64 {
    check_text(tag, &song(fx, lanes), &song("", ""))
}

/// `check` for a whole song text, with `dry_text` the same song with no effects.
fn check_text(tag: &str, text: &str, dry_text: &str) -> f64 {
    let text = text.to_string();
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
    // the render is not silence (the master stage brings the -20 dBFS input up to the song's
    // loudness target, so the level is not checked against the input's)
    let dry = offline(&rig, dry_text);
    let from = 48000;
    let to = 5 * 48000;
    let level = rms(&r.audio[0][from..to]);
    assert!(level > 1e-4, "{tag}: the output is silent ({level:e})");
    let diff: Vec<f32> = (from..to).map(|i| r.audio[0][i] - dry[0][i]).collect();
    let db = 20.0 * (rms(&diff) / rms(&dry[0][from..to])).max(1e-12).log10();
    println!("{tag}: difference to the dry render {db:.1} dB");
    db
}

#[test]
fn limiter_nulls_live_and_holds_its_ceiling() {
    // +12 dB on the -20 dBFS tone into a -14 dBFS ceiling. A steady tone through a limiter is a
    // steady gain, which the master's loudness gain takes back out, so the limiter's own work is
    // measured before the master.
    check("efx_limiter", "\"limiter gain=12dB ceiling=-14dB\"", "");
    let text = song("\"limiter gain=12dB ceiling=-14dB\"", "");
    let rig = Rig::new("efx_limiter_peak", &text);
    let premaster = |t: &str| render(&rig.song(t), &mut rig.editor(), false).audio;
    let a = premaster(&text);
    let dry = premaster(&song("", ""));
    let db = |x: &[Vec<f32>; 2]| 20.0 * rms(&x[0][48000..5 * 48000]).log10();
    let peak = a[0].iter().chain(a[1].iter()).fold(0f32, |m, v| m.max(v.abs()));
    println!("limiter: {:.2} dB rms against {:.2} dry, peak {:.2} dBFS", db(&a), db(&dry), 20.0 * peak.log10());
    // the tone's -20 dBFS peak, raised 12 dB, is held at the ceiling: 6 dB up, not 12
    assert!((db(&a) - db(&dry) - 6.0).abs() < 0.3, "the limiter raised the level by {:.2} dB", db(&a) - db(&dry));
    // the true peak is held under the ceiling, so the sample peak is too
    assert!(peak <= 10f32.powf(-14.0 / 20.0), "the peak {peak} is over the ceiling");
}

#[test]
fn flanger_nulls_live_and_offline() {
    let db = check("efx_flanger", "\"flanger rate=0.5Hz feedback=-40% mix=50%\"", "");
    assert!(db > -30.0, "the flanger changed the sound by {db} dB");
}

#[test]
fn phaser_nulls_live_and_offline() {
    let db = check("efx_phaser", "\"phaser stages=6 center=500Hz mix=100%\"", "");
    assert!(db > -30.0, "the phaser changed the sound by {db} dB");
}

#[test]
fn pitch_with_formant_nulls_live_and_offline() {
    // the engine shifter is block-size independent, so the 7 callback sizes see the same sound
    let db = check("efx_pitch", "\"pitch 5 formant=-3 formant_comp=on formant_base=110\"", "");
    assert!(db > -20.0, "the pitch shift changed the sound by {db} dB");
}

#[test]
fn automated_values_play_the_same_live_and_offline() {
    // the effects' automatable values move: pitch semitones, flanger depth, phaser centre, limiter gain
    let lanes = lane(1, "semitones", "[1.0, 0.0], [3.0, 7.0]")
        + &lane(2, "depth", "[1.0, 0.2], [3.0, 1.0]")
        + &lane(3, "center", "[1.0, 300.0], [3.0, 4000.0]")
        + &lane(4, "gain", "[1.0, 0.0], [3.0, 12.0]");
    let fx = "\"pitch 0\", \"flanger\", \"phaser mix=100%\", \"limiter ceiling=-12dB\"";
    let db = check("efx_automated", fx, &lanes);
    assert!(db > -30.0, "the chain changed the sound by {db} dB");
}

#[test]
fn a_bypassed_engine_effect_is_the_dry_sound_live_and_offline() {
    // each built-in effect with a trailing `bypass` builds, plays live as offline, and passes the
    // audio by unchanged (with none of its latency): the render is the dry render to the bit
    let fx = concat!(
        "\"pitch 7 bypass\", \"flanger bypass\", \"phaser bypass\", \"limiter gain=12dB bypass\", ",
        "\"eq lowcut 400Hz bypass\", \"sat 9dB bypass\", \"comp threshold=-40dB lookahead=5ms bypass\""
    );
    // live = offline to the frame
    check("efx_bypass", fx, "");
    // offline = dry to the bit
    let text = song(fx, "");
    let rig = Rig::new("efx_bypass_full", &text);
    let a = offline(&rig, &text);
    let dry = offline(&rig, &song("", ""));
    assert_eq!(a[0].len(), dry[0].len());
    assert!(a[0] == dry[0] && a[1] == dry[1], "the bypassed chain is not the dry render");
}

#[test]
fn plate_nulls_live_and_offline_with_automated_values() {
    // the tone is steady, so the reverb changes the sound little in level; the wet part still shows
    // as a difference to the dry render
    let lanes = lane(1, "wet", "[1.0, 0.1], [3.0, 0.9]") + &lane(1, "decay", "[1.0, 0.3], [3.0, 0.8]") + &lane(1, "damping", "[1.0, 0.0], [3.0, 1.0]");
    let db = check("efx_plate", "\"plate decay=60% wet=50%\"", &lanes);
    assert!(db > -40.0, "the plate reverb changed the sound by {db} dB");
}

#[test]
fn convolution_nulls_live_and_offline_with_automated_wet() {
    // a made impulse response, then the song's own sample as the impulse response
    let lanes = lane(1, "wet", "[1.0, 0.1], [3.0, 1.0]");
    let db = check("efx_conv", "\"convolution ir=hall wet=40%\"", &lanes);
    assert!(db > -40.0, "the convolution reverb changed the sound by {db} dB");
    let db = check("efx_conv_sample", "\"convolution sample=t wet=60% predelay=20ms\"", "");
    assert!(db > -40.0, "the convolution reverb with the song's sample changed the sound by {db} dB");
}

/// The vocoder track `a` (a hat as the carrier) takes track `k` (the lead) as its modulator through
/// the side-chain. `k` is a little quieter in the mix, and the vocoder still hears it at full level (the key is pre-fader).
fn vocoder_song(fx: &str, lanes: &str) -> String {
    format!(
        r#"[song]
name = "engine_fx_vocoder"
bpm = 120.0
key = "C minor"
bars = 4

[samples.h]
from = "hat.wav"

[samples.l]
from = "lead.wav"

[[tracks]]
name = "k"
volume_db = -12.0

[[tracks]]
name = "a"
fx = [{fx}]
sidechain = {{ from = "k", depth_db = 0.0 }}

[[clips]]
track = "k"
bars = [1, 3]
sample = "l"
loop = true

[[clips]]
track = "a"
bars = [1, 3]
sample = "h"
loop = true
{lanes}"#
    )
}

#[test]
fn vocoder_takes_the_side_chain_track_as_modulator_live_and_offline() {
    let lanes = lane(1, "gain", "[1.0, 12.0], [3.0, 24.0]");
    let text = vocoder_song("\"vocoder bands=20\"", &lanes);
    let mut rig = Rig::new("efx_vocoder", &text);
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
    println!("vocoder: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 5 * 48000, "only {n} frames compared");
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
    let level = rms(&r.audio[0][48000..5 * 48000]);
    assert!(level > 1e-4, "the output is silent ({level:e})");
    // the modulator matters: with the key track silent the vocoder track is silent, and with a
    // different key track the sound differs
    let quiet = vocoder_song("\"vocoder bands=20\"", &lanes).replace("sample = \"l\"", "sample = \"h\"");
    let q = render(&rig.song(&quiet), &mut rig.editor(), true).audio;
    let diff: Vec<f32> = (48000..5 * 48000).map(|i| q[0][i] - r.audio[0][i]).collect();
    assert!(rms(&diff) > 0.05 * level, "another modulator gave the same sound");
    // the key is the side-chain track: no side-chain, the track is its own modulator (a different sound again)
    let own = vocoder_song("\"vocoder bands=20\"", &lanes).replace("sidechain = { from = \"k\", depth_db = 0.0 }\n", "");
    let o = render(&rig.song(&own), &mut rig.editor(), true).audio;
    let diff: Vec<f32> = (48000..5 * 48000).map(|i| o[0][i] - r.audio[0][i]).collect();
    assert!(rms(&diff) > 0.05 * level, "the side-chain made no difference");
}

#[test]
fn spectrum_passes_the_sound_unchanged_live_and_offline() {
    let lanes = lane(1, "floor", "[1.0, -100.0], [3.0, -60.0]");
    let db = check("efx_spectrum", "\"spectrum fall=200ms\"", &lanes);
    assert!(db < -120.0, "the analyser changed the sound ({db} dB against the dry render)");
}

#[test]
fn the_live_analyser_publishes_the_bands_of_the_playing_sound() {
    // the tone is 220 Hz: the loudest band is the one that holds 220 Hz, and the page reads it by the
    // track and the place of the effect in the chain (the `spectrum` command)
    // its own track name: the tap registry is shared by the tests of this file, which run together
    let text = song("\"spectrum\"", "").replace("name = \"a\"", "name = \"scope\"").replace("track = \"a\"", "track = \"scope\"");
    let mut rig = Rig::new("efx_spectrum_tap", &text);
    rig.ready(1);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let _ = rig.run(48000, SIZES);
    let (bands, count) = songrender::taps::read("scope", 1).expect("the analyser has no tap");
    assert_eq!(bands.len(), 64);
    assert!(count > 10, "only {count} updates");
    let top = (0..64).fold(0, |m, i| if bands[i] > bands[m] { i } else { m });
    let (lo, hi) = (20.0 * 1000f64.powf(top as f64 / 64.0), 20.0 * 1000f64.powf((top + 1) as f64 / 64.0));
    println!("loudest band {top}: {lo:.0} to {hi:.0} Hz at {:.1} dB", bands[top]);
    assert!(lo <= 220.0 * 1.06 && hi >= 220.0 / 1.06, "the loudest band is {lo} to {hi} Hz");
    // 0.1 amplitude: -20 dB; the master stage may add gain, so only the order of size is checked
    assert!(bands[top] > -40.0 && bands[top] < 10.0, "{} dB", bands[top]);
    assert!(songrender::taps::read("scope", 2).is_none() && songrender::taps::read("nope", 1).is_none());
}

#[test]
fn a_very_quiet_key_track_plays_live_as_offline_at_the_master_gain_limit() {
    // The key track is at -60 dB. The vocoder follows the key's level (the key is pre-fader, so the
    // fader does not matter), the output is far under the song's loudness target, and the master
    // would need about +39.6 dB. The search stops at the limit the live player uses, and the two
    // are the same: before the limit the offline render went over it and differed by 0.717.
    let lanes = lane(1, "gain", "[1.0, 12.0], [3.0, 24.0]");
    let text = vocoder_song("\"vocoder bands=20\"", &lanes).replace("volume_db = -12.0", "volume_db = -60.0");
    let mut rig = Rig::new("efx_vocoder_quiet", &text);
    rig.ready(1);
    let parsed = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&parsed, &mut ed, true);
    let mp = r.master_params.expect("the master has parameters");
    println!("offline master gain {:.1} dB, ceiling {:.2} dB, out {:.1} LUFS", mp.gain_db, mp.ceiling_db, r.lufs);
    assert_eq!(mp.gain_db, engine::loudness::MASTER_GAIN_MAX_DB, "the master gain is {:.1} dB, not the limit", mp.gain_db);
    assert!(r.lufs < r.master.as_ref().unwrap().target_lufs - 0.2, "the song reached its target, so it did not need the limit");
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("against the offline master: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
    assert!(rms(&r.premaster[0][48000..5 * 48000]) > 1e-9, "the premaster is silent");
}


/// The song with a step to 90 BPM at bar 2 and a ramp to 160 BPM at bar 4.
fn with_ramp(text: &str) -> String {
    text.replacen("bars = 4
", "bars = 4

[[tempo]]
bar = 2
bpm = 90.0

[[tempo]]
bar = 4
bpm = 160.0
ramp = true
", 1)
}

#[test]
fn tremolo_and_autopan_null_live_and_offline_on_a_tempo_ramp_with_automation() {
    // synced to the song position, across a step and a ramp; depth, note and rate move by lane
    let lanes = lane(1, "depth", "[1.0, 0.2], [3.0, 1.0]") + &lane(1, "rate", "[1.0, 2.0], [3.0, 9.0]") + &lane(2, "depth", "[1.0, 0.3], [3.0, 1.0]");
    let fx = "\"tremolo sync=on note=1/8 shape=triangle phase=40\", \"autopan sync=on note=1/4 shape=square\"";
    let db = check_text("efx_tremolo", &with_ramp(&song(fx, &lanes)), &with_ramp(&song("", "")));
    assert!(db > -30.0, "tremolo and autopan changed the sound by {db} dB");
    let db = check("efx_tremolo_free", "\"tremolo rate=5Hz depth=70%\", \"autopan rate=1.5Hz\"", "");
    assert!(db > -30.0, "{db}");
}

#[test]
fn midside_and_tape_null_live_and_offline_with_automation() {
    let lanes = lane(1, "mid", "[1.0, 0.0], [3.0, -12.0]") + &lane(1, "width", "[1.0, 1.0], [3.0, 0.0]") + &lane(2, "drive", "[1.0, 0.0], [3.0, 24.0]") + &lane(2, "wow", "[1.0, 0.0], [3.0, 1.0]");
    let fx = "\"midside side=3dB\", \"tape rolloff=6kHz bump=4dB\"";
    // the tape's latency is reported to the graph: live and offline line up to the frame
    let db = check("efx_midside_tape", fx, &lanes);
    assert!(db > -40.0, "midside and tape changed the sound by {db} dB");
}

#[test]
fn stepgate_nulls_live_and_offline_on_a_tempo_ramp() {
    let fx = "\"stepgate pattern=x-xx--x- note=1/8 level=-18dB\"";
    let lanes = lane(1, "level", "[1.0, -40.0], [3.0, -6.0]") + &lane(1, "release", "[1.0, 5.0], [3.0, 60.0]");
    let db = check_text("efx_stepgate", &with_ramp(&song(fx, &lanes)), &with_ramp(&song("", "")));
    assert!(db > -30.0, "the step gate changed the sound by {db} dB");
}

#[test]
fn stepgate_stays_in_time_after_a_seek_live() {
    // playing from the middle of the song gives the offline render from there on, to the bit,
    // once the gain has settled
    let text = song("\"stepgate pattern=x-xx--x- note=1/8 attack=0.5ms release=2ms\"", "");
    let mut rig = Rig::new("efx_stepgate_seek", &text);
    rig.ready(1);
    let parsed = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&parsed, &mut ed, true);
    // bar 2, beat 3.3 at 120 BPM
    let start = ((1.0 * 4.0 + 2.3) * 0.5 * 48000.0) as i64;
    rig.player.set_loop(0, 0);
    rig.player.seek(start as u64);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(3 * 48000 + lat, SIZES);
    let tail: Vec<Vec<f32>> = r.audio.iter().map(|c| c[start as usize..].to_vec()).collect();
    let skip = 4800;
    let live = &out[2 * skip..];
    let shifted = [tail[0][skip..].to_vec(), tail[1][skip..].to_vec()];
    let (worst, first, n) = compare(live, lat, &shifted);
    println!("step gate after a seek: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert!(n > 2 * 48000);
    assert_eq!(worst, 0.0, "the gate is out of time after the seek from frame {first:?}");
}

#[test]
fn multiband_nulls_live_and_offline_with_automated_band_values() {
    let lanes = lane(1, "b1_makeup", "[1.0, 0.0], [3.0, 6.0]") + &lane(1, "b2_threshold", "[1.0, -40.0], [3.0, -10.0]") + &lane(1, "cross1", "[1.0, 200.0], [3.0, 2000.0]");
    let db = check("efx_multiband", "\"multiband bands=4 b1_threshold=-50dB b2_ratio=8\"", &lanes);
    assert!(db > -40.0, "the multiband changed the sound by {db} dB");
}

#[test]
fn splitter_nulls_live_and_offline_with_automated_band_values() {
    let lanes = lane(1, "b1_level", "[1.0, 0.0], [3.0, -24.0]") + &lane(1, "cross1", "[1.0, 200.0], [3.0, 2000.0]") + &lane(1, "b2_mute", "[2.0, 0.0], [2.0, 1.0], [3.0, 1.0]");
    let db = check("efx_splitter", "\"splitter bands=3\"", &lanes);
    assert!(db > -40.0, "the splitter changed the sound by {db} dB");
}

#[test]
fn pitchfix_nulls_live_and_offline_with_automated_values() {
    let lanes = lane(1, "strength", "[1.0, 0.0], [3.0, 1.0]") + &lane(1, "speed", "[1.0, 0.0], [3.0, 200.0]");
    // the tone is 220 Hz, an A: B major has no A, so the pull is a real semitone
    let db = check("efx_pitchfix", "\"pitchfix root=B scale=major\"", &lanes);
    assert!(db > -40.0, "the pitch fix changed the sound by {db} dB");
}

/// The strongest period of `x` between 150 and 400 Hz, as a frequency, from the autocorrelation.
fn pitch(x: &[f32]) -> f64 {
    let (lo, hi) = (48000 / 400, 48000 / 150);
    let n = x.len() - hi - 1;
    let corr = |l: usize| (0..n).map(|i| (x[i] * x[i + l]) as f64).sum::<f64>();
    let scores: Vec<f64> = (lo..=hi).map(corr).collect();
    let peak = scores.iter().cloned().fold(f64::MIN, f64::max);
    // the first lag near the top, so a multiple of the period does not win
    let k = (1..scores.len() - 1).find(|&k| scores[k] > 0.97 * peak && scores[k] >= scores[k - 1] && scores[k] >= scores[k + 1]).unwrap();
    let (a, b, c) = (scores[k - 1], scores[k], scores[k + 1]);
    48000.0 / ((lo + k) as f64 + 0.5 * (a - c) / (a - 2.0 * b + c))
}

/// A take as the app adds one, a sample on a track, plays through `pitchfix` in the offline render
/// and in the live player alike: a voice-like tone 40 cents sharp of A comes out on A.
#[test]
fn a_take_plays_through_pitchfix_on_the_note_live_and_offline() {
    let song = |fx: &str| {
        format!("[song]\nname = \"tune\"\nbpm = 120.0\nkey = \"A minor\"\nbars = 4\n\n[samples.take]\nfrom = \"take.wav\"\n\n[[tracks]]\nname = \"vocals\"\nfx = [{fx}]\n\n[[clips]]\ntrack = \"vocals\"\nbars = [1, 4]\nsample = \"take\"\n")
    };
    let text = song("\"pitchfix root=A scale=minor speed=20ms\"");
    let dry_text = song("");
    let sharp = 220.0 * 2f64.powf(40.0 / 1200.0);
    let wave: Vec<f32> = (0..8 * 48000).map(|i| (1..=8).map(|k| (std::f64::consts::TAU * sharp * k as f64 * i as f64 / 48000.0).sin() / k as f64).sum::<f64>() as f32 * 0.1).collect();
    // an empty song first: the player reads the take's file when the song names it
    let mut rig = Rig::new("pitchfix_take", "[song]\nname = \"tune\"\nbpm = 120.0\nkey = \"A minor\"\nbars = 4\n");
    songrender::samples::write_wav(&rig.dir.join("take.wav"), [&wave, &wave], 32).unwrap();
    rig.change(&text);
    rig.ready(rig.version);
    let parsed = rig.song(&text);
    let mut ed = rig.editor();
    let offline_mix = render(&parsed, &mut ed, true);
    let dry_mix = offline(&rig, &dry_text);
    let window = 2 * 48000..3 * 48000;
    let (dry_hz, fixed_hz) = (pitch(&dry_mix[0][window.clone()]), pitch(&offline_mix.audio[0][window.clone()]));    let cents = |hz: f64| 1200.0 * (hz / 220.0).log2();
    println!("dry {dry_hz:.2} Hz ({:.1} c), through pitchfix {fixed_hz:.2} Hz ({:.1} c)", cents(dry_hz), cents(fixed_hz));
    assert!((cents(dry_hz) - 40.0).abs() < 3.0, "the take is not {sharp} Hz: {dry_hz}");
    assert!(cents(fixed_hz).abs() < 5.0, "pitchfix left it at {fixed_hz} Hz");
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(offline_mix.audio[0].len() + lat, SIZES);
    // Pitch, not a null: the player keeps the master level it found when the song opened, and a
    // take arrives after that. `pitchfix_nulls_live_and_offline_with_automated_values` has the null.
    let live: Vec<f32> = out.iter().step_by(2).skip(lat).cloned().collect();
    let live_hz = pitch(&live[window.clone()]);
    println!("live {live_hz:.2} Hz ({:.1} c)", cents(live_hz));
    assert!(cents(live_hz).abs() < 5.0, "live playback left it at {live_hz} Hz");
    assert!(rms(&live[window]) > 0.01, "the take is silent live");
}
