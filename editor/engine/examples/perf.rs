//! CPU per block for the performance graph: 30 tracks with 4 inserts each (a third audio clips, a
//! third a saw synth playing chords, a third the sampler; automated filters, sidechain duckers,
//! delays, gains), 3 groups, 2 delay returns and the master limiter, at 96 kHz in 256-frame
//! blocks. Runs the real-time path (AudioSide::process, one call per block) on a time-critical
//! thread, for each worker-thread count.
//!
//!     cargo run --release -p music-engine --example perf -- [seconds] [tracks] [inserts]

use engine::{demo, Engine, EngineConfig, RenderOptions};
use std::time::Instant;

const SR: f64 = 96000.0;
const BLOCK: usize = 256;

fn main() {
    let args: Vec<f64> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let seconds = args.first().copied().unwrap_or(20.0);
    let tracks = args.get(1).copied().unwrap_or(30.0) as usize;
    let inserts = args.get(2).copied().unwrap_or(4.0) as usize;
    let budget_us = BLOCK as f64 / SR * 1e6;
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let kit = demo::kit(SR);
    let bars = (seconds / (4.0 * 60.0 / 128.0)).ceil() as i64 + 1;
    let blocks = (seconds * SR / BLOCK as f64) as usize;
    println!("{tracks} tracks x {inserts} inserts, 3 groups, 2 returns, limiter; {SR} Hz, {BLOCK}-frame blocks ({budget_us:.0} us budget); {seconds} s = {blocks} blocks; {cores} logical cores");
    println!("{:>8} {:>9} {:>9} {:>9} {:>9} {:>10} {:>8}", "workers", "mean us", "median", "99%", "max", "% budget", "over");
    let mut first: Option<Vec<f32>> = None;
    for threads in [0usize, 1, 2, 3, 4, 6, 8] {
        if threads >= cores {
            continue;
        }
        let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads });
        eng.submit(demo::big(SR, BLOCK, tracks, inserts, bars, &kit)).unwrap();
        eng.play();
        let mut l = vec![0f32; BLOCK];
        let mut r = vec![0f32; BLOCK];
        let mut times = Vec::with_capacity(blocks);
        let mut out = Vec::with_capacity(blocks * BLOCK);
        let worker = std::thread::spawn(move || {
            engine::pool::raise_priority();
            // one second to warm up (first touches of buffers and caches), not counted
            for _ in 0..(SR as usize / BLOCK) {
                audio.process(&mut l, &mut r);
            }
            for _ in 0..blocks {
                let t = Instant::now();
                audio.process(&mut l, &mut r);
                times.push(t.elapsed().as_nanos() as f64 / 1000.0);
                out.extend_from_slice(&l);
            }
            (times, out)
        });
        let (mut times, out) = worker.join().unwrap();
        eng.poll();
        // every worker count must give the same output
        match &first {
            None => first = Some(out),
            Some(f) => assert!(f == &out, "output with {threads} workers differs from the single-thread output"),
        }
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        let over = times.iter().filter(|t| **t > budget_us).count();
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let q = |p: f64| times[((times.len() - 1) as f64 * p) as usize];
        println!("{threads:>8} {mean:>9.0} {:>9.0} {:>9.0} {:>9.0} {:>9.1}% {over:>8}", q(0.5), q(0.99), times[times.len() - 1], mean / budget_us * 100.0);
    }
    // offline render speed of the same graph
    for threads in [0usize, 4] {
        if threads >= cores {
            continue;
        }
        let mut o = RenderOptions::frames(0, (seconds * SR) as i64);
        o.threads = threads;
        let t = Instant::now();
        let r = engine::render(demo::big(SR, BLOCK, tracks, inserts, bars, &kit), &o).unwrap();
        println!("offline render, {threads} workers: {seconds} s in {:.2} s ({:.1}x real time, including loudness and true peak)", t.elapsed().as_secs_f64(), r.speed());
    }
}
