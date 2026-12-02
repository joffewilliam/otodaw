//! Audit: the real export path (`RustRenderer::export`) on stems that hold
//! a 1 kHz sine at -90 dBFS, -60 dBFS and +3 dBFS. Reads the written files back and measures
//! harmonics, noise, DC, dither statistics, clamping.
//!
//! cargo run -p music-songrender --example audit_export_dither

use engine::clip::AudioData;
use music_model::export::{Dither, ExportOptions, ExportSpec, Format, NoCtl, Stems};
use music_model::seams::Renderer;
use music_model::song::Song;
use rustfft::{num_complex::Complex, FftPlanner};
use songrender::measure::{ChromaKey, KeySource};
use songrender::samples::{quantize, Built, SampleSource};
use songrender::seam::RustRenderer;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Src(HashMap<String, Arc<Built>>);

fn sine(amp: f64) -> Arc<Built> {
    let l: Vec<f32> = (0..48000).map(|i| (amp * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48000.0).sin()) as f32).collect();
    Arc::new(Built { data: Arc::new(AudioData::stereo(l.clone(), l)), slices: vec![] })
}

impl SampleSource for Src {
    fn get(&mut self, _: &Song, name: &str) -> Result<Arc<Built>, String> {
        self.0.get(name).cloned().ok_or_else(|| format!("no sample {name}"))
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(36.0))
    }
}
impl KeySource for Src {
    fn chroma_key(&mut self, _: &Song, _: &str) -> Result<ChromaKey, String> {
        Ok(ChromaKey { pc: Some(0), mode: "minor".into(), corr: 0.9 })
    }
}

const SONG: &str = r#"
[song]
name = "t"
genre = "riddim"
bpm = 120.0
key = "C minor"
bars = 4

[samples.s90]
from = "a.wav"
[samples.s60]
from = "b.wav"
[samples.hot]
from = "c.wav"

[[tracks]]
name = "t90"
[[tracks]]
name = "t60"
[[tracks]]
name = "hot"

[[clips]]
track = "t90"
bars = [1, 4]
sample = "s90"
loop = true
[[clips]]
track = "t60"
bars = [1, 4]
sample = "s60"
loop = true
[[clips]]
track = "hot"
bars = [1, 4]
sample = "hot"
loop = true
"#;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn renderer() -> RustRenderer {
    let mut m = HashMap::new();
    m.insert("s90".to_string(), sine(10f64.powf(-90.0 / 20.0)));
    m.insert("s60".to_string(), sine(10f64.powf(-60.0 / 20.0)));
    m.insert("hot".to_string(), sine(10f64.powf(3.0 / 20.0)));
    RustRenderer::new(&repo(), Box::new(Src(m)))
}

fn export(dir: &Path, format: Format, options: ExportOptions) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let spec = ExportSpec { name: "t".into(), format, first: 1, last: 4, stems: Stems::Tracks, dir: dir.to_path_buf(), options, loop_tail_s: None };
    renderer().export(&Song::loads(SONG, None).unwrap(), &spec, &mut NoCtl).unwrap_or_else(|e| panic!("{e}"));
}

/// Left and right of an integer WAV, as integers.
fn ints(f: &Path) -> (Vec<i32>, Vec<i32>, u32) {
    let mut r = hound::WavReader::open(f).unwrap();
    let sr = r.spec().sample_rate;
    let v: Vec<i32> = r.samples::<i32>().map(|v| v.unwrap()).collect();
    (v.iter().step_by(2).copied().collect(), v.iter().skip(1).step_by(2).copied().collect(), sr)
}

fn db(a: f64) -> f64 {
    20.0 * a.max(1e-300).log10()
}

