//! Audit: every sample-rate converter in the workspace, measured with stepped single tones. For
//! each input tone: the gain at the frequency it should come out at, and the largest other
//! component (image or alias), relative to the input tone. An argument (`poly`, `hq`, `stream`,
//! `hann`, `clip`) runs that part alone.
//!
//! - `songrender::resample::resample_poly`: the true-peak meter and sample edits
//! - `songrender::resample::resample_hq`: export sample rate, sample loading
//! - `engine::resample::Resampler`: live device output, browser preview, recording input
//! - `engine::clip::AudioData::resample_to`: pitched clips (`name^semis`)
//! - `songrender::master::bus_clip` with nothing clipping: what the 8x up/down does to every mix
//!
//! cargo run -p music-songrender --example audit_resamplers

use engine::clip::AudioData;
use engine::resample::Resampler;
use rustfft::{num_complex::Complex, FftPlanner};
use songrender::resample::resample_poly;

const N: usize = 32768;
const SKIP: usize = 6000;
const AMP: f64 = 0.5;

fn i0(x: f64) -> f64 {
    let (mut s, mut t) = (1.0, 1.0);
    let q = x * x / 4.0;
    for k in 1..500 {
        t *= q / (k as f64 * k as f64);
        s += t;
        if t < s * 1e-18 {
            break;
        }
    }
    s
}

struct Spec {
    win: Vec<f64>,
    wsum2: f64,
    fft: std::sync::Arc<dyn rustfft::Fft<f64>>,
}

impl Spec {
    fn new() -> Spec {
        // Kaiser beta 20: side lobes under -180 dB, main lobe about +-7 bins
        let beta = 20.0;
        let win: Vec<f64> = (0..N)
            .map(|i| {
                let r = 2.0 * i as f64 / (N as f64 - 1.0) - 1.0;
                i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0(beta)
            })
            .collect();
        let wsum2 = win.iter().map(|w| w * w).sum();
        Spec { win, wsum2, fft: FftPlanner::new().plan_fft_forward(N) }
    }

    /// Power per bin of N frames of y from SKIP.
    fn power(&self, y: &[f64]) -> Vec<f64> {
        let mut b: Vec<Complex<f64>> = y[SKIP..SKIP + N].iter().zip(&self.win).map(|(v, w)| Complex::new(v * w, 0.0)).collect();
        self.fft.process(&mut b);
        b[..N / 2 + 1].iter().map(|c| c.norm_sqr()).collect()
    }

    /// Amplitude of the sine whose main lobe is centred near bin k (sum over +-10 bins).
    fn amp(&self, p: &[f64], k: usize) -> f64 {
        let (a, b) = (k.saturating_sub(10), (k + 10).min(N / 2));
        let s: f64 = p[a..=b].iter().sum();
        (4.0 * s / (N as f64 * self.wsum2)).sqrt()
    }

    /// (gain at `expect` Hz or None, largest other component: (amplitude, Hz), largest other
    /// component under 20 kHz).
    fn tone(&self, y: &[f64], sr: f64, expect: Option<f64>) -> (Option<f64>, (f64, f64), (f64, f64)) {
        let p = self.power(y);
        let hz = sr / N as f64;
        let ek = expect.map(|f| (f / hz).round() as usize);
        let gain = ek.map(|k| self.amp(&p, k));
        let mut best = (0usize, 0f64);
        let mut best20 = (0usize, 0f64);
        for k in 12..N / 2 - 1 {
            if let Some(e) = ek {
                if k.abs_diff(e) <= 24 {
                    continue;
                }
            }
            if p[k] > best.1 {
                best = (k, p[k]);
            }
            if (k as f64) * hz <= 20000.0 && p[k] > best20.1 {
                best20 = (k, p[k]);
            }
        }
        (gain, (self.amp(&p, best.0), best.0 as f64 * hz), (self.amp(&p, best20.0), best20.0 as f64 * hz))
    }
}

fn db(a: f64) -> f64 {
    20.0 * a.max(1e-300).log10()
}

fn tone_in(f: f64, sr: f64, n: usize) -> Vec<f64> {
    (0..n).map(|i| AMP * (2.0 * std::f64::consts::PI * f * i as f64 / sr).sin()).collect()
}

type Conv<'a> = &'a dyn Fn(&[f64], u32, u32) -> Vec<f64>;

fn poly(x: &[f64], from: u32, to: u32) -> Vec<f64> {
    // as export and load_audio call it: f32 in, f64 work, f32 out
    let xd: Vec<f64> = x.iter().map(|v| *v as f32 as f64).collect();
    resample_poly(&xd, to as usize, from as usize).into_iter().map(|v| v as f32 as f64).collect()
}

fn hq(x: &[f64], from: u32, to: u32) -> Vec<f64> {
    let xd: Vec<f64> = x.iter().map(|v| *v as f32 as f64).collect();
    songrender::resample::resample_hq(&xd, from as usize, to as usize).into_iter().map(|v| v as f32 as f64).collect()
}

