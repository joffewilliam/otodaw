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

fn check(tag: &str, text: &str) {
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
}

#[test]
fn synth_preset_plays_live_as_offline() {
    let cut = music_model::builtin::params("synth").into_iter().find(|q| q.name == "Filter 1 cutoff").unwrap();
    check("bi_synth", &song("Synth", &format!("id = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Pluck\"\nparams = [\n  {{ id = {}, name = \"Filter 1 cutoff\", value = 2500.0 }},\n]\n", cut.id)));
}

#[test]
fn drum_sampler_plays_live_as_offline() {
    let pads = (0..16).map(|i| if i % 2 == 0 { "\"k\"" } else { "\"h\"" }).collect::<Vec<_>>().join(", ");
    let base = music_model::builtin::params("drums").into_iter().find(|q| q.name == "Base key").unwrap();
    check("bi_drums", &song("Drum sampler", &format!("id = \"builtin:drums\"\nformat = \"builtin\"\nsamples = [{pads}]\nparams = [\n  {{ id = {}, name = \"Base key\", value = 48.0 }},\n]\n", base.id)));
}

#[test]
fn sampler_plays_live_as_offline() {
    check("bi_sampler", &song("Sampler", "id = \"builtin:sampler\"\nformat = \"builtin\"\nsamples = [\"l\"]\n"));
}
