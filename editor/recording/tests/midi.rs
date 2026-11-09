//! MIDI input: parsing and time stamps, placing messages on the timeline, recording note clips,
//! the note text export, live thru, and MIDI learn. Nothing here needs a MIDI port.

mod common;

use common::*;
use engine::{render, Device, DeviceKind, DeviceSlot, Event, GraphSpec, Note, NoteClip, NodeSpec, ParamInfo, ProcessCtx, RenderOptions, TempoMap, Transport};
use engine::{ClipSet, DeviceInfo};
use engine::devices::{TestSynth, Wave};
use recording::clock::SyncEntry;
use recording::learn::{Binding, MidiLearn};
use recording::midi::{midi_queues, MidiMessage, MidiQueues};
use recording::midi_record::{MidiOptions, MidiRecorder, MidiRecorderEvent, MidiTake, Quantize};
use recording::notetext::{to_note_text, TextContext};
use recording::sim::SimConfig;
use recording::thru::{BendTarget, Thru, PARAM_CHANNEL, PARAM_ON, PARAM_TRANSPOSE};
use recording::timeline::{MidiClock, Resolved};
use recording::RecordPlan;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------------------------
// Messages and the sink

#[test]
fn every_message_kind_round_trips_through_its_bytes() {
    let all = [
        MidiMessage::NoteOn { channel: 0, key: 60, velocity: 100 },
        MidiMessage::NoteOn { channel: 15, key: 127, velocity: 1 },
        MidiMessage::NoteOff { channel: 3, key: 0, velocity: 64 },
        MidiMessage::PolyPressure { channel: 2, key: 70, pressure: 9 },
        MidiMessage::ControlChange { channel: 1, controller: 64, value: 127 },
        MidiMessage::ProgramChange { channel: 9, program: 5 },
        MidiMessage::ChannelPressure { channel: 4, pressure: 33 },
        MidiMessage::PitchBend { channel: 0, value: -8192 },
        MidiMessage::PitchBend { channel: 0, value: 0 },
        MidiMessage::PitchBend { channel: 7, value: 8191 },
        MidiMessage::PitchBend { channel: 7, value: -1 },
    ];
    for m in all {
        assert_eq!(MidiMessage::parse(&m.bytes()), Some(m), "{m:?}");
    }
}

#[test]
fn a_note_on_with_velocity_zero_is_a_note_off() {
    assert_eq!(MidiMessage::parse(&[0x92, 60, 0]), Some(MidiMessage::NoteOff { channel: 2, key: 60, velocity: 0 }));
}

#[test]
fn pitch_bend_is_14_bit_with_zero_at_rest() {
    // lsb first
    assert_eq!(MidiMessage::parse(&[0xE0, 0x00, 0x40]), Some(MidiMessage::PitchBend { channel: 0, value: 0 }));
    assert_eq!(MidiMessage::parse(&[0xE0, 0x00, 0x00]), Some(MidiMessage::PitchBend { channel: 0, value: -8192 }));
    assert_eq!(MidiMessage::parse(&[0xE5, 0x7F, 0x7F]), Some(MidiMessage::PitchBend { channel: 5, value: 8191 }));
    assert_eq!(MidiMessage::parse(&[0xE0, 0x01, 0x40]), Some(MidiMessage::PitchBend { channel: 0, value: 1 }));
}

#[test]
fn system_and_malformed_bytes_are_not_messages() {
    for bytes in [&[][..], &[0xF8], &[0xFE], &[0xF0, 1, 2, 0xF7], &[0x90, 60], &[0x90], &[0x90, 200, 1], &[0x90, 60, 200], &[60, 60, 60], &[0xC0]] {
        assert_eq!(MidiMessage::parse(bytes), None, "{bytes:?}");
    }
    // program change and channel pressure take one data byte
    assert!(MidiMessage::parse(&[0xC0, 5]).is_some());
    assert!(MidiMessage::parse(&[0xD0, 5]).is_some());
}

#[test]
fn the_sink_stamps_and_counts() {
    let MidiQueues { mut sink, mut control, mut live, stats } = midi_queues(3, 4);
    sink.handle_at(123, 456, &[0x90, 60, 100]);
    sink.handle_at(130, 460, &[0xF8]);
    sink.handle_at(140, 470, &[0x90, 60]);
    let e = control.pop().unwrap();
    assert_eq!((e.ns, e.device_us, e.port), (123, 456, 3));
    assert_eq!(e.message, MidiMessage::NoteOn { channel: 0, key: 60, velocity: 100 });
    assert!(control.pop().is_err());
    assert_eq!(live.pop().unwrap(), e);
    assert_eq!(stats.received.load(Ordering::Relaxed), 1);
    assert_eq!(stats.ignored.load(Ordering::Relaxed), 2);
    assert_eq!(stats.dropped.load(Ordering::Relaxed), 0);
}

#[test]
fn a_full_queue_drops_and_counts_without_blocking() {
    let MidiQueues { mut sink, mut control, stats, .. } = midi_queues(0, 4);
    for k in 0..7u8 {
        sink.handle_at(k as u64, 0, &[0x90, 40 + k, 90]);
    }
    assert_eq!(stats.received.load(Ordering::Relaxed), 7);
    assert_eq!(stats.dropped.load(Ordering::Relaxed), 3);
    // the audio thread's queue was never read either
    assert_eq!(stats.live_dropped.load(Ordering::Relaxed), 3);
    // the first four are the ones kept, in order
    for k in 0..4u8 {
        assert_eq!(control.pop().unwrap().message, MidiMessage::NoteOn { channel: 0, key: 40 + k, velocity: 90 });
    }
    assert!(control.pop().is_err());
}

// ---------------------------------------------------------------------------------------------
// The clock

fn ns_of(frame: f64) -> u64 {
    (frame * 1e9 / 48000.0).round() as u64
}

/// A tick of a callback that began at `t` frames of the device clock.
fn tick(c: &mut MidiClock, t: f64, pos_end: i64, frames: u32, playing: bool) {
    c.push(SyncEntry { pos_end, frames, received: 0, playing, graph_latency: 0, ns: ns_of(t) });
}

fn at(r: Resolved) -> (i64, u32) {
    match r {
        Resolved::At { frame, pass } => (frame, pass),
        other => panic!("expected a position, got {other:?}"),
    }
}

#[test]
fn a_steady_transport_places_events_to_the_frame() {
    let mut c = MidiClock::without_reader(48000);
    let base = 5000i64;
    for k in 0..100u32 {
        tick(&mut c, k as f64 * 480.0, base + 480 * (k as i64 + 1), 480, true);
    }
    for f in [3.0, 1234.4, 20000.5, 47000.0, 47519.0] {
        let (frame, pass) = at(c.resolve(ns_of(f)));
        assert_eq!(pass, 0);
        assert!((frame - (base + f.round() as i64)).abs() <= 1, "device frame {f}: placed at {frame}, expected {}", base + f.round() as i64);
    }
}

#[test]
fn an_event_newer_than_the_newest_tick_waits_for_the_next_one() {
    let mut c = MidiClock::without_reader(48000);
    for k in 0..20u32 {
        tick(&mut c, k as f64 * 480.0, 480 * (k as i64 + 1), 480, true);
    }
    let newer = ns_of(19.0 * 480.0 + 100.0);
    assert_eq!(c.resolve(newer), Resolved::Pending);
    // at the end of a recording the playing segment places it
    let (frame, _) = at(c.resolve_or_extrapolate(newer));
    assert!((frame - (19 * 480 + 100)).abs() <= 1, "{frame}");
    // the next tick settles it
    tick(&mut c, 20.0 * 480.0, 480 * 21, 480, true);
    let (frame, _) = at(c.resolve(newer));
    assert!((frame - (19 * 480 + 100)).abs() <= 1, "{frame}");
}

#[test]
fn late_callbacks_do_not_move_the_events() {
    let mut c = MidiClock::without_reader(48000);
    for k in 0..200u32 {
        // every fifth callback runs 4 ms late, and two in seven run 1 ms early
        let jitter = if k % 5 == 0 {
            4.0 * 48.0
        } else if k % 7 == 2 || k % 7 == 5 {
            -48.0
        } else {
            0.0
        };
        tick(&mut c, k as f64 * 480.0 + jitter, 480 * (k as i64 + 1), 480, true);
    }
    for f in [10000.0, 40000.0, 70000.0, 95000.0] {
        let (frame, _) = at(c.resolve(ns_of(f)));
        assert!((frame - f as i64).abs() <= 1, "device frame {f}: placed at {frame}");
    }
}

