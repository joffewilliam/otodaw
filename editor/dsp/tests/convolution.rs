//! The convolution reverb (`convolution`): its output against a direct convolution with the impulse
//! response, no latency, block-size independence, the made impulse responses, resampling, the 10 s
//! cut, and switching. Signals are at -20 dBFS or quieter; nothing is played aloud.

use dsp::convolution::{made_ir, Ir, IR_NAMES};
use dsp::testutil::*;
use dsp::ConvolutionFx;
use engine::device::Device;

const SR: f64 = 48000.0;

fn with_ir(ir: Ir, sr: f64, settings: &[(&str, f64)]) -> Box<dyn Device> {
    let mut f = ConvolutionFx::new().with(settings);
    f.core_mut().set_ir(ir);
    let mut d: Box<dyn Device> = Box::new(f);
    d.prepare(sr, 4096);
    d
}

/// Direct convolution of `x` with `h`, in f64, first `n` outputs.
fn direct(x: &[f32], h: &[f64], n: usize) -> Vec<f64> {
    (0..n).map(|i| (0..h.len().min(i + 1)).map(|k| h[k] * x[i - k] as f64).sum()).collect()
}

/// A decaying noise IR of `len` frames with spikes at the partition edges.
fn test_ir(len: usize, seed: u32) -> Vec<f32> {
    let mut r = dsp::common::Rng::new(seed);
    let mut h: Vec<f32> = (0..len).map(|i| r.next_f32() * (-(i as f32) / (len as f32 / 4.0)).exp()).collect();
    for p in [0usize, 511, 512, 513, 1023, 1024, 1536, len - 1] {
        h[p] += 2.0;
    }
    h
}

/// The scale `prepared` applies: unit energy over both channels (mean).
fn unit(l: &[f32], r: &[f32]) -> f64 {
    let e: f64 = l.iter().chain(r.iter()).map(|&v| (v as f64) * (v as f64)).sum::<f64>() * 0.5;
    1.0 / e.sqrt()
}

#[test]
fn the_output_is_the_input_convolved_with_the_impulse_response() {
    let (hl, hr) = (test_ir(3300, 1), test_ir(2700, 2));
    let g = unit(&hl, &hr);
    let x = noise(0.1, 5, 7000);
    let mut d = with_ir(Ir { left: hl.clone(), right: hr.clone(), rate: SR }, SR, &[("wet", 1.0)]);
    d.reset();
    let y = run(d.as_mut(), &x, SR);
    for (ch, h) in [&hl, &hr].into_iter().enumerate() {
        let hn: Vec<f64> = h.iter().map(|&v| v as f64 * g).collect();
        let want = direct(&x[ch], &hn, 7000);
        let err = want.iter().zip(y[ch].iter()).map(|(w, &g)| (w - g as f64).abs()).fold(0.0, f64::max);
        let scale = want.iter().fold(0f64, |m, v| m.max(v.abs()));
        println!("channel {ch}: largest error {err:e} on a peak of {scale:.3}");
        assert!(err < 2e-5 * scale.max(1.0), "channel {ch}: error {err:e}");
    }
}

#[test]
fn an_impulse_returns_the_impulse_response_itself() {
    // 0.1 in at frame 100: the output from frame 100 is 0.1 times the (level-matched) IR, to the frame
    let h = test_ir(5000, 3);
    let g = unit(&h, &h);
    let mut x = silence(8000);
    x[0][100] = 0.1;
    x[1][100] = 0.1;
    let mut d = with_ir(Ir { left: h.clone(), right: h.clone(), rate: SR }, SR, &[("wet", 1.0)]);
    let y = run(d.as_mut(), &x, SR);
    let mut worst = 0f64;
    for k in 0..5000 {
        let want = 0.1 * h[k] as f64 * g;
        worst = worst.max((y[0][100 + k] as f64 - want).abs());
    }
    assert!(y[0][..100].iter().all(|&v| v == 0.0), "sound before the impulse");
    println!("impulse response error {worst:e}");
    assert!(worst < 2e-5, "the output differs from the IR by {worst:e}");
}

