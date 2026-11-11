//! Built samples as the mapping uses them: the audio at 48 kHz, the slices and the root note.
//!
//! `SampleSource` is what the mapping asks for a clip's sample (`bass` or a slice `bass.3`). The
//! Rust editor (`edits::Editor`) is the real one; `DumpSamples` reads samples the Python editor
//! built (`tools/py_dump.py`), so a render can be compared with Python's from the same samples.

use engine::clip::AudioData;
use music_model::song::Song;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const SR: u32 = 48000;

/// One built sample (or one slice of it).
#[derive(Clone, Debug)]
pub struct Built {
    pub data: Arc<AudioData>,
    /// [start, end) frames of each slice of the whole sample (empty without a chop edit).
    pub slices: Vec<(usize, usize)>,
}

impl Built {
    pub fn peak_db(&self) -> f64 {
        let p = self.data.left().iter().chain(self.data.right()).fold(0f32, |m, v| m.max(v.abs()));
        20.0 * (p as f64).max(1e-12).log10()
    }
}

pub trait SampleSource {
    /// The sample or slice `name` (`<sample>` or `<sample>.<slice>`), built.
    fn get(&mut self, song: &Song, name: &str) -> Result<Arc<Built>, String>;
    /// Its measured root (MIDI with cents), or None when it has no clear pitch.
    fn root(&mut self, song: &Song, name: &str) -> Result<Option<f64>, String>;
    /// A text that changes whenever the built audio or slices of `name` change, for the render
    /// cache (`render_cache`). The default hashes the audio; the editor gives its chain key.
    fn content_key(&mut self, song: &Song, name: &str) -> Result<String, String> {
        let b = self.get(song, name)?;
        Ok(audio_hash(&b))
    }
}

/// sha256 of a built sample's frames and slices, as hex.
pub fn audio_hash(b: &Built) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for ch in [b.data.left(), b.data.right()] {
        h.update((ch.len() as u64).to_le_bytes());
        for v in ch {
            h.update(v.to_bits().to_le_bytes());
        }
    }
    for (a, e) in &b.slices {
        h.update((*a as u64).to_le_bytes());
        h.update((*e as u64).to_le_bytes());
    }
    format!("{:x}", h.finalize())
}

/// A slice of a built sample: its frames, no slices of its own.
pub fn slice_of(whole: &Built, name: &str, i: &str) -> Result<Built, String> {
    let k: usize = i.parse().map_err(|_| format!("'{name}': slice '{i}' is not a number"))?;
    if whole.slices.is_empty() {
        return Err("sample has no slices (add a chop edit)".into());
    }
    if k >= whole.slices.len() {
        return Err(format!("slice {k}: the sample has {} slices (0..{})", whole.slices.len(), whole.slices.len() - 1));
    }
    let (a, b) = whole.slices[k];
    Ok(Built { data: Arc::new(AudioData::stereo(whole.data.left()[a..b].to_vec(), whole.data.right()[a..b].to_vec())), slices: vec![] })
}

/// Read a WAV file as stereo f32 at 48 kHz (edit.load_audio: mono to both sides, more channels
/// keep the first two, other rates through resample_poly).
pub fn load_audio(path: &Path) -> Result<AudioData, String> {
    use crate::edits::decode;
    let mut head = [0u8; 4096];
    let got = {
        use std::io::Read;
        let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut n = 0;
        while n < head.len() {
            match f.read(&mut head[n..]).map_err(|e| format!("{}: {e}", path.display()))? {
                0 => break,
                k => n += k,
            }
        }
        n
    };
    let kind = decode::kind(&head[..got]);
    if matches!(kind, Some(decode::Kind::Mp3) | Some(decode::Kind::Aiff)) {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (ch, rate) = if kind == Some(decode::Kind::Mp3) { decode::mp3(&data) } else { decode::aiff(&data) }.map_err(|e| format!("{}: {e}", path.display()))?;
        let l = ch[0].clone();
        let r = if ch.len() == 1 { l.clone() } else { ch[1].clone() };
        return Ok(to_rate(l, r, rate));
    }
    if kind.is_none() {
        return Err(format!("{}: not a WAV, AIFF or MP3 file", path.display()));
    }
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = r.spec();
    let ch = spec.channels as usize;
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            // soundfile's float reading: int / 2^(bits-1)
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f64;
            r.samples::<i32>().map(|s| s.map(|v| (v as f64 * scale) as f32)).collect::<Result<_, _>>()
        }
    }
    .map_err(|e| format!("{}: {e}", path.display()))?;
    if ch == 0 {
        return Err(format!("{}: no channels", path.display()));
    }
    let n = samples.len() / ch;
    let l: Vec<f32> = (0..n).map(|i| samples[i * ch]).collect();
    let r: Vec<f32> = if ch == 1 { l.clone() } else { (0..n).map(|i| samples[i * ch + 1]).collect() };
    Ok(to_rate(l, r, spec.sample_rate))
}

