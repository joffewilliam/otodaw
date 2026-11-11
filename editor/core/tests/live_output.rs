//! The live player through the app's device output (`editor_core::output::Output`, which the
//! sound callback in src-tauri/src/audio.rs runs): the song, the preview, the gain, then the
//! conversion to the device's rate and channels, in callbacks of the sizes a device asks for.
//!
//! What a device gets must be the 48 kHz audio converted in one go: the callback sizes must not
//! change a sample. And the 48 kHz audio must be the offline render.
//!
//! The real-song test is ignored by default: it needs a song whose samples are on this PC.
//!
//!     LIVE_SONG=<song.toml> [LIVE_TOOLS=<tools folder>] LIVE_DUMP=<folder> cargo test -p music-editor-core --test live_output -- --ignored --nocapture
//!
//! It prints how long each callback took against its buffer's real time; run it with
//! `--profile dev` to see what the app gets under `tauri dev`.

mod common;
use common::live::*;
use editor_core::browser::preview;
use editor_core::output::Output;
use editor_core::resample::Resampler;
use std::time::Instant;

/// One device: rate, channels, and the frames per callback it asks for (cycled).
struct Device {
    rate: u32,
    ch: usize,
    sizes: &'static [usize],
}

const DEVICES: &[Device] = &[
    // shared-mode WASAPI at 96 kHz: 10 ms buffers, then odd and changing sizes
    Device { rate: 96000, ch: 2, sizes: &[960, 960, 480, 1024, 333, 1, 4096, 961] },
    Device { rate: 44100, ch: 2, sizes: &[441, 441, 448, 1024, 17, 882, 2205] },
    Device { rate: 48000, ch: 2, sizes: &[480, 480, 1024, 333, 7] },
    Device { rate: 44100, ch: 1, sizes: &[441, 1024, 333] },
    Device { rate: 96000, ch: 8, sizes: &[960, 480, 1023] },
    Device { rate: 48000, ch: 6, sizes: &[480, 4097, 99] },
];

struct Played {
    /// The device buffers, interleaved at the device's rate and channels.
    device: Vec<f32>,
    /// The 48 kHz stereo the converter pulled.
    tap: Vec<f32>,
    /// Seconds each callback took, and its buffer's real time.
    calls: Vec<(f64, f64)>,
}

/// Play `frames` device frames from the start of the song through `Output`, running the control
/// side every fourth callback (outside the timed part), as the app's control thread does.
fn play(rig: &mut Rig, d: &Device, frames: usize) -> Played {
    rig.player.set_loop(0, 0);
    // the play starts at the next frame the device pulls
    rig.align(1);
    rig.player.seek(0);
    rig.player.play();
    let (_previewer, mut pv) = preview::new(|_| {});
    let mut out = Output::new(d.rate, d.ch, 1.0);
    let mut device = vec![0f32; frames * d.ch];
    let mut tap = Vec::with_capacity(2 * (frames as u64 * 48000 / d.rate as u64) as usize + 8192);
    let mut calls = Vec::new();
    let (mut done, mut k) = (0, 0);
    while done < frames {
        let n = d.sizes[k % d.sizes.len()].min(frames - done);
        k += 1;
        let buf = &mut device[done * d.ch..(done + n) * d.ch];
        let port = &mut rig.port;
        let t0 = Instant::now();
        out.fill(buf, &mut |b: &mut [f32]| port.process(b), &mut pv, &mut |b: &[f32]| tap.extend_from_slice(b));
        calls.push((t0.elapsed().as_secs_f64(), n as f64 / d.rate as f64));
        done += n;
        if k % 4 == 0 {
            let _ = rig.player.tick();
        }
    }
    rig.player.stop();
    rig.fed += tap.len() / 2;
    Played { device, tap, calls }
}

/// The 48 kHz audio converted in one go, as stereo at the device's rate.
fn convert_whole(tap: &[f32], rate: u32, frames: usize) -> Vec<f32> {
    let mut out = vec![0f32; 2 * frames];
    if rate == 48000 {
        out.copy_from_slice(&tap[..2 * frames]);
        return out;
    }
    let mut rs = Resampler::new(48000, rate);
    let mut pos = 0;
    rs.process(&mut out, 2, |b: &mut [f32]| {
        b.copy_from_slice(&tap[pos..pos + b.len()]);
        pos += b.len();
    });
    out
}

/// The device buffers against the 48 kHz audio converted in one go: equal to the bit, with mono
/// the mean of left and right and channels past the second silent.
fn check_device(p: &Played, d: &Device, frames: usize) {
    let st = convert_whole(&p.tap, d.rate, frames);
    for i in 0..frames {
        let f = &p.device[i * d.ch..(i + 1) * d.ch];
        let (l, r) = (st[2 * i], st[2 * i + 1]);
        if d.ch == 1 {
            assert_eq!(f[0], 0.5 * (l + r), "{} Hz mono, frame {i}", d.rate);
        } else {
            assert!(f[0] == l && f[1] == r, "{} Hz x{}, frame {i}: {:?} vs {:?}", d.rate, d.ch, &f[..2], [l, r]);
            assert!(f[2..].iter().all(|v| *v == 0.0), "{} Hz x{}, frame {i}: {f:?}", d.rate, d.ch);
        }
    }
}

