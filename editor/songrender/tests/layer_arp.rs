//! Layer and split tracks and the channel arpeggiator through the mapping and the offline render
//! (docs/model.md, "Layer tracks" and "Arpeggiator"): the arpeggio lands on the beats and pitches
//! of the song's tempo, a seed repeats the random run, a split sends each child only its keys, a
//! layer plays like the same notes on the child, and the live arpeggiator and the mapping play
//! the same run. Test audio is the built-in synth at -20 dB.
//!
//! Run: cargo test --release -p music-songrender --test layer_arp

use engine::arp::{ArpLive, ArpSpec, Mode};
use engine::clip::AudioData;
use engine::device::Event;
use music_model::song::Song;
use songrender::mapping::{map_song, Ids, MapOptions};
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, RenderConfig, RenderRequest};
use std::path::Path;
use std::sync::Arc;

const SR: f64 = 48000.0;

struct Nothing;

impl SampleSource for Nothing {
    fn get(&mut self, _: &Song, _: &str) -> Result<Arc<Built>, String> {
        Ok(Arc::new(Built { data: Arc::new(AudioData::silence(480)), slices: vec![] }))
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(60.0))
    }
}

/// A song in C major at 120 bpm with `extra` song-level tables (tempo changes), two synths `s1` and
/// `s2` (a sine at -20 dB) and the tracks and clips in `body`.
fn song(extra: &str, body: &str) -> Song {
    let id = |n: &str| music_model::builtin::params("synth").into_iter().find(|q| q.name == n).unwrap().id;
    let plug = |k: &str| {
        format!(
            "[plugins.{k}]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\nparams = [\n  {{ id = {}, name = \"A shape\", value = 0.0 }},\n  {{ id = {}, name = \"Gain\", value = -20.0 }},\n]\n\n",
            id("A shape"),
            id("Gain")
        )
    };
    let text = format!("[song]\nname = \"la\"\nbpm = 120.0\nkey = \"C major\"\nbars = 4\n\n{extra}{}{}{body}", if body.contains("\"s1\"") { plug("s1") } else { String::new() }, if body.contains("\"s2\"") { plug("s2") } else { String::new() });
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

const CHORD: &str = "1 . . . ; 3 . . . ; 5 . . .";

fn clip(track: &str, bars: &str, notes: &str, extra: &str) -> String {
    format!("\n[[clips]]\ntrack = \"{track}\"\nbars = [{bars}]\nsample = \"\"\nnotes = \"{notes}\"\noctave = 4\n{extra}")
}

fn lead(arp: &str) -> String {
    format!("[[tracks]]\nname = \"lead\"\ninstrument = \"s1\"\n{arp}\n")
}

/// (start frame, key, length, velocity) of every note a track plays, in time order.
fn notes(s: &Song, track: &str) -> Vec<(i64, u8, u64, f32)> {
    let mut ids = Ids::new();
    let m = map_song(s, &mut ids, &mut Nothing, &MapOptions::default(), &|_| false).unwrap_or_else(|e| panic!("{e}"));
    let n = m.spec.nodes.iter().find(|n| n.name == track).unwrap();
    let mut out: Vec<(i64, u8, u64, f32)> = n.clips.notes.iter().flat_map(|c| c.notes.iter().map(move |x| (c.start + x.start as i64, x.key, x.length, x.velocity))).collect();
    out.sort_by_key(|x| (x.0, x.1));
    out
}

fn map_arp(s: &Song, track: &str) -> bool {
    let mut ids = Ids::new();
    let m = map_song(s, &mut ids, &mut Nothing, &MapOptions::default(), &|_| false).unwrap();
    m.spec.nodes.iter().find(|n| n.name == track).unwrap().arp.is_some()
}

#[test]
fn the_arpeggio_lands_on_the_beats_and_pitches() {
    let s = song("", &format!("{}{}", lead("arp = { mode = \"up\", rate = \"1/8\", gate = 0.5, octaves = 1 }"), clip("lead", "1, 1", CHORD, "")));
    let n = notes(&s, "lead");
    // 120 bpm: an eighth is a quarter second, 12000 frames; the gate is half of it
    let want: Vec<(i64, u8)> = (0..8).map(|i| (i * 12000, [60, 64, 67][i as usize % 3])).collect();
    assert_eq!(n.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), want);
    assert!(n.iter().all(|x| x.2 == 6000), "{n:?}");
    assert!(map_arp(&s, "lead"), "the live input of the track goes through the arpeggiator too");
}

