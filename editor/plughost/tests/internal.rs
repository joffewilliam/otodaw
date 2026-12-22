//! Client, protocol and crash handling against the host's built-in test plugins (no installed
//! plugins needed). Covers: src/client.rs, src/shm.rs, src/protocol.rs, src/host/mod.rs,
//! src/host/internal.rs.

mod common;

use std::time::{Duration, Instant};

use common::*;
use plughost::*;

const SR: f64 = 48000.0;

fn sine() -> Plugin {
    let mut p = Plugin::launch(opts(), PluginRef::internal("sine")).unwrap();
    p.prepare(ProcessSetup { sample_rate: SR, max_block: 256, offline: true, sidechain: false, multi_out: false }).unwrap();
    p
}

#[test]
fn sine_note_has_pitch_and_level() {
    let mut p = sine();
    assert_eq!(p.info().kind, Kind::Instrument);
    assert_eq!(p.channels(), Some((0, 2)));
    let out = render_note(&mut p, SR, 256, 0.5, 69, 0.8, 0.4, &[]);
    let f = pitch(&out[0][4800..], SR).unwrap();
    assert!(cents(f, 440.0).abs() < 2.0, "{f} Hz");
    // gain 0.5 x velocity 0.8
    assert!((peak(&out[0][..19000]) - 0.4).abs() < 0.01, "{}", peak(&out[0]));
    // note off at 0.4 s: silence after
    assert_eq!(peak(&out[0][(0.41 * SR) as usize..]), 0.0);
    assert_eq!(p.stats().blocks, (0.5 * SR / 256.0).ceil() as u64);
    assert_eq!(p.stats().missed, 0);
}

#[test]
fn param_event_is_sample_accurate() {
    let mut p = sine();
    // gain to 0 at sample 1000
    let out = render_note(&mut p, SR, 256, 0.1, 69, 1.0, 1.0, &[(1000, Event::param(0, 0, 0.0))]);
    assert!(peak(&out[0][900..1000]) > 0.3);
    assert_eq!(peak(&out[0][1000..]), 0.0);
}

