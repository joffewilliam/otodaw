//! The `levels` tool's measurements: what the agent reads in place of hearing. The figures come
//! from the code that `render` and `measure` already use (`songrender::analysis`, `resample`,
//! `engine::loudness`, `songrender::measure::fft`); this file adds the band split, the stereo
//! figures and the clip count, and reads the files a render wrote.

use crate::browser::preview::decode_wav;
use engine::mix_check::{self, Bars};
pub use engine::mix_check::last_render;
use engine::song_sound::TrackFacts;
use engine::stem_balance;
use music_model::render_check::KeyCheck;
use std::collections::{HashMap, HashSet};
use songrender::analysis::{peak_db, rms_db, short_term_lufs};
use songrender::measure::fft::Rfft;
use songrender::resample::true_peak_db;
use std::path::{Path, PathBuf};

/// The bands the spectrum splits into: name and edges in Hz.
pub const BANDS: [(&str, f64, f64); 7] = [
    ("sub", 20.0, 60.0),
    ("bass", 60.0, 250.0),
    ("low mid", 250.0, 500.0),
    ("mid", 500.0, 2000.0),
    ("upper mid", 2000.0, 4000.0),
    ("presence", 4000.0, 8000.0),
    ("air", 8000.0, 20000.0),
];

/// A sample this close to full scale or over it counts as clipped.
const CLIP_AT: f32 = 0.9995;

const FFT: usize = 4096;
/// At most this many windows are read per file, spread over its length.
const MAX_WINDOWS: usize = 300;

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub name: String,
    pub seconds: f64,
    /// dBFS; -inf for silence.
    pub peak: f64,
    pub true_peak: f64,
    pub rms: f64,
    /// Integrated loudness; None when the file is silent or shorter than 0.4 s.
    pub lufs: Option<f64>,
    /// The loudest 3 s, ungated; None for silence.
    pub loudest: Option<f64>,
    /// Side level against mid and mid plus side, in percent: 0 is mono, 50 is two unrelated channels.
    pub width: f64,
    /// Left against right, -1 to 1.
    pub corr: f64,
    /// Share of the energy in each of `BANDS`, in percent.
    pub bands: [f64; 7],
    pub clipped: usize,
}

/// Measure one stereo signal.
pub fn analyse(name: &str, l: &[f32], r: &[f32], sr: u32) -> Report {
    let n = l.len().min(r.len());
    let (l, r) = (&l[..n], &r[..n]);
    let peak = peak_db([l, r]);
    let silent = !peak.is_finite() || peak < -120.0;
    let inter: Vec<f32> = l.iter().zip(r).flat_map(|(a, b)| [*a, *b]).collect();
    let lufs = Some(engine_lufs(&inter, sr)).filter(|v| v.is_finite());
    let loudest = Some(short_term_lufs([l, r], sr as f64, 3.0)).filter(|v| *v > -119.0);
    let (mut mm, mut ss, mut ll, mut rr, mut lr) = (0f64, 0f64, 0f64, 0f64, 0f64);
    let mut clipped = 0usize;
    let mut run = false;
    for (a, b) in l.iter().zip(r) {
        let (a, b) = (*a as f64, *b as f64);
        let (m, s) = ((a + b) / 2.0, (a - b) / 2.0);
        mm += m * m;
        ss += s * s;
        ll += a * a;
        rr += b * b;
        lr += a * b;
        // a run of clipped samples counts once
        let hot = a.abs() >= CLIP_AT as f64 || b.abs() >= CLIP_AT as f64;
        if hot && !run {
            clipped += 1;
        }
        run = hot;
    }
    let (mrms, srms) = (mm.sqrt(), ss.sqrt());
    let width = if mrms + srms > 0.0 { 100.0 * srms / (mrms + srms) } else { 0.0 };
    let corr = if ll > 0.0 && rr > 0.0 { lr / (ll * rr).sqrt() } else { 0.0 };
    Report {
        name: name.to_string(),
        seconds: n as f64 / sr.max(1) as f64,
        peak: if silent { f64::NEG_INFINITY } else { peak },
        true_peak: if silent { f64::NEG_INFINITY } else { true_peak_db([l, r]) },
        rms: if silent { f64::NEG_INFINITY } else { rms_db([l, r]) },
        lufs,
        loudest,
        width,
        corr,
        bands: if silent { [0.0; 7] } else { band_shares(l, r, sr) },
        clipped,
    }
}

