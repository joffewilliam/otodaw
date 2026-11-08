//! Built-in instruments on song tracks (docs/instruments.md, "In songs"): the synth with a
//! preset, the drum sampler and the sampler each play a note clip in the offline render, and the
//! live player's output nulls against it. Played 30 dB down, so test audio stays at -20 dBFS or
//! below.
//!
//! Run: cargo test -p music-editor-core --test live_builtin

mod common;
use common::live::*;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

fn song(inst: &str, extra: &str) -> String {
    format!(
        r#"[song]
name = "live"
bpm = 120.0
key = "C minor"
bars = 4

[samples.k]
from = "kick.wav"

[samples.h]
from = "hat.wav"

[samples.l]
from = "lead.wav"

[plugins.i1]
name = "{inst}"
{extra}
[[tracks]]
name = "keys"
volume_db = -6.0
instrument = "i1"

[[clips]]
track = "keys"
bars = [1, 2]
sample = ""
notes = "1 3 5 - | 1 . 4 7"
octave = 3
"#
    )
}

/// Render offline, play live, null the two; the offline left channel comes back.
fn check(tag: &str, text: &str) -> Vec<f32> {
    let mut rig = Rig::new(tag, text);
    rig.ready(1);
    let sg = rig.song(text);
    let mut ed = rig.editor();
    let r = render(&sg, &mut ed, true);
    let notes = songrender::plugins::take_notes();
    assert!(notes.is_empty(), "{tag}: {notes:?}");
    // the note clip sounds: bars 1-2 loud, bars 3-4 nearly silent once the tails end
    let bar = (2.0 * SR) as usize;
    let a: Vec<f32> = r.audio[0][..2 * bar].to_vec();
    assert!(rms(&a) > 1e-3, "{tag}: the instrument plays (rms {})", rms(&a));
    assert!(r.audio[0].iter().chain(&r.audio[1]).all(|v| v.is_finite()));
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak > 1e-4, "{tag}: the live player plays it");
    assert!(peak <= 0.1, "{tag}: test audio stays at -20 dBFS or below: peak {peak}");
    let g = 10f32.powf(-30.0 / 20.0);
    let want = [r.audio[0].iter().map(|v| v * g).collect::<Vec<f32>>(), r.audio[1].iter().map(|v| v * g).collect::<Vec<f32>>()];
    let (worst, first, n) = compare(&out, lat, &want);
    println!("{tag}: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}, peak {peak}");
    assert!(n > 7 * 48000);
    assert!(worst < 1e-6, "{tag}: live and offline differ by {worst:e} from frame {first:?}");
    r.audio[0].clone()
}

#[test]
fn synth_preset_plays_live_as_offline() {
    let cut = music_model::builtin::params("synth").into_iter().find(|q| q.name == "Filter 1 cutoff").unwrap();
    let _ = check("bi_synth", &song("Synth", &format!("id = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Pluck\"\nparams = [\n  {{ id = {}, name = \"Filter 1 cutoff\", value = 2500.0 }},\n]\n", cut.id)));
}

#[test]
fn drum_sampler_plays_live_as_offline() {
    let pads = (0..16).map(|i| if i % 2 == 0 { "\"k\"" } else { "\"h\"" }).collect::<Vec<_>>().join(", ");
    let base = music_model::builtin::params("drums").into_iter().find(|q| q.name == "Base key").unwrap();
    let _ = check("bi_drums", &song("Drum sampler", &format!("id = \"builtin:drums\"\nformat = \"builtin\"\nsamples = [{pads}]\nparams = [\n  {{ id = {}, name = \"Base key\", value = 48.0 }},\n]\n", base.id)));
}

#[test]
fn sampler_plays_live_as_offline() {
    let _ = check("bi_sampler", &song("Sampler", "id = \"builtin:sampler\"\nformat = \"builtin\"\nsamples = [\"l\"]\n"));
}

