//! Track-to-track sends, polarity, stereo separation, keyed dynamics and plugin outputs, live and
//! offline (docs/model.md, "Mixer routing, polarity, keyed dynamics and plugin outputs"). Levels
//! are measured from the rendered audio. All test audio stays at -20 dBFS or below. Build
//! `music-plughost` first for the plugin tests.
//!
//! Run: cargo test -p music-editor-core --test live_mix_routes

mod common;
use common::live::*;
use songrender::render::{RenderConfig, RenderRequest, Rendered};
use songrender::{render_song, render_song_cached, RenderCache};

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];
/// One bar at 120 bpm.
const BAR: usize = 96000;
/// The start of bar 2 plus where the click sits in its sample.
const CLICK: usize = BAR + 240;
/// The start of bar 4, where the bed tone (which gives the master a level) starts.
const BED: usize = 3 * BAR;

fn song(body: &str) -> String {
    format!(
        r#"[song]
name = "mix_routes"
bpm = 120.0
key = "C minor"
bars = 4

[samples.c]
from = "click.wav"

[samples.t]
from = "tone.wav"

[samples.h]
from = "hat.wav"
{body}"#
    )
}

fn track(name: &str, extra: &str) -> String {
    format!("\n[[tracks]]\nname = \"{name}\"\n{extra}\n")
}

fn clip(track: &str, sample: &str, first: i64, last: i64) -> String {
    format!("\n[[clips]]\ntrack = \"{track}\"\nbars = [{first}, {last}]\nsample = \"{sample}\"\nloop = true\n")
}

fn lane(track: &str, param: &str, points: &str) -> String {
    format!("\n[[automation]]\ntrack = \"{track}\"\nparam = \"{param}\"\npoints = [{points}]\n")
}

/// The stems and the mix before the master stage. The cached render must match the full render.
fn premaster(rig: &Rig, text: &str) -> Rendered {
    let song = rig.song(text);
    let mut ed = rig.editor();
    let cfg = RenderConfig { threads: 2, ..RenderConfig::new(&repo()) };
    let req = RenderRequest { first: 1, last: song.info.bars, stems: true, master: false };
    let full = render_song(&song, &mut ed, &cfg, &req).unwrap();
    let mut cache = RenderCache::new();
    let cached = render_song_cached(&song, &mut ed, &cfg, &req, &mut cache).unwrap();
    assert!(full.premaster == cached.premaster, "the cached render differs from the full render");
    for (k, v) in &full.stems {
        assert!(cached.stems.get(k) == Some(v), "stem {k}: the cached render differs");
    }
    full
}

/// The live player against the offline render with the master stage, to the frame.
fn live_nulls(tag: &str, rig: &mut Rig, text: &str) {
    let song = rig.song(text);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("{tag}: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 7 * 48000);
    assert_eq!(worst, 0.0, "{tag}: live and offline differ from frame {first:?}");
}

fn checked(tag: &str, body: &str) -> (Rig, Rendered, String) {
    let text = song(body);
    let mut rig = Rig::new(tag, &text);
    rig.ready(1);
    let r = premaster(&rig, &text);
    live_nulls(tag, &mut rig, &text);
    (rig, r, text)
}

/// The level of `x` over frames `a..b`, skipping the first 50 ms (attacks and fades).
fn level(x: &[f32], a: usize, b: usize) -> f64 {
    rms(&x[a + 2400..b])
}

fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

fn near(what: &str, got: f64, want: f64, tol: f64) {
    assert!((got - want).abs() <= tol, "{what}: {got:.3} dB, expected {want:.3} dB");
}

fn hits(x: &[f32]) -> Vec<usize> {
    x.iter().enumerate().filter(|(_, v)| v.abs() > 1e-9).map(|(i, _)| i).collect()
}

fn lined_up(tag: &str, r: &Rendered) {
    for c in 0..2 {
        let h = hits(&r.premaster[c][..BED]);
        assert_eq!(h, vec![CLICK], "{tag}: channel {c}: the clicks land on frames {h:?}, not all on {CLICK}");
    }
}

#[test]
fn a_send_to_a_plain_track_arrives_at_its_level_post_and_pre_fader() {
    // the source fader is at -6 dB and the send at -6 dB
    let body = |send: &str| format!("{}{}{}", track("a", &format!("volume_db = -6.0\nsends = {{ b = {send} }}")), track("b", ""), clip("a", "t", 1, 2));
    let (_rig, post, _) = checked("mr_send_post", &body("-6.0"));
    let (_rig, pre, _) = checked("mr_send_pre", &body("{ db = -6.0, pre = true }"));
    let tone = 0.1 / 2f64.sqrt();
    for c in 0..2 {
        near("the source stem", db(level(&post.stems["a"][c], 0, BAR) / tone), -6.0, 0.05);
        near("a post-fader send", db(level(&post.stems["b"][c], 0, BAR) / tone), -12.0, 0.05);
        near("a pre-fader send", db(level(&pre.stems["b"][c], 0, BAR) / tone), -6.0, 0.05);
    }
}

#[test]
fn a_send_loop_is_refused_with_a_plain_error() {
    let text = song(&format!("{}{}", track("a", "sends = { b = -6.0 }"), track("b", "sends = { a = -6.0 }")));
    let err = music_model_error(&text);
    assert!(err.contains("loop"), "the error says what is wrong: {err}");
    assert!(err.contains("a") && err.contains("b"), "the error names the tracks: {err}");
}

fn music_model_error(text: &str) -> String {
    match music_model::song::Song::loads(text, None) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("the loop was accepted"),
    }
}

