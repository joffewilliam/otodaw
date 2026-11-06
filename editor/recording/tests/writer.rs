//! The take writer: WAV files, history, padding, gaps, late stops, and the ring and thread
//! under load.

use recording::ring::{frame_ring, Chunk};
use recording::writer::{read_take, to_i24, FinishedFile, WavFormat, WriterCmd, WriterCore, WriterEvent, WriterThread, HISTORY_S, LAG_S};
use std::path::Path;
use std::time::{Duration, Instant};

const RATE: u32 = 48000;

/// The value of input frame `i`: the left side tells the frame number, the right is its negative.
fn val(i: i64) -> f32 {
    (i % 2_000_000) as f32 * 1e-6
}

fn frames(from: i64, to: i64) -> Vec<f32> {
    (from..to).flat_map(|i| [val(i), -val(i)]).collect()
}

fn start(core: &mut WriterCore, id: u32, path: &Path, index: i64, format: WavFormat, mono: bool) {
    core.command(WriterCmd::Start { id, path: path.to_path_buf(), index, format, mono });
}

fn finished(core: &mut WriterCore) -> Vec<FinishedFile> {
    core.take_events()
        .into_iter()
        .filter_map(|e| match e {
            WriterEvent::Finished(f) => Some(f),
            WriterEvent::Failed { message, .. } => panic!("writer failed: {message}"),
        })
        .collect()
}

fn feed(core: &mut WriterCore, from: i64, to: i64) {
    // in odd pieces, as the callbacks deliver them
    let mut i = from;
    let mut k = 0usize;
    let sizes = [480, 512, 333, 1024, 64];
    while i < to {
        let n = (sizes[k % sizes.len()] as i64).min(to - i);
        core.feed(&frames(i, i + n));
        i += n;
        k += 1;
    }
}

#[test]
fn a_float_take_holds_the_input_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("f.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, 0, WavFormat::Float32, false);
    feed(&mut core, 0, 30000);
    core.command(WriterCmd::Stop { id: 1, index: 29000 });
    let f = finished(&mut core);
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].frames, f[0].damaged, f[0].padded_frames, f[0].cut_short), (29000, false, 0, false));
    let r = hound::WavReader::open(&p).unwrap();
    let s = r.spec();
    assert_eq!((s.channels, s.sample_rate, s.bits_per_sample, s.sample_format), (2, RATE, 32, hound::SampleFormat::Float));
    let (data, rate) = read_take(&p).unwrap();
    assert_eq!(rate, RATE);
    assert_eq!(data.len(), 29000);
    for (i, d) in data.iter().enumerate() {
        assert_eq!(*d, [val(i as i64), -val(i as i64)], "frame {i}");
    }
}

#[test]
fn a_24_bit_take_is_correct_to_the_last_bit_and_clips_at_full_scale() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("i.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, 0, WavFormat::Int24, false);
    // a few exact values, then values past full scale
    let probe = [0.0f32, 0.5, -0.5, 1.0, -1.0, 0.123456789, -0.987654321, 1.7, -3.0, 1.0e-7];
    let mut input = vec![];
    for v in probe {
        input.extend_from_slice(&[v, -v]);
    }
    core.feed(&input);
    core.command(WriterCmd::Stop { id: 1, index: probe.len() as i64 });
    assert_eq!(finished(&mut core).len(), 1);
    let r = hound::WavReader::open(&p).unwrap();
    let s = r.spec();
    assert_eq!((s.channels, s.bits_per_sample, s.sample_format), (2, 24, hound::SampleFormat::Int));
    let raw: Vec<i32> = hound::WavReader::open(&p).unwrap().samples::<i32>().map(|v| v.unwrap()).collect();
    assert_eq!(raw.len(), 2 * probe.len());
    for (k, v) in probe.iter().enumerate() {
        let want = to_i24(*v);
        assert_eq!(raw[2 * k], want, "left {k}");
        assert_eq!(raw[2 * k + 1], -want, "right {k}");
        assert!((-8388607..=8388607).contains(&raw[2 * k]));
    }
    // 1.0 and -1.0 are full scale; 1.7 and -3.0 clip to it
    assert_eq!((raw[6], raw[8]), (8388607, -8388607));
    assert_eq!((raw[14], raw[16]), (8388607, -8388607));
    // within half a step of the input
    let step = 1.0 / 8388607.0;
    for k in [1usize, 2, 5, 6] {
        let back = raw[2 * k] as f64 * step;
        assert!((back - probe[k] as f64).abs() <= 0.5 * step + 1e-12, "value {k}");
    }
    // and read_take scales it back
    let (data, _) = read_take(&p).unwrap();
    assert!((data[1][0] - 0.5).abs() < 1e-6);
}

