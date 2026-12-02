//! Shared by the export tests: a quiet test song, a sample source, a scratch folder.
#![allow(dead_code)]


use engine::clip::AudioData;
use music_model::export::{ExportSpec, Format, Stems};
use music_model::song::Song;
use songrender::measure::{ChromaKey, KeySource};
use songrender::render::{render_song, Rendered};
use songrender::samples::{Built, SampleSource};
use songrender::seam::RustRenderer;
use songrender::{RenderConfig, RenderRequest};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Every sample is a 1 s decaying 100 Hz tone, quiet; root C2.
pub struct Tone(pub Arc<Built>);

impl Tone {
    pub fn new() -> Tone {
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


pub const SONG: &str = r#"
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

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// A scratch folder that goes when the test ends.
pub struct Dir(pub PathBuf);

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

pub fn scratch(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("songrender-export-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

pub fn song() -> Song {
    Song::loads(SONG, None).unwrap_or_else(|e| panic!("{e}"))
}

pub fn renderer() -> RustRenderer {
    RustRenderer::new(&repo(), Box::new(Tone::new()))
}

pub fn spec(dir: &Path, format: Format, first: i64, last: i64, stems: Stems) -> ExportSpec {
    ExportSpec { name: "t".into(), format, first, last, stems, dir: dir.to_path_buf(), options: Default::default(), loop_tail_s: None }
}

/// The direct render of the range the export must match.
pub fn direct(first: i64, last: i64) -> Rendered {
    render_song(&song(), &mut Tone::new(), &RenderConfig::new(&repo()), &RenderRequest { first, last, stems: true, master: true }).unwrap()
}

pub fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

/// The fields of a WAV file's header: (format tag, channels, rate, bits per sample, data bytes).
pub fn header(f: &Path) -> (u16, u16, u32, u16, u32) {
    let b = std::fs::read(f).unwrap();
    assert_eq!(&b[0..4], b"RIFF");
    assert_eq!(&b[8..12], b"WAVE");
    let at = b.windows(4).position(|w| w == b"fmt ").unwrap() + 8;
    let u16_at = |i: usize| u16::from_le_bytes(b[i..i + 2].try_into().unwrap());
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let d = b.windows(4).position(|w| w == b"data").unwrap() + 4;
    (u16_at(at), u16_at(at + 2), u32_at(at + 4), u16_at(at + 14), u32_at(d))
}