/// The sampler in slice mode on stored slice points (a `chop at` edit), and an audio clip on one
/// slice (`l.2`): live nulls against offline, and the slices are what plays.
#[test]
fn stored_slices_play_live_as_offline() {
    let pts: Vec<String> = (1..12).map(|k| format!("{}", k as f64 / 12.0)).collect();
    let chop = format!("chop at {}", pts.join(" "));
    let ps = music_model::builtin::params("sampler");
    let mode = ps.iter().find(|q| q.name == "Slice mode").unwrap().id;
    let key = ps.iter().find(|q| q.name == "First slice key").unwrap().id;
    let inst = format!(
        "id = \"builtin:sampler\"\nformat = \"builtin\"\nsamples = [\"l\"]\nparams = [\n  {{ id = {mode}, name = \"Slice mode\", value = 1.0 }},\n  {{ id = {key}, name = \"First slice key\", value = 48.0 }},\n]\n"
    );
    let base = song("Sampler", &inst);
    let lead = "[samples.l]\nfrom = \"lead.wav\"\n";
    assert!(base.contains(lead));
    let sliced = base.replace(lead, &format!("{lead}edits = [\"{chop}\"]\n"));
    let cut = "\n[[tracks]]\nname = \"cut\"\nvolume_db = -6.0\n";
    let out = check("bi_slices", &format!("{sliced}{cut}\n[[clips]]\ntrack = \"cut\"\nbars = [4, 4]\nsample = \"l.2\"\n"));
    // the clip on l.2 plays 1/12 s of the lead in bar 4, then silence
    let bar = (2.0 * SR) as usize;
    let len = (SR / 12.0).round() as usize;
    assert!(rms(&out[3 * bar..3 * bar + len]) > 1e-3, "the slice clip plays");
    assert!(rms(&out[3 * bar + len + 4800..(4 * bar).min(out.len())]) < 1e-6, "the slice clip stops at the slice end");
    // the same sampler on the whole sample (no stored points: its own transients) plays otherwise
    let whole = check("bi_slices_whole", &format!("{base}{cut}"));
    let d = out[..2 * bar].iter().zip(&whole[..2 * bar]).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
    assert!(d > 1e-3, "stored slices change what the keys play ({d})");
}

/// Per-slice pitch, gain and reverse (`slices` on the sample): an audio clip on slice `l.2` and
/// the sampler in slice mode play them, and live nulls against offline. The settings are heard:
/// the slice clip and the keys differ from the same song without them.
#[test]
fn slice_settings_play_live_as_offline() {
    let pts: Vec<String> = (1..12).map(|k| format!("{}", k as f64 / 12.0)).collect();
    let chop = format!("chop at {}", pts.join(" "));
    let ps = music_model::builtin::params("sampler");
    let mode = ps.iter().find(|q| q.name == "Slice mode").unwrap().id;
    let key = ps.iter().find(|q| q.name == "First slice key").unwrap().id;
    let inst = format!(
        "id = \"builtin:sampler\"\nformat = \"builtin\"\nsamples = [\"l\"]\nparams = [\n  {{ id = {mode}, name = \"Slice mode\", value = 1.0 }},\n  {{ id = {key}, name = \"First slice key\", value = 48.0 }},\n]\n"
    );
    let base = song("Sampler", &inst);
    let lead = "[samples.l]\nfrom = \"lead.wav\"\n";
    let plain = base.replace(lead, &format!("{lead}edits = [\"{chop}\"]\n"));
    let set = base.replace(lead, &format!("{lead}edits = [\"{chop}\"]\nslices = [\n  {{ slice = 2, pitch = 3.0, gain_db = -6.0, reverse = true }},\n  {{ slice = 5, pitch = -5 }},\n]\n"));
    let cut = "\n[[tracks]]\nname = \"cut\"\nvolume_db = -6.0\n\n[[clips]]\ntrack = \"cut\"\nbars = [4, 4]\nsample = \"l.2\"\n";
    let a = check("bi_slice_set_off", &format!("{plain}{cut}"));
    let b = check("bi_slice_set_on", &format!("{set}{cut}"));
    let bar = (2.0 * SR) as usize;
    let len = (SR / 12.0).round() as usize;
    let d = |x: std::ops::Range<usize>| a[x.clone()].iter().zip(&b[x]).fold(0f32, |m, (p, q)| m.max((p - q).abs()));
    assert!(d(3 * bar..3 * bar + len) > 1e-3, "the slice clip plays its settings");
    assert!(d(0..2 * bar) > 1e-3, "the sampler plays the slice settings");
    // slice 2 at -6 dB: the clip's level drops (reversed and pitched audio keeps its energy)
    assert!(rms(&b[3 * bar..3 * bar + len]) < rms(&a[3 * bar..3 * bar + len]) * 0.8, "gain lowers the slice");
}

/// The clip's pitch bend curve (a line, a curve and a hold) on the built-in synth: the live
/// player plays it as the offline render, and the bend is heard (the render differs from the
/// clip without it).
#[test]
fn synth_clip_bend_plays_live_as_offline() {
    let inst = "id = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Pluck\"\n";
    let plain = song("Synth", inst);
    let bent = format!("{plain}bend = [[0.0, 0.0], [1.5, 2.0, -0.5], [4.0, -1.0, \"hold\"], [6.0, 0.5]]\n");
    check("bi_synth_bend", &bent);
    // the clip's own range (12), 7 semitones, on a synth left at its Bend range of 2
    check("bi_synth_bend_wide", &format!("{plain}bend = [[0.0, 0.0], [1.5, 7.0, -0.5], [4.0, -5.0, \"hold\"], [6.0, 0.5]]\nbend_range = 12\n"));
    let rig = Rig::new("bi_synth_bend_cmp", &plain);
    let mut ed = rig.editor();
    let a = render(&rig.song(&plain), &mut ed, true);
    let b = render(&rig.song(&bent), &mut ed, true);
    let d = a.audio[0].iter().zip(&b.audio[0]).fold(0f32, |m, (x, y)| m.max((x - y).abs()));
    assert!(d > 1e-3, "the bend changes the sound: largest difference {d}");
}

