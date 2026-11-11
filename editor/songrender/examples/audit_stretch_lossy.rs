//! Audit:
//! 1. `engine::stretch::stretch` (Signalsmith Stretch, 0.12 s blocks every 0.015 s; over 2x in
//!    passes of at most 2x): tone purity, level, high-frequency response, transient smear, tones
//!    pitched past Nyquist, lengths over 2x, and the time it takes.
//! 2. Peaks after a lossy encode, the encoders alone: a mix mastered to -1 dBTP, encoded as MP3
//!    and Ogg Vorbis, decoded again, sample peak and 4x true peak. The export lowers the level
//!    until its file decodes under the ceiling (`seam::export::write_mix`); this part shows how
//!    far over an encoder goes without that.
//!
//! cargo run -p music-songrender --example audit_stretch_lossy

use engine::clip::AudioData;
use engine::stretch::stretch;
use rustfft::{num_complex::Complex, FftPlanner};
use songrender::master::master_stage;
use songrender::resample::true_peak_db;

const N: usize = 65536;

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

fn db(a: f64) -> f64 {
    20.0 * a.max(1e-300).log10()
}

/// (power per bin, sum of window squared) of N frames from the middle of x, Kaiser 20.
fn power(x: &[f32]) -> (Vec<f64>, f64) {
    let a = (x.len() - N) / 2;
    let win: Vec<f64> = (0..N)
        .map(|i| {
            let r = 2.0 * i as f64 / (N as f64 - 1.0) - 1.0;
            i0(20.0 * (1.0 - r * r).max(0.0).sqrt()) / i0(20.0)
        })
        .collect();
    let w2: f64 = win.iter().map(|w| w * w).sum();
    let mut b: Vec<Complex<f64>> = x[a..a + N].iter().zip(&win).map(|(v, w)| Complex::new(*v as f64 * w, 0.0)).collect();
    FftPlanner::new().plan_fft_forward(N).process(&mut b);
    (b[..N / 2 + 1].iter().map(|c| c.norm_sqr()).collect(), w2)
}

fn sine(hz: f64, amp: f64, n: usize) -> AudioData {
    let v: Vec<f32> = (0..n).map(|i| (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / 48000.0).sin()) as f32).collect();
    AudioData::stereo(v.clone(), v)
}

/// A tone through the stretcher: level at the frequency it should have, and everything else.
fn tone(hz: f64, ratio: f64, semis: f64) {
    tone_with(&one_pass, hz, ratio, semis)
}

type St<'a> = &'a dyn Fn(&AudioData, f64, f64) -> std::sync::Arc<AudioData>;

fn one_pass(s: &AudioData, ratio: f64, semis: f64) -> std::sync::Arc<AudioData> {
    stretch(s, ratio, semis, 48000.0).unwrap()
}

fn tone_with(st: St, hz: f64, ratio: f64, semis: f64) {
    let s = sine(hz, 0.5, 4 * 48000);
    let y = st(&s, ratio, semis);
    let want = hz * 2f64.powf(semis / 12.0);
    let (p, w2) = power(y.left());
    let binhz = 48000.0 / N as f64;
    let amp_of = |lo: usize, hi: usize| (4.0 * p[lo..=hi.min(N / 2)].iter().sum::<f64>() / (N as f64 * w2)).sqrt();
    let total = amp_of(1, N / 2);
    if want >= 24000.0 {
        println!("  {hz} Hz, length x{ratio}, {semis:+} st -> would be {want:.0} Hz (over Nyquist): what comes out is {:.1} dB re the input tone", db(total / 0.5));
        return;
    }
    // the largest bin near the wanted frequency
    let k = (want / binhz).round() as usize;
    let pk = (k.saturating_sub(40)..=(k + 40).min(N / 2)).max_by(|a, b| p[*a].partial_cmp(&p[*b]).unwrap()).unwrap();
    // +-30 Hz around the tone counts as the tone
    let w = (30.0 / binhz).ceil() as usize;
    let fund = amp_of(pk.saturating_sub(w), pk + w);
    let rest = (total * total - fund * fund).max(0.0).sqrt();
    // narrow: +-10 bins (7 Hz), to see sidebands inside the +-30 Hz
    let narrow = amp_of(pk.saturating_sub(10), pk + 10);
    let side = (fund * fund - narrow * narrow).max(0.0).sqrt();
    println!(
        "  {hz} Hz, length x{ratio}, {semis:+} st: comes out at {:.1} Hz (wanted {want:.1}), level {:+.2} dB; everything more than 30 Hz away {:.1} dBc; sidebands 7 to 30 Hz away {:.1} dBc",
        pk as f64 * binhz,
        db(fund / 0.5),
        db(rest / fund),
        db(side / fund)
    );
}

