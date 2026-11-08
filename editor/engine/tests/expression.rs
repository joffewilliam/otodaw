//! Expression events through the engine: control points in note clips reach the instrument at
//! their exact frame, per-note points only while their note sounds, a seek chases controllers,
//! and live events (`Engine::send_event`) arrive at the next block.

use engine::{cc, ClipSet, Control, ControlKind, Device, DeviceId, DeviceInfo, DeviceKind, DeviceSlot, Engine, EngineConfig, Event, Expression, GraphSpec, Note, NoteClip, NodeSpec, ParamInfo, ProcessCtx, RenderOptions, TempoMap};
use std::sync::{Arc, Mutex};

const SR: f64 = 48000.0;
const BLOCK: usize = 256;

/// Writes down every event with its timeline frame (the block's transport frame plus offset).
struct Recorder {
    log: Arc<Mutex<Vec<(i64, Event)>>>,
}

impl Device for Recorder {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Recorder".into(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![]
    }
    fn prepare(&mut self, _: f64, _: usize) {}
    fn process(&mut self, c: ProcessCtx<'_>) {
        let mut log = self.log.lock().unwrap();
        for e in c.events {
            log.push((c.transport.frame + e.offset() as i64, *e));
        }
        let [l, r] = c.output;
        l.fill(0.0);
        r.fill(0.0);
    }
    fn reset(&mut self) {}
    fn param(&self, _: u32) -> f64 {
        0.0
    }
    fn set_param(&mut self, _: u32, _: f64) {}
    fn save_state(&self) -> Vec<u8> {
        vec![]
    }
    fn load_state(&mut self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

fn note(start: u64, length: u64, key: u8, channel: u8) -> Note {
    Note { start, length, key, velocity: 0.8, release: 0.0, channel }
}

/// A clip at frame 1000: two notes and points of every kind.
fn clip() -> NoteClip {
    let notes = vec![note(0, 2000, 60, 1), note(3000, 2000, 64, 2)];
    let c = |at, kind| Control { at, kind };
    NoteClip::new(1000, 6000, notes).with_controls(vec![
        c(0, ControlKind::PitchBend { channel: 1, value: -0.25 }),
        c(10, ControlKind::NoteExpression { note: 0, kind: Expression::Tuning, value: 0.5 }),
        c(517, ControlKind::Cc { channel: 1, cc: cc::MOD_WHEEL, value: 0.75 }),
        c(700, ControlKind::ChannelPressure { channel: 1, value: 0.3 }),
        c(900, ControlKind::PolyPressure { note: 0, value: 0.6 }),
        c(1500, ControlKind::NoteExpression { note: 0, kind: Expression::Volume, value: 0.5 }),
        // note 1 isn't sounding yet: this point is dropped
        c(1600, ControlKind::NoteExpression { note: 1, kind: Expression::Pan, value: 0.5 }),
        c(3000, ControlKind::NoteExpression { note: 1, kind: Expression::Brightness, value: 0.9 }),
        c(3001, ControlKind::PitchBend { channel: 1, value: 0.5 }),
        c(4000, ControlKind::Cc { channel: 2, cc: cc::SUSTAIN, value: 1.0 }),
    ])
}

fn song(log: Arc<Mutex<Vec<(i64, Event)>>>, clip: NoteClip) -> GraphSpec {
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "keys");
    n.instrument = Some(DeviceSlot::new(5, Recorder { log }));
    n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![clip] });
    s.nodes.push(n);
    s
}

#[test]
fn control_points_arrive_at_their_frames() {
    let log = Arc::new(Mutex::new(vec![]));
    engine::render(song(log.clone(), clip()), &RenderOptions::frames(0, 9000)).unwrap();
    let log = log.lock().unwrap();
    // frame 0 is a jump: the engine resets the channels there (the seek test checks that)
    let got: Vec<(i64, Event)> = log.iter().copied().filter(|(f, e)| *f > 0 && !matches!(e, Event::AllNotesOff { .. })).collect();
    let ev = |frame: i64, e: Event| (frame, e);
    let n0 = got.iter().find_map(|(_, e)| if let Event::NoteOn { key: 60, id, .. } = e { Some(*id) } else { None }).unwrap();
    let n1 = got.iter().find_map(|(_, e)| if let Event::NoteOn { key: 64, id, .. } = e { Some(*id) } else { None }).unwrap();
    let want = vec![
        // the bend at the note's frame comes before the note-on
        ev(1000, Event::PitchBend { offset: 1000 % 256, channel: 1, value: -0.25 }),
        ev(1000, Event::NoteOn { offset: 1000 % 256, key: 60, velocity: 0.8, channel: 1, id: n0 }),
        ev(1010, Event::NoteExpression { offset: 1010 % 256, key: 60, channel: 1, id: n0, kind: Expression::Tuning, value: 0.5 }),
        ev(1517, Event::Cc { offset: 1517 % 256, channel: 1, cc: 1, value: 0.75 }),
        ev(1700, Event::ChannelPressure { offset: 1700 % 256, channel: 1, value: 0.3 }),
        ev(1900, Event::PolyPressure { offset: 1900 % 256, key: 60, channel: 1, id: n0, value: 0.6 }),
        ev(2500, Event::NoteExpression { offset: 2500 % 256, key: 60, channel: 1, id: n0, kind: Expression::Volume, value: 0.5 }),
        ev(3000, Event::NoteOff { offset: 3000 % 256, key: 60, channel: 1, id: n0, velocity: 0.0 }),
        ev(4000, Event::NoteOn { offset: 4000 % 256, key: 64, velocity: 0.8, channel: 2, id: n1 }),
        ev(4000, Event::NoteExpression { offset: 4000 % 256, key: 64, channel: 2, id: n1, kind: Expression::Brightness, value: 0.9 }),
        ev(4001, Event::PitchBend { offset: 4001 % 256, channel: 1, value: 0.5 }),
        ev(5000, Event::Cc { offset: 5000 % 256, channel: 2, cc: 64, value: 1.0 }),
        ev(6000, Event::NoteOff { offset: 6000 % 256, key: 64, channel: 2, id: n1, velocity: 0.0 }),
    ];
    assert_eq!(got, want);
}

