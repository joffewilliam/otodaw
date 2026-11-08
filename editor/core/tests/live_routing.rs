//! Mixer routing with delay compensation, live and offline (docs/songrender.md, "Mixer routing").
//! Each song has a click on two tracks at the start of bar 2, one of them behind an effect with
//! latency (`sat 6dB mix=0`: the 2x oversampler's latency on the dry signal, a pure delay), routed through tracks, groups, sends
//! and returns. The clicks must land on the same frame at the master, offline and in the cached
//! render, and the live player must null against the offline render. A sidechain key behind a
//! latency must duck as it does without one.
//!
//! Run: cargo test -p music-editor-core --test live_routing

mod common;
use common::live::*;
use songrender::render::{RenderConfig, RenderRequest, Rendered};
use songrender::{render_song, render_song_cached};
use songrender::RenderCache;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];
/// The start of bar 2 at 120 bpm, plus where the click sits in its sample.
const CLICK: usize = 96000 + 240;

fn song(tracks: &str, clips: &str) -> String {
    format!(
        r#"[song]
name = "route"
bpm = 120.0
key = "C minor"
bars = 4

[samples.c]
from = "click.wav"

[samples.t]
from = "tone.wav"
{tracks}{clips}"#
    )
}

fn click_on(track: &str) -> String {
    format!("\n[[clips]]\ntrack = \"{track}\"\nbars = [2, 2]\nsample = \"c\"\n")
}

fn premaster(rig: &Rig, text: &str) -> Rendered {
    let song = rig.song(text);
    let mut ed = rig.editor();
    let cfg = RenderConfig { threads: 2, ..RenderConfig::new(&repo()) };
    let req = RenderRequest { first: 1, last: song.info.bars, stems: true, master: false };
    let full = render_song(&song, &mut ed, &cfg, &req).unwrap();
    // the cached render (the app's level render) gives the same, bit for bit
    let mut cache = RenderCache::new();
    let cached = render_song_cached(&song, &mut ed, &cfg, &req, &mut cache).unwrap();
    assert!(full.premaster == cached.premaster, "the cached render differs from the full render");
    for (k, v) in &full.stems {
        assert!(cached.stems.get(k) == Some(v), "stem {k}: the cached render differs");
    }
    full
}

/// Frames that aren't silent, per channel.
fn hits(x: &[f32]) -> Vec<usize> {
    x.iter().enumerate().filter(|(_, v)| v.abs() > 1e-9).map(|(i, _)| i).collect()
}

/// The start of bar 4, where the bed tone (which gives the master a level) starts.
const BED: usize = 288000;