fn stream(x: &[f64], from: u32, to: u32) -> Vec<f64> {
    let mut rs = Resampler::new(from, to);
    let n_out = (x.len() as f64 * to as f64 / from as f64) as usize - 2000;
    let mut out = vec![0f32; 2 * n_out];
    let mut i = 0usize;
    let mut pull = |buf: &mut [f32]| {
        for fr in buf.chunks_exact_mut(2) {
            let v = if i < x.len() { x[i] as f32 } else { 0.0 };
            fr[0] = v;
            fr[1] = v;
            i += 1;
        }
    };
    for c in out.chunks_mut(2 * 480) {
        rs.process(c, 2, &mut pull);
    }
    out.iter().step_by(2).map(|v| *v as f64).collect()
}

fn hann(x: &[f64], from: u32, to: u32) -> Vec<f64> {
    let d = AudioData::mono(x.iter().map(|v| *v as f32).collect());
    d.resample_to(from, to).left().iter().map(|v| *v as f64).collect()
}

fn sweep(sp: &Spec, name: &str, conv: Conv, from: u32, to: u32) {
    let (fi, fo) = (from as f64, to as f64);
    let n_in = ((N + 2 * SKIP + 4000) as f64 * fi / fo) as usize + 4000;
    let ny_out = fo / 2.0;
    let ny_low = fi.min(fo) / 2.0;
    // 100 Hz steps over the whole input band, 20 Hz steps around the lower Nyquist. Offset by
    // 7 Hz so no tone sits on a simple fraction of either rate.
    let mut fs: Vec<f64> = vec![];
    let mut f = 107.0;
    while f < fi / 2.0 - 50.0 {
        fs.push(f);
        f += 100.0;
    }
    let mut f = 0.80 * ny_low + 3.0;
    while f < (1.12 * ny_low).min(fi / 2.0 - 50.0) {
        fs.push(f);
        f += 20.0;
    }
    fs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut resp: Vec<(f64, f64)> = vec![]; // (Hz, gain dB) of tones that fit the output
    let mut worst = (-999.0, 0.0, 0.0); // dB re tone, tone Hz, spur Hz
    let mut worst20 = (-999.0, 0.0, 0.0); // spur lands at or under 20 kHz
    let mut worst_inband = (-999.0, 0.0, 0.0); // input tone at or under 20 kHz
    let mut worst_audible = (-999.0, 0.0, 0.0); // input tone <= 20 kHz AND spur <= 20 kHz
    let mut stop_leak = (-999.0, 0.0, 0.0); // input tone over the output Nyquist: what is left, anywhere
    for &f in &fs {
        let x = tone_in(f, fi, n_in);
        let y = conv(&x, from, to);
        assert!(y.len() >= SKIP + N, "{name} {from}->{to}: {} frames out", y.len());
        let fits = f < ny_out - 60.0;
        let (g, (sa, sf), (sa20, sf20)) = sp.tone(&y, fo, fits.then_some(f));
        if let Some(g) = g {
            resp.push((f, db(g / AMP)));
        }
        let s = db(sa / AMP);
        let s20 = db(sa20 / AMP);
        // tones within 60 Hz of the output Nyquist are left out of the image/alias figures: the
        // tone and its alias can't be told apart there
        if (f - ny_out).abs() < 60.0 {
            continue;
        }
        if s > worst.0 {
            worst = (s, f, sf);
        }
        if s20 > worst20.0 {
            worst20 = (s20, f, sf20);
        }
        if f <= 20000.0 && s > worst_inband.0 {
            worst_inband = (s, f, sf);
        }
        if f <= 20000.0 && s20 > worst_audible.0 {
            worst_audible = (s20, f, sf20);
        }
        if !fits && s > stop_leak.0 {
            stop_leak = (s, f, sf);
        }
    }
    // pass-band edges: first frequency where the gain falls under -0.1 and -3 dB (interpolated)
    let edge = |lim: f64| -> String {
        for w in resp.windows(2) {
            if w[0].1 >= lim && w[1].1 < lim {
                let t = (w[0].1 - lim) / (w[0].1 - w[1].1);
                return format!("{:.0} Hz", w[0].0 + t * (w[1].0 - w[0].0));
            }
        }
        format!("above {:.0} Hz (last tone measured)", resp.last().map(|r| r.0).unwrap_or(0.0))
    };
    let ripple = resp.iter().filter(|r| r.0 <= 20000.0_f64.min(0.8 * ny_low)).fold((0f64, 0f64), |(lo, hi), r| (lo.min(r.1), hi.max(r.1)));
    let at = |hz: f64| resp.iter().min_by(|a, b| (a.0 - hz).abs().partial_cmp(&(b.0 - hz).abs()).unwrap()).map(|r| format!("{:+.3} dB at {:.0} Hz", r.1, r.0)).unwrap_or_default();
    println!("\n{name}  {from} -> {to}");
    println!("  pass band: ripple {:+.4}/{:+.4} dB up to {:.0} Hz; {}; {}; {}", ripple.1, ripple.0, 20000.0_f64.min(0.8 * ny_low), at(16000.0), at(18000.0), at(20000.0));
    println!("  -0.1 dB edge: {}   -3 dB edge: {}", edge(-0.1), edge(-3.0));
    let p = |l: &str, w: (f64, f64, f64)| println!("  {l}: {:.1} dB (tone {:.0} Hz -> component at {:.0} Hz)", w.0, w.1, w.2);
    p("worst image/alias, any tone, anywhere      ", worst);
    p("worst that lands at or under 20 kHz        ", worst20);
    p("worst for a tone at or under 20 kHz        ", worst_inband);
    p("worst: tone <= 20 kHz and lands <= 20 kHz  ", worst_audible);
    if to < from {
        p("worst left of a tone over the new Nyquist  ", stop_leak);
    }
}

