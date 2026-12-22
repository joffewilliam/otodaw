//! Recording through the live player as the app wires it (docs/recording.md, "In the app"): the
//! player's port ticks the input clock through `AudioHook`, the controller runs the sessions,
//! and `take_lines` puts the takes in the song through the command layer. The input is
//! simulated and deterministic: input frame f holds `signal(f)`, delivered right after each
//! output callback, so a take's first frame says exactly which input frame it began at.
//!
//! Run: cargo test -p music-editor-core --test recording

mod common;
use common::live::*;
use editor_core::recording::{bar_range, take_lines, Controller, Event, HookItem, InputParts, Request, METRO_DEV};
use music_model::timing::Timing;
use recording::ring::frame_ring;
use recording::writer::read_take;
use recording::{sync_channel, ChannelMap, InputProcessor, LatencyState, Take};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 120 BPM: 2 s, 96000 frames a bar.
const BAR: i64 = 96000;
const BLOCK: usize = 256;

const SONG: &str = r#"[song]
name = "live"
bpm = 120.0
key = "C minor"
bars = 8

[[tracks]]
name = "vox"
"#;

/// What the performer plays: a fixed noise, different on every frame.
fn signal(f: u64) -> f32 {
    // splitmix64: no two nearby frames hold nearly the same run of values
    let mut z = f.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.5
}

struct R {
    rig: Rig,
    ctl: Controller,
    proc: InputProcessor,
    /// Output frames played, and input frames delivered.
    out: u64,
    inp: u64,
    feed: bool,
    events: Vec<Event>,
    lat: Arc<LatencyState>,
    samples: PathBuf,
    tempo: editor_core::recording::Tempo,
}

impl R {
    fn new(tag: &str) -> R {
        R::with(tag, ChannelMap::Stereo { left: 0, right: 1 })
    }

    fn with(tag: &str, map: ChannelMap) -> R {
        R::on_song(tag, map, SONG)
    }

    fn on_song(tag: &str, map: ChannelMap, text: &str) -> R {
        // a project folder (`live/live.song.toml`), so `samples/<file>` resolves as in the app
        let dir = folder(tag).join("live");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("live.song.toml");
        std::fs::write(&path, text).unwrap();
        let (player, port) = editor_core::playback::Player::start(&repo(), &dir.join("tools"), &dir.join("cache"), 2).unwrap();
        let rig = Rig { dir, path, player, port, version: 1, fed: 0 };
        rig.player.open(&rig.path.clone(), 1, rig.song(text));
        let (cap_p, cap_c, _) = frame_ring(48000 * 20);
        let (mon_p, mon_c, _) = frame_ring(48000);
        let proc = InputProcessor::new(48000, 48000, 2, map, cap_p, mon_p).unwrap();
        let received = proc.received();
        let (sync, reader) = sync_channel(received.clone(), 1 << 16, BLOCK);
        let lat = LatencyState::new(48000.0);
        rig.player.rec_hook.set(Some(HookItem { sync, latency: lat.clone() }));
        rig.player.set_record_parts(true, Some(mon_c));
        let mut ctl = Controller::new(48000);
        ctl.attach(InputParts { capture: cap_c, reader, latency: lat.clone(), received, stats: proc.stats(), device: "sim".into(), device_rate: 48000, channels: map, stream: None }).unwrap();
        let samples = rig.dir.join("samples");
        std::fs::create_dir_all(&samples).unwrap();
        let mut r = R { rig, ctl, proc, out: 0, inp: 0, feed: true, events: vec![], lat, samples, tempo: editor_core::recording::Tempo::constant(48000.0, 120.0) };
        r.run(4096);
        r
    }

