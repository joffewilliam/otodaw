//! The figures of a render's stems, kept in place of the stem audio.
//!
//! The checks that read a render's stems (`mix_check::add_stems`, `stem_balance`, `song_sound`
//! and the per-track lines of `levels`) need little of them: each stem's energy frame by frame,
//! a few sums against the mix, and one line of levels. A render made only for the checks keeps
//! those figures in one small file, `<mix>_stems/figures.bin`, and writes no stem WAVs: stems of
//! a 31-track, 64-bar song are 838 MB as WAV files and a few MB as figures.
//!
//! The figures are worked out from the stems as the 24-bit WAV files would hold them (the caller
//! rounds each sample as the WAV writer does), so every check gives the same answer as it gives
//! from the files. The checks look for the file first: a stems folder that holds `figures.bin` is
//! read from it, any other from its WAVs.
//!
//! The file: `STEMFIG1`, then a gzip stream of little-endian numbers and length-prefixed UTF-8
//! text (`write`, `read`). It is written to a temp file and renamed, so a reader never sees a
//! part of one. A file that does not read is treated as absent.

use crate::mix_check::{check, Bars, MemStem, StemListener, StemsHeard};
use crate::stem_balance::{frames_from, Job, StemFrames};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The figures file in a stems folder.
pub const FILE: &str = "figures.bin";
const MAGIC: &[u8; 8] = b"STEMFIG1";

/// One stem's figures.
#[derive(Clone, Debug, PartialEq)]
pub struct StemFigure {
    pub name: String,
    /// The line `levels` prints for the stem.
    pub line: String,
    pub(crate) fine: Vec<f64>,
    pub(crate) k: Vec<f64>,
    pub(crate) bands: Vec<[f64; 7]>,
    pub(crate) width: f64,
}

impl StemFigure {
    pub(crate) fn frames(&self) -> StemFrames {
        StemFrames { name: self.name.clone(), job: Job::Held, shape: (0.0, 0.0, 0.0), fine: self.fine.clone(), k: self.k.clone(), bands: self.bands.clone(), width: self.width }
    }
}

/// The figures of every stem of one render, in the order of the stems' file names.
#[derive(Clone, Debug, PartialEq)]
pub struct StemFigures {
    pub sr: u32,
    pub stems: Vec<StemFigure>,
    pub(crate) heard: StemsHeard,
}

/// The order the checks read stem files in: by file name, as a folder listing sorts them.
pub fn file_order(names: &mut [String]) {
    names.sort_by_key(|n| PathBuf::from(format!("{n}.wav")));
}

/// Works the figures out, one stem at a time.
pub struct Builder {
    sr: u32,
    listener: StemListener,
    spec: crate::mix_check::Spectrum,
    stems: Vec<StemFigure>,
}

impl Builder {
    /// `l`, `r`: the mix as its WAV file holds it; `bars`: the bars it covers.
    pub fn new(l: &[f32], r: &[f32], sr: u32, bars: Option<&Bars>) -> Builder {
        let n = l.len().min(r.len());
        // the problems as a reader with these bars finds them, and as one with no bars does
        let mut problems = check(l, r, sr, bars);
        if bars.is_some() {
            problems.extend(check(l, r, sr, None));
        }
        Builder { sr, listener: StemListener::new(&problems, n, sr), spec: crate::mix_check::Spectrum::new(sr), stems: vec![] }
    }

    /// Add a stem: its audio as its WAV file would hold it, and the line `levels` prints for it.
    /// Add the stems in `file_order`.
    pub fn add(&mut self, name: &str, l: &[f32], r: &[f32], line: String) {
        self.listener.add(&mut MemStem { name, l, r });
        let f = frames_from(name.to_string(), l, r, &mut self.spec, self.sr);
        self.stems.push(StemFigure { name: f.name, line, fine: f.fine, k: f.k, bands: f.bands, width: f.width });
    }

    pub fn finish(self) -> StemFigures {
        StemFigures { sr: self.sr, stems: self.stems, heard: self.listener.finish() }
    }
}