#[test]
fn a_mono_take_has_one_channel() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("m.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, 100, WavFormat::Float32, true);
    feed(&mut core, 0, 5000);
    core.command(WriterCmd::Stop { id: 1, index: 4000 });
    assert_eq!(finished(&mut core)[0].frames, 3900);
    assert_eq!(hound::WavReader::open(&p).unwrap().spec().channels, 1);
    let (data, _) = read_take(&p).unwrap();
    assert_eq!(data.len(), 3900);
    assert_eq!(data[0], [val(100), val(100)]);
    assert_eq!(data[3899], [val(3999), val(3999)]);
}

#[test]
fn a_start_in_the_past_gets_its_first_frames_from_the_history() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("past.wav");
    let mut core = WriterCore::new(RATE);
    feed(&mut core, 0, 2 * RATE as i64);
    // one second behind the stream
    start(&mut core, 1, &p, RATE as i64, WavFormat::Float32, false);
    feed(&mut core, 2 * RATE as i64, 3 * RATE as i64);
    core.command(WriterCmd::Stop { id: 1, index: 2 * RATE as i64 + 1000 });
    let f = finished(&mut core);
    assert_eq!(f[0].frames, RATE as u64 + 1000);
    assert_eq!(f[0].padded_frames, 0);
    let (data, _) = read_take(&p).unwrap();
    for (k, d) in data.iter().enumerate() {
        assert_eq!(d[0], val(RATE as i64 + k as i64), "frame {k}");
    }
}

#[test]
fn frames_from_before_the_stream_or_the_history_are_silence_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    // before the stream began: a negative index
    let p = dir.path().join("neg.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, -500, WavFormat::Float32, false);
    feed(&mut core, 0, 10000);
    core.command(WriterCmd::Stop { id: 1, index: 3000 });
    let f = finished(&mut core);
    assert_eq!((f[0].frames, f[0].padded_frames), (3500, 500));
    let (data, _) = read_take(&p).unwrap();
    assert!(data[..500].iter().all(|d| *d == [0.0, 0.0]));
    assert_eq!(data[500], [val(0), -val(0)]);
    assert_eq!(data[501], [val(1), -val(1)]);
    // older than the history
    let q = dir.path().join("old.wav");
    let mut core = WriterCore::new(RATE);
    let hist = (HISTORY_S * RATE as f64) as i64;
    feed(&mut core, 0, 3 * hist);
    start(&mut core, 2, &q, hist, WavFormat::Float32, false);
    core.command(WriterCmd::Stop { id: 2, index: hist + 5000 });
    let f = finished(&mut core);
    assert_eq!(f[0].frames, 5000);
    // the stream is at 3 * hist; frames older than 2 * hist are gone
    assert_eq!(f[0].padded_frames, 5000);
    let (data, _) = read_take(&q).unwrap();
    assert!(data.iter().all(|d| *d == [0.0, 0.0]));
}

#[test]
fn a_take_with_no_end_stays_a_lag_behind_the_stream() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("lag.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, 0, WavFormat::Float32, false);
    feed(&mut core, 0, 2 * RATE as i64);
    assert_eq!(core.active_takes(), 1);
    // a stop that comes 0.2 s late still finds its end unwritten
    let end = 2 * RATE as i64 - (0.2 * RATE as f64) as i64;
    core.command(WriterCmd::Stop { id: 1, index: end });
    let f = finished(&mut core);
    assert_eq!(f[0].frames, end as u64);
    let (data, _) = read_take(&p).unwrap();
    assert_eq!(data.len() as i64, end);
    assert_eq!(data[end as usize - 1][0], val(end - 1));
    let _ = LAG_S;
}