/// 5 s from 1 s in, rectangular window: 1 kHz and its harmonics sit exactly on bins.
fn spectrum(x: &[i32], sr: u32, label: &str) {
    let n = 5 * sr as usize;
    let a = sr as usize;
    let fs = 32768.0;
    let mut buf: Vec<Complex<f64>> = x[a..a + n].iter().map(|v| Complex::new(*v as f64 / fs, 0.0)).collect();
    let dc = buf.iter().map(|c| c.re).sum::<f64>() / n as f64;
    FftPlanner::new().plan_fft_forward(n).process(&mut buf);
    // amplitude of a sine that gives this bin
    let amp = |k: usize| 2.0 * buf[k].norm() / n as f64;
    let bin = |hz: f64| (hz * n as f64 / sr as f64).round() as usize;
    let f0 = bin(1000.0);
    // noise: every bin but DC, the fundamental and harmonics 2..=20
    let harm: Vec<usize> = (2..=20).map(|h| bin(1000.0 * h as f64)).filter(|k| *k < n / 2).collect();
    let mut noise_p = 0.0; // power, both sides
    let mut cnt = 0usize;
    let mut bins: Vec<f64> = vec![];
    for k in 1..n / 2 {
        if k == f0 || harm.contains(&k) {
            continue;
        }
        let p = buf[k].norm_sqr();
        noise_p += 2.0 * p / (n as f64 * n as f64);
        cnt += 1;
        bins.push(amp(k));
    }
    let harm_p: f64 = harm.iter().map(|k| 2.0 * buf[*k].norm_sqr() / (n as f64 * n as f64)).sum();
    let noise_rms = noise_p.sqrt();
    let mean_bin_amp = (bins.iter().map(|b| b * b).sum::<f64>() / cnt as f64).sqrt();
    println!("{label}");
    println!("  fundamental 1 kHz: {:.2} dBFS   DC: {:+.3} LSB", db(amp(f0)), dc * fs);
    println!(
        "  noise (all bins but DC, 1 kHz, harmonics): {:.2} dB re full-scale sine rms ({:.2} dB re 1.0 rms) = {:.3} LSB rms",
        db(noise_rms * 2f64.sqrt()),
        db(noise_rms),
        noise_rms * fs
    );
    println!("  harmonics 2..20 summed: {:.2} dBFS (as sine peak); noise floor per bin (rms of bins): {:.2} dBFS", db((2.0 * harm_p).sqrt()), db(mean_bin_amp));
    let mut line = String::from("  harmonic level dBFS [dB over per-bin floor]:");
    for h in 2..=9usize {
        let k = bin(1000.0 * h as f64);
        line += &format!(" H{h} {:.1} [{:+.1}]", db(amp(k)), db(amp(k)) - db(mean_bin_amp));
    }
    println!("{line}");
    let worst = bins.iter().fold(0f64, |m, v| m.max(*v));
    println!("  largest non-harmonic bin: {:.1} dBFS [{:+.1} over floor; ~+11 is normal for the max of {} noise bins]", db(worst), db(worst) - db(mean_bin_amp), cnt);
}

