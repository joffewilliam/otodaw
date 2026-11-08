//! The arpeggiator on live input (`NodeSpec::arp`): notes sent to the instrument while the
//! transport plays come out as a run on the song's beat grid, through a tempo change; releasing
//! them ends the run; notes of clips and other events are not touched. Nothing is played aloud:
//! the instrument is a recorder.
//!
//! Run: cargo test --release -p music-engine --test arp_live

use engine::arp::{ArpSpec, Mode};
use engine::{ClipSet, Device, DeviceId, DeviceInfo, DeviceKind, DeviceSlot, Engine, EngineConfig, Event, GraphSpec, Note, NoteClip, NodeSpec, ParamInfo, ProcessCtx, SigChange, TempoChange, TempoMap};
use std::sync::{Arc, Mutex};

const SR: f64 = 48000.0;
const BLOCK: usize = 256;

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

fn tempo() -> TempoMap {
    // 120 bpm, then 90 from beat 4
    TempoMap::new(SR, &[TempoChange::step(0.0, 120.0), TempoChange::step(4.0, 90.0)], &[SigChange { bar: 0, num: 4, den: 4 }]).unwrap()
}

fn graph(log: Arc<Mutex<Vec<(i64, Event)>>>, clip: Option<NoteClip>, arp: Option<ArpSpec>) -> GraphSpec {
    let mut s = GraphSpec::new(SR, BLOCK, tempo());
    s.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "keys");
    n.instrument = Some(DeviceSlot::new(5, Recorder { log }));
    n.clips = Arc::new(ClipSet { audio: vec![], notes: clip.into_iter().collect() });
    n.arp = arp;
    s.nodes.push(n);
    s
}

fn hold(eng: &mut Engine, keys: &[u8]) {
    for (i, k) in keys.iter().enumerate() {
        eng.send_event(DeviceId(5), Event::NoteOn { offset: 0, key: *k, velocity: 0.8, channel: 0, id: 100 + i as u32 });
    }
}

#[test]
fn held_notes_play_a_run_on_the_beat_grid_through_a_tempo_change() {
    let log = Arc::new(Mutex::new(vec![]));
    let spec = ArpSpec { mode: Mode::Up, rate: 0.5, gate: 0.5, octaves: 1, seed: 0 };
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(graph(log.clone(), None, Some(spec))).unwrap();
    let (mut l, mut r) = (vec![0f32; BLOCK], vec![0f32; BLOCK]);
    audio.process(&mut l, &mut r);
    eng.poll();
    eng.play();
    hold(&mut eng, &[64, 60, 67]);
    // 4 seconds: through beat 4 (2 s at 120 bpm) and on at 90 bpm
    for _ in 0..(4 * 48000 / BLOCK) {
        audio.process(&mut l, &mut r);
    }
    let t = tempo();
    let got = log.lock().unwrap().clone();
    let ons: Vec<(i64, u8)> = got.iter().filter_map(|(f, e)| if let Event::NoteOn { key, .. } = e { Some((*f, *key)) } else { None }).collect();
    assert!(ons.len() > 8, "{ons:?}");
    // consecutive steps of the half-beat grid, the notes in pitch order from the first
    let k0 = (t.beat_of_frame(ons[0].0 as f64) / 0.5).round() as i64;
    for (i, (f, key)) in ons.iter().enumerate() {
        let want = t.frame_of_beat((k0 + i as i64) as f64 * 0.5).round() as i64;
        assert_eq!(*f, want, "step {i}");
        assert_eq!(*key, [60, 64, 67][i % 3], "step {i}");
    }
    // the tempo change shows: 12000 frames between steps before beat 4, 16000 after
    assert_eq!(ons[1].0 - ons[0].0, 12000);
    assert_eq!(ons.last().unwrap().0 - ons[ons.len() - 2].0, 16000);
    // the held notes themselves never reach the instrument; each step ends after half its length
    assert!(!got.iter().any(|(_, e)| matches!(e, Event::NoteOn { id: 100..=102, .. })));
    let offs = got.iter().filter(|(_, e)| matches!(e, Event::NoteOff { .. })).count();
    assert!(offs >= ons.len() - 1);
    // releasing every key ends the run
    let n_before = ons.len();
    for i in 0..3 {
        eng.send_event(DeviceId(5), Event::NoteOff { offset: 0, key: [64, 60, 67][i], channel: 0, id: 100 + i as u32, velocity: 0.0 });
    }
    for _ in 0..(2 * 48000 / BLOCK) {
        audio.process(&mut l, &mut r);
    }
    let after = log.lock().unwrap().iter().filter(|(_, e)| matches!(e, Event::NoteOn { .. })).count();
    assert!(after <= n_before + 1, "the run stops: {n_before} then {after}");
}

#[test]
fn without_an_arpeggiator_live_notes_pass_through() {
    let log = Arc::new(Mutex::new(vec![]));
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(graph(log.clone(), None, None)).unwrap();
    let (mut l, mut r) = (vec![0f32; BLOCK], vec![0f32; BLOCK]);
    audio.process(&mut l, &mut r);
    eng.poll();
    eng.play();
    hold(&mut eng, &[60]);
    audio.process(&mut l, &mut r);
    let got = log.lock().unwrap().clone();
    assert!(got.iter().any(|(_, e)| matches!(e, Event::NoteOn { key: 60, id: 100, .. })), "{got:?}");
}

#[test]
fn clip_notes_are_not_run_through_it() {
    // the mapping writes a clip's arpeggio into the clip; the node's own arpeggiator only takes live input
    let log = Arc::new(Mutex::new(vec![]));
    let clip = NoteClip::new(0, 48000, vec![Note { start: 0, length: 24000, key: 62, velocity: 0.7, release: 0.0, channel: 0 }]);
    let spec = ArpSpec { mode: Mode::Up, rate: 0.25, gate: 0.5, octaves: 1, seed: 0 };
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(graph(log.clone(), Some(clip), Some(spec))).unwrap();
    let (mut l, mut r) = (vec![0f32; BLOCK], vec![0f32; BLOCK]);
    audio.process(&mut l, &mut r);
    eng.poll();
    eng.play();
    for _ in 0..(48000 / BLOCK) {
        audio.process(&mut l, &mut r);
    }
    let ons: Vec<(i64, u8)> = log.lock().unwrap().iter().filter_map(|(f, e)| if let Event::NoteOn { key, .. } = e { Some((*f, *key)) } else { None }).collect();
    assert_eq!(ons, [(0, 62)], "{ons:?}");
}
