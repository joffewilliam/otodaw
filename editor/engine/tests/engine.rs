//! Engine behaviour: offline render equals playback bit for bit, delay compensation, the
//! next-bar switch with its crossfades, kept and replaced devices, removed nodes, loops, seeks,
//! automation, sidechain, stems, tempo changes and graph errors.

use engine::automation::{Curve, Point, Shape};
use engine::demo;
use engine::devices::{Delay, Gain, TestSynth, Wave};
use engine::{AudioClip, AudioData, AudioSide, ClipSet, DeviceId, DeviceSlot, Engine, EngineConfig, GraphSpec, Lane, Note, NoteClip, NodeId, NodeSpec, Output, RenderOptions, SigChange, TempoChange, TempoMap, Target};
use std::sync::atomic::Ordering;
use std::sync::Arc;

const SR: f64 = 48000.0;
const BLOCK: usize = 256;

fn dc(v: f32, frames: usize) -> Arc<AudioData> {
    Arc::new(AudioData::mono(vec![v; frames]))
}

/// One track playing a constant `v` from frame 0 for `frames`, through a Gain device with id 7
/// (kept when `keep`). No limiter.
fn dc_song(v: f32, frames: usize, keep: bool) -> GraphSpec {
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "dc");
    n.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(0, dc(v, frames))], notes: vec![] });
    n.inserts.push(if keep { DeviceSlot::keep(7) } else { DeviceSlot::new(7, Gain::new(0.0)) });
    s.nodes.push(n);
    s
}

/// Play through the real-time path: returns `frames` of the left channel, calling `at(frame,
/// engine)` before each callback.
fn play(eng: &mut Engine, audio: &mut AudioSide, frames: usize, sizes: &[usize], mut at: impl FnMut(usize, &mut Engine)) -> [Vec<f32>; 2] {
    let mut l = vec![0f32; frames];
    let mut r = vec![0f32; frames];
    let mut done = 0;
    let mut k = 0;
    while done < frames {
        at(done, eng);
        let n = sizes[k % sizes.len()].min(frames - done);
        k += 1;
        let (a, b) = (&mut l[done..done + n], &mut r[done..done + n]);
        audio.process(a, b);
        done += n;
        eng.poll();
    }
    [l, r]
}

#[test]
fn offline_render_equals_playback_bit_for_bit() {
    let kit = demo::kit(SR);
    let bars = 4;
    let start = 12_000i64;
    let frames = 4 * 48000;
    for threads in [0usize, 3] {
        let spec = demo::small_song(SR, BLOCK, 140.0, bars, 0, false, &kit);
        let mut o = RenderOptions::frames(start, start + frames as i64);
        o.threads = threads;
        let off = engine::render(spec, &o).unwrap();
        let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads });
        eng.submit(demo::small_song(SR, BLOCK, 140.0, bars, 0, false, &kit)).unwrap();
        eng.seek(start);
        eng.play();
        let lat = off.latency as usize;
        let live = play(&mut eng, &mut audio, frames + lat, &[480, 17, 1024, 333, 1, 256], |_, _| {});
        assert!(off.audio[0].iter().any(|v| v.abs() > 0.05), "the render must have sound");
        assert_eq!(&live[0][lat..], &off.audio[0][..], "left, {threads} worker threads");
        assert_eq!(&live[1][lat..], &off.audio[1][..], "right, {threads} worker threads");
    }
}

#[test]
fn parallel_render_equals_single_thread_render() {
    let kit = demo::kit(SR);
    let mut o = RenderOptions::frames(0, 3 * 48000);
    let a = engine::render(demo::big(SR, BLOCK, 30, 4, 2, &kit), &o).unwrap();
    o.threads = 4;
    let b = engine::render(demo::big(SR, BLOCK, 30, 4, 2, &kit), &o).unwrap();
    assert_eq!(a.audio, b.audio);
    assert!(a.lufs.is_finite() && a.true_peak_db <= -0.99, "lufs {} tp {}", a.lufs, a.true_peak_db);
}