fn engine_lufs(inter: &[f32], sr: u32) -> f64 {
    crate::loudness::integrated_lufs(inter, sr)
}

/// The share of both channels' energy in each band, from Hann-windowed FFTs spread over the signal.
fn band_shares(l: &[f32], r: &[f32], sr: u32) -> [f64; 7] {
    let n = l.len();
    let mut out = [0f64; 7];
    if n < FFT {
        return out;
    }
    let mut fft = Rfft::new(FFT);
    let win: Vec<f64> = (0..FFT).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / FFT as f64).cos()).collect();
    let windows = (n / FFT).min(MAX_WINDOWS).max(1);
    let stride = if windows > 1 { (n - FFT) / (windows - 1) } else { 0 };
    let mut x = vec![0f64; FFT];
    let mut p = vec![0f64; FFT / 2 + 1];
    for w in 0..windows {
        let at = w * stride;
        // each channel on its own, so content that is only in the side doesn't cancel
        for ch in [l, r] {
            for i in 0..FFT {
                x[i] = ch[at + i] as f64 * win[i];
            }
            fft.power(&x, &mut p);
            for (k, v) in p.iter().enumerate() {
                let f = k as f64 * sr as f64 / FFT as f64;
                if let Some(b) = BANDS.iter().position(|(_, lo, hi)| f >= *lo && f < *hi) {
                    out[b] += v;
                }
            }
        }
    }
    let total: f64 = out.iter().sum();
    if total > 0.0 {
        for v in out.iter_mut() {
            *v = 100.0 * *v / total;
        }
    }
    out
}

fn db(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.1}")
    } else {
        "silent".to_string()
    }
}

/// One report as the text the agent reads.
pub fn line(r: &Report) -> String {
    if !r.peak.is_finite() {
        return format!("{}: silent", r.name);
    }
    let lufs = match (r.lufs, r.loudest) {
        (Some(a), Some(b)) => format!("{a:.1} LUFS (loudest 3 s {b:.1})"),
        (None, Some(b)) => format!("under 0.4 s long, loudest {b:.1} LUFS"),
        _ => "no loudness".to_string(),
    };
    let bands: Vec<String> = BANDS.iter().zip(r.bands).map(|((n, _, _), v)| format!("{n} {}", v.round() as i64)).collect();
    let clip = if r.clipped == 0 { "no clipping".to_string() } else { format!("clipped in {} places", r.clipped) };
    format!(
        "{}: peak {} dBFS, true peak {} dBTP, {lufs}, rms {} dB, width {:.0}% (correlation {:.2}), {clip}\n  energy by band, %: {}",
        r.name,
        db(r.peak),
        db(r.true_peak),
        db(r.rms),
        r.width,
        r.corr,
        bands.join(", ")
    )
}

/// Read a WAV and measure it.
pub fn file_report(name: &str, path: &Path) -> Result<Report, String> {
    let d = decode_wav(path, f64::MAX)?;
    Ok(analyse(name, &d.left, &d.right, d.sr))
}

/// Whether the song has a render `levels` can read.
pub fn has_render(song: &Path, settings: &crate::settings::Settings) -> bool {
    let lay = crate::project::Layout::of(song, settings);
    last_render(&[lay.renders.clone(), lay.outputs.join(music_model::layout::MEASURED_RENDERS)]).is_some()
}

