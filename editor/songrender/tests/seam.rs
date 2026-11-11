//! The Renderer seam on the Rust renderer: the files `render` writes, `sounding`, `measure`, and
//! the WAV bytes against what soundfile writes.

use engine::clip::AudioData;
use music_model::seams::Renderer;
use music_model::song::Song;
use songrender::measure::{ChromaKey, KeySource};
use songrender::samples::{load_audio, write_wav, Built, SampleSource};
use songrender::seam::{sounding_of, stems_dir, RustRenderer};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Every sample is a 1 s decaying 100 Hz tone with a click; root C2.
struct Tone(Arc<Built>);

impl Tone {
    fn new() -> Tone {
        let n = 48000;
        let l: Vec<f32> = (0..n).map(|i| (0.6 * (-(i as f64) / 9000.0).exp() * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / 48000.0).sin()) as f32).collect();
        Tone(Arc::new(Built { data: Arc::new(AudioData::stereo(l.clone(), l)), slices: vec![] }))
    }
}

impl SampleSource for Tone {
    fn get(&mut self, _: &Song, _: &str) -> Result<Arc<Built>, String> {
        Ok(self.0.clone())
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(36.0))
    }
}

impl KeySource for Tone {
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
sections = [{ name = "a", bars = [1, 2] }, { name = "drop", bars = [3, 4] }]

[samples.k]
from = "tone.wav"

[[tracks]]
name = "lead"
group = "drums"

[[tracks]]
name = "late"
group = "drums"

[[tracks]]
name = "drums"
kind = "group"

[[tracks]]
name = "quiet"
mute = true

[[clips]]
track = "lead"
bars = [1, 4]
sample = "k"
loop = true

[[clips]]
track = "late"
bars = [3, 4]
sample = "k"
loop = true

[[clips]]
track = "quiet"
bars = [1, 4]
sample = "k"
loop = true
"#;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("songrender-seam-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn renderer() -> RustRenderer {
    RustRenderer::new(&repo(), Box::new(Tone::new()))
}

fn song() -> Song {
    Song::loads(SONG, None).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn wav_bytes_follow_libsndfile() {
    // each value goes to the nearest 24-bit step, a tie to the even one. soundfile.write(...,
    // subtype="PCM_24") cuts the low bits off instead, which rounds down: it writes -3 for
    // -2.5 LSB, 3 for 3.5 LSB and 2 for 2.75 LSB.
    let lsb = 1.0 / 8388608.0;
    let x: Vec<f32> = vec![0.0, 0.5, 1.0, -1.0, 1.5, -1.5, 2.5 * lsb, -2.5 * lsb, 3.5 * lsb, 0.99999994, 2.75 * lsb, -2.75 * lsb, 0.25 * lsb, -0.25 * lsb];
    let want = [0, 4194304, 8388607, -8388608, 8388607, -8388608, 2, -2, 4, 8388607, 3, -3, 0, 0];
    let d = scratch("wav");
    let f = d.join("a.wav");
    write_wav(&f, [&x, &x], 24).unwrap();
    let mut r = hound::WavReader::open(&f).unwrap();
    assert_eq!((r.spec().bits_per_sample, r.spec().sample_rate, r.spec().channels), (24, 48000, 2));
    let got: Vec<i32> = r.samples::<i32>().map(|s| s.unwrap()).step_by(2).collect();
    assert_eq!(got, want);
    // soundfile's header: plain WAVE_FORMAT_PCM, a 16-byte fmt chunk, data at byte 44
    let b = std::fs::read(&f).unwrap();
    assert_eq!(b.len(), 44 + x.len() * 6);
    assert_eq!(&b[0..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize, b.len() - 8);
    assert_eq!(&b[8..16], b"WAVEfmt ");
    assert_eq!(u32::from_le_bytes(b[16..20].try_into().unwrap()), 16);
    assert_eq!(u16::from_le_bytes(b[20..22].try_into().unwrap()), 1);
    assert_eq!(u16::from_le_bytes(b[32..34].try_into().unwrap()), 6);
    assert_eq!(&b[36..40], b"data");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn render_writes_the_wav_mp3_and_stems() {
    let d = scratch("render");
    let out = d.join("t_all.wav");
    let rep = renderer().render(&song(), 1, 4, &out, true, true).unwrap_or_else(|e| panic!("{e:?}"));
    // 4 bars at 120 bpm = 8 s, plus the 4 s tail after the last bar
    assert!((rep.audio_s - 12.0).abs() < 1e-6, "{}", rep.audio_s);
    assert_eq!(rep.bars.len(), 6);
    assert_eq!(rep.bars[0].0, 1);
    // the bars include the 4 s tail after the last bar; the command layer cuts the list at the last bar
    assert!(rep.target_lufs == -14.0 || rep.target_lufs < 0.0);
    assert!((rep.lufs - rep.target_lufs).abs() < 0.3, "final {} target {}", rep.lufs, rep.target_lufs);
    assert!(rep.true_peak <= -1.0, "{}", rep.true_peak);
    let a = load_audio(&out).unwrap();
    assert_eq!(a.frames(), 12 * 48000);
    let mp3 = std::fs::read(out.with_extension("mp3")).unwrap();
    assert_eq!(mp3.len() % 960, 0);
    let stems = stems_dir(&out);
    assert!(stems.ends_with("t_all_stems"));
    for n in ["lead", "late", "drums", "quiet"] {
        assert!(stems.join(format!("{n}.wav")).is_file(), "stem {n}");
    }
    // a muted track's stem is silent
    let q = load_audio(&stems.join("quiet.wav")).unwrap();
    assert!(q.left().iter().all(|v| *v == 0.0));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn render_without_mp3_or_stems_writes_only_the_wav() {
    let d = scratch("plain");
    let out = d.join("p.wav");
    renderer().render(&song(), 2, 3, &out, false, false).unwrap();
    assert!(out.is_file());
    assert!(!out.with_extension("mp3").exists());
    assert!(!stems_dir(&out).exists());
    assert_eq!(load_audio(&out).unwrap().frames(), 4 * 48000);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn bars_outside_the_song_are_a_user_error() {
    let e = renderer().sounding(&song(), 1, 9, -60.0).unwrap_err();
    assert!(format!("{e:?}").contains("User"), "{e:?}");
    assert!(format!("{e:?}").contains("bars 1-9: the song has bars 1-4"), "{e:?}");
}

#[test]
fn sounding_is_per_plain_track_per_bar() {
    let s = song();
    let m = renderer().sounding(&s, 1, 4, -60.0).unwrap();
    // only plain tracks, in song order; the group is left out
    assert_eq!(m.keys().map(|k| k.as_str()).collect::<Vec<_>>(), ["lead", "late", "quiet"]);
    assert_eq!(m["lead"], vec![true; 4]);
    assert_eq!(m["late"], vec![true; 4].iter().enumerate().map(|(i, _)| i >= 2).collect::<Vec<_>>());
    assert_eq!(m["quiet"], vec![false; 4]);
    // a range inside the song
    let m = renderer().sounding(&s, 3, 4, -60.0).unwrap();
    assert_eq!(m["late"], vec![true, true]);
    // a high floor takes a quiet bar out
    let loud = renderer().sounding(&s, 1, 4, -1.0).unwrap();
    assert_eq!(loud["lead"], vec![false; 4]);
}

#[test]
fn sounding_of_reads_the_threshold_from_the_stems() {
    let s = song();
    let mut r = songrender::render::render_song(
        &s,
        &mut Tone::new(),
        &songrender::RenderConfig::new(&repo()),
        &songrender::RenderRequest { first: 1, last: 2, stems: true, master: false },
    )
    .unwrap();
    // zero the second bar of the kick stem: only bar 2 turns off
    let n = (s.bar_s() * 48000.0).round() as usize;
    let k = r.stems.get_mut("lead").unwrap();
    for ch in k.iter_mut() {
        for v in &mut ch[n..2 * n] {
            *v = 0.0;
        }
    }
    let m = sounding_of(&s, &r, 1, 2, -60.0);
    assert_eq!(m["lead"], vec![true, false]);
}

#[test]
fn measure_reports_the_sections_and_the_problems() {
    let lines = renderer().measure(&song(), 1, 4).unwrap_or_else(|e| panic!("{e:?}"));
    let text = lines.join("\n");
    assert!(lines[0].starts_with("measure bars 1-4 (a 1-2, drop 3-4): 12.0 s, rendered in "), "{}", lines[0]);
    assert!(text.contains("gain staging: before master"), "{text}");
    assert!(text.contains("  loudest "), "{text}");
    assert!(text.contains("layers bars 1-4: "), "{text}");
    assert!(text.contains("genre check (riddim [measured]): "), "{text}");
    // the test tone is 100 Hz: a G, 34 cents sharp. Its tracks are in a group named drums, so
    // only what the stems measure gets it checked
    assert!(text.contains("notes outside the key: none"), "{text}");
    assert!(text.contains("key of the stems: lead OUT (bars 1-4), late OUT (bars 3-4)"), "{text}");
    assert!(text.contains("  - out of tune: bars 1-4: lead: 34 cents sharp; clip set lead 1 transpose=-0.34 on its clips, or use another sample"), "{text}");
    assert!(lines.last().unwrap().starts_with("problems") || text.contains("problems ("), "{text}");
}

#[test]
fn a_song_without_bpm_cannot_render() {
    let mut s = song();
    s.info.bpm = None;
    let e = renderer().sounding(&s, 1, 2, -60.0).unwrap_err();
    assert!(format!("{e:?}").contains("the song has no BPM yet"), "{e:?}");
}