#[test]
fn a_flipped_track_nulls_against_the_same_track_unflipped() {
    let body = |flip: bool| format!("{}{}{}{}", track("a", ""), track("b", if flip { "polarity = true" } else { "" }), clip("a", "t", 1, 2), clip("b", "t", 1, 2));
    let (_rig, flipped, _) = checked("mr_flip", &body(true));
    let (_rig, plain, _) = checked("mr_noflip", &body(false));
    let tone = 0.1 / 2f64.sqrt();
    for c in 0..2 {
        near("two tracks in phase", db(level(&plain.premaster[c], 0, BAR) / tone), 6.02, 0.05);
        let peak = flipped.premaster[c].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert_eq!(peak, 0.0, "channel {c}: the flipped track must cancel the dry one");
    }
}

#[test]
fn a_flip_reaches_post_and_pre_fader_sends() {
    // polarity sits before the pre-fader tap, so either send cancels the target's own copy
    let body = |send: &str| format!("{}{}{}{}", track("a", &format!("polarity = true\nsends = {{ b = {send} }}")), track("b", ""), clip("a", "t", 1, 2), clip("b", "t", 1, 2));
    let (_rig, post, _) = checked("mr_flip_post", &body("0.0"));
    let (_rig, pre, _) = checked("mr_flip_pre", &body("{ db = 0.0, pre = true }"));
    for c in 0..2 {
        assert_eq!(post.stems["b"][c].iter().fold(0f32, |m, v| m.max(v.abs())), 0.0, "the post send is flipped");
        assert_eq!(pre.stems["b"][c].iter().fold(0f32, |m, v| m.max(v.abs())), 0.0, "the pre send is flipped");
    }
}

#[test]
fn stereo_separation_narrows_and_widens() {
    let body = |sep: f64| format!("{}{}", track("a", &format!("stereo_sep = {sep:.1}")), clip("a", "h", 1, 2));
    let (_rig, mono, _) = checked("mr_mono", &body(-100.0));
    let (_rig, wide, _) = checked("mr_wide", &body(100.0));
    let (_rig, wider_none, _) = checked("mr_sep0", &body(0.0));
    let side = |r: &Rendered| {
        let (l, rt) = (&r.stems["a"][0], &r.stems["a"][1]);
        rms(&l.iter().zip(rt.iter()).map(|(a, b)| (a - b) / 2.0).collect::<Vec<f32>>())
    };
    let mid = |r: &Rendered| {
        let (l, rt) = (&r.stems["a"][0], &r.stems["a"][1]);
        rms(&l.iter().zip(rt.iter()).map(|(a, b)| (a + b) / 2.0).collect::<Vec<f32>>())
    };
    assert_eq!(side(&mono), 0.0, "-100 is mono");
    assert!(side(&wider_none) > 0.0, "the sample has a side signal");
    near("+100 doubles the side level", db(side(&wide) / side(&wider_none)), 6.02, 0.01);
    near("the mid level stays", db(mid(&wide) / mid(&wider_none)), 0.0, 0.01);
    near("the mid level stays at -100", db(mid(&mono) / mid(&wider_none)), 0.0, 0.01);
}