#[test]
fn the_grid_follows_a_tempo_change() {
    // bar 2 plays at 60 bpm: a quarter is 48000 frames there, 24000 in bar 1
    let s = song("[[tempo]]\nbar = 2\nbpm = 60.0\n\n", &format!("{}{}", lead("arp = { mode = \"up\", rate = \"1/4\", gate = 0.5, octaves = 1 }"), clip("lead", "1, 2", CHORD, "")));
    let n = notes(&s, "lead");
    let starts: Vec<i64> = n.iter().map(|x| x.0).collect();
    assert_eq!(starts, [0, 24000, 48000, 72000, 96000, 144000, 192000, 240000]);
    let keys: Vec<u8> = n.iter().map(|x| x.1).collect();
    assert_eq!(keys, [60, 64, 67, 60, 64, 67, 60, 64]);
    let lens: Vec<u64> = n.iter().map(|x| x.2).collect();
    assert_eq!(lens, [12000, 12000, 12000, 12000, 24000, 24000, 24000, 24000]);
}

#[test]
fn the_grid_follows_a_tempo_ramp() {
    let s = song("[[tempo]]\nbar = 2\nbpm = 60.0\n\n[[tempo]]\nbar = 4\nbpm = 180.0\nramp = true\n\n", &format!("{}{}", lead("arp = { mode = \"up\", rate = \"1/8\", gate = 1.0, octaves = 1 }"), clip("lead", "1, 3", CHORD, "")));
    let n = notes(&s, "lead");
    let t = s.tempo_map(SR);
    for (k, x) in n.iter().enumerate() {
        let want = t.frame_of_beat(k as f64 * 0.5).round() as i64;
        assert_eq!(x.0, want, "step {k}");
    }
    // the steps get closer where the tempo climbs: the ramp starts at 60 bpm on bar 2 and reaches 180 on bar 4
    let gap = |k: usize| n[k + 1].0 - n[k].0;
    assert_eq!(gap(0), 12000, "120 bpm before the ramp");
    assert!(gap(8) > gap(15) && gap(15) > gap(n.len() - 2), "the gaps shrink as the ramp climbs: {} {} {}", gap(8), gap(15), gap(n.len() - 2));
    // a full gate ends each note where the next begins
    for w in n.windows(2) {
        assert_eq!(w[0].0 + w[0].2 as i64, w[1].0);
    }
}

#[test]
fn every_mode_and_the_octave_range() {
    let run = |arp: &str, chord: &str| -> Vec<u8> {
        let s = song("", &format!("{}{}", lead(arp), clip("lead", "1, 1", chord, "")));
        notes(&s, "lead").iter().map(|x| x.1).collect()
    };
    let at = "rate = \"1/8\", gate = 0.5";
    assert_eq!(run(&format!("arp = {{ mode = \"up\", {at}, octaves = 2 }}"), "1 . . . ; 3 . . ."), [60, 64, 72, 76, 60, 64, 72, 76]);
    assert_eq!(run(&format!("arp = {{ mode = \"down\", {at}, octaves = 1 }}"), CHORD), [67, 64, 60, 67, 64, 60, 67, 64]);
    assert_eq!(run(&format!("arp = {{ mode = \"updown\", {at}, octaves = 1 }}"), CHORD), [60, 64, 67, 64, 60, 64, 67, 64]);
    // played: the order of the voices of the note text
    assert_eq!(run(&format!("arp = {{ mode = \"played\", {at}, octaves = 1 }}"), "5 . . . ; 1 . . . ; 3 . . ."), [67, 60, 64, 67, 60, 64, 67, 60]);
}

#[test]
fn a_new_chord_starts_the_run_again() {
    // two chords with a rest between: each run starts on its lowest note
    let s = song("", &format!("{}{}", lead("arp = { mode = \"up\", rate = \"1/4\", gate = 0.5, octaves = 1 }"), clip("lead", "1, 1", "1 . - - ; 3 . - - ; 5 . - - ", "") + &clip("lead", "2, 2", "3 . . . ; 5 . . .", "")));
    let n = notes(&s, "lead");
    // bar 1 holds the chord for 2 beats: steps at beats 0 and 1
    assert_eq!(n.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), [(0, 60), (24000, 64), (96000, 64), (120000, 67), (144000, 64), (168000, 67)]);
}

