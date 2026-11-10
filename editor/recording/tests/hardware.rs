//! Hardware smoke test: the real sound input and the real MIDI ports. It is ignored by default
//! because it needs a machine with a microphone or an audio interface.
//!
//!     cargo test -p music-recording --test hardware -- --ignored --nocapture
//!
//! The test plays nothing. It opens no output device and never writes a sample to one, so
//! nothing can come out of the speakers, at any level. It lists the input devices and the MIDI
//! input ports, opens the default input at 48 kHz, records one second of it through the real
//! `Recorder` into a temp folder (the transport is a clock driven from the test, paced by the
//! wall clock), reads the file back and reports the level.

use recording::midi::{list_input_ports, MidiInput};
use recording::sim::SimConfig;
use recording::stream::{list_input_devices, InputOptions, InputStream};
use recording::writer::read_take;
use recording::{ChannelMap, LatencyState, RecordPlan, Recorder, RecorderEvent};
use std::time::{Duration, Instant};

const SR: u32 = 48000;

fn dbfs(x: f32) -> f32 {
    20.0 * x.max(1e-9).log10()
}

#[test]
#[ignore = "needs a sound input device; run it by hand"]
fn lists_the_devices_and_records_one_second_from_the_default_input() {
    let _ = SimConfig::default; // the simulated device is not used here

    // ---- the devices
    let devices = list_input_devices().expect("list the sound inputs");
    println!("sound inputs ({}):", devices.len());
    for d in &devices {
        println!("  {}{}: up to {} channels, default {} Hz, rates {}..{} Hz", d.name, if d.is_default { " (default)" } else { "" }, d.max_channels, d.default_rate, d.rate_range.0, d.rate_range.1);
    }
    let default = devices.iter().find(|d| d.is_default).expect("there is a default sound input");
    match list_input_ports() {
        Ok(ports) if ports.is_empty() => println!("MIDI input ports: none"),
        Ok(ports) => {
            println!("MIDI input ports ({}):", ports.len());
            for p in &ports {
                println!("  {}: {}", p.index, p.name);
            }
            // open the first one for a moment: the port opens, and nothing breaks if it is silent
            match MidiInput::open(0, 0, 256) {
                Ok(m) => {
                    std::thread::sleep(Duration::from_millis(300));
                    println!("  opened \"{}\": {} messages, {} dropped, {} ignored in 0.3 s", m.name, m.stats.received.load(std::sync::atomic::Ordering::Relaxed), m.stats.dropped.load(std::sync::atomic::Ordering::Relaxed), m.stats.ignored.load(std::sync::atomic::Ordering::Relaxed));
                }
                Err(e) => println!("  could not open port 0: {e}"),
            }
        }
        Err(e) => println!("MIDI input ports: {e}"),
    }

    // ---- open the default input
    let channels = if default.max_channels >= 2 { ChannelMap::Stereo { left: 0, right: 1 } } else { ChannelMap::Mono(0) };
    let mut opts = InputOptions::new(SR);
    opts.channels = channels;
    let latency = LatencyState::new(SR as f64);
    let mut stream = InputStream::open(&opts, latency.clone()).expect("open the default input");
    println!("opened: {:?}", stream.info);
    assert_eq!(stream.info.engine_rate, SR);

    // ---- record one second through the real recorder
    let dir = tempfile::tempdir().unwrap();
    let tempo = engine::TempoMap::constant(SR as f64, 120.0);
    let (mut ticks, reader) = stream.sync(256);
    let mut rec = Recorder::new(SR, stream.capture.take().unwrap(), reader, latency.clone());
    let plan = RecordPlan::from_frames(&tempo, 0, Some((0, SR as i64)), None, 0, dir.path(), "smoke").mono(channels.is_mono());
    rec.arm(plan);

    // the transport: 480 frames every 10 ms of wall time, from position 0
    let t0 = Instant::now();
    let mut events = vec![];
    let mut k = 0u64;
    let give_up = Duration::from_secs(20);
    while t0.elapsed() < give_up {
        let due = t0 + Duration::from_millis(10 * k);
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        ticks.tick_values(480 * (k as i64 + 1), true, 0, 480);
        k += 1;
        events.extend(rec.poll());
        if events.iter().any(|e| matches!(e, RecorderEvent::TakeFinished(_) | RecorderEvent::Failed(_))) {
            break;
        }
    }
    println!("ran {k} ticks in {:.2} s; events: {events:?}", t0.elapsed().as_secs_f64());

    let take = events
        .iter()
        .find_map(|e| match e {
            RecorderEvent::TakeFinished(t) => Some(t.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no take finished: {events:?}"));
    assert!(!events.iter().any(|e| matches!(e, RecorderEvent::Failed(_))), "{events:?}");

    // ---- the file
    let meta = std::fs::metadata(&take.path).expect("the take file exists");
    let (frames, rate) = read_take(&take.path).expect("read the take back");
    let peak = frames.iter().fold(0f32, |m, f| m.max(f[0].abs()).max(f[1].abs()));
    let rms = (frames.iter().map(|f| (f[0] as f64).powi(2)).sum::<f64>() / frames.len().max(1) as f64).sqrt() as f32;
    let received = stream.received.load(std::sync::atomic::Ordering::Relaxed);
    println!(
        "take: {} ({} bytes), {} frames at {} Hz, timeline start {}, latency {} frames, damaged {}, padded {}",
        take.path.display(),
        meta.len(),
        frames.len(),
        rate,
        take.timeline_start,
        take.latency_frames,
        take.damaged,
        take.padded_frames
    );
    println!("level: peak {:.1} dBFS, rms {:.1} dBFS", dbfs(peak), dbfs(rms));
    println!("input: {} callbacks, {} frames received, ring dropped {} frames", stream.stats.callbacks.load(std::sync::atomic::Ordering::Relaxed), received, stream.capture_ring.dropped.load(std::sync::atomic::Ordering::Relaxed));
    println!("latency settings: {:?}", latency.get());

    assert_eq!(rate, SR);
    assert_eq!(frames.len() as u64, take.frames);
    // one second, exact to a few input buffers
    assert!((take.frames as i64 - SR as i64).abs() <= 2400, "the take has {} frames, not about {SR}", take.frames);
    assert!(!take.damaged, "the input lost frames while recording");
    assert!(frames.iter().all(|f| f[0].is_finite() && f[1].is_finite()), "the take holds a sample that is not a number");
    assert!(received >= SR as u64, "the device produced {received} frames in {:.1} s", t0.elapsed().as_secs_f64());
    assert!(stream.stats.callbacks.load(std::sync::atomic::Ordering::Relaxed) > 0);
}

#[test]
#[ignore = "needs a sound input device; run it by hand"]
fn dictation_capture_collects_two_seconds_of_16k_mono_from_the_default_input() {
    let c = recording::dictate::Capture::start(None).expect("open the default input");
    std::thread::sleep(Duration::from_secs(2));
    let s = c.finish();
    let secs = recording::dictate::seconds(&s);
    println!("captured {} samples = {secs:.2} s, peak {:.4} ({:.1} dBFS)", s.len(), recording::dictate::peak(&s), dbfs(recording::dictate::peak(&s)));
    assert!((1.7..2.3).contains(&secs), "two seconds of sound, got {secs:.2} s");
}