#[test]
fn a_stop_that_comes_after_the_lag_still_cuts_the_file_at_the_stop() {
    let dir = tempfile::tempdir().unwrap();
    for (name, format) in [("late_f.wav", WavFormat::Float32), ("late_i.wav", WavFormat::Int24)] {
        let p = dir.path().join(name);
        let mut core = WriterCore::new(RATE);
        start(&mut core, 1, &p, 1000, format, false);
        feed(&mut core, 0, 4 * RATE as i64);
        // the writer was held up for three seconds: the file is already past the stop
        core.command(WriterCmd::Stop { id: 1, index: RATE as i64 });
        let f = finished(&mut core);
        assert_eq!(f[0].frames, RATE as u64 - 1000);
        let (data, _) = read_take(&p).unwrap();
        assert_eq!(data.len(), RATE as usize - 1000);
        let tol = if format == WavFormat::Float32 { 0.0 } else { 1e-6 };
        for k in [0usize, 1, 500, data.len() - 1] {
            assert!((data[k][0] - val(1000 + k as i64)).abs() <= tol, "{name} frame {k}");
        }
        assert!(!p.with_extension("wav.trim").exists());
    }
}

#[test]
fn a_gap_keeps_the_frames_after_it_at_their_place_and_marks_the_take() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("gap.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, 0, WavFormat::Float32, false);
    feed(&mut core, 0, 10000);
    core.gap(2000);
    feed(&mut core, 12000, 20000);
    core.command(WriterCmd::Stop { id: 1, index: 20000 });
    let f = finished(&mut core);
    assert!(f[0].damaged);
    assert_eq!(f[0].frames, 20000);
    let (data, _) = read_take(&p).unwrap();
    assert_eq!(data[9999][0], val(9999));
    assert!(data[10000..12000].iter().all(|d| *d == [0.0, 0.0]));
    assert_eq!(data[12000][0], val(12000));
    assert_eq!(data[19999][0], val(19999));
}

#[test]
fn a_gap_before_a_take_does_not_mark_it() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("clean.wav");
    let mut core = WriterCore::new(RATE);
    feed(&mut core, 0, 1000);
    core.gap(500);
    start(&mut core, 1, &p, 5000, WavFormat::Float32, false);
    feed(&mut core, 1500, 9000);
    core.command(WriterCmd::Stop { id: 1, index: 8000 });
    assert!(!finished(&mut core)[0].damaged);
}

#[test]
fn two_takes_at_once_each_get_their_own_file() {
    // the second pass of a loop recording starts while the first is still being closed
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.wav"), dir.path().join("b.wav"));
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &a, 0, WavFormat::Float32, false);
    feed(&mut core, 0, 20000);
    start(&mut core, 2, &b, 15000, WavFormat::Float32, false);
    feed(&mut core, 20000, 40000);
    core.command(WriterCmd::Stop { id: 1, index: 15000 });
    core.command(WriterCmd::Stop { id: 2, index: 30000 });
    let f = finished(&mut core);
    assert_eq!(f.len(), 2);
    let (da, _) = read_take(&a).unwrap();
    let (db, _) = read_take(&b).unwrap();
    assert_eq!((da.len(), db.len()), (15000, 15000));
    assert_eq!(da[14999][0], val(14999));
    assert_eq!(db[0][0], val(15000));
}

#[test]
fn finishing_the_writer_ends_open_takes_at_the_frames_it_has() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("cut.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, 0, WavFormat::Float32, false);
    feed(&mut core, 0, 30000);
    // a stop beyond what arrived
    core.command(WriterCmd::Stop { id: 1, index: 50000 });
    assert!(finished(&mut core).is_empty());
    core.finish_all();
    let f = finished(&mut core);
    assert_eq!(f[0].frames, 30000);
    assert!(f[0].cut_short);
}