#[test]
fn a_stop_and_a_seek_start_a_new_segment() {
    let mut c = MidiClock::without_reader(48000);
    // 50 callbacks playing from 0, 10 stopped, 50 playing again from 1,000,000
    for k in 0..50u32 {
        tick(&mut c, k as f64 * 480.0, 480 * (k as i64 + 1), 480, true);
    }
    for k in 50..60u32 {
        tick(&mut c, k as f64 * 480.0, 24000, 480, false);
    }
    for k in 60..110u32 {
        tick(&mut c, k as f64 * 480.0, 1_000_000 + 480 * (k as i64 - 59), 480, true);
    }
    // while it ran
    assert!((at(c.resolve(ns_of(10000.0))).0 - 10000).abs() <= 1);
    // while it was stopped
    assert_eq!(c.resolve(ns_of(55.0 * 480.0 + 100.0)), Resolved::Stopped);
    // after the seek
    let f = 70.0 * 480.0 + 240.0;
    let (frame, pass) = at(c.resolve(ns_of(f)));
    assert_eq!(pass, 0);
    assert!((frame - (1_000_000 + 10 * 480 + 240)).abs() <= 1, "{frame}");
}

#[test]
fn before_the_first_tick_the_transport_was_not_playing() {
    let mut c = MidiClock::without_reader(48000);
    for k in 10..30u32 {
        tick(&mut c, k as f64 * 480.0, 480 * (k as i64 + 1), 480, true);
    }
    assert_eq!(c.resolve(ns_of(100.0)), Resolved::Stopped);
    assert_eq!(MidiClock::without_reader(48000).resolve(5), Resolved::Pending);
}

/// Ticks of a transport looping over [a, b) with callbacks of `block` frames, from `a`.
fn looped_clock(a: i64, b: i64, block: i64, callbacks: i64) -> MidiClock {
    let mut c = MidiClock::without_reader(48000);
    c.set_loop(Some((a, b)));
    let l = b - a;
    for k in 0..callbacks {
        let unwrapped_end = a + block * (k + 1);
        let pos_end = a + (unwrapped_end - a) % l;
        tick(&mut c, (k * block) as f64, pos_end, block as u32, true);
    }
    c
}

#[test]
fn a_loop_gives_the_position_in_the_loop_and_the_pass() {
    // the wrap falls inside a callback (512 does not divide 96000)
    let (a, b) = (96000i64, 192000i64);
    let c = looped_clock(a, b, 512, 1000);
    for (device_frame, want_frame, want_pass) in [
        (1000i64, a + 1000, 0u32),
        (95999, b - 1, 0),
        (96000, a, 1),
        (96001, a + 1, 1),
        (150000, a + 54000, 1),
        (192000, a, 2),
        (300000, a + 12000, 3),
        (400000, a + 16000, 4),
    ] {
        let (frame, pass) = at(c.resolve(ns_of(device_frame as f64)));
        assert_eq!((frame, pass), (want_frame, want_pass), "device frame {device_frame}");
    }
    assert_eq!(c.audible_loop(), Some((a, b)));
}

#[test]
fn a_loop_that_wraps_at_a_callback_end_counts_its_passes() {
    let (a, b) = (0i64, 48000i64);
    let c = looped_clock(a, b, 480, 500);
    for (device_frame, want_frame, want_pass) in [(100i64, 100i64, 0u32), (47999, 47999, 0), (48000, 0, 1), (100000, 4000, 2), (200000, 8000, 4)] {
        let (frame, pass) = at(c.resolve(ns_of(device_frame as f64)));
        assert_eq!((frame, pass), (want_frame, want_pass), "device frame {device_frame}");
    }
}

// ---------------------------------------------------------------------------------------------
// Recording through the real engine

const OUT_LATENCY: i64 = 512;

/// The engine playing on the simulated device, a MIDI recorder on its ticks, and a player who
/// presses keys at the moment they hear a timeline frame.
struct M {
    r: Rig,
    rec: MidiRecorder,
    q: MidiQueues,
    plan: Option<RecordPlan>,
    t_play: u64,
    block: u64,
    schedule: Vec<(u64, MidiMessage)>,
    out: Vec<MidiRecorderEvent>,
}

impl M {
    fn new() -> M {
        M::with_config(SimConfig::default())
    }

    /// `cfg.out_latency` must be `OUT_LATENCY`.
    fn with_config(cfg: SimConfig) -> M {
        let block = cfg.out_block as u64;
        let mut r = rig_with(cfg, 8, false);
        r.lat.set_output_frames(OUT_LATENCY as u32);
        let clock = r.midi_clock.take().unwrap();
        let rec = MidiRecorder::new(clock, r.lat.clone(), r.tempo.clone());
        M { r, rec, q: midi_queues(0, 8192), plan: None, t_play: 0, block, schedule: vec![], out: vec![] }
    }

    fn plan(&self, start_bar: i64, punch: Option<(i64, i64)>, looped: Option<(i64, i64)>, count_in: u32) -> RecordPlan {
        let dir = self.r.dir.path().to_path_buf();
        RecordPlan::from_bars(&self.r.tempo, start_bar, punch, looped, count_in, &dir, "m")
    }

    fn start(&mut self, plan: RecordPlan) {
        // The engine takes a command when it starts its next 256-frame block, so the first frame
        // of the new transport reaches the device after the rest of the block in the FIFO.
        let callbacks = self.r.sim.t.div_ceil(self.block);
        let delivered = callbacks * self.block;
        let rest_of_block = (256 - delivered % 256) % 256;
        self.t_play = delivered + rest_of_block;
        self.rec.arm(&plan);
        self.r.eng.set_loop(plan.loop_range);
        self.r.eng.seek(plan.transport_start);
        self.r.eng.play();
        self.plan = Some(plan);
    }

    /// The device time (ns) at which the player hears timeline frame `x` in pass `pass` of a loop.
    fn heard(&self, x: i64, pass: u32) -> u64 {
        let p = self.plan.as_ref().unwrap();
        let l = p.loop_range.map(|(a, b)| b - a).unwrap_or(0);
        let t = self.t_play as i64 + (x - p.transport_start) + pass as i64 * l + OUT_LATENCY;
        self.r.sim.ns_at(t as u64)
    }

    fn press(&mut self, x: i64, pass: u32, m: MidiMessage) {
        let ns = self.heard(x, pass);
        self.schedule.push((ns, m));
    }

    fn note(&mut self, from: i64, to: i64, key: u8, velocity: u8) {
        self.press(from, 0, MidiMessage::NoteOn { channel: 0, key, velocity });
        self.press(to, 0, MidiMessage::NoteOff { channel: 0, key, velocity: 0 });
    }

    fn step(&mut self) {
        self.r.sim.run(self.block);
        self.r.eng.poll();
        let now = self.r.sim.ns_at(self.r.sim.t);
        self.schedule.sort_by_key(|e| e.0);
        while let Some(&(ns, m)) = self.schedule.first() {
            if ns >= now {
                break;
            }
            self.q.sink.handle_at(ns, 0, &m.bytes());
            self.schedule.remove(0);
        }
        let ev = self.rec.poll(&mut self.q.control);
        self.out.extend(ev);
    }

    /// Run until the player has heard timeline frame `x` (in `pass`), and a little more.
    fn run_to(&mut self, x: i64, pass: u32) {
        let target = self.heard(x, pass);
        let target = (target as f64 * 48000.0 / 1e9) as u64 + 2048;
        while self.r.sim.t < target {
            self.step();
        }
    }

    /// Stop at timeline frame `end` and collect every take.
    fn finish(&mut self, end: i64) -> Vec<MidiTake> {
        let ev = self.rec.finish(&mut self.q.control, end);
        self.out.extend(ev);
        self.r.eng.stop();
        self.rec.takes().to_vec()
    }
}

fn near(a: u64, b: i64) -> bool {
    (a as i64 - b).abs() <= 1
}

fn assert_note(n: &Note, start: i64, length: i64, key: u8, velocity: u8) {
    assert!(near(n.start, start), "note start {} expected {start}", n.start);
    assert!(near(n.length, length), "note length {} expected {length}", n.length);
    assert_eq!(n.key, key);
    assert!((n.velocity - velocity as f32 / 127.0).abs() < 1e-6, "velocity {}", n.velocity);
    assert_eq!(n.channel, 0);
}

#[test]
fn notes_land_where_the_player_heard_the_music() {
    let mut m = M::new();
    let plan = m.plan(2, None, None, 0);
    m.start(plan);
    m.note(BAR + 24000, BAR + 48000, 60, 100);
    m.note(BAR + 60000, BAR + 70001, 64, 64);
    m.run_to(BAR + 90000, 0);
    let takes = m.finish(BAR + 90000);
    assert_eq!(takes.len(), 1);
    let t = &takes[0];
    assert_eq!((t.pass, t.clip.start, t.clip.length), (0, BAR, 90000));
    assert_eq!(t.clip.notes.len(), 2);
    assert_note(&t.clip.notes[0], 24000, 24000, 60, 100);
    assert_note(&t.clip.notes[1], 60000, 10001, 64, 64);
    assert!(!t.quantized);
    assert_eq!(t.cut_notes, 0);
    assert_eq!(m.out.len(), 1, "one finished take: {:?}", m.out);
}

#[test]
fn quantize_is_off_by_default() {
    let o = MidiOptions::default();
    assert!(o.quantize.is_none());
    assert_eq!(o.offset_frames, 0);
    assert!(o.record_controllers);
    assert_eq!(o.channel, None);
}

