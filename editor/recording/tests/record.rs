//! Recording through the real engine and a simulated sound device with a loopback cable:
//! latency measurement, latency shift, punch, loop passes, count-in, stop.

mod common;

use common::*;
use recording::sim::SimConfig;
use recording::{RecordPlan, RecorderEvent};

fn cfg(out_block: usize, in_block: usize, out_latency: usize, in_latency: usize, input_first: bool) -> SimConfig {
    SimConfig { out_block, in_block, out_latency, in_latency, loopback: true, input_first }
}

#[test]
fn the_loopback_measurement_finds_the_round_trip() {
    // Equal blocks of 512, output first, 512 frames from callback to output: the pairing puts
    // the input 2 blocks behind the position, so a take needs 512 + 2 * 512 frames.
    let mut r = rig(cfg(512, 512, 512, 0, false));
    let l = r.measure().unwrap();
    assert_eq!(l, 512 + 2 * 512);
    assert_eq!(r.lat.get().round_trip_frames, Some(l));
    assert_eq!(r.lat.total_frames(), l);
}

#[test]
fn a_take_recorded_with_the_measured_latency_lines_up_with_the_music() {
    let mut r = rig(cfg(512, 512, 512, 0, false));
    r.measure().unwrap();
    let plan = RecordPlan::from_bars(&r.tempo, 2, None, None, 0, r.dir.path(), "a");
    r.rec.start(&mut r.eng, plan, None);
    r.run(BAR as u64 * 2);
    r.rec.stop(&mut r.eng);
    r.wait_takes(1, 20000);
    let t = r.rec.takes()[0].clone();
    assert_eq!(t.timeline_start, BAR);
    assert!(t.frames > BAR as u64 * 2 - 3000 && t.frames <= BAR as u64 * 2, "frames {}", t.frames);
    assert!(!t.damaged);
    // (the transport starts with the take: skip its fade-in)
    let err = alignment_error(&t, &r.music, 0, PLAY_FADE_IN);
    assert!(err < 1e-5, "take is off from the music: {err}");
}

#[test]
fn the_latency_shift_moves_the_take_by_exactly_the_offset() {
    let mut r = rig(cfg(512, 512, 512, 0, false));
    r.measure().unwrap();
    for (name, offset) in [("p", 100i64), ("m", -64)] {
        r.lat.set_manual_frames(offset);
        let plan = RecordPlan::from_bars(&r.tempo, 2, Some((2, 2)), None, 0, r.dir.path(), name);
        r.rec.start(&mut r.eng, plan, None);
        r.run(BAR as u64 * 2 + 2000);
        r.rec.stop(&mut r.eng);
        r.run(4096);
        let n = r.rec.takes().len() + 1;
        r.wait_takes(n, 20000);
        let t = r.rec.takes().last().unwrap().clone();
        assert_eq!(t.latency_frames, 512 + 1024 + offset);
        // a larger latency reads later input, which holds later music
        let err = alignment_error(&t, &r.music, offset, offset.unsigned_abs() as usize + PLAY_FADE_IN);
        assert!(err < 1e-5, "offset {offset}: {err}");
        // and the wrong shift does not fit
        let (k, _) = fit(&t, &r.music, 0, 0);
        assert!(k.abs() < 0.05, "offset {offset}: the unshifted music still fits (gain {k})");
    }
}

#[test]
fn punch_records_only_the_range_and_reports_the_punch_out() {
    let mut r = rig(cfg(512, 512, 512, 0, false));
    r.measure().unwrap();
    let plan = RecordPlan::from_bars(&r.tempo, 1, Some((3, 4)), None, 0, r.dir.path(), "punch");
    r.rec.start(&mut r.eng, plan, None);
    r.run(BAR as u64 * 5);
    r.wait_takes(1, 20000);
    assert_eq!(r.rec.takes().len(), 1);
    let t = &r.rec.takes()[0];
    assert_eq!(t.timeline_start, 2 * BAR);
    assert_eq!(t.frames, 2 * BAR as u64);
    assert!(r.events.contains(&RecorderEvent::PunchedOut));
    assert!(alignment_error(t, &r.music, 0, 0) < 1e-5);
    assert!(!r.rec.recording());
}