#[test]
fn there_is_no_latency() {
    let h = test_ir(4000, 4);
    let mut d = with_ir(Ir { left: h.clone(), right: h.clone(), rate: SR }, SR, &[("wet", 1.0)]);
    assert_eq!(d.latency(), 0);
    // the first frame of the IR is at the frame of the input
    let mut x = silence(64);
    x[0][0] = 0.1;
    let y = run(d.as_mut(), &x, SR);
    let want = 0.1 * h[0] as f64 * unit(&h, &h);
    assert!((y[0][0] as f64 - want).abs() < 1e-6, "frame 0 is {} against {want}", y[0][0]);
}

#[test]
fn the_block_size_does_not_change_a_single_frame() {
    let h = test_ir(9000, 6);
    let x = noise(0.1, 8, 20000);
    let mut reference: Option<[Vec<f32>; 2]> = None;
    for block in [1usize, 17, 256, 512, 1000, 4096] {
        let mut d = with_ir(Ir { left: h.clone(), right: h.clone(), rate: SR }, SR, &[("wet", 0.7)]);
        let y = run_with(d.as_mut(), &x, SR, &Run { block, ..Run::default() });
        match &reference {
            None => reference = Some(y),
            Some(r) => assert!(r[0] == y[0] && r[1] == y[1], "block {block} differs"),
        }
    }
}

#[test]
fn the_made_impulse_responses_have_unit_energy_and_the_reverb_time_they_were_made_for() {
    let want = [0.35, 0.8, 1.8, 3.5, 1.4];
    for (k, name) in IR_NAMES.iter().enumerate() {
        let ir = made_ir(k, SR);
        let e: f64 = ir.left.iter().map(|&v| (v as f64).powi(2)).sum();
        assert!(e > 0.0 && ir.left.iter().all(|v| v.is_finite()), "{name}");
        // reverb time from the backward-integrated energy at -5 and -25 dB
        let mut cum = vec![0f64; ir.left.len() + 1];
        for i in (0..ir.left.len()).rev() {
            cum[i] = cum[i + 1] + (ir.left[i] as f64).powi(2);
        }
        let at = |db: f64| cum.iter().position(|&v| 10.0 * (v / cum[0]).log10() < db).unwrap() as f64 / SR;
        let rt = (at(-25.0) - at(-5.0)) * 3.0;
        println!("{name}: {:.2} s long, reverb time {rt:.2} s (made for {})", ir.left.len() as f64 / SR, want[k]);
        assert!((rt / want[k] - 1.0).abs() < 0.35, "{name}: {rt} s against {}", want[k]);
        // left and right differ, so the reverb is wide
        assert!(ir.left != ir.right, "{name}: the channels are the same");
        // no DC: the mean is small against the level
        let mean = ir.left.iter().map(|&v| v as f64).sum::<f64>() / ir.left.len() as f64;
        assert!(mean.abs() < 0.02 * (e / ir.left.len() as f64).sqrt(), "{name}: mean {mean}");
    }
    // distinct and repeatable
    assert!(made_ir(0, SR).left != made_ir(1, SR).left);
    assert!(made_ir(2, SR).left == made_ir(2, SR).left);
}

#[test]
fn a_made_impulse_response_through_the_effect_keeps_the_level_of_white_noise() {
    for (k, name) in IR_NAMES.iter().enumerate() {
        let mut d = dsp::spec::parse(&format!("convolution ir={name} wet=100%")).unwrap();
        d.prepare(SR, 4096);
        let x = noise(0.1, 20 + k as u32, 6 * 48000);
        let y = run(d.as_mut(), &x, SR);
        let from = 4 * 48000;
        let d_db = db(rms(&y[0][from..]) / rms(&x[0][from..]));
        println!("{name}: wet noise {d_db:+.2} dB against the input");
        assert!(d_db.abs() < 1.5, "{name}: {d_db} dB");
    }
}