#[test]
fn the_output_latency_and_the_offset_move_the_notes() {
    // a latency the recorder does not know: the notes come out that much late
    let mut m = M::new();
    m.r.lat.set_output_frames(0);
    let plan = m.plan(2, None, None, 0);
    m.start(plan);
    m.note(BAR + 10000, BAR + 20000, 60, 100);
    m.run_to(BAR + 30000, 0);
    let t = m.finish(BAR + 30000).remove(0);
    assert_note(&t.clip.notes[0], 10000 + OUT_LATENCY, 10000, 60, 100);

    // the manual offset moves them earlier
    let mut m = M::new();
    m.rec.set_options(MidiOptions { offset_frames: 300, ..MidiOptions::default() });
    let plan = m.plan(2, None, None, 0);
    m.start(plan);
    m.note(BAR + 10000, BAR + 20000, 60, 100);
    m.run_to(BAR + 30000, 0);
    let t = m.finish(BAR + 30000).remove(0);
    assert_note(&t.clip.notes[0], 10000 - 300, 10000, 60, 100);
}

#[test]
fn the_count_in_is_not_recorded() {
    let mut m = M::new();
    let plan = m.plan(2, None, None, 1);
    assert_eq!(plan.transport_start, 0);
    m.start(plan);
    // a note in the count-in, one that begins in it and ends after it, and the real one
    m.note(BAR / 2, BAR / 2 + 5000, 60, 100);
    m.press(BAR - 1000, 0, MidiMessage::NoteOn { channel: 0, key: 62, velocity: 100 });
    m.press(BAR + 5000, 0, MidiMessage::NoteOff { channel: 0, key: 62, velocity: 0 });
    m.note(BAR + 8000, BAR + 9000, 64, 80);
    m.run_to(BAR + 20000, 0);
    let t = m.finish(BAR + 20000).remove(0);
    assert_eq!(t.clip.start, BAR);
    assert_eq!(t.clip.notes.len(), 1, "{:?}", t.clip.notes);
    assert_note(&t.clip.notes[0], 8000, 1000, 64, 80);
    // the two messages of the first note and the note on that began in the count-in; the
    // note off after the start finds nothing held and is not counted
    assert_eq!(m.rec.skipped, 3);
}

#[test]
fn nothing_played_before_the_transport_runs_is_recorded() {
    let mut m = M::new();
    let plan = m.plan(2, None, None, 0);
    m.start(plan);
    // a message stamped a little before the first callback ran
    let early = m.r.sim.ns_at(m.t_play - 600);
    m.q.sink.handle_at(early, 0, &MidiMessage::NoteOn { channel: 0, key: 60, velocity: 100 }.bytes());
    m.note(BAR + 100, BAR + 200, 61, 90);
    m.run_to(BAR + 5000, 0);
    let t = m.finish(BAR + 5000).remove(0);
    assert_eq!(t.clip.notes.len(), 1);
    assert_eq!(t.clip.notes[0].key, 61);
    assert_eq!(m.rec.skipped, 1);
}

#[test]
fn a_punch_records_only_inside_the_range_and_cuts_held_notes() {
    let mut m = M::new();
    // punch in at bar 2, out at the end of bar 2
    let plan = m.plan(1, Some((2, 2)), None, 0);
    assert_eq!(plan.punch, Some((BAR, 2 * BAR)));
    m.start(plan);
    m.note(BAR / 2, BAR / 2 + 3000, 55, 100); // before the punch in
    m.note(BAR + 10000, BAR + 20000, 60, 100); // inside
    m.press(2 * BAR - 10000, 0, MidiMessage::NoteOn { channel: 0, key: 67, velocity: 70 }); // held past the punch out
    m.press(2 * BAR + 10000, 0, MidiMessage::NoteOff { channel: 0, key: 67, velocity: 0 });
    m.note(2 * BAR + 20000, 2 * BAR + 30000, 72, 100); // after
    m.run_to(2 * BAR + 40000, 0);
    let takes = m.finish(2 * BAR + 40000);
    assert_eq!(takes.len(), 1);
    let t = &takes[0];
    assert_eq!((t.clip.start, t.clip.length), (BAR, BAR as u64));
    assert_eq!(t.clip.notes.len(), 2, "{:?}", t.clip.notes);
    assert_note(&t.clip.notes[0], 10000, 10000, 60, 100);
    assert_note(&t.clip.notes[1], BAR - 10000, 10000, 67, 70);
    assert_eq!(t.cut_notes, 1);
    assert!(m.out.contains(&MidiRecorderEvent::PunchedOut), "{:?}", m.out);
    assert!(!m.rec.recording());
}

#[test]
fn a_loop_makes_one_take_per_pass() {
    let mut m = M::new();
    let plan = m.plan(2, None, Some((2, 2)), 0);
    assert_eq!(plan.loop_range, Some((BAR, 2 * BAR)));
    m.start(plan);
    // pass 0, pass 1 (with a bend), nothing in pass 2
    m.press(BAR + 10000, 0, MidiMessage::NoteOn { channel: 0, key: 60, velocity: 100 });
    m.press(BAR + 20000, 0, MidiMessage::NoteOff { channel: 0, key: 60, velocity: 0 });
    m.press(BAR + 30000, 1, MidiMessage::NoteOn { channel: 0, key: 62, velocity: 90 });
    m.press(BAR + 35000, 1, MidiMessage::PitchBend { channel: 0, value: 4000 });
    m.press(BAR + 40000, 1, MidiMessage::NoteOff { channel: 0, key: 62, velocity: 0 });
    m.press(BAR + 50000, 1, MidiMessage::NoteOn { channel: 0, key: 64, velocity: 90 });
    // still held when the loop wraps: it ends at the loop end
    m.run_to(BAR + 60000, 2);
    let takes = m.finish(BAR + 60000);
    assert_eq!(takes.len(), 2, "{takes:?}");
    assert_eq!(takes[0].pass, 0);
    assert_eq!((takes[0].clip.start, takes[0].clip.length), (BAR, BAR as u64));
    assert_eq!(takes[0].clip.notes.len(), 1);
    assert_note(&takes[0].clip.notes[0], 10000, 10000, 60, 100);
    assert_eq!(takes[1].pass, 1);
    assert_eq!((takes[1].clip.start, takes[1].clip.length), (BAR, BAR as u64));
    assert_eq!(takes[1].clip.notes.len(), 2, "{:?}", takes[1].clip.notes);
    assert_note(&takes[1].clip.notes[0], 30000, 10000, 62, 90);
    assert_note(&takes[1].clip.notes[1], 50000, BAR - 50000, 64, 90);
    assert_eq!(takes[1].cut_notes, 1);
    assert_eq!(takes[1].bends.len(), 1);
    assert!(near(takes[1].bends[0].frame, 35000) && takes[1].bends[0].value == 4000);
    assert_ne!(takes[0].id, takes[1].id);
}

#[test]
fn a_loop_started_inside_the_loop_makes_a_shorter_first_take() {
    let mut m = M::new();
    // loop bars 2 to 3, start at the middle of bar 2
    let dir = m.r.dir.path().to_path_buf();
    let plan = RecordPlan::from_frames(&m.r.tempo, BAR + BAR / 2, None, Some((BAR, 3 * BAR)), 0, &dir, "m");
    m.start(plan);
    m.note(BAR + BAR / 2 + 1000, BAR + BAR / 2 + 2000, 60, 100);
    // in the second pass, from the loop start
    m.press(BAR + 1000, 1, MidiMessage::NoteOn { channel: 0, key: 62, velocity: 100 });
    m.press(BAR + 2000, 1, MidiMessage::NoteOff { channel: 0, key: 62, velocity: 0 });
    m.run_to(BAR + 5000, 1);
    let takes = m.finish(BAR + 5000);
    assert_eq!(takes.len(), 2, "{takes:?}");
    assert_eq!((takes[0].clip.start, takes[0].clip.length), (BAR + BAR / 2, (3 * BAR - BAR - BAR / 2) as u64));
    assert_note(&takes[0].clip.notes[0], 1000, 1000, 60, 100);
    assert_eq!(takes[1].clip.start, BAR);
    assert_note(&takes[1].clip.notes[0], 1000, 1000, 62, 100);
}

