//! The master volume slider (`editor_core::output::set_listen_db`) through the app's device output:
//! the speakers get the song at the listening level, the test tap still sees the song's own level,
//! a change glides instead of jumping, and a drag makes no zipper noise. One test, because the
//! level is one setting for the whole process.

use editor_core::browser::preview;
use editor_core::output::{set_listen_db, Output};

const SONG: f32 = 0.5;

/// Fill `frames` device frames of a constant song; the device buffer and what the tap saw.
fn play(out: &mut Output, pv: &mut preview::PreviewMixer, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let mut device = vec![0f32; frames * 2];
    let mut tap = vec![];
    out.fill(&mut device, &mut |b: &mut [f32]| b.fill(SONG), pv, &mut |b: &[f32]| tap.extend_from_slice(b));
    (device, tap)
}

/// The slider dragged from 0 dB to -40 dB over one second, a new value `rate` times a second, on
/// a 1 kHz tone through device buffers of `buffer` frames: the loudest sideband at a multiple of
/// `rate` from the tone, in dB under the tone.
fn drag_sideband(out: &mut Output, pv: &mut preview::PreviewMixer, rate: f64, buffer: usize) -> f64 {
    const N: usize = 48000;
    const NFFT: usize = 131072;
    set_listen_db(0.0);
    play(out, pv, 4800);
    let mut left = vec![0f32; N];
    let mut t = 0usize;
    let mut last = -1i64;
    while t < N {
        let k = (t as f64 / 48000.0 * rate).floor() as i64;
        if k != last {
            last = k;
            set_listen_db((-40.0 * k as f64 / rate) as f32);
        }
        let n = buffer.min(N - t);
        let mut device = vec![0f32; 2 * n];
        let mut at = t;
        out.fill(
            &mut device,
            &mut |b: &mut [f32]| {
                for f in b.chunks_exact_mut(2) {
                    let v = (0.5 * (2.0 * std::f64::consts::PI * 1000.0 * at as f64 / 48000.0).sin()) as f32;
                    f[0] = v;
                    f[1] = v;
                    at += 1;
                }
            },
            pv,
            &mut |_: &[f32]| {},
        );
        for i in 0..n {
            left[t + i] = device[2 * i];
        }
        t += n;
    }
    // 4-term Blackman-Harris window (side lobes at -92 dB)
    let mut buf = vec![0f64; NFFT];
    for (i, v) in left.iter().enumerate() {
        let p = 2.0 * std::f64::consts::PI * i as f64 / (N - 1) as f64;
        buf[i] = *v as f64 * (0.35875 - 0.48829 * p.cos() + 0.14128 * (2.0 * p).cos() - 0.01168 * (3.0 * p).cos());
    }
    let mut sp = vec![0f64; NFFT / 2 + 1];
    engine::fft::Rfft::new(NFFT).power(&buf, &mut sp);
    let bin = |hz: f64| (hz * NFFT as f64 / 48000.0).round() as usize;
    let peak = |f: f64, w: f64| sp[bin(f - w)..=bin(f + w)].iter().cloned().fold(0.0, f64::max);
    let carrier = peak(1000.0, 30.0);
    let mut side = 0f64;
    for k in 1..=8 {
        for s in [-1.0, 1.0] {
            let f = 1000.0 + s * k as f64 * rate;
            if f > 10.0 {
                side = side.max(peak(f, 3.0));
            }
        }
    }
    10.0 * (side / carrier).max(1e-300).log10()
}

#[test]
fn the_slider_sets_how_loud_the_speakers_play_and_nothing_else() {
    let (_previewer, mut pv) = preview::new(|_| {});
    let mut out = Output::new(48000, 2, 1.0);

    // the song as it is
    let (device, _) = play(&mut out, &mut pv, 480);
    assert!(device.iter().all(|&x| x == SONG));

    // -6 dB: the level glides down over 30 ms, then holds
    set_listen_db(-6.0);
    let (ramp, tap) = play(&mut out, &mut pv, 1440);
    assert!(ramp[0] < SONG && ramp[0] > SONG * 0.99, "starts near the old level: {}", ramp[0]);
    assert!(ramp.chunks(2).collect::<Vec<_>>().windows(2).all(|w| w[1][0] < w[0][0]), "it keeps going down, with no jump");
    let biggest = ramp.chunks(2).collect::<Vec<_>>().windows(2).map(|w| w[0][0] - w[1][0]).fold(0f32, f32::max);
    assert!(biggest < SONG * 0.001, "largest step {biggest}");
    assert!(tap.iter().all(|&x| x == SONG), "the tap sees the song's own level");
    let want = SONG * 10f32.powf(-6.0 / 20.0);
    assert!((ramp[2 * 1439] - want).abs() < 1e-4, "there after 30 ms: {} vs {want}", ramp[2 * 1439]);
    let (held, _) = play(&mut out, &mut pv, 480);
    assert!(held.iter().all(|&x| (x - want).abs() < 1e-6), "{} vs {want}", held[0]);

    // the top of the slider boosts, never past full scale
    // (a move within 50 ms of the one before counts as part of a drag: rest first)
    play(&mut out, &mut pv, 4800);
    set_listen_db(6.0);
    play(&mut out, &mut pv, 4800);
    let (loud, _) = play(&mut out, &mut pv, 480);
    let boosted = SONG * 10f32.powf(6.0 / 20.0);
    assert!(loud.iter().all(|&x| (x - boosted).abs() < 1e-6), "{} vs {boosted}", loud[0]);
    let mut hot = vec![0f32; 960];
    out.fill(&mut hot, &mut |b: &mut [f32]| b.fill(0.9), &mut pv, &mut |_: &[f32]| {});
    assert!(hot.iter().all(|&x| x <= 1.0) && hot[959] == 1.0, "a hot song is held at full scale");

    // the bottom is silent
    set_listen_db(-60.0);
    let (down, _) = play(&mut out, &mut pv, 4800);
    assert!(down.chunks(2).collect::<Vec<_>>().windows(2).all(|w| w[1][0] <= w[0][0]), "down with no jump up");
    let (quiet, _) = play(&mut out, &mut pv, 480);
    assert!(quiet.iter().all(|&x| x == 0.0));

    // back to 0 dB: the song as it is again, on a mono device too
    set_listen_db(0.0);
    play(&mut out, &mut pv, 4800);
    let (back, _) = play(&mut out, &mut pv, 480);
    assert!(back.iter().all(|&x| x == SONG));
    let mut mono = Output::new(48000, 1, 1.0);
    let mut d = vec![0f32; 480];
    mono.fill(&mut d, &mut |b: &mut [f32]| b.fill(SONG), &mut pv, &mut |_: &[f32]| {});
    assert!(d.iter().all(|&x| x == SONG));

    // a drag: 30 and 60 values a second, through small and large device buffers
    for rate in [30.0, 60.0] {
        for buffer in [128usize, 480, 1024] {
            let side = drag_sideband(&mut out, &mut pv, rate, buffer);
            println!("listening level dragged at {rate} values a second, {buffer}-frame device buffers: sidebands {side:.1} dBc");
            assert!(side < -70.0, "{rate} values a second, {buffer}-frame buffers: sidebands at {side:.1} dBc");
        }
    }
    set_listen_db(0.0);
}