#[test]
fn automated_polarity_and_stereo_match_live() {
    let body = format!(
        "{}{}{}{}",
        track("a", ""),
        clip("a", "h", 1, 3),
        lane("a", "polarity", "[1.0, 0.0], [2.0, 1.0]"),
        lane("a", "stereo_sep", "[1.0, -100.0], [3.0, 100.0]")
    );
    let (_rig, r, _) = checked("mr_auto", &body);
    assert!(r.stems["a"][0].iter().any(|v| *v != 0.0));
}

#[test]
fn a_gate_keyed_by_another_track_opens_on_the_key() {
    // the gated track holds a tone for two bars; the key track plays only in bar 2
    let body = format!(
        "{}{}{}{}",
        track("g", "fx = [\"gate -30dB floor=-80dB key=k\"]"),
        track("k", ""),
        clip("g", "t", 1, 2),
        clip("k", "t", 2, 2)
    );
    let (_rig, r, _) = checked("mr_gate_key", &body);
    let tone = 0.1 / 2f64.sqrt();
    for c in 0..2 {
        // a gate starts open and closes at its release (50 ms: about -9 dB per 50 ms), so bar 1 is
        // measured from 0.5 s, and up to 10 ms before the key because the look-ahead opens early
        let (closed, open) = (rms(&r.stems["g"][c][24000..BAR - 480]), level(&r.stems["g"][c], BAR, 2 * BAR));
        assert!(db(closed / tone) < -60.0, "channel {c}: the gate stays closed with no key: {:.1} dB", db(closed / tone));
        near("the gate opens on the key", db(open / tone), 0.0, 0.5);
    }
    // with no key the track's own level opens the gate in both bars
    let own = format!("{}{}", track("g", "fx = [\"gate -30dB floor=-80dB\"]"), clip("g", "t", 1, 2));
    let (_rig, r, _) = checked("mr_gate_own", &own);
    let open = level(&r.stems["g"][0], 0, BAR);
    near("the unkeyed gate is open in bar 1", db(open / tone), 0.0, 0.5);
}

#[test]
fn a_comp_keyed_by_another_track_turns_down_only_on_the_key() {
    let body = format!(
        "{}{}{}{}",
        track("c", "fx = [\"comp threshold=-40dB ratio=20 attack=1ms release=5ms makeup=0dB key=k\"]"),
        track("k", ""),
        clip("c", "t", 1, 2),
        clip("k", "t", 2, 2)
    );
    let (_rig, r, _) = checked("mr_comp_key", &body);
    let tone = 0.1 / 2f64.sqrt();
    let quiet_key = format!(
        "{}{}{}",
        track("c", "fx = [\"comp threshold=-40dB ratio=20 attack=1ms release=5ms makeup=0dB key=k\"]"),
        track("k", ""),
        clip("c", "t", 1, 2)
    );
    let (_rig, off, _) = checked("mr_comp_nokey", &quiet_key);
    for c in 0..2 {
        let (bar1, bar2) = (level(&r.stems["c"][c], 0, BAR), level(&r.stems["c"][c], BAR, 2 * BAR));
        near("no key, no change", db(bar1 / tone), 0.0, 0.1);
        assert!(db(bar2 / tone) < -10.0, "channel {c}: the key must turn the track down: {:.1} dB", db(bar2 / tone));
        near("a silent key leaves it alone", db(level(&off.stems["c"][c], BAR, 2 * BAR) / tone), 0.0, 0.1);
    }
}

