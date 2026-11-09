//! Export audio on the Rust renderer (`music_model::export`, docs/app_shell.md File > Export
//! audio...): one render of the range, then the mix, the stems and the measure report.
//!
//! Every file is written into a work folder inside the destination (`.export-<id>`) and moved to
//! its final name only after all of them were written, so a cancel or an error leaves no half
//! written file under a final name. The work folder is removed on every way out.

use super::{flac, mp3, ogg, RustRenderer};
use crate::measure::measure_lines;
use crate::render::{render_song_ctl, RenderRequest, Rendered, CANCELLED};
use crate::samples::{write_wav_at, SR};
use music_model::export::{ExportCtl, ExportError, ExportReport, ExportSpec, Format, Resolved, Stems};
use music_model::py;
use music_model::song::Song;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Where the export's progress sits in 0 to 1: the render, the measure, the files.
const RENDER_END: f64 = 0.6;
const CHECK_END: f64 = 0.7;
const WRITE_END: f64 = 0.97;

fn failed<T>(m: impl Into<String>) -> Result<T, ExportError> {
    Err(ExportError::Failed(m.into()))
}

/// The start of the file names of an export of bars `first..=last`: the name alone for the whole
/// song, the name and the section when the bars are exactly a section, else the name and bars.
pub fn file_base(song: &Song, name: &str, first: i64, last: i64) -> String {
    let name = clean(if name.is_empty() { "song" } else { name });
    if first == 1 && last == song.info.bars {
        name
    } else if let Some(s) = song.info.sections.iter().find(|s| s.bars == [first, last]) {
        format!("{name}_{}", clean(&s.name))
    } else {
        format!("{name}_bars_{first}-{last}")
    }
}

/// A name safe as a file name on Windows.
fn clean(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let t = t.trim().trim_end_matches('.').to_string();
    if t.is_empty() {
        "_".into()
    } else {
        t
    }
}

/// The folder the files are written in first, removed when it goes out of scope.
struct Work(PathBuf);