#[test]
fn count_in_plays_the_click_before_the_start_and_records_none_of_it() {
    let mut r = rig(cfg(512, 512, 512, 0, false));
    r.measure().unwrap();
    // 2 bars of count-in before bar 3; the click is set to count-in only
    let plan = RecordPlan::from_bars(&r.tempo, 3, Some((3, 3)), None, 2, r.dir.path(), "ci");
    assert_eq!(plan.transport_start, 0);
    assert_eq!(plan.play_from, 2 * BAR);
    r.sim.keep_output = true;
    let before = r.sim.output.len();
    r.rec.start(&mut r.eng, plan, Some(METRO));
    r.run(BAR as u64 * 4);
    r.wait_takes(1, 20000);
    let t = r.rec.takes()[0].clone();
    assert_eq!(t.timeline_start, 2 * BAR);
    assert_eq!(t.frames, BAR as u64);
    // the take holds the music and nothing else: the click stopped at the start
    assert!(alignment_error(&t, &r.music, 0, 0) < 1e-5);
    // The click is in the output during the count-in only. Output frame e is timeline frame e.
    let out = &r.sim.output[before..];
    let play_from = 2 * BAR as usize;
    let k = {
        let (mut num, mut den) = (0f64, 0f64);
        for e in play_from + 1000..play_from + BAR as usize {
            num += out[e][0] as f64 * r.music[e] as f64;
            den += (r.music[e] as f64).powi(2);
        }
        (num / den) as f32
    };
    let residual = |e: usize| out[e][0] - k * r.music[e];
    let tail: f32 = (play_from..play_from + BAR as usize).map(|e| residual(e).abs()).fold(0.0, f32::max);
    assert!(tail < 1e-5, "a click sounded after the count-in: {tail}");
    // a click on each beat of the count-in (the first one is under the fade at play)
    for b in 1..8usize {
        let at = b * 24000;
        let on: f32 = (at..at + 1440).map(|e| residual(e).powi(2)).sum();
        let between: f32 = (at + 1600..at + 24000).map(|e| residual(e).abs()).fold(0.0, f32::max);
        assert!(on > 0.1, "no click on beat {b}: {on}");
        assert!(between < 1e-5, "sound between the clicks after beat {b}: {between}");
    }
}

#[test]
fn loop_recording_makes_one_take_per_pass() {
    let mut r = rig(cfg(512, 512, 512, 0, false));
    r.measure().unwrap();
    // loop bars 2 and 3; the transport starts at the loop start
    let plan = RecordPlan::from_bars(&r.tempo, 2, None, Some((2, 3)), 0, r.dir.path(), "loop");
    r.rec.start(&mut r.eng, plan, None);
    // 2.6 passes, then stop in the middle of the third
    r.run(2 * BAR as u64 * 2 + BAR as u64 + 20000);
    r.rec.stop(&mut r.eng);
    r.run(4096);
    r.wait_takes(3, 40000);
    let takes = r.rec.takes().to_vec();
    assert_eq!(takes.len(), 3, "{takes:?}");
    for (k, t) in takes.iter().enumerate() {
        assert_eq!(t.pass, k as u32);
        assert_eq!(t.timeline_start, BAR, "pass {k}");
        if k < 2 {
            assert_eq!(t.frames, 2 * BAR as u64, "pass {k}");
        } else {
            assert!(t.frames < 2 * BAR as u64 && t.frames > BAR as u64);
        }
        // the engine crossfades over 5 ms at each wrap: skip that
        assert!(alignment_error(t, &r.music, 0, 400) < 1e-5, "pass {k}");
    }
}

