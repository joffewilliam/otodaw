//! Measures recordings of real percussion and keyboard instruments and the generated models of
//! the same notes, side by side: attack, modes (frequency, level, decay), spectral centroid over
//! time, share of energy outside the modes, and overall decay. The recordings are CC0 libraries
//! on the development machine, used as references only; nothing from them is shipped.
//!
//! Run from `editor/`:
//!   cargo run -p music-instruments --release --example measure_percussion_keys -- marimba
//!   ... -- all            every instrument
//!   ... -- file a.wav     measure any files
//!   ... -- reference      print the numbers the tests store (tests/generated_percussion_keys.rs)
//! The library folder comes from MUSIC_REFERENCE_DIR, else the tools folder (editor/test_support/tools.rs).

use instruments::generated::percussion_keys::measure::{measure, Measurement};
use instruments::generated::percussion_keys::reference::{cases, render_case};
use std::path::{Path, PathBuf};

#[path = "../../test_support/tools.rs"]
mod tools;

fn root() -> PathBuf {
    std::env::var_os("MUSIC_REFERENCE_DIR").map(PathBuf::from).unwrap_or_else(tools::tools_dir)
}

/// Mono samples (channels averaged) and the rate.
fn load(path: &Path) -> Result<(Vec<f32>, f64), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "flac" {
        let mut r = claxon::FlacReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let info = r.streaminfo();
        let ch = info.channels as usize;
        let scale = 1.0 / (1u64 << (info.bits_per_sample - 1)) as f32;
        let all: Vec<f32> = r.samples().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>().map_err(|e| e.to_string())?;
        Ok((all.chunks(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect(), info.sample_rate as f64))
    } else {
        let mut r = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let spec = r.spec();
        let ch = spec.channels as usize;
        let all: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>().map_err(|e| e.to_string())?,
            hound::SampleFormat::Int => {
                let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
                r.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>().map_err(|e| e.to_string())?
            }
        };
        Ok((all.chunks(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect(), spec.sample_rate as f64))
    }
}

fn summary(label: &str, m: &Measurement) {
    println!(
        "  {label:<9} peak {:>6.1} dB  attack {:>6.2} ms  centroid {:>5.0} {:>5.0} {:>5.0} {:>5.0} Hz  outside modes {:>4.2}  fall20 {:>5.2} s  fall40 {:>5.2} s",
        m.peak_db, m.attack_ms, m.centroid[0], m.centroid[1], m.centroid[2], m.centroid[3], m.noise, m.fall20, m.fall40
    );
}

/// One measurement in full: a line of numbers, then its modes by frequency.
fn print(label: &str, m: &Measurement, base: Option<f64>) {
    summary(label, m);
    let top = m.modes.first().map(|x| x.db).unwrap_or(0.0);
    let mut by_hz = m.modes.clone();
    by_hz.sort_by(|a, b| a.hz.partial_cmp(&b.hz).unwrap());
    for md in by_hz {
        let ratio = base.map(|b| format!("x{:>6.3}", md.hz / b)).unwrap_or_default();
        println!("      {:>8.1} Hz {ratio}  {:>6.1} dB  t60 {:>6.2} s", md.hz, md.db - top, md.t60);
    }
}

/// Recording and model side by side: each mode of the recording with the model's mode within a
/// third of a semitone (level against each side's strongest mode, decay time), then the model's
/// modes the recording lacks.
fn compare(rec: &Measurement, model: &Measurement, base: Option<f64>) {
    summary("recording", rec);
    summary("model", model);
    let top = |m: &Measurement| m.modes.first().map(|x| x.db).unwrap_or(0.0);
    let (rt, mt) = (top(rec), top(model));
    let mut by_hz = rec.modes.clone();
    by_hz.sort_by(|a, b| a.hz.partial_cmp(&b.hz).unwrap());
    for md in &by_hz {
        let ratio = base.map(|b| format!(" x{:<6.3}", md.hz / b)).unwrap_or_default();
        match model.mode_near(md.hz, 35.0) {
            Some(o) => println!("      {:>8.1} Hz{ratio} level {:>6.1} | {:>6.1} dB   t60 {:>6.2} | {:>6.2} s   model at {:>+5.1} cents", md.hz, md.db - rt, o.db - mt, md.t60, o.t60, 1200.0 * (o.hz / md.hz).log2()),
            None => println!("      {:>8.1} Hz{ratio} level {:>6.1} |      - dB   t60 {:>6.2} |      - s", md.hz, md.db - rt, md.t60),
        }
    }
    for o in &model.modes {
        if rec.mode_near(o.hz, 35.0).is_none() {
            println!("      {:>8.1} Hz model only: level {:>6.1} dB   t60 {:>6.2} s", o.hz, o.db - mt, o.t60);
        }
    }
}