impl Work {
    fn new(dir: &Path) -> Result<Work, ExportError> {
        static N: AtomicU64 = AtomicU64::new(0);
        if dir.as_os_str().is_empty() {
            return failed("Choose a folder.");
        }
        std::fs::create_dir_all(dir).map_err(|e| ExportError::Failed(format!("Can't write to {}: {e}", dir.display())))?;
        let w = dir.join(format!(".export-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&w).map_err(|e| ExportError::Failed(format!("Can't write to {}: {e}", dir.display())))?;
        Ok(Work(w))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The channels at `rate`: the same slices at the render's rate, else resampled with
/// `resample::resample_poly` (the project's offline resampler: Kaiser-windowed polyphase in f64,
/// the filter delay removed, so the length is exactly `ceil(frames * rate / 48000)`).
fn at_rate(y: [&[f32]; 2], rate: u32, stop: &dyn Fn() -> bool) -> Result<[Vec<f32>; 2], ExportError> {
    let mut out: [Vec<f32>; 2] = [vec![], vec![]];
    for (o, x) in out.iter_mut().zip(y) {
        if stop() {
            return Err(ExportError::Cancelled);
        }
        if x.is_empty() {
            continue;
        }
        let xd: Vec<f64> = x.iter().map(|v| *v as f64).collect();
        *o = crate::resample::resample_poly(&xd, rate as usize, SR as usize).into_iter().map(|v| v as f32).collect();
    }
    Ok(out)
}

/// One channel with triangular (TPDF) dither for 16 bits: two uniform draws of one least
/// significant bit each, summed, added before the cut. A half bit is added too, so the cut
/// (which rounds down, `samples::quantize`) rounds to the nearest instead. The generator is fixed
/// per channel, so the same audio gives the same file.
pub(crate) fn dither16(x: &[f32], channel: u64) -> Vec<f32> {
    const LSB: f64 = 1.0 / 32768.0;
    let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ channel.wrapping_mul(0xD1B5_4A32_D192_ED03);
    let mut next = || {
        // splitmix64
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        z
    };
    x.iter()
        .map(|v| {
            let r = next();
            let u1 = (r >> 32) as f64 / 4294967296.0;
            let u2 = (r & 0xFFFF_FFFF) as f64 / 4294967296.0;
            (*v as f64 + (u1 + u2 - 1.0 + 0.5) * LSB) as f32
        })
        .collect()
}

/// The channels as an audio file in `path`, at the rate and with the options of `o`. The order
/// is: resample, dither, cut to the file's bits.
fn write_audio(path: &Path, y: [&[f32]; 2], format: Format, o: Resolved, stop: &dyn Fn() -> bool) -> Result<(), ExportError> {
    let at = |e: String| ExportError::Failed(format!("Can't write {}: {e}", path.display()));
    let resampled;
    let y = if o.rate == SR {
        y
    } else {
        resampled = at_rate(y, o.rate, stop)?;
        [&resampled[0][..], &resampled[1][..]]
    };
    match format {
        Format::Wav16 => {
            if o.dither {
                let d = [dither16(y[0], 0), dither16(y[1], 1)];
                write_wav_at(path, [&d[0], &d[1]], 16, o.rate).map_err(at)
            } else {
                write_wav_at(path, y, 16, o.rate).map_err(at)
            }
        }
        Format::Wav24 => write_wav_at(path, y, 24, o.rate).map_err(at),
        Format::Wav32f => write_wav_float(path, y, o.rate).map_err(at),
        Format::Mp3 => {
            let bytes = mp3::encode_with(y[0], y[1], o.rate, o.kbps, stop).map_err(|e| if e == mp3::CANCELLED { ExportError::Cancelled } else { at(e) })?;
            std::fs::write(path, bytes).map_err(|e| at(e.to_string()))
        }
        Format::Flac => {
            let bytes = flac::encode(y[0], y[1], o.rate, stop).map_err(|e| if e == flac::CANCELLED { ExportError::Cancelled } else { at(e) })?;
            std::fs::write(path, bytes).map_err(|e| at(e.to_string()))
        }
        Format::Ogg => {
            let bytes = ogg::encode(y[0], y[1], o.rate, stop).map_err(|e| if e == ogg::CANCELLED { ExportError::Cancelled } else { at(e) })?;
            std::fs::write(path, bytes).map_err(|e| at(e.to_string()))
        }
        // a MIDI file is written from the song (core session), never from rendered audio
        Format::Midi => Err(at("a MIDI file has no audio".into())),
    }
}

/// A 32-bit float WAV with the plain header libsndfile writes for it (format tag 3, a `fact`
/// chunk with the frame count). `write_wav`'s float file uses the extensible header, which some
/// programs don't read.
fn write_wav_float(path: &Path, y: [&[f32]; 2], rate: u32) -> Result<(), String> {
    let n = y[0].len().min(y[1].len());
    let data = n * 8;
    if data + 48 > u32::MAX as usize {
        return Err("it is too long for a WAV file".into());
    }
    let mut out = Vec::with_capacity(data + 48);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((data + 40) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 8).to_le_bytes());
    out.extend_from_slice(&8u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"fact");
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&(n as u32).to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data as u32).to_le_bytes());
    for i in 0..n {
        out.extend_from_slice(&y[0][i].to_le_bytes());
        out.extend_from_slice(&y[1][i].to_le_bytes());
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, out).map_err(|e| e.to_string())
}

/// The stems to write: (file name stem, audio), in track order.
fn stems_of<'a>(song: &Song, r: &'a Rendered, which: Stems) -> Vec<(String, &'a [Vec<f32>; 2])> {
    let mut used: Vec<String> = vec![];
    let mut out = vec![];
    for t in &song.tracks {
        let wanted = match which {
            Stems::None => false,
            Stems::Tracks => true,
            Stems::Outputs => t.kind == "return" || t.group.is_empty(),
        };
        let Some(x) = r.stems.get(&t.name).filter(|_| wanted) else { continue };
        let mut n = clean(&t.name);
        while used.iter().any(|u| u.eq_ignore_ascii_case(&n)) {
            n.push('_');
        }
        used.push(n.clone());
        out.push((n, x));
    }
    out
}