    /// Play `frames` in engine blocks; the input follows each block. Polls like the app's timer.
    fn run(&mut self, frames: u64) {
        let mut buf = vec![0f32; 2 * BLOCK];
        let mut data = vec![0f32; 2 * BLOCK];
        let mut done = 0;
        let mut k = 0u64;
        while done < frames {
            self.rig.port.process(&mut buf);
            self.out += BLOCK as u64;
            done += BLOCK as u64;
            if self.feed {
                for i in 0..BLOCK {
                    let v = signal(self.inp + i as u64);
                    data[2 * i] = v;
                    data[2 * i + 1] = v;
                }
                self.proc.process(&data);
                self.inp += BLOCK as u64;
            }
            k += 1;
            if k % 4 == 0 {
                let _ = self.rig.player.tick();
                let deadline = Instant::now() + Duration::from_secs(5);
                while self.ctl.writer_behind() > 2048 && Instant::now() < deadline {
                    std::thread::yield_now();
                }
                let e = self.ctl.poll(Instant::now());
                self.events.extend(e);
            }
        }
    }

    /// Keep polling (the transport may be stopped) until the session is over.
    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.ctl.recording() && Instant::now() < deadline {
            self.run(BLOCK as u64 * 4);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!self.ctl.recording(), "the session did not end: {:?}", self.events);
    }

    fn req(&self, from_bar: i64, punch: Option<(i64, i64)>, loop_bars: Option<(i64, i64)>, count_in: u32) -> Request {
        Request {
            track: "vox".into(),
            folder: self.samples.clone(),
            tempo: self.tempo.clone(),
            play_from: self.tempo.frame_of_bar(from_bar - 1),
            punch: punch.map(|(a, b)| bar_range(&self.tempo, a, b)),
            loop_range: loop_bars.map(|(a, b)| bar_range(&self.tempo, a, b)),
            count_in_bars: count_in,
            metronome: Some(METRO_DEV),
        }
    }

    fn start(&mut self, req: Request) {
        let ctl = &mut self.ctl;
        self.rig.player.with_engine(|e| ctl.start(e, req)).unwrap();
    }

    fn stop(&mut self) {
        let ctl = &mut self.ctl;
        self.rig.player.with_engine(|e| ctl.stop(e));
    }

    fn cancel(&mut self) {
        let ctl = &mut self.ctl;
        self.rig.player.with_engine(|e| ctl.cancel(e));
    }

    fn finished(&self) -> Vec<Vec<Take>> {
        self.events.iter().filter_map(|e| if let Event::Finished { takes, .. } = e { Some(takes.clone()) } else { None }).collect()
    }

    fn wavs(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.samples).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.ends_with(".wav")).collect();
        v.sort();
        v
    }
}

/// The input frame a take's first frame came from (the take holds signal(f0 + i)).
fn input_start(t: &Take) -> i64 {
    let (frames, rate) = read_take(&t.path).unwrap();
    assert_eq!(rate, 48000);
    assert!(frames.len() > 64, "take too short: {}", frames.len());
    let skip = t.padded_frames as usize;
    let tol = 1e-5f32; // 24-bit
    for f0 in 0..4_000_000u64 {
        if (0..48).all(|i| (frames[skip + i][0] - signal(f0 + i as u64)).abs() < tol) {
            return f0 as i64 - skip as i64;
        }
    }
    panic!("the take does not hold the input signal");
}