#[test]
fn the_random_run_repeats_with_its_seed() {
    let make = |seed: u32| song("", &format!("{}{}", lead(&format!("arp = {{ mode = \"random\", rate = \"1/16\", gate = 0.5, octaves = 2, seed = {seed} }}")), clip("lead", "1, 2", CHORD, "")));
    let a = notes(&make(5), "lead");
    assert_eq!(a, notes(&make(5), "lead"), "the same seed gives the same run");
    assert_ne!(a, notes(&make(6), "lead"), "another seed gives another run");
    let keys: std::collections::HashSet<u8> = a.iter().map(|x| x.1).collect();
    assert!(keys.len() > 3, "the run uses the notes and both octaves: {keys:?}");
    assert!(a.iter().all(|x| [60, 64, 67, 72, 76, 79].contains(&x.1)));
    // and the audio repeats: two renders of the song are the same samples
    let cfg = RenderConfig { genres: Path::new(".").to_path_buf(), threads: 0 };
    let req = RenderRequest { first: 1, last: 1, stems: false, master: false };
    let r1 = render_song(&make(5), &mut Nothing, &cfg, &req).unwrap().audio;
    let r2 = render_song(&make(5), &mut Nothing, &cfg, &req).unwrap().audio;
    assert!(r1[0].iter().any(|v| v.abs() > 1e-3), "the arpeggio sounds");
    assert!(r1[0].iter().chain(&r1[1]).all(|v| v.abs() <= 0.1 + 1e-6), "test audio stays at -20 dBFS");
    assert_eq!(r1, r2);
}

const SPLIT_NOTES: &str = "1 3 5 1' ; 3 . . .";

fn split(extra: &str) -> Song {
    let tracks = "[[tracks]]\nname = \"bass\"\ninstrument = \"s1\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"s2\"\n\n";
    let stack = format!("[[tracks]]\nname = \"keys\"\nlayer = [{extra}]\n");
    song("", &format!("{tracks}{stack}{}", clip("keys", "1, 1", SPLIT_NOTES, "")))
}

#[test]
fn a_split_sends_each_child_only_its_keys() {
    // octave 4: 1 3 5 1' = 60 64 67 72, and the second voice holds 64
    let s = split("{ track = \"bass\", high = 65 }, { track = \"lead\", low = 66 }");
    let bass: Vec<u8> = notes(&s, "bass").iter().map(|x| x.1).collect();
    let lead: Vec<u8> = notes(&s, "lead").iter().map(|x| x.1).collect();
    assert_eq!(bass, [60, 64, 64]);
    assert_eq!(lead, [67, 72]);
    // the layer track plays nothing itself
    assert!(notes(&s, "keys").is_empty());
    // both children: the same notes twice
    let s = split("{ track = \"bass\" }, { track = \"lead\" }");
    assert_eq!(notes(&s, "bass"), notes(&s, "lead"));
    assert_eq!(notes(&s, "bass").len(), 5);
}

#[test]
fn the_velocity_range_and_level_apply_per_child() {
    let text = |extra: &str| {
        let tracks = "[[tracks]]\nname = \"soft\"\ninstrument = \"s1\"\n\n[[tracks]]\nname = \"hard\"\ninstrument = \"s2\"\n\n";
        song("", &format!("{tracks}[[tracks]]\nname = \"keys\"\nlayer = [{extra}]\n{}", clip("keys", "1, 1", "1v30 3v120 5v60 .", "")))
    };
    let s = text("{ track = \"soft\", vel_high = 64, db = -6.0 }, { track = \"hard\", vel_low = 65 }");
    let soft = notes(&s, "soft");
    let hard = notes(&s, "hard");
    assert_eq!(soft.iter().map(|x| x.1).collect::<Vec<_>>(), [60, 67]);
    assert_eq!(hard.iter().map(|x| x.1).collect::<Vec<_>>(), [64]);
    let g = 10f32.powf(-6.0 / 20.0);
    assert!((soft[0].3 - 30.0 / 127.0 * g).abs() < 1e-5 && (soft[1].3 - 60.0 / 127.0 * g).abs() < 1e-5, "{soft:?}");
    assert!((hard[0].3 - 120.0 / 127.0).abs() < 1e-5, "{hard:?}");
}