#[test]
fn a_send_from_a_latent_track_lines_up_at_the_target() {
    let bed = format!("{}{}", track("bed", ""), clip("bed", "t", 4, 4));
    // a has a latency and sends to the plain track b, which also plays a click: both land together
    let once = |c: &str| format!("\n[[clips]]\ntrack = \"{c}\"\nbars = [2, 2]\nsample = \"c\"\n");
    let body = format!(
        "{}{}{}{}{}{}",
        track("a", "fx = [\"sat 6dB mix=0\"]\nsends = { b = 0.0 }"),
        track("b", ""),
        track("c", ""),
        once("a"),
        once("c"),
        bed
    );
    let (_rig, r, _) = checked("mr_latent_send", &body);
    // the click from a's send sits in b, and c's click is on the same frame at the master
    for ch in 0..2 {
        let h = hits(&r.stems["b"][ch][..BED]);
        assert_eq!(h, vec![CLICK], "the send arrives at the click frame");
    }
    lined_up("mr_latent_send", &r);
}

#[cfg(windows)]
mod plugins {
    use super::*;
    use plughost::{Format, Kind};

    fn entry(path: &str, class: &str, name: &str, kind: Kind, inputs: u32, aux: bool) -> plugdev::PluginEntry {
        plugdev::PluginEntry {
            id: format!("vst3:internal:{path}"),
            name: name.into(),
            vendor: "music-plughost".into(),
            version: "1".into(),
            kind,
            category: String::new(),
            format: Format::Internal,
            path: format!("internal:{path}"),
            class_id: class.into(),
            inputs,
            outputs: 2,
            aux_input: aux,
        }
    }

    fn add_plugins() {
        use std::time::Duration;
        songrender::plugins::set_test_waits(Some(songrender::plugins::TestWaits { block: Duration::from_secs(5), host_start: Duration::from_secs(60) }));
        songrender::plugins::add_plugins(vec![
            entry("multi", "internal.multi", "Test Multi", Kind::Instrument, 0, false),
            entry("keyed", "internal.keyed", "Test Keyed", Kind::Effect, 2, true),
            entry("delay", "internal.delay", "Test Delay", Kind::Effect, 2, false),
        ])
        .unwrap();
    }

    /// Bars 1, 2 and 3 play degree 1 (C: bus 0), degree 5 (G: bus 1) and degree 2 (D: bus 2).
    fn multi_body(strips: bool, extra: &str) -> String {
        let plugin = format!(
            "\n[plugins.m1]\nname = \"Test Multi\"\nid = \"vst3:internal:multi\"\nformat = \"vst3\"\n{}\n",
            if strips { "multi_out = true" } else { "" }
        );
        let t = format!("{plugin}{}", track("keys", "instrument = \"m1\""));
        let more = if strips {
            format!(
                "{}{}",
                track("aux1", "output_of = { plugin = \"m1\", bus = 1 }"),
                track("aux2", "output_of = { plugin = \"m1\", bus = 2 }")
            )
        } else {
            String::new()
        };
        format!("{t}{more}{extra}\n[[clips]]\ntrack = \"keys\"\nbars = [1, 3]\nsample = \"\"\nnotes = \"1 . . . | 5 . . . | 2 . . .\"\noctave = 4\n")
    }

    fn band(stem: &Rendered, name: &str, bar: usize) -> f64 {
        let x = &stem.stems[name][0];
        let a = (bar - 1) * BAR + 4800;
        rms(&x[a..a + BAR - 9600])
    }

