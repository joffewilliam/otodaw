//! MIDI in the app as it is wired (docs/recording.md, "In the app"): a simulated port feeds the
//! controller, the live player's port ticks the MIDI clock through `AudioHook`, thru plays the
//! armed track's built-in synth, takes go into the song through the command layer as note
//! clips, and learned controls move a track's volume with soft takeover. The clock is simulated:
//! it moves on by exactly one engine block per block, so places are exact to a block.
//!
//! Test audio plays 30 dB down (peak at or under -20 dBFS); nothing reaches a sound device.
//!
//! Run: cargo test -p music-editor-core --test midi

mod common;
use common::live::*;
use editor_core::midi::{self, Event, Live, Mapping, MidiController, MidiFile, MidiParts, Request, Target, REST};
use editor_core::playback::Player;
use editor_core::recording::{bar_range, Tempo, METRO_DEV};
use engine::{DeviceId, Event as EngineEvent};
use music_model::roll::{self, Key};
use recording::midi::{midi_queues, MidiSink};
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BLOCK: usize = 256;
/// 120 BPM at 48 kHz.
const BEAT: i64 = 24000;
const BAR: i64 = 4 * BEAT;
const NS_PER_FRAME: f64 = 1e9 / 48000.0;

fn song_text() -> String {
    let cut = music_model::builtin::params("synth").into_iter().find(|q| q.name == "Filter 1 cutoff").unwrap();
    format!(
        r#"[song]
name = "live"
bpm = 120.0
key = "C major"
bars = 8

[plugins.i1]
name = "Synth"
id = "builtin:synth"
format = "builtin"
preset = "Pluck"
params = [
  {{ id = {}, name = "Filter 1 cutoff", value = 2500.0 }},
]

[[tracks]]
name = "keys"
volume_db = -6.0
instrument = "i1"
"#,
        cut.id
    )
}

/// The player, but every live event is also kept, so a test can read what thru sent.
struct Spy<'a> {
    p: &'a Player,
    sent: RefCell<Vec<(DeviceId, EngineEvent)>>,
}

impl Live for Spy<'_> {
    fn instrument(&self, track: &str) -> Option<DeviceId> {
        self.p.instrument(track)
    }
    fn layer_targets(&self, track: &str) -> Vec<(DeviceId, music_model::layer::Link)> {
        self.p.layer_devices(track)
    }
    fn send(&self, device: DeviceId, event: EngineEvent) {
        self.sent.borrow_mut().push((device, event));
        self.p.send(device, event);
    }
    fn position(&self) -> i64 {
        Live::position(self.p)
    }
    fn playing(&self) -> bool {
        Live::playing(self.p)
    }
}

struct M {
    rig: Rig,
    ctl: MidiController,
    sink: MidiSink,
    clock: Arc<AtomicU64>,
    events: Vec<Event>,
    sent: Vec<(DeviceId, EngineEvent)>,
    /// The connected ports the next poll sees (None: not listed this time).
    ports: Option<Vec<String>>,
    tempo: Tempo,
    /// The last tick: its clock time and the position it ended at.
    last_ns: u64,
    last_pos: i64,
    /// The frame `send` stamps a message for (`run_to` sets it); None: now.
    target: Option<i64>,
    /// Peak of everything played.
    peak: f32,
    played: Vec<f32>,
}

impl M {
    fn new(tag: &str) -> M {
        M::with_song(tag, &song_text())
    }

    fn with_song(tag: &str, text: &str) -> M {
        let mut rig = Rig::new(tag, text);
        // the song has no clips yet, so there is no master level to wait for: wait for the synth
        rig.wait("the synth in the graph", |p| p.instrument_device("keys").is_some() && p.status().settled);
        rig.player.set_output_gain(-30.0);
        let (mut ctl, mut hook) = MidiController::new(48000, BLOCK);
        let clock = Arc::new(AtomicU64::new(1_000_000_000));
        hook.sync.use_clock(clock.clone());
        rig.player.rec_hook.set_midi(Some(hook));
        let q = midi_queues(0, 4096);
        let spy = Spy { p: &rig.player, sent: RefCell::new(vec![]) };
        ctl.attach(&spy, Some(MidiParts::simulated("Sim Keys", q.control, q.stats)));
        let tempo = music_model::song::Song::load(&rig.path).unwrap().tempo_map(48000.0);
        let mut m = M { rig, ctl, sink: q.sink, clock, events: vec![], sent: vec![], ports: None, tempo, last_ns: 0, last_pos: 0, target: None, peak: 0.0, played: vec![] };
        m.run(BLOCK * 8);
        m
    }

    fn now_ns(&self) -> u64 {
        self.clock.load(Ordering::Acquire)
    }

