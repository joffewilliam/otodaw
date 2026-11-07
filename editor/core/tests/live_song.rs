//! The live player on a real song file, against the offline render, twice on the same player (a
//! second play from the start after a stop). Ignored by default: it needs a song whose samples are
//! on this PC.
//!
//!     LIVE_SONG=<song.toml> [LIVE_TOOLS=<tools folder>] LIVE_DUMP=<folder> cargo test -p music-editor-core --test live_song -- --ignored --nocapture

mod common;
use common::live::*;

#[test]
#[ignore]
fn a_real_song_plays_live_as_offline() {
    let Ok(path) = std::env::var("LIVE_SONG") else { return };
    let text = std::fs::read_to_string(&path).unwrap();
    // keep the song's folder, so relative sample paths resolve as they do for the song file
    let mut rig = Rig::new("song", &text);
    rig.ready(1);
    let song = rig.song(&text);
    let mut ed = rig.editor();
    let r = render(&song, &mut ed, true);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let t0 = std::time::Instant::now();
    let out = rig.run(r.audio[0].len() + lat, &[480, 17, 1024, 333, 256, 960]);
    let took = t0.elapsed().as_secs_f64();
    let audio_s = r.audio[0].len() as f64 / SR;
    println!("live engine: {audio_s:.1} s of audio in {took:.1} s ({:.2}x real time)", audio_s / took);
    if let Ok(dump) = std::env::var("LIVE_DUMP") {
        let d = std::path::Path::new(&dump);
        std::fs::create_dir_all(d).unwrap();
        let l: Vec<f32> = out.iter().skip(2 * lat).step_by(2).copied().collect();
        let rr: Vec<f32> = out.iter().skip(2 * lat + 1).step_by(2).copied().collect();
        songrender::samples::write_wav(&d.join("live.wav"), [&l, &rr], 32).unwrap();
        songrender::samples::write_wav(&d.join("offline.wav"), [&r.audio[0], &r.audio[1]], 32).unwrap();
    }
    let (worst, first, n) = compare(&out, lat, &r.audio);
    println!("live vs offline: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    // the same player again from the start, after a stop: its devices ran on through the first
    // play and the stop
    rig.player.stop();
    rig.align(20);
    rig.player.seek(0);
    rig.player.play();
    let again = rig.run(r.audio[0].len() + lat, &[256, 1024, 7, 480]);
    let (worst2, first2, _) = compare(&again, lat, &r.audio);
    println!("second play after seek(0) vs offline: largest difference {worst2:e}, first at {first2:?}");
    assert!(worst < 1e-4, "live and offline differ by {worst:e} from frame {first:?}");
    assert!(worst2 < 1e-4, "a second play after seek(0) differs from offline by {worst2:e} from frame {first2:?}");
}