#[test]
fn delay_compensation_lines_up_every_path() {
    let at = 1000;
    let r = engine::render(demo::latency_graph(SR, BLOCK, at), &RenderOptions::frames(0, 4000)).unwrap();
    // t1 via 100 frames, t2 via 37, t3 direct and through a 10-frame return: all at `at`
    assert_eq!(r.latency, 100);
    let nz: Vec<(usize, f32)> = r.audio[0].iter().enumerate().filter(|(_, v)| v.abs() > 1e-9).map(|(i, v)| (i, *v)).collect();
    assert_eq!(nz, vec![(at as usize, 1.0)]);
}

#[test]
fn sidechain_key_is_delay_compensated() {
    // the key track goes through 64 frames of latency; the ducked track must be delayed to match
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    let mut key = NodeSpec::new(1, "key");
    let mut burst = vec![0f32; 4800];
    burst[..2400].fill(0.9);
    key.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(4800, Arc::new(AudioData::mono(burst)))], notes: vec![] });
    key.inserts.push(DeviceSlot::new(10, engine::devices::LatencyDelay::new(64)));
    key.output = Output::None;
    let mut t = NodeSpec::new(2, "ducked");
    t.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(0, dc(0.5, 20000))], notes: vec![] });
    t.inserts.push(DeviceSlot::new(11, engine::devices::Ducker::new(20.0, 0.1, 50.0)).sidechain(NodeId(1), engine::Tap::PreFader));
    s.nodes.extend([key, t]);
    let r = engine::render(s, &RenderOptions::frames(0, 12000)).unwrap();
    assert_eq!(r.latency, 64);
    // the duck starts at the burst's timeline frame, not 64 frames later
    assert!((r.audio[0][4799] - 0.5).abs() < 1e-6, "{}", r.audio[0][4799]);
    assert!(r.audio[0][4805] < 0.45, "{}", r.audio[0][4805]);
}

#[test]
fn switch_happens_at_the_next_bar_with_a_5_ms_crossfade() {
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let n = 10 * 48000;
    eng.submit(dc_song(0.1, n, false)).unwrap();
    eng.play();
    let bar = 96000usize; // 4/4 at 120 BPM
    let sent_at = bar - 2000; // under 100 ms before bar 2: the switch waits for bar 3
    let out = play(&mut eng, &mut audio, 3 * bar + 1000, &[480], |f, e| {
        if f >= sent_at && f < sent_at + 480 {
            e.submit(dc_song(0.2, n, true)).unwrap();
        }
    });
    let l = &out[0];
    // the clip has no fade of its own: it comes in over the shortest fade, 24 frames
    assert!(l[0] == 0.0 && l[23] < 0.1 && (l[24] - 0.1).abs() < 1e-6, "{} {} {}", l[0], l[23], l[24]);
    let first = 24 + l[24..].iter().position(|v| (v - 0.1).abs() > 1e-6).unwrap();
    assert_eq!(first, 2 * bar + 1, "the first changed frame (frame 0 of the fade is still the old level)");
    for k in 0..240 {
        let want = 0.1 + 0.1 * (k as f32 / 240.0);
        assert!((l[2 * bar + k] - want).abs() < 1e-6, "frame {k} of the crossfade: {} vs {want}", l[2 * bar + k]);
    }
    assert!((l[2 * bar + 240] - 0.2).abs() < 1e-6);
    assert!(eng.settled());
}

