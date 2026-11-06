//! Builds a small song in code (drums from samples, a bass note clip into the sampler with an
//! automated filter and a sidechain ducker, a send to a delay return), plays 3 seconds of it on
//! the default sound output at -20 dBFS or lower, then renders it offline to a WAV file.
//!
//!     cargo run --release -p music-engine --example song -- [out.wav] [--no-play]
//!
//! The default WAV path is editor/target/engine/song.wav (build output, not committed).

use engine::{demo, Engine, EngineConfig, RenderOptions, RenderResult};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BPM: f64 = 124.0;
const BARS: i64 = 8;
const BLOCK: usize = 256;
/// The loudest the example may play, in dBFS.
const PLAY_PEAK_DB: f64 = -20.0;
const PLAY_SECONDS: f64 = 3.0;

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let play = !args.iter().any(|a| a == "--no-play");
    let out = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../target/engine/song.wav")));
    if play {
        play_some()?;
    }
    // offline: the whole song plus a 2 s tail, at 48 kHz
    let sr = 48000.0;
    let kit = demo::kit(sr);
    let spec = demo::small_song(sr, BLOCK, BPM, BARS, 0, false, &kit);
    let opts = RenderOptions::bars(&spec.tempo, 1, BARS, 0, 2.0);
    let r = engine::render(spec, &opts).map_err(|e| e.0)?;
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    RenderResult::write_wav(&out, &r.audio, r.sample_rate)?;
    println!(
        "rendered {:.2} s in {:.3} s ({:.0}x real time), {:.1} LUFS, {:.2} dBTP, latency {} frames",
        r.audio[0].len() as f64 / sr,
        r.seconds,
        r.speed(),
        r.lufs,
        r.true_peak_db,
        r.latency
    );
    println!("wrote {}", std::path::absolute(&out).unwrap_or(out.clone()).display());
    Ok(())
}

/// Plays the first PLAY_SECONDS of the song on the default output, with the master turned down
/// so the loudest sample is at PLAY_PEAK_DB or lower. No window opens.
fn play_some() -> Result<(), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let dev = host.default_output_device().ok_or("no sound output")?;
    let name = dev.name().unwrap_or_else(|_| "sound output".into());
    let def = dev.default_output_config().map_err(|e| format!("{name}: {e}"))?;
    let rate = def.sample_rate().0;
    let cfg = dev
        .supported_output_configs()
        .map_err(|e| format!("{name}: {e}"))?
        .filter(|c| c.sample_format() == cpal::SampleFormat::F32 && c.channels() >= 2 && c.min_sample_rate().0 <= rate && rate <= c.max_sample_rate().0)
        .min_by_key(|c| c.channels())
        .ok_or_else(|| format!("{name} has no float output at {rate} Hz"))?
        .with_sample_rate(cpal::SampleRate(rate))
        .config();
    let ch = cfg.channels as usize;
    let sr = rate as f64;
    let kit = demo::kit(sr);

    // the song's loudest point without the limiter sets how far down the master goes
    let mut loud = demo::small_song(sr, BLOCK, BPM, BARS, 0, false, &kit);
    loud.master.ceiling_dbtp = None;
    let probe = engine::render(loud, &RenderOptions::frames(0, (PLAY_SECONDS * sr) as i64)).map_err(|e| e.0)?;
    let trim = (PLAY_PEAK_DB - 1.0 - probe.true_peak_db).min(0.0) as f32;

    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: sr, block: BLOCK, threads: 0 });
    let mut spec = demo::small_song(sr, BLOCK, BPM, BARS, 0, false, &kit);
    spec.master.ceiling_dbtp = None;
    eng.submit(spec).map_err(|e| e.0)?;
    eng.set_master_gain(trim);
    let peak = Arc::new(AtomicU32::new(0));
    let peak_cb = peak.clone();
    // callbacks: count, frames, slowest (ns), the slowest one's index, how many ran past their
    // own length
    let stats: Arc<[AtomicU64; 5]> = Arc::new(Default::default());
    let st = stats.clone();
    let stream = dev
        .build_output_stream(
            &cfg,
            move |data: &mut [f32], _| {
                let t = Instant::now();
                audio.process_interleaved(data, ch);
                let ns = t.elapsed().as_nanos() as u64;
                let frames = (data.len() / ch) as u64;
                let k = st[0].fetch_add(1, Ordering::Relaxed);
                st[1].fetch_add(frames, Ordering::Relaxed);
                if ns > st[2].load(Ordering::Relaxed) {
                    st[2].store(ns, Ordering::Relaxed);
                    st[3].store(k, Ordering::Relaxed);
                }
                if ns as f64 > frames as f64 / sr * 1e9 {
                    st[4].fetch_add(1, Ordering::Relaxed);
                }
                let m = data.iter().fold(0f32, |m, v| m.max(v.abs()));
                peak_cb.fetch_max(m.to_bits(), Ordering::Relaxed);
            },
            |e| eprintln!("sound output: {e}"),
            None,
        )
        .map_err(|e| format!("{name}: {e}"))?;
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    eng.play();
    let t0 = Instant::now();
    while t0.elapsed().as_secs_f64() < PLAY_SECONDS {
        std::thread::sleep(Duration::from_millis(20));
        eng.poll();
    }
    // stop fades out over 5 ms; let it reach the device before closing the stream
    eng.stop();
    std::thread::sleep(Duration::from_millis(60));
    drop(stream);
    let shared = eng.shared.clone();
    let p = f32::from_bits(peak.load(Ordering::Relaxed));
    let pdb = 20.0 * (p.max(1e-12) as f64).log10();
    let s: Vec<u64> = stats.iter().map(|a| a.load(Ordering::Relaxed)).collect();
    println!("played {:.1} s on {name} at {rate} Hz, {ch} channels: peak {pdb:.1} dBFS (master {trim:.1} dB)", PLAY_SECONDS);
    println!(
        "{} callbacks, {} frames ({} per callback), slowest callback {:.0} us (number {}), {} over their own length; {} engine blocks, slowest {:.0} us",
        s[0],
        s[1],
        s[1] / s[0].max(1),
        s[2] as f64 / 1000.0,
        s[3],
        s[4],
        shared.blocks.load(Ordering::Relaxed),
        shared.max_ns.load(Ordering::Relaxed) as f64 / 1000.0
    );
    if pdb > PLAY_PEAK_DB + 0.01 {
        return Err(format!("playback peaked at {pdb:.2} dBFS, above {PLAY_PEAK_DB} dBFS"));
    }
    if p == 0.0 {
        return Err("playback was silent".into());
    }
    Ok(())
}