#[test]
fn a_loop_that_wraps_inside_an_engine_block_still_makes_one_take_per_pass() {
    // 60077 frames is not a multiple of the engine's 256-frame block, so the loop wraps in the
    // middle of a block; the 480-frame output callbacks leave part of that block undelivered
    // when the tick runs.
    let mut r = rig(cfg(480, 333, 600, 50, false));
    r.measure().unwrap();
    let (a, len) = (100000i64, 60077u64);
    let plan = RecordPlan::from_frames(&r.tempo, a, None, Some((a, a + len as i64)), 0, r.dir.path(), "odd");
    r.rec.start(&mut r.eng, plan, None);
    r.run(2 * len + 30000);
    r.rec.stop(&mut r.eng);
    r.run(4096);
    r.wait_takes(3, 40000);
    let takes = r.rec.takes().to_vec();
    assert_eq!(takes.len(), 3, "{takes:?}");
    for (k, t) in takes.iter().enumerate() {
        assert_eq!(t.pass, k as u32);
        assert_eq!(t.timeline_start, a, "pass {k}");
        let want = if k < 2 { len } else { 30000 };
        assert!((t.frames as i64 - want as i64).abs() <= 400, "pass {k}: {} frames, expected about {want}", t.frames);
        // the callbacks are not in step, so the pairing is exact to a fraction of a buffer
        let shift = best_shift(t, &r.music, 200);
        assert!(shift.abs() <= 30, "pass {k}: the take is {shift} frames off the music");
    }
}

#[test]
fn stopping_the_transport_ends_the_take_where_it_stopped() {
    let mut r = rig(cfg(512, 512, 512, 0, false));
    r.measure().unwrap();
    let plan = RecordPlan::from_bars(&r.tempo, 2, None, None, 0, r.dir.path(), "stop");
    r.rec.start(&mut r.eng, plan, None);
    r.run(BAR as u64 + 30000);
    r.eng.stop();
    r.run(8192);
    r.wait_takes(1, 20000);
    let t = &r.rec.takes()[0];
    assert!(r.events.contains(&RecorderEvent::Interrupted));
    // the transport played one bar plus 30000 frames from the start, to the tick
    let played = BAR as u64 + 30000;
    assert!(t.frames > played - 1500 && t.frames < played + 1500, "{}", t.frames);
    assert!(alignment_error(t, &r.music, 0, PLAY_FADE_IN) < 1e-5);
}

#[test]
fn stopping_the_transport_in_the_count_in_ends_the_session_with_no_take() {
    let mut r = rig(cfg(512, 512, 512, 0, false));
    r.measure().unwrap();
    let plan = RecordPlan::from_bars(&r.tempo, 3, None, None, 2, r.dir.path(), "ci");
    r.rec.start(&mut r.eng, plan, Some(METRO));
    r.run(BAR as u64 / 2);
    assert!(r.rec.recording());
    r.eng.stop();
    r.run(8192);
    assert!(!r.rec.recording(), "the recorder stays armed after the transport stopped");
    assert!(r.rec.takes().is_empty());
    assert!(r.events.contains(&RecorderEvent::Interrupted));
}

#[test]
fn blocks_of_different_sizes_and_order_still_line_up_after_a_measurement() {
    // The pairing of the two callbacks moves by up to one input block between ticks; the median
    // of the last ticks keeps it steady, and the measurement includes it.
    for (o, i, ol, il, first) in [(512, 384, 600, 100, false), (480, 960, 700, 0, true), (256, 1000, 1024, 50, false)] {
        let mut r = rig(cfg(o, i, ol, il, first));
        r.measure().unwrap();
        let plan = RecordPlan::from_bars(&r.tempo, 2, Some((2, 2)), None, 0, r.dir.path(), "x");
        r.rec.start(&mut r.eng, plan, None);
        r.run(BAR as u64 * 2 + 3000);
        r.wait_takes(1, 20000);
        let t = r.rec.takes()[0].clone();
        // The two callbacks are not in step, so the pairing is exact to a fraction of a buffer.
        let tol = (o.max(i) / 16) as i64;
        assert!((t.frames as i64 - BAR).abs() <= tol, "out {o} in {i}: {} frames", t.frames);
        let shift = best_shift(&t, &r.music, 200);
        assert!(shift.abs() <= tol, "out {o} in {i}: the take is {shift} frames off the music");
    }
}