#[test]
fn the_file_opens_while_it_is_still_recording() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("live.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, 0, WavFormat::Float32, false);
    // 3 seconds in: the header has been brought up to date at least once a second
    feed(&mut core, 0, 3 * RATE as i64 + 1000);
    assert_eq!(core.active_takes(), 1);
    let (data, _) = read_take(&p).expect("a recording in progress should open");
    assert!(data.len() as i64 >= RATE as i64, "only {} frames are readable", data.len());
    assert_eq!(data[100][0], val(100));
}

#[test]
fn a_folder_that_does_not_exist_is_made_and_one_that_cannot_be_made_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a").join("b").join("t.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, 0, WavFormat::Float32, false);
    feed(&mut core, 0, 1000);
    core.command(WriterCmd::Stop { id: 1, index: 1000 });
    assert_eq!(finished(&mut core).len(), 1);
    assert!(p.exists());
    // a file where the folder should be
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").unwrap();
    let bad = blocker.join("t.wav");
    start(&mut core, 2, &bad, 0, WavFormat::Float32, false);
    let ev = core.take_events();
    assert!(matches!(ev.as_slice(), [WriterEvent::Failed { id: 2, .. }]), "{ev:?}");
}

// ---------------------------------------------------------------------------------------------
// The ring and the thread under load

fn wait_for(mut done: impl FnMut() -> bool, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    done()
}

#[test]
fn the_thread_writes_a_long_take_through_the_ring_without_losing_a_frame() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("long.wav");
    let (mut prod, cons, stats) = frame_ring(RATE as usize / 2);
    let w = WriterThread::spawn(RATE, cons);
    w.send(WriterCmd::Start { id: 1, path: p.clone(), index: 0, format: WavFormat::Float32, mono: false });
    let total: i64 = 60 * RATE as i64;
    // the producer pushes a minute of audio at several hundred times real time, in the sizes
    // a device uses, and waits when the ring is full (a real device would not be that fast)
    let producer = std::thread::spawn(move || {
        let sizes = [64usize, 480, 512, 1024, 333, 2048];
        let (mut i, mut k) = (0i64, 0usize);
        while i < total {
            let n = (sizes[k % sizes.len()] as i64).min(total - i);
            while prod.free() < n as usize {
                std::thread::yield_now();
            }
            assert_eq!(prod.push(&frames(i, i + n)), n as usize);
            i += n;
            k += 1;
        }
        prod
    });
    let prod = producer.join().unwrap();
    drop(prod);
    assert_eq!(stats.dropped.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert!(wait_for(|| w.fed() == total, 20), "the writer fed {} of {}", w.fed(), total);
    w.send(WriterCmd::Stop { id: 1, index: total - 10000 });
    let f = wait_finished(&w);
    assert!(!f.damaged);
    assert_eq!(f.padded_frames, 0);
    assert_eq!(f.frames as i64, total - 10000);
    let (data, _) = read_take(&p).unwrap();
    // every frame, in order
    for (i, d) in data.iter().enumerate() {
        if d[0] != val(i as i64) || d[1] != -val(i as i64) {
            panic!("frame {i} is {:?}, expected {}", d, val(i as i64));
        }
    }
}

fn wait_finished(w: &WriterThread) -> FinishedFile {
    let mut got: Option<FinishedFile> = None;
    assert!(
        wait_for(
            || {
                while let Some(e) = w.try_event() {
                    match e {
                        WriterEvent::Finished(f) => got = Some(f),
                        WriterEvent::Failed { message, .. } => panic!("writer failed: {message}"),
                    }
                }
                got.is_some()
            },
            20
        ),
        "the take never finished"
    );
    got.unwrap()
}

