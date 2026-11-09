//! The master volume slider (`editor_core::output::set_listen_db`) through the app's device output:
//! the speakers get the song at the listening level, the test tap still sees the song's own level,
//! and a change ramps instead of jumping. One test, because the level is one setting for the
//! whole process.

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

#[test]
fn the_slider_sets_how_loud_the_speakers_play_and_nothing_else() {
    let (_previewer, mut pv) = preview::new(|_| {});
    let mut out = Output::new(48000, 2, 1.0);

    // the song as it is
    let (device, _) = play(&mut out, &mut pv, 480);
    assert!(device.iter().all(|&x| x == SONG));

    // -6 dB: the first buffer ramps down, the next holds the level
    set_listen_db(-6.0);
    let (ramp, tap) = play(&mut out, &mut pv, 480);
    assert!(ramp[0] < SONG && ramp[0] > SONG * 0.5, "starts near the old level: {}", ramp[0]);
    assert!(ramp.windows(2).all(|w| w[1] <= w[0] + 1e-9), "no jump on the way down");
    assert!(tap.iter().all(|&x| x == SONG), "the tap sees the song's own level");
    let want = SONG * 10f32.powf(-6.0 / 20.0);
    let (held, _) = play(&mut out, &mut pv, 480);
    assert!(held.iter().all(|&x| (x - want).abs() < 1e-6), "{} vs {want}", held[0]);

    // the top of the slider boosts, never past full scale
    set_listen_db(6.0);
    play(&mut out, &mut pv, 480);
    let (loud, _) = play(&mut out, &mut pv, 480);
    let boosted = SONG * 10f32.powf(6.0 / 20.0);
    assert!(loud.iter().all(|&x| (x - boosted).abs() < 1e-6), "{} vs {boosted}", loud[0]);
    let mut hot = vec![0f32; 960];
    out.fill(&mut hot, &mut |b: &mut [f32]| b.fill(0.9), &mut pv, &mut |_: &[f32]| {});
    assert!(hot.iter().all(|&x| x <= 1.0) && hot[959] == 1.0, "a hot song is held at full scale");

    // the bottom is silent
    set_listen_db(-60.0);
    play(&mut out, &mut pv, 480);
    let (quiet, _) = play(&mut out, &mut pv, 480);
    assert!(quiet.iter().all(|&x| x == 0.0));

    // back to 0 dB: the song as it is again, on a mono device too
    set_listen_db(0.0);
    play(&mut out, &mut pv, 480);
    let (back, _) = play(&mut out, &mut pv, 480);
    assert!(back.iter().all(|&x| x == SONG));
    let mut mono = Output::new(48000, 1, 1.0);
    let mut d = vec![0f32; 480];
    mono.fill(&mut d, &mut |b: &mut [f32]| b.fill(SONG), &mut pv, &mut |_: &[f32]| {});
    assert!(d.iter().all(|&x| x == SONG));
}
