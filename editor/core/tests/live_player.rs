//! The live player (core/src/playback) on a small generated song, driven without a sound device:
//! samples build in the background, the output nulls against the offline render, an edit plays
//! from the next bar with device state kept, faders change at once, only changed samples
//! rebuild, and meters and solo work for tracks inside groups.
//!
//! Run: cargo test -p music-editor-core --test live_player

mod common;
use common::live::*;
use songrender::render::{render_song, RenderConfig, RenderRequest};
use std::sync::atomic::Ordering;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

fn v1() -> String {
    song_text(7, "", 0.0)
}

#[test]
fn clips_wait_for_their_samples_then_play() {
    let mut rig = Rig::new("wait", &v1());
    // the graph is there at once: every track has a node (and a meter) before any sample is built
    let nodes = rig.player.node_ids();
    for t in ["kick", "hat", "lead", "drums", "verb"] {
        assert!(nodes.contains_key(t), "no node for {t}: {nodes:?}");
    }
    rig.ready(1);
    let st = rig.player.status();
    assert_eq!((st.samples_done, st.samples_total), (3, 3));
    assert!(st.error.is_empty(), "{}", st.error);
    rig.player.play();
    let out = rig.run(48000, SIZES);
    assert!(rms(&out) > 1e-3, "the song plays once its samples are built");
}

