//! Render a song, or a bar range of it (render.py's `Renderer.render`): map it, run the engine
//! offline over the window (4 bars of pre-roll, 4 s of tail after the song's last bar), cut out the
//! range, and master it.

use crate::mapping::{clip_frames, map_song, Ids, MapOptions, SR};
use crate::master::{a2db, lufs, master_stage_params, peak, MasterInfo, MasterParams};
use crate::resample::true_peak_db;
use crate::samples::SampleSource;
use crate::cache::RenderCache;
use engine::render::RenderOptions;
use indexmap::IndexMap;
use music_model::song::Song;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const PREROLL_BARS: f64 = 4.0;
pub const TAIL_S: f64 = 4.0;
pub const DEFAULT_LUFS: f64 = -14.0;
/// The loudest master target: YouTube plays uploads at -14 LUFS, and louder masters clip audibly.
pub const MAX_LUFS: f64 = -14.0;

pub type Stereo = [Vec<f32>; 2];

#[derive(Clone, Debug, Default)]
pub struct BarLevel {
    pub bar: i64,
    pub rms_db: f64,
    pub peak_db: f64,
}

/// One render (render.Result).
#[derive(Debug, Default)]
pub struct Rendered {
    pub audio: Stereo,
    pub premaster: Stereo,
    pub first: i64,
    pub last: i64,
    pub premaster_lufs: f64,
    pub premaster_peak: f64,
    pub lufs: f64,
    pub true_peak: f64,
    /// None when rendered without the master.
    pub master: Option<MasterInfo>,
    /// The master's last gain and ceiling, unrounded (None without the master, or silent).
    pub master_params: Option<MasterParams>,
    pub bars: Vec<BarLevel>,
    /// Post-fader output per track, before the master.
    pub stems: IndexMap<String, Stereo>,
    pub seconds: f64,
    /// Parts of `seconds`: building the graph (with samples), the engine, the master stage.
    pub map_s: f64,
    pub engine_s: f64,
    pub master_s: f64,
    /// Tracks that played their kept signal from the render cache (none without the cache).
    pub cached: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct RenderConfig {
    /// docs/music_research/genres, for the master's target loudness.
    pub genres: PathBuf,
    /// Worker threads for the engine besides the rendering thread.
    pub threads: usize,
}

impl RenderConfig {
    pub fn new(repo: &Path) -> RenderConfig {
        let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(4).saturating_sub(1).min(8);
        RenderConfig { genres: repo.join("docs").join("music_research").join("genres"), threads }
    }
}

/// render.genre_target_lufs: the genre's common loudness, never louder than MAX_LUFS.
pub fn genre_target_lufs(cfg: &RenderConfig, genre: &str) -> Result<f64, String> {
    if genre.is_empty() {
        return Ok(DEFAULT_LUFS);
    }
    let p = music_model::genres::file(&cfg.genres, genre);
    let t = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let v: toml::Value = toml::from_str(&t).map_err(|e| format!("{}: {e}", p.display()))?;
    v.get("mix")
        .and_then(|m| m.get("loudness_lufs"))
        .and_then(|l| l.get("common"))
        .and_then(|c| c.as_float().or_else(|| c.as_integer().map(|i| i as f64)))
        .map(|c| c.min(MAX_LUFS))
        .ok_or_else(|| format!("{}: no [mix] loudness_lufs common", p.display()))
}

/// render._window: (a0 window start, aout range start, a1 end) in frames.
pub fn window(song: &Song, first: i64, last: i64) -> (i64, i64, i64) {
    let t_out = song.bar_time(first as f64);
    let t0 = if song.steady() { (t_out - PREROLL_BARS * song.bar_s()).max(0.0) } else { song.bar_time((first as f64 - PREROLL_BARS).max(1.0)) };
    let t1 = song.bar_time((last + 1) as f64) + if last == song.info.bars { TAIL_S } else { 0.0 };
    ((t0 * SR).round() as i64, (t_out * SR).round() as i64, (t1 * SR).round() as i64)
}

/// Where the engine must start so note clips sounding at `a0` play as render.py plays them:
/// render.py works out each note clip whole, from its start, then takes the window. A note
/// player started mid-clip would start the held note fresh, so the render starts at the
/// earliest such clip instead (effects then see more history than render.py's 4-bar preroll).
pub fn history_start(song: &Song, a0: i64) -> i64 {
    let mut s = a0;
    for c in song.clips.iter().filter(|c| c.is_note() && !c.mute) {
        let (c0, c1) = clip_frames(song, c, SR);
        let tail = (c.release_ms.v / 1000.0 * SR) as i64 + (crate::notes::CHOKE_S * SR) as i64 + 1;
        if c0 < s && c1 + tail > a0 {
            s = c0;
        }
    }
    s.max(0)
}

/// Per-bar levels of audio that starts at bar `first`: render.bar_levels for a steady song, and
/// each bar's own length under tempo changes and time signatures.
pub fn song_bar_levels(song: &Song, y: [&[f32]; 2], first: i64) -> Vec<BarLevel> {
    if song.steady() {
        return bar_levels(y, song.bar_s(), first);
    }
    let t0 = song.bar_time(first as f64);
    let len = y[0].len();
    let mut out = vec![];
    let mut bar = first;
    loop {
        let i = ((song.bar_time(bar as f64) - t0) * SR).round() as usize;
        let n = ((song.bar_time((bar + 1) as f64) - t0) * SR).round() as usize - i;
        if i >= len {
            break;
        }
        let e = (i + n).min(len);
        if e - i < n / 4 {
            break;
        }
        let (mut s, mut pk) = (0f64, 0f32);
        for ch in y {
            for v in &ch[i..e] {
                s += (*v as f64) * (*v as f64);
                pk = pk.max(v.abs());
            }
        }
        let mean = s / (2 * (e - i)) as f64;
        out.push(BarLevel { bar, rms_db: ((10.0 * mean.max(1e-24).log10()) * 100.0).round() / 100.0, peak_db: (a2db(pk as f64) * 100.0).round() / 100.0 });
        bar += 1;
    }
    out
}

/// render.bar_levels.
pub fn bar_levels(y: [&[f32]; 2], bar_s: f64, first: i64) -> Vec<BarLevel> {
    let n = (bar_s * SR).round() as usize;
    let len = y[0].len();
    let mut out = vec![];
    let mut i = 0;
    while i < len {
        let e = (i + n).min(len);
        if e - i < n / 4 {
            break;
        }
        let mut s = 0f64;
        let mut pk = 0f32;
        for ch in y {
            for v in &ch[i..e] {
                s += (*v as f64) * (*v as f64);
                pk = pk.max(v.abs());
            }
        }
        let mean = s / (2 * (e - i)) as f64;
        out.push(BarLevel {
            bar: first + (i / n) as i64,
            rms_db: ((10.0 * mean.max(1e-24).log10()) * 100.0).round() / 100.0,
            peak_db: (a2db(pk as f64) * 100.0).round() / 100.0,
        });
        i += n;
    }
    out
}

pub struct RenderRequest {
    pub first: i64,
    pub last: i64,
    /// Keep every track's post-fader output.
    pub stems: bool,
    /// Run the master stage.
    pub master: bool,
}

/// Render bars first..=last of the song.
pub fn render_song(song: &Song, samples: &mut dyn SampleSource, cfg: &RenderConfig, req: &RenderRequest) -> Result<Rendered, String> {
    render_with(song, samples, cfg, req, None, &mut |_| true)
}

/// `render_song` with the per-track cache (`cache`): tracks whose key is unchanged play their
/// kept pre-fader signal instead of running their clips and effects. The output is the same,
/// bit for bit, as `render_song`'s.
pub fn render_song_cached(song: &Song, samples: &mut dyn SampleSource, cfg: &RenderConfig, req: &RenderRequest, cache: &mut RenderCache) -> Result<Rendered, String> {
    // Plugin availability, state and failures can change outside the song. Never replay a
    // cached plugin signal: doing so could hide a missing or crashed plugin.
    render_song_ctl(song, samples, cfg, req, Some(cache), &mut |_| true)
}

/// The error text of a render stopped by its hook.
pub const CANCELLED: &str = engine::render::CANCELLED;

/// `render_song_cached` (or `render_song` when `cache` is None) with a hook called as the engine
/// runs, with the share of the engine's frames done (0 to 1). When it returns false the render
/// stops and the error is `CANCELLED`; the cache keeps what it had.
pub fn render_song_ctl(
    song: &Song,
    samples: &mut dyn SampleSource,
    cfg: &RenderConfig,
    req: &RenderRequest,
    cache: Option<&mut RenderCache>,
    go_on: &mut dyn FnMut(f64) -> bool,
) -> Result<Rendered, String> {
    let cache = if song.plugins.is_empty() { cache } else { None };
    render_with(song, samples, cfg, req, cache, go_on)
}

fn render_with(
    song: &Song,
    samples: &mut dyn SampleSource,
    cfg: &RenderConfig,
    req: &RenderRequest,
    cache: Option<&mut RenderCache>,
    go_on: &mut dyn FnMut(f64) -> bool,
) -> Result<Rendered, String> {
    let t_start = Instant::now();
    let flat = music_model::pattern::flat(song)?;
    let song: &Song = &flat;
    let (first, last) = (req.first, req.last);
    if !(1 <= first && first <= last && last <= song.info.bars) {
        return Err(format!("bars {first}-{last}: the song has bars 1-{}", song.info.bars));
    }
    let (a0, aout, a1) = window(song, first, last);
    let mut ids = Ids::new();
    let opts = MapOptions { origin: a0, ..MapOptions::default() };
    let mapped = map_song(song, &mut ids, samples, &opts, &|_| false)?;
    let stem_names: Vec<String> = song.tracks.iter().filter(|t| req.stems || t.kind == "return" || t.group.is_empty()).map(|t| t.name.clone()).collect();
    let hist = history_start(song, a0);
    let ro = RenderOptions {
        start: aout,
        end: a1,
        preroll: (aout - hist) as u64,
        tail: 0,
        stems: stem_names.iter().map(|n| mapped.nodes[n]).collect(),
        threads: cfg.threads,
    };
    let mut cached = vec![];
    let (graph, taps) = match cache {
        Some(c) => {
            let w = crate::cache::Window { first, last, a0, aout, a1, start: hist, sample_rate: opts.sample_rate, max_block: opts.max_block, solo: opts.solo.clone() };
            let keys = crate::cache::keys(song, &w, &mut |s| samples.content_key(song, s))?;
            let p = c.prepare(mapped, &keys)?;
            let (g, taps, used) = p.into_parts();
            cached = used.replayed;
            (g, Some((c, taps)))
        }
        None => (engine::graph::build_fresh(mapped.spec).map_err(|e| format!("render: {e}"))?, None),
    };
    let map_s = t_start.elapsed().as_secs_f64();
    let t_eng = Instant::now();
    let r = engine::render::render_graph_with(graph, &ro, &mut |done, total| go_on(done as f64 / total.max(1) as f64))
        .map_err(|e| if e.0 == engine::render::CANCELLED { CANCELLED.to_string() } else { format!("render: {e}") })?;
    if let Some((c, taps)) = taps {
        c.collect(taps)?;
        c.retain(&song.tracks.iter().map(|t| t.name.clone()).collect());
    }
    let engine_s = t_eng.elapsed().as_secs_f64();
    let mut out = Rendered { first, last, map_s, engine_s, cached, ..Rendered::default() };
    out.premaster = r.audio;
    for s in r.stems {
        out.stems.insert(s.name, s.audio);
    }
    out.premaster_lufs = lufs([&out.premaster[0], &out.premaster[1]]);
    out.premaster_peak = a2db(peak([&out.premaster[0], &out.premaster[1]]) as f64);
    let t_m = Instant::now();
    if req.master {
        let target = genre_target_lufs(cfg, &song.info.genre)?;
        let (y, info, params) = master_stage_params([&out.premaster[0], &out.premaster[1]], target);
        out.audio = y;
        out.master = Some(info);
        out.master_params = params;
    } else {
        out.audio = out.premaster.clone();
    }
    out.lufs = lufs([&out.audio[0], &out.audio[1]]);
    out.true_peak = true_peak_db([&out.audio[0], &out.audio[1]]);
    out.master_s = t_m.elapsed().as_secs_f64();
    out.bars = song_bar_levels(song, [&out.audio[0], &out.audio[1]], first);
    out.seconds = t_start.elapsed().as_secs_f64();
    Ok(out)
}
