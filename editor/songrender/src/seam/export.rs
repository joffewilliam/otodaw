//! Export audio on the Rust renderer (`music_model::export`, docs/app_shell.md File > Export
//! audio...): one render of the range, then the mix, the stems and the measure report.
//!
//! Every file is written into a work folder inside the destination (`.export-<id>`) and moved to
//! its final name only after all of them were written, so a cancel or an error leaves no half
//! written file under a final name. The work folder is removed on every way out.

use super::{flac, mp3, ogg, RustRenderer};
use crate::master::{a2db, db2a, CEILING_DBTP};
use crate::measure::measure_lines;
use crate::resample::true_peak_db;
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

/// The channels at `rate`, resampled from the render's rate with `resample::Poly::hq` (the
/// high-quality offline converter: flat to 20 kHz, 120 dB down from the lower Nyquist, in f64,
/// the filter delay removed, so the length is exactly `ceil(frames * rate / 48000)`).
fn at_rate(y: [&[f32]; 2], rate: u32, stop: &dyn Fn() -> bool) -> Result<[Vec<f32>; 2], ExportError> {
    let conv = crate::resample::Poly::hq(SR as usize, rate as usize, y[0].len());
    let mut out: [Vec<f32>; 2] = [vec![], vec![]];
    for (o, x) in out.iter_mut().zip(y) {
        if stop() {
            return Err(ExportError::Cancelled);
        }
        if x.is_empty() {
            continue;
        }
        let xd: Vec<f64> = x.iter().map(|v| *v as f64).collect();
        *o = conv.run(&xd).into_iter().map(|v| v as f32).collect();
    }
    Ok(out)
}

/// A number that depends only on the file's name inside the export (`song.wav`,
/// `song_stems/Bass.wav`): the start of that file's dither, so the mix and each stem get their
/// own noise, and the same export gives the same bytes again. FNV-1a, 64 bits.
pub(crate) fn name_seed(name: &str) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for b in name.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// One channel with triangular (TPDF) dither for 16 bits: two uniform draws of one least
/// significant bit each, summed, added before the cut (which rounds to the nearest,
/// `samples::quantize`). The generator starts from the channel and `seed` (`name_seed` of the
/// file), so the same audio under the same name gives the same file, and two files or two
/// channels never share their noise.
pub(crate) fn dither16(x: &[f32], channel: u64, seed: u64) -> Vec<f32> {
    const LSB: f64 = 1.0 / 32768.0;
    let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ channel.wrapping_mul(0xD1B5_4A32_D192_ED03) ^ seed.rotate_left(17).wrapping_mul(0x2545_F491_4F6C_DD1D);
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
            (*v as f64 + (u1 + u2 - 1.0) * LSB) as f32
        })
        .collect()
}

/// The channels (already at the file's rate) as the bytes of an MP3 or Ogg Vorbis file.
fn encode_lossy(y: [&[f32]; 2], format: Format, o: Resolved, stop: &dyn Fn() -> bool) -> Result<Vec<u8>, ExportError> {
    let r = match format {
        Format::Mp3 => mp3::encode_with(y[0], y[1], o.rate, o.kbps, stop).map_err(|e| (e == mp3::CANCELLED, e)),
        _ => ogg::encode(y[0], y[1], o.rate, stop).map_err(|e| (e == ogg::CANCELLED, e)),
    };
    r.map_err(|(cancelled, e)| if cancelled { ExportError::Cancelled } else { ExportError::Failed(e) })
}

/// The audio a player gets from the bytes of an MP3 or Ogg Vorbis file, as floats (so what goes
/// over full scale shows).
pub(crate) fn decode_lossy(bytes: &[u8], format: Format) -> Result<[Vec<f32>; 2], String> {
    if format == Format::Mp3 {
        let (mut ch, _) = crate::edits::decode::mp3(bytes)?;
        if ch.len() < 2 {
            return Err("MP3: not stereo".into());
        }
        let r = ch.swap_remove(1);
        return Ok([ch.swap_remove(0), r]);
    }
    let mut dec = vorbis_rs::VorbisDecoder::new(std::io::Cursor::new(bytes.to_vec())).map_err(|e| format!("ogg: {e}"))?;
    let mut out: [Vec<f32>; 2] = [vec![], vec![]];
    while let Some(block) = dec.decode_audio_block().map_err(|e| format!("ogg: {e}"))? {
        let s = block.samples();
        if s.len() < 2 {
            return Err("ogg: not stereo".into());
        }
        out[0].extend_from_slice(s[0]);
        out[1].extend_from_slice(s[1]);
    }
    Ok(out)
}