/// A synth note held over bars 1-3 (slow attack, so a restarted note shows as a dip), its gain
/// at `gain_db`.
fn held(gain_db: f64) -> String {
    let id = |n: &str| music_model::builtin::params("synth").into_iter().find(|q| q.name == n).unwrap().id;
    format!(
        r#"[song]
name = "live"
bpm = 120.0
key = "C minor"
bars = 4

[plugins.i1]
name = "Synth"
id = "builtin:synth"
format = "builtin"
params = [
  {{ id = {}, name = "A shape", value = 0.0 }},
  {{ id = {}, name = "Amp attack", value = 400.0 }},
  {{ id = {}, name = "Gain", value = {gain_db} }},
]

[[tracks]]
name = "keys"
instrument = "i1"

[[clips]]
track = "keys"
bars = [1, 3]
sample = ""
notes = "1 . . . | . . . . | . . . ."
octave = 4
"#,
        id("A shape"),
        id("Amp attack"),
        id("Gain")
    )
}

#[test]
fn a_held_note_goes_on_through_a_value_change() {
    let v1 = held(-6.0);
    let mut rig = Rig::new("bi_held", &v1);
    rig.ready(1);
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    // play into bar 2 (2.6 s), then turn the gain down 6 dB, as `fx keys set instrument` does
    let mut out = vec![];
    while rig.timeline() < (2.6 * SR) as i64 {
        out.extend(rig.run(480, &[480]));
    }
    let at = out.len() / 2;
    rig.change(&held(-12.0));
    // on to 5.5 s, past the bar line at 4 s where the new graph switches in
    out.extend(rig.run((5.5 * SR) as usize + lat - at, SIZES));
    assert_eq!(rig.player.status().live_version, 2, "the new version plays");
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak <= 0.1, "test audio stays at -20 dBFS or below: peak {peak}");
    // level in 20 ms windows of the left channel, on the timeline
    let left: Vec<f32> = out.iter().step_by(2).copied().collect();
    let win = (0.02 * SR) as usize;
    let level = |t: f64| {
        let a = (t * SR) as usize + lat;
        rms(&left[a..a + win])
    };
    let before = level(2.5);
    assert!(before > 1e-3, "the note sounds before the change (rms {before})");
    let mut low = f64::MAX;
    let mut t = 1.0;
    while t < 5.4 {
        low = low.min(level(t));
        t += 0.01;
    }
    let after = level(5.0);
    println!("level before {before:.5}, after {after:.5}, lowest from 1.0 s to 5.4 s {low:.5}");
    assert!(low > 0.35 * before, "the note cut or started again: lowest level {low:.5} against {before:.5} before the change");
    let ratio = after / before;
    assert!((0.4..0.6).contains(&ratio), "the gain change reaches the playing note: after/before = {ratio:.3}");
}

#[test]
fn a_piano_roll_key_plays_on_the_instrument_while_stopped() {
    let text = held(-6.0);
    let mut rig = Rig::new("bi_key", &text);
    rig.ready(1);
    rig.player.set_output_gain(-30.0);
    assert!(!rig.player.play_key("nobody", 60, 1.0, true), "a track that isn't there plays nothing");
    let quiet = rig.run(4800, &[480]);
    assert!(rms(&quiet) < 1e-6, "stopped and no key down: silence");
    assert!(rig.player.play_key("keys", 67, 0.8, true), "the synth track takes keys");
    // the 400 ms attack, then the held key
    let on = rig.run(48000, SIZES);
    let peak = on.iter().fold(0f32, |m, v| m.max(v.abs()));
    let level = rms(&on[2 * 38400..]);
    println!("key down: rms {level:.5}, peak {peak:.5}");
    assert!(level > 1e-3, "the key sounds through the instrument (rms {level})");
    assert!(peak <= 0.1, "test audio stays at -20 dBFS or below: peak {peak}");
    let meter = rig.player.levels()["outputs"]["keys"].as_f64().unwrap_or(0.0);
    assert!(meter > 1e-3, "the track's meter shows the key ({meter})");
    assert!(rig.player.play_key("keys", 67, 0.0, false));
    // the release (50 ms by default), then nothing
    let off = rig.run(24000, SIZES);
    assert!(rms(&off[2 * 12000..]) < 1e-5, "the key stops when it is let go");
}