#[test]
fn a_seek_chases_controllers_and_note_expressions() {
    let log = Arc::new(Mutex::new(vec![]));
    // start inside note 0, after its tuning, wheel and poly pressure points
    engine::render(song(log.clone(), clip()), &RenderOptions::frames(2000, 2100)).unwrap();
    let log = log.lock().unwrap();
    let at0: Vec<Event> = log.iter().filter(|(f, _)| *f == 2000).map(|x| x.1).collect();
    // channel 1 back to rest, then its last values; the note restarts with its expressions
    assert!(at0.contains(&Event::PitchBend { offset: 0, channel: 2, value: 0.0 }), "channel 2 has points, so it is reset: {at0:?}");
    let last_bend = at0.iter().rev().find_map(|e| if let Event::PitchBend { channel: 1, value, .. } = e { Some(*value) } else { None });
    assert_eq!(last_bend, Some(-0.25));
    assert!(at0.contains(&Event::Cc { offset: 0, channel: 1, cc: 1, value: 0.75 }));
    assert!(at0.contains(&Event::ChannelPressure { offset: 0, channel: 1, value: 0.3 }));
    let on = at0.iter().position(|e| matches!(e, Event::NoteOn { key: 60, .. })).expect("the held note restarts");
    let tun = at0.iter().position(|e| matches!(e, Event::NoteExpression { kind: Expression::Tuning, value, .. } if *value == 0.5)).expect("its tuning is chased");
    let pp = at0.iter().position(|e| matches!(e, Event::PolyPressure { value, .. } if *value == 0.6)).expect("its pressure is chased");
    assert!(on < tun && on < pp, "note expressions come after the note-on: {at0:?}");
    // the reset of channel 1 comes before its chased value
    let reset = at0.iter().position(|e| matches!(e, Event::PitchBend { channel: 1, value, .. } if *value == 0.0)).unwrap();
    let chased = at0.iter().position(|e| matches!(e, Event::PitchBend { channel: 1, value, .. } if *value == -0.25)).unwrap();
    assert!(reset < chased);
    // nothing for note 1, which hasn't started
    assert!(!at0.iter().any(|e| matches!(e, Event::NoteExpression { key: 64, .. })));
}

#[test]
fn bad_control_points_are_plain_errors() {
    let log = Arc::new(Mutex::new(vec![]));
    let bad = NoteClip::new(0, 100, vec![note(0, 10, 60, 0)]).with_controls(vec![Control { at: 5, kind: ControlKind::PolyPressure { note: 3, value: 0.5 } }]);
    let err = engine::render(song(log.clone(), bad), &RenderOptions::frames(0, 100)).err().expect("a point for a note that doesn't exist");
    assert!(format!("{err}").contains("control point"), "{err}");
    let bad = NoteClip::new(0, 100, vec![]).with_controls(vec![Control { at: 5, kind: ControlKind::PitchBend { channel: 0, value: 2.0 } }]);
    assert!(engine::render(song(log, bad), &RenderOptions::frames(0, 100)).is_err());
}

#[test]
fn live_events_arrive_at_the_next_block() {
    let log = Arc::new(Mutex::new(vec![]));
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(song(log.clone(), NoteClip::new(0, 1, vec![]))).unwrap();
    let (mut l, mut r) = (vec![0f32; BLOCK], vec![0f32; BLOCK]);
    audio.process(&mut l, &mut r);
    eng.poll();
    eng.play();
    let dev = DeviceId(5);
    eng.send_event(dev, Event::NoteOn { offset: 77, key: 62, velocity: 1.0, channel: 3, id: 9 });
    eng.send_event(dev, Event::PitchBend { offset: 0, channel: 3, value: 7.0 });
    eng.send_event(dev, Event::NoteExpression { offset: 0, key: 62, channel: 3, id: 9, kind: Expression::Tuning, value: f32::NAN });
    eng.send_event(dev, Event::Cc { offset: 0, channel: 19, cc: 200, value: 0.5 });
    eng.send_event(DeviceId(99), Event::ChannelPressure { offset: 0, channel: 0, value: 1.0 });
    audio.process(&mut l, &mut r);
    let log = log.lock().unwrap();
    let got: Vec<Event> = log.iter().map(|x| x.1).filter(|e| !matches!(e, Event::AllNotesOff { .. })).collect();
    // sorted by rank at offset 0, clamped and sanitized; the unknown device's event is dropped
    assert_eq!(
        got,
        vec![
            Event::PitchBend { offset: 0, channel: 3, value: 1.0 },
            Event::Cc { offset: 0, channel: 3, cc: 72, value: 0.5 },
            Event::NoteOn { offset: 0, key: 62, velocity: 1.0, channel: 3, id: 9 },
            Event::NoteExpression { offset: 0, key: 62, channel: 3, id: 9, kind: Expression::Tuning, value: 0.0 },
        ]
    );
}