/// How often a lossy mix is encoded again at a lower level before the last try is kept.
const LOSSY_TRIES: usize = 6;

/// What the mix's file holds, after the change of rate and the encode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MixFile {
    /// True peak of the file's audio (of the decoded audio for MP3 and Ogg Vorbis), dBTP.
    pub true_peak: f64,
    /// The level change that kept it under the ceiling, dB (0 or lower).
    pub trim_db: f64,
}

/// `y` times the gain `db`.
fn gained(y: [&[f32]; 2], db: f64) -> [Vec<f32>; 2] {
    let g = db2a(db);
    [y[0].iter().map(|v| (*v as f64 * g) as f32).collect(), y[1].iter().map(|v| (*v as f64 * g) as f32).collect()]
}

/// The mix as an audio file in `path`, at the rate and with the options of `o`. The order is:
/// resample, true peak under the master's ceiling, dither, cut to the file's bits.
///
/// A change of rate moves the peaks between the samples, and a lossy encode adds its own (an
/// MP3 at 128 kbps decoded 2 dB over the audio it was made from), so the true peak is measured
/// again on what the file holds: the resampled audio, or for MP3 and Ogg Vorbis the file decoded.
/// Over the ceiling (`master::CEILING_DBTP`), the level is lowered by the excess and, for a
/// lossy file, encoded and checked again, at most `LOSSY_TRIES` times.
pub(crate) fn write_mix(path: &Path, y: [&[f32]; 2], format: Format, o: Resolved, seed: u64, stop: &dyn Fn() -> bool) -> Result<MixFile, ExportError> {
    let at = |e: String| ExportError::Failed(format!("Can't write {}: {e}", path.display()));
    let resampled;
    let y = if o.rate == SR {
        y
    } else {
        resampled = at_rate(y, o.rate, stop)?;
        [&resampled[0][..], &resampled[1][..]]
    };
    let mut true_peak = true_peak_db(y);
    let mut trim_db = 0.0;
    if true_peak > CEILING_DBTP {
        trim_db = CEILING_DBTP - true_peak - 0.01;
        true_peak += trim_db;
    }
    if !matches!(format, Format::Mp3 | Format::Ogg) {
        let lowered;
        let y = if trim_db < 0.0 {
            lowered = gained(y, trim_db);
            [&lowered[0][..], &lowered[1][..]]
        } else {
            y
        };
        write_audio_at_rate(path, y, format, o, seed, stop)?;
        return Ok(MixFile { true_peak, trim_db });
    }
    for attempt in 1..=LOSSY_TRIES {
        let lowered;
        let cur = if trim_db < 0.0 {
            lowered = gained(y, trim_db);
            [&lowered[0][..], &lowered[1][..]]
        } else {
            y
        };
        let bytes = encode_lossy(cur, format, o, stop).map_err(|e| match e {
            ExportError::Failed(m) => at(m),
            e => e,
        })?;
        if stop() {
            return Err(ExportError::Cancelled);
        }
        let dec = decode_lossy(&bytes, format).map_err(at)?;
        true_peak = true_peak_db([&dec[0], &dec[1]]);
        if true_peak <= CEILING_DBTP || attempt == LOSSY_TRIES {
            std::fs::write(path, bytes).map_err(|e| at(e.to_string()))?;
            break;
        }
        // the encoder's overshoot changes a little with the level: aim a little under
        trim_db -= true_peak - CEILING_DBTP + 0.1;
    }
    Ok(MixFile { true_peak, trim_db })
}

/// The channels as an audio file in `path`, at the rate and with the options of `o`, at the
/// level they have (a stem). The order is: resample, dither, cut to the file's bits. -> the
/// sample peak of the audio at the file's rate (linear), before the cut.
fn write_audio(path: &Path, y: [&[f32]; 2], format: Format, o: Resolved, seed: u64, stop: &dyn Fn() -> bool) -> Result<f32, ExportError> {
    let resampled;
    let y = if o.rate == SR {
        y
    } else {
        resampled = at_rate(y, o.rate, stop)?;
        [&resampled[0][..], &resampled[1][..]]
    };
    write_audio_at_rate(path, y, format, o, seed, stop)?;
    Ok(crate::master::peak(y))
}