/// One click through the stretcher: how far its energy spreads.
fn click(ratio: f64, semis: f64) {
    click_with(&one_pass, ratio, semis)
}

fn click_with(st: St, ratio: f64, semis: f64) {
    let n = 2 * 48000;
    let mut v = vec![0f32; n];
    let at = 48000usize;
    v[at] = 0.5;
    let y = st(&AudioData::stereo(v.clone(), v), ratio, semis);
    let x = y.left();
    let e: Vec<f64> = x.iter().map(|s| (*s as f64).powi(2)).collect();
    let tot: f64 = e.iter().sum();
    let pk = (0..x.len()).max_by(|a, b| x[*a].abs().partial_cmp(&x[*b].abs()).unwrap()).unwrap();
    let want = at as f64 * ratio;
    // the shortest span around the peak that holds 90% and 99% of the energy
    let span = |share: f64| {
        let (mut a, mut b, mut s) = (pk, pk, e[pk]);
        while s < share * tot {
            let la = if a > 0 { e[a - 1] } else { -1.0 };
            let lb = if b + 1 < e.len() { e[b + 1] } else { -1.0 };
            if la < 0.0 && lb < 0.0 {
                break;
            }
            // grow evenly to both sides
            if a > 0 {
                a -= 1;
                s += e[a];
            }
            if b + 1 < e.len() {
                b += 1;
                s += e[b];
            }
        }
        (b - a) as f64 / 48.0
    };
    let before: f64 = e[..pk.saturating_sub(48)].iter().sum();
    println!(
        "  click, length x{ratio}, {semis:+} st: peak at frame {pk} (wanted {want:.0}, off {:.2} ms), peak {:.1} dB re the click, energy {:+.1} dB; 90% of the energy within {:.1} ms, 99% within {:.1} ms; energy more than 1 ms before the peak {:.1} dB re total",
        (pk as f64 - want) / 48.0,
        db(x[pk].abs() as f64 / 0.5),
        10.0 * (tot / 0.25).log10(),
        span(0.90),
        span(0.99),
        10.0 * (before / tot).max(1e-30).log10()
    );
}