// ------------------------------------------------------------------ the file

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_f64(out: &mut Vec<u8>, v: f64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_u64(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

fn put_f64s(out: &mut Vec<u8>, v: &[f64]) {
    put_u64(out, v.len() as u64);
    for x in v {
        put_f64(out, *x);
    }
}

/// Reads the numbers back; None past the end.
struct In<'a>(&'a [u8]);

impl In<'_> {
    fn bytes(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.bytes(8)?.try_into().ok()?))
    }
    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.bytes(8)?.try_into().ok()?))
    }
    /// A count of things at least `each` bytes long: never more than the bytes left hold.
    fn count(&mut self, each: usize) -> Option<usize> {
        let n = self.u64()? as usize;
        (n.checked_mul(each.max(1))? <= self.0.len()).then_some(n)
    }
    fn str(&mut self) -> Option<String> {
        let n = self.count(1)?;
        String::from_utf8(self.bytes(n)?.to_vec()).ok()
    }
    fn f64s(&mut self) -> Option<Vec<f64>> {
        let n = self.count(8)?;
        (0..n).map(|_| self.f64()).collect()
    }
}

impl StemFigures {
    fn bytes(&self) -> Vec<u8> {
        let mut o = Vec::new();
        put_u64(&mut o, self.sr as u64);
        put_u64(&mut o, self.heard.mix_frames as u64);
        put_f64(&mut o, self.heard.sum_e);
        put_u64(&mut o, self.heard.levels.len() as u64);
        for (name, e) in &self.heard.levels {
            put_str(&mut o, name);
            put_f64(&mut o, *e);
        }
        put_u64(&mut o, self.heard.blame.len() as u64);
        for (kind, span, freq, track) in &self.heard.blame {
            put_str(&mut o, kind);
            put_u64(&mut o, span.0 as u64);
            put_u64(&mut o, span.1 as u64);
            put_f64(&mut o, *freq);
            put_u64(&mut o, track.is_some() as u64);
            put_str(&mut o, track.as_deref().unwrap_or(""));
        }
        put_u64(&mut o, self.stems.len() as u64);
        for s in &self.stems {
            put_str(&mut o, &s.name);
            put_str(&mut o, &s.line);
            put_f64(&mut o, s.width);
            put_f64s(&mut o, &s.fine);
            put_f64s(&mut o, &s.k);
            put_u64(&mut o, s.bands.len() as u64);
            for b in &s.bands {
                for v in b {
                    put_f64(&mut o, *v);
                }
            }
        }
        o
    }

    fn from_bytes(b: &[u8]) -> Option<StemFigures> {
        let mut i = In(b);
        let sr = i.u64()? as u32;
        let mix_frames = i.u64()? as usize;
        let sum_e = i.f64()?;
        let mut levels = vec![];
        for _ in 0..i.count(16)? {
            levels.push((i.str()?, i.f64()?));
        }
        let mut blame = vec![];
        for _ in 0..i.count(48)? {
            let kind = i.str()?;
            let span = (i.u64()? as usize, i.u64()? as usize);
            let freq = i.f64()?;
            let some = i.u64()? != 0;
            let track = i.str()?;
            blame.push((kind, span, freq, some.then_some(track)));
        }
        let mut stems = vec![];
        for _ in 0..i.count(48)? {
            let name = i.str()?;
            let line = i.str()?;
            let width = i.f64()?;
            let fine = i.f64s()?;
            let k = i.f64s()?;
            let mut bands = vec![];
            for _ in 0..i.count(56)? {
                let mut row = [0f64; 7];
                for v in row.iter_mut() {
                    *v = i.f64()?;
                }
                bands.push(row);
            }
            stems.push(StemFigure { name, line, fine, k, bands, width });
        }
        Some(StemFigures { sr, stems, heard: StemsHeard { mix_frames, sum_e, levels, blame } })
    }