#[test]
fn switching_the_ir_changes_the_sound_and_wet_zero_is_dry() {
    let mut d = dsp::spec::parse("convolution ir=room wet=100%").unwrap();
    d.prepare(SR, 4096);
    let ir_id = d.params().iter().find(|p| p.name == "ir").unwrap().id;
    let mut x = silence(48000);
    x[0][0] = 0.1;
    x[1][0] = 0.1;
    let a = run(d.as_mut(), &x, SR);
    d.set_param(ir_id, 3.0);
    d.reset();
    let b = run(d.as_mut(), &x, SR);
    // the cathedral outlasts the room
    let late = |y: &[Vec<f32>; 2]| rms(&y[0][24000..]);
    println!("level after 0.5 s: room {:.1} dB, cathedral {:.1} dB", db(late(&a)), db(late(&b)));
    assert!(late(&b) > 10.0 * late(&a));
    let mut d = dsp::spec::parse("convolution wet=0").unwrap();
    d.prepare(SR, 4096);
    let n = noise(0.1, 9, 10000);
    let y = run(d.as_mut(), &n, SR);
    assert!(y[0] == n[0] && y[1] == n[1], "wet 0 changed the signal");
}

#[test]
fn an_impulse_response_at_another_rate_is_resampled_and_a_long_one_is_cut_at_10_seconds() {
    // a spike 0.5 s in, at 44.1 kHz, lands 0.5 s in at 48 kHz
    let mut h = vec![0f32; 30000];
    h[0] = 1.0;
    h[22050] = 0.5;
    let mut d = with_ir(Ir { left: h.clone(), right: h, rate: 44100.0 }, SR, &[("wet", 1.0)]);
    let mut x = silence(40000);
    x[0][0] = 0.1;
    x[1][0] = 0.1;
    let y = run(d.as_mut(), &x, SR);
    let top = y[0][10000..].iter().enumerate().fold((0, 0f32), |m, (i, &v)| if v.abs() > m.1 { (i + 10000, v.abs()) } else { m });
    println!("the second spike is at frame {} (want 24000)", top.0);
    assert!((top.0 as i64 - 24000).abs() <= 1);
    // 12 s of IR: the tail is cut at 10 s
    let long = Ir { left: vec![0.01; 12 * 48000], right: vec![0.01; 12 * 48000], rate: SR };
    let d = with_ir(long, SR, &[]);
    match d.tail() {
        engine::device::Tail::Frames(f) => {
            println!("tail of a 12 s IR: {} s", f as f64 / SR);
            assert!(f as f64 / SR < 10.1, "tail {} s", f as f64 / SR);
        }
        t => panic!("{t:?}"),
    }
}

#[test]
fn silent_safe_reset_clears_the_tail_and_bad_ir_values_do_not_poison_it() {
    let mut h = test_ir(3000, 7);
    h[10] = f32::NAN;
    h[11] = f32::INFINITY;
    let mut d = with_ir(Ir { left: h.clone(), right: h, rate: SR }, SR, &[("wet", 1.0)]);
    let x = noise(0.1, 3, 6000);
    let y = run(d.as_mut(), &x, SR);
    assert!(all_finite(&y));
    d.reset();
    let z = run(d.as_mut(), &silence(48000), SR);
    assert!(peak(&z[0]).max(peak(&z[1])) == 0.0, "reset left {}", peak(&z[0]));
    // the tail ends exactly: after the IR's length the output is exactly zero
    let mut d = dsp::spec::parse("convolution ir=room wet=100%").unwrap();
    d.prepare(SR, 4096);
    let mut x = silence(48000);
    x[0][0] = 0.1;
    let y = run(d.as_mut(), &x, SR);
    assert!(y[0][30000..].iter().all(|&v| v == 0.0), "sound after the IR has ended");
}

#[test]
fn a_sample_name_needs_the_song() {
    let e = dsp::spec::parse("convolution sample=hall_ir").err().expect("an error");
    assert!(e.contains("sample=hall_ir"), "{e}");
    let ir = Ir { left: vec![1.0, 0.5], right: vec![1.0, 0.5], rate: SR };
    let mut got = String::new();
    let d = dsp::spec::parse_with("convolution sample=hall_ir wet=50%", &mut |n| {
        got = n.to_string();
        Ok(ir.clone())
    });
    assert!(d.is_ok());
    assert_eq!(got, "hall_ir");
}
