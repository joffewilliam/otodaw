//! The model's `Renderer` seam implemented with the Rust renderer: `render` (WAV, MP3, stems and the
//! master figures), `sounding` (which tracks are audible in which bar) and `measure` (the report
//! lines). The files and figures are what `daw/render.py` and the bridge's `render` give.
//!
//! - `RustRenderer`: the seam. It gets built samples from a `SongSamples`: the Rust sample editor
//!   (`editor::SharedEditor`), or the Python editor through `bridge::BridgeSamples`.
//! - `mp3`, `flac`, `ogg`: the MP3, FLAC and Ogg Vorbis encoders.
//! - `report_lines`: the lines `python -m daw.render` prints.

pub mod bridge;
pub mod editor;
pub mod export;
pub mod flac;
pub mod mp3;
pub mod ogg;

use crate::measure::{genre, key_check_of, measure_report, MeasureCfg, SongSamples};
use crate::cache::RenderCache;
use crate::render::{render_song, render_song_cached, RenderConfig, RenderRequest, Rendered};
use crate::samples::{quantize, write_wav, SR};
use indexmap::IndexMap;
use music_model::py;
use music_model::seams::{RenderReport, Renderer, SeamError, SR as SeamResult};
use music_model::song::Song;
use std::path::{Path, PathBuf};

fn user(e: String) -> SeamError {
    SeamError::User(e)
}

/// The Renderer seam on the Rust renderer.
pub struct RustRenderer {
    samples: Box<dyn SongSamples>,
    cfg: RenderConfig,
    mcfg: MeasureCfg,
    /// The per-track render cache, kept from one render to the next (None: every render is full).
    cache: Option<RenderCache>,
    /// The key check of the last `measure` or render with stems.
    key: Option<music_model::render_check::KeyCheck>,
}

impl RustRenderer {
    /// `repo` is the repository folder (`docs/music_research` holds the genre files and maps).
    /// Renders keep the per-track cache.
    pub fn new(repo: &Path, samples: Box<dyn SongSamples>) -> RustRenderer {
        RustRenderer { samples, cfg: RenderConfig::new(repo), mcfg: MeasureCfg::new(repo), cache: Some(RenderCache::new()), key: None }
    }

    /// Render without the cache: every render runs every track, and no track's signal is kept.
    pub fn without_cache(mut self) -> RustRenderer {
        self.cache = None;
        self
    }

    fn run(&mut self, song: &Song, first: i64, last: i64, stems: bool, master: bool) -> Result<Rendered, SeamError> {
        song.need_tempo().map_err(user)?;
        let req = RenderRequest { first, last, stems, master };
        match &mut self.cache {
            Some(c) => render_song_cached(song, self.samples.as_mut(), &self.cfg, &req, c).map_err(user),
            None => render_song(song, self.samples.as_mut(), &self.cfg, &req).map_err(user),
        }
    }
}

/// Where the stems of `out` go: `<out folder>/<out stem>_stems`.
pub fn stems_dir(out: &Path) -> PathBuf {
    out.parent().unwrap_or(Path::new("")).join(format!("{}_stems", out.file_stem().unwrap_or_default().to_string_lossy()))
}

fn io(path: &Path, e: String) -> SeamError {
    SeamError::Internal(format!("OSError: {} (at {})", e, path.display()))
}

/// Per plain track, per bar: is the stem above `floor_db` RMS in that bar (`rs_bridge.op_sounding`).
pub fn sounding_of(song: &Song, res: &Rendered, first: i64, last: i64, floor_db: f64) -> IndexMap<String, Vec<bool>> {
    let n = (song.bar_s() * SR as f64).round_ties_even() as usize;
    let t0 = song.bar_time(first as f64);
    // a bar's frames from the window start: steady songs keep whole-bar steps
    let edge = |i: usize| {
        if song.steady() {
            i * n
        } else {
            ((song.bar_time((first + i as i64) as f64) - t0) * SR as f64).round_ties_even() as usize
        }
    };
    let mut out = IndexMap::new();
    for t in song.tracks.iter().filter(|t| t.kind == "track") {
        let row = (0..=(last - first) as usize)
            .map(|i| {
                let Some(x) = res.stems.get(&t.name) else { return false };
                let (a, b) = (edge(i).min(x[0].len()), edge(i + 1).min(x[0].len()));
                let mut s = 0f64;
                for ch in x {
                    for v in &ch[a..b] {
                        s += (*v as f64) * (*v as f64);
                    }
                }
                let mean = if b > a { s / (2 * (b - a)) as f64 } else { 0.0 };
                10.0 * mean.max(1e-24).log10() > floor_db
            })
            .collect();
        out.insert(t.name.clone(), row);
    }
    out
}

