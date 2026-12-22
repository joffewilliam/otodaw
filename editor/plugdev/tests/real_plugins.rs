//! Real plugins in the engine: Surge XT (instrument) into Surge XT Effects (insert), VST3 and
//! CLAP. Ignored by default because they need the plugins installed; run with
//! `cargo test -p music-plugdev --test real_plugins -- --ignored --test-threads 1 --nocapture`.
//! Paths come from `SURGE_VST3`, `SURGE_FX_VST3`, `SURGE_CLAP`, `SURGE_FX_CLAP` or the defaults
//! below. Renders go to `reports/plugdev/` (git-ignored). Nothing is played on a sound device;
//! the real-time test runs the engine's audio side from the test thread.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use engine::automation::{Curve, Point, Shape};
use engine::devices::{TestSynth, Wave};
use engine::{AudioClip, AudioData, ClipSet, Device, DeviceId, DeviceSlot, Engine, EngineConfig, GraphSpec, Lane, NodeId, NodeSpec, Note, NoteClip, RenderOptions, RenderResult, Target, TempoMap};
use plughost::{Format, PluginRef};
use plugdev::{DeviceOptions, Notice, PluginDevice, PluginHandle};

const SR: f64 = 48000.0;
const BLOCK: usize = 256;
const SURGE: u64 = 100;
const FX: u64 = 101;
const DELAY: u64 = 102;
/// Surge XT Effects' "FX Type" value for its EQ (flat by default).
const FX_TYPE_EQ: f64 = 0.175;

#[path = "../../test_support/tools.rs"]
mod tools;

fn path(var: &str, file: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| tools::tools_dir().join(r"surge-xt\Surge Synth Team").join(file).to_string_lossy().into_owned())
}

fn surge_ref(format: Format) -> PluginRef {
    match format {
        Format::Clap => PluginRef::clap(path("SURGE_CLAP", "Surge XT.clap")),
        _ => PluginRef::vst3(path("SURGE_VST3", "Surge XT.vst3")),
    }
}

fn fx_ref(format: Format) -> PluginRef {
    match format {
        Format::Clap => PluginRef::clap(path("SURGE_FX_CLAP", "Surge XT Effects.clap")),
        _ => PluginRef::vst3(path("SURGE_FX_VST3", "Surge XT Effects.vst3")),
    }
}

fn launch(r: PluginRef, opts: DeviceOptions) -> (PluginDevice, PluginHandle) {
    let t = Instant::now();
    let d = PluginDevice::launch(host_opts(), r, opts).unwrap();
    println!("{}: started and loaded in {:?}, {} parameters", d.1.info().name, t.elapsed(), d.1.params().len());
    d
}

fn id_of(h: &PluginHandle, name: &str) -> u32 {
    h.params().plugin.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no parameter {name}")).id
}

/// Surge XT with its init patch, oscillator 1 set to restart its phase on each note. Surge
/// otherwise starts each note at a random phase, and no two renders could match.
fn surge(format: Format, opts: DeviceOptions) -> (PluginDevice, PluginHandle) {
    let (mut d, h) = launch(surge_ref(format), opts);
    let retrigger = id_of(&h, "A Osc 1 Retrigger");
    d.set_param(retrigger, 1.0);
    (d, h)
}

/// Surge XT Effects set to its EQ.
fn fx(format: Format, opts: DeviceOptions) -> (PluginDevice, PluginHandle) {
    let (mut d, h) = launch(fx_ref(format), opts);
    let ty = id_of(&h, "FX Type");
    d.set_param(ty, FX_TYPE_EQ);
    (d, h)
}

fn spec() -> GraphSpec {
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    s
}

fn note(start: u64, length: u64, key: u8, velocity: f32) -> Note {
    Note { start, length, key, velocity, release: 0.0, channel: 0 }
}

/// Surge playing `notes` into Surge XT Effects, with `lanes` on the Surge device.
fn surge_song(surge: PluginDevice, fx: PluginDevice, notes: Vec<Note>, lanes: Vec<(u32, Curve)>) -> GraphSpec {
    let mut s = spec();
    let mut n = NodeSpec::new(1, "surge");
    n.instrument = Some(DeviceSlot::boxed(SURGE, Box::new(surge)));
    n.inserts.push(DeviceSlot::boxed(FX, Box::new(fx)));
    n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, 10 * 48000, notes)] });
    for (param, curve) in lanes {
        n.automation.push(Lane { target: Target::Param { device: DeviceId(SURGE), param }, curve });
    }
    s.nodes.push(n);
    s
}