#[test]
fn a_layer_plays_like_the_same_notes_on_the_child() {
    let cfg = RenderConfig { genres: Path::new(".").to_path_buf(), threads: 0 };
    let req = RenderRequest { first: 1, last: 1, stems: false, master: false };
    let layered = song("", &format!("[[tracks]]\nname = \"lead\"\ninstrument = \"s1\"\nvolume_db = -3.0\n\n[[tracks]]\nname = \"keys\"\nlayer = [{{ track = \"lead\" }}]\n{}", clip("keys", "1, 1", "1 3 5 1'", "")));
    let direct = song("", &format!("[[tracks]]\nname = \"lead\"\ninstrument = \"s1\"\nvolume_db = -3.0\n{}", clip("lead", "1, 1", "1 3 5 1'", "")));
    let a = render_song(&layered, &mut Nothing, &cfg, &req).unwrap().audio;
    let b = render_song(&direct, &mut Nothing, &cfg, &req).unwrap().audio;
    assert!(a[0].iter().any(|v| v.abs() > 1e-3), "the layer sounds");
    assert_eq!(a, b, "a layer with one child null-tests against the same clip on the child");
}

#[test]
fn a_child_keeps_its_own_clips_and_a_muted_layer_sends_nothing() {
    let s = song("", &format!("[[tracks]]\nname = \"lead\"\ninstrument = \"s1\"\n\n[[tracks]]\nname = \"keys\"\nlayer = [{{ track = \"lead\" }}]\n{}{}", clip("keys", "1, 1", "1 . . .", ""), clip("lead", "2, 2", "5 . . .", "")));
    assert_eq!(notes(&s, "lead").iter().map(|x| x.1).collect::<Vec<_>>(), [60, 67]);
    let muted = Song::loads(&s.dumps().replace("name = \"keys\"\n", "name = \"keys\"\nmute = true\n"), None).unwrap();
    assert_eq!(notes(&muted, "lead").iter().map(|x| x.1).collect::<Vec<_>>(), [67]);
}

#[test]
fn a_child_arpeggiates_the_notes_the_layer_sends() {
    let s = song("", &format!("[[tracks]]\nname = \"lead\"\ninstrument = \"s1\"\narp = {{ mode = \"up\", rate = \"1/4\", gate = 0.5, octaves = 1 }}\n\n[[tracks]]\nname = \"keys\"\nlayer = [{{ track = \"lead\", low = 62 }}]\n{}", clip("keys", "1, 1", CHORD, "")));
    // of the chord C E G only E and G pass the split
    assert_eq!(notes(&s, "lead").iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), [(0, 64), (24000, 67), (48000, 64), (72000, 67)]);
}

/// The live arpeggiator and the mapping make the same run from the same held notes, through a
/// tempo change and a ramp: live input at a place of the song plays what the clip would.
#[test]
fn live_input_and_a_clip_play_the_same_arpeggio() {
    for (mode, rate) in [(Mode::Up, "1/8"), (Mode::Random, "1/16"), (Mode::UpDown, "1/8t"), (Mode::Down, "1/4d")] {
        let name = mode.name();
        let seed = if mode == Mode::Random { ", seed = 9" } else { "" };
        let arp = format!("arp = {{ mode = \"{name}\", rate = \"{rate}\", gate = 0.6, octaves = 2{seed} }}");
        let s = song("[[tempo]]\nbar = 2\nbpm = 90.0\n\n[[tempo]]\nbar = 3\nbpm = 150.0\nramp = true\n\n[[tempo]]\nbar = 4\nbpm = 100.0\n\n", &format!("{}{}", lead(&arp), clip("lead", "1, 4", CHORD, "")));
        let want = notes(&s, "lead");
        assert!(want.len() > 8, "{name}: {want:?}");
        // the same notes held live from frame 0, in blocks of 333 frames
        let spec = ArpSpec { mode, rate: engine::arp::parse_rate(rate).unwrap(), gate: 0.6, octaves: 2, seed: 9 };
        let tempo = s.tempo_map(SR);
        let mut live = ArpLive::new(spec);
        for key in [60u8, 64, 67] {
            live.input(&Event::NoteOn { offset: 0, key, velocity: 1.0, channel: 0, id: key as u32 });
        }
        let mut ons: Vec<(i64, u8)> = vec![];
        let mut offs: Vec<i64> = vec![];
        let end = want.last().unwrap().0 + 100;
        let mut t = 0i64;
        while t < end {
            live.run(&tempo, Some(t), 333, &mut |e| match e {
                Event::NoteOn { offset, key, .. } => ons.push((t + offset as i64, key)),
                Event::NoteOff { offset, .. } => offs.push(t + offset as i64),
                _ => {}
            });
            t += 333;
        }
        assert_eq!(ons, want.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), "{name}: starts and keys");
        let ends: Vec<i64> = want.iter().map(|x| x.0 + x.2 as i64).collect();
        assert_eq!(&offs[..ends.len() - 1], &ends[..ends.len() - 1], "{name}: ends");
    }
}