fn run(instrument: &str, reference: bool) {
    for c in cases().iter().filter(|c| instrument == "all" || c.instrument == instrument) {
        let (n, min_hz, apart) = (c.max_modes, c.min_hz, c.apart);
        let base = c.pitched.then(|| instruments::util::key_hz(c.note as f64));
        println!("{} {} (key {}, velocity {})", c.instrument, c.label, c.note, c.velocity);
        let rec = match load(&root().join(&c.recording)) {
            Ok((x, sr)) => Some(measure(&x, sr, n, min_hz, apart)),
            Err(e) => {
                println!("  recording  missing: {e}");
                None
            }
        };
        let x = render_case(c, 48000.0);
        let m = measure(&x, 48000.0, n, min_hz, apart);
        match &rec {
            Some(r) => compare(r, &m, base),
            None => print("model", &m, base),
        }
        if reference {
            if let Some(r) = &rec {
                // levels against the strongest mode
                let top = r.modes.iter().map(|x| x.db).fold(f64::NEG_INFINITY, f64::max);
                let modes: Vec<String> = r.modes.iter().map(|md| format!("({:.1}, {:.1}, {:.2})", md.hz, md.db - top, md.t60)).collect();
                println!(
                    "  REF Stored {{ instrument: \"{}\", label: \"{}\", attack_ms: {:.2}, centroid: [{:.0}.0, {:.0}.0, {:.0}.0, {:.0}.0], noise: {:.3}, fall20: {:.2}, fall40: {:.2}, modes: &[{}] }},",
                    c.instrument,
                    c.label,
                    r.attack_ms,
                    r.centroid[0],
                    r.centroid[1],
                    r.centroid[2],
                    r.centroid[3],
                    r.noise,
                    r.fall20,
                    r.fall40,
                    modes.join(", ")
                );
            }
        }
    }
}