/// The lines `render` prints, for the top of the report.
fn figures(r: &Rendered, first: i64, last: i64, dir: &Path, took_s: f64) -> Vec<String> {
    let m = r.master.clone().unwrap_or_default();
    vec![
        format!("exported bars {first}-{last} ({} s) in {} s -> {}", py::f(r.audio[0].len() as f64 / SR as f64, 1), py::f(took_s, 1), dir.display()),
        format!(
            "before master: {} LUFS, peak {} dBFS | master: gain {} dB, limiter {} dB, bus clipper {} dB over on {}% of samples",
            py::f(r.premaster_lufs, 1),
            py::pf(r.premaster_peak, 1),
            py::pf(m.gain_db, 1),
            py::f(m.limiter_gr_db, 1),
            py::f(m.clip_over_db, 1),
            py::f(m.clipped_samples_pct, 1)
        ),
        format!("final: {} LUFS (target {}), true peak {} dBTP", py::f(r.lufs, 1), py::g(m.target_lufs), py::f(r.true_peak, 1)),
    ]
}

/// Move `from` to `to`, replacing a file there.
fn put(from: &Path, to: &Path) -> Result<(), ExportError> {
    std::fs::rename(from, to).map_err(|e| ExportError::Failed(format!("Can't replace {}: {e}. Close it in the program that has it open.", to.display())))
}

/// Make `dir/<stems folder>` the folder with the new stems. An old folder of ours (only audio
/// files) goes first, so stems of tracks the song no longer has don't stay.
fn put_stems(from: &Path, to: &Path) -> Result<(), ExportError> {
    if to.is_dir() {
        let ours = std::fs::read_dir(to).map(|d| d.flatten().all(|e| e.path().extension().is_some_and(|x| ["wav", "mp3", "flac", "ogg"].iter().any(|k| x == *k)))).unwrap_or(false);
        if ours {
            let _ = std::fs::remove_dir_all(to);
        }
    }
    if !to.exists() {
        return std::fs::rename(from, to).map_err(|e| ExportError::Failed(format!("Can't write {}: {e}", to.display())));
    }
    // a folder with other files in it: put the stems in it one by one
    for e in std::fs::read_dir(from).map_err(|e| ExportError::Failed(e.to_string()))?.flatten() {
        put(&e.path(), &to.join(e.file_name()))?;
    }
    Ok(())
}