    /// Write the figures as `<stems>/figures.bin`, the only file of the folder: stem WAVs an
    /// older render left there go, so the folder never holds both.
    pub fn save(&self, stems: &Path) -> Result<(), String> {
        let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
        std::fs::create_dir_all(stems).map_err(|e| err(stems, e))?;
        let mut packed = MAGIC.to_vec();
        let mut z = flate2::write::GzEncoder::new(&mut packed, flate2::Compression::new(6));
        z.write_all(&self.bytes()).map_err(|e| err(stems, e))?;
        z.finish().map_err(|e| err(stems, e))?;
        let (file, tmp) = (stems.join(FILE), stems.join(format!("{FILE}.tmp")));
        std::fs::write(&tmp, &packed).map_err(|e| err(&tmp, e))?;
        std::fs::rename(&tmp, &file).map_err(|e| err(&file, e))?;
        for wav in crate::mix_check::stem_files(stems) {
            let _ = std::fs::remove_file(wav);
        }
        Ok(())
    }

    /// The figures of a stems folder; None when it has none (its stems are WAV files).
    pub fn load(stems: &Path) -> Option<StemFigures> {
        let b = std::fs::read(stems.join(FILE)).ok()?;
        let body = b.strip_prefix(MAGIC.as_slice())?;
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(body).read_to_end(&mut raw).ok()?;
        StemFigures::from_bytes(&raw)
    }

    /// Does the stems folder hold figures in place of WAV files?
    pub fn in_folder(stems: &Path) -> bool {
        stems.join(FILE).is_file()
    }
}