/// CPU use with 16 notes sounding at 48 kHz in 256-frame blocks, as a share of one core: the
/// fastest of five runs of four seconds of audio. The notes are struck again every half second
/// so they stay sounding; the drum kit has every piece hit in turn, eight hits a second.
fn cpu() {
    use engine::{Device, Event, ProcessCtx, Transport};
    use instruments::generated::percussion_keys as pk;
    let (sr, block) = (48000.0, 256usize);
    println!("CPU at 48 kHz, 256-frame blocks, 16 notes sounding, share of one core:");
    for name in pk::NAMES {
        let mut best = f64::INFINITY;
        for _ in 0..5 {
            let mut d = pk::make(name).unwrap();
            if name == "drawbar organ" {
                // every drawbar out, the speaker fast
                for p in d.params() {
                    if p.name.starts_with("Drawbar") {
                        d.set_param(p.id, 8.0);
                    }
                    if p.name == "Rotary speaker" {
                        d.set_param(p.id, 2.0);
                    }
                }
            }
            d.prepare(sr, block);
            let t = Transport { playing: true, frame: 0, sample_rate: sr, bpm: 120.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
            let z = vec![0f32; block];
            let (mut l, mut r) = (vec![0f32; block], vec![0f32; block]);
            let blocks = (4.0 * sr) as usize / block;
            let every = (0.5 * sr) as usize / block;
            let kit = [36u8, 38, 42, 45, 46, 49, 56, 38];
            let mut events: Vec<Vec<Event>> = vec![vec![]; blocks];
            for (b, ev) in events.iter_mut().enumerate() {
                if name == "drum kit" {
                    if b % (every / 4).max(1) == 0 {
                        let k = b / (every / 4).max(1);
                        ev.push(Event::NoteOn { offset: 0, key: kit[k % kit.len()], velocity: 0.9, channel: 0, id: k as u32 + 1 });
                    }
                } else if b % every == 0 && (name != "drawbar organ" || b == 0) {
                    for i in 0..16u8 {
                        ev.push(Event::NoteOn { offset: 0, key: 48 + i * 2, velocity: 0.9, channel: 0, id: i as u32 + 1 });
                    }
                }
            }
            let start = std::time::Instant::now();
            for ev in &events {
                d.process(ProcessCtx { frames: block, input: [&z, &z], output: [&mut l, &mut r], sidechain: None, events: ev, automation: &[], transport: &t });
                std::hint::black_box(&l);
            }
            best = best.min(start.elapsed().as_secs_f64() / (blocks * block) as f64 * sr);
        }
        println!("  {name:<22} {:>5.2} %   ({:.3} % a note)", best * 100.0, best * 100.0 / 16.0);
    }
}

/// The comparison as tables (Markdown): each number as recording / model.
fn report() {
    let mut last = "";
    for c in cases().iter() {
        let Ok((x, sr)) = load(&root().join(&c.recording)) else {
            println!("| {} | recording missing |", c.label);
            continue;
        };
        if c.instrument != last {
            last = c.instrument;
            println!("
### {}
", c.instrument);
            println!("| Note | Attack (ms) | Centroid 0-30 ms (Hz) | Centroid 50-150 ms (Hz) | Noise share | Fall 20 dB (s) | Fall 40 dB (s) | Strongest modes of the recording: Hz, level (dB), decay (s) |");
            println!("|---|---|---|---|---|---|---|---|");
        }
        let r = measure(&x, sr, c.max_modes, c.min_hz, c.apart);
        let y = render_case(c, 48000.0);
        let m = measure(&y, 48000.0, c.max_modes, c.min_hz, c.apart);
        let wide = measure(&y, 48000.0, c.max_modes + 10, c.min_hz, c.apart);
        let top_r = r.modes.iter().map(|x| x.db).fold(f64::NEG_INFINITY, f64::max);
        let top_m = wide.modes.iter().map(|x| x.db).fold(f64::NEG_INFINITY, f64::max);
        let modes: Vec<String> = r
            .modes
            .iter()
            .take(4)
            .map(|md| match wide.mode_near(md.hz, 60.0) {
                Some(f) => format!("{:.0}: {:.1} / {:.1}, {:.2} / {:.2}", md.hz, md.db - top_r, f.db - top_m, md.t60, f.t60),
                None => format!("{:.0}: {:.1} / none, {:.2} / none", md.hz, md.db - top_r, md.t60),
            })
            .collect();
        println!(
            "| {} | {:.2} / {:.2} | {:.0} / {:.0} | {:.0} / {:.0} | {:.2} / {:.2} | {:.2} / {:.2} | {:.2} / {:.2} | {} |",
            c.label,
            r.attack_ms,
            m.attack_ms,
            r.centroid[0],
            m.centroid[0],
            r.centroid[1],
            m.centroid[1],
            r.noise,
            m.noise,
            r.fall20,
            m.fall20,
            r.fall40,
            m.fall40,
            modes.join("; ")
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("cpu") => cpu(),
        Some("report") => report(),
        Some("file") => {
            // file <modes> <lowest Hz> <ratio apart> <paths>
            let (n, min_hz, apart): (usize, f64, f64) = (args[1].parse().unwrap(), args[2].parse().unwrap(), args[3].parse().unwrap());
            for f in &args[4..] {
                match load(Path::new(f)) {
                    Ok((x, sr)) => {
                        println!("{f} ({sr} Hz, {:.2} s)", x.len() as f64 / sr);
                        print("recording", &measure(&x, sr, n, min_hz, apart), None);
                    }
                    Err(e) => println!("{e}"),
                }
            }
        }
        Some("reference") => run(args.get(1).map(|s| s.as_str()).unwrap_or("all"), true),
        Some(name) => run(name, false),
        None => println!("name an instrument, `all`, `reference`, or `file <paths>`"),
    }
}