/// The time per callback against its buffer's real time.
fn timing(p: &Played, d: &Device) -> String {
    let worst = p.calls.iter().fold(0f64, |m, c| m.max(c.0 / c.1));
    let over = p.calls.iter().filter(|c| c.0 > c.1).count();
    let spent: f64 = p.calls.iter().map(|c| c.0).sum();
    let real: f64 = p.calls.iter().map(|c| c.1).sum();
    let longest = p.calls.iter().fold(0f64, |m, c| m.max(c.0));
    // underruns: a device that asks for each buffer as the one before starts playing, and runs
    // dry when a buffer isn't ready by the time the one before has played out
    let (mut due, mut end, mut dry) = (0f64, 0f64, 0);
    for c in &p.calls {
        end = end.max(due) + c.0;
        if end > due + c.1 {
            dry += 1;
            due = end;
        } else {
            due += c.1;
        }
    }
    format!(
        "{} Hz x{}: {} callbacks, {:.2}x real time on average, longest {:.2} ms, worst {:.0}% of its buffer, {over} over their buffer, {dry} underruns",
        d.rate,
        d.ch,
        p.calls.len(),
        real / spent,
        longest * 1e3,
        worst * 100.0
    )
}

fn device_frames(d: &Device, frames48: usize) -> usize {
    (frames48 as u64 * d.rate as u64 / 48000) as usize
}

#[test]
fn the_device_gets_the_song_converted_whatever_its_callback_sizes() {
    let text = song_text(3, "", -2.0);
    let mut rig = Rig::new("output", &text);
    rig.ready(1);
    let song = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    let lat = rig.latency();
    // 6 s each: kick, hat, reverb, the group's compressor and the lead in bar 3
    let frames48 = 6 * 48000 + lat;
    // one player for every device: each play starts from the top as the offline render does;
    // after the first, the reverb still rings at the play, so the play fades it out first
    for (k, d) in DEVICES.iter().enumerate() {
        let frames = device_frames(d, frames48);
        let p = play(&mut rig, d, frames);
        check_device(&p, d, frames);
        let wait = if k == 0 { 0 } else { PLAY_FADE };
        if wait > 0 {
            assert!(p.tap[..2 * wait].iter().any(|v| *v != 0.0), "{} Hz x{}: no tail to fade", d.rate, d.ch);
            assert_eq!(&p.tap[2 * (wait - 1)..2 * wait], &[0.0, 0.0], "{} Hz x{}: the tail fades to silence", d.rate, d.ch);
        }
        let (worst, first, n) = compare(&p.tap, lat + wait, &r.audio);
        assert!(n > 5 * 48000, "{n}");
        assert!(worst < 1e-4, "{} Hz x{}: the 48 kHz audio differs from offline by {worst:e} from frame {first:?}", d.rate, d.ch);
        assert!(rms(&p.device) > 0.01, "{} Hz x{}: silent", d.rate, d.ch);
    }
}

#[test]
#[ignore]
fn a_real_song_through_the_device_output() {
    let Ok(path) = std::env::var("LIVE_SONG") else { return };
    let text = std::fs::read_to_string(&path).unwrap();
    let mut rig = Rig::new("song_output", &text);
    rig.ready(1);
    let song = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    let lat = rig.latency();
    let frames48 = r.audio[0].len() + lat;
    let only: Option<Vec<u32>> = std::env::var("LIVE_RATES").ok().map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect());
    let dump = std::env::var("LIVE_DUMP").ok().map(std::path::PathBuf::from);
    if let Some(d) = &dump {
        std::fs::create_dir_all(d).unwrap();
        songrender::samples::write_wav(&d.join("offline_48000.wav"), [&r.audio[0], &r.audio[1]], 32).unwrap();
    }
    let mut failed = vec![];
    for d in DEVICES.iter().filter(|d| d.ch == 2 && only.as_ref().map_or(true, |o| o.contains(&d.rate))) {
        let frames = device_frames(d, frames48);
        let p = play(&mut rig, d, frames);
        println!("{}", timing(&p, d));
        check_device(&p, d, frames);
        let (worst, first, n) = compare(&p.tap, lat, &r.audio);
        println!("{} Hz: 48 kHz audio vs offline: {n} frames, largest difference {worst:e}, first at {first:?}", d.rate);
        if worst >= 1e-4 {
            failed.push(format!("{} Hz: differs from offline by {worst:e} from frame {first:?}", d.rate));
        }
        if let Some(dir) = &dump {
            // both from the first callback, so they line up to the sample at any rate (the
            // player's latency, silence, is at the start of both)
            let l: Vec<f32> = p.device.iter().step_by(2).copied().collect();
            let rr: Vec<f32> = p.device.iter().skip(1).step_by(2).copied().collect();
            write_rate(&dir.join(format!("device_{}.wav", d.rate)), &l, &rr, d.rate);
            let l: Vec<f32> = p.tap.iter().step_by(2).copied().collect();
            let rr: Vec<f32> = p.tap.iter().skip(1).step_by(2).copied().collect();
            songrender::samples::write_wav(&dir.join(format!("tap48_for_{}.wav", d.rate)), [&l, &rr], 32).unwrap();
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

/// A 32-bit float stereo WAV at `rate`.
fn write_rate(path: &std::path::Path, l: &[f32], r: &[f32], rate: u32) {
    let spec = hound::WavSpec { channels: 2, sample_rate: rate, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for (a, b) in l.iter().zip(r) {
        w.write_sample(*a).unwrap();
        w.write_sample(*b).unwrap();
    }
    w.finalize().unwrap();
}