/// `write_audio` for channels already at the file's rate.
fn write_audio_at_rate(path: &Path, y: [&[f32]; 2], format: Format, o: Resolved, seed: u64, stop: &dyn Fn() -> bool) -> Result<(), ExportError> {
    let at = |e: String| ExportError::Failed(format!("Can't write {}: {e}", path.display()));
    match format {
        Format::Wav16 => {
            if o.dither {
                let d = [dither16(y[0], 0, seed), dither16(y[1], 1, seed)];
                write_wav_at(path, [&d[0], &d[1]], 16, o.rate).map_err(at)
            } else {
                write_wav_at(path, y, 16, o.rate).map_err(at)
            }
        }
        Format::Wav24 => write_wav_at(path, y, 24, o.rate).map_err(at),
        Format::Wav32f => write_wav_float(path, y, o.rate).map_err(at),
        Format::Mp3 | Format::Ogg => {
            let bytes = encode_lossy(y, format, o, stop).map_err(|e| match e {
                ExportError::Failed(m) => at(m),
                e => e,
            })?;
            std::fs::write(path, bytes).map_err(|e| at(e.to_string()))
        }
        Format::Flac => {
            let bytes = flac::encode(y[0], y[1], o.rate, stop).map_err(|e| if e == flac::CANCELLED { ExportError::Cancelled } else { at(e) })?;
            std::fs::write(path, bytes).map_err(|e| at(e.to_string()))
        }
        // a MIDI file is written from the song (core session), never from rendered audio
        Format::Midi => Err(at("a MIDI file has no audio".into())),
    }
}

/// The start and the end of the line that says an integer stem clips. `clip_warnings` finds the
/// lines by them.
const CLIP_LINE: (&str, &str) = ("Stem \"", " dB.");
const CLIP_MID: &str = "\" clips by ";

/// The line for a stem whose peak is `over_db` over full scale in a file of whole numbers.
fn clip_line(stem: &str, over_db: f64) -> String {
    format!("{}{stem}{CLIP_MID}{}{}", CLIP_LINE.0, py::f(over_db, 1), CLIP_LINE.1)
}

/// The lines of an export's report (`ExportReport::lines`) that say a stem clips, for a caller
/// that shows them to the user. Stems are taken before the master, so a loud track can be over
/// full scale; a 16-bit or 24-bit WAV and a FLAC cut it off there.
pub fn clip_warnings(lines: &[String]) -> Vec<String> {
    lines.iter().filter(|l| l.starts_with(CLIP_LINE.0) && l.ends_with(CLIP_LINE.1) && l.contains(CLIP_MID)).cloned().collect()
}

/// Whether a file of this format holds whole numbers, which stop at full scale.
fn is_integer(format: Format) -> bool {
    matches!(format, Format::Wav16 | Format::Wav24 | Format::Flac)
}