fn hold(points: &[(i64, f64)]) -> Curve {
    Curve::new(points.iter().map(|&(frame, value)| Point { frame, value: value as f32, shape: Shape::Hold }).collect()).unwrap()
}

fn render(s: GraphSpec, frames: i64) -> RenderResult {
    let t = Instant::now();
    let r = engine::render(s, &RenderOptions::frames(0, frames)).unwrap();
    println!("render of {:.2} s took {:?} ({:.1}x real time)", frames as f64 / SR, t.elapsed(), r.speed());
    r
}

fn save(name: &str, r: &RenderResult) {
    RenderResult::write_wav(&reports().join(name), &r.audio, SR).unwrap();
}

/// First frame where two renders differ by more than `thr`.
fn first_diff(a: &[f32], b: &[f32], thr: f32) -> Option<usize> {
    a.iter().zip(b).position(|(x, y)| (x - y).abs() > thr)
}

fn surge_renders_at_pitch(format: Format) {
    let (surge, hs) = surge(format, DeviceOptions::offline());
    let (fxd, hf) = fx(format, DeviceOptions::offline());
    let r = render(surge_song(surge, fxd, vec![note(0, 72000, 69, 0.8)], vec![]), 96000);
    save(&format!("surge_{}_a4.wav", format.as_str()), &r);
    let w = &r.audio[0][(0.2 * SR) as usize..(1.4 * SR) as usize];
    let f = pitch(w, SR).expect("a pitch");
    println!("{}: A4 through Surge XT Effects EQ: {f:.2} Hz ({:+.2} cents), rms {:.4}, peak {:.3}, {:.1} LUFS", format.as_str(), cents(f, 440.0), rms(w), peak(&r.audio[0]), r.lufs);
    assert!(cents(f, 440.0).abs() < 10.0, "{f} Hz");
    assert!(rms(w) > 0.01 && rms(&r.audio[1][(0.2 * SR) as usize..(1.4 * SR) as usize]) > 0.01);
    let ty = id_of(&hf, "FX Type");
    assert_eq!(hf.remote().get_param(ty).unwrap().1, "EQ");
    for h in [&hs, &hf] {
        let st = h.stats();
        assert_eq!((st.missed, st.dead), (0, 0), "{st:?}");
        assert_eq!(st.blocks, 375);
    }
}

#[test]
#[ignore]
fn surge_vst3_through_surge_fx_renders_at_pitch() {
    surge_renders_at_pitch(Format::Vst3);
}

#[test]
#[ignore]
fn surge_clap_through_surge_fx_renders_at_pitch() {
    surge_renders_at_pitch(Format::Clap);
}

#[test]
#[ignore]
fn offline_renders_match_bit_for_bit() {
    let mut outs = vec![];
    for _ in 0..2 {
        let (surge, _) = surge(Format::Vst3, DeviceOptions::offline());
        let (fxd, _) = fx(Format::Vst3, DeviceOptions::offline());
        let notes = vec![note(0, 30000, 57, 0.8), note(24000, 30000, 64, 0.7), note(48000, 30000, 69, 0.9)];
        outs.push(render(surge_song(surge, fxd, notes, vec![]), 96000));
    }
    let d = first_diff(&outs[0].audio[0], &outs[1].audio[0], 0.0);
    println!("two renders with fresh instances: first differing frame {d:?}");
    assert!(outs[0].audio == outs[1].audio, "renders differ from frame {d:?}");
}

/// Surge XT runs in 32-frame steps of its own. As VST3 it applies a parameter change at the start
/// of the host block the change arrives in; as CLAP at the start of its own step holding the
/// change's frame. The adapter sends each change at its exact frame (tests/internal.rs proves
/// that with the test plugin); here the render must change inside that block or step, never
/// after the automation's frame.
const SURGE_STEP: i64 = 32;