#[test]
fn a_loop_that_wraps_inside_an_engine_block_places_the_notes_of_every_pass() {
    // 60077 frames is not a multiple of the 256-frame engine block, and 480-frame callbacks
    // leave part of a block undelivered at each tick
    let cfg = SimConfig { out_block: 480, in_block: 333, out_latency: 512, in_latency: 0, loopback: true, input_first: false };
    let mut m = M::with_config(cfg);
    let (a, len) = (100000i64, 60077i64);
    let dir = m.r.dir.path().to_path_buf();
    let plan = RecordPlan::from_frames(&m.r.tempo, a, None, Some((a, a + len)), 0, &dir, "m");
    m.start(plan);
    for pass in 0..3u32 {
        let k = (pass as i64 + 1) * 1000;
        m.press(a + 10000 + k, pass, MidiMessage::NoteOn { channel: 0, key: 60 + pass as u8, velocity: 100 });
        m.press(a + 12000 + k, pass, MidiMessage::NoteOff { channel: 0, key: 60 + pass as u8, velocity: 0 });
    }
    // notes just before and just after the wrap of pass 1
    m.press(a + len - 300, 1, MidiMessage::NoteOn { channel: 0, key: 80, velocity: 100 });
    m.press(a + len - 100, 1, MidiMessage::NoteOff { channel: 0, key: 80, velocity: 0 });
    m.press(a + 100, 2, MidiMessage::NoteOn { channel: 0, key: 81, velocity: 100 });
    m.press(a + 300, 2, MidiMessage::NoteOff { channel: 0, key: 81, velocity: 0 });
    m.run_to(a + 20000, 2);
    let takes = m.finish(a + 20000);
    assert_eq!(takes.len(), 3, "{takes:?}");
    for (pass, t) in takes.iter().enumerate() {
        assert_eq!(t.pass, pass as u32);
        assert_eq!((t.clip.start, t.pass), (a, pass as u32));
    }
    assert_eq!((takes[0].clip.length, takes[1].clip.length), (len as u64, len as u64));
    assert_eq!(takes[0].clip.notes.len(), 1);
    assert_note(&takes[0].clip.notes[0], 11000, 2000, 60, 100);
    assert_eq!(takes[1].clip.notes.len(), 2);
    assert_note(&takes[1].clip.notes[0], 12000, 2000, 61, 100);
    assert_note(&takes[1].clip.notes[1], len - 300, 200, 80, 100);
    assert_eq!(takes[2].clip.notes.len(), 2);
    assert_note(&takes[2].clip.notes[0], 100, 200, 81, 100);
    assert_note(&takes[2].clip.notes[1], 13000, 2000, 62, 100);
}

#[test]
fn the_sustain_pedal_holds_released_notes() {
    let mut m = M::new();
    let plan = m.plan(2, None, None, 0);
    m.start(plan);
    let cc = |value| MidiMessage::ControlChange { channel: 0, controller: 64, value };
    // a note released before the pedal goes down is not held
    m.note(BAR + 1000, BAR + 3000, 60, 100);
    m.press(BAR + 5000, 0, cc(127));
    m.note(BAR + 6000, BAR + 8000, 64, 100); // sounds until the pedal comes up
    m.press(BAR + 7000, 0, MidiMessage::NoteOn { channel: 0, key: 67, velocity: 100 });
    m.press(BAR + 9000, 0, MidiMessage::NoteOff { channel: 0, key: 67, velocity: 0 });
    m.press(BAR + 20000, 0, cc(0));
    m.run_to(BAR + 30000, 0);
    let t = m.finish(BAR + 30000).remove(0);
    assert_eq!(t.clip.notes.len(), 3, "{:?}", t.clip.notes);
    assert_note(&t.clip.notes[0], 1000, 2000, 60, 100);
    assert_note(&t.clip.notes[1], 6000, 14000, 64, 100);
    assert_note(&t.clip.notes[2], 7000, 13000, 67, 100);
    assert_eq!(t.pedal.len(), 2);
    assert!(near(t.pedal[0].frame, 5000) && t.pedal[0].down);
    assert!(near(t.pedal[1].frame, 20000) && !t.pedal[1].down);
}

#[test]
fn channel_and_key_pressure_are_kept_unless_switched_off() {
    for keep in [true, false] {
        let mut m = M::new();
        m.rec.set_options(MidiOptions { record_controllers: keep, ..MidiOptions::default() });
        let plan = m.plan(2, None, None, 0);
        m.start(plan);
        m.press(BAR + 2000, 0, MidiMessage::ChannelPressure { channel: 0, pressure: 70 });
        m.press(BAR + 4000, 0, MidiMessage::PolyPressure { channel: 0, key: 60, pressure: 33 });
        m.note(BAR + 7000, BAR + 8000, 60, 100);
        m.run_to(BAR + 10000, 0);
        let t = m.finish(BAR + 10000).remove(0);
        if keep {
            assert_eq!(t.pressure.len(), 2);
            assert!(near(t.pressure[0].frame, 2000));
            assert_eq!((t.pressure[0].key, t.pressure[0].value), (None, 70));
            assert!(near(t.pressure[1].frame, 4000));
            assert_eq!((t.pressure[1].key, t.pressure[1].value), (Some(60), 33));
        } else {
            assert!(t.pressure.is_empty());
        }
    }
}

#[test]
fn bends_and_controllers_are_kept_unless_switched_off() {
    for keep in [true, false] {
        let mut m = M::new();
        m.rec.set_options(MidiOptions { record_controllers: keep, ..MidiOptions::default() });
        let plan = m.plan(2, None, None, 0);
        m.start(plan);
        m.press(BAR + 2000, 0, MidiMessage::PitchBend { channel: 0, value: -8192 });
        m.press(BAR + 4000, 0, MidiMessage::ControlChange { channel: 2, controller: 1, value: 99 });
        m.press(BAR + 6000, 0, MidiMessage::PitchBend { channel: 0, value: 8191 });
        m.note(BAR + 7000, BAR + 8000, 60, 100);
        m.run_to(BAR + 10000, 0);
        let t = m.finish(BAR + 10000).remove(0);
        assert_eq!(t.clip.notes.len(), 1);
        if keep {
            assert_eq!(t.bends.len(), 2);
            assert!(near(t.bends[0].frame, 2000) && t.bends[0].value == -8192);
            assert!(near(t.bends[1].frame, 6000) && t.bends[1].value == 8191);
            assert_eq!(t.controllers.len(), 1);
            assert!(near(t.controllers[0].frame, 4000));
            assert_eq!((t.controllers[0].channel, t.controllers[0].controller, t.controllers[0].value), (2, 1, 99));
        } else {
            assert!(t.bends.is_empty() && t.controllers.is_empty() && t.pedal.is_empty());
        }
    }
}

#[test]
fn one_channel_can_be_recorded_alone() {
    let mut m = M::new();
    m.rec.set_options(MidiOptions { channel: Some(1), ..MidiOptions::default() });
    let plan = m.plan(2, None, None, 0);
    m.start(plan);
    m.press(BAR + 1000, 0, MidiMessage::NoteOn { channel: 0, key: 60, velocity: 100 });
    m.press(BAR + 2000, 0, MidiMessage::NoteOff { channel: 0, key: 60, velocity: 0 });
    m.press(BAR + 3000, 0, MidiMessage::NoteOn { channel: 1, key: 62, velocity: 100 });
    m.press(BAR + 4000, 0, MidiMessage::NoteOff { channel: 1, key: 62, velocity: 0 });
    m.run_to(BAR + 6000, 0);
    let t = m.finish(BAR + 6000).remove(0);
    assert_eq!(t.clip.notes.len(), 1);
    assert_eq!(t.clip.notes[0].key, 62);
}

#[test]
fn quantize_snaps_starts_and_keeps_or_snaps_the_lengths() {
    // a sixteenth is 6000 frames at 120 BPM
    for ends in [false, true] {
        let mut m = M::new();
        m.rec.set_options(MidiOptions { quantize: Some(Quantize { steps_per_bar: 16, ends }), ..MidiOptions::default() });
        let plan = m.plan(2, None, None, 0);
        m.start(plan);
        m.note(BAR + 6000 + 1500, BAR + 6000 + 1500 + 7000, 60, 100); // late by 1500, 7000 long
        m.note(BAR + 24000 - 1000, BAR + 30000 - 400, 62, 100); // early by 1000
        m.run_to(BAR + 40000, 0);
        let t = m.finish(BAR + 40000).remove(0);
        assert!(t.quantized);
        assert_eq!(t.clip.notes.len(), 2);
        assert_eq!(t.clip.notes[0].start, 6000);
        assert_eq!(t.clip.notes[1].start, 24000);
        if ends {
            // 7000 from 7500 ends at 14500: the grid point 12000 or 18000 (14500 is nearer 12000)
            assert_eq!(t.clip.notes[0].length, 12000 - 6000);
            assert_eq!(t.clip.notes[1].length, 30000 - 24000);
        } else {
            assert!(near(t.clip.notes[0].length, 7000));
            assert!(near(t.clip.notes[1].length, 6600));
        }
    }
}

#[test]
fn an_empty_recording_makes_no_take() {
    let mut m = M::new();
    let plan = m.plan(2, None, None, 0);
    m.start(plan);
    m.run_to(BAR + 20000, 0);
    assert!(m.finish(BAR + 20000).is_empty());
    assert!(m.out.is_empty());
}

#[test]
fn removing_a_take_takes_it_out_of_the_list() {
    let mut m = M::new();
    let plan = m.plan(2, None, None, 0);
    m.start(plan);
    m.note(BAR + 1000, BAR + 2000, 60, 100);
    m.run_to(BAR + 5000, 0);
    let id = m.finish(BAR + 5000)[0].id;
    assert!(m.rec.remove_take(id).is_some());
    assert!(m.rec.takes().is_empty());
    assert!(m.rec.remove_take(id).is_none());
}