#[test]
fn a_ring_that_overflows_marks_the_gap_and_the_take_keeps_its_alignment() {
    use std::sync::atomic::Ordering::Relaxed;
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("overrun.wav");
    // a small ring and a producer that never waits: the writer cannot keep up
    let (mut prod, cons, stats) = frame_ring(4096);
    let w = WriterThread::spawn(RATE, cons);
    w.send(WriterCmd::Start { id: 1, path: p.clone(), index: 0, format: WavFormat::Float32, mono: false });
    let total: i64 = 20 * RATE as i64;
    // the device clock: frame i is the device's frame i whether or not the ring took it
    let mut i = 0i64;
    while i < total {
        let n = 512.min(total - i);
        prod.push(&frames(i, i + n));
        i += n;
    }
    let dropped = stats.dropped.load(Relaxed);
    assert!(dropped > 0, "the test needs an overrun; the writer kept up with an unthrottled producer");
    // the writer drains what is in the ring
    assert!(wait_for(|| w.fed() as u64 + dropped >= total as u64 - 4096 || w.fed() as u64 == stats.pushed.load(Relaxed), 20));
    assert!(wait_for(|| w.fed() as u64 == stats.pushed.load(Relaxed), 20));
    // the stream goes on: the next frames announce the loss, and the writer's count reaches
    // the device's
    let more = 4096;
    assert_eq!(prod.push(&frames(total, total + more)), more as usize);
    assert_eq!(stats.dropped.load(Relaxed), dropped);
    assert_eq!(stats.unmarked_lost.load(Relaxed), 0);
    assert!(wait_for(|| w.fed() == total + more, 20), "fed {} of {}", w.fed(), total + more);
    w.send(WriterCmd::Stop { id: 1, index: total + more });
    let f = wait_finished(&w);
    assert!(f.damaged);
    assert_eq!(f.frames as i64, total + more);
    // every frame in the file is the device's frame at that place, or silence where it was lost
    let (data, _) = read_take(&p).unwrap();
    let mut silent = 0i64;
    for (i, d) in data.iter().enumerate() {
        if *d == [0.0, 0.0] && val(i as i64) != 0.0 {
            silent += 1;
        } else {
            assert_eq!(d[0], val(i as i64), "frame {i} is out of place");
        }
    }
    assert_eq!(silent, dropped as i64);
    // the last frames, after the loss, are in place
    assert_eq!(data[(total + more - 1) as usize][0], val(total + more - 1));
}

#[test]
fn a_loss_before_a_take_or_after_its_end_does_not_mark_it() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("after.wav");
    let mut core = WriterCore::new(RATE);
    start(&mut core, 1, &p, 0, WavFormat::Float32, false);
    feed(&mut core, 0, 20000);
    core.gap(3000);
    feed(&mut core, 23000, 30000);
    // the stop comes late, after the loss, for an end before it
    core.command(WriterCmd::Stop { id: 1, index: 15000 });
    let f = finished(&mut core);
    assert_eq!(f[0].frames, 15000);
    assert!(!f[0].damaged);
    // a take that starts after the loss was announced, but reaches back over it, is marked
    let q = dir.path().join("over.wav");
    start(&mut core, 2, &q, 19000, WavFormat::Float32, false);
    core.command(WriterCmd::Stop { id: 2, index: 25000 });
    let f = finished(&mut core);
    assert_eq!(f[0].frames, 6000);
    assert!(f[0].damaged);
}

#[test]
fn the_ring_hands_over_frames_and_gaps_in_order() {
    let (mut p, mut c, stats) = frame_ring(100);
    assert_eq!(p.push(&frames(0, 60)), 60);
    assert_eq!(p.push(&frames(60, 160)), 40);
    assert_eq!(stats.dropped.load(std::sync::atomic::Ordering::Relaxed), 60);
    let mut buf = vec![0f32; 2 * 1000];
    // the 100 that fit come first, as one run
    assert_eq!(c.read(&mut buf), Chunk::Frames(100));
    assert_eq!(buf[2 * 99], val(99));
    // the gap is announced with the frames after it
    assert_eq!(c.read(&mut buf), Chunk::Empty);
    assert_eq!(p.push(&frames(160, 170)), 10);
    assert_eq!(c.read(&mut buf), Chunk::Gap(60));
    assert_eq!(c.read(&mut buf), Chunk::Frames(10));
    assert_eq!(buf[0], val(160));
    assert_eq!(c.read(&mut buf), Chunk::Empty);
}