/// The figures of a folder of stem WAVs, read the way the checks read them. `mix`: the render's
/// file; `line_of`: the line `levels` prints for a stem (name, left, right, sample rate).
pub fn of_folder(mix: &Path, stems: &Path, bars: Option<&Bars>, line_of: &dyn Fn(&str, &[f32], &[f32], u32) -> String) -> Result<StemFigures, String> {
    let (l, r, sr) = crate::mix_check::read_stereo(mix)?;
    let mut b = Builder::new(&l, &r, sr, bars);
    let (mut sl, mut sr_) = (Vec::new(), Vec::new());
    for p in crate::mix_check::stem_files(stems) {
        let Some(mut stem) = crate::mix_check::Stem::open(&p) else { continue };
        let frames = stem.frames;
        stem.read(0, frames, &mut sl, &mut sr_);
        let name = stem.name.clone();
        let line = line_of(&name, &sl, &sr_, stem.sr);
        b.add(&name, &sl, &sr_, line);
    }
    Ok(b.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mix_check::{add_stems, check_file};
    use std::collections::{HashMap, HashSet};

    const SR: u32 = 48000;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("stem-figures-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write(p: &Path, l: &[f32], r: &[f32]) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let spec = hound::WavSpec { channels: 2, sample_rate: SR, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(p, spec).unwrap();
        for (a, b) in l.iter().zip(r) {
            w.write_sample((*a * 8388607.0) as i32).unwrap();
            w.write_sample((*b * 8388607.0) as i32).unwrap();
        }
        w.finalize().unwrap();
    }

    /// A harsh lead, a kick and a quiet pad, 8 s, and their sum pushed up as the mix.
    fn render(d: &Path) -> (PathBuf, PathBuf) {
        let n = SR as usize * 8;
        let t = |i: usize| i as f64 / SR as f64;
        let tau = std::f64::consts::TAU;
        let kick: Vec<f32> = (0..n).map(|i| (0.6 * (-((i % 24000) as f64 / SR as f64) * 14.0).exp() * (tau * 55.0 * t(i)).sin()) as f32).collect();
        let lead: Vec<f32> = (0..n).map(|i| (0.25 * (tau * 3100.0 * t(i)).sin() + 0.2 * (tau * 3900.0 * t(i)).sin()) as f32).collect();
        let lead_r: Vec<f32> = lead.iter().map(|v| v * 0.6).collect();
        let pad: Vec<f32> = (0..n).map(|i| (0.02 * (tau * 440.0 * t(i)).sin()) as f32).collect();
        let stems = d.join("t_all_stems");
        write(&stems.join("kick.wav"), &kick, &kick);
        write(&stems.join("lead.wav"), &lead, &lead_r);
        write(&stems.join("pad.wav"), &pad, &pad);
        let mix_l: Vec<f32> = (0..n).map(|i| (kick[i] + lead[i] + pad[i]).clamp(-1.0, 1.0)).collect();
        let mix_r: Vec<f32> = (0..n).map(|i| (kick[i] + lead_r[i] + pad[i]).clamp(-1.0, 1.0)).collect();
        let mix = d.join("t_all.wav");
        write(&mix, &mix_l, &mix_r);
        (mix, stems)
    }

    fn bars() -> Bars {
        Bars { first: 1, starts: (0..=4).map(|b| b as f64 * 2.0).collect() }
    }

    #[test]
    fn figures_read_back_as_they_were_written() {
        let d = scratch("roundtrip");
        let (mix, stems) = render(&d);
        let f = of_folder(&mix, &stems, Some(&bars()), &|name, l, _, _| format!("{name}: {} frames", l.len())).unwrap();
        assert_eq!(f.stems.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["kick", "lead", "pad"]);
        assert_eq!(f.stems[0].line, format!("kick: {} frames", SR as usize * 8));
        f.save(&stems).unwrap();
        assert_eq!(StemFigures::load(&stems), Some(f));
        // the figures are the folder's only file
        let names: Vec<String> = std::fs::read_dir(&stems).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names, [FILE]);
        assert!(std::fs::metadata(stems.join(FILE)).unwrap().len() < 200_000);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn every_check_reads_the_same_from_the_figures_as_from_the_wavs() {
        let d = scratch("same");
        let (mix, stems) = render(&d);
        let b = bars();
        let (stated, plain) = (HashMap::new(), HashSet::new());
        let from_wavs = (
            check_file(&mix, Some(&stems), Some(&b)).unwrap(),
            crate::stem_balance::check(&stems, Some(&b), &stated, &plain).into_iter().map(|f| f.problem).collect::<Vec<_>>(),
            crate::stem_balance::fullness_line(&stems, Some(&b), &stated, &plain),
            format!("{:?}", crate::song_sound::listen(&mix, Some(&stems), Some(&b), &stated, &plain).unwrap().stems.iter().map(|s| (s.name.clone(), s.bands, s.width)).collect::<Vec<_>>()),
        );
        assert!(from_wavs.0.iter().any(|p| p.track.is_some()), "the test needs a problem with a track: {:?}", from_wavs.0);
        of_folder(&mix, &stems, Some(&b), &|_, _, _, _| String::new()).unwrap().save(&stems).unwrap();
        assert!(StemFigures::in_folder(&stems) && crate::mix_check::stem_files(&stems).is_empty());
        let from_figures = (
            check_file(&mix, Some(&stems), Some(&b)).unwrap(),
            crate::stem_balance::check(&stems, Some(&b), &stated, &plain).into_iter().map(|f| f.problem).collect::<Vec<_>>(),
            crate::stem_balance::fullness_line(&stems, Some(&b), &stated, &plain),
            format!("{:?}", crate::song_sound::listen(&mix, Some(&stems), Some(&b), &stated, &plain).unwrap().stems.iter().map(|s| (s.name.clone(), s.bands, s.width)).collect::<Vec<_>>()),
        );
        assert_eq!(from_wavs, from_figures);
        // the tracks to read are still chosen when the figures are read
        let only: HashSet<String> = ["kick".to_string()].into_iter().collect();
        let heard = crate::song_sound::listen(&mix, Some(&stems), Some(&b), &stated, &only).unwrap();
        assert_eq!(heard.stems.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["kick"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn figures_of_another_mix_and_a_broken_file_say_nothing() {
        let d = scratch("other");
        let (mix, stems) = render(&d);
        of_folder(&mix, &stems, None, &|_, _, _, _| String::new()).unwrap().save(&stems).unwrap();
        // a mix of another length: no track is named and nothing is added
        let (l, r, sr) = crate::mix_check::read_stereo(&mix).unwrap();
        let half = l.len() / 2;
        let mut problems = check(&l[..half], &r[..half], sr, None);
        let before = problems.clone();
        add_stems(&mut problems, &l[..half], &r[..half], sr, &stems, None);
        assert_eq!(problems, before);
        // a file cut short reads as no figures, and the folder as one with no stems
        let f = stems.join(FILE);
        let bytes = std::fs::read(&f).unwrap();
        std::fs::write(&f, &bytes[..bytes.len() / 2]).unwrap();
        assert_eq!(StemFigures::load(&stems), None);
        assert!(crate::stem_balance::check(&stems, None, &HashMap::new(), &HashSet::new()).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