#[test]
fn switch_to_the_same_graph_changes_nothing() {
    // kept devices keep their state (a delay tail rings on), unchanged clips don't crossfade
    let song = |keep: bool| {
        let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
        s.master.ceiling_dbtp = None;
        let mut n = NodeSpec::new(1, "imp");
        let mut x = vec![0f32; 3000];
        x[0] = 0.5;
        x[1500] = -0.3;
        n.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(100, Arc::new(AudioData::mono(x)))], notes: vec![] });
        n.inserts.push(if keep { DeviceSlot::keep(5) } else { DeviceSlot::new(5, Delay::new(250.0, 0.6, 0.5)) });
        s.nodes.push(n);
        s
    };
    // the same clip data object, so the clips compare equal
    let base = song(false);
    let clips = base.nodes[0].clips.clone();
    let mut again = song(true);
    again.nodes[0].clips = clips;
    let (mut e1, mut a1) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    e1.submit(base).unwrap();
    e1.play();
    let mut again = Some(again);
    let swapped = play(&mut e1, &mut a1, 5 * 48000, &[256], |f, e| {
        if f == 256 * 100 {
            e.submit(again.take().unwrap()).unwrap();
        }
    });
    assert_eq!(e1.shared.swaps.load(Ordering::Relaxed), 2);
    let (mut e2, mut a2) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let b2 = song(false);
    e2.submit(b2).unwrap();
    e2.play();
    let plain = play(&mut e2, &mut a2, 5 * 48000, &[256], |_, _| {});
    assert_eq!(swapped, plain);
    assert!(swapped[0][96000 + 12000..].iter().any(|v| v.abs() > 1e-4), "the delay tail rings on after the switch");
}

#[test]
fn replaced_device_crossfades_and_removed_node_fades_out() {
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let n = 10 * 48000;
    let a = dc_song(0.2, n, false);
    let clips = a.nodes[0].clips.clone();
    eng.submit(a).unwrap();
    eng.play();
    let mut step = 0;
    let out = play(&mut eng, &mut audio, 3 * 96000 + 2000, &[256], |f, e| {
        if step == 0 && f >= 10000 {
            // same clips, the gain device replaced by one at -6.0206 dB (half)
            let mut b = dc_song(0.2, n, false);
            b.nodes[0].clips = clips.clone();
            b.nodes[0].inserts[0] = DeviceSlot::new(7, Gain::new(-6.0206));
            e.submit(b).unwrap();
            step = 1;
        } else if step == 1 && f >= 96000 + 10000 {
            // the node removed
            let mut c = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
            c.master.ceiling_dbtp = None;
            e.submit(c).unwrap();
            step = 2;
        }
    });
    let l = &out[0];
    let bar = 96000;
    assert!((l[bar - 1] - 0.2).abs() < 1e-6);
    for k in 0..240 {
        let w = k as f32 / 240.0;
        let want = 0.1 * w + 0.2 * (1.0 - w);
        assert!((l[bar + k] - want).abs() < 2e-5, "replace fade frame {k}: {} vs {want}", l[bar + k]);
    }
    assert!((l[bar + 300] - 0.1).abs() < 2e-5);
    for k in 0..240 {
        let want = 0.1 * (1.0 - k as f32 / 240.0);
        assert!((l[2 * bar + k] - want).abs() < 2e-5, "removal fade frame {k}: {} vs {want}", l[2 * bar + k]);
    }
    assert!(l[2 * bar + 240..].iter().all(|v| *v == 0.0));
}

#[test]
fn loop_wraps_on_the_frame_and_seek_jumps() {
    // a ramp clip: the output value tells the timeline frame
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "ramp");
    let ramp: Vec<f32> = (0..200000).map(|i| i as f32 / 1e6).collect();
    n.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(0, Arc::new(AudioData::mono(ramp)))], notes: vec![] });
    s.nodes.push(n);
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(s).unwrap();
    eng.set_loop(Some((1000, 5000)));
    eng.play();
    let out = play(&mut eng, &mut audio, 10000, &[300], |_, _| {});
    let l = &out[0];
    assert_eq!(l[4999], 4999.0 / 1e6);
    // after the 5 ms wrap crossfade the loop start plays: 1000 + k
    assert!((l[5000 + 300] - 1300.0 / 1e6).abs() < 1e-9);
    assert!((l[9000 + 240 + 10] - (1000.0 + 240.0 + 10.0) / 1e6).abs() < 1e-9);
    eng.set_loop(None);
    eng.seek(100000);
    let out = play(&mut eng, &mut audio, 2000, &[256], |_, _| {});
    // 10000 frames played in 256-frame blocks leave 240 rendered frames in the FIFO. They play
    // first, then a 240-frame crossfade, then the new position frame for frame.
    assert!(out[0][..241].iter().all(|v| *v < 0.01), "the frames already rendered play out");
    for i in 480..2000 {
        assert_eq!(out[0][i], (100000 + i - 240) as f32 / 1e6, "frame {i}");
    }
}

