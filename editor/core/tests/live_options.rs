//! Sound options in the live player (docs/editor.md part 6, "Play"), driven without a sound
//! device: an option plays in place of the song looping the offer's bars, a switch to another
//! option waits for its samples and comes in with no silent gap, going back to an option heard
//! before builds nothing, a song change under the option keeps the option playing, and Stop
//! puts the song and the window's loop back.
//!
//! Run: cargo test -p music-editor-core --test live_options

mod common;
use common::live::*;
use std::sync::atomic::Ordering;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];
/// One bar at 120 bpm.
const BAR: usize = 96000;

/// The song with the lead in bar 1 at its own level, or as an option makes it.
fn with_lead(edits: &str) -> String {
    song_text(1, edits, 0.0)
}

/// The level of one whole loop of output: the loop is one bar, so any bar-long stretch holds
/// the bar once whatever its phase (kick and hat are the same in every option; the lead is not).
fn loop_rms(out: &[f32]) -> f64 {
    rms(&out[..2 * BAR])
}

/// The quietest quarter second in `out` (interleaved), skipping the first `skip` frames.
fn quietest(out: &[f32], skip: usize) -> f64 {
    out[2 * skip..].chunks(2 * 12000).filter(|c| c.len() == 2 * 12000).map(rms).fold(f64::MAX, f64::min)
}

fn wait_playing(rig: &mut Rig) {
    rig.wait("the option to play", |p| p.audition_state() == Some("playing"));
}

#[test]
fn an_option_plays_in_place_and_switching_has_no_gap() {
    let mut rig = Rig::new("opts", &with_lead(""));
    rig.ready(1);
    let lat = rig.latency();
    let (loud, quiet) = (rig.song(&with_lead("\"normalize -1\"")), rig.song(&with_lead("\"normalize -24\"")));

    // option A (quiet lead) on bar 1: the transport starts and loops the bar
    rig.player.audition(quiet.clone(), 0, BAR as i64);
    assert_eq!(rig.player.audition_state(), Some("waiting"));
    wait_playing(&mut rig);
    assert!(rig.player.eng.playing.load(Ordering::Relaxed), "play starts the transport");
    // one bar for the switch at the bar line, then a whole loop
    let _ = rig.run(BAR + lat, SIZES);
    let pos = rig.player.ui.pos.load(Ordering::Relaxed) as usize;
    assert!(pos < BAR, "the playhead stays in the offer's bars: {pos}");
    let quiet_rms = loop_rms(&rig.run(BAR, SIZES));

    // option B (loud lead): until its samples are built the quiet one goes on, then it comes in
    // at a bar line, never with a silent stretch between them
    rig.player.audition(loud.clone(), 0, BAR as i64);
    let mut out = Vec::new();
    let t0 = std::time::Instant::now();
    while rig.player.audition_state() != Some("playing") {
        out.extend(rig.run(4800, SIZES));
        assert!(t0.elapsed().as_secs() < 60, "option B never played");
    }
    out.extend(rig.run(2 * BAR + lat, SIZES));
    assert!(quietest(&out, 0) > 1e-3, "a silent quarter second while switching: {}", quietest(&out, 0));
    let loud_rms = loop_rms(&rig.run(BAR, SIZES));
    println!("lead bar rms: quiet option {quiet_rms:.4}, loud option {loud_rms:.4}");
    assert!(loud_rms > quiet_rms * 1.2, "the loud option is heard: {quiet_rms} -> {loud_rms}");

    // back to A: its sample was kept, so nothing builds and it plays at once
    rig.player.audition(quiet.clone(), 0, BAR as i64);
    wait_playing(&mut rig);
    assert_eq!(rig.player.status().last_built, 0, "going back to an option builds nothing");
    let _ = rig.run(BAR + lat, SIZES);
    let again = loop_rms(&rig.run(BAR, SIZES));
    assert!((again - quiet_rms).abs() < quiet_rms * 0.05, "A sounds as it did: {quiet_rms} vs {again}");

    // the song file changes under the option: the option keeps playing until the window asks again
    rig.change(&song_text(1, "", -6.0));
    let _ = rig.run(BAR, SIZES);
    assert_eq!(rig.player.audition_state(), Some("playing"));

    // Stop: the transport stops, the window's loop and the song come back
    rig.player.audition_stop();
    assert_eq!(rig.player.audition_state(), None);
    let _ = rig.run(4800, SIZES);
    assert!(!rig.player.eng.playing.load(Ordering::Relaxed));
    let end = editor_core::playback::player::song_end(&rig.song(&song_text(1, "", -6.0))) as u64;
    assert_eq!((rig.player.ui.loop_a.load(Ordering::Relaxed), rig.player.ui.loop_b.load(Ordering::Relaxed)), (0, end));
    assert_eq!(rig.player.song_loop(), Some((0, end as i64)));
}

#[test]
fn an_option_waits_for_its_samples_and_a_new_song_drops_it() {
    let mut rig = Rig::new("optwait", &with_lead(""));
    // before the song's own samples are built: the option still waits for every sample
    rig.player.audition(rig.song(&with_lead("\"normalize -6\"")), 0, BAR as i64);
    wait_playing(&mut rig);
    let st = rig.player.status();
    assert_eq!((st.samples_done, st.samples_total), (3, 3), "{st:?}");
    // opening a song (or another one) ends the option
    let text = with_lead("");
    let song = rig.song(&text);
    let path = rig.path.clone();
    rig.player.open(&path, 9, song);
    assert_eq!(rig.player.audition_state(), None);
}