#[test]
fn control_params_list_get_set_and_text() {
    let mut p = sine();
    let params = p.params().unwrap();
    assert_eq!(params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Gain", "Pitch", "Meter"]);
    assert!(params[2].read_only);
    assert_eq!((params[1].min, params[1].max), (-12.0, 12.0));
    p.set_param(1, 0.75).unwrap(); // +6 semitones
    assert_eq!(p.get_param(1).unwrap(), (0.75, "+6.0 st".to_string()));
    assert_eq!(p.param_text(0, 0.25).unwrap(), "25%");
    assert!(p.set_param(2, 0.5).is_err());
    let out = render_note(&mut p, SR, 256, 0.3, 69, 0.8, 1.0, &[]);
    let f = pitch(&out[0][2000..], SR).unwrap();
    assert!(cents(f, 440.0 * 2f64.powf(0.5)).abs() < 2.0, "{f}");
}

#[test]
fn plugin_side_changes_come_back_for_automation() {
    let mut p = sine();
    let _ = render_note(&mut p, SR, 256, 0.05, 69, 0.8, 1.0, &[]);
    let mut seen = Vec::new();
    p.param_changes(|c| seen.push(c));
    // the meter parameter rises to the note's peak
    let last = seen.iter().rev().find_map(|c| match c {
        ParamChange::Value { id: 2, value, .. } => Some(*value),
        _ => None,
    });
    assert!((last.unwrap() - 0.4).abs() < 0.01, "{seen:?}");
    // drained
    let mut again = 0;
    p.param_changes(|_| again += 1);
    assert_eq!(again, 0);
}

#[test]
fn state_round_trip_restores_the_sound() {
    let mut p = sine();
    p.set_param(0, 0.3).unwrap();
    p.set_param(1, 0.25).unwrap();
    let state = p.save_state().unwrap();
    let a = render_note(&mut p, SR, 256, 0.2, 60, 0.9, 1.0, &[]);
    let mut q = sine();
    let b0 = render_note(&mut q, SR, 256, 0.2, 60, 0.9, 1.0, &[]);
    assert!(max_diff(&a[0], &b0[0]) > 0.05, "a fresh plugin should sound different");
    q.load_state(&state).unwrap();
    q.prepare(ProcessSetup { sample_rate: SR, max_block: 256, offline: true, sidechain: false, multi_out: false }).unwrap();
    let b = render_note(&mut q, SR, 256, 0.2, 60, 0.9, 1.0, &[]);
    assert!(max_diff(&a[0], &b[0]) < 1e-6);
    assert!(q.load_state(b"junk").is_err());
}

#[test]
fn effect_input_and_latency() {
    let mut p = Plugin::launch(opts(), PluginRef::internal("delay")).unwrap();
    p.prepare(ProcessSetup { sample_rate: SR, max_block: 128, offline: false, sidechain: false, multi_out: false }).unwrap();
    assert_eq!(p.latency(), 64);
    assert_eq!(p.channels(), Some((2, 2)));
    let mut l = vec![0f32; 128];
    let mut r = vec![0f32; 128];
    let mut inl = vec![0f32; 128];
    inl[10] = 1.0;
    let inr = vec![0.5f32; 128];
    let st = p.process(&[&inl, &inr], &mut [&mut l, &mut r], &[], &Transport::default(), Deadline::Within(Duration::from_millis(200)));
    assert_eq!(st, Status::Ok);
    assert_eq!(l[74], 1.0);
    assert_eq!(l.iter().filter(|&&v| v != 0.0).count(), 1);
    assert_eq!(r[63], 0.0);
    assert_eq!(r[64], 0.5);
    assert_eq!(p.query_latency().unwrap(), (64, 64));
}

#[test]
fn latency_change_is_reported_and_heard() {
    let mut p = Plugin::launch(opts(), PluginRef::internal("delay")).unwrap();
    p.prepare(ProcessSetup { sample_rate: SR, max_block: 256, offline: false, sidechain: false, multi_out: false }).unwrap();
    assert_eq!(p.latency(), 64);
    p.set_param(0, 100.0 / 1024.0).unwrap();
    let inst = p.instance_id();
    let t = Instant::now();
    let mut seen = None;
    while seen.is_none() && t.elapsed() < Duration::from_secs(2) {
        seen = p.host().poll_notice_for(inst);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(seen, Some(Notice::LatencyChanged { inst, latency: 100 }));
    assert_eq!(p.host().poll_notice_for(inst + 1), None);
    let mut inl = vec![0f32; 256];
    inl[10] = 1.0;
    let (mut l, mut r) = (vec![0f32; 256], vec![0f32; 256]);
    let st = p.process(&[&inl, &inl], &mut [&mut l, &mut r], &[], &Transport::default(), Deadline::Within(Duration::from_millis(200)));
    assert_eq!(st, Status::Ok);
    assert_eq!(p.latency(), 100);
    assert_eq!(l[110], 1.0);
    assert_eq!(l.iter().filter(|&&v| v != 0.0).count(), 1);
    assert_eq!(p.values().unwrap(), vec![(0, 100.0 / 1024.0)]);
    // the remote handle reaches the same instance
    let rem = p.remote();
    assert_eq!(rem.get_param(0).unwrap().1, "100 smp");
}

#[test]
fn crash_is_reported_and_restart_restores() {
    let mut p = sine();
    p.set_param(0, 0.25).unwrap();
    let state = p.save_state().unwrap();
    let mut l = vec![1f32; 256];
    let mut r = vec![1f32; 256];
    p.test_crash();
    let t = Instant::now();
    let st = p.process(&[], &mut [&mut l, &mut r], &[Event::note_on(0, 69, 1.0)], &Transport::default(), Deadline::Within(Duration::from_millis(5)));
    assert_eq!(st, Status::Dead);
    assert!(t.elapsed() < Duration::from_millis(50));
    assert!(l.iter().all(|&v| v == 0.0), "dead plugin outputs silence");
    assert!(!p.is_alive());
    assert_eq!(p.exit_code(), Some(0xC000_0005), "access violation");
    assert!(matches!(p.params(), Err(Error::HostDied { .. })));
    // keeps playing silence without blocking
    for _ in 0..10 {
        assert_eq!(p.process(&[], &mut [&mut l, &mut r], &[], &Transport::default(), Deadline::Within(Duration::from_millis(5))), Status::Dead);
    }
    assert_eq!(p.stats().dead, 11);
    p.restart(Some(&state)).unwrap();
    assert!(p.is_alive());
    assert_eq!(p.get_param(0).unwrap().0, 0.25);
    let out = render_note(&mut p, SR, 256, 0.1, 69, 1.0, 1.0, &[]);
    assert!((peak(&out[0]) - 0.25).abs() < 0.01);
}

#[test]
fn hung_plugin_misses_deadlines_without_blocking() {
    let mut p = Plugin::launch(opts(), PluginRef::internal("sine")).unwrap();
    p.prepare(ProcessSetup { sample_rate: 96000.0, max_block: 256, offline: false, sidechain: false, multi_out: false }).unwrap();
    let mut l = vec![1f32; 256];
    let mut r = vec![1f32; 256];
    let budget = Duration::from_micros(2000);
    // first block with room to spare: the audio thread is just starting and other tests load
    // the machine; this test is about the hang
    assert_eq!(p.process(&[], &mut [&mut l, &mut r], &[], &Transport::default(), Deadline::Within(Duration::from_millis(500))), Status::Ok);
    p.test_hang().unwrap();
    let mut worst = Duration::ZERO;
    for i in 0..20 {
        let t = Instant::now();
        let ev = [Event::note_on(5, 60 + i as u8, 1.0)];
        let st = p.process(&[], &mut [&mut l, &mut r], &ev, &Transport::default(), Deadline::Within(budget));
        worst = worst.max(t.elapsed());
        assert_eq!(st, Status::Missed);
        assert!(l.iter().all(|&v| v == 0.0));
    }
    assert_eq!(p.stats().missed, 20);
    // the first miss waits out the budget, the rest return at once (host still busy)
    assert!(worst < budget + Duration::from_millis(2), "worst {worst:?}");
    assert!(p.is_alive());
    p.host().kill();
    assert_eq!(p.process(&[], &mut [&mut l, &mut r], &[], &Transport::default(), Deadline::Within(budget)), Status::Dead);
    p.restart(None).unwrap();
    assert_eq!(p.process(&[], &mut [&mut l, &mut r], &[], &Transport::default(), Deadline::Within(Duration::from_millis(200))), Status::Ok);
}

#[test]
fn events_from_missed_blocks_are_delivered_late_not_lost() {
    let mut p = sine();
    let mut l = vec![0f32; 256];
    let mut r = vec![0f32; 256];
    // a zero budget misses the block; the note-on is kept for the next one. Now and then the host
    // answers before the budget is read: end that note and try again
    let mut missed = false;
    for _ in 0..200 {
        let st = p.process(&[], &mut [&mut l, &mut r], &[Event::note_on(100, 69, 1.0)], &Transport::default(), Deadline::Within(Duration::ZERO));
        if st == Status::Missed {
            missed = true;
            break;
        }
        assert_eq!(st, Status::Ok);
        assert_eq!(p.process(&[], &mut [&mut l, &mut r], &[Event::note_off(0, 69)], &Transport::default(), Deadline::Offline), Status::Ok);
    }
    assert!(missed, "no block missed a budget of zero");
    // wait until the host catches up, then the next block carries the note at offset 0
    let mut st = Status::Missed;
    for _ in 0..200 {
        st = p.process(&[], &mut [&mut l, &mut r], &[], &Transport::default(), Deadline::Offline);
        if st == Status::Ok {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(st, Status::Ok);
    assert!(peak(&l) > 0.4, "the held note-on played");
}

#[test]
fn shared_host_runs_two_plugins_and_crashes_together() {
    let host = HostProcess::spawn(opts()).unwrap();
    let mut a = Plugin::load(&host, PluginRef::internal("sine")).unwrap();
    let mut b = Plugin::load(&host, PluginRef::internal("sine")).unwrap();
    for p in [&mut a, &mut b] {
        p.prepare(ProcessSetup { sample_rate: SR, max_block: 256, offline: true, sidechain: false, multi_out: false }).unwrap();
    }
    b.set_param(1, 0.75).unwrap();
    let oa = render_note(&mut a, SR, 256, 0.2, 69, 0.8, 1.0, &[]);
    let ob = render_note(&mut b, SR, 256, 0.2, 69, 0.8, 1.0, &[]);
    assert!(cents(pitch(&oa[0][2000..], SR).unwrap(), 440.0).abs() < 2.0);
    assert!(cents(pitch(&ob[0][2000..], SR).unwrap(), 440.0 * 2f64.powf(0.5)).abs() < 2.0);
    let pid = host.pid();
    a.test_crash();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!a.is_alive() && !b.is_alive());
    a.restart(None).unwrap();
    b.restart(None).unwrap();
    assert_ne!(host.pid(), pid);
    assert!(a.is_alive() && b.is_alive());
    assert_eq!(b.get_param(1).unwrap().0, 0.5, "no saved state: back to defaults");
}

#[test]
fn unknown_plugin_is_an_error_not_a_crash() {
    let host = HostProcess::spawn(opts()).unwrap();
    match Plugin::load(&host, PluginRef::internal("nope")) {
        Err(Error::Plugin(m)) => assert!(m.contains("no internal plugin")),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("loaded"),
    }
    match Plugin::load(&host, PluginRef::vst3("C:/does/not/exist.vst3")) {
        Err(Error::Plugin(m)) => assert!(m.contains("does not exist"), "{m}"),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("loaded"),
    }
    assert!(host.is_alive());
}

#[test]
fn not_prepared_outputs_silence() {
    let mut p = Plugin::launch(opts(), PluginRef::internal("sine")).unwrap();
    let mut l = vec![1f32; 64];
    assert_eq!(p.process(&[], &mut [&mut l], &[], &Transport::default(), Deadline::Offline), Status::NotPrepared);
    assert!(l.iter().all(|&v| v == 0.0));
}

#[test]
fn reset_silences_held_notes_and_keeps_params() {
    let mut p = sine();
    p.set_param(0, 0.25).unwrap(); // gain
    let mut l = vec![0f32; 256];
    let mut r = vec![0f32; 256];
    let t = Transport::default();
    assert_eq!(p.process(&[], &mut [&mut l, &mut r], &[Event::note_on(0, 69, 1.0)], &t, Deadline::Offline), Status::Ok);
    assert!(peak(&l) > 0.2);
    p.reset();
    assert_eq!(p.process(&[], &mut [&mut l, &mut r], &[], &t, Deadline::Offline), Status::Ok);
    assert_eq!(peak(&l), 0.0, "the held note is gone");
    // a reset with a note in the same block: the note plays, at the kept gain
    p.reset();
    assert_eq!(p.process(&[], &mut [&mut l, &mut r], &[Event::note_on(0, 69, 1.0)], &t, Deadline::Offline), Status::Ok);
    assert!((peak(&l) - 0.25).abs() < 0.01, "{}", peak(&l));
}

#[test]
fn pitch_bend_and_note_tuning_reach_the_plugin() {
    // the test sine bends 2 semitones; the bend lands at its sample
    let bend = |v: f32| Event { offset: 0, kind: EventKind::PitchBend { channel: 0, value: v } };
    let mut p = sine();
    let out = render_note(&mut p, SR, 256, 0.5, 69, 0.8, 0.45, &[(9600, bend(1.0)), (14400, bend(-0.5))]);
    let f = pitch(&out[0][4800..9600], SR).unwrap();
    assert!(cents(f, 440.0).abs() < 2.0, "{f} Hz before the bend");
    let f = pitch(&out[0][9700..14400], SR).unwrap();
    assert!(cents(f, 440.0 * 2f64.powf(2.0 / 12.0)).abs() < 2.0, "{f} Hz at bend +1");
    let f = pitch(&out[0][14500..19200], SR).unwrap();
    assert!(cents(f, 440.0 * 2f64.powf(-1.0 / 12.0)).abs() < 2.0, "{f} Hz at bend -0.5");
    // another channel's bend leaves the note alone
    let mut p = sine();
    let other = Event { offset: 0, kind: EventKind::PitchBend { channel: 3, value: 1.0 } };
    let out = render_note(&mut p, SR, 256, 0.3, 69, 0.8, 0.25, &[(0, other)]);
    let f = pitch(&out[0][4800..], SR).unwrap();
    assert!(cents(f, 440.0).abs() < 2.0, "{f} Hz");
    // note expression tuning: +7 semitones on key 69
    let mut p = sine();
    let tune = Event { offset: 0, kind: EventKind::NoteExpression { channel: 0, key: 69, note_id: -1, kind: NoteExpression::Tuning, value: 7.0 } };
    let out = render_note(&mut p, SR, 256, 0.3, 69, 0.8, 0.25, &[(2400, tune)]);
    let f = pitch(&out[0][4800..], SR).unwrap();
    assert!(cents(f, 440.0 * 2f64.powf(7.0 / 12.0)).abs() < 2.0, "{f} Hz");
}

#[test]
fn expression_values_are_clamped_on_the_wire() {
    // out-of-range and NaN values reach the plugin as in-range values, not garbage
    let mut p = sine();
    let wild = Event { offset: 0, kind: EventKind::PitchBend { channel: 0, value: 9.0 } };
    let nan = Event { offset: 0, kind: EventKind::PitchBend { channel: 0, value: f32::NAN } };
    let out = render_note(&mut p, SR, 256, 0.5, 69, 0.8, 0.45, &[(0, wild), (9600, nan)]);
    let f = pitch(&out[0][2400..9600], SR).unwrap();
    assert!(cents(f, 440.0 * 2f64.powf(2.0 / 12.0)).abs() < 2.0, "{f} Hz: bend clamps to +1");
    let f = pitch(&out[0][9700..19200], SR).unwrap();
    assert!(cents(f, 440.0).abs() < 2.0, "{f} Hz: NaN bend is centre");
}

#[test]
fn plugin_is_send() {
    // the engine moves devices between threads
    fn send<T: Send>() {}
    send::<Plugin>();
}