    #[test]
    fn each_plugin_output_plays_on_its_own_strip() {
        add_plugins();
        let (_rig, r, _) = checked("mr_multi", &multi_body(true, ""));
        for (name, bar) in [("keys", 1), ("aux1", 2), ("aux2", 3)] {
            let here = band(&r, name, bar);
            assert!(here > 0.01, "{name} must play in bar {bar}: {here}");
            for other in [1, 2, 3].into_iter().filter(|b| *b != bar) {
                let there = band(&r, name, other);
                assert!(there < 1e-6, "{name} must be silent in bar {other}: {there}");
            }
        }
        let peak = r.premaster[0].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak <= 0.1, "test audio stays at -20 dBFS or below: peak {peak}");
    }

    #[test]
    fn with_outputs_off_only_the_main_bus_plays() {
        add_plugins();
        let (_rig, r, _) = checked("mr_multi_off", &multi_body(false, ""));
        assert!(band(&r, "keys", 1) > 0.01, "the main bus plays");
        assert!(band(&r, "keys", 2) < 1e-6, "the note on bus 1 is not on the main bus");
        assert!(band(&r, "keys", 3) < 1e-6, "the note on bus 2 is not on the main bus");
    }

    /// The first frame over the threshold in the master, within a bar.
    fn onset(x: &[f32], bar: usize) -> usize {
        let a = (bar - 1) * BAR;
        a + x[a..a + BAR].iter().position(|v| v.abs() > 1e-6).expect("something plays in the bar")
    }

    #[test]
    fn a_plugin_output_stays_in_time_with_a_latent_path() {
        add_plugins();
        // the plain render
        let (_rig, base, _) = checked("mr_multi_time", &multi_body(true, ""));
        // a strip with a latency of its own: the other strips and the master must wait for it
        let body = multi_body(true, "").replace(
            "output_of = { plugin = \"m1\", bus = 2 }",
            "output_of = { plugin = \"m1\", bus = 2 }\nfx = [\"sat 6dB mix=0\"]",
        );
        let (_rig, latent, _) = checked("mr_multi_latent", &body);
        for bar in 1..=3 {
            let on = onset(&base.premaster[0], bar);
            assert_eq!(onset(&latent.premaster[0], bar), on, "bar {bar}: the note moved at the master");
        }
        // the note on the extra output starts on the same frame as the plain track's click
        let extra = format!(
            "{}\n[[clips]]\ntrack = \"cl\"\nbars = [2, 2]\nsample = \"c\"\n",
            track("cl", "")
        );
        let (_rig, r, _) = checked("mr_multi_click", &multi_body(true, &extra));
        let note_at = onset(&r.stems["aux1"][0], 2);
        // the sine's first sample is zero, so its first level comes one frame in
        assert!(note_at == BAR + 1, "the extra output starts at frame {note_at}, not at the bar line {}", BAR + 1);
        assert_eq!(onset(&r.stems["cl"][0], 2), CLICK, "the click stays on its frame");
    }

    #[test]
    fn a_plugin_aux_input_hears_the_key_track() {
        add_plugins();
        let plug = "\n[plugins.k1]\nname = \"Test Keyed\"\nid = \"vst3:internal:keyed\"\nformat = \"vst3\"\nkey_from = \"k\"\n";
        let body = format!(
            "{plug}{}{}{}{}",
            track("p", "fx = [\"plugin k1\"]"),
            track("k", ""),
            clip("p", "t", 1, 2),
            clip("k", "t", 2, 2)
        );
        let (_rig, r, _) = checked("mr_aux", &body);
        let tone = 0.1 / 2f64.sqrt();
        for c in 0..2 {
            assert!(level(&r.stems["p"][c], 0, BAR) < 1e-6, "channel {c}: no key, no output");
            near("the plugin plays its aux input", db(level(&r.stems["p"][c], BAR, 2 * BAR) / tone), 0.0, 0.1);
        }
    }

    #[test]
    fn a_latent_plugin_on_one_path_lines_up_with_a_send() {
        add_plugins();
        let plug = "\n[plugins.d1]\nname = \"Test Delay\"\nid = \"vst3:internal:delay\"\nformat = \"vst3\"\n";
        let once = |c: &str| format!("\n[[clips]]\ntrack = \"{c}\"\nbars = [2, 2]\nsample = \"c\"\n");
        let body = format!(
            "{plug}{}{}{}{}{}{}{}",
            track("a", "fx = [\"plugin d1\"]\nsends = { b = 0.0 }"),
            track("b", ""),
            track("c", ""),
            once("a"),
            once("c"),
            track("bed", ""),
            clip("bed", "t", 4, 4)
        );
        let (_rig, r, _) = checked("mr_plugin_lat", &body);
        for ch in 0..2 {
            assert_eq!(hits(&r.stems["b"][ch][..BED]), vec![CLICK], "the send arrives at the click frame");
        }
        lined_up("mr_plugin_lat", &r);
    }
}