impl RustRenderer {
    /// Export bars `spec.first..=spec.last` to `spec.dir`: the mix as `<base>.wav` (or `.mp3`, `.flac`, `.ogg`),
    /// the stems in `<base>_stems\`, and the measure report as `<base>_report.txt`. See
    /// `music_model::export`.
    pub fn export_audio(&mut self, song: &Song, spec: &ExportSpec, ctl: &mut dyn ExportCtl) -> Result<ExportReport, ExportError> {
        let t0 = Instant::now();
        let o = spec.options.resolve(spec.format).map_err(ExportError::Failed)?;
        song.need_tempo().map_err(ExportError::Failed)?;
        if !(1 <= spec.first && spec.first <= spec.last && spec.last <= song.info.bars) {
            return failed(format!("Bars {}-{} are outside the song, which has bars 1-{}.", spec.first, spec.last, song.info.bars));
        }
        if ctl.cancelled() {
            return Err(ExportError::Cancelled);
        }
        let work = Work::new(&spec.dir)?;
        let base = file_base(song, &spec.name, spec.first, spec.last);
        let ext = spec.format.extension();
        ctl.progress("Rendering", 0.0);

        // every track's stem is kept: the measure report needs them whatever stems are written
        let req = RenderRequest { first: spec.first, last: spec.last, stems: true, master: true };
        let mut sent = -1.0f64;
        let r = {
            let mut hook = |share: f64| {
                let at = share * RENDER_END;
                if at - sent >= 0.002 {
                    sent = at;
                    ctl.progress("Rendering", at);
                }
                !ctl.cancelled()
            };
            render_song_ctl(song, self.samples.as_mut(), &self.cfg, &req, self.cache.as_mut(), &mut hook)
        }
        .map_err(|e| if e == CANCELLED { ExportError::Cancelled } else { ExportError::Failed(e) })?;
        if ctl.cancelled() {
            return Err(ExportError::Cancelled);
        }

        ctl.progress("Checking", RENDER_END);
        let mut lines = figures(&r, spec.first, spec.last, &spec.dir, t0.elapsed().as_secs_f64());
        let mut measure_error = None;
        let mut problems = 0;
        match measure_lines(song, spec.first, spec.last, &r, self.samples.as_mut(), &self.mcfg) {
            Ok(m) => {
                if let Some(p) = m.iter().find(|l| l.starts_with("problems (")) {
                    problems = p.trim_start_matches("problems (").split(')').next().and_then(|n| n.parse().ok()).unwrap_or(1);
                }
                lines.push(String::new());
                lines.extend(m);
            }
            Err(e) => {
                lines.push(String::new());
                lines.push(format!("measure failed: {e}"));
                measure_error = Some(e);
            }
        }
        if ctl.cancelled() {
            return Err(ExportError::Cancelled);
        }

        // write everything into the work folder
        let stems = stems_of(song, &r, spec.stems);
        let total = 2 + stems.len();
        let mut done = 0;
        let step = |ctl: &mut dyn ExportCtl, done: &mut usize| -> Result<(), ExportError> {
            if ctl.cancelled() {
                return Err(ExportError::Cancelled);
            }
            ctl.progress("Writing", CHECK_END + (WRITE_END - CHECK_END) * *done as f64 / total as f64);
            *done += 1;
            Ok(())
        };
        step(ctl, &mut done)?;
        let mix_tmp = work.0.join(format!("{base}.{ext}"));
        write_audio(&mix_tmp, [&r.audio[0], &r.audio[1]], spec.format, o, &|| ctl.cancelled())?;
        let stems_tmp = work.0.join(format!("{base}_stems"));
        for (name, x) in &stems {
            step(ctl, &mut done)?;
            std::fs::create_dir_all(&stems_tmp).map_err(|e| ExportError::Failed(format!("Can't write {}: {e}", stems_tmp.display())))?;
            write_audio(&stems_tmp.join(format!("{name}.{ext}")), [&x[0], &x[1]], spec.format, o, &|| ctl.cancelled())?;
        }
        step(ctl, &mut done)?;
        let report_tmp = work.0.join(format!("{base}_report.txt"));
        let mut text = lines.join("\n");
        text.push('\n');
        std::fs::write(&report_tmp, text).map_err(|e| ExportError::Failed(format!("Can't write {}: {e}", report_tmp.display())))?;
        if ctl.cancelled() {
            return Err(ExportError::Cancelled);
        }

        // the files get their names; from here a cancel waits for the end
        ctl.progress("Writing", WRITE_END);
        let mut files = vec![];
        let mix = spec.dir.join(format!("{base}.{ext}"));
        put(&mix_tmp, &mix)?;
        files.push(mix);
        if !stems.is_empty() {
            let to = spec.dir.join(format!("{base}_stems"));
            put_stems(&stems_tmp, &to)?;
            files.extend(stems.iter().map(|(n, _)| to.join(format!("{n}.{ext}"))));
        }
        let report = spec.dir.join(format!("{base}_report.txt"));
        put(&report_tmp, &report)?;
        files.push(report);
        ctl.progress("Done", 1.0);
        Ok(ExportReport {
            folder: spec.dir.clone(),
            files,
            first: spec.first,
            last: spec.last,
            audio_s: r.audio[0].len() as f64 / SR as f64,
            took_s: t0.elapsed().as_secs_f64(),
            lufs: r.lufs,
            true_peak: r.true_peak,
            lines,
            problems,
            measure_error,
            notes: vec![],
        })
    }
}