fn automation_timing(format: Format, block: usize) {
    println!("{} at {block}-frame blocks", format.as_str());
    let notes = || vec![note(0, 84000, 69, 0.8)];
    let song = |lanes: Vec<(u32, Curve)>| {
        let (surge, hs) = surge(format, DeviceOptions::offline());
        let (fxd, _) = fx(format, DeviceOptions::offline());
        let mut s = surge_song(surge, fxd, notes(), lanes);
        s.max_block = block;
        (s, hs)
    };
    let (s, hs) = song(vec![]);
    let octave = id_of(&hs, "A Osc 1 Octave");
    let volume = id_of(&hs, "Global Volume");
    let oct0 = hs.value(octave).unwrap();
    let oct_up = hs.to_plain(octave, 4.0 / 6.0).unwrap(); // seven values -3..+3: +1
    let vol0 = hs.value(volume).unwrap();
    let vol_min = hs.params().engine[hs.params().index(volume).unwrap()].min;
    let plain = render(s, 96000);
    // octave +1 at 0.4 s + 100 frames, volume to its minimum at 0.75 s + 77 frames
    let at_oct = 19300i64;
    let (s, _) = song(vec![(octave, hold(&[(0, oct0), (at_oct, oct_up)]))]);
    let up = render(s, 96000);
    let at_vol = 36077i64;
    let (s, _) = song(vec![(volume, hold(&[(0, vol0), (at_vol, vol_min)]))]);
    let quiet = render(s, 96000);
    save(&format!("surge_{}_{block}_automation_octave.wav", format.as_str()), &up);
    save(&format!("surge_{}_{block}_automation_volume.wav", format.as_str()), &quiet);
    let l = |r: &RenderResult, a: f64, b: f64| r.audio[0][(a * SR) as usize..(b * SR) as usize].to_vec();
    let grain = if format == Format::Clap { SURGE_STEP } else { block as i64 };
    let window = |at: i64| (at - at % grain, at);
    // the octave render matches the plain one until the step, then plays an octave up
    let d_oct = first_diff(&plain.audio[0], &up.audio[0], 1e-6).expect("the octave lane changed the render") as i64;
    let f_before = pitch(&l(&up, 0.1, 0.39), SR).unwrap();
    let f_after = pitch(&l(&up, 0.45, 1.7), SR).unwrap();
    println!("  octave step at frame {at_oct}: render changes at frame {d_oct} ({:+}), pitch {f_before:.2} -> {f_after:.2} Hz", d_oct - at_oct);
    let (lo, hi) = window(at_oct);
    assert!(d_oct >= lo && d_oct <= hi, "changed at {d_oct}, expected {lo}..={hi}");
    assert!(cents(f_before, 440.0).abs() < 10.0 && cents(f_after, 880.0).abs() < 10.0);
    // the volume render drops at its step
    let d_vol = first_diff(&plain.audio[0], &quiet.audio[0], 1e-6).expect("the volume lane changed the render") as i64;
    let before = rms(&l(&quiet, 0.3, 0.74));
    let after = rms(&l(&quiet, 0.76, 1.7));
    println!("  volume step at frame {at_vol}: render changes at frame {d_vol} ({:+}), rms {before:.4} -> {after:.6} ({:.1} dB)", d_vol - at_vol, db(after / before));
    let (lo, hi) = window(at_vol);
    assert!(d_vol >= lo && d_vol <= hi, "changed at {d_vol}, expected {lo}..={hi}");
    assert!(db(after / before) < -40.0);
}

#[test]
#[ignore]
fn surge_automation_changes_the_render_at_the_right_time() {
    for format in [Format::Vst3, Format::Clap] {
        for block in [256, 32] {
            automation_timing(format, block);
        }
    }
}

#[test]
#[ignore]
fn surge_state_round_trip_sounds_the_same() {
    let (mut a, ha) = surge(Format::Vst3, DeviceOptions::offline());
    let octave = id_of(&ha, "A Osc 1 Octave");
    let cutoff = id_of(&ha, "A Filter 1 Cutoff");
    a.set_param(octave, ha.to_plain(octave, 2.0 / 6.0).unwrap()); // -1 octave
    a.set_param(cutoff, ha.to_plain(cutoff, 0.35).unwrap());
    let state = a.save_state();
    let (mut b, hb) = launch(surge_ref(Format::Vst3), DeviceOptions::offline());
    b.load_state(&state).unwrap();
    println!("state {} bytes; restored octave {:?} cutoff {:?}", state.len(), hb.remote().get_param(octave).unwrap(), hb.remote().get_param(cutoff).unwrap());
    // Surge applies a loaded patch in its next blocks: the note starts after 0.1 s
    let notes = || vec![note(4800, 60000, 69, 0.8)];
    let (fa, _) = fx(Format::Vst3, DeviceOptions::offline());
    let (fb, _) = fx(Format::Vst3, DeviceOptions::offline());
    let ra = render(surge_song(a, fa, notes(), vec![]), 72000);
    let rb = render(surge_song(b, fb, notes(), vec![]), 72000);
    save("surge_state_saved.wav", &ra);
    save("surge_state_restored.wav", &rb);
    let w = (0.3 * SR) as usize..(1.3 * SR) as usize;
    let (pa, pb) = (pitch(&ra.audio[0][w.clone()], SR).unwrap(), pitch(&rb.audio[0][w.clone()], SR).unwrap());
    let (la, lb) = (rms(&ra.audio[0][w.clone()]), rms(&rb.audio[0][w.clone()]));
    let d = first_diff(&ra.audio[0], &rb.audio[0], 0.0);
    println!("saved {pa:.2} Hz rms {la:.4}; restored {pb:.2} Hz rms {lb:.4}; first differing frame {d:?}");
    assert!(cents(pa, 220.0).abs() < 10.0, "{pa}");
    assert!(cents(pb, pa).abs() < 2.0);
    assert!(db(lb / la).abs() < 0.5);
    assert!(ra.audio == rb.audio, "the restored instance renders the same samples (first difference at {d:?})");
    assert_eq!(hb.save_state().unwrap(), state, "and saves the same state");
}