    /// A message from the keyboard: played at the frame `run_to` went to (the clock time the
    /// player heard that frame), else now. A tick's time is when its block starts to play
    /// (`timeline::MidiClock`), so the last tick's time is the frame a block before its end.
    fn send(&mut self, bytes: &[u8]) {
        let ns = match self.target {
            Some(f) => (self.last_ns as f64 + (f - (self.last_pos - BLOCK as i64)) as f64 * NS_PER_FRAME).round() as u64,
            None => self.now_ns(),
        };
        self.sink.handle_at(ns, 0, bytes);
    }

    fn poll(&mut self, now: Instant) {
        let spy = Spy { p: &self.rig.player, sent: RefCell::new(vec![]) };
        let ports = self.ports.take();
        let vol = |t: &Target| if t.is_volume() { Some(-6.0) } else { None };
        let e = self.ctl.poll(now, &spy, ports.as_deref(), &vol);
        self.events.extend(e);
        self.sent.extend(spy.sent.into_inner());
    }

    /// Play `frames` in engine blocks; the clock moves on with them. Polls every block.
    fn run(&mut self, frames: usize) {
        let mut buf = vec![0f32; 2 * BLOCK];
        let mut done = 0;
        let mut k = 0;
        while done < frames {
            self.rig.port.process(&mut buf);
            self.rig.fed += BLOCK;
            self.last_ns = self.now_ns();
            self.last_pos = Live::position(&self.rig.player);
            self.clock.fetch_add((BLOCK as f64 * NS_PER_FRAME) as u64, Ordering::AcqRel);
            self.peak = buf.iter().fold(self.peak, |m, v| m.max(v.abs()));
            self.played.extend_from_slice(&buf);
            done += BLOCK;
            k += 1;
            if k % 4 == 0 {
                let _ = self.rig.player.tick();
            }
            self.poll(Instant::now());
        }
    }

    /// Run until the audible position reaches `frame` (the transport plays).
    fn run_to(&mut self, frame: i64) {
        let t0 = Instant::now();
        while Live::position(&self.rig.player) < frame {
            self.run(BLOCK);
            assert!(t0.elapsed() < Duration::from_secs(60), "the transport did not reach {frame}");
        }
        self.target = Some(frame);
    }

    fn start(&mut self, from_bar: i64, loop_bars: Option<(i64, i64)>) {
        self.start_with(from_bar, loop_bars, 0);
    }

    fn start_with(&mut self, from_bar: i64, loop_bars: Option<(i64, i64)>, count_in: u32) {
        let req = Request {
            track: "keys".into(),
            tempo: self.tempo.clone(),
            play_from: self.tempo.frame_of_bar(from_bar - 1),
            punch: None,
            loop_range: loop_bars.map(|(a, b)| bar_range(&self.tempo, a, b)),
            count_in_bars: count_in,
            metronome: Some(METRO_DEV),
        };
        let ctl = &mut self.ctl;
        self.rig.player.with_engine(|e| ctl.start(e, req)).unwrap();
    }

    fn stop(&mut self) {
        let ctl = &mut self.ctl;
        self.rig.player.with_engine(|e| ctl.stop(e));
        self.run(BLOCK * 2);
    }

