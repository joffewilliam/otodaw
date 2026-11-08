//! Audio export on the Rust renderer (`Renderer::export`): formats, ranges, stems, progress,
//! cancel and errors, each against a direct Rust render of the same range.

use engine::clip::AudioData;
use music_model::export::{ExportCtl, ExportError, ExportReport, ExportSpec, Format, NoCtl, Stems};
use music_model::seams::Renderer;
use music_model::song::Song;
use songrender::measure::{ChromaKey, KeySource};
use songrender::render::{render_song, Rendered};
use songrender::samples::{load_audio, Built, SampleSource};
use songrender::{RenderConfig, RenderRequest};
use songrender::seam::RustRenderer;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Every sample is a 1 s decaying 100 Hz tone, quiet; root C2.
struct Tone(Arc<Built>);

impl Tone {
    fn new() -> Tone {
        let n = 48000;
        let l: Vec<f32> = (0..n).map(|i| (0.1 * (-(i as f64) / 9000.0).exp() * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / 48000.0).sin()) as f32).collect();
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

/// A sample source whose file is not there.
struct Missing;

impl SampleSource for Missing {
    fn get(&mut self, _: &Song, name: &str) -> Result<Arc<Built>, String> {
        Err(format!("sample {name}: samples/gone.wav is not there"))
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}

impl KeySource for Missing {
    fn chroma_key(&mut self, _: &Song, _: &str) -> Result<ChromaKey, String> {
        Err("no".into())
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

[[tracks]]
name = "verb"
kind = "return"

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

/// A scratch folder that goes when the test ends.
struct Dir(PathBuf);

impl std::ops::Deref for Dir {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("songrender-export-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

fn song() -> Song {
    Song::loads(SONG, None).unwrap_or_else(|e| panic!("{e}"))
}

fn renderer() -> RustRenderer {
    RustRenderer::new(&repo(), Box::new(Tone::new()))
}

fn spec(dir: &Path, format: Format, first: i64, last: i64, stems: Stems) -> ExportSpec {
    ExportSpec { name: "t".into(), format, first, last, stems, dir: dir.to_path_buf() }
}

/// The direct render of the range the export must match.
fn direct(first: i64, last: i64) -> Rendered {
    render_song(&song(), &mut Tone::new(), &RenderConfig::new(&repo()), &RenderRequest { first, last, stems: true, master: true }).unwrap()
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

/// The fields of a WAV file's header: (format tag, channels, rate, bits per sample, data bytes).
fn header(f: &Path) -> (u16, u16, u32, u16, u32) {
    let b = std::fs::read(f).unwrap();
    assert_eq!(&b[0..4], b"RIFF");
    assert_eq!(&b[8..12], b"WAVE");
    let at = b.windows(4).position(|w| w == b"fmt ").unwrap() + 8;
    let u16_at = |i: usize| u16::from_le_bytes(b[i..i + 2].try_into().unwrap());
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let d = b.windows(4).position(|w| w == b"data").unwrap() + 4;
    (u16_at(at), u16_at(at + 2), u32_at(at + 4), u16_at(at + 14), u32_at(d))
}

fn run(dir: &Path, format: Format, first: i64, last: i64, stems: Stems) -> ExportReport {
    renderer().export(&song(), &spec(dir, format, first, last, stems), &mut NoCtl).unwrap_or_else(|e| panic!("{e}"))
}

fn same(a: &[f32], b: &[f32], tol: f32) {
    assert_eq!(a.len(), b.len());
    let worst = a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
    assert!(worst <= tol, "largest difference {worst}");
}

#[test]
fn wav_24_bit_has_the_header_the_length_and_the_direct_render_samples() {
    let d = scratch("w24");
    let rep = run(&d, Format::Wav24, 1, 4, Stems::None);
    let mix = d.join("t.wav");
    // 4 bars at 120 bpm = 8 s, and the 4 s tail after the last bar
    assert_eq!(header(&mix), (1, 2, 48000, 24, 12 * 48000 * 6));
    let (want, got) = (direct(1, 4), load_audio(&mix).unwrap());
    assert_eq!(got.frames(), 12 * 48000);
    // 24-bit rounds each sample by at most half of a step
    same(got.left(), &want.audio[0], 1.0 / 8388608.0);
    same(got.right(), &want.audio[1], 1.0 / 8388608.0);
    assert!((rep.audio_s - 12.0).abs() < 1e-9);
    assert!((rep.lufs - want.lufs).abs() < 1e-9 && (rep.true_peak - want.true_peak).abs() < 1e-9);
    assert_eq!(rep.files, vec![mix, d.join("t_report.txt")]);
    assert_eq!(names(&d), ["t.wav", "t_report.txt"]);
}

#[test]
fn wav_32_bit_float_is_the_direct_render_to_the_bit() {
    let d = scratch("w32");
    run(&d, Format::Wav32f, 1, 4, Stems::None);
    let mix = d.join("t.wav");
    assert_eq!(header(&mix), (3, 2, 48000, 32, 12 * 48000 * 8));
    let (want, got) = (direct(1, 4), load_audio(&mix).unwrap());
    assert_eq!(got.left(), &want.audio[0][..]);
    assert_eq!(got.right(), &want.audio[1][..]);
}

/// A loud, busy test signal: three tones and a decaying noise burst each half second.
fn busy(n: usize) -> [Vec<f32>; 2] {
    let tau = 2.0 * std::f64::consts::PI;
    let mut seed = 12345u32;
    let mut ch = [vec![0f32; n], vec![0f32; n]];
    for i in 0..n {
        let t = i as f64 / 48000.0;
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = (seed >> 8) as f64 / 8388608.0 - 1.0;
        let burst = noise * (-(t % 0.5) * 30.0).exp() * 0.2;
        let tones = 0.3 * (tau * 110.0 * t).sin() + 0.2 * (tau * 1320.0 * t).sin() + 0.1 * (tau * 5000.0 * t).sin();
        ch[0][i] = (tones + burst) as f32;
        ch[1][i] = (0.8 * tones - burst) as f32;
    }
    ch
}

#[test]
fn flac_is_the_24_bit_wav_sample_for_sample() {
    let (dw, df) = (scratch("flac_w"), scratch("flac_f"));
    run(&dw, Format::Wav24, 1, 4, Stems::None);
    let rep = run(&df, Format::Flac, 1, 4, Stems::None);
    assert_eq!(rep.files, vec![df.join("t.flac"), df.join("t_report.txt")]);
    assert_eq!(names(&df), ["t.flac", "t_report.txt"]);
    let mut wav = hound::WavReader::open(dw.join("t.wav")).unwrap();
    assert_eq!(wav.spec().bits_per_sample, 24);
    let want: Vec<i32> = wav.samples::<i32>().map(|v| v.unwrap()).collect();
    let mut flac = claxon::FlacReader::open(df.join("t.flac")).unwrap();
    let info = flac.streaminfo();
    assert_eq!((info.channels, info.sample_rate, info.bits_per_sample), (2, 48000, 24));
    assert_eq!(info.samples, Some(12 * 48000));
    let got: Vec<i32> = flac.samples().map(|v| v.unwrap()).collect();
    assert_eq!(got.len(), want.len());
    assert!(got == want, "FLAC and WAV samples differ");
}

#[test]
fn flac_of_a_loud_busy_signal_is_exact_and_keeps_the_extremes() {
    let y = busy(5 * 48000 + 77);
    let bytes = songrender::seam::flac::encode(&y[0], &y[1], 48000, &|| false).unwrap();
    let mut r = claxon::FlacReader::new(std::io::Cursor::new(&bytes)).unwrap();
    let got: Vec<i32> = r.samples().map(|v| v.unwrap()).collect();
    let want: Vec<i32> = (0..y[0].len()).flat_map(|i| [songrender::samples::quantize(y[0][i], 24), songrender::samples::quantize(y[1][i], 24)]).collect();
    assert!(got == want, "FLAC and quantized samples differ");
    // the extremes keep their value, and values past full scale are clipped
    let mut loud = vec![1.0f32, -1.0, 0.0, 0.5, 1.5, -2.0];
    loud.resize(40, 0.0);
    let b = songrender::seam::flac::encode(&loud, &loud, 48000, &|| false).unwrap();
    let got: Vec<i32> = claxon::FlacReader::new(std::io::Cursor::new(&b)).unwrap().samples().map(|v| v.unwrap()).collect();
    assert_eq!(got.iter().step_by(2).take(6).copied().collect::<Vec<_>>(), [8388607, -8388608, 0, 4194304, 8388607, -8388608]);
}

fn decode_ogg(bytes: &[u8]) -> (u32, [Vec<f32>; 2]) {
    let mut r = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(bytes)).unwrap();
    let rate = r.ident_hdr.audio_sample_rate;
    assert_eq!(r.ident_hdr.audio_channels, 2);
    let mut out = [vec![], vec![]];
    while let Some(p) = r.read_dec_packet_generic::<Vec<Vec<f32>>>().unwrap() {
        out[0].extend_from_slice(&p[0]);
        out[1].extend_from_slice(&p[1]);
    }
    (rate, out)
}

/// The error of `got` against `want` in dB below the signal (RMS of both channels), and the
/// largest sample difference.
fn error_db(got: &[Vec<f32>; 2], want: &[Vec<f32>; 2]) -> (f64, f64) {
    let (mut sig, mut err, mut worst) = (0f64, 0f64, 0f64);
    for c in 0..2 {
        for (a, b) in got[c].iter().zip(&want[c]) {
            sig += (*b as f64).powi(2);
            err += ((*a - *b) as f64).powi(2);
            worst = worst.max(((*a - *b) as f64).abs());
        }
    }
    (10.0 * (err / sig).log10(), worst)
}

#[test]
fn ogg_decodes_to_the_length_and_close_to_the_wav_render() {
    let d = scratch("ogg");
    let rep = run(&d, Format::Ogg, 1, 4, Stems::None);
    assert_eq!(rep.files, vec![d.join("t.ogg"), d.join("t_report.txt")]);
    assert_eq!(names(&d), ["t.ogg", "t_report.txt"]);
    let bytes = std::fs::read(d.join("t.ogg")).unwrap();
    assert_eq!(&bytes[0..4], b"OggS");
    let (rate, got) = decode_ogg(&bytes);
    assert_eq!(rate, 48000);
    let want = direct(1, 4);
    assert_eq!(got[0].len(), want.audio[0].len());
    let (db, worst) = error_db(&got, &[want.audio[0].clone(), want.audio[1].clone()]);
    eprintln!("ogg (render): error {db:.1} dB below the signal, largest sample difference {worst:.5}");
    assert!(db < -20.0, "{db} dB");
}

#[test]
fn ogg_of_a_loud_busy_signal_stays_within_the_measured_error() {
    let y = busy(5 * 48000 + 77);
    let bytes = songrender::seam::ogg::encode(&y[0], &y[1], 48000, &|| false).unwrap();
    let (_, got) = decode_ogg(&bytes);
    assert_eq!(got[0].len(), y[0].len());
    let (db, worst) = error_db(&got, &y);
    eprintln!("ogg (busy signal): {} bytes, error {db:.1} dB below the signal, largest sample difference {worst:.4}", bytes.len());
    assert!(db < -15.0, "{db} dB");
    // the same audio gives the same file
    assert_eq!(songrender::seam::ogg::encode(&y[0], &y[1], 48000, &|| false).unwrap(), bytes);
}

#[test]
fn flac_and_ogg_stems_go_in_the_stems_folder() {
    for (format, ext) in [(Format::Flac, "flac"), (Format::Ogg, "ogg")] {
        let d = scratch("lossless_stems");
        let rep = run(&d, format, 1, 2, Stems::Outputs);
        assert_eq!(names(&d), [format!("t_a.{ext}"), "t_a_report.txt".into(), "t_a_stems".into()], "{ext}");
        let stems = names(&d.join("t_a_stems"));
        assert!(!stems.is_empty() && stems.iter().all(|n| n.ends_with(ext)), "{stems:?}");
        assert_eq!(rep.files.len(), 2 + stems.len());
        // a second export replaces the folder without leaving old files
        run(&d, format, 1, 2, Stems::Outputs);
        assert_eq!(names(&d.join("t_a_stems")), stems);
    }
}

#[test]
fn mp3_is_320_kbps_and_decodes_to_the_length_of_the_render() {
    let d = scratch("mp3");
    run(&d, Format::Mp3, 1, 4, Stems::None);
    let mix = d.join("t.mp3");
    let bytes = std::fs::read(&mix).unwrap();
    assert_eq!(bytes.len() % 960, 0, "320 kbps frames at 48 kHz are 960 bytes");
    let got = load_audio(&mix).unwrap();
    let want = 12 * 48000;
    // the encoder pads to whole frames of 1152 samples; the Info tag lets the decoder cut it
    assert!(got.frames().abs_diff(want) <= 1152, "{} frames, the render has {want}", got.frames());
    // the sound is the render's: same level to within the codec
    let w = direct(1, 4);
    let rms = |x: &[f32]| (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt();
    let (a, b) = (rms(got.left()), rms(&w.audio[0]));
    assert!((20.0 * (a / b).log10()).abs() < 0.5, "{a} against {b}");
    assert!(!names(&d).iter().any(|n| n.ends_with(".wav")));
}

#[test]
fn a_section_and_a_bar_range_are_cut_and_named_from_the_song_name() {
    let d = scratch("ranges");
    // a section that is not the end of the song: no tail
    run(&d, Format::Wav32f, 1, 2, Stems::None);
    let a = load_audio(&d.join("t_a.wav")).unwrap();
    assert_eq!(a.frames(), 4 * 48000);
    let want = direct(1, 2);
    assert_eq!(a.left(), &want.audio[0][..]);
    // the last section reaches the song's end: its tail too
    run(&d, Format::Wav32f, 3, 4, Stems::None);
    assert_eq!(load_audio(&d.join("t_drop.wav")).unwrap().frames(), 8 * 48000);
    // bars that are no section
    run(&d, Format::Wav32f, 2, 3, Stems::None);
    let b = load_audio(&d.join("t_bars_2-3.wav")).unwrap();
    assert_eq!(b.frames(), 4 * 48000);
    let want = direct(2, 3);
    assert_eq!(b.left(), &want.audio[0][..]);
    assert_eq!(names(&d), ["t_a.wav", "t_a_report.txt", "t_bars_2-3.wav", "t_bars_2-3_report.txt", "t_drop.wav", "t_drop_report.txt"]);
}

#[test]
fn stems_per_output_are_the_top_level_stems_aligned_with_the_mix() {
    let d = scratch("outputs");
    let rep = run(&d, Format::Wav32f, 1, 4, Stems::Outputs);
    let want = direct(1, 4);
    let s = d.join("t_stems");
    // the group and the track and return that are in no group; not the group's tracks
    assert_eq!(names(&s), ["drums.wav", "quiet.wav", "verb.wav"]);
    let mix = load_audio(&d.join("t.wav")).unwrap();
    for n in ["drums", "quiet", "verb"] {
        assert_eq!(header(&s.join(format!("{n}.wav"))), (3, 2, 48000, 32, 12 * 48000 * 8), "{n}");
        let got = load_audio(&s.join(format!("{n}.wav"))).unwrap();
        assert_eq!(got.frames(), mix.frames(), "{n} is as long as the mix");
        assert_eq!(got.left(), &want.stems[n][0][..], "{n}");
        assert_eq!(got.right(), &want.stems[n][1][..], "{n}");
    }
    // the stems are the mix before the master: what they add up to is the premaster
    let sum: Vec<f32> = (0..mix.frames()).map(|i| ["drums", "quiet", "verb"].iter().map(|n| want.stems[*n][0][i]).sum()).collect();
    same(&sum, &want.premaster[0], 1e-6);
    assert_eq!(rep.files.len(), 1 + 3 + 1);
    assert_eq!(rep.files[0], d.join("t.wav"));
    assert_eq!(rep.files[1], s.join("drums.wav"));
    assert_eq!(rep.files[4], d.join("t_report.txt"));
}

#[test]
fn stems_per_track_include_the_tracks_of_a_group() {
    let d = scratch("tracks");
    run(&d, Format::Wav24, 3, 4, Stems::Tracks);
    let s = d.join("t_drop_stems");
    assert_eq!(names(&s), ["drums.wav", "late.wav", "lead.wav", "quiet.wav", "verb.wav"]);
    let want = direct(3, 4);
    for n in ["lead", "late"] {
        let got = load_audio(&s.join(format!("{n}.wav"))).unwrap();
        assert_eq!(got.frames(), 8 * 48000);
        same(got.left(), &want.stems[n][0], 1.0 / 8388608.0);
    }
    // a muted track's stem is silent
    assert!(load_audio(&s.join("quiet.wav")).unwrap().left().iter().all(|v| *v == 0.0));
}

#[test]
fn mp3_stems_are_mp3() {
    let d = scratch("mp3stems");
    run(&d, Format::Mp3, 1, 2, Stems::Outputs);
    assert_eq!(names(&d.join("t_a_stems")), ["drums.mp3", "quiet.mp3", "verb.mp3"]);
}

#[test]
fn the_report_file_holds_the_render_figures_and_the_measure() {
    let d = scratch("report");
    let rep = run(&d, Format::Wav24, 1, 4, Stems::None);
    let text = std::fs::read_to_string(d.join("t_report.txt")).unwrap();
    assert_eq!(text.trim_end(), rep.lines.join("\n"));
    assert!(text.starts_with("exported bars 1-4 (12.0 s) in "), "{text}");
    assert!(text.contains("final: "), "{text}");
    assert!(text.contains("measure bars 1-4 (a 1-2, drop 3-4): 12.0 s"), "{text}");
    assert!(text.contains("gain staging: before master"), "{text}");
    assert!(text.contains("problems"), "{text}");
    assert_eq!(rep.measure_error, None);
}

#[test]
fn a_new_export_replaces_the_old_files_and_old_stems() {
    let d = scratch("replace");
    run(&d, Format::Wav24, 1, 4, Stems::Tracks);
    assert_eq!(names(&d.join("t_stems")).len(), 5);
    std::fs::write(d.join("t.wav"), b"old").unwrap();
    run(&d, Format::Wav24, 1, 4, Stems::Outputs);
    assert_eq!(names(&d.join("t_stems")), ["drums.wav", "quiet.wav", "verb.wav"]);
    assert!(std::fs::metadata(d.join("t.wav")).unwrap().len() > 1000);
    // no work folder stays
    assert_eq!(names(&d), ["t.wav", "t_report.txt", "t_stems"]);
    // exporting without stems leaves a stems folder from before alone
    run(&d, Format::Wav24, 1, 4, Stems::None);
    assert_eq!(names(&d.join("t_stems")).len(), 3);
}

/// Records what a run reports, and cancels at the `n`th call of `stage`.
struct Watch {
    seen: Vec<(String, f64)>,
    stop: Option<(&'static str, usize)>,
}

impl Watch {
    fn new(stop: Option<(&'static str, usize)>) -> Watch {
        Watch { seen: vec![], stop }
    }
}

impl ExportCtl for Watch {
    fn progress(&mut self, stage: &str, done: f64) {
        self.seen.push((stage.to_string(), done));
    }
    fn cancelled(&self) -> bool {
        match self.stop {
            Some((stage, n)) => self.seen.iter().filter(|(s, _)| s == stage).count() >= n,
            None => false,
        }
    }
}

#[test]
fn progress_goes_forward_through_the_stages_to_one() {
    let d = scratch("progress");
    let mut w = Watch::new(None);
    renderer().export(&song(), &spec(&d, Format::Wav24, 1, 4, Stems::Outputs), &mut w).unwrap();
    assert!(w.seen.windows(2).all(|p| p[0].1 <= p[1].1), "{:?}", w.seen);
    assert_eq!(w.seen.first().unwrap(), &("Rendering".to_string(), 0.0));
    assert_eq!(w.seen.last().unwrap(), &("Done".to_string(), 1.0));
    let mut stages: Vec<&str> = w.seen.iter().map(|(s, _)| s.as_str()).collect();
    stages.dedup();
    assert_eq!(stages, ["Rendering", "Checking", "Writing", "Done"]);
    assert!(w.seen.iter().filter(|(s, _)| s == "Rendering").count() > 5, "the render reports as it runs");
}

#[test]
fn cancel_in_the_render_leaves_nothing_in_the_folder() {
    let d = scratch("cancel_render");
    std::fs::write(d.join("t.wav"), b"earlier export").unwrap();
    let mut w = Watch::new(Some(("Rendering", 4)));
    let e = renderer().export(&song(), &spec(&d, Format::Wav24, 1, 4, Stems::Tracks), &mut w).unwrap_err();
    assert_eq!(e, ExportError::Cancelled);
    // the earlier file is untouched, nothing else is there
    assert_eq!(names(&d), ["t.wav"]);
    assert_eq!(std::fs::read(d.join("t.wav")).unwrap(), b"earlier export");
}

#[test]
fn cancel_while_writing_leaves_no_file_under_a_final_name() {
    for format in [Format::Wav24, Format::Wav32f, Format::Mp3, Format::Flac, Format::Ogg] {
        let d = scratch("cancel_write");
        // after the mix and one stem were written
        let mut w = Watch::new(Some(("Writing", 3)));
        let e = renderer().export(&song(), &spec(&d, format, 1, 4, Stems::Tracks), &mut w).unwrap_err();
        assert_eq!(e, ExportError::Cancelled, "{format:?}");
        assert_eq!(names(&d), Vec::<String>::new(), "{format:?}");
    }
}

#[test]
fn cancel_before_it_starts_writes_nothing() {
    let d = scratch("cancel_first");
    let sub = d.join("not_made");
    let mut w = Watch::new(Some(("Rendering", 0)));
    let e = renderer().export(&song(), &spec(&sub, Format::Wav24, 1, 4, Stems::None), &mut w).unwrap_err();
    assert_eq!(e, ExportError::Cancelled);
    assert!(!sub.exists());
}

#[test]
fn a_folder_that_cannot_be_written_is_an_error_naming_it() {
    let d = scratch("unwritable");
    // a file where a folder is needed
    std::fs::write(d.join("file"), b"x").unwrap();
    for dir in [d.join("file"), d.join("file").join("inside")] {
        let e = renderer().export(&song(), &spec(&dir, Format::Wav24, 1, 4, Stems::None), &mut NoCtl).unwrap_err();
        let ExportError::Failed(m) = e else { panic!("{e:?}") };
        assert!(m.starts_with(&format!("Can't write to {}", dir.display())), "{m}");
    }
    let e = renderer().export(&song(), &spec(Path::new(""), Format::Wav24, 1, 4, Stems::None), &mut NoCtl).unwrap_err();
    assert_eq!(e, ExportError::Failed("Choose a folder.".into()));
    assert_eq!(names(&d), ["file"]);
}

#[test]
fn a_file_that_cannot_be_replaced_is_an_error_and_keeps_the_others_out() {
    let d = scratch("locked");
    // a folder where the mix goes
    std::fs::create_dir_all(d.join("t.wav")).unwrap();
    let e = renderer().export(&song(), &spec(&d, Format::Wav24, 1, 4, Stems::None), &mut NoCtl).unwrap_err();
    let ExportError::Failed(m) = e else { panic!("{e:?}") };
    assert!(m.starts_with(&format!("Can't replace {}", d.join("t.wav").display())), "{m}");
    assert_eq!(names(&d), ["t.wav"]);
}

#[test]
fn bars_outside_the_song_and_a_song_without_tempo_are_errors() {
    let d = scratch("range");
    let e = renderer().export(&song(), &spec(&d, Format::Wav24, 1, 9, Stems::None), &mut NoCtl).unwrap_err();
    assert_eq!(e, ExportError::Failed("Bars 1-9 are outside the song, which has bars 1-4.".into()));
    let e = renderer().export(&song(), &spec(&d, Format::Wav24, 3, 2, Stems::None), &mut NoCtl).unwrap_err();
    assert!(matches!(e, ExportError::Failed(_)));
    let mut s = song();
    s.info.bpm = None;
    let e = renderer().export(&s, &spec(&d, Format::Wav24, 1, 2, Stems::None), &mut NoCtl).unwrap_err();
    assert_eq!(e, ExportError::Failed("the song has no BPM yet; set it first: song bpm=140".into()));
    assert_eq!(names(&d), Vec::<String>::new());
}

#[test]
fn a_missing_sample_is_an_error_in_the_dialogs_words_and_writes_nothing() {
    let d = scratch("missing");
    let mut r = RustRenderer::new(&repo(), Box::new(Missing));
    let e = r.export(&song(), &spec(&d, Format::Wav24, 1, 4, Stems::Tracks), &mut NoCtl).unwrap_err();
    let ExportError::Failed(m) = e else { panic!("{e:?}") };
    assert!(m.contains("samples/gone.wav is not there"), "{m}");
    assert_eq!(names(&d), Vec::<String>::new());
}