#[test]
#[ignore]
fn delay_compensation_lines_up_a_dry_track() {
    // a click through Surge XT Effects (EQ) and the test delay (300 samples), and the same
    // click dry: both land on one frame
    let (fxd, _) = fx(Format::Vst3, DeviceOptions::offline());
    let (mut dl, hd) = PluginDevice::launch(host_opts(), PluginRef::internal("delay"), DeviceOptions::offline()).unwrap();
    dl.set_param(0, 300.0);
    let mut s = spec();
    let click = Arc::new(AudioData::mono((0..48).map(|i| if i < 24 { 0.1 } else { -0.1 }).collect()));
    let clips = Arc::new(ClipSet { audio: vec![AudioClip::new(24000, click)], notes: vec![] });
    let mut dry = NodeSpec::new(1, "dry");
    dry.clips = clips.clone();
    let mut wet = NodeSpec::new(2, "wet");
    wet.clips = clips;
    wet.inserts.push(DeviceSlot::boxed(FX, Box::new(fxd)));
    wet.inserts.push(DeviceSlot::boxed(DELAY, Box::new(dl)));
    s.nodes.push(dry);
    s.nodes.push(wet);
    let mut o = RenderOptions::frames(0, 48000);
    o.stems = vec![NodeId(1), NodeId(2)];
    let r = engine::render(s, &o).unwrap();
    let on = |x: &[f32]| first_above(x, 0.01);
    let (d, w) = (on(&r.stems[0].audio[0]), on(&r.stems[1].audio[0]));
    let corr: f64 = r.stems[0].audio[0].iter().zip(&r.stems[1].audio[0]).map(|(a, b)| (*a as f64) * (*b as f64)).sum();
    let energy: f64 = r.stems[0].audio[0].iter().map(|a| (*a as f64) * (*a as f64)).sum();
    println!("graph latency {}; dry onset {d:?}, wet onset {w:?}, wet/dry correlation at lag 0: {:.4}", r.latency, corr / energy);
    assert_eq!((hd.latency(), r.latency), (300, 300), "Surge XT Effects adds none, the delay 300");
    assert_eq!(d, Some(24000));
    assert_eq!(w, Some(24000), "the wet click lines up with the dry one");
    assert!(corr / energy > 0.9, "the EQ passes the click nearly unchanged");
}

#[test]
#[ignore]
fn killing_the_host_mid_playback_keeps_the_graph_running_and_restart_brings_it_back() {
    let opts = DeviceOptions { deadline: Some(Duration::from_millis(50)), ..DeviceOptions::default() };
    let (surge, mut hs) = surge(Format::Vst3, opts);
    let saved = hs.save_state().unwrap();
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 2 });
    let mut s = spec();
    let notes: Vec<Note> = (0..40).map(|k| note(k * 12000, 10000, 69, 0.8)).collect();
    let mut n = NodeSpec::new(1, "surge");
    n.instrument = Some(DeviceSlot::boxed(SURGE, Box::new(surge)));
    n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, 480000, notes.clone())] });
    n.pan = -1.0;
    let mut b = NodeSpec::new(2, "built-in");
    b.instrument = Some(DeviceSlot::new(30, TestSynth::new(Wave::Sine)));
    b.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, 480000, notes)] });
    b.pan = 1.0;
    b.volume_db = -20.0;
    s.nodes.push(n);
    s.nodes.push(b);
    eng.submit(s).unwrap();
    eng.play();
    let a = play(&mut eng, &mut audio, 24000, &[480], |_, _| {});
    let level = rms(&a[0][2000..10000]);
    println!("before the kill: left rms {level:.4}, missed {}", hs.stats().missed);
    assert!(level > 0.01);
    // kill the host process while the engine plays
    hs.remote().host().kill();
    let t = Instant::now();
    let k = play(&mut eng, &mut audio, 24000, &[480], |_, _| {});
    let took = t.elapsed();
    let notices = hs.poll();
    println!("after the kill: 24000 frames in {took:?}, left peak {}, right rms {:.4}, notices {notices:?}", peak(&k[0][BLOCK..]), rms(&k[1]));
    assert_eq!(peak(&k[0][BLOCK..]), 0.0, "the killed plugin is silent");
    assert!(rms(&k[1][2000..10000]) > 0.01, "the graph keeps running");
    assert!(took < Duration::from_millis(500));
    assert!(notices.iter().any(|n| matches!(n, Notice::Crashed { .. })), "{notices:?}");
    let t = Instant::now();
    hs.restart(None).unwrap();
    println!("restart with the saved state took {:?}", t.elapsed());
    assert_eq!(hs.last_state().unwrap(), saved);
    let c = play(&mut eng, &mut audio, 48000, &[480], |_, _| {});
    // the notes repeat every 12000 frames; take one whole note after the restart
    let after = rms(&c[0][24000 + 2000..24000 + 10000]);
    let f = pitch(&c[0][24000 + 1000..24000 + 9000], SR).unwrap();
    println!("after the restart: left rms {after:.4} ({:+.2} dB), {f:.2} Hz; stats {:?}", db(after / level), hs.stats());
    assert!(db(after / level).abs() < 1.0);
    assert!(cents(f, 440.0).abs() < 10.0);
    assert!(rms(&c[1][2000..10000]) > 0.01);
}