#[test]
fn a_recorded_clip_plays_in_the_engine_where_it_was_played() {
    let mut m = M::new();
    let plan = m.plan(2, None, None, 0);
    m.start(plan);
    m.note(BAR + 30000, BAR + 42000, 69, 120);
    m.run_to(BAR + 60000, 0);
    let t = m.finish(BAR + 60000).remove(0);
    let mut spec = GraphSpec::new(48000.0, 256, TempoMap::constant(48000.0, 120.0));
    spec.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "keys");
    n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![t.clip.clone()] });
    n.instrument = Some(DeviceSlot::new(1, TestSynth::new(Wave::Sine)));
    spec.nodes.push(n);
    let r = render(spec, &RenderOptions::frames(0, 3 * BAR)).unwrap();
    let first = r.audio[0].iter().position(|v| v.abs() > 1e-5).expect("the clip made sound");
    let want = (BAR + 30000) as usize;
    assert!(first >= want && first <= want + 16, "sound begins at {first}, the note was played at {want}");
}

// ---------------------------------------------------------------------------------------------
// The note text

fn song_with(key: &str, text: &str, octave: i64) -> (music_model::song::Song, music_model::song::Clip) {
    use music_model::song::{Clip, Num, Song, SongInfo};
    let info = SongInfo { name: "t".into(), genre: String::new(), bpm: Some(Num::f(120.0)), key: key.into(), bars: 4, sections: vec![] };
    let song = Song::new(info, None);
    let mut clip = Clip::new("lead", [1, 4], "");
    clip.notes = Some(text.to_string());
    clip.octave = octave;
    (song, clip)
}

/// What the song model makes of a note text: a note clip of the engine.
fn model_notes(key: &str, text: &str, octave: i64, len: u64) -> Vec<Note> {
    let (song, clip) = song_with(key, text, octave);
    let v = songrender::mapping::clip_notes(&song, &clip, len, 48000.0).unwrap();
    v.into_iter().map(|n| Note { start: n.start, length: n.len, key: n.key, velocity: 1.0, release: 0.0, channel: 0 }).collect()
}

fn take_of(start: i64, length: u64, notes: Vec<Note>) -> MidiTake {
    MidiTake { id: 1, pass: 0, clip: NoteClip::new(start, length, notes), bends: vec![], controllers: vec![], pressure: vec![], pedal: vec![], cut_notes: 0, quantized: false }
}

fn ctx(key: &str, octave: i64, steps: usize) -> TextContext {
    TextContext { key: key.into(), clip_octave: octave, tempo: TempoMap::constant(48000.0, 120.0), steps_per_bar: steps, max_voices: 4 }
}

#[test]
fn the_text_of_a_clip_comes_back_as_the_same_text() {
    let text = "1 2 3 4 5 6 7 1' | 1 . . . 5 . - 3";
    let notes = model_notes("A minor", text, 3, 2 * BAR as u64);
    assert_eq!(notes.len(), 11);
    let e = to_note_text(&take_of(0, 2 * BAR as u64, notes), &ctx("A minor", 3, 8)).unwrap();
    assert_eq!(e.voices, vec![text.to_string()]);
    assert_eq!((e.first_bar, e.bars, e.notes, e.out_of_scale, e.dropped), (1, 2, 11, 0, 0));
    assert!(e.max_snap_beats < 1e-6);
}

#[test]
fn the_exported_text_plays_the_notes_that_were_recorded() {
    // played in bar 3, with a note out of the scale and a different octave
    let text = "1 . 3 . b4 5 1' 5, | 2 . . - - - 7 1";
    let want = model_notes("F# minor", text, 4, 2 * BAR as u64);
    let take = take_of(2 * BAR, 2 * BAR as u64, want.clone());
    let e = to_note_text(&take, &ctx("F# minor", 4, 8)).unwrap();
    assert_eq!(e.first_bar, 3);
    assert_eq!(e.voices.len(), 1);
    assert_eq!(e.out_of_scale, 1);
    assert_eq!(e.voices[0], text);
    // read back by the song model: the same pitches at the same places
    let got = model_notes("F# minor", &e.voices[0], 4, 2 * BAR as u64);
    let key = |v: &[Note]| v.iter().map(|n| (n.start, n.length, n.key)).collect::<Vec<_>>();
    assert_eq!(key(&got), key(&want), "text: {}", e.voices[0]);
}

#[test]
fn off_grid_notes_snap_and_the_move_is_reported() {
    // an eighth-note grid (a bar of 8 steps = 12000 frames each); the note is 1200 frames late
    let n = Note { start: 12000 + 1200, length: 20000, key: 57, velocity: 0.8, release: 0.0, channel: 0 };
    let e = to_note_text(&take_of(0, BAR as u64, vec![n]), &ctx("A minor", 3, 8)).unwrap();
    assert_eq!(e.voices[0], "- 1 . - - - - -");
    assert!((e.max_snap_beats - 1200.0 / 24000.0).abs() < 1e-9, "{}", e.max_snap_beats);
}

#[test]
fn notes_that_sound_together_get_a_voice_each() {
    let chord: Vec<Note> = [57u8, 60, 64].iter().map(|&key| Note { start: 0, length: 24000, key, velocity: 1.0, release: 0.0, channel: 0 }).collect();
    let e = to_note_text(&take_of(0, BAR as u64, chord), &ctx("A minor", 3, 8)).unwrap();
    assert_eq!(e.voices.len(), 3);
    assert_eq!(e.voices[0], "1 . - - - - - -");
    assert_eq!(e.voices[1], "3 . - - - - - -");
    assert_eq!(e.voices[2], "5 . - - - - - -");
    // fewer voices allowed: the rest are dropped and counted
    let mut c = ctx("A minor", 3, 8);
    c.max_voices = 2;
    let chord: Vec<Note> = [57u8, 60, 64].iter().map(|&key| Note { start: 0, length: 24000, key, velocity: 1.0, release: 0.0, channel: 0 }).collect();
    let e = to_note_text(&take_of(0, BAR as u64, chord), &c).unwrap();
    assert_eq!((e.voices.len(), e.notes, e.dropped), (2, 2, 1));
}

#[test]
fn the_export_refuses_a_grid_or_a_key_the_model_does_not_have() {
    let t = take_of(0, BAR as u64, vec![Note { start: 0, length: 6000, key: 60, velocity: 1.0, release: 0.0, channel: 0 }]);
    let e = to_note_text(&t, &ctx("A minor", 3, 5)).unwrap_err();
    assert!(e.contains("steps"), "{e}");
    assert!(to_note_text(&t, &ctx("H major", 3, 8)).is_err());
    assert!(to_note_text(&t, &ctx("A nonsense", 3, 8)).is_err());
}

// ---------------------------------------------------------------------------------------------
// Live thru

/// An instrument that logs the events of every block.
struct Log {
    blocks: Arc<Mutex<Vec<Vec<Event>>>>,
    x: f64,
}

impl Device for Log {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "log".into(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![ParamInfo::new(1, "x", "", -100.0, 100.0, 0.0)]
    }
    fn prepare(&mut self, _: f64, _: usize) {}
    fn process(&mut self, ctx: ProcessCtx<'_>) {
        self.blocks.lock().unwrap().push(ctx.events.to_vec());
    }
    fn reset(&mut self) {}
    fn param(&self, _: u32) -> f64 {
        self.x
    }
    fn set_param(&mut self, _: u32, v: f64) {
        self.x = v;
    }
    fn save_state(&self) -> Vec<u8> {
        self.x.to_le_bytes().to_vec()
    }
    fn load_state(&mut self, d: &[u8]) -> Result<(), String> {
        self.x = f64::from_le_bytes(d.try_into().map_err(|_| "bad".to_string())?);
        Ok(())
    }
}

struct ThruRig {
    thru: Thru,
    sink: recording::midi::MidiSink,
    blocks: Arc<Mutex<Vec<Vec<Event>>>>,
}

fn thru_rig(bend: Option<BendTarget>) -> ThruRig {
    let q = midi_queues(0, 1024);
    let blocks = Arc::new(Mutex::new(vec![]));
    let mut thru = Thru::new(Box::new(Log { blocks: blocks.clone(), x: 0.0 }), q.live);
    if let Some(b) = bend {
        thru = thru.bend(b);
    }
    ThruRig { thru, sink: q.sink, blocks }
}

impl ThruRig {
    fn send(&mut self, m: MidiMessage) {
        self.sink.handle_at(0, 0, &m.bytes());
    }
    /// Run one block with the clip events given; returns the events the instrument got.
    fn block(&mut self, clip_events: &[Event]) -> Vec<Event> {
        let n = 64;
        let z = vec![0f32; n];
        let (mut l, mut r) = (vec![0f32; n], vec![0f32; n]);
        let t = Transport::default();
        self.thru.process(ProcessCtx { frames: n, input: [&z, &z], output: [&mut l, &mut r], sidechain: None, events: clip_events, automation: &[], transport: &t });
        self.blocks.lock().unwrap().last().cloned().unwrap()
    }
}