/// What the `levels` tool says about the song's last render (`render_text`). This reads and
/// measures the render's files: call it off the async threads.
pub fn last_render_text(song: &Path, settings: &crate::settings::Settings) -> Result<String, String> {
    let lay = crate::project::Layout::of(song, settings);
    let Some((mix, stems)) = last_render(&[lay.renders.clone(), lay.outputs.join(music_model::layout::MEASURED_RENDERS)]) else {
        return Err("This song has no render yet. Send levels all, or levels with bars or a section (levels 9-16).".into());
    };
    let loaded = music_model::song::Song::load(song).ok();
    let bars = loaded.as_ref().and_then(|s| music_model::render_check::render_bars(s, &lay.name, &mix));
    let stated = loaded.as_ref().map(music_model::render_check::stated_jobs).unwrap_or_default();
    let plain: HashSet<String> = loaded.as_ref().map(|s| s.tracks.iter().filter(|t| t.kind == "track").map(|t| t.name.clone()).collect()).unwrap_or_default();
    let key = KeyCheck::load(&lay.outputs.join(music_model::render_check::KEY_CHECK_FILE));
    // what the song checks find in this render, and each track's fader for the advice
    let genres = settings.code.join("docs").join("music_research").join("genres");
    let found = loaded.as_ref().map(|s| music_model::quality::levels_lines(s, &genres, &mix, stems.as_deref(), bars.as_ref())).unwrap_or_default();
    let faders = loaded.as_ref().map(music_model::quality::track_facts).unwrap_or_default();
    render_text(&mix, stems.as_deref(), bars.as_ref(), &stated, &plain, key.as_ref(), &found, &faders)
}

/// The problem lines `levels` prints for the song's last render, without the meters, the worst
/// first: a track with notes and no sound, notes out of key, clipping, a track too loud, then the
/// rest. `pushed loud` is left out of a render of part of the song: its advice is to judge
/// loudness from the whole song. Reads and measures the render's files: call it off the async
/// threads.
pub fn last_render_problems(song: &Path, settings: &crate::settings::Settings) -> Result<Vec<String>, String> {
    let lay = crate::project::Layout::of(song, settings);
    let Some((mix, stems)) = last_render(&[lay.renders.clone(), lay.outputs.join(music_model::layout::MEASURED_RENDERS)]) else {
        return Err("This song has no render yet.".into());
    };
    let loaded = music_model::song::Song::load(song).map_err(|e| e.to_string())?;
    let bars = music_model::render_check::render_bars(&loaded, &lay.name, &mix);
    let whole = bars.as_ref().is_some_and(|b| b.first == 1 && b.starts.len() as i64 - 1 >= loaded.info.bars);
    let stated = music_model::render_check::stated_jobs(&loaded);
    let plain: HashSet<String> = loaded.tracks.iter().filter(|t| t.kind == "track").map(|t| t.name.clone()).collect();
    let d = decode_wav(&mix, f64::MAX)?;
    let mut problems = mix_check::check(&d.left, &d.right, d.sr, bars.as_ref());
    if let Some(s) = stems.as_deref() {
        mix_check::add_stems(&mut problems, &d.left, &d.right, d.sr, s, bars.as_ref());
        problems.extend(stem_balance::check_with(s, bars.as_ref(), &stated, &plain, &music_model::quality::track_facts(&loaded)).into_iter().map(|f| f.problem));
    }
    let mut ranked: Vec<(u8, String)> = problems.iter().filter(|p| whole || p.kind != "pushed loud").map(|p| (rank(p.kind), p.line())).collect();
    let genres = settings.code.join("docs").join("music_research").join("genres");
    ranked.extend(music_model::quality::levels_lines(&loaded, &genres, &mix, stems.as_deref(), bars.as_ref()).into_iter().map(|l| (7, l)));
    let key = KeyCheck::load(&lay.outputs.join(music_model::render_check::KEY_CHECK_FILE));
    let mix_name = mix.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if let Some(k) = key.filter(|k| k.checked && stems.is_some() && k.mix == mix_name) {
        ranked.extend(k.problems.iter().map(|p| (if p.line.starts_with("no sound") { 0 } else { 1 }, p.line.clone())));
    }
    ranked.sort_by_key(|x| x.0);
    Ok(ranked.into_iter().map(|x| x.1).collect())
}

/// Where a kind of mix problem goes in the list: lower first.
fn rank(kind: &str) -> u8 {
    match kind {
        "clipping" => 2,
        "too loud" => 3,
        "low crest" | "phase" => 5,
        "harsh" | "resonance" => 6,
        "pushed loud" => 8,
        _ => 4,
    }
}