/// What a render does with its stems.
#[derive(Clone, Copy, PartialEq)]
enum Stems {
    No,
    /// Each stem as a WAV in the stems folder.
    Files,
    /// The stems' figures in the stems folder, and no WAVs.
    Figures,
}

/// A signal as its 24-bit WAV file reads back: each sample rounded as `write_wav` rounds it.
fn as_written(x: &[f32]) -> Vec<f32> {
    x.iter().map(|v| quantize(*v, 24) as f32 * (1.0 / 8388608.0)).collect()
}

/// The figures the checks read from the stems of a render (`engine::stem_figures`), worked out
/// from memory: the same figures the stem WAVs would give.
pub fn stem_figures(song: &Song, r: &Rendered) -> engine::stem_figures::StemFigures {
    let start = song.bar_time(r.first as f64);
    let bars = engine::mix_check::Bars { first: r.first, starts: (r.first..=r.last + 1).map(|b| song.bar_time(b as f64) - start).collect() };
    let mut b = engine::stem_figures::Builder::new(&as_written(&r.audio[0]), &as_written(&r.audio[1]), SR as u32, Some(&bars));
    let mut names: Vec<String> = r.stems.keys().cloned().collect();
    engine::stem_figures::file_order(&mut names);
    for name in &names {
        let (l, rt) = (as_written(&r.stems[name][0]), as_written(&r.stems[name][1]));
        let line = crate::levels::line(&crate::levels::analyse(name, &l, &rt, SR as u32));
        b.add(name, &l, &rt, line);
    }
    b.finish()
}

impl RustRenderer {
    fn render_to(&mut self, song: &Song, first: i64, last: i64, out: &Path, mp3: bool, stems: Stems) -> SeamResult<RenderReport> {
        let r = self.run(song, first, last, stems != Stems::No, true)?;
        write_wav(out, [&r.audio[0], &r.audio[1]], 24).map_err(|e| io(out, e))?;
        if mp3 {
            let f = out.with_extension("mp3");
            mp3::write(&f, &r.audio[0], &r.audio[1], SR).map_err(|e| io(&f, e))?;
        }
        if stems != Stems::No {
            let d = stems_dir(out);
            if stems == Stems::Figures {
                stem_figures(song, &r).save(&d).map_err(|e| io(&d, e))?;
            } else {
                // figures an older render of this name left would be read in place of these files
                let _ = std::fs::remove_file(d.join(engine::stem_figures::FILE));
                for (name, x) in &r.stems {
                    let f = d.join(format!("{name}.wav"));
                    write_wav(&f, [&x[0], &x[1]], 24).map_err(|e| io(&f, e))?;
                }
            }
            self.key = Some(key_check_of(song, first, last, &r, self.samples.as_mut()).map_err(user)?);
        }
        let m = r.master.clone().unwrap_or_default();
        Ok(RenderReport {
            audio_s: r.audio[0].len() as f64 / SR as f64,
            took_s: r.seconds,
            premaster_lufs: r.premaster_lufs,
            premaster_peak: r.premaster_peak,
            master_gain_db: m.gain_db,
            limiter_gr_db: m.limiter_gr_db,
            clip_over_db: m.clip_over_db,
            clipped_samples_pct: m.clipped_samples_pct,
            target_lufs: m.target_lufs,
            lufs: r.lufs,
            true_peak: r.true_peak,
            bars: r.bars.iter().map(|b| (b.bar, b.rms_db)).collect(),
        })
    }
}

impl Renderer for RustRenderer {
    fn render(&mut self, song: &Song, first: i64, last: i64, out: &Path, mp3: bool, stems: bool) -> SeamResult<RenderReport> {
        self.render_to(song, first, last, out, mp3, if stems { Stems::Files } else { Stems::No })
    }

    fn render_for_checks(&mut self, song: &Song, first: i64, last: i64, out: &Path, mp3: bool) -> SeamResult<RenderReport> {
        self.render_to(song, first, last, out, mp3, Stems::Figures)
    }

    fn sounding(&mut self, song: &Song, first: i64, last: i64, floor_db: f64) -> SeamResult<IndexMap<String, Vec<bool>>> {
        let r = self.run(song, first, last, true, false)?;
        Ok(sounding_of(song, &r, first, last, floor_db))
    }