fn on(k: u8, v: u8) -> MidiMessage {
    MidiMessage::NoteOn { channel: 0, key: k, velocity: v }
}
fn off(k: u8) -> MidiMessage {
    MidiMessage::NoteOff { channel: 0, key: k, velocity: 0 }
}
fn cc(c: u8, v: u8) -> MidiMessage {
    MidiMessage::ControlChange { channel: 0, controller: c, value: v }
}

fn note_ons(ev: &[Event]) -> Vec<(u8, f32, u32)> {
    ev.iter().filter_map(|e| if let Event::NoteOn { key, velocity, id, .. } = e { Some((*key, *velocity, *id)) } else { None }).collect()
}
fn note_offs(ev: &[Event]) -> Vec<(u8, u32)> {
    ev.iter().filter_map(|e| if let Event::NoteOff { key, id, .. } = e { Some((*key, *id)) } else { None }).collect()
}

#[test]
fn live_notes_reach_the_instrument_as_events() {
    let mut t = thru_rig(None);
    t.send(on(60, 127));
    t.send(on(64, 64));
    let ev = t.block(&[]);
    let ons = note_ons(&ev);
    assert_eq!(ons.len(), 2);
    assert_eq!((ons[0].0, ons[0].1), (60, 1.0));
    assert_eq!(ons[1].0, 64);
    assert!((ons[1].1 - 64.0 / 127.0).abs() < 1e-6);
    assert_ne!(ons[0].2, ons[1].2, "each note has its own id");
    assert!(ev.iter().all(|e| e.offset() == 0));
    // an idle block has none
    assert!(t.block(&[]).is_empty());
    t.send(off(60));
    let ev = t.block(&[]);
    assert_eq!(note_offs(&ev), vec![(60, ons[0].2)]);
}

#[test]
fn a_release_in_the_block_of_its_note_on_waits_for_the_next_block() {
    let mut t = thru_rig(None);
    t.send(on(60, 100));
    t.send(off(60));
    let ev = t.block(&[]);
    assert_eq!(note_ons(&ev).len(), 1);
    assert!(note_offs(&ev).is_empty(), "the engine would put an off before the on at one offset");
    let ev = t.block(&[]);
    assert_eq!(note_offs(&ev).len(), 1);
    assert!(note_ons(&ev).is_empty());
}

#[test]
fn the_same_key_again_restarts_the_note() {
    let mut t = thru_rig(None);
    t.send(on(60, 100));
    let first = note_ons(&t.block(&[]))[0].2;
    t.send(on(60, 100));
    let ev = t.block(&[]);
    assert_eq!(note_offs(&ev), vec![(60, first)]);
    assert_eq!(note_ons(&ev).len(), 1);
    // the off comes before the on
    assert!(matches!(ev[0], Event::NoteOff { .. }) && matches!(ev[1], Event::NoteOn { .. }), "{ev:?}");
}

#[test]
fn transpose_moves_the_notes_and_their_releases() {
    let mut t = thru_rig(None);
    t.thru.set_param(PARAM_TRANSPOSE, 5.0);
    t.send(on(60, 100));
    let ev = t.block(&[]);
    assert_eq!(note_ons(&ev)[0].0, 65);
    t.thru.set_param(PARAM_TRANSPOSE, -3.0); // a change while the note sounds must not move its release
    t.send(off(60));
    let ev = t.block(&[]);
    assert_eq!(note_offs(&ev)[0].0, 65);
    assert_eq!(t.thru.param(PARAM_TRANSPOSE), -3.0);
    t.thru.set_param(PARAM_TRANSPOSE, 100.0);
    assert_eq!(t.thru.param(PARAM_TRANSPOSE), 24.0);
    t.send(on(120, 100));
    assert_eq!(note_ons(&t.block(&[]))[0].0, 127, "the key stays in 0 to 127");
}

#[test]
fn the_channel_filter_and_the_switch() {
    let mut t = thru_rig(None);
    t.thru.set_param(PARAM_CHANNEL, 2.0);
    t.send(on(60, 100)); // channel 1
    t.send(MidiMessage::NoteOn { channel: 1, key: 62, velocity: 100 });
    let ev = t.block(&[]);
    assert_eq!(note_ons(&ev).iter().map(|n| n.0).collect::<Vec<_>>(), vec![62]);
    t.thru.set_param(PARAM_CHANNEL, 0.0);
    t.thru.set_param(PARAM_ON, 0.0);
    t.send(on(70, 100));
    assert!(t.block(&[]).is_empty(), "thru is switched off");
    t.thru.set_param(PARAM_ON, 1.0);
    t.send(on(71, 100));
    assert_eq!(note_ons(&t.block(&[])).len(), 1);
}

#[test]
fn the_sustain_pedal_holds_notes_in_the_thru_too() {
    let mut t = thru_rig(None);
    t.send(cc(64, 127));
    t.send(on(60, 100));
    t.block(&[]);
    t.send(off(60));
    assert!(note_offs(&t.block(&[])).is_empty(), "held by the pedal");
    t.send(cc(64, 0));
    assert_eq!(note_offs(&t.block(&[])).len(), 1);
}

#[test]
fn all_notes_off_and_a_transport_jump_release_everything() {
    let mut t = thru_rig(None);
    for k in [60, 62, 64] {
        t.send(on(k, 100));
    }
    t.block(&[]);
    t.send(cc(123, 0));
    assert_eq!(note_offs(&t.block(&[])).len(), 3);

    for k in [60, 62] {
        t.send(on(k, 100));
    }
    t.block(&[]);
    t.send(cc(120, 0));
    assert_eq!(note_offs(&t.block(&[])).len(), 2);

    // the engine's own all-notes-off (a seek) takes the live notes with it
    t.send(on(65, 100));
    t.block(&[]);
    let ev = t.block(&[Event::AllNotesOff { offset: 0 }]);
    assert!(ev.contains(&Event::AllNotesOff { offset: 0 }));
    t.send(off(65));
    assert!(note_offs(&t.block(&[])).is_empty(), "no release for a note the instrument has dropped");
}

#[test]
fn live_events_merge_with_the_clip_events_in_the_engine_order() {
    let mut t = thru_rig(None);
    t.send(on(72, 100));
    let clip = [
        Event::NoteOff { offset: 0, key: 70, channel: 0, id: 1, velocity: 0.0 },
        Event::NoteOn { offset: 0, key: 71, velocity: 0.5, channel: 0, id: 2 },
        Event::NoteOn { offset: 10, key: 73, velocity: 0.5, channel: 0, id: 3 },
    ];
    let ev = t.block(&clip);
    assert_eq!(ev.len(), 4);
    assert!(matches!(ev[0], Event::NoteOff { key: 70, .. }));
    assert!(matches!(ev[1], Event::NoteOn { key: 71, .. }), "clip notes first at one offset: {ev:?}");
    assert!(matches!(ev[2], Event::NoteOn { key: 72, .. }));
    assert!(matches!(ev[3], Event::NoteOn { key: 73, offset: 10, .. }));
    // offsets never go backwards
    assert!(ev.windows(2).all(|w| w[0].offset() <= w[1].offset()));
}

#[test]
fn pitch_bend_drives_the_chosen_parameter() {
    let mut t = thru_rig(Some(BendTarget { param: 1, min: -2.0, max: 2.0 }));
    t.send(MidiMessage::PitchBend { channel: 0, value: -8192 });
    t.send(MidiMessage::PitchBend { channel: 0, value: 8191 });
    t.send(MidiMessage::PitchBend { channel: 0, value: 0 });
    let ev = t.block(&[]);
    let v: Vec<f64> = ev.iter().filter_map(|e| if let Event::Param { id: 1, value, .. } = e { Some(*value) } else { None }).collect();
    assert_eq!(v.len(), 3);
    assert_eq!(v[0], -2.0);
    assert_eq!(v[1], 2.0);
    assert!(v[2].abs() < 1e-3, "{}", v[2]);
    // with a target the instrument gets no pitch bend event
    assert!(!ev.iter().any(|e| matches!(e, Event::PitchBend { .. })));
}

#[test]
fn pitch_bend_without_a_target_is_the_engines_pitch_bend_event() {
    let mut t = thru_rig(None);
    t.send(MidiMessage::PitchBend { channel: 3, value: 4096 });
    t.send(MidiMessage::PitchBend { channel: 3, value: -8192 });
    t.send(MidiMessage::PitchBend { channel: 3, value: 8191 });
    let ev = t.block(&[]);
    let v: Vec<f32> = ev.iter().filter_map(|e| if let Event::PitchBend { channel: 0, value, .. } = e { Some(*value) } else { None }).collect();
    assert_eq!(v, vec![0.5, -1.0, 8191.0 / 8192.0]);
}

