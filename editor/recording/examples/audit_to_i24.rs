//! Audit: the recording writer's float to 24-bit rule
//! (`recording::writer::to_i24`), and a real take written as 24-bit from a +3 dBFS sine.
//!
//! cargo run -p music-recording --example audit_to_i24

use recording::writer::{to_i24, WavFormat, WriterCmd, WriterCore};

fn main() {
    for (name, v) in [
        ("1.0", 1.0f32),
        ("-1.0", -1.0),
        ("0.5", 0.5),
        ("0.5 LSB24", 0.5 / 8388607.0),
        ("0.49 LSB24", 0.49 / 8388607.0),
        ("-0.5 LSB24", -0.5 / 8388607.0),
        ("-0.51 LSB24", -0.51 / 8388607.0),
        ("1.4125 (+3 dBFS)", 1.4125),
        ("-1.4125", -1.4125),
        ("1e30", 1e30),
        ("+inf", f32::INFINITY),
        ("-inf", f32::NEG_INFINITY),
        ("NaN", f32::NAN),
    ] {
        println!("to_i24({name}) = {}", to_i24(v));
    }

    // a take: 1 s of a +3 dBFS 1 kHz sine, then 1 s at -60 dBFS
    let dir = std::env::temp_dir().join(format!("audit-rec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("take.wav");
    let mut core = WriterCore::new(48000);
    core.command(WriterCmd::Start { id: 1, path: p.clone(), index: 0, format: WavFormat::Int24, mono: false });
    let mut buf = vec![];
    for i in 0..96000 {
        let a = if i < 48000 { 1.4125f64 } else { 0.001 };
        let v = (a * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48000.0).sin()) as f32;
        buf.push(v);
        buf.push(v);
    }
    core.feed(&buf);
    core.command(WriterCmd::Stop { id: 1, index: 96000 });
    core.finish_all();
    println!("events: {:?}", core.take_events());
    let mut r = hound::WavReader::open(&p).unwrap();
    println!("file: {:?}", r.spec());
    let s: Vec<i32> = r.samples::<i32>().map(|v| v.unwrap()).collect();
    let l: Vec<i32> = s.iter().step_by(2).copied().collect();
    let hot = &l[..48000];
    let (mn, mx) = hot.iter().fold((i32::MAX, i32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    let jump = hot.windows(2).map(|w| (w[1] as i64 - w[0] as i64).abs()).max().unwrap();
    println!(
        "+3 dBFS second: min {mn} max {mx}, {:.1}% of samples at +-8388607, largest step {jump} (a wrap would be ~16777216)",
        100.0 * hot.iter().filter(|v| v.abs() == 8388607).count() as f64 / 48000.0
    );
    // -60 dBFS second against the input: the error in 24-bit LSB
    let mut e2 = 0f64;
    let mut emax = 0f64;
    let mut mean = 0f64;
    for i in 48000..96000 {
        let want = 0.001 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48000.0).sin();
        let e = l[i] as f64 - (want as f32) as f64 * 8388607.0;
        e2 += e * e;
        mean += e;
        emax = emax.max(e.abs());
    }
    println!("-60 dBFS second: error rms {:.3} LSB24, max {:.3} LSB24, mean {:+.4} LSB24 (rounding to nearest gives rms 0.289, max 0.5, mean 0)", (e2 / 48000.0).sqrt(), emax, mean / 48000.0);
    let _ = std::fs::remove_dir_all(&dir);
}