/// The report's lines about the stems: every stem's peak, then a line for each one that clips
/// in the file (`peaks`: name and linear sample peak at the file's rate, in track order).
fn stem_lines(peaks: &[(String, f32)], format: Format) -> Vec<String> {
    if peaks.is_empty() {
        return vec![];
    }
    let db = |p: f32| a2db(p as f64);
    let list: Vec<String> = peaks.iter().map(|(n, p)| format!("{n} {}", py::pf(db(*p), 1))).collect();
    let mut out = vec![format!("stem peaks (dBFS): {}", list.join(", "))];
    if is_integer(format) {
        // the largest whole number is one step under full scale, so full scale itself is cut too;
        // a peak that rounds to 0.0 dB over is not worth a line
        out.extend(peaks.iter().filter(|(_, p)| db(*p) >= 0.05).map(|(n, p)| clip_line(n, db(*p))));
    }
    out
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

/// The level at the end of a loop's tail under which the cut is not heard, dBFS.
const LOOP_QUIET_DB: f64 = -60.0;

/// How many lines `figures` gives.
const FIGURE_LINES: usize = 3;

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
    /// `music_model::export`. With `spec.loop_tail_s`, the files are a seamless loop
    /// (`crate::looped`) and their names end in `_loop`.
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
        let mut base = file_base(song, &spec.name, spec.first, spec.last);
        if spec.loop_tail_s.is_some() {
            base.push_str("_loop");
        }
        let ext = spec.format.extension();
        ctl.progress("Rendering", 0.0);

        // every track's stem is kept: the measure report needs them whatever stems are written
        let req = RenderRequest { first: spec.first, last: spec.last, stems: true, master: true };
        let mut sent = -1.0f64;
        let mut looped = None;
        let r = {
            let mut hook = |share: f64| {
                let at = share * RENDER_END;
                if at - sent >= 0.002 {
                    sent = at;
                    ctl.progress("Rendering", at);
                }
                !ctl.cancelled()
            };
            match spec.loop_tail_s {
                Some(tail) => crate::looped::render_loop(song, self.samples.as_mut(), &self.cfg, spec.first, spec.last, tail, true, self.cache.as_mut(), &mut hook).map(|l| {
                    looped = Some((l.tail_s, l.end_db));
                    l.rendered
                }),
                None => render_song_ctl(song, self.samples.as_mut(), &self.cfg, &req, self.cache.as_mut(), &mut hook),
            }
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
        let mix_file = write_mix(&mix_tmp, [&r.audio[0], &r.audio[1]], spec.format, o, name_seed(&format!("{base}.{ext}")), &|| ctl.cancelled())?;
        let stems_tmp = work.0.join(format!("{base}_stems"));
        let mut stem_peaks = vec![];
        for (name, x) in &stems {
            step(ctl, &mut done)?;
            std::fs::create_dir_all(&stems_tmp).map_err(|e| ExportError::Failed(format!("Can't write {}: {e}", stems_tmp.display())))?;
            let seed = name_seed(&format!("{base}_stems/{name}.{ext}"));
            let peak = write_audio(&stems_tmp.join(format!("{name}.{ext}")), [&x[0], &x[1]], spec.format, o, seed, &|| ctl.cancelled())?;
            stem_peaks.push((name.clone(), peak));
        }
        // the figures of the files go under the render's: they are known only now
        let mut file_lines = vec![];
        if let Some((tail_s, end_db)) = looped {
            let still = if end_db > LOOP_QUIET_DB { format!("; the sound is still at {} dBFS where the tail ends, so give it a longer one (loop=<seconds>)", py::f(end_db, 1)) } else { String::new() };
            file_lines.push(format!("loop: {} s after bar {} added onto the start{still}", py::f(tail_s, 1), spec.last));
        }
        if o.rate != SR || matches!(spec.format, Format::Mp3 | Format::Ogg) || mix_file.trim_db != 0.0 {
            let lowered = if mix_file.trim_db < 0.0 { format!(", level lowered {} dB to keep it under {} dBTP", py::f(-mix_file.trim_db, 2), py::g(CEILING_DBTP)) } else { String::new() };
            file_lines.push(format!("file: {} Hz, true peak {} dBTP{lowered}", o.rate, py::f(mix_file.true_peak, 2)));
        }
        file_lines.extend(stem_lines(&stem_peaks, spec.format));
        lines.splice(FIGURE_LINES..FIGURE_LINES, file_lines);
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
            // of the mix's file: the level change that kept it under the ceiling moves both
            lufs: r.lufs + mix_file.trim_db,
            true_peak: mix_file.true_peak,
            lines,
            problems,
            measure_error,
            notes: vec![],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::master::master_stage;
    use music_model::export::ExportOptions;

    fn lcg(s: &mut u64) -> f32 {
        *s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*s >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }

    /// 4 s of a dense mix (a noise bed, a bass tone, a kick, a square, hats), mastered loud, so
    /// it sits at the master's ceiling with a lot in the top of the band.
    fn loud_mix() -> [Vec<f32>; 2] {
        let n = 4 * 48000;
        let mut seed = 7u64;
        let (mut l, mut r) = (vec![0f32; n], vec![0f32; n]);
        let (mut lp_l, mut lp_r) = (0f32, 0f32);
        for i in 0..n {
            let t = i as f64 / 48000.0;
            lp_l += 0.25 * (lcg(&mut seed) - lp_l);
            lp_r += 0.25 * (lcg(&mut seed) - lp_r);
            let bass = 0.4 * (2.0 * std::f64::consts::PI * 55.0 * t).sin() as f32;
            let ph = t % 0.4;
            let kick = (0.9 * (-ph * 18.0).exp() * (2.0 * std::f64::consts::PI * (50.0 + 120.0 * (-ph * 30.0).exp()) * ph).sin()) as f32;
            let sq = if (t * 440.0).fract() < 0.5 { 0.15 } else { -0.15 };
            let hat = if (t % 0.2) < 0.03 { 0.5 * lcg(&mut seed) } else { 0.0 };
            l[i] = 0.3 * lp_l + bass + kick + sq + hat;
            r[i] = 0.3 * lp_r + bass + kick - 0.5 * sq + hat;
        }
        let (y, _) = master_stage([&l, &r], -9.0);
        assert!(true_peak_db([&y[0], &y[1]]) <= CEILING_DBTP);
        y
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("songrender-write-mix-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn options(format: Format, rate: u32, kbps: Option<u32>) -> Resolved {
        ExportOptions { rate: Some(rate), dither: None, kbps }.resolve(format).unwrap()
    }

    fn read_wav(p: &Path) -> [Vec<f32>; 2] {
        let mut r = hound::WavReader::open(p).unwrap();
        let spec = r.spec();
        let all: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().map(|s| s.unwrap()).collect(),
            hound::SampleFormat::Int => {
                let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f64;
                r.samples::<i32>().map(|s| (s.unwrap() as f64 * scale) as f32).collect()
            }
        };
        [all.iter().step_by(2).copied().collect(), all.iter().skip(1).step_by(2).copied().collect()]
    }

    #[test]
    fn a_resampled_mix_stays_under_the_ceiling() {
        // the change of rate moves the peaks between the samples: -1.25 dBTP became -0.85
        let y = loud_mix();
        let dir = scratch("rate");
        for rate in [44100u32, 88200, 96000] {
            let plain = at_rate([&y[0], &y[1]], rate, &|| false).unwrap();
            let before = true_peak_db([&plain[0], &plain[1]]);
            let f = dir.join(format!("{rate}.wav"));
            let got = write_mix(&f, [&y[0], &y[1]], Format::Wav24, options(Format::Wav24, rate, None), 0, &|| false).unwrap();
            let back = read_wav(&f);
            let tp = true_peak_db([&back[0], &back[1]]);
            assert!(tp <= CEILING_DBTP, "{rate} Hz: the file is at {tp} dBTP");
            assert!((tp - got.true_peak).abs() < 0.005, "{rate} Hz: reported {} dBTP, the file has {tp}", got.true_peak);
            if before > CEILING_DBTP {
                assert!((got.trim_db - (CEILING_DBTP - before - 0.01)).abs() < 1e-9, "{rate} Hz: lowered {} dB for {before} dBTP", got.trim_db);
                assert!(tp > CEILING_DBTP - 0.03, "{rate} Hz: lowered too far, to {tp} dBTP");
            } else {
                assert_eq!(got.trim_db, 0.0, "{rate} Hz was at {before} dBTP");
            }
        }
        // this mix must need it at 44.1 kHz, or the test shows nothing
        let plain = at_rate([&y[0], &y[1]], 44100, &|| false).unwrap();
        assert!(true_peak_db([&plain[0], &plain[1]]) > CEILING_DBTP);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mix_under_the_ceiling_is_written_as_it_is() {
        let y = loud_mix();
        let dir = scratch("same");
        let f = dir.join("a.wav");
        let got = write_mix(&f, [&y[0], &y[1]], Format::Wav32f, options(Format::Wav32f, 48000, None), 0, &|| false).unwrap();
        assert_eq!(got, MixFile { true_peak: true_peak_db([&y[0], &y[1]]), trim_db: 0.0 });
        assert_eq!(read_wav(&f), y);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lossy_mix_decodes_under_the_ceiling() {
        // the encoders overshoot: this mix decoded at +1.98 dBTP as an MP3 at 128 kbps, +0.52 at
        // 192 kbps and +0.21 as Ogg Vorbis
        let y = loud_mix();
        let dir = scratch("lossy");
        for (format, rate, kbps) in [(Format::Mp3, 48000u32, Some(128u32)), (Format::Mp3, 44100, Some(192)), (Format::Mp3, 48000, Some(320)), (Format::Ogg, 48000, None), (Format::Ogg, 44100, None)] {
            let o = options(format, rate, kbps);
            let f = dir.join(format!("{rate}_{}.{}", o.kbps, format.extension()));
            let got = write_mix(&f, [&y[0], &y[1]], format, o, 0, &|| false).unwrap();
            let dec = decode_lossy(&std::fs::read(&f).unwrap(), format).unwrap();
            let tp = true_peak_db([&dec[0], &dec[1]]);
            assert!(tp <= CEILING_DBTP, "{format:?} {rate} Hz {kbps:?}: decodes at {tp} dBTP");
            assert_eq!(tp, got.true_peak, "{format:?} {rate} Hz {kbps:?}");
            assert!(got.trim_db < 0.0 && got.trim_db > -4.0, "{format:?} {rate} Hz {kbps:?}: lowered {} dB", got.trim_db);
            // not lowered much further than it had to be
            assert!(tp > CEILING_DBTP - 0.6, "{format:?} {rate} Hz {kbps:?}: decodes at {tp} dBTP");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_file_and_channel_has_its_own_dither() {
        let x = vec![0f32; 4096];
        let noise = |channel: u64, name: &str| dither16(&x, channel, name_seed(name));
        let a = noise(0, "song.wav");
        // the same name and channel: the same noise, so an export is the same bytes again
        assert_eq!(a, noise(0, "song.wav"));
        // another channel, another file, a stem with the mix's name: other noise, not related
        for other in [noise(1, "song.wav"), noise(0, "song_stems/Bass.wav"), noise(0, "song_stems/Drums.wav"), noise(0, "song_stems/song.wav")] {
            assert_ne!(a, other);
            let same = a.iter().zip(&other).filter(|(p, q)| p == q).count();
            assert!(same < 40, "{same} of 4096 samples are the same");
            let (mut dot, mut aa, mut bb) = (0f64, 0f64, 0f64);
            for (p, q) in a.iter().zip(&other) {
                dot += *p as f64 * *q as f64;
                aa += (*p as f64).powi(2);
                bb += (*q as f64).powi(2);
            }
            assert!((dot / (aa * bb).sqrt()).abs() < 0.06, "correlation {}", dot / (aa * bb).sqrt());
        }
        // triangular, two steps wide, no offset: the cut rounds to the nearest by itself
        let lsb = 1.0 / 32768.0;
        let mean = a.iter().map(|v| *v as f64).sum::<f64>() / a.len() as f64 / lsb;
        let rms = (a.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / a.len() as f64).sqrt() / lsb;
        assert!(mean.abs() < 0.03, "mean {mean} steps");
        assert!((rms - (1.0f64 / 6.0).sqrt()).abs() < 0.02, "rms {rms} steps");
        assert!(a.iter().all(|v| (*v as f64).abs() <= lsb));
    }

    #[test]
    fn a_stem_over_full_scale_gets_a_line_only_in_a_file_of_whole_numbers() {
        let peaks = vec![("Bass".to_string(), 1.3f32), ("Drums".to_string(), 0.5), ("Lead 2".to_string(), 1.0), ("Pad".to_string(), 1.004)];
        for format in [Format::Wav16, Format::Wav24, Format::Flac] {
            let lines = stem_lines(&peaks, format);
            assert_eq!(lines[0], "stem peaks (dBFS): Bass +2.3, Drums -6.0, Lead 2 +0.0, Pad +0.0");
            assert_eq!(lines[1..], ["Stem \"Bass\" clips by 2.3 dB.".to_string()], "{format:?}");
            assert_eq!(clip_warnings(&lines), lines[1..].to_vec());
        }
        for format in [Format::Wav32f, Format::Mp3, Format::Ogg] {
            let lines = stem_lines(&peaks, format);
            assert_eq!(lines.len(), 1, "{format:?}");
            assert!(clip_warnings(&lines).is_empty());
        }
        assert!(stem_lines(&[], Format::Wav24).is_empty());
        // other lines of a report are not warnings
        assert!(clip_warnings(&["final: -14.0 LUFS (target -14), true peak -1.0 dBTP".to_string(), String::new()]).is_empty());
    }
}