#[test]
fn controllers_and_pressure_reach_the_instrument_as_engine_events() {
    let mut t = thru_rig(None);
    t.send(on(60, 100));
    t.send(cc(1, 127));
    t.send(cc(74, 0));
    t.send(MidiMessage::ChannelPressure { channel: 0, pressure: 64 });
    t.send(MidiMessage::PolyPressure { channel: 0, key: 60, pressure: 127 });
    // a pressure on a key that is not sounding is dropped
    t.send(MidiMessage::PolyPressure { channel: 0, key: 61, pressure: 127 });
    let ev = t.block(&[]);
    let id = note_ons(&ev)[0].2;
    assert!(ev.contains(&Event::Cc { offset: 0, channel: 0, cc: 1, value: 1.0 }));
    assert!(ev.contains(&Event::Cc { offset: 0, channel: 0, cc: 74, value: 0.0 }));
    assert!(ev.contains(&Event::ChannelPressure { offset: 0, channel: 0, value: 64.0 / 127.0 }));
    assert!(ev.contains(&Event::PolyPressure { offset: 0, key: 60, channel: 0, id, value: 1.0 }));
    assert_eq!(ev.iter().filter(|e| matches!(e, Event::PolyPressure { .. })).count(), 1);
    // the sustain pedal and the all-off controllers are not forwarded as controllers
    let mut t = thru_rig(None);
    t.send(cc(64, 127));
    t.send(cc(123, 0));
    assert!(!t.block(&[]).iter().any(|e| matches!(e, Event::Cc { .. })));
}

#[test]
fn more_notes_than_voices_are_dropped_and_counted() {
    let mut t = thru_rig(None);
    for k in 0..128u8 {
        t.send(on(k, 100));
    }
    t.send(MidiMessage::NoteOn { channel: 1, key: 0, velocity: 100 });
    let ev = t.block(&[]);
    assert_eq!(note_ons(&ev).len(), 128);
    assert_eq!(t.thru.dropped, 1);
}

#[test]
fn the_thru_passes_the_instrument_through_and_saves_its_state() {
    let mut t = thru_rig(None);
    let ps = t.thru.params();
    assert_eq!(ps.len(), 4);
    assert!(ps.iter().any(|p| p.id == PARAM_ON) && ps.iter().any(|p| p.id == PARAM_CHANNEL) && ps.iter().any(|p| p.id == PARAM_TRANSPOSE));
    assert_eq!(t.thru.info().name, "log");
    t.thru.set_param(1, 42.0);
    assert_eq!(t.thru.param(1), 42.0);
    t.thru.set_param(PARAM_TRANSPOSE, 7.0);
    t.thru.set_param(PARAM_CHANNEL, 3.0);
    let state = t.thru.save_state();
    let mut u = thru_rig(None);
    u.thru.load_state(&state).unwrap();
    assert_eq!((u.thru.param(1), u.thru.param(PARAM_TRANSPOSE), u.thru.param(PARAM_CHANNEL), u.thru.param(PARAM_ON)), (42.0, 7.0, 3.0, 1.0));
    // the instrument's own saved state loads straight through
    u.thru.load_state(&42.5f64.to_le_bytes()).unwrap();
    assert_eq!(u.thru.param(1), 42.5);
    // a damaged state is refused
    let mut bad = state.clone();
    bad.pop();
    assert!(u.thru.load_state(&bad).is_err());
}

#[test]
fn a_key_played_live_makes_the_right_pitch_in_the_engine() {
    let sr = 48000.0;
    let (mut eng, mut audio) = engine::Engine::new(engine::EngineConfig { sample_rate: sr, block: 256, threads: 0 });
    let q = midi_queues(0, 64);
    let mut sink = q.sink;
    let mut spec = GraphSpec::new(sr, 256, TempoMap::constant(sr, 120.0));
    spec.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "keys");
    n.instrument = Some(DeviceSlot::new(30, Thru::new(Box::new(TestSynth::new(Wave::Sine)), q.live)));
    spec.nodes.push(n);
    eng.submit(spec).unwrap();
    eng.play();
    let mut out = vec![];
    let mut buf = vec![0f32; 512];
    let mut run = |audio: &mut engine::AudioSide, eng: &mut engine::Engine, blocks: usize, out: &mut Vec<f32>| {
        for _ in 0..blocks {
            audio.process_interleaved(&mut buf, 2);
            eng.poll();
            out.extend(buf.chunks_exact(2).map(|f| f[0]));
        }
    };
    run(&mut audio, &mut eng, 4, &mut out);
    assert!(out.iter().all(|v| *v == 0.0), "silent before the key");
    // A4 = 440 Hz
    sink.handle_at(0, 0, &on(69, 110).bytes());
    let from = out.len();
    run(&mut audio, &mut eng, 60, &mut out);
    let tone = &out[from + 2000..from + 2000 + 9600]; // 0.2 s
    let crossings = tone.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
    assert!((crossings as i64 - 88).abs() <= 1, "{crossings} cycles in 0.2 s");
    assert!(out[from..from + 256].iter().any(|v| v.abs() > 0.0), "the note starts in the very next block");
    // released: it dies away
    sink.handle_at(0, 0, &off(69).bytes());
    let from = out.len();
    run(&mut audio, &mut eng, 80, &mut out);
    assert!(out[from + 8000..].iter().all(|v| v.abs() < 1e-6), "silent after the release");
}

// ---------------------------------------------------------------------------------------------
// MIDI learn

fn nothing(_: engine::DeviceId, _: u32) -> Option<f64> {
    None
}

fn cc_msg(channel: u8, controller: u8, value: u8) -> MidiMessage {
    MidiMessage::ControlChange { channel, controller, value }
}

fn bind(port: &str, channel: u8, controller: u8, device: u64, param: u32) -> Binding {
    Binding { port: port.into(), channel, controller, device, param, min: 0.0, max: 10.0, invert: false, pickup: true }
}

#[test]
fn a_knob_is_learned_from_the_first_controller_message() {
    let mut l = MidiLearn::new();
    l.learn(engine::DeviceId(5), 2, 0.0, 10.0);
    assert!(l.is_learning());
    // a note does not count
    assert_eq!(l.handle("KeyStep", &on(60, 100), &mut nothing), Default::default());
    assert!(l.is_learning());
    let h = l.handle("KeyStep", &cc_msg(2, 74, 64), &mut nothing);
    assert!(h.changes.is_empty());
    let b = h.learned.expect("learned");
    assert_eq!((b.port.as_str(), b.channel, b.controller, b.device, b.param), ("KeyStep", 3, 74, 5, 2));
    assert_eq!((b.min, b.max, b.invert, b.pickup), (0.0, 10.0, false, true));
    assert!(!l.is_learning());
    assert_eq!(l.bindings().len(), 1);
    // learning can be cancelled
    l.learn(engine::DeviceId(6), 0, 0.0, 1.0);
    l.cancel_learn();
    assert!(!l.is_learning());
    assert!(l.handle("KeyStep", &cc_msg(2, 75, 1), &mut nothing).learned.is_none());
}

#[test]
fn the_knob_sweeps_the_range() {
    let mut l = MidiLearn::new();
    l.add(Binding { min: -12.0, max: 12.0, pickup: false, ..bind("", 0, 7, 1, 9) }).unwrap();
    let v = |l: &mut MidiLearn, x| l.handle("p", &cc_msg(0, 7, x), &mut nothing).changes[0].value;
    assert_eq!(v(&mut l, 0), -12.0);
    assert_eq!(v(&mut l, 127), 12.0);
    assert!((v(&mut l, 64) - (-12.0 + 24.0 * 64.0 / 127.0)).abs() < 1e-9);
    let mut l = MidiLearn::new();
    l.add(Binding { invert: true, pickup: false, ..bind("", 0, 7, 1, 9) }).unwrap();
    assert_eq!(v(&mut l, 0), 10.0);
    assert_eq!(v(&mut l, 127), 0.0);
    let c = l.handle("p", &cc_msg(0, 7, 127), &mut nothing).changes[0];
    assert_eq!((c.device, c.param), (engine::DeviceId(1), 9));
}

#[test]
fn a_knob_away_from_the_value_does_not_make_it_jump() {
    let mut l = MidiLearn::new();
    l.add(bind("", 0, 74, 5, 2)).unwrap();
    // the parameter is at 2.0 of 0 to 10; the knob is at 0.5 and moves down
    let mut cur = |_: engine::DeviceId, _: u32| Some(2.0);
    let x = |v: u8| cc_msg(0, 74, v);
    assert!(l.handle("p", &x(64), &mut cur).changes.is_empty());
    assert!(l.handle("p", &x(50), &mut cur).changes.is_empty());
    assert!(l.handle("p", &x(40), &mut cur).changes.is_empty());
    // it crosses 2.0 (controller value 25.4) between 40 and 10: picked up, and the value follows
    // the knob from here
    let c = l.handle("p", &x(10), &mut cur).changes;
    assert_eq!(c.len(), 1);
    assert!((c[0].value - 10.0 * 10.0 / 127.0).abs() < 1e-9);
    let c = l.handle("p", &x(127), &mut cur).changes;
    assert_eq!(c[0].value, 10.0);
    let c = l.handle("p", &x(0), &mut cur).changes;
    assert_eq!(c[0].value, 0.0);
}