    fn finished(&self) -> Vec<recording::MidiTake> {
        self.events
            .iter()
            .find_map(|e| match e {
                Event::Finished { takes, .. } => Some(takes.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no Finished: {:?}", self.events))
    }

    fn settings(&self) -> editor_core::settings::Settings {
        let settings_file = self.rig.dir.join("settings.toml");
        let tools = self.rig.dir.join("tools");
        std::fs::create_dir_all(tools.join("cache")).unwrap();
        std::fs::write(tools.join("cache").join("library_index.json"), r#"{"version": 1, "built": "", "samples": {}}"#).unwrap();
        std::fs::write(&settings_file, format!("reports = {:?}\nprojects = {:?}\ntools = {:?}\n", self.rig.dir.join("reports").to_string_lossy(), self.rig.dir.to_string_lossy(), tools.to_string_lossy())).unwrap();
        editor_core::settings::Settings::load_from(&settings_file, &repo()).unwrap()
    }

    /// Run song commands through the command layer, as the app's hand edits do.
    fn commands(&self, lines: &[String]) {
        let out = editor_core::daw::run(&self.settings(), &self.rig.path, "user", &lines.join("\n")).unwrap();
        assert!(out.ok, "{}\n{}", lines.join("\n"), out.text);
    }
}

/// The notes of the song's note clips on `track`: (start tick on the song, length in ticks,
/// MIDI key, velocity), 48 ticks a beat.
fn song_notes(path: &std::path::Path, track: &str, muted: bool) -> Vec<(i64, i64, i64, u8)> {
    let song = music_model::song::Song::load(path).unwrap();
    let key = Key::parse(&song.info.key).unwrap();
    let mut out = vec![];
    for c in song.clips.iter().filter(|c| c.track == track && c.mute == muted) {
        let r = roll::parse(c.notes.as_deref().unwrap()).unwrap();
        let at = (c.bars[0] - 1) * 192 + ((c.beat.v - 1.0) * 48.0).round() as i64;
        for n in roll::sorted(&r.notes, &key, c.octave) {
            out.push((at + n.start, n.len, key.midi(&n.pitch, c.octave), n.vel));
        }
    }
    out.sort();
    out
}

fn tick_of(frame: i64) -> i64 {
    (frame as f64 / BEAT as f64 * 48.0).round() as i64
}

fn near(got: i64, want: i64, what: &str) {
    assert!((got - want).abs() <= 1, "{what}: {got} ticks, want {want} (1 tick = 1/48 beat)");
}

#[test]
fn thru_plays_the_armed_tracks_instrument_and_releases_it() {
    let mut m = M::new("midi_thru");
    let dev = m.rig.player.instrument_device("keys").expect("the synth is in the graph");
    // nothing is armed: the keyboard plays nothing
    m.send(&[0x90, 60, 100]);
    m.run(BLOCK * 4);
    assert!(m.sent.is_empty(), "{:?}", m.sent);
    m.send(&[0x80, 60, 0]);
    let spy = Spy { p: &m.rig.player, sent: RefCell::new(vec![]) };
    m.ctl.arm(&spy, Some("keys".into()));
    m.run(BLOCK * 2);
    m.sent.clear();
    m.played.clear();
    // a note with a bend: the synth sounds while the transport is stopped
    m.send(&[0x90, 64, 100]);
    m.send(&[0xE0, 0x00, 0x60]);
    m.run(BLOCK * 40);
    let heard = rms(&m.played);
    assert!(heard > 1e-5, "thru is silent: rms {heard}");
    assert!(m.peak <= 0.1, "test audio stays at -20 dBFS or below: peak {}", m.peak);
    let on = m.sent.iter().find_map(|(d, e)| match e {
        EngineEvent::NoteOn { key: 64, velocity, id, .. } => Some((*d, *velocity, *id)),
        _ => None,
    });
    let (d, vel, id) = on.expect("no note on reached the synth");
    assert_eq!(d, dev);
    assert!((vel - 100.0 / 127.0).abs() < 1e-6);
    assert!(m.sent.iter().any(|(_, e)| matches!(e, EngineEvent::PitchBend { value, .. } if (*value - 0.5).abs() < 1e-3)), "{:?}", m.sent);
    // disarm releases the held note with its id, and the bend
    let spy = Spy { p: &m.rig.player, sent: RefCell::new(vec![]) };
    m.ctl.arm(&spy, None);
    let sent = spy.sent.into_inner();
    assert!(sent.iter().any(|(_, e)| matches!(e, EngineEvent::NoteOff { key: 64, id: i, .. } if *i == id)), "{sent:?}");
    assert!(sent.iter().any(|(_, e)| matches!(e, EngineEvent::PitchBend { value, .. } if *value == 0.0)));
    m.played.clear();
    m.run(BLOCK * 400);
    let tail = rms(&m.played[m.played.len() - 2 * BLOCK * 40..]);
    assert!(tail < heard * 0.01, "the note did not stop: {tail} against {heard}");
}

#[test]
fn thru_on_a_split_layer_sends_each_key_to_the_children_that_take_it_and_releases_them() {
    // `stack` is a layer: keys up to B3 on `keys`, C4 up on `pad` at -6 dB
    let text = song_text().replace("[[tracks]]
name = \"keys\"", "[plugins.i2]
name = \"Synth\"
id = \"builtin:synth\"
format = \"builtin\"

[[tracks]]
name = \"pad\"
instrument = \"i2\"

[[tracks]]
name = \"stack\"
layer = [{ track = \"keys\", high = 59 }, { track = \"pad\", low = 60, db = -6.0 }]

[[tracks]]
name = \"keys\"");
    let mut m = M::with_song("midi_thru_layer", &text);
    let keys = m.rig.player.instrument_device("keys").unwrap();
    m.rig.wait("both synths in the graph", |p| p.instrument_device("pad").is_some());
    let pad = m.rig.player.instrument_device("pad").unwrap();
    let spy = Spy { p: &m.rig.player, sent: RefCell::new(vec![]) };
    m.ctl.arm(&spy, Some("stack".into()));
    m.run(BLOCK * 2);
    m.sent.clear();
    m.send(&[0x90, 48, 100]);
    m.send(&[0x90, 72, 100]);
    m.run(BLOCK * 8);
    let ons: Vec<(DeviceId, u8, f32, u32)> = m.sent.iter().filter_map(|(d, e)| if let EngineEvent::NoteOn { key, velocity, id, .. } = e { Some((*d, *key, *velocity, *id)) } else { None }).collect();
    assert_eq!(ons.len(), 2, "{ons:?}");
    let low = ons.iter().find(|o| o.1 == 48).unwrap();
    let high = ons.iter().find(|o| o.1 == 72).unwrap();
    assert_eq!(low.0, keys, "a low key goes to the bass child only");
    assert_eq!(high.0, pad, "a high key goes to the lead child only");
    assert!((low.2 - 100.0 / 127.0).abs() < 1e-6);
    assert!((high.2 - 100.0 / 127.0 * 10f32.powf(-6.0 / 20.0)).abs() < 1e-5, "the child's level scales the velocity: {}", high.2);
    // releasing ends each note on the child that took it, with its id
    m.sent.clear();
    m.send(&[0x80, 48, 0]);
    m.send(&[0x80, 72, 0]);
    m.run(BLOCK * 8);
    let offs: Vec<(DeviceId, u8, u32)> = m.sent.iter().filter_map(|(d, e)| if let EngineEvent::NoteOff { key, id, .. } = e { Some((*d, *key, *id)) } else { None }).collect();
    assert!(offs.contains(&(keys, 48, low.3)) && offs.contains(&(pad, 72, high.3)), "{offs:?}");
}

#[test]
fn a_take_keeps_velocity_sustain_and_overlaps_lands_in_the_song_renders_and_undoes() {
    let mut m = M::new("midi_take");
    m.start(2, None);
    let from = BAR;
    // C4 on beat 1 for half a beat, v100
    m.run_to(from);
    m.send(&[0x90, 60, 100]);
    m.run_to(from + BEAT / 2);
    m.send(&[0x80, 60, 0]);
    // E4 at beat 2, v70, and G4 over it from beat 2.5 (overlap), both released at beat 3.5
    m.run_to(from + BEAT);
    m.send(&[0x90, 64, 70]);
    m.send(&[0xE0, 0x00, 0x50]);
    m.run_to(from + BEAT + BEAT / 2);
    m.send(&[0x90, 67, 90]);
    m.run_to(from + 2 * BEAT + BEAT / 2);
    m.send(&[0x80, 64, 0]);
    m.send(&[0x80, 67, 0]);
    m.send(&[0xE0, 0x00, 0x40]);
    // sustain: A4 pressed at beat 4, released at 4.25 with the pedal down; the pedal comes up
    // at bar 3 beat 2, so the note lasts to there
    m.run_to(from + 3 * BEAT);
    m.send(&[0xB0, 64, 127]);
    m.send(&[0x90, 69, 110]);
    m.run_to(from + 3 * BEAT + BEAT / 4);
    m.send(&[0x80, 69, 0]);
    m.run_to(from + 5 * BEAT);
    m.send(&[0xB0, 64, 0]);
    m.run_to(from + 6 * BEAT);
    m.stop();
    let takes = m.finished();
    assert_eq!(takes.len(), 1, "{:?}", m.events);
    let t = &takes[0];
    assert_eq!(t.clip.notes.len(), 4, "start {} notes {:?}", t.clip.start, t.clip.notes);
    assert!(!t.bends.is_empty(), "the bend is in the take");
    assert!(t.pedal.len() >= 2, "the pedal is in the take: {:?}", t.pedal);
    // the song is not touched until the take goes in
    assert_eq!(std::fs::read_to_string(&m.rig.path).unwrap(), song_text());

    let lines = midi::take_lines("keys", "C major", &m.tempo, &takes, 0, "keys_midi1").unwrap();
    assert_eq!(lines.len(), 2, "the take's clip and its pitch bend: {lines:?}");
    assert!(lines[1].starts_with("roll keys 2 clip=0 bend points 0,0 "), "{lines:?}");
    m.commands(&lines);
    // the wheel: up a quarter (half a semitone at range 2) at beat 2, back to rest at beat 3.5
    let song = music_model::song::Song::load(&m.rig.path).unwrap();
    let bend: Vec<(f64, f64)> = song.clips[0].bend.iter().map(|p| (p.beat.v, p.semis.v)).collect();
    assert_eq!(bend.len(), 3, "{bend:?}");
    assert_eq!(bend[0], (0.0, 0.0));
    assert!((bend[1].0 - 1.0).abs() < 0.02 && bend[1].1 == 0.5, "{bend:?}");
    assert!((bend[2].0 - 2.5).abs() < 0.02 && bend[2].1 == 0.0, "{bend:?}");
    assert_eq!(song.clips[0].bend_range, 2);
    let notes = song_notes(&m.rig.path, "keys", false);
    assert_eq!(notes.len(), 4, "{notes:?}");
    let b = tick_of(from);
    let want = [(b, 24, 60, 100), (b + 48, 72, 64, 70), (b + 72, 48, 67, 90), (b + 144, 96, 69, 110)];
    for (g, w) in notes.iter().zip(want.iter()) {
        near(g.0, w.0, "start");
        near(g.1, w.1, "length");
        assert_eq!((g.2, g.3), (w.2, w.3), "key and velocity");
    }
    // reopen and render: the clip sounds from bar 2, nothing before it
    let song = music_model::song::Song::load(&m.rig.path).unwrap();
    let mut ed = m.rig.editor();
    let r = render(&song, &mut ed, false);
    let pre = rms(&r.premaster[0][..BAR as usize - 4800]);
    let during = rms(&r.premaster[0][BAR as usize..2 * BAR as usize]);
    assert!(pre < 1e-6, "sound before the take: {pre}");
    assert!(during > 1e-3, "the take does not play: {during}");
    // the take's two lines undo as two steps here (daw::run keeps one step per command); the app
    // runs them as the user's batch, which session.rs merges into one undo step
    m.commands(&["undo 2".to_string()]);
    assert!(music_model::song::Song::load(&m.rig.path).unwrap().clips.is_empty());
}

#[test]
fn loop_recording_makes_a_take_per_pass_and_cuts_a_note_held_over_the_loop_end() {
    let mut m = M::new("midi_loop");
    // loop bar 2 alone
    m.start(2, Some((2, 2)));
    m.run_to(BAR + BEAT);
    m.send(&[0x90, 60, 100]);
    m.run_to(BAR + 2 * BEAT);
    m.send(&[0x80, 60, 0]);
    // a note held over the loop end
    m.run_to(BAR + 3 * BEAT + BEAT / 2);
    m.send(&[0x90, 62, 100]);
    // the second pass: the position goes back to bar 2
    let t0 = Instant::now();
    while Live::position(&m.rig.player) >= BAR + 3 * BEAT {
        m.run(BLOCK);
        assert!(t0.elapsed() < Duration::from_secs(30));
    }
    m.run_to(BAR + BEAT / 2);
    m.send(&[0x80, 62, 0]);
    m.run_to(BAR + 2 * BEAT);
    m.send(&[0x90, 65, 80]);
    m.run_to(BAR + 3 * BEAT);
    m.send(&[0x80, 65, 0]);
    m.run_to(BAR + 3 * BEAT + BEAT / 2);
    m.stop();
    let takes = m.finished();
    assert_eq!(takes.len(), 2, "{:?}", m.events);
    assert_eq!((takes[0].pass, takes[1].pass), (0, 1));
    assert_eq!(takes[0].clip.notes.len(), 2);
    assert!(takes[0].cut_notes >= 1, "the held note is cut at the loop end");
    let d = &takes[0].clip.notes[1];
    assert_eq!(d.key, 62);
    near(tick_of(takes[0].clip.start + (d.start + d.length) as i64), tick_of(2 * BAR), "the held note ends at the loop end");
    let lines = midi::take_lines("keys", "C major", &m.tempo, &takes, 0, "keys_midi1").unwrap();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains(" mute take=keys_midi1:1") && !lines[1].contains(" mute") && lines[1].ends_with(" take=keys_midi1:2"), "{lines:?}");
    m.commands(&lines);
    let last = song_notes(&m.rig.path, "keys", false);
    assert_eq!(last.len(), 1, "{last:?}");
    near(last[0].0, tick_of(BAR + 2 * BEAT), "the second pass's note");
    assert_eq!(song_notes(&m.rig.path, "keys", true).len(), 2);
}

#[test]
fn a_port_that_goes_away_ends_the_take_keeps_its_notes_and_stops_thru() {
    let mut m = M::new("midi_gone");
    let spy = Spy { p: &m.rig.player, sent: RefCell::new(vec![]) };
    m.ctl.arm(&spy, Some("keys".into()));
    m.start(1, None);
    m.run_to(BEAT);
    m.send(&[0x90, 60, 100]);
    m.run_to(2 * BEAT);
    m.send(&[0x80, 60, 0]);
    m.send(&[0x90, 64, 100]);
    m.run_to(3 * BEAT);
    // listed without our port
    m.sent.clear();
    m.ports = Some(vec!["Other".into()]);
    m.run(BLOCK);
    assert!(m.events.iter().any(|e| matches!(e, Event::PortLost(s) if s.contains("Sim Keys"))), "{:?}", m.events);
    assert!(m.sent.iter().any(|(_, e)| matches!(e, EngineEvent::NoteOff { key: 64, .. })), "the held note keeps sounding: {:?}", m.sent);
    let takes = m.finished();
    assert_eq!(takes.len(), 1);
    assert_eq!(takes[0].clip.notes.len(), 2, "the notes so far are kept");
    assert_eq!(m.ctl.port_name(), None);
    // the transport plays on; a new session needs a port
    assert!(Live::playing(&m.rig.player));
    let req = Request { track: "keys".into(), tempo: m.tempo.clone(), play_from: 0, punch: None, loop_range: None, count_in_bars: 0, metronome: None };
    let ctl = &mut m.ctl;
    let e = m.rig.player.with_engine(|e| ctl.start(e, req)).unwrap_err();
    assert!(e.contains("MIDI input"), "{e}");
    // a port that is not there does not open
    assert!(midi::open_port("No such MIDI port 7f3a").is_err());
}

#[test]
fn a_learned_knob_moves_the_volume_with_soft_takeover_and_survives_a_restart() {
    let mut m = M::new("midi_learn");
    let vol = Target { track: "keys".into(), control: "volume".into(), param: 0, min: midi::VOLUME_RANGE.0, max: midi::VOLUME_RANGE.1, fx: None };
    m.ctl.learn(vol.clone());
    assert_eq!(m.ctl.status().learning, Some(vol.clone()));
    m.send(&[0xB0, 7, 10]);
    m.run(BLOCK);
    let learned = m.events.iter().find_map(|e| if let Event::Learned(b) = e { Some(b.clone()) } else { None }).expect("not learned");
    assert_eq!((learned.channel, learned.controller, learned.target.clone()), (1, 7, vol.clone()));
    assert_eq!(m.ctl.status().learning, None);
    // the volume is -6 dB, 54/66 of the way: CC 104. A knob at 20 does nothing yet.
    m.events.clear();
    m.send(&[0xB0, 7, 20]);
    m.run(BLOCK);
    assert!(!m.events.iter().any(|e| matches!(e, Event::Moved { .. })), "the knob jumped the volume: {:?}", m.events);
    // across the value: it picks up and follows
    m.send(&[0xB0, 7, 110]);
    m.send(&[0xB0, 7, 100]);
    m.run(BLOCK);
    let moved: Vec<f64> = m.events.iter().filter_map(|e| if let Event::Moved { value, .. } = e { Some(*value) } else { None }).collect();
    assert!(!moved.is_empty(), "{:?}", m.events);
    let want = -60.0 + 66.0 * 100.0 / 127.0;
    assert!((moved.last().unwrap() - want).abs() < 1e-9);
    // the controller does not reach the instrument
    assert!(m.sent.iter().all(|(_, e)| !matches!(e, EngineEvent::Cc { cc: 7, .. })));
    // it goes into the song once the knob rests
    m.events.clear();
    m.poll(Instant::now() + REST + Duration::from_millis(50));
    let commit = m.events.iter().find_map(|e| if let Event::Commit { target, value } = e { Some((target.clone(), *value)) } else { None }).expect("no commit");
    m.commands(&[commit.0.line(commit.1)]);
    let song = music_model::song::Song::load(&m.rig.path).unwrap();
    assert!((song.tracks[0].volume_db.v - want).abs() < 1e-3, "volume {}", song.tracks[0].volume_db.v);

    // restart: the mapping comes back from the file and the knob still works after pickup
    let file = m.rig.dir.join("midi.toml");
    MidiFile { version: 1, input: Some("Sim Keys".into()), mappings: m.ctl.mappings() }.save(&file).unwrap();
    let back = MidiFile::load(&file).unwrap();
    assert_eq!(back.mappings, vec![Mapping { pickup: true, ..learned }]);
    let (mut again, _hook) = MidiController::new(48000, BLOCK);
    again.set_mappings(&back.mappings);
    let q = midi_queues(0, 64);
    let mut sink = q.sink;
    let spy = Spy { p: &m.rig.player, sent: RefCell::new(vec![]) };
    again.attach(&spy, Some(MidiParts::simulated("Sim Keys", q.control, q.stats)));
    let at = |v: f64| Some(v);
    sink.handle_at(1, 0, &[0xB0, 7, 104]);
    let e = again.poll(Instant::now(), &spy, None, &|_| at(-6.0));
    assert!(e.iter().any(|e| matches!(e, Event::Moved { .. })), "{e:?}");
}

/// A MIDI file at 96 ticks a beat: a bar of rest, a C major triad 2 beats long, then C5 for 100
/// ticks.
fn triad_file() -> Vec<u8> {
    let mut f = b"MThd".to_vec();
    f.extend(6u32.to_be_bytes());
    f.extend(0u16.to_be_bytes());
    f.extend(1u16.to_be_bytes());
    f.extend(96u16.to_be_bytes());
    let mut ev: Vec<u8> = vec![];
    let delta = |ev: &mut Vec<u8>, mut d: u32| {
        let mut b = vec![(d & 0x7F) as u8];
        d >>= 7;
        while d > 0 {
            b.insert(0, 0x80 | (d & 0x7F) as u8);
            d >>= 7;
        }
        ev.extend(b);
    };
    delta(&mut ev, 384);
    ev.extend([0x90, 60, 100]);
    delta(&mut ev, 0);
    ev.extend([0x90, 64, 90]);
    delta(&mut ev, 0);
    ev.extend([0x90, 67, 80]);
    delta(&mut ev, 192);
    ev.extend([0x80, 60, 0]);
    delta(&mut ev, 0);
    ev.extend([0x80, 64, 0]);
    delta(&mut ev, 0);
    ev.extend([0x80, 67, 0]);
    delta(&mut ev, 0);
    ev.extend([0x90, 72, 127]);
    delta(&mut ev, 100);
    ev.extend([0x80, 72, 0]);
    delta(&mut ev, 0);
    ev.extend([0xFF, 0x2F, 0]);
    f.extend(b"MTrk");
    f.extend((ev.len() as u32).to_be_bytes());
    f.extend(&ev);
    f
}

#[test]
fn a_midi_file_imports_as_a_note_clip_that_renders() {
    let m = M::new("midi_import");
    let notes = midi::read_mid(&triad_file()).unwrap();
    assert_eq!(notes.len(), 4);
    let line = midi::import_line("keys", "C major", &notes, 3).unwrap();
    m.commands(&[line]);
    let got = song_notes(&m.rig.path, "keys", false);
    // bar 3 is tick 384; the file's rest bar moves the notes one bar on
    let b = 2 * 192 + 192;
    assert_eq!(got, vec![(b, 96, 60, 100), (b, 96, 64, 90), (b, 96, 67, 80), (b + 96, 50, 72, 127)]);
    let song = music_model::song::Song::load(&m.rig.path).unwrap();
    assert_eq!(song.clips[0].bars[0], 3);
    let mut ed = m.rig.editor();
    let r = render(&song, &mut ed, false);
    let bar = BAR as usize;
    assert!(rms(&r.premaster[0][..3 * bar - 4800]) < 1e-6, "sound before bar 4");
    assert!(rms(&r.premaster[0][3 * bar..4 * bar]) > 1e-3, "the imported notes do not play");
}

#[test]
fn a_midi_file_imported_into_3_4_bars_writes_3_4_note_text() {
    // 4/4 to bar 3, 3/4 from bar 4 (and 90 BPM from bar 3): the clip at bar 4 starts on beat 12,
    // and its text's bars are 3 beats long
    let m = M::with_song("midi_import_3_4", &click_song());
    let notes = midi::read_mid(&triad_file()).unwrap();
    let song = music_model::song::Song::load(&m.rig.path).unwrap();
    let line = midi::import_line("keys", &song, &notes, 4).unwrap();
    assert!(line.contains(" beats=9 "), "{line}");
    m.commands(&[line.clone()]);
    let song = music_model::song::Song::load(&m.rig.path).unwrap();
    let c = &song.clips[0];
    assert_eq!(c.bars, [4, 6], "{line}");
    let key = Key::parse(&song.info.key).unwrap();
    let at = (song.timing().beat_at(4.0) * 48.0).round() as i64;
    let r = song.clip_roll(c).unwrap();
    let mut got: Vec<(i64, i64, i64, u8)> =
        roll::sorted(&r.notes, &key, c.octave).iter().map(|n| (at + n.start, n.len, key.midi(&n.pitch, c.octave), n.vel)).collect();
    got.sort();
    // the file's 4 beats of rest: the triad starts on beat 2 of the clip's second bar
    let b = 576 + 192;
    assert_eq!(got, vec![(b, 96, 60, 100), (b, 96, 64, 90), (b, 96, 67, 80), (b + 96, 50, 72, 127)], "{line}");
}

// ------------------------------------------------------------------ the click on a MIDI take

/// The song with a tempo change (bar 3: 90 BPM) and a 3/4 change (bar 4), and the synth track.
fn click_song() -> String {
    format!("{}\n[[tempo]]\nbar = 3\nbpm = 90.0\n\n[[signature]]\nbar = 4\nnum = 3\nden = 4\n", song_text())
}

/// The clicks in a played buffer (left channel of interleaved stereo): the frame each begins at
/// and whether it is the high one (1.6 kHz: 32 zero crossings in 10 ms; the low one has 20).
fn clicks_in(played: &[f32]) -> Vec<(usize, bool)> {
    let left: Vec<f32> = played.iter().step_by(2).copied().collect();
    let mut out: Vec<(usize, bool)> = vec![];
    let mut i = 0;
    while i < left.len() {
        if left[i].abs() > 1e-4 {
            let w = &left[i..(i + 480).min(left.len())];
            let crossings = w.windows(2).filter(|p| (p[0] < 0.0) != (p[1] < 0.0)).count();
            out.push((i, crossings > 26));
            i += 9600;
        } else {
            i += 1;
        }
    }
    out
}

/// The beat frames of bars `from..=to` on the tempo map before `until`: (frame, first of bar).
fn beat_frames(t: &Tempo, from: i64, to: i64, until: i64) -> Vec<(i64, bool)> {
    let mut v = vec![];
    for bar in from - 1..to {
        let b0 = t.beat_of_bar(bar);
        let (num, den) = t.sig_at_beat(b0);
        for j in 0..num {
            let f = t.frame_of_beat(b0 + j as f64 * 4.0 / den as f64).round() as i64;
            if f < until {
                v.push((f, j == 0));
            }
        }
    }
    v
}

#[test]
fn a_midi_only_take_clicks_on_every_beat_through_a_tempo_change_and_a_3_4_bar_and_the_take_has_no_click() {
    let mut m = M::with_song("midi_click", &click_song());
    assert_eq!(m.tempo.sig_at_beat(m.tempo.beat_of_bar(2)), (4, 4));
    assert_eq!(m.tempo.sig_at_beat(m.tempo.beat_of_bar(3)), (3, 4));
    let before = m.played.len();
    // no sound input is open: the metronome joins the graph for the take, as midi_start does it
    m.rig.player.set_take_click(true);
    m.rig.player.click_for_take(true, 1);
    // record from bar 2 with one count-in bar: the transport starts at bar 1
    m.start_with(2, None, 1);
    // a note at bar 2 beat 1 and one at beat 2 of the 3/4 bar (bar 4)
    let n2 = m.tempo.frame_of_bar(1);
    let n4 = m.tempo.frame_of_beat(m.tempo.beat_of_bar(3) + 1.0).round() as i64;
    m.run_to(n2);
    m.send(&[0x90, 60, 60]);
    m.run_to(n2 + BEAT / 2);
    m.send(&[0x80, 60, 0]);
    m.run_to(n4);
    m.send(&[0x90, 64, 60]);
    m.run_to(n4 + BEAT / 2);
    m.send(&[0x80, 64, 0]);
    // stop half a beat into bar 5 (3/4 at 90 BPM: 32000 frames a beat)
    let stop_at = m.tempo.frame_of_bar(4) + 16000;
    m.run_to(stop_at);
    m.stop();
    m.rig.player.click_after_take(true);
    m.rig.player.set_take_click(false);
    m.run(BLOCK * 8);

    // the clicks in the live output are the tempo map's beats (4 + 4 + 4 + 3 + 1), accented on
    // the first beat of a bar
    let found = clicks_in(&m.played[before..]);
    let want = beat_frames(&m.tempo, 1, 5, stop_at);
    assert_eq!(want.len(), 16, "{want:?}");
    assert_eq!(found.len(), want.len(), "clicks heard: {found:?}\nwanted: {want:?}");
    let lag = found[0].0 as i64 - want[0].0;
    for (g, w) in found.iter().zip(want.iter()) {
        let d = g.0 as i64 - lag - w.0;
        assert!(d.abs() <= 3, "click at {} want {} (+{lag} lag): {d} frames off", g.0, w.0);
        assert_eq!(g.1, w.1, "accent on the first beat of a bar only: click at {}", g.0);
    }
    // 120 BPM is 24000 frames a beat, 90 BPM 32000
    assert!((found[1].0 - found[0].0) as i64 - 24000 <= 3);
    assert!(((found[9].0 - found[8].0) as i64 - 32000).abs() <= 3);

    // the take holds its two notes and nothing else; the song and its render hold no click
    let takes = m.finished();
    assert_eq!(takes.len(), 1);
    assert_eq!(takes[0].clip.notes.len(), 2, "{:?}", takes[0].clip.notes);
    // the song, as the app passes it: the take's text follows its 3/4 bars
    let song = music_model::song::Song::load(&m.rig.path).unwrap();
    let lines = midi::take_lines("keys", &song, &m.tempo, &takes, 0, "keys_midi1").unwrap();
    m.commands(&lines);
    let song = music_model::song::Song::load(&m.rig.path).unwrap();
    assert_eq!(song.clips.len(), 1);
    let mut ed = m.rig.editor();
    let r = render(&song, &mut ed, false);
    let pre = rms(&r.premaster[0][..m.tempo.frame_of_bar(1) as usize - 4800]);
    assert!(pre < 1e-6, "a click or the count-in is in the render: {pre}");

    // played again after the take, the graph has no metronome
    let before = m.played.len();
    m.rig.player.seek(0);
    m.rig.player.toggle();
    m.run(BLOCK * 200);
    m.rig.player.toggle();
    assert!(clicks_in(&m.played[before..]).is_empty(), "the metronome stays in the graph after the take");
}

#[test]
fn a_midi_take_with_the_metronome_off_clicks_the_count_in_only() {
    let mut m = M::with_song("midi_count_in", &click_song());
    let before = m.played.len();
    m.rig.player.set_take_click(true);
    m.rig.player.click_for_take(false, 1);
    m.start_with(2, None, 1);
    m.run_to(m.tempo.frame_of_bar(1) + 2 * BEAT);
    m.stop();
    let found = clicks_in(&m.played[before..]);
    assert_eq!(found.len(), 4, "only the 4 count-in beats: {found:?}");
    assert!(found[0].1 && !found[1].1 && !found[2].1 && !found[3].1, "{found:?}");

    // no count-in and the metronome off: silent
    m.rig.player.click_after_take(false);
    m.rig.player.set_take_click(false);
    m.run(BLOCK * 8);
    let before = m.played.len();
    m.rig.player.set_take_click(true);
    m.rig.player.click_for_take(false, 0);
    m.start_with(2, None, 0);
    m.run_to(m.tempo.frame_of_bar(1) + 2 * BEAT);
    m.stop();
    assert!(clicks_in(&m.played[before..]).is_empty());
}