/// Every click reaches the master on the click frame and nowhere else before the bed.
fn lined_up(tag: &str, r: &Rendered) {
    for c in 0..2 {
        let h = hits(&r.premaster[c][..BED]);
        assert_eq!(h, vec![CLICK], "{tag}: channel {c}: the clicks land on frames {h:?}, not all on {CLICK}");
    }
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

fn check(tag: &str, tracks: &str, clicks: &[&str]) {
    // a quiet tone in bar 4 on its own track, so the song has a master level
    let mut clips: String = clicks.iter().map(|t| click_on(t)).collect();
    clips += "\n[[clips]]\ntrack = \"bed\"\nbars = [4, 4]\nsample = \"t\"\n";
    let text = song(&format!("{tracks}\n[[tracks]]\nname = \"bed\"\n"), &clips);
    let mut rig = Rig::new(tag, &text);
    rig.ready(1);
    let r = premaster(&rig, &text);
    lined_up(tag, &r);
    live_nulls(tag, &mut rig, &text);
}

#[test]
fn a_latent_track_lines_up_with_a_plain_track() {
    let tracks = r#"
[[tracks]]
name = "a"
fx = ["sat 6dB mix=0"]

[[tracks]]
name = "b"
"#;
    check("route_track", tracks, &["a", "b"]);
}

#[test]
fn a_latent_group_lines_up_with_a_plain_track_and_groups_feed_the_master() {
    // a in g2 (latent) in g1; b in g1; c straight to the master
    let tracks = r#"
[[tracks]]
name = "a"
group = "g2"

[[tracks]]
name = "b"
group = "g1"

[[tracks]]
name = "c"

[[tracks]]
name = "g2"
kind = "group"
group = "g1"
fx = ["sat 6dB mix=0"]

[[tracks]]
name = "g1"
kind = "group"
"#;
    check("route_group", tracks, &["a", "b", "c"]);
}

#[test]
fn sends_from_latent_and_plain_tracks_line_up_in_the_return() {
    let tracks = r#"
[[tracks]]
name = "a"
fx = ["sat 6dB mix=0"]
sends = { r = 0.0 }

[[tracks]]
name = "b"
sends = { r = 0.0 }

[[tracks]]
name = "r"
kind = "return"
"#;
    check("route_send", tracks, &["a", "b"]);
}

#[test]
fn a_latent_return_lines_up_with_the_dry_tracks() {
    // the return's look-ahead delays the wet signal; the dry paths wait for it at the master
    let tracks = r#"
[[tracks]]
name = "a"
group = "g"
sends = { r = -6.0 }

[[tracks]]
name = "b"

[[tracks]]
name = "g"
kind = "group"

[[tracks]]
name = "r"
kind = "return"
fx = ["sat 6dB mix=0"]
"#;
    check("route_return", tracks, &["a", "b"]);
}

#[test]
fn a_sidechain_key_behind_a_latency_ducks_on_time() {
    // the tone on d is ducked by the clicks on k (every second); with and without a latent sat on k
    // (and on the group d plays through) the duck must be the same, live and offline
    let take = |k_fx: &str, g_fx: &str, duck: bool| {
        let sc = if duck { "sidechain = { from = \"k\", depth_db = 12.0, attack_ms = 1.0, release_ms = 50.0 }\n" } else { "" };
        song(
            &format!(
                "\n[[tracks]]\nname = \"k\"\nvolume_db = -60.0\nfx = [{k_fx}]\n\n[[tracks]]\nname = \"d\"\ngroup = \"g\"\n{sc}\n[[tracks]]\nname = \"g\"\nkind = \"group\"\nfx = [{g_fx}]\n"
            ),
            "\n[[clips]]\ntrack = \"k\"\nbars = [1, 4]\nsample = \"c\"\nloop = true\n\n[[clips]]\ntrack = \"d\"\nbars = [1, 4]\nsample = \"t\"\nloop = true\n",
        )
    };
    let plain = take("", "", true);
    let mut rig = Rig::new("route_sc", &plain);
    rig.ready(1);
    let base = premaster(&rig, &plain);
    let open = premaster(&rig, &take("", "", false));
    let d0 = &base.stems["d"];
    assert!(d0 != &open.stems["d"], "the sidechain ducks d");
    for (tag, k_fx, g_fx) in [("key latent", "\"sat 6dB mix=0\"", ""), ("key and group latent", "\"sat 6dB mix=0\"", "\"sat 6dB mix=0\""), ("group latent", "", "\"sat 6dB mix=0\"")] {
        let text = take(k_fx, g_fx, true);
        rig.change(&text);
        rig.ready(rig.version);
        let r = premaster(&rig, &text);
        // stems come out with each node's own latency removed
        for c in 0..2 {
            let (a, b) = (&r.stems["d"][c], &d0[c]);
            let worst = a.iter().zip(b.iter()).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
            assert!(worst == 0.0, "{tag}: d ducks differently with the latency (largest difference {worst:e})");
        }
        live_nulls(&format!("route_sc {tag}"), &mut rig, &text);
        rig.player.stop();
        rig.align(4);
    }
}

#[test]
fn pre_fader_sends_from_latent_and_plain_tracks_line_up_in_the_return() {
    let tracks = r#"
[[tracks]]
name = "a"
fx = ["sat 6dB mix=0"]
sends = { r = { db = 0.0, pre = true } }

[[tracks]]
name = "b"
sends = { r = { db = 0.0, pre = true } }

[[tracks]]
name = "r"
kind = "return"
"#;
    check("route_pre_send", tracks, &["a", "b"]);
}

#[test]
fn sends_into_a_group_line_up_with_the_dry_tracks() {
    // a (latent) and b send into the group g, which has a latency of its own; c is dry
    let tracks = r#"
[[tracks]]
name = "a"
fx = ["sat 6dB mix=0"]
sends = { g = -6.0 }

[[tracks]]
name = "b"
sends = { g = { db = -6.0, pre = true } }

[[tracks]]
name = "c"

[[tracks]]
name = "g"
kind = "group"
fx = ["sat 6dB mix=0"]
"#;
    check("route_group_send", tracks, &["a", "b", "c"]);
}

#[test]
fn a_look_ahead_comp_or_gate_lines_up_with_a_dry_track() {
    // ratio 1 and a gate floor of 0 dB pass the click unchanged: all that is left is the delay
    // of the look-ahead, which the graph takes out of every other path
    for (tag, fx) in [
        ("la_comp0", "comp ratio=1 lookahead=0ms"),
        ("la_comp1", "comp ratio=1"),
        ("la_comp5", "comp ratio=1 lookahead=5ms"),
        ("la_comp10", "comp ratio=1 lookahead=10ms"),
        ("la_gate7", "gate -80dB floor=0dB lookahead=7ms"),
    ] {
        let tracks = format!("\n[[tracks]]\nname = \"a\"\nfx = [\"{fx}\"]\n\n[[tracks]]\nname = \"b\"\n");
        check(tag, &tracks, &["a", "b"]);
    }
}

/// The return's stem (what the sends brought in) with `a`'s fader at `db`.
fn return_with_fader(rig: &mut Rig, mode: &str, db: f64) -> Vec<Vec<f32>> {
    let text = song(
        &format!(
            "\n[[tracks]]\nname = \"a\"\nvolume_db = {db:?}\nsends = {{ r = {mode} }}\n\n[[tracks]]\nname = \"r\"\nkind = \"return\"\n"
        ),
        &click_on("a"),
    );
    rig.change(&text);
    rig.ready(rig.version);
    let r = premaster(rig, &text);
    r.stems["r"].iter().map(|c| c.to_vec()).collect()
}

#[test]
fn a_pre_fader_send_ignores_the_fader_and_a_post_send_follows_it() {
    let first = song("\n[[tracks]]\nname = \"a\"\n\n[[tracks]]\nname = \"r\"\nkind = \"return\"\n", &click_on("a"));
    let mut rig = Rig::new("route_pre_fader", &first);
    rig.ready(1);
    let pre = "{ db = -6.0, pre = true }";
    let (loud, quiet, off) = (return_with_fader(&mut rig, pre, 0.0), return_with_fader(&mut rig, pre, -20.0), return_with_fader(&mut rig, pre, -60.0));
    assert!(loud[0].iter().any(|v| v.abs() > 1e-6), "the return hears the pre-fader send");
    assert!(loud == quiet && loud == off, "a pre-fader send follows the fader");
    let (post_loud, post_quiet) = (return_with_fader(&mut rig, "-6.0", 0.0), return_with_fader(&mut rig, "-6.0", -20.0));
    let peak = |x: &Vec<Vec<f32>>| x[0].iter().fold(0f32, |m, v| m.max(v.abs()));
    let ratio = peak(&post_quiet) / peak(&post_loud);
    assert!((ratio - 0.1).abs() < 0.001, "a post-fader send is 20 dB down with the fader (ratio {ratio})");
    // the pre-fader send at -6 dB equals the post-fader send at -6 dB with the fader at 0
    assert!(loud == post_loud, "pre and post agree with the fader at 0 dB");
}

#[test]
fn a_muted_track_is_silent_on_its_pre_fader_send() {
    // the tone on bed gives the master a level; a's click goes only through its send
    let text = song(
        "\n[[tracks]]\nname = \"a\"\nmute = true\nsends = { r = { db = 0.0, pre = true } }\n\n[[tracks]]\nname = \"r\"\nkind = \"return\"\n\n[[tracks]]\nname = \"bed\"\n",
        &(click_on("a") + "\n[[clips]]\ntrack = \"bed\"\nbars = [4, 4]\nsample = \"t\"\n"),
    );
    let mut rig = Rig::new("route_pre_mute", &text);
    rig.ready(1);
    let r = premaster(&rig, &text);
    assert!(r.stems["r"].iter().all(|c| c.iter().all(|v| *v == 0.0)), "the muted track's pre-fader send is silent");
}