fn main() {
    let sp = Spec::new();
    let pairs = [(96000u32, 48000u32), (88200, 48000), (44100, 48000), (48000, 44100), (48000, 88200), (48000, 96000)];
    let only: Option<String> = std::env::args().nth(1);
    let want = |n: &str| only.as_deref().map(|o| n.contains(o)).unwrap_or(true);
    if want("poly") {
        println!("################ songrender::resample::resample_poly (the true-peak meter, sample edits; export and sample loading before the fix)");
        for (a, b) in pairs {
            sweep(&sp, "resample_poly", &poly, a, b);
        }
    }
    if want("hq") {
        println!("\n################ songrender::resample::resample_hq (export rate, sample loading)");
        for (a, b) in pairs {
            sweep(&sp, "resample_hq", &hq, a, b);
        }
    }
    if want("stream") {
        println!("\n################ engine::resample::Resampler (device output, preview, recording input)");
        for (a, b) in pairs {
            sweep(&sp, "Resampler", &stream, a, b);
        }
    }
    if want("hann") {
        println!("\n################ engine::clip::AudioData::resample_to (pitched clips)");
        // +7 semitones (speed 1.4983), -5 semitones (0.7492), +12, -12, and the plain rates
        for (a, b) in [(71919u32, 48000u32), (35959, 48000), (96000, 48000), (24000, 48000), (44100, 48000)] {
            sweep(&sp, "resample_to", &hann, a, b);
        }
    }
    if want("clip") {
        println!("\n################ songrender::master::bus_clip, threshold +20 dBFS (nothing clips): the 8x up and down alone");
        let lin = |x: &[f64], _: u32, _: u32| -> Vec<f64> {
            let xf: Vec<f32> = x.iter().map(|v| *v as f32).collect();
            let y = songrender::master::bus_clip([&xf, &xf], 20.0);
            y[0].iter().map(|v| *v as f64).collect()
        };
        sweep(&sp, "bus_clip (linear)", &lin, 48000, 48000);

        println!("\n################ bus_clip clipping a full-scale sine 3 dB over its threshold: harmonics and aliases");
        for f0 in [997.0f64, 5100.0, 9100.0] {
            let n = N + 2 * SKIP + 2000;
            let xf: Vec<f32> = (0..n).map(|i| (2.0 * std::f64::consts::PI * f0 * i as f64 / 48000.0).sin() as f32).collect();
            let y = songrender::master::bus_clip([&xf, &xf], -3.0);
            let yd: Vec<f64> = y[0].iter().map(|v| *v as f64).collect();
            let p = sp.power(&yd);
            let hz = 48000.0 / N as f64;
            let k0 = (f0 / hz).round() as usize;
            let fund = sp.amp(&p, k0);
            // harmonic bins (true harmonics under Nyquist)
            let harm: Vec<usize> = (1..).map(|h| f0 * h as f64).take_while(|f| *f < 24000.0).map(|f| (f / hz).round() as usize).collect();
            let mut worst = (0usize, 0f64);
            let mut worst_h = (0usize, 0f64);
            for k in 12..N / 2 - 1 {
                let is_h = harm.iter().any(|h| k.abs_diff(*h) <= 24);
                if is_h {
                    if k.abs_diff(k0) > 24 && p[k] > worst_h.1 {
                        worst_h = (k, p[k]);
                    }
                } else if p[k] > worst.1 {
                    worst = (k, p[k]);
                }
            }
            let pk = yd[SKIP..SKIP + N].iter().fold(0f64, |m, v| m.max(v.abs()));
            println!(
                "  {f0} Hz: fundamental {:.2} dBFS, output sample peak {:.2} dBFS (threshold -3.00); largest true harmonic {:.1} dBc at {:.0} Hz; largest alias (not a harmonic) {:.1} dBc at {:.0} Hz",
                db(fund),
                db(pk),
                db(sp.amp(&p, worst_h.0) / fund),
                worst_h.0 as f64 * hz,
                db(sp.amp(&p, worst.0) / fund),
                worst.0 as f64 * hz
            );
        }
    }
}