#[test]
fn automation_is_sample_accurate() {
    let mut s = dc_song(0.5, 20000, false);
    s.nodes[0].automation.push(Lane {
        target: Target::Param { device: DeviceId(7), param: 0 },
        curve: Curve::new(vec![Point { frame: 0, value: 0.0, shape: Shape::Hold }, Point { frame: 1234, value: -6.0206, shape: Shape::Linear }]).unwrap(),
    });
    s.nodes[0].automation.push(Lane { target: Target::Pan, curve: Curve::new(vec![Point { frame: 3000, value: 0.0, shape: Shape::Hold }, Point { frame: 3001, value: 1.0, shape: Shape::Hold }]).unwrap() });
    let r = engine::render(s, &RenderOptions::frames(0, 5000)).unwrap();
    assert_eq!(r.audio[0][1233], 0.5);
    assert!((r.audio[0][1234] - 0.25).abs() < 1e-5);
    assert!((r.audio[0][3000] - 0.25).abs() < 1e-5);
    // a jump in a pan lane is spread over 72 frames (1.5 ms), so the gain makes no click: at the
    // jump's frame the old value still holds, 72 frames on the new one does
    assert!((r.audio[0][3001] - 0.25).abs() < 1e-5);
    let steps = r.audio[0][3000..3080].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
    assert!(steps < 0.25 * 0.025, "largest step across the pan jump {steps}");
    assert_eq!(r.audio[0][3001 + 72], 0.0, "panned hard right");
    assert!((r.audio[1][3001 + 72] - 0.25).abs() < 1e-5);
}

#[test]
fn stems_are_aligned_and_sum_to_the_master() {
    let kit = demo::kit(SR);
    let mut spec = demo::small_song(SR, BLOCK, 140.0, 2, 0, false, &kit);
    spec.master.ceiling_dbtp = None;
    // route everything to the master directly so the stems add up
    for n in spec.nodes.iter_mut() {
        if n.id != NodeId::MASTER {
            n.output = Output::Master;
            n.sends.clear();
        }
    }
    let mut o = RenderOptions::frames(0, 96000);
    o.stems = vec![NodeId(demo::ids::DRUMS), NodeId(demo::ids::BASS), NodeId(demo::ids::MUSIC), NodeId(demo::ids::ECHO)];
    let r = engine::render(spec, &o).unwrap();
    for i in (0..96000).step_by(97) {
        let s: f32 = r.stems.iter().map(|st| st.audio[0][i]).sum();
        assert!((s - r.audio[0][i]).abs() < 1e-5, "frame {i}: stems {s} master {}", r.audio[0][i]);
    }
    assert_eq!(r.stems[0].name, "drums");
}

#[test]
fn held_notes_sound_after_a_seek_into_them() {
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    s.master.ceiling_dbtp = None;
    let mut n = NodeSpec::new(1, "synth");
    n.instrument = Some(DeviceSlot::new(3, TestSynth::new(Wave::Sine)));
    n.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, 96000, vec![Note { start: 0, length: 96000, key: 69, velocity: 1.0, release: 0.0, channel: 0 }])] });
    s.nodes.push(n);
    let r = engine::render(s, &RenderOptions::frames(40000, 44800)).unwrap();
    let rms = (r.audio[0][2400..].iter().map(|v| v * v).sum::<f32>() / 2400.0).sqrt();
    assert!(rms > 0.1, "the chased note sounds: rms {rms}");
}