#[test]
fn live_output_nulls_against_the_offline_render_with_tempo_changes() {
    // 90 bpm from bar 5 and 3/4 from bar 6; the lead (stretched to the tempo where it plays)
    // in bar 7, after both
    let text = song_text(7, "\"stretch 120\"", 0.0).replacen(
        "bars = 8\n",
        "bars = 8\n\n[[tempo]]\nbar = 5\nbpm = 90.0\n\n[[signature]]\nbar = 6\nnum = 3\nden = 4\n",
        1,
    );
    let mut rig = Rig::new("null_tempo", &text);
    rig.ready(1);
    let song = rig.song(&text);
    assert!(!song.steady());
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    // bars 1-4 at 120 (8 s), bar 5 at 90 in 4/4 (2.667 s), bars 6-8 in 3/4 (2 s each)
    assert_eq!(r.audio[0].len() as f64 / SR > 8.0 + 8.0 / 3.0 + 6.0, true);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("null with tempo changes: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 15 * 48000);
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
    // the lead sounds in bar 7 (from 12.667 s), at the bar the tempo map puts it
    let at = |s: f64| (s * SR) as usize;
    let lead0 = song.bar_time(7.0);
    let cfg = RenderConfig { threads: 2, ..RenderConfig::new(&repo()) };
    let st = render_song(&song, &mut ed, &cfg, &RenderRequest { first: 1, last: 8, stems: true, master: false }).unwrap();
    let lead = &st.stems["lead"][0];
    let pre = rms(&lead[at(lead0 - 0.5)..at(lead0 - 0.05)]);
    let on = rms(&lead[at(lead0 + 0.05)..at(lead0 + 0.5)]);
    assert!(pre < 1e-6 && on > 1e-2, "the lead starts at bar 7: {pre} before, {on} after");
}

#[test]
fn live_output_nulls_with_one_sample_before_and_after_a_tempo_change() {
    // the lead sample (with a stretch edit) in bar 3 at 120 bpm and in bar 7 after 90 bpm from
    // bar 5 and 3/4 from bar 6: the clip in bar 7 plays the sample built at 90, not the one
    // built at 120 for bar 3
    let text = song_text(3, "\"stretch 120\"", 0.0).replacen(
        "bars = 8\n",
        "bars = 8\n\n[[tempo]]\nbar = 5\nbpm = 90.0\n\n[[signature]]\nbar = 6\nnum = 3\nden = 4\n",
        1,
    ) + "\n[[clips]]\ntrack = \"lead\"\nbars = [7, 7]\nsample = \"l\"\n";
    let mut rig = Rig::new("null_tempo_two", &text);
    rig.ready(1);
    let st = rig.player.status();
    // k, h, l and l built at 90 bpm
    assert_eq!((st.samples_done, st.samples_total), (4, 4));
    assert!(st.error.is_empty(), "{}", st.error);
    let song = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("null with one sample before and after a tempo change: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 15 * 48000);
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
}

#[test]
fn live_output_nulls_against_the_offline_render_with_stretched_clips() {
    // one sample (with a stretch edit) played by three clips: as built in bar 2, 1.5 times as
    // long from 0.1 s in at bar 3, and half as long in bar 7, after 90 bpm from bar 5 and 3/4
    // from bar 6 (built at 90 bpm, then stretched)
    let text = song_text(2, "\"stretch 120\"", 0.0).replacen(
        "bars = 8\n",
        "bars = 8\n\n[[tempo]]\nbar = 5\nbpm = 90.0\n\n[[signature]]\nbar = 6\nnum = 3\nden = 4\n",
        1,
    ) + "\n[[clips]]\ntrack = \"lead\"\nbars = [3, 4]\nsample = \"l\"\nstart = 0.1\nstretch = 1.5\n"
        + "\n[[clips]]\ntrack = \"lead\"\nbars = [7, 7]\nsample = \"l\"\nstretch = 0.5\n";
    let mut rig = Rig::new("null_stretch", &text);
    rig.ready(1);
    let st = rig.player.status();
    // k, h, l, l stretched at 120 bpm and l stretched at 90 bpm
    assert_eq!((st.samples_done, st.samples_total), (5, 5));
    assert!(st.error.is_empty(), "{}", st.error);
    let song = rig.song(&text);
    let mut ed = rig.editor();
    // the stretched builds keep the sample's pitch and change its length
    let plain = ed.sample(&song, "l").unwrap().data.frames() as f64;
    let long = ed.sample(&song, "l~1500000").unwrap().data.frames() as f64;
    assert!((long - 1.5 * plain).abs() <= 1.0, "{long} frames for {plain} stretched 1.5 times");
    // the clip in bar 7: the sample's stretch edit at 90 bpm (4/3 as long), then half as long
    let half = songrender::SampleSource::get(&mut ed, &song.at_bpm(90.0), "l~500000").unwrap().data.frames() as f64;
    assert!((half - 0.5 * 4.0 / 3.0 * plain).abs() <= 2.0, "{half} frames for {plain} at 90 bpm, stretched 0.5 times");
    let r = render(&song, &mut ed, true);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("null with stretched clips: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 15 * 48000);
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
    // the stretched clip at bar 3 sounds past where the plain sample (1 s, less 0.1 s) ends
    let cfg = RenderConfig { threads: 2, ..RenderConfig::new(&repo()) };
    let stems = render_song(&song, &mut ed, &cfg, &RenderRequest { first: 1, last: 8, stems: true, master: false }).unwrap();
    let lead = &stems.stems["lead"][0];
    let at = |s: f64| (s * SR) as usize;
    let b3 = song.bar_time(3.0);
    let tail = rms(&lead[at(b3 + 0.95)..at(b3 + 1.2)]);
    assert!(tail > 1e-3, "the stretched clip still plays 1 s in: {tail}");
}

#[test]
fn live_output_nulls_against_the_offline_render_with_a_tempo_ramp() {
    // 120 BPM, a step to 90 at bar 4, a ramp 90 -> 150 over bars 4-6; the lead (stretched to the
    // tempo where it starts) in bar 5, inside the ramp; 3/4 from bar 5
    let text = song_text(5, "\"stretch 120\"", 0.0).replacen(
        "bars = 8\n",
        "bars = 8\n\n[[tempo]]\nbar = 4\nbpm = 90.0\n\n[[tempo]]\nbar = 7\nbpm = 150.0\nramp = true\n\n[[signature]]\nbar = 5\nnum = 3\nden = 4\n",
        1,
    );
    let mut rig = Rig::new("null_ramp", &text);
    rig.ready(1);
    let song = rig.song(&text);
    assert!(song.timing().has_ramps());
    // bar 5: 3 bars at 120 (6 s) + 4 beats from 90 over the 10-beat ramp: 60 / k ln(1 + 4 k / 90)
    let k: f64 = 60.0 / 10.0;
    let bar5 = 6.0 + 60.0 / k * (4.0 * k / 90.0).ln_1p();
    assert!((song.bar_time(5.0) - bar5).abs() < 1e-12);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("null with a tempo ramp: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 12 * 48000);
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
    // the lead sounds from bar 5, where the ramped tempo map puts it
    let at = |s: f64| (s * SR) as usize;
    let cfg = RenderConfig { threads: 2, ..RenderConfig::new(&repo()) };
    let st = render_song(&song, &mut ed, &cfg, &RenderRequest { first: 1, last: 8, stems: true, master: false }).unwrap();
    let lead = &st.stems["lead"][0];
    let pre = rms(&lead[at(bar5 - 0.5)..at(bar5 - 0.05)]);
    let on = rms(&lead[at(bar5 + 0.05)..at(bar5 + 0.5)]);
    assert!(pre < 1e-6 && on > 1e-2, "the lead starts at bar 5: {pre} before, {on} after");
}

#[test]
fn live_output_nulls_against_the_offline_render() {
    let text = v1();
    let mut rig = Rig::new("null", &text);
    rig.ready(1);
    let song = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    let p = r.master_params.unwrap();
    let (g, c, known) = rig.player.master_settings();
    assert!(known);
    assert_eq!((g, c), (p.gain_db, p.ceiling_db), "the live master takes the render's gain and ceiling");
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    // LIVE_DUMP=<folder>: write both, for a look when they differ
    if let Ok(dump) = std::env::var("LIVE_DUMP") {
        let l: Vec<f32> = out.iter().step_by(2).copied().collect();
        let rr: Vec<f32> = out.iter().skip(1).step_by(2).copied().collect();
        songrender::samples::write_wav(&std::path::Path::new(&dump).join("live.wav"), [&l, &rr], 32).unwrap();
        songrender::samples::write_wav(&std::path::Path::new(&dump).join("offline.wav"), [&r.audio[0], &r.audio[1]], 32).unwrap();
        songrender::samples::write_wav(&std::path::Path::new(&dump).join("premaster.wav"), [&r.premaster[0], &r.premaster[1]], 32).unwrap();
    }
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("null: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 15 * 48000);
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
}

#[test]
fn every_play_starts_as_the_offline_render_whatever_ran_before() {
    // the lead through a sample-and-hold at a third of the rate (its count runs on while
    // stopped) and a delay and the reverb (their tails ring on after a stop)
    let text = song_text(2, "", 0.0).replace(
        r#"fx = ["eq lowcut 80Hz"]"#,
        r#"fx = ["eq lowcut 80Hz", "crush 10 rate=16kHz mix=50%", "delay 1/8 feedback=25% wet=15%"]
sends = { verb = -6.0 }"#,
    );
    let mut rig = Rig::new("replay", &text);
    rig.ready(1);
    let song = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    rig.player.set_loop(0, 0);
    let lat = rig.latency();
    // bars 1 to 3: the lead in bar 2 and its tails; stopped for 1, 2 and 3 blocks before the
    // plays, so the sample-and-hold's count of three can't line up by chance every time
    for (k, stopped) in [1, 2, 3].into_iter().enumerate() {
        // stopped: the devices run on (tails ring out, counters count)
        rig.align(stopped);
        rig.player.seek(0);
        rig.player.play();
        let out = rig.run(6 * 48000 + lat + PLAY_FADE, SIZES);
        rig.player.stop();
        // the first play comes out of silence; the others while the tails ring, which fade out
        // over the 240 frames before the play starts
        let wait = if k == 0 { 0 } else { PLAY_FADE };
        if wait > 0 {
            assert!(out[..2 * wait].iter().any(|v| *v != 0.0), "play {}: no tail to fade", k + 1);
            assert_eq!(&out[2 * (wait - 1)..2 * wait], &[0.0, 0.0], "play {}: the tail fades to silence", k + 1);
        }
        let (worst, first, n) = compare(&out, lat + wait, &r.audio);
        assert!(n >= 6 * 48000, "{n}");
        assert!(rms(&out[2 * (lat + 2 * 48000)..2 * (lat + 4 * 48000)]) > 1e-3, "play {}: the lead is silent", k + 1);
        assert_eq!(worst, 0.0, "play {} (after {stopped} blocks stopped) differs from offline from frame {first:?}", k + 1);
    }
}

#[test]
fn note_pan_and_fine_pitch_play_live_as_offline() {
    // a note clip with pan and fine-pitch marks, a slide among them; played 30 dB down
    let text = format!(
        "{}\n[[clips]]\ntrack = \"lead\"\nbars = [2, 3]\nsample = \"l\"\nnotes = \"1p50 . 3c50 . | ~5p-100c-30 . 1v90p25 .\"\noctave = 4\n",
        v1()
    );
    let mut rig = Rig::new("marks", &text);
    rig.ready(1);
    let song = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    // offline, the marks are heard on the lead's stem: the p50 note is 6 dB down on the left
    let cfg = songrender::render::RenderConfig { threads: 2, ..songrender::render::RenderConfig::new(&repo()) };
    let req = songrender::render::RenderRequest { first: 2, last: 2, stems: true, master: false };
    let stem = songrender::render::render_song(&song, &mut ed, &cfg, &req).unwrap().stems["lead"].clone();
    let side = |c: usize, a: f64, b: f64| -> f64 {
        let (a, b) = ((a * SR) as usize, (b * SR) as usize);
        (stem[c][a..b].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / (b - a) as f64).sqrt()
    };
    let (l, rr) = (side(0, 0.1, 0.9), side(1, 0.1, 0.9));
    assert!((l / rr - 0.5).abs() < 0.01, "p50: left {l:.4}, right {rr:.4}");
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak <= 0.1, "test audio stays at -20 dBFS or below: peak {peak}");
    let g = 10f32.powf(-30.0 / 20.0);
    let want = [r.audio[0].iter().map(|v| v * g).collect::<Vec<f32>>(), r.audio[1].iter().map(|v| v * g).collect::<Vec<f32>>()];
    let (worst, first, n) = compare(&out, lat, &want);
    println!("marks: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 15 * 48000);
    assert!(worst < 1e-6, "live and offline differ by {worst:e} from frame {first:?}");
}

#[test]
fn an_edit_plays_from_the_next_bar_with_state_kept() {
    let mut rig = Rig::new("bar", &v1());
    rig.ready(1);
    let (gain, ceiling, _) = rig.player.master_settings();
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    // play to 3.4 bars (6.8 s), then move the lead from bar 7 to bar 6
    let lat = rig.latency();
    let mut out = vec![];
    while rig.timeline() < (6.8 * SR) as i64 {
        out.extend(rig.run(480, &[480]));
    }
    let at = rig.timeline();
    let v2 = song_text(6, "", 0.0);
    rig.change(&v2);
    out.extend(rig.run(480, &[480]));
    let pending = rig.player.eng.pending_at.load(Ordering::Relaxed);
    let bar4 = (6.0 * SR) as i64; // bar 4 starts at 6 s
    let bar5 = (8.0 * SR) as i64;
    println!("edit at frame {at}, switch at {pending} ({:.0} ms later)", (pending - at) as f64 / SR * 1000.0);
    assert_eq!(pending, bar5, "the switch waits for the next bar line at least 100 ms ahead (bar 4 was at {bar4})");
    assert!(pending - at >= (0.1 * SR) as i64);
    let song2 = rig.song(&v2);
    let mut ed = rig.editor();
    let r2 = render(&song2, &mut ed, false);
    let r1 = render(&rig.song(&v1()), &mut ed, false);
    let total = r2.premaster[0].len() + lat;
    out.extend(rig.run(total - out.len() / 2, SIZES));
    assert_eq!(rig.player.status().live_version, 2);
    // the lead is in bar 6 in v2 and bar 7 in v1, both after the switch: the whole output is
    // v2's render, and the devices that were kept carried their state across the switch
    let want = master_fixed(&r2.premaster, gain, ceiling);
    if let Ok(dump) = std::env::var("LIVE_DUMP") {
        let l: Vec<f32> = out.iter().step_by(2).copied().collect();
        let rr: Vec<f32> = out.iter().skip(1).step_by(2).copied().collect();
        songrender::samples::write_wav(&std::path::Path::new(&dump).join("edit_live.wav"), [&l, &rr], 32).unwrap();
        songrender::samples::write_wav(&std::path::Path::new(&dump).join("edit_want.wav"), [&want[0], &want[1]], 32).unwrap();
        songrender::samples::write_wav(&std::path::Path::new(&dump).join("edit_pre2.wav"), [&r2.premaster[0], &r2.premaster[1]], 32).unwrap();
    }
    let (worst, first, n) = compare(&out, lat, &want);
    println!("after the switch: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert_eq!(worst, 0.0, "differs from v2's render from frame {first:?}");
    // and the edit made a difference
    let old = master_fixed(&r1.premaster, gain, ceiling);
    let (d, _, _) = compare(&out, lat, &old);
    assert!(d > 0.01, "v1 and v2 should differ in bars 6 and 7");
}

#[test]
fn faders_change_at_once() {
    let mut rig = Rig::new("fader", &v1());
    rig.ready(1);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let a = rig.run(48000, SIZES);
    let at = rig.timeline();
    rig.change(&song_text(7, "", -60.0));
    // peaks from before the change, and the fader's 30 ms glide
    let _ = rig.run(1920, &[480]);
    let _ = rig.player.levels();
    let b = rig.run(4800, &[480]);
    // the graph waits for the bar; the fader doesn't
    let pending = rig.player.eng.pending_at.load(Ordering::Relaxed);
    assert!(pending > at + 1920 + 4800, "this test needs the switch after the window it measures");
    let kick = rig.player.levels()["outputs"]["kick"].as_f64().unwrap();
    assert!(kick < 0.01, "kick at -60 dB still peaks {kick}");
    assert!(rms(&b[2 * 2400..]) < rms(&a) * 0.9, "the mix should drop with the kick down");
}

#[test]
fn only_changed_samples_build_again() {
    let mut rig = Rig::new("rebuild", &v1());
    rig.ready(1);
    // a clip move builds nothing
    rig.change(&song_text(6, "", 0.0));
    rig.ready(2);
    assert_eq!(rig.player.status().last_built, 0);
    // an edit on the lead's sample builds that sample only
    rig.change(&song_text(6, "\"normalize -9\"", 0.0));
    rig.ready(3);
    let st = rig.player.status();
    assert_eq!(st.last_built, 1, "{st:?}");
}

#[test]
fn meters_and_solo_inside_groups() {
    let mut rig = Rig::new("solo", &v1());
    rig.ready(1);
    rig.player.play();
    let _ = rig.run(24000, SIZES);
    let lv = rig.player.levels();
    for t in ["kick", "hat", "drums", "verb"] {
        assert!(lv["outputs"][t].as_f64().unwrap() > 1e-3, "{t} has no level: {lv}");
    }
    assert!(lv["master"].as_f64().unwrap() > 1e-3);
    // solo the hat, inside the drums group: the kick goes quiet, the group and the hat's return play
    rig.player.set_solo(vec!["hat".into()]);
    let _ = rig.run(4800, SIZES);
    let _ = rig.player.levels();
    let _ = rig.run(24000, SIZES);
    let lv = rig.player.levels();
    assert_eq!(lv["outputs"]["kick"].as_f64().unwrap(), 0.0, "{lv}");
    assert_eq!(lv["outputs"]["lead"].as_f64().unwrap(), 0.0, "{lv}");
    for t in ["hat", "drums", "verb"] {
        assert!(lv["outputs"][t].as_f64().unwrap() > 1e-3, "{t} quiet under the hat's solo: {lv}");
    }
    // the solo holds across a graph switch
    rig.change(&song_text(6, "", 0.0));
    rig.wait("v2", |p| p.status().live_version >= 2);
    rig.player.play();
    let _ = rig.run(24000, SIZES);
    let lv = rig.player.levels();
    assert_eq!(lv["outputs"]["kick"].as_f64().unwrap(), 0.0, "{lv}");
    rig.player.set_solo(vec![]);
    let _ = rig.run(4800, SIZES);
    let _ = rig.player.levels();
    let _ = rig.run(24000, SIZES);
    assert!(rig.player.levels()["outputs"]["kick"].as_f64().unwrap() > 1e-3);
}

#[test]
fn a_new_song_plays_once_and_restarts_on_play() {
    let mut rig = Rig::new("play_once", &v1());
    rig.ready(1);
    let end = (16.0 * SR) as u64;
    assert_eq!(rig.player.ui.loop_b.load(Ordering::Relaxed), 0);
    rig.player.seek(end - 480);
    rig.player.play();
    let _ = rig.run((5.0 * SR) as usize, SIZES);
    assert!(!rig.player.ui.playing.load(Ordering::Relaxed));
    assert_eq!(rig.player.ui.pos.load(Ordering::Relaxed), end);
    rig.player.play();
    let _ = rig.run(4800, SIZES);
    assert!(rig.player.ui.playing.load(Ordering::Relaxed));
    assert!(rig.player.ui.pos.load(Ordering::Relaxed) < end);
}

#[test]
fn transport_seek_and_loop() {
    let mut rig = Rig::new("transport", &v1());
    rig.ready(1);
    let bar = (2.0 * SR) as u64;
    rig.player.set_loop(2 * bar, 3 * bar);
    rig.player.seek(2 * bar);
    rig.player.play();
    let mut lo = i64::MAX;
    let mut hi = 0;
    for _ in 0..400 {
        let _ = rig.run(480, &[480]);
        let p = rig.player.eng.position.load(Ordering::Relaxed);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    // 4 s of playing in a 2 s loop: the position stays in bar 3
    assert!(lo >= 2 * bar as i64 - 480 && hi < 3 * bar as i64, "{lo}..{hi}");
    assert_eq!(rig.player.ui.loop_a.load(Ordering::Relaxed), 2 * bar);
    rig.player.stop();
    let _ = rig.run(4800, SIZES);
    assert!(!rig.player.ui.playing.load(Ordering::Relaxed));
    rig.player.seek(5 * bar);
    let _ = rig.run(480, &[480]);
    assert_eq!(rig.player.ui.pos.load(Ordering::Relaxed), 5 * bar);
}

#[test]
fn a_song_with_no_master_level_says_why_and_tries_again_after_an_edit() {
    // no tempo: the whole-song render can't run, so no master level comes
    let no_tempo = v1().replacen("bpm = 120.0\n", "", 1);
    assert_ne!(no_tempo, v1());
    let mut rig = Rig::new("no_master", &no_tempo);
    rig.wait("the master level or why there is none", |p| p.status().master_error.is_some());
    assert!(rig.player.status().master_db.is_none());
    // the next edit gives it a tempo: the render runs again and finds the level
    rig.change(&v1());
    rig.ready(2);
    assert!(rig.player.status().master_db.is_some());
}

#[test]
fn live_output_nulls_against_the_offline_render_with_a_crossfade() {
    // two clips of one sample overlap over bar 3 (half a bar apart) with equal-power fades,
    // across a tempo change at bar 3
    let text = song_text(2, "", 0.0).replacen("bars = 8\n", "bars = 8\n\n[[tempo]]\nbar = 3\nbpm = 90.0\n", 1)
        + "\n[[clips]]\ntrack = \"lead\"\nbars = [2, 3]\nsample = \"l\"\nloop = true\nfade_out_ms = 1500.0\nfade_curve = \"equal_power\"\n"
        + "\n[[clips]]\ntrack = \"lead\"\nbars = [3, 4]\nbeat = 3.0\nsample = \"l\"\nloop = true\nfade_in_ms = 1500.0\nfade_curve = \"equal_power\"\n";
    let mut rig = Rig::new("null_crossfade", &text);
    rig.ready(1);
    let st = rig.player.status();
    assert!(st.error.is_empty(), "{}", st.error);
    let song = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("null with a crossfade: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(n > 15 * 48000);
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
    // the equal-power fades are in the render: the same song with straight fades sounds different
    let straight = rig.song(&text.replace("equal_power", "linear"));
    let r2 = render(&straight, &mut ed, true);
    let diff = r.audio[0].iter().zip(&r2.audio[0]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    assert!(diff > 1e-3, "equal power and straight fades differ by {diff}");
}