    fn measure(&mut self, song: &Song, first: i64, last: i64) -> SeamResult<Vec<String>> {
        let r = self.run(song, first, last, true, true)?;
        let (lines, key) = measure_report(song, first, last, &r, self.samples.as_mut(), &self.mcfg).map_err(user)?;
        self.key = Some(key);
        Ok(lines)
    }

    fn key_check(&mut self) -> Option<music_model::render_check::KeyCheck> {
        self.key.clone()
    }

    fn export(&mut self, song: &Song, spec: &music_model::export::ExportSpec, ctl: &mut dyn music_model::export::ExportCtl) -> Result<music_model::export::ExportReport, music_model::export::ExportError> {
        self.export_audio(song, spec, ctl)
    }
}

/// The lines `python -m daw.render` prints for a render (render.report_lines), genre check included.
pub fn report_lines(song: &Song, r: &Rendered, mcfg: &MeasureCfg, genre_check: bool) -> Result<Vec<String>, String> {
    let sr = SR as f64;
    let mut out = vec![
        format!("bars {}-{}: {} s rendered in {} s", r.first, r.last, py::f(r.audio[0].len() as f64 / sr, 1), py::f(r.seconds, 1)),
        format!("before master: {} LUFS, peak {} dBFS", py::f(r.premaster_lufs, 2), py::f(r.premaster_peak, 2)),
    ];
    if let Some(m) = &r.master {
        out.push(format!(
            "master: target {} LUFS, gain {} dB, limiter reduction {} dB, clipper {} dB over its threshold on {}% of samples, {} steps",
            py::g(m.target_lufs),
            py::pf(m.gain_db, 2),
            py::f(m.limiter_gr_db, 2),
            py::f(m.clip_over_db, 2),
            py::f(m.clipped_samples_pct, 3),
            m.steps
        ));
    }
    out.push(format!("final: {} LUFS, true peak {} dBTP", py::f(r.lufs, 2), py::f(r.true_peak, 2)));
    for b in &r.bars {
        out.push(format!("bar {:>3}  rms {:>6} dB  peak {:>6} dB", b.bar, py::f(b.rms_db, 1), py::f(b.peak_db, 1)));
    }
    if genre_check && song.info.genre.is_empty() {
        out.push("genre check: skipped, the song has no genre".into());
    } else if genre_check {
        let gp = mcfg.genres.join(format!("{}.toml", song.info.genre));
        let g: toml::Value = toml::from_str(&std::fs::read_to_string(&gp).map_err(|e| format!("{}: {e}", gp.display()))?).map_err(|e| format!("{}: {e}", gp.display()))?;
        let mut rep = genre::Report::default();
        genre::run(&mut rep, [&r.audio[0], &r.audio[1]], sr, &g, song.info.bpm.map(|b| b.v), 0.0, 4.0, crate::measure::bar_lines_s(song, r.first, r.last).as_deref());
        out.push("genre check:".into());
        out.push(rep.text());
    }
    Ok(out)
}

/// The seams for `daw-rs-rust`. `Engine::Rust`: samples built by the Rust editor
/// (`edits::Editor`, shared with the renderer through `editor::SharedEditor`), rendering and
/// measuring by the Rust renderer; only the library (`find`, `audition <id>`, `sample <name> <id>`)
/// goes through the Python bridge, which starts on the first library call. `Engine::Python`: all
/// three through the bridge, as `daw-rs`.
pub fn backends(env: &music_model::commands::Env, engine: music_model::cli::Engine) -> Result<music_model::seams::Backends, String> {
    use music_model::cli::Engine;
    use music_model::pybridge::{Py, PyBridge};
    use std::cell::RefCell;
    use std::rc::Rc;
    let py = Py(Rc::new(RefCell::new(PyBridge::new(&env.music()))));
    Ok(match engine {
        Engine::Python => music_model::pybridge::backends_on(py),
        Engine::Rust => {
            let cfg = crate::edits::EditConfig::with_tools(&env.repo, &env.settings.tools);
            let ed = editor::SharedEditor::new(crate::edits::Editor::new(cfg));
            let render = RustRenderer::new(&env.repo, Box::new(ed.clone()));
            music_model::seams::Backends { samples: Box::new(ed), render: Box::new(render), library: Box::new(py) }
        }
    })
}