/// Stereo at 48 kHz from stereo at `rate`, through the high-quality converter
/// (`resample::Poly::hq`: flat to 20 kHz, 120 dB down from the lower Nyquist).
fn to_rate(l: Vec<f32>, r: Vec<f32>, rate: u32) -> AudioData {
    if rate == SR {
        return AudioData::stereo(l, r);
    }
    let p = crate::resample::Poly::hq(rate as usize, SR as usize, l.len());
    let conv = |x: &[f32]| -> Vec<f32> {
        let xd: Vec<f64> = x.iter().map(|v| *v as f64).collect();
        p.run(&xd).into_iter().map(|v| v as f32).collect()
    };
    AudioData::stereo(conv(&l), conv(&r))
}

/// One sample as an integer of `bits` bits (16 or 24): rounded to the nearest step (ties to
/// even), held at the largest and smallest number of that width; not a number gives 0. WAV and
/// FLAC export use this one rule, so the two hold the same numbers.
pub fn quantize(v: f32, bits: u16) -> i32 {
    let full = (1i64 << (bits - 1)) as f64;
    ((v as f64) * full).round_ties_even().clamp(-full, full - 1.0) as i32
}

/// Write planar stereo as a WAV: 24-bit PCM (`bits` 24) or 32-bit float (`bits` 32).
///
/// PCM is written with the header libsndfile (soundfile) writes, byte for byte: a plain 44-byte
/// header (`WAVE_FORMAT_PCM`, 16-byte `fmt `). Each sample is rounded to the nearest step of the
/// bit depth (`quantize`). libsndfile rounds to 32 bits and then cuts the low bits off, which
/// rounds down: half a step of offset, and a sample can be one step lower than here.
pub fn write_wav(path: &Path, ch: [&[f32]; 2], bits: u16) -> Result<(), String> {
    write_wav_at(path, ch, bits, SR)
}

/// `write_wav` at the sample rate `rate`.
pub fn write_wav_at(path: &Path, ch: [&[f32]; 2], bits: u16, rate: u32) -> Result<(), String> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    if bits == 32 {
        let spec = hound::WavSpec { channels: 2, sample_rate: rate, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
        let mut w = hound::WavWriter::create(path, spec).map_err(|e| format!("{}: {e}", path.display()))?;
        for (l, r) in ch[0].iter().zip(ch[1]) {
            w.write_sample(*l).map_err(|e| e.to_string())?;
            w.write_sample(*r).map_err(|e| e.to_string())?;
        }
        return w.finalize().map_err(|e| e.to_string());
    }
    if bits != 16 && bits != 24 {
        return Err(format!("write_wav: {bits}-bit PCM is not written"));
    }
    let n = ch[0].len().min(ch[1].len());
    let width = (bits / 8) as usize;
    let data = n * 2 * width;
    if data + 36 > u32::MAX as usize {
        return Err(format!("{}: too long for a WAV file", path.display()));
    }
    let mut out = Vec::with_capacity(44 + data);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2 * width as u32).to_le_bytes());
    out.extend_from_slice(&((2 * width) as u16).to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data as u32).to_le_bytes());
    for i in 0..n {
        for v in [ch[0][i], ch[1][i]] {
            let s = quantize(v, bits);
            out.extend_from_slice(&s.to_le_bytes()[..width]);
        }
    }
    std::fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))
}

/// Samples the Python editor built, from `py_dump.py`'s folder (`samples/<name>.wav`,
/// `samples.json`).
pub struct DumpSamples {
    dir: PathBuf,
    info: serde_json::Value,
    mem: HashMap<String, Arc<Built>>,
}

impl DumpSamples {
    pub fn open(dir: &Path) -> Result<DumpSamples, String> {
        let t = std::fs::read_to_string(dir.join("samples.json")).map_err(|e| format!("{}: {e}", dir.display()))?;
        let info = serde_json::from_str(&t).map_err(|e| e.to_string())?;
        Ok(DumpSamples { dir: dir.to_path_buf(), info, mem: HashMap::new() })
    }
}

impl SampleSource for DumpSamples {
    fn get(&mut self, song: &Song, name: &str) -> Result<Arc<Built>, String> {
        if let Some(b) = self.mem.get(name) {
            return Ok(b.clone());
        }
        let b = match name.split_once('.') {
            Some((base, i)) => {
                let whole = self.get(song, base)?;
                Arc::new(slice_of(&whole, name, i)?)
            }
            None => {
                let data = load_audio(&self.dir.join("samples").join(format!("{name}.wav")))?;
                let slices = self.info[name]["slices"]
                    .as_array()
                    .map(|a| a.iter().map(|p| (p[0].as_u64().unwrap_or(0) as usize, p[1].as_u64().unwrap_or(0) as usize)).collect())
                    .unwrap_or_default();
                Arc::new(Built { data: Arc::new(data), slices })
            }
        };
        self.mem.insert(name.to_string(), b.clone());
        Ok(b)
    }
    fn root(&mut self, _song: &Song, name: &str) -> Result<Option<f64>, String> {
        if let Some(e) = self.info[name]["error"].as_str() {
            return Err(e.to_string());
        }
        Ok(self.info[name]["root"].as_f64())
    }
}