#[test]
fn a_knob_that_arrives_at_the_value_picks_it_up() {
    // 5.0 of 0 to 10 is controller value 63.5. As the first message, 62 is within 2% of the
    // range of it and picks it up; 60 (2.8% off) does not.
    let mut cur = |_: engine::DeviceId, _: u32| Some(5.0);
    let mut l = MidiLearn::new();
    l.add(bind("", 0, 74, 5, 2)).unwrap();
    assert!(l.handle("p", &cc_msg(0, 74, 60), &mut cur).changes.is_empty());
    let mut l = MidiLearn::new();
    l.add(bind("", 0, 74, 5, 2)).unwrap();
    let c = l.handle("p", &cc_msg(0, 74, 62), &mut cur).changes;
    assert_eq!(c.len(), 1, "within the window of the value");
    assert!((c[0].value - 10.0 * 62.0 / 127.0).abs() < 1e-9);
}

#[test]
fn a_value_set_elsewhere_makes_the_knob_find_it_again() {
    let mut l = MidiLearn::new();
    l.add(bind("", 0, 74, 5, 2)).unwrap();
    let value = std::cell::Cell::new(0.0f64);
    let mut cur = |_: engine::DeviceId, _: u32| Some(value.get());
    // the knob starts at the value: picked up at once
    let c = l.handle("p", &cc_msg(0, 74, 0), &mut cur).changes;
    assert_eq!(c.len(), 1);
    value.set(c[0].value);
    // our own change echoing back does not release it
    l.note_param_set(engine::DeviceId(5), 2, c[0].value);
    let c = l.handle("p", &cc_msg(0, 74, 12), &mut cur).changes;
    assert_eq!(c.len(), 1);
    value.set(c[0].value);
    // the screen sets it to 7.0: the knob (near 1.0) is ignored until it reaches 7.0
    value.set(7.0);
    l.note_param_set(engine::DeviceId(5), 2, 7.0);
    assert!(l.handle("p", &cc_msg(0, 74, 14), &mut cur).changes.is_empty());
    assert!(l.handle("p", &cc_msg(0, 74, 40), &mut cur).changes.is_empty());
    let c = l.handle("p", &cc_msg(0, 74, 90), &mut cur).changes;
    assert_eq!(c.len(), 1, "reached 7.0 (controller value 88.9)");
}

#[test]
fn an_inverted_knob_picks_up_at_the_mirrored_place() {
    let mut l = MidiLearn::new();
    l.add(Binding { invert: true, ..bind("", 0, 1, 5, 2) }).unwrap();
    // value 2.5 of 0 to 10 is a knob at 0.75
    let mut cur = |_: engine::DeviceId, _: u32| Some(2.5);
    assert!(l.handle("p", &cc_msg(0, 1, 10), &mut cur).changes.is_empty());
    let c = l.handle("p", &cc_msg(0, 1, 95), &mut cur).changes;
    assert_eq!(c.len(), 1);
    assert!((c[0].value - 10.0 * (1.0 - 95.0 / 127.0)).abs() < 1e-9);
}

#[test]
fn a_parameter_the_caller_does_not_know_follows_the_knob_at_once() {
    let mut l = MidiLearn::new();
    l.add(bind("", 0, 74, 5, 2)).unwrap();
    assert_eq!(l.handle("p", &cc_msg(0, 74, 100), &mut nothing).changes.len(), 1);
}

#[test]
fn a_binding_matches_its_port_channel_and_controller() {
    let mut l = MidiLearn::new();
    l.add(bind("Port A", 2, 7, 1, 1)).unwrap(); // channel 2 of port A
    l.add(bind("", 0, 8, 1, 2)).unwrap(); // any port, any channel
    let n = |l: &mut MidiLearn, port: &str, ch: u8, c: u8| l.handle(port, &cc_msg(ch, c, 100), &mut nothing).changes.len();
    assert_eq!(n(&mut l, "Port A", 1, 7), 1);
    assert_eq!(n(&mut l, "Port B", 1, 7), 0, "another port");
    assert_eq!(n(&mut l, "Port A", 0, 7), 0, "another channel");
    assert_eq!(n(&mut l, "Port A", 1, 9), 0, "another controller");
    assert_eq!(n(&mut l, "Port B", 5, 8), 1);
    assert_eq!(n(&mut l, "", 15, 8), 1);
}

#[test]
fn a_new_binding_replaces_the_one_on_the_same_knob_or_the_same_parameter() {
    let mut l = MidiLearn::new();
    l.add(bind("A", 1, 7, 1, 1)).unwrap();
    l.add(bind("A", 1, 7, 2, 2)).unwrap(); // same knob, another parameter
    assert_eq!(l.bindings().len(), 1);
    assert_eq!(l.bindings()[0].device, 2);
    l.add(bind("A", 1, 8, 2, 2)).unwrap(); // same parameter, another knob
    assert_eq!(l.bindings().len(), 1);
    assert_eq!(l.bindings()[0].controller, 8);
    l.add(bind("A", 1, 9, 3, 3)).unwrap();
    assert_eq!(l.bindings().len(), 2);
    // learning does the same
    l.learn(engine::DeviceId(3), 3, 0.0, 1.0);
    l.handle("A", &cc_msg(0, 20, 5), &mut nothing);
    assert_eq!(l.bindings().len(), 2);
    assert!(l.bindings().iter().any(|b| b.controller == 20 && b.device == 3));
    assert!(l.bindings().iter().all(|b| b.controller != 9));
    // remove and clear
    assert!(l.remove(7).is_none());
    assert!(l.remove(0).is_some());
    assert_eq!(l.bindings().len(), 1);
    l.clear();
    assert!(l.bindings().is_empty());
    assert_eq!(l.handle("A", &cc_msg(0, 20, 5), &mut nothing).changes.len(), 0);
}

#[test]
fn bindings_that_make_no_sense_are_refused() {
    let mut l = MidiLearn::new();
    assert!(l.add(bind("", 17, 7, 1, 1)).is_err());
    assert!(l.add(bind("", 0, 200, 1, 1)).is_err());
    assert!(l.add(Binding { min: f64::NAN, ..bind("", 0, 7, 1, 1) }).is_err());
    assert!(l.bindings().is_empty());
}

fn sample_bindings() -> MidiLearn {
    let mut l = MidiLearn::new();
    l.add(bind("Arturia KeyStep 32", 1, 74, 5, 2)).unwrap();
    l.add(Binding { min: -24.0, max: 6.5, invert: true, pickup: false, ..bind("", 0, 1, 1 << 40, 0x7000_0002) }).unwrap();
    l
}

#[test]
fn the_bindings_save_and_load_as_toml() {
    let l = sample_bindings();
    let text = l.to_toml().unwrap();
    assert!(text.contains("version = 1"), "{text}");
    let back = MidiLearn::from_toml(&text).unwrap();
    assert_eq!(back.bindings(), l.bindings());

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sub").join("learn.toml");
    l.save(&path).unwrap();
    assert!(path.exists());
    assert!(!path.with_extension("toml.tmp").exists(), "no half-written file stays");
    assert_eq!(MidiLearn::load(&path).unwrap().bindings(), l.bindings());
    // a load starts every knob unpicked: a knob far from the value does nothing yet
    let mut loaded = MidiLearn::load(&path).unwrap();
    let mut cur = |_: engine::DeviceId, _: u32| Some(1.0);
    assert!(loaded.handle("Arturia KeyStep 32", &cc_msg(0, 74, 120), &mut cur).changes.is_empty());
}

#[test]
fn a_file_with_only_the_required_keys_gets_the_defaults() {
    let text = "version = 1\n\n[[binding]]\ncontroller = 21\ndevice = 4\nparam = 1\nmin = 0.0\nmax = 1.0\n";
    let l = MidiLearn::from_toml(text).unwrap();
    let b = &l.bindings()[0];
    assert_eq!((b.port.as_str(), b.channel, b.invert, b.pickup), ("", 0, false, true));
    // a file with no bindings is a valid empty set
    assert!(MidiLearn::from_toml("version = 1\n").unwrap().bindings().is_empty());
}

#[test]
fn a_bad_file_is_refused_with_a_reason() {
    let e = MidiLearn::from_toml("version = 2\n").unwrap_err();
    assert!(e.contains("version 2"), "{e}");
    assert!(MidiLearn::from_toml("this is not toml [").unwrap_err().contains("MIDI learn file"));
    let e = MidiLearn::from_toml("version = 1\n[[binding]]\ncontroller = 21\ndevice = 4\nparam = 1\nmin = 0.0\nmax = 1.0\nchannel = 20\n").unwrap_err();
    assert!(e.contains("binding 1") && e.contains("channel"), "{e}");
    let e = MidiLearn::from_toml("version = 1\n[[binding]]\ncontroller = 21\ndevice = 4\nmin = 0.0\nmax = 1.0\n").unwrap_err();
    assert!(e.contains("param"), "{e}");
    let dir = tempfile::tempdir().unwrap();
    assert!(MidiLearn::load(&dir.path().join("missing.toml")).is_err());
}