/// Settings for running commands on the rig's song, with an empty sample library of its own (the
/// command layer reads its index).
fn command_settings(r: &R) -> editor_core::settings::Settings {
    let settings_file = r.rig.dir.join("settings.toml");
    let tools = r.rig.dir.join("tools");
    std::fs::create_dir_all(tools.join("cache")).unwrap();
    std::fs::write(tools.join("cache").join("library_index.json"), r#"{"version": 1, "built": "", "samples": {}}"#).unwrap();
    std::fs::write(&settings_file, format!("reports = {:?}\nprojects = {:?}\ntools = {:?}\n", r.rig.dir.join("reports").to_string_lossy(), r.rig.dir.to_string_lossy(), tools.to_string_lossy())).unwrap();
    editor_core::settings::Settings::load_from(&settings_file, &repo()).unwrap()
}

/// The channel count in a WAV file's format chunk.
fn wav_channels(path: &std::path::Path) -> u16 {
    let b = std::fs::read(path).unwrap();
    let mut i = 12;
    while i + 8 <= b.len() {
        let size = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        if &b[i..i + 4] == b"fmt " {
            return u16::from_le_bytes(b[i + 10..i + 12].try_into().unwrap());
        }
        i += 8 + size + (size & 1);
    }
    panic!("no format chunk in {}", path.display());
}

#[test]
fn a_one_channel_input_writes_a_mono_take_that_plays_on_both_sides() {
    let mut r = R::with("rec_mono", ChannelMap::Mono(0));
    r.start(r.req(1, None, None, 0));
    r.run(BAR as u64 * 2);
    r.stop();
    r.settle();
    let done = r.finished();
    assert_eq!(done.len(), 1, "{:?}", r.events);
    let t = &done[0][0];
    assert_eq!(t.channels, 1);
    assert_eq!(wav_channels(&t.path), 1, "the file is not mono");
    assert!(t.frames > 2 * BAR as u64 - 2048, "frames {}", t.frames);
    input_start(t); // it holds the input signal
    let settings = command_settings(&r);
    let lines = take_lines("vox", true, &Timing::new(120.0, &[], &[]).unwrap(), 48000, &done[0], &|_| false);
    let out = editor_core::daw::run(&settings, &r.rig.path, "user", &lines.join("\n")).unwrap();
    assert!(out.ok, "{}", out.text);
    let song = music_model::song::Song::load(&r.rig.path).unwrap();
    let mut ed = r.rig.editor();
    let mix = render(&song, &mut ed, false).premaster;
    let (left, right) = (rms(&mix[0][2000..46000]), rms(&mix[1][2000..46000]));
    assert!(left > 0.05 && (left - right).abs() < 1e-3 * left, "left {left}, right {right}");
}

#[test]
fn a_take_starts_at_its_bar_lands_in_the_song_reopens_renders_and_undoes() {
    let mut r = R::new("rec_take");
    r.start(r.req(2, None, None, 0));
    r.run(BAR as u64 * 3);
    r.stop();
    r.settle();
    let done = r.finished();
    assert_eq!(done.len(), 1, "{:?}", r.events);
    let takes = &done[0];
    assert_eq!(takes.len(), 1);
    let t = &takes[0];
    assert_eq!(t.timeline_start, BAR, "the take starts at bar 2");
    // it runs until the stop, three bars after the start (less the engine's lookahead)
    assert!(t.frames > 3 * BAR as u64 - 2048 && t.frames <= 3 * BAR as u64, "frames {}", t.frames);
    assert!(!t.damaged);
    assert!(t.path.starts_with(&r.samples));
    // the player kept playing nothing else; the song is unchanged until the session ended
    let before = std::fs::read_to_string(&r.rig.path).unwrap();
    assert_eq!(before, SONG);

    // into the song through the command layer, as the app does it
    let settings = command_settings(&r);
    let lines = take_lines("vox", true, &Timing::new(120.0, &[], &[]).unwrap(), 48000, takes, &|_| false);
    let out = editor_core::daw::run(&settings, &r.rig.path, "user", &lines.join("\n")).unwrap();
    assert!(out.ok, "{}", out.text);
    // reopen: the clip is at bar 2 on vox and plays the take file from the project
    let song = music_model::song::Song::load(&r.rig.path).unwrap();
    let clips: Vec<_> = song.clips.iter().filter(|c| c.track == "vox").collect();
    assert_eq!(clips.len(), 1);
    let text = std::fs::read_to_string(&r.rig.path).unwrap();
    let file = t.path.file_name().unwrap().to_string_lossy().to_string();
    assert!(text.contains(&format!("samples/{file}")), "{text}");
    // render it offline: silence before bar 2, the take's sound after
    let mut ed = r.rig.editor();
    let rendered = render(&song, &mut ed, false);
    let mix = &rendered.premaster;
    let pre = rms(&mix[0][..BAR as usize - 2000]);
    let during = rms(&mix[0][BAR as usize + 2000..BAR as usize + 48000]);
    assert!(pre < 1e-6, "sound before the take: {pre}");
    assert!(during > 0.05, "the take does not play: {during}");
    // undo: the command layer keeps one step per command, so the clip goes first, then the sample
    let out = editor_core::daw::run(&settings, &r.rig.path, "user", "undo").unwrap();
    assert!(out.ok, "{}", out.text);
    assert!(music_model::song::Song::load(&r.rig.path).unwrap().clips.is_empty(), "one undo left the clip");
    let out = editor_core::daw::run(&settings, &r.rig.path, "user", "undo").unwrap();
    assert!(out.ok, "{}", out.text);
    let song = music_model::song::Song::load(&r.rig.path).unwrap();
    assert!(song.clips.is_empty(), "undo left a clip");
    assert!(!std::fs::read_to_string(&r.rig.path).unwrap().contains(&file), "undo left the sample");
}

#[test]
fn punch_records_only_its_bars() {
    let mut r = R::new("rec_punch");
    r.start(r.req(2, Some((3, 3)), None, 0));
    r.run(BAR as u64 * 3);
    r.settle();
    let done = r.finished();
    assert_eq!(done.len(), 1, "{:?}", r.events);
    let t = &done[0][0];
    assert_eq!(t.timeline_start, 2 * BAR);
    assert_eq!(t.frames, BAR as u64);
    // the transport plays on after the punch-out
    assert!(r.rig.player.eng.playing.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn loop_recording_makes_a_take_per_pass_and_mutes_all_but_the_last() {
    let mut r = R::new("rec_loop");
    // count-in of one bar before bar 2, loop over bars 2-3 (4 s a pass)
    r.start(r.req(2, None, Some((2, 3)), 1));
    r.run(BAR as u64 * 7 + 20000);
    r.stop();
    r.settle();
    let done = r.finished();
    assert_eq!(done.len(), 1, "{:?}", r.events);
    let takes = &done[0];
    assert!(takes.len() >= 3, "{} takes", takes.len());
    for (k, t) in takes.iter().enumerate() {
        assert_eq!(t.pass, k as u32);
        assert_eq!(t.timeline_start, BAR, "pass {k}");
    }
    for t in &takes[..takes.len() - 1] {
        assert_eq!(t.frames, 2 * BAR as u64, "a whole pass");
    }
    // consecutive passes are consecutive input: pass k+1 starts one loop length later
    let s0 = input_start(&takes[0]);
    let s1 = input_start(&takes[1]);
    assert_eq!(s1 - s0, 2 * BAR);
    let lines = take_lines("vox", true, &Timing::new(120.0, &[], &[]).unwrap(), 48000, takes, &|_| false);
    let clips: Vec<&String> = lines.iter().filter(|l| l.starts_with("clip ")).collect();
    assert_eq!(clips.len(), takes.len());
    assert!(clips[..clips.len() - 1].iter().all(|l| l.ends_with(" mute")));
    assert!(!clips.last().unwrap().ends_with(" mute"));
    // the passes are takes of one group
    assert!(clips.iter().enumerate().all(|(k, l)| l.contains(&format!(" take=vox_rec1:{} ", k + 1)) || l.ends_with(&format!(" take=vox_rec1:{}", k + 1))), "{clips:?}");
    // into the song, then a comp: the sound of the pieces of one take is the take itself
    let settings = command_settings(&r);
    let song_path = r.rig.path.clone();
    let run = |text: &str| {
        let out = editor_core::daw::run(&settings, &song_path, "user", text).unwrap();
        assert!(out.ok, "{text}: {}", out.text);
        out.text
    };
    run(&lines.join("
"));
    let listed = run("clip take vox");
    assert!(listed.contains(&format!("vox_rec1: {} takes, 2 to 4", takes.len())), "{listed}");
    let mix = |r: &mut R| {
        let song = music_model::song::Song::load(&r.rig.path).unwrap();
        let mut ed = r.rig.editor();
        render(&song, &mut ed, false).premaster[0].clone()
    };
    run("clip take vox vox_rec1 1");
    let whole = mix(&mut r);
    assert!(rms(&whole[BAR as usize + 2000..BAR as usize + 48000]) > 0.05, "take 1 plays");
    run("clip take vox vox_rec1 2 2:3 to 3:3");
    let comped = run("clip take vox vox_rec1");
    assert!(comped.contains("take 1: plays 2 to 2:3, plays 3:3 to 4") && comped.contains("take 2: plays 2:3 to 3:3"), "{comped}");
    run("clip take vox vox_rec1 1");
    let again = mix(&mut r);
    assert_eq!(whole.len(), again.len());
    let worst = whole.iter().zip(&again).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
    assert!(worst < 1e-4, "splitting and rejoining a take changed the sound by {worst}");
    // the loop the window had is back after the take
    r.rig.player.restore_loop();
}

#[test]
fn cancel_mid_take_keeps_nothing_and_deletes_the_file() {
    let mut r = R::new("rec_cancel");
    r.start(r.req(1, None, None, 0));
    r.run(BAR as u64 * 2);
    assert!(r.events.iter().any(|e| matches!(e, Event::TakeStarted { .. })));
    r.cancel();
    r.settle();
    assert!(r.events.contains(&Event::Canceled), "{:?}", r.events);
    assert!(r.finished().is_empty());
    assert!(r.wavs().is_empty(), "files left: {:?}", r.wavs());
    assert_eq!(std::fs::read_to_string(&r.rig.path).unwrap(), SONG);
}

#[test]
fn the_latency_offset_moves_which_input_a_take_reads_by_exactly_the_offset() {
    let mut r = R::new("rec_latency");
    // the device reports 300 frames in and 200 out; a take reads later input by their sum
    r.lat.set_input_frames(300);
    r.lat.set_output_frames(200);
    r.lat.set_manual_frames(0);
    // loop bar 2: one pass a bar. The latency is read when each pass's take starts, so change
    // the manual offset during each pass and compare consecutive passes.
    r.start(r.req(2, None, Some((2, 2)), 0));
    let started = |r: &R| r.events.iter().filter(|e| matches!(e, Event::TakeStarted { .. })).count();
    let mut offsets = vec![];
    for manual in [480i64, -96] {
        let n = started(&r);
        let deadline = Instant::now() + Duration::from_secs(30);
        while started(&r) == n && Instant::now() < deadline {
            r.run(BLOCK as u64 * 4);
        }
        assert_eq!(started(&r), n + 1);
        r.lat.set_manual_frames(manual);
        offsets.push(manual);
    }
    // the third pass begins with -96, then stop in it
    let n = started(&r);
    while started(&r) == n {
        r.run(BLOCK as u64 * 4);
    }
    r.run(20000);
    r.stop();
    r.settle();
    let done = r.finished();
    assert_eq!(done.len(), 1, "{:?}", r.events);
    let t = &done[0];
    assert!(t.len() >= 3, "{} takes", t.len());
    assert_eq!(t[0].latency_frames, 500);
    assert_eq!(t[1].latency_frames, 500 + 480);
    assert_eq!(t[2].latency_frames, 500 - 96);
    let s: Vec<i64> = t.iter().take(3).map(input_start).collect();
    // a pass is one bar later in the input, plus the change in latency
    assert_eq!(s[1] - s[0], BAR + 480);
    assert_eq!(s[2] - s[1], BAR - 96 - 480);
    let _ = offsets;
}

#[test]
fn an_input_that_stops_fails_the_take_cleanly_and_playback_goes_on() {
    let mut r = R::new("rec_lost");
    r.start(r.req(1, None, None, 0));
    r.run(BAR as u64 + 20000);
    assert!(r.events.iter().any(|e| matches!(e, Event::TakeStarted { .. })));
    // the cable is pulled: no more input
    r.feed = false;
    r.run(4096);
    let later = Instant::now() + Duration::from_secs(2);
    r.events.extend(r.ctl.poll(later));
    let failed: Vec<&String> = r.events.iter().filter_map(|e| if let Event::Failed(m) = e { Some(m) } else { None }).collect();
    assert_eq!(failed.len(), 1, "{:?}", r.events);
    assert!(failed[0].contains("sim stopped sending sound"), "{}", failed[0]);
    assert!(!r.ctl.recording() && !r.ctl.has_input());
    assert!(r.wavs().is_empty(), "files left: {:?}", r.wavs());
    assert_eq!(std::fs::read_to_string(&r.rig.path).unwrap(), SONG);
    assert!(r.rig.player.eng.playing.load(std::sync::atomic::Ordering::Relaxed), "playback stopped");
}

const NO_TRACKS: &str = r#"[song]
name = "live"
key = "C minor"
bars = 8
"#;

/// A fresh song: the take goes on a track the song doesn't have yet. The song is untouched until
/// the take ends; then the track, sample and clip arrive in one batch of the window's command
/// path, one undo takes all of them back, and an agent's `changes` names the take and the track.
#[test]
fn a_take_on_a_new_track_in_an_empty_song_is_one_undo_step_and_shows_in_changes() {
    let mut r = R::on_song("rec_new_track", ChannelMap::Mono(0), NO_TRACKS);
    let mut req = r.req(1, None, None, 0);
    req.track = "vocals".into();
    r.start(req);
    r.run(BAR as u64);
    assert_eq!(std::fs::read_to_string(&r.rig.path).unwrap(), NO_TRACKS, "the song changed during the take");
    r.stop();
    r.settle();
    let done = r.finished();
    assert_eq!(done.len(), 1, "{:?}", r.events);
    let takes = &done[0];
    assert_eq!(takes.len(), 1);

    let settings = command_settings(&r);
    let logs = editor_core::project::Layout::of(&r.rig.path, &settings).logs;
    let timing = Timing::new(120.0, &[], &[]).unwrap();
    let empty = music_model::song::Song::load(&r.rig.path).unwrap();
    let lines = editor_core::recording::take_edit_lines(&empty, "vocals", 48000, takes);
    let model = editor_core::session::model_settings(&settings, &r.rig.dir.join("settings.toml"));
    let make = editor_core::session::Audio::rust(&settings);
    let sessions = editor_core::session::Sessions::start(model, make, None).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let edit = rt.block_on(sessions.edit(&r.rig.path, &lines));
    assert!(edit.ok, "{:?}", edit.output);
    editor_core::recording::log_takes(&logs, "vocals", &timing, 48000, takes, &lines);

    let song = music_model::song::Song::load(&r.rig.path).unwrap();
    assert!(song.has_track("vocals"));
    assert!(song.need_tempo().is_ok());
    assert_eq!(song.info.bpm.unwrap().v, 120.0);
    assert_eq!(song.clips.iter().filter(|c| c.track == "vocals").count(), 1);

    let out = editor_core::daw::run(&settings, &r.rig.path, "agent:test", "changes").unwrap();
    assert!(out.ok, "{}", out.text);
    assert!(out.text.contains("new recorded take on track vocals at bar 1"), "{}", out.text);
    assert!(out.text.contains("sample vocals_rec1_take001"), "{}", out.text);

    let edit = rt.block_on(sessions.edit(&r.rig.path, &["undo".to_string()]));
    assert!(edit.ok, "{:?}", edit.output);
    let song = music_model::song::Song::load(&r.rig.path).unwrap();
    assert!(!song.has_track("vocals"), "one undo left the track");
    assert!(song.info.bpm.is_none(), "one undo left the tempo");
    assert!(song.clips.is_empty(), "one undo left the clip");
    drop(sessions);
}

/// Space (or anything else that stops the transport) in the count-in must not leave the app
/// armed: the session ends, nothing is kept and nothing is in the samples folder.
#[test]
fn stopping_the_transport_in_the_count_in_ends_the_session() {
    let mut r = R::new("rec_count_in_stop");
    r.start(r.req(3, None, None, 1));
    r.run(BAR as u64 / 2);
    assert!(r.ctl.recording());
    r.rig.player.with_engine(|e| e.stop());
    r.settle();
    assert_eq!(r.finished(), vec![Vec::<Take>::new()], "{:?}", r.events);
    assert!(r.wavs().is_empty(), "{:?}", r.wavs());
    assert_eq!(std::fs::read_to_string(&r.rig.path).unwrap(), SONG);
}

/// Record again (`stop`) in the count-in, and Esc (`cancel`) in the count-in, both end the session.
#[test]
fn stop_and_cancel_in_the_count_in_end_the_session() {
    for cancel in [false, true] {
        let mut r = R::new("rec_count_in_keys");
        r.start(r.req(3, None, None, 1));
        r.run(BAR as u64 / 2);
        if cancel {
            r.cancel();
        } else {
            r.stop();
        }
        r.settle();
        assert!(r.wavs().is_empty(), "{:?}", r.wavs());
        assert_eq!(std::fs::read_to_string(&r.rig.path).unwrap(), SONG);
    }
}
