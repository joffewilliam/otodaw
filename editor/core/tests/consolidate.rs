//! `consolidate` on the Rust renderer: the new sample sounds like the clips it replaced (gain,
//! fades, reverse, stretch), and has nothing of the track's effects.
mod common;
use common::live::{folder, repo};
use editor_core::session::{model_settings, Audio, Sessions};
use editor_core::settings::Settings;
use music_model::song::Song;
use std::fs;
use std::path::{Path, PathBuf};

/// Interleaved stereo frames of a WAV (float or integer) as f32.
fn read(path: &Path) -> (Vec<f32>, Vec<f32>) {
    let mut r = hound::WavReader::open(path).unwrap();
    let spec = r.spec();
    assert_eq!(spec.channels, 2, "{}", path.display());
    let all: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().map(|v| v.unwrap()).collect(),
        hound::SampleFormat::Int => {
            let m = (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|v| v.unwrap() as f32 / m).collect()
        }
    };
    (all.iter().step_by(2).copied().collect(), all.iter().skip(1).step_by(2).copied().collect())
}

fn find_wav(dir: &Path) -> PathBuf {
    let mut found = vec![];
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "wav") && p.to_string_lossy().contains("consolidated") {
                out.push(p);
            }
        }
    }
    walk(dir, &mut found);
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

fn tone(path: &Path) {
    // 0.6 s: a click at the start that falls away, so reverse and stretch change the signal
    let spec = hound::WavSpec { channels: 2, sample_rate: 48000, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..28800 {
        let t = i as f64 / 48000.0;
        let v = (0.4 * (-t * 9.0).exp() * (2.0 * std::f64::consts::PI * (180.0 + 400.0 * (-t * 20.0).exp()) * t).sin()) as f32;
        w.write_sample(v).unwrap();
        w.write_sample(v).unwrap();
    }
    w.finalize().unwrap();
}

/// The commands that make the song: four clips on track a (gain; reverse and fades; stretch; a
/// start offset).
fn setup(dir: &Path) -> String {
    let tone_path = dir.join("tone.wav").to_string_lossy().replace(BACK, "/");
    [
        "new bpm=120 bars=8".to_string(),
        format!("sample tone \"{tone_path}\""),
        "track add a".to_string(),
        "clip a 1 tone beats=2 gain=-6".to_string(),
        "clip a 2 tone beats=2 reverse fade_in=20ms fade_out=40ms".to_string(),
        "clip a 3 tone beats=2 stretch=1.5".to_string(),
        "clip a 5 tone beats=2 start=0.1".to_string(),
    ]
    .join("\n")
}

/// Sets a song up on `path` with four clips on track a (gain, reverse and fades, stretch, start
/// offset), optionally with an effect on the track, and consolidates them. -> the new sample.
fn consolidated(dir: &Path, settings: &Settings, name: &str, effect: bool) -> (PathBuf, PathBuf) {
    let path = dir.join(format!("{name}.song.toml"));
    let sessions = Sessions::start(model_settings(settings, &dir.join("settings.toml")), Audio::rust(settings), None).unwrap();
    let setup = setup(dir);
    let (lines, ok) = sessions.batch(&path, "user", &setup).wait();
    assert!(ok, "{lines:?}");
    if effect {
        let (lines, ok) = sessions.batch(&path, "user", "fx a add eq lowcut 2000Hz").wait();
        assert!(ok, "{lines:?}");
    }
    let (lines, ok) = sessions.batch(&path, "user", "consolidate clip=0,1,2,3\nclip a").wait();
    assert!(ok, "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("consolidated 4 clips on a")), "{lines:?}");
    drop(sessions);
    let made = find_wav(&dir.join(format!("{name}.consolidated")));
    (path, made)
}

const BACK: char = char::from_u32(92).unwrap();

fn rms(v: &[f32]) -> f64 {
    (v.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}

#[test]
fn the_new_clip_sounds_like_the_clips_it_replaced() {
    let dir = folder("consolidate");
    tone(&dir.join("tone.wav"));
    let mut settings = Settings::from_text(None, &dir.join("settings.toml"), &repo()).unwrap();
    settings.reports = dir.join("reports");
    settings.projects = dir.join("projects");
    let (path, _) = consolidated(&dir, &settings, "con", false);
    // the same four clips left on the track, rendered by the same renderer
    let mut audio = Audio::rust(&settings)();
    let before = dir.join("before.song.toml");
    let sessions = Sessions::start(model_settings(&settings, &dir.join("settings.toml")), Audio::rust(&settings), None).unwrap();
    let setup = setup(&dir);
    let (lines, ok) = sessions.batch(&before, "user", &setup).wait();
    assert!(ok, "{lines:?}");
    drop(sessions);
    let song_before = Song::loads(&fs::read_to_string(&before).unwrap(), Some(&before)).unwrap();
    let song_after = Song::loads(&fs::read_to_string(&path).unwrap(), Some(&path)).unwrap();
    assert_eq!(song_after.clips.len(), 1);
    let (r, a) = (dir.join("r.wav"), dir.join("a.wav"));
    audio.backends.render.render(&song_before, 1, 5, &r, false, false).unwrap();
    audio.backends.render.render(&song_after, 1, 5, &a, false, false).unwrap();
    let (rl, rr) = read(&r);
    let (al, ar) = read(&a);
    let n = rl.len().min(al.len());
    assert!(n > 100_000 && (rl.len() as i64 - al.len() as i64).abs() < 100, "{} and {} frames", rl.len(), al.len());
    let peak = rl[..n].iter().chain(rr[..n].iter()).fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak > 0.1, "the reference is silent: {peak}");
    let worst = (0..n).map(|i| (rl[i] - al[i]).abs().max((rr[i] - ar[i]).abs())).fold(0f32, f32::max);
    println!("consolidate: peak {peak:.4}, largest difference {worst:.6} over {n} frames, rms {:.4} and {:.4}", rms(&rl[..n]), rms(&al[..n]));
    assert!(worst < 1e-4 * peak, "largest difference {worst} (peak {peak})");
    // reverse and stretch are in it: without them the render is a different signal
    let mut flat = song_before.clone();
    for c in flat.clips.iter_mut() {
        c.reverse = false;
        c.stretch = music_model::song::Num::f(1.0);
    }
    let p = dir.join("p.wav");
    audio.backends.render.render(&flat, 1, 5, &p, false, false).unwrap();
    let (pl, _) = read(&p);
    let differs = (0..n.min(pl.len())).map(|i| (pl[i] - al[i]).abs()).fold(0f32, f32::max);
    assert!(differs > 0.05, "reverse and stretch are not in the new sample ({differs})");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_tracks_effects_are_not_in_the_new_sample() {
    let dir = folder("consolidate_fx");
    tone(&dir.join("tone.wav"));
    let mut settings = Settings::from_text(None, &dir.join("settings.toml"), &repo()).unwrap();
    settings.reports = dir.join("reports");
    settings.projects = dir.join("projects");
    let (_, plain) = consolidated(&dir, &settings, "plain", false);
    let (_, with_fx) = consolidated(&dir, &settings, "withfx", true);
    let (a, _) = read(&plain);
    let (b, _) = read(&with_fx);
    assert_eq!(a.len(), b.len());
    let worst = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
    assert!(a.iter().any(|v| v.abs() > 0.1) && worst < 1e-6, "the effect changed the sample by {worst}");
    fs::remove_dir_all(dir).unwrap();
}