/// Surge XT alone, one A4 with control points: bend +1, bend -0.5, then bend 0 with a note
/// expression tuning of +7 semitones. Surge's init patch bends 2 semitones each way.
fn surge_follows_expression(format: Format) -> [f64; 4] {
    use engine::{Control, ControlKind, Expression};
    let (surge, hs) = surge(format, DeviceOptions::offline());
    let mut s = spec();
    let mut n = NodeSpec::new(1, "surge");
    n.instrument = Some(DeviceSlot::boxed(SURGE, Box::new(surge)));
    let c = |at, kind| Control { at, kind };
    let clip = NoteClip::new(0, 120000, vec![note(0, 96000, 69, 0.8)]).with_controls(vec![
        c(24000, ControlKind::PitchBend { channel: 0, value: 1.0 }),
        c(48000, ControlKind::PitchBend { channel: 0, value: -0.5 }),
        c(72000, ControlKind::PitchBend { channel: 0, value: 0.0 }),
        c(72000, ControlKind::NoteExpression { note: 0, kind: Expression::Tuning, value: 7.0 }),
    ]);
    n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![clip] });
    s.nodes.push(n);
    let r = render(s, 120000);
    save(&format!("surge_{}_expression.wav", format.as_str()), &r);
    let mut f = [0.0; 4];
    for (i, f) in f.iter_mut().enumerate() {
        let at = i * 24000;
        *f = pitch(&r.audio[0][at + 4000..at + 24000], SR).expect("a pitch");
    }
    println!("{}: {:.2} Hz, bend +1 {:.2} Hz, bend -0.5 {:.2} Hz, tuning +7 {:.2} Hz", format.as_str(), f[0], f[1], f[2], f[3]);
    let st = hs.stats();
    assert_eq!((st.missed, st.dead, st.dropped_events), (0, 0, 0), "{st:?}");
    let st2 = |s: f64| 440.0 * 2f64.powf(s / 12.0);
    assert!(cents(f[0], 440.0).abs() < 10.0, "{} Hz", f[0]);
    assert!(cents(f[1], st2(2.0)).abs() < 10.0, "{} Hz at bend +1, want {:.2}", f[1], st2(2.0));
    assert!(cents(f[2], st2(-1.0)).abs() < 10.0, "{} Hz at bend -0.5, want {:.2}", f[2], st2(-1.0));
    f
}

#[test]
#[ignore]
fn surge_vst3_follows_pitch_bend() {
    // JUCE's VST3 wrapper maps pitch bend to a hidden parameter through IMidiMapping and lists
    // no note expressions, so the tuning expression is dropped
    let f = surge_follows_expression(Format::Vst3);
    assert!(cents(f[3], 440.0).abs() < 10.0, "{} Hz: tuning should be dropped", f[3]);
}

#[test]
#[ignore]
fn surge_clap_follows_pitch_bend_and_note_tuning() {
    let f = surge_follows_expression(Format::Clap);
    let want = 440.0 * 2f64.powf(7.0 / 12.0);
    assert!(cents(f[3], want).abs() < 10.0, "{} Hz at tuning +7, want {want:.2}", f[3]);
}