fn lcg(s: &mut u64) -> f32 {
    *s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((*s >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
}

fn peaks(name: &str, l: &[f32], r: &[f32]) {
    let sp = l.iter().chain(r).fold(0f32, |m, v| m.max(v.abs())) as f64;
    let over = l.iter().chain(r).filter(|v| v.abs() > 1.0).count();
    println!("  {name}: sample peak {:+.2} dBFS, true peak (4x) {:+.2} dBTP, samples over full scale: {over}", db(sp), true_peak_db([l, r]));
}

fn main() {
    println!("== time stretch and pitch shift (engine::stretch::stretch) ==");
    for (r, s) in [(1.5, 0.0), (0.75, 0.0), (2.5, 0.0), (1.0, 3.0), (1.0, -3.0), (1.0, 12.0), (1.0, -12.0), (1.02, 0.0)] {
        tone(1000.0, r, s);
    }
    println!("  -- high tones, length x1.5 (does the top of the band survive?)");
    for hz in [100.0, 5000.0, 10000.0, 15000.0, 18000.0, 20000.0, 22000.0] {
        tone(hz, 1.5, 0.0);
    }
    println!("  -- low tone");
    tone(50.0, 1.5, 0.0);
    println!("  -- tones pitched past Nyquist (alias or gone?)");
    tone(15000.0, 1.0, 12.0);
    tone(20000.0, 1.0, 5.0);
    println!("  -- transients");
    for (r, s) in [(1.5, 0.0), (0.75, 0.0), (2.5, 0.0), (1.0, 3.0), (1.02, 0.0)] {
        click(r, s);
    }

    println!("  -- over 2x");
    for ratio in [2.5, 3.0, 4.0] {
        for hz in [110.0, 1000.0, 5000.0] {
            tone(hz, ratio, 0.0);
        }
        click(ratio, 0.0);
    }
    println!("  -- time for 4 s of a tone (best of 7)");
    let s = sine(1000.0, 0.5, 4 * 48000);
    for (ratio, semis) in [(0.8, 0.0), (1.25, 0.0), (1.0, 3.0), (2.5, 0.0)] {
        let mut best = f64::INFINITY;
        for _ in 0..7 {
            let t = std::time::Instant::now();
            one_pass(&s, ratio, semis);
            best = best.min(t.elapsed().as_secs_f64());
        }
        println!("  x{ratio}, {semis:+} st: {:.0} ms", best * 1000.0);
    }

    println!("\n== peaks after a lossy encode ==");
    // a dense mix: noise bed, a bass tone, a loud burst every 0.4 s
    let n = 12 * 48000;
    let mut seed = 7u64;
    let mut l = vec![0f32; n];
    let mut r = vec![0f32; n];
    let (mut lp_l, mut lp_r) = (0f32, 0f32);
    for i in 0..n {
        let t = i as f64 / 48000.0;
        lp_l += 0.25 * (lcg(&mut seed) - lp_l);
        lp_r += 0.25 * (lcg(&mut seed) - lp_r);
        let bass = 0.4 * (2.0 * std::f64::consts::PI * 55.0 * t).sin() as f32;
        let ph = t % 0.4;
        let kick = (0.9 * (-ph * 18.0).exp() * (2.0 * std::f64::consts::PI * (50.0 + 120.0 * (-ph * 30.0).exp()) * ph).sin()) as f32;
        let sq = if (t * 440.0).fract() < 0.5 { 0.15 } else { -0.15 };
        let hat = if (t % 0.2) < 0.03 { 0.5 * lcg(&mut seed) } else { 0.0 };
        l[i] = 0.3 * lp_l + bass + kick + sq + hat;
        r[i] = 0.3 * lp_r + bass + kick - 0.5 * sq + hat;
    }
    for target in [-14.0f64, -9.0] {
        let (y, info) = master_stage([&l, &r], target);
        println!(" master to {target} LUFS: gain {} dB, limiter {} dB, clipper {} dB over on {}% of samples", info.gain_db, info.limiter_gr_db, info.clip_over_db, info.clipped_samples_pct);
        peaks("mastered, 48 kHz float", &y[0], &y[1]);
        for hz in [44100usize, 96000] {
            let rs = |x: &[f32]| -> Vec<f32> {
                let xd: Vec<f64> = x.iter().map(|v| *v as f64).collect();
                songrender::resample::resample_hq(&xd, 48000, hz).into_iter().map(|v| v as f32).collect()
            };
            let (a, b) = (rs(&y[0]), rs(&y[1]));
            // true_peak_db oversamples 4x whatever the rate is
            peaks(&format!("resampled to {hz} Hz (as the export does)"), &a, &b);
        }
        for kbps in [320u32, 192, 128] {
            let bytes = songrender::seam::mp3::encode(&y[0], &y[1], 48000, kbps).unwrap();
            let (ch, _) = songrender::edits::decode::mp3(&bytes).unwrap();
            peaks(&format!("MP3 {kbps} kbps, decoded (float)"), &ch[0], &ch[1]);
        }
        let bytes = songrender::seam::ogg::encode(&y[0], &y[1], 48000, &|| false).unwrap();
        let mut rd = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(bytes)).unwrap();
        let (mut a, mut b) = (vec![], vec![]);
        while let Some(p) = rd.read_dec_packet_generic::<Vec<Vec<f32>>>().unwrap() {
            a.extend_from_slice(&p[0]);
            b.extend_from_slice(&p[1]);
        }
        peaks("Ogg Vorbis q0.6, decoded (float)", &a, &b);
    }
}