/// The text for a render: the mix as `master`, the problems `mix_check` finds, the key lines and
/// key problems of the last key check when it is this render's (`key`), then each stem as its
/// track. `bars` places them; without it they are in seconds. `song` is what
/// `music_model::quality::levels_lines` found in the render; `faders` the song's tracks, for the
/// lines that say what to set a fader to.
pub fn render_text(mix: &Path, stems: Option<&Path>, bars: Option<&Bars>, stated: &HashMap<String, String>, plain: &HashSet<String>, key: Option<&KeyCheck>, song: &[String], faders: &[TrackFacts]) -> Result<String, String> {
    let mut out = vec![format!("render: {}", mix.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())];
    let d = decode_wav(mix, f64::MAX)?;
    out.push(line(&analyse("master", &d.left, &d.right, d.sr)));
    let mut problems = mix_check::check(&d.left, &d.right, d.sr, bars);
    if let Some(s) = stems {
        mix_check::add_stems(&mut problems, &d.left, &d.right, d.sr, s, bars);
        problems.extend(stem_balance::check_with(s, bars, stated, plain, faders).into_iter().map(|f| f.problem));
    }
    if !problems.is_empty() || song.is_empty() {
        out.extend(mix_check::lines(&problems));
    }
    out.extend(song.iter().cloned());
    if let Some(s) = stems {
        out.extend(stem_balance::fullness_line(s, bars, stated, plain));
    }
    let mix_name = mix.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let written = std::fs::metadata(mix)
        .and_then(|m| m.modified())
        .map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    out.extend(KeyCheck::render_lines(key, &mix_name, stems.is_some(), &written));
    match stems {
        None => out.push("no stems with this render; send levels with a bar range, section or all to render them".to_string()),
        Some(d) => {
            let mut files: Vec<PathBuf> = std::fs::read_dir(d)
                .map_err(|e| format!("{}: {e}", d.display()))?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("wav"))
                .collect();
            files.sort();
            for f in files {
                let name = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                out.push(line(&file_report(&name, &f)?));
            }
        }
    }
    Ok(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(f: f64, amp: f32, n: usize, sr: u32) -> Vec<f32> {
        (0..n).map(|i| amp * (2.0 * std::f64::consts::PI * f * i as f64 / sr as f64).sin() as f32).collect()
    }

    #[test]
    fn a_mono_sine_reads_level_band_and_width() {
        let sr = 48000;
        let x = sine(100.0, 0.5, sr as usize * 2, sr);
        let r = analyse("bass", &x, &x, sr);
        assert!((r.peak - -6.02).abs() < 0.05, "{r:?}");
        assert!((r.rms - -9.03).abs() < 0.05, "{r:?}");
        assert!(r.width < 0.001 && (r.corr - 1.0).abs() < 1e-6);
        assert!(r.bands[1] > 99.0, "100 Hz is in the bass band: {:?}", r.bands);
        assert_eq!(r.clipped, 0);
        assert!(r.lufs.is_some() && r.loudest.is_some());
    }

    #[test]
    fn opposite_channels_are_all_side_and_full_scale_clips() {
        let sr = 48000;
        let x = sine(1000.0, 1.0, sr as usize, sr);
        let y: Vec<f32> = x.iter().map(|v| -v).collect();
        let r = analyse("wide", &x, &y, sr);
        assert!((r.width - 100.0).abs() < 0.001 && (r.corr + 1.0).abs() < 1e-6, "{r:?}");
        assert!(r.clipped > 900, "a run of clipped samples per half wave: {}", r.clipped);
        assert!(r.bands[3] > 99.0, "{:?}", r.bands);
    }

    #[test]
    fn silence_is_silent() {
        let z = vec![0f32; 48000];
        let r = analyse("none", &z, &z, 48000);
        assert!(!r.peak.is_finite() && r.lufs.is_none());
        assert_eq!(line(&r), "none: silent");
    }

    #[test]
    fn a_render_with_no_problems_says_so_in_one_line() {
        let d = std::env::temp_dir().join(format!("levels-clean-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("t_all.wav");
        let spec = hound::WavSpec { channels: 2, sample_rate: 48000, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&p, spec).unwrap();
        for i in 0..48000 * 6 {
            let t = i as f64 / 48000.0;
            let env = (-((i % 12000) as f64 / 48000.0) * 12.0).exp();
            let v = 0.35 * env * (2.0 * std::f64::consts::PI * 80.0 * t).sin() + 0.08 * (2.0 * std::f64::consts::PI * 440.0 * t).sin();
            let s = (v * 8388607.0) as i32;
            w.write_sample(s).unwrap();
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
        let text = render_text(&p, None, None, &HashMap::new(), &HashSet::new(), None, &[], &[]).unwrap();
        assert!(text.lines().any(|l| l == "no problems found"), "{text}");
        assert!(text.lines().any(|l| l == "key: not checked on this render; send levels all, or levels with bars or a section (levels 9-16)"), "{text}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_newest_render_and_its_stems_are_found() {
        let d = std::env::temp_dir().join(format!("levels-render-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a_drop_stems")).unwrap();
        let wav = |p: &Path, amp: f32| {
            let spec = hound::WavSpec { channels: 2, sample_rate: 48000, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
            let mut w = hound::WavWriter::create(p, spec).unwrap();
            for v in sine(220.0, amp, 48000, 48000) {
                let s = (v * 8388607.0) as i32;
                w.write_sample(s).unwrap();
                w.write_sample(s).unwrap();
            }
            w.finalize().unwrap();
        };
        wav(&d.join("a_old.wav"), 0.2);
        std::thread::sleep(std::time::Duration::from_millis(30));
        wav(&d.join("a_drop.wav"), 0.5);
        wav(&d.join("a_drop_stems").join("kick.wav"), 0.25);
        let (mix, stems) = last_render(std::slice::from_ref(&d)).unwrap();
        assert_eq!(mix.file_name().unwrap(), "a_drop.wav");
        let text = render_text(&mix, stems.as_deref(), None, &HashMap::new(), &HashSet::new(), None, &[], &[]).unwrap();
        assert!(text.contains("master: peak -6.0"), "{text}");
        assert!(text.contains("kick: peak -12.0"), "{text}");
        // the key check of this render: its lines and its problems, before the stems
        let key = KeyCheck {
            mix: "a_drop.wav".into(),
            checked: true,
            lines: vec!["key of the stems: kick OUT (bars 1-2)".into()],
            problems: vec![music_model::render_check::KeyProblem { track: "kick".into(), line: "out of key: bars 1-2: kick: it sounds F#, not in C minor".into() }],
            ..KeyCheck::default()
        };
        let text = render_text(&mix, stems.as_deref(), None, &HashMap::new(), &HashSet::new(), Some(&key), &[], &[]).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let at = lines.iter().position(|l| *l == "key of the stems: kick OUT (bars 1-2)").unwrap_or_else(|| panic!("{text}"));
        assert_eq!(lines[at + 1..at + 3], ["key problems (1):", "  - out of key: bars 1-2: kick: it sounds F#, not in C minor"], "{text}");
        assert!(lines[at + 3].starts_with("kick: peak"), "{text}");
        // the check of another render is not shown as this one's
        let other = KeyCheck { mix: "a_all.wav".into(), ..key.clone() };
        let text = render_text(&mix, stems.as_deref(), None, &HashMap::new(), &HashSet::new(), Some(&other), &[], &[]).unwrap();
        assert!(text.contains("key: not checked on this render") && !text.contains("key problems"), "{text}");
        // the newest of either folder, with the stems beside that one
        let measured = d.join("measured");
        std::fs::create_dir_all(measured.join("a_all_stems")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        wav(&measured.join("a_all.wav"), 0.3);
        let (mix, stems) = last_render(&[d.clone(), measured.clone(), d.join("missing")]).unwrap();
        assert_eq!(mix, measured.join("a_all.wav"));
        assert_eq!(stems, Some(measured.join("a_all_stems")));
        let _ = std::fs::remove_dir_all(&d);
    }
}