#[test]
fn tempo_change_moves_bars_and_the_metronome() {
    let tempo = TempoMap::new(SR, &[TempoChange::step(0.0, 120.0), TempoChange::step(4.0, 60.0)], &[SigChange { bar: 0, num: 4, den: 4 }]).unwrap();
    assert_eq!(tempo.frame_of_bar(1), 96000);
    assert_eq!(tempo.frame_of_bar(2), 96000 + 192000);
    let mut s = GraphSpec::new(SR, BLOCK, tempo);
    s.master.ceiling_dbtp = None;
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(s).unwrap();
    eng.set_metronome(true, -20.0);
    eng.play();
    let out = play(&mut eng, &mut audio, 96000 + 3 * 48000 + 100, &[512], |_, _| {});
    let l = &out[0];
    // click onsets: a sample that is non-zero after 2000 silent ones. The click is a sine from
    // phase 0, so its first sample is 0 and the first non-zero one is the frame after.
    let mut onsets = vec![];
    let mut quiet = 2000;
    for (i, v) in l.iter().enumerate() {
        if v.abs() > 1e-6 {
            if quiet >= 2000 {
                onsets.push(i);
            }
            quiet = 0;
        } else {
            quiet += 1;
        }
    }
    // 120 BPM beats every 24000 frames for bar 1, then 60 BPM: every 48000
    let clicks: Vec<usize> = onsets.iter().map(|f| f - 1).collect();
    assert_eq!(clicks, vec![0, 24000, 48000, 72000, 96000, 144000, 192000, 240000]);
}

#[test]
fn graph_errors_are_plain() {
    let e = |s: GraphSpec| engine::render(s, &RenderOptions::frames(0, 10)).err().map(|e| e.0).unwrap_or_default();
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    let mut a = NodeSpec::new(1, "a");
    a.output = Output::Node(NodeId(2));
    let mut b = NodeSpec::new(2, "b");
    b.output = Output::Node(NodeId(1));
    s.nodes.extend([a, b]);
    assert!(e(s).contains("loop"), "routing loop");
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    let mut a = NodeSpec::new(1, "a");
    a.output = Output::Node(NodeId(9));
    s.nodes.push(a);
    assert!(e(s).contains("not in the graph"));
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    let mut a = NodeSpec::new(1, "a");
    a.clips = Arc::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(0, 10, vec![])] });
    s.nodes.push(a);
    assert!(e(s).contains("no instrument"));
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    let mut a = NodeSpec::new(1, "a");
    a.inserts.push(DeviceSlot::keep(4));
    s.nodes.push(a);
    assert!(e(s).contains("not in the playing graph"));
    let mut s = GraphSpec::new(SR, BLOCK, TempoMap::constant(SR, 120.0));
    let mut a = NodeSpec::new(1, "a");
    a.inserts.push(DeviceSlot::new(4, TestSynth::new(Wave::Saw)));
    s.nodes.push(a);
    assert!(e(s).contains("Instrument"), "an instrument in an effect slot names the slot kind");
}

#[test]
fn bar_range_options() {
    let t = TempoMap::constant(SR, 120.0);
    let o = RenderOptions::bars(&t, 3, 4, 4, 1.0);
    assert_eq!((o.start, o.end, o.preroll, o.tail), (2 * 96000, 4 * 96000, 2 * 96000, 48000));
}

#[test]
fn master_gain_set_before_play_applies_from_the_first_frame() {
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    eng.submit(dc_song(0.5, 48000, false)).unwrap();
    eng.set_master_gain(-40.0);
    eng.play();
    let out = play(&mut eng, &mut audio, 2000, &[256], |_, _| {});
    let want = 0.5 * 10f32.powf(-2.0);
    // (after the clip's own 24 frames of fade in)
    assert!(out[0][24..].iter().all(|v| (v - want).abs() < 1e-6), "frame 24 {}", out[0][24]);
    // while playing, a change glides over 30 ms, a straight line in dB
    eng.set_master_gain(0.0);
    let out = play(&mut eng, &mut audio, 2000, &[256], |_, _| {});
    let j = out[0].iter().position(|v| (v - want).abs() > 1e-6).unwrap();
    assert!(out[0][j] < 0.02 && (out[0][j + 1439] - 0.5).abs() < 1e-6, "{} then {}", out[0][j], out[0][j + 1439]);
    let half = 20.0 * (out[0][j + 719] / 0.5).log10();
    assert!((half + 20.0).abs() < 0.05, "half way through the glide: {half} dB");
    assert!(out[0][j..j + 1440].windows(2).all(|w| w[1] > w[0]));
}