/// Statistics of the silent tail (9 s to 11.5 s): the dither alone.
fn tail_stats(l: &[i32], r: &[i32], sr: u32, label: &str) {
    let (a, b) = (9 * sr as usize, (11.5 * sr as f64) as usize);
    let n = (b - a) as f64;
    let st = |x: &[i32]| {
        let m = x[a..b].iter().map(|v| *v as f64).sum::<f64>() / n;
        let v = x[a..b].iter().map(|v| (*v as f64 - m).powi(2)).sum::<f64>() / n;
        let (lo, hi) = x[a..b].iter().fold((i32::MAX, i32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        (m, v.sqrt(), lo, hi)
    };
    let (ml, sl, lol, hil) = st(l);
    let (mr, sr_, lor, hir) = st(r);
    let cov = l[a..b].iter().zip(&r[a..b]).map(|(x, y)| (*x as f64 - ml) * (*y as f64 - mr)).sum::<f64>() / n;
    let hist = |x: &[i32]| {
        let mut h = std::collections::BTreeMap::new();
        for v in &x[a..b] {
            *h.entry(*v).or_insert(0usize) += 1;
        }
        h.into_iter().map(|(k, c)| format!("{k}:{:.4}", c as f64 / n)).collect::<Vec<_>>().join(" ")
    };
    println!("{label}");
    println!("  L: mean {ml:+.4} LSB, rms {sl:.4} LSB ({:.2} dB re 1.0), range {lol}..{hil}; histogram {}", db(sl / 32768.0), hist(l));
    println!("  R: mean {mr:+.4} LSB, rms {sr_:.4} LSB, range {lor}..{hir}");
    println!("  L/R correlation: {:+.5}", if sl > 0.0 && sr_ > 0.0 { cov / (sl * sr_) } else { 0.0 });
    // whiteness: lag-1 autocorrelation
    let ac = l[a..b - 1].iter().zip(&l[a + 1..b]).map(|(x, y)| (*x as f64 - ml) * (*y as f64 - ml)).sum::<f64>() / n / (sl * sl).max(1e-30);
    println!("  L lag-1 autocorrelation: {ac:+.5}");
}

fn hot(f: &Path, bits: u32) {
    let (l, _r, sr) = ints(f);
    let top = (1i32 << (bits - 1)) - 1;
    let bot = -(1i32 << (bits - 1));
    let (a, b) = (sr as usize, 6 * sr as usize);
    let x = &l[a..b];
    let hi = x.iter().filter(|v| **v == top).count();
    let lo = x.iter().filter(|v| **v == bot).count();
    let (mn, mx) = x.iter().fold((i32::MAX, i32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    let jump = x.windows(2).map(|w| (w[1] as i64 - w[0] as i64).abs()).max().unwrap();
    // largest step of a +3 dBFS 1 kHz sine: 2 pi f / sr * A * 2^(bits-1)
    let want = 2.0 * std::f64::consts::PI * 1000.0 / sr as f64 * 1.4125 * (1u64 << (bits - 1)) as f64;
    println!(
        "  {}: {bits}-bit at {sr} Hz: min {mn} max {mx}; {:.1}% of samples at +max, {:.1}% at -max; largest step {jump} (unclipped sine: {:.0}; a wrap would be ~{})",
        f.file_name().unwrap().to_string_lossy(),
        100.0 * hi as f64 / x.len() as f64,
        100.0 * lo as f64 / x.len() as f64,
        want,
        1u64 << bits
    );
}

fn main() {
    let base = std::env::temp_dir().join(format!("audit-export-{}", std::process::id()));
    let d = |n: &str| base.join(n);

    println!("== float-to-integer rule (songrender::samples::quantize) ==");
    for (name, v) in [
        ("1.0", 1.0f32),
        ("-1.0", -1.0),
        ("0.5", 0.5),
        ("1 LSB16 (1/32768)", 1.0 / 32768.0),
        ("0.5 LSB16", 0.5 / 32768.0),
        ("0.99 LSB16", 0.99 / 32768.0),
        ("-0.01 LSB16", -0.01 / 32768.0),
        ("-0.5 LSB16", -0.5 / 32768.0),
        ("1.4125 (+3 dBFS)", 1.4125),
        ("-1.4125", -1.4125),
        ("2.5", 2.5),
        ("1e30", 1e30),
        ("+inf", f32::INFINITY),
        ("-inf", f32::NEG_INFINITY),
        ("NaN", f32::NAN),
    ] {
        println!("  quantize({name}) -> 16-bit {}, 24-bit {}", quantize(v, 16), quantize(v, 24));
    }

    // is the stem the sample untouched? float export of the stems
    println!("\n== float stems (is the stem the sample, gain 1?) ==");
    export(&d("f32"), Format::Wav32f, ExportOptions::default());
    for (t, amp_db) in [("t90", -90.0f64), ("t60", -60.0), ("hot", 3.0)] {
        let v: Vec<f32> = hound::WavReader::open(d("f32").join("t_stems").join(format!("{t}.wav"))).unwrap().samples::<f32>().map(|v| v.unwrap()).collect();
        let l: Vec<f32> = v.iter().step_by(2).copied().collect();
        let amp = 10f64.powf(amp_db / 20.0);
        let mut err = 0f64;
        for i in 48000..6 * 48000 {
            let want = (amp * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48000.0).sin()) as f32;
            err = err.max((l[i] - want).abs() as f64);
        }
        let pk = l[48000..6 * 48000].iter().fold(0f32, |m, v| m.max(v.abs()));
        let tail = l[9 * 48000..].iter().fold(0f32, |m, v| m.max(v.abs()));
        println!("  {t}: peak {:.3} dBFS (sample {amp_db} dBFS), max |stem - sample| {:.3e} ({:.1} dB), tail peak {tail:e}", db(pk as f64), err, db(err));
    }
    {
        let v: Vec<f32> = hound::WavReader::open(d("f32").join("t.wav")).unwrap().samples::<f32>().map(|v| v.unwrap()).collect();
        let pk = v.iter().fold(0f32, |m, v| m.max(v.abs()));
        println!("  mix (mastered, float): sample peak {:.3} dBFS, any non-finite: {}", db(pk as f64), v.iter().any(|x| !x.is_finite()));
    }

    for hz in [48000u32, 44100] {
        println!("\n==================== 16-bit WAV at {hz} Hz ====================");
        let on = d(&format!("on{hz}"));
        let on2 = d(&format!("on2_{hz}"));
        let off = d(&format!("off{hz}"));
        export(&on, Format::Wav16, ExportOptions { rate: Some(hz), ..Default::default() });
        export(&on2, Format::Wav16, ExportOptions { rate: Some(hz), dither: Some(Dither::Tpdf), ..Default::default() });
        export(&off, Format::Wav16, ExportOptions { rate: Some(hz), dither: Some(Dither::Off), ..Default::default() });
        for t in ["t90", "t60"] {
            let (l, _, sr) = ints(&off.join("t_stems").join(format!("{t}.wav")));
            spectrum(&l, sr, &format!("-- {t} stem, dither OFF, {hz} Hz"));
            let (l, r, sr) = ints(&on.join("t_stems").join(format!("{t}.wav")));
            spectrum(&l, sr, &format!("-- {t} stem, dither TPDF (default), {hz} Hz, left"));
            spectrum(&r, sr, &format!("-- {t} stem, dither TPDF (default), {hz} Hz, right"));
        }
        let (l, r, sr) = ints(&on.join("t_stems").join("t90.wav"));
        tail_stats(&l, &r, sr, "-- silent tail of the t90 stem, dither TPDF");
        let (l, r, sr) = ints(&off.join("t_stems").join("t90.wav"));
        tail_stats(&l, &r, sr, "-- silent tail of the t90 stem, dither OFF");
        // same every time?
        let same = |a: &Path, b: &Path| std::fs::read(a).unwrap() == std::fs::read(b).unwrap();
        println!("-- two dithered exports give the same bytes: mix {}, t90 stem {}", same(&on.join("t.wav"), &on2.join("t.wav")), same(&on.join("t_stems").join("t90.wav"), &on2.join("t_stems").join("t90.wav")));
        // the same dither in every stem?
        let (a, _, _) = ints(&on.join("t_stems").join("t90.wav"));
        let (b, _, _) = ints(&on.join("t_stems").join("t60.wav"));
        let (m, _, _) = ints(&on.join("t.wav"));
        let (s, e) = (9 * hz as usize, 11 * hz as usize);
        println!("-- silent tails equal sample for sample: t90 stem vs t60 stem: {}; t90 stem vs mix: {}", a[s..e] == b[s..e], a[s..e] == m[s..e]);
        println!("-- +3 dBFS stem, 16-bit:");
        hot(&on.join("t_stems").join("hot.wav"), 16);
        hot(&off.join("t_stems").join("hot.wav"), 16);
    }

    println!("\n==================== 24-bit WAV and FLAC ====================");
    export(&d("w24"), Format::Wav24, ExportOptions::default());
    hot(&d("w24").join("t_stems").join("hot.wav"), 24);
    {
        // 24-bit: the -90 dBFS tone, scaled so the figures are in 16-bit LSB units / dBFS as above
        let (l, r, sr) = ints(&d("w24").join("t_stems").join("t90.wav"));
        let l16: Vec<f64> = l.iter().map(|v| *v as f64 / 256.0).collect();
        let n = 5 * sr as usize;
        let mut buf: Vec<Complex<f64>> = l16[48000..48000 + n].iter().map(|v| Complex::new(v / 32768.0, 0.0)).collect();
        let dc = buf.iter().map(|c| c.re).sum::<f64>() / n as f64;
        FftPlanner::new().plan_fft_forward(n).process(&mut buf);
        let amp = |k: usize| 2.0 * buf[k].norm() / n as f64;
        let mut np = 0.0;
        for k in 1..n / 2 {
            if k != 5000 {
                np += 2.0 * buf[k].norm_sqr() / (n as f64 * n as f64);
            }
        }
        println!("  24-bit t90 stem (no dither): 1 kHz {:.2} dBFS, H3 {:.1} dBFS, H5 {:.1} dBFS, everything else {:.1} dB re 1.0 rms, DC {:+.3} LSB24", db(amp(5000)), db(amp(15000)), db(amp(25000)), db(np.sqrt()), dc * 8388608.0);
        let tail_l = l[9 * 48000..].iter().all(|v| *v == 0);
        let tail_r = r[9 * 48000..].iter().all(|v| *v == 0);
        println!("  24-bit silent tail is all zero: L {tail_l} R {tail_r}");
    }
    export(&d("flac"), Format::Flac, ExportOptions::default());
    {
        let mut fr = claxon::FlacReader::open(d("flac").join("t_stems").join("hot.flac")).unwrap();
        let info = fr.streaminfo();
        let v: Vec<i32> = fr.samples().map(|s| s.unwrap()).collect();
        let (wl, _, _) = ints(&d("w24").join("t_stems").join("hot.wav"));
        let fl: Vec<i32> = v.iter().step_by(2).copied().collect();
        let (mn, mx) = fl.iter().fold((i32::MAX, i32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
        println!("  FLAC hot stem: {} bits, min {mn} max {mx}; equal to the 24-bit WAV sample for sample: {}", info.bits_per_sample, fl == wl);
    }

    let _ = std::fs::remove_dir_all(&base);
}
