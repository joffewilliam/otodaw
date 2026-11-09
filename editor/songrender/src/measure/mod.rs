//! `measure` (port of `tools/music/daw/measure.py`): a bar range of a song against the genre file
//! and the reference project's section map. The report lines are the Python lines for the same
//! input; the genre check is `genre` (port of `framework/genre_check.py`).
//!
//! What it reports: gain staging (and, when the master clips, which buses are loudest where it
//! cuts), layers per bar, section levels, bass slices in drops, phrases (fills and repeats), the
//! key of each pitched sample, clipping, and the genre check. Section kinds come from the section
//! name (`section_kind`).

pub mod fft;
pub mod genre;

use crate::master::MasterInfo;
use crate::render::Rendered;
use crate::samples::{SampleSource, SR};
use indexmap::IndexMap;
use music_model::py;
use music_model::song::{Song, Track};
use music_model::timing::Timing;
use music_model::theory::{key_fits, key_note, note_name, NOTE_NAMES};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const LAYER_FLOOR_DB: f64 = -60.0;
const DRUM_WORDS: [&str; 18] = [
    "kick", "clap", "snare", "hat", "perc", "drum", "cymbal", "crash", "ride", "shaker", "tom", "fx", "noise", "riser", "impact", "sweep", "zap", "fill",
];
const KIND_WORDS: [(&str, &str); 10] = [
    ("false_drop", "false_drop"),
    ("falsedrop", "false_drop"),
    ("intro", "intro"),
    ("build", "build"),
    ("breakdown", "build"),
    ("break", "build"),
    ("drop", "drop"),
    ("outro", "outro"),
    ("impact", "impact"),
    ("end", "impact"),
];

/// Where the reference data lives (`docs/music_research`).
#[derive(Clone, Debug)]
pub struct MeasureCfg {
    pub projects: PathBuf,
    pub genres: PathBuf,
}

impl MeasureCfg {
    pub fn new(repo: &Path) -> MeasureCfg {
        let r = repo.join("docs").join("music_research");
        MeasureCfg { projects: r.join("projects"), genres: r.join("genres") }
    }
}

/// A key read from a long sound (sample_analysis.chroma_key).
#[derive(Clone, Debug, PartialEq)]
pub struct ChromaKey {
    pub pc: Option<i64>,
    pub mode: String,
    pub corr: f64,
}

/// The key of a long sound, on the mono mix of the built sample.
pub trait KeySource {
    fn chroma_key(&mut self, song: &Song, name: &str) -> Result<ChromaKey, String>;
}

/// What `measure` reads from the built samples: their audio (peak, length), root and key.
pub trait SongSamples: SampleSource + KeySource {}
impl<T: SampleSource + KeySource> SongSamples for T {}

/// The kind of a section from its name, or None.
pub fn section_kind(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    KIND_WORDS.iter().find(|(w, _)| n.starts_with(w)).map(|(_, k)| *k)
}

#[derive(Clone, Debug, Default)]
struct KindData {
    layers: Vec<f64>,
    level: Vec<f64>,
    /// (clips_per_bar, distinct_slices, beats_covered_pct) of each bass_edits table
    bass: Vec<(f64, f64, f64)>,
}

fn tnum(v: Option<&toml::Value>) -> f64 {
    v.and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).unwrap_or(0.0)
}

/// The first reference section map whose `[project] genre` is the song's genre.
fn load_map(cfg: &MeasureCfg, genre: &str) -> Result<Option<(PathBuf, toml::Value)>, String> {
    let Ok(rd) = std::fs::read_dir(&cfg.projects) else { return Ok(None) };
    let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.file_name().map(|n| n.to_string_lossy().ends_with(".map.toml")).unwrap_or(false)).collect();
    files.sort_by_key(|p| p.file_name().unwrap().to_string_lossy().to_lowercase());
    for f in files {
        let t = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        let d: toml::Value = toml::from_str(&t).map_err(|e| format!("{}: {e}", f.display()))?;
        if d.get("project").and_then(|p| p.get("genre")).and_then(|g| g.as_str()) == Some(genre) {
            return Ok(Some((f, d)));
        }
    }
    Ok(None)
}

/// kind -> layers, levels and bass edits of the map's sections. A section with no kind is under None.
fn map_kinds(m: &toml::Value) -> Vec<(Option<String>, KindData)> {
    let mut out: Vec<(Option<String>, KindData)> = vec![];
    for s in m.get("sections").and_then(|s| s.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) {
        let kind = s.get("kind").and_then(|k| k.as_str()).map(|k| k.to_string());
        let i = match out.iter().position(|(k, _)| *k == kind) {
            Some(i) => i,
            None => {
                out.push((kind, KindData::default()));
                out.len() - 1
            }
        };
        let d = &mut out[i].1;
        d.layers.push(tnum(s.get("layer_count").and_then(|l| l.get("median"))));
        d.level.push(tnum(s.get("level_db")));
        if let Some(be) = s.get("bass_edits").filter(|b| b.get("clips_per_bar").is_some()) {
            d.bass.push((tnum(be.get("clips_per_bar")), tnum(be.get("distinct_slices")), tnum(be.get("beats_covered_pct"))));
        }
    }
    out
}

fn kind_of<'a>(kinds: &'a [(Option<String>, KindData)], k: Option<&str>) -> Option<&'a KindData> {
    kinds.iter().find(|(n, _)| n.as_deref() == k).map(|(_, d)| d)
}

fn db_of(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

/// 10 log10 of the mean square, over the values selected.
fn rms_db_of<'a>(it: impl Iterator<Item = &'a f32>) -> f64 {
    let (mut s, mut n) = (0f64, 0usize);
    for v in it {
        s += (*v as f64) * (*v as f64);
        n += 1;
    }
    10.0 * (if n > 0 { s / n as f64 } else { 0.0 }).max(1e-24).log10()
}

fn rms_db_ch(x: &[Vec<f32>; 2], a: usize, b: usize) -> f64 {
    let n = x[0].len();
    let (a, b) = (a.min(n), b.min(n));
    rms_db_of(x[0][a..b].iter().chain(x[1][a..b].iter()))
}

fn peak_abs(x: &[Vec<f32>; 2]) -> f64 {
    x[0].iter().chain(x[1].iter()).fold(0f32, |m, v| m.max(v.abs())) as f64
}

/// `f"{lo:g}"` or `f"{lo:g} to {hi:g}"` of a list.
fn rng(v: &[f64]) -> String {
    let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if (hi - lo).abs() < 1e-9 {
        py::g(lo)
    } else {
        format!("{} to {}", py::g(lo), py::g(hi))
    }
}

fn drumish(names: &[&str]) -> bool {
    let t = names.iter().filter(|n| !n.is_empty()).map(|n| n.to_lowercase()).collect::<Vec<_>>().join(" ");
    DRUM_WORDS.iter().any(|w| t.contains(w))
}

fn leaves<'a>(song: &'a Song, group: &str) -> Vec<&'a Track> {
    let mut out = vec![];
    for t in song.children(group) {
        if t.kind == "group" {
            out.extend(leaves(song, &t.name));
        } else {
            out.push(t);
        }
    }
    out
}

fn median(v: &[i64]) -> f64 {
    let mut s = v.to_vec();
    s.sort();
    let n = s.len();
    if n % 2 == 1 {
        s[n / 2] as f64
    } else {
        (s[n / 2 - 1] + s[n / 2]) as f64 / 2.0
    }
}

type Sig = Vec<(String, String, f64, Option<f64>, String)>;

fn bar_sig(song: &Song, b: i64) -> Sig {
    let mut v: Sig = song
        .clips
        .iter()
        .filter(|c| c.bars[0] == b && !song.track(&c.track).map(|t| t.mute).unwrap_or(false))
        .map(|c| (c.track.clone(), c.sample.clone(), py::round(c.beat.v, 3), c.beats.map(|x| x.v), c.notes.clone().unwrap_or_default()))
        .collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v
}

/// Sample offsets of the starts of bars first..=last+1 in a render of bars first..=last, on the
/// song's tempo changes and signatures. A song with neither has bars of equal length.
fn bar_starts(song: &Song, first: i64, last: i64) -> Vec<usize> {
    let n = (last - first + 2).max(1) as usize;
    if song.steady() {
        let bar_n = (song.bar_s() * SR as f64).round_ties_even() as usize;
        return (0..n).map(|i| i * bar_n).collect();
    }
    let map = song.tempo_map(SR as f64);
    let from = map.frame_of_bar(first - 1);
    (0..n as i64).map(|i| (map.frame_of_bar(first - 1 + i) - from).max(0) as usize).collect()
}

/// The bar lines of bars first..=last+1 in seconds from the start of a render of that range, for
/// the genre check. None for a song with one tempo and 4/4 (the check lays equal bars itself).
pub fn bar_lines_s(song: &Song, first: i64, last: i64) -> Option<Vec<f64>> {
    if song.steady() {
        return None;
    }
    let t = song.timing();
    let from = t.bar_time(first as f64);
    Some((first..=last + 1).map(|b| t.bar_time(b as f64) - from).collect())
}

/// Cells of a quarter of a beat in bars a..=b (16 a bar in 4/4).
fn grid_cells(t: &Timing, a: i64, b: i64) -> usize {
    if t.steady() {
        return ((b - a + 1) as f64 * 16.0) as usize;
    }
    ((t.beat_at((b + 1) as f64) - t.beat_at(a as f64)) * 4.0).round_ties_even() as usize
}

/// The cell at time `t` seconds, counted from the start of bar `a`.
fn grid_cell(t: &Timing, a: i64, secs: f64) -> i64 {
    if t.steady() {
        return ((secs / t.beat_s() - (a - 1) as f64 * 4.0) * 4.0).round_ties_even() as i64;
    }
    ((t.time_beat(secs) - t.beat_at(a as f64)) * 4.0).round_ties_even() as i64
}

/// The `measure` report lines of bars first..=last, from a render of that range (`res`, with
/// every track's stem and the master stage), as `measure.py` prints them.
pub fn measure_lines(song: &Song, first: i64, last: i64, res: &Rendered, samples: &mut dyn SongSamples, cfg: &MeasureCfg) -> Result<Vec<String>, String> {
    // a pattern clip has no sample of its own: measure the plain clips it plays
    let flat = music_model::pattern::flat(song)?;
    let s: &Song = &flat;
    let sr = SR as f64;
    let nb = (last - first + 1) as usize;
    let timing = s.timing();
    // where each bar of the range starts in the render, in samples from its start
    let starts = bar_starts(s, first, last);
    let bar_at = |i: i64| starts[(i as usize).min(starts.len() - 1)];
    let mut head: Vec<String> = vec![];
    let mut body: Vec<String> = vec![];
    let mut flags: Vec<String> = vec![];
    // sections inside the range: (name, lo, hi, kind)
    let mut secs_in: Vec<(String, i64, i64, Option<&'static str>)> = vec![];
    for sec in &s.info.sections {
        let (lo, hi) = (sec.bars[0].max(first), sec.bars[1].min(last));
        if lo <= hi {
            secs_in.push((sec.name.clone(), lo, hi, section_kind(&sec.name)));
        }
    }
    let label = if secs_in.is_empty() { "no sections".to_string() } else { secs_in.iter().map(|(n, a, b, _)| format!("{n} {a}-{b}")).collect::<Vec<_>>().join(", ") };
    head.push(format!("measure bars {first}-{last} ({label}): {} s, rendered in {} s", py::f(res.audio[0].len() as f64 / sr, 1), py::f(res.seconds, 1)));

    // ------------------------------------------------ gain staging
    let m: MasterInfo = res.master.clone().unwrap_or_default();
    body.push(format!(
        "gain staging: before master {} LUFS, peak {} dBFS; master gain {} dB, limiter {} dB, bus clipper {} dB over on {}% of samples; final {} LUFS, true peak {} dBTP",
        py::f(res.premaster_lufs, 1),
        py::pf(res.premaster_peak, 1),
        py::pf(m.gain_db, 1),
        py::f(m.limiter_gr_db, 1),
        py::f(m.clip_over_db, 1),
        py::f(m.clipped_samples_pct, 1),
        py::f(res.lufs, 1),
        py::f(res.true_peak, 1)
    ));
    let pre = &res.premaster;
    let top: Vec<&Track> = s.tracks.iter().filter(|t| t.kind == "return" || t.group.is_empty()).collect();
    let clip_thr = (10f64.powf((m.clip_dbfs - m.gain_db) / 20.0)) as f32;
    let mask: Vec<bool> = (0..pre[0].len()).map(|i| pre[0][i].abs().max(pre[1][i].abs()) > clip_thr).collect();
    let any_mask = mask.iter().any(|v| *v);
    let ranked = |tracks: &[&Track]| -> Vec<(f64, f64, usize)> {
        let mut rows: Vec<(f64, f64, usize)> = vec![];
        for (ti, t) in tracks.iter().enumerate() {
            let Some(x) = res.stems.get(&t.name) else { continue };
            let lv = if any_mask {
                rms_db_of((0..x[0].len()).filter(|i| mask[*i]).flat_map(|i| [&x[0][i], &x[1][i]]))
            } else {
                rms_db_ch(x, 0, x[0].len())
            };
            rows.push((lv, db_of(peak_abs(x)), ti));
        }
        rows.sort_by(|a, b| (-a.0).partial_cmp(&(-b.0)).unwrap_or(std::cmp::Ordering::Equal));
        rows
    };
    let tops = ranked(&top);
    let what = if any_mask { "where the master clips" } else { "overall" };
    let grp = |t: &Track| if t.kind == "group" { " (group)" } else { "" };
    body.push(format!(
        "  loudest {what}: {}",
        tops.iter().take(4).map(|(lv, pk, i)| format!("{}{} {} dB (peak {})", top[*i].name, grp(top[*i]), py::f(*lv, 1), py::pf(*pk, 1))).collect::<Vec<_>>().join(", ")
    ));
    let mut inner: Option<(Vec<(f64, f64, usize)>, Vec<&Track>)> = None;
    if let Some((_, _, i)) = tops.first() {
        if top[*i].kind == "group" {
            let g = top[*i];
            let kid_tracks = leaves(s, &g.name);
            let kids = ranked(&kid_tracks);
            body.push(format!("  in {}: {}", g.name, kids.iter().take(4).map(|(lv, _, k)| format!("{} {} dB", kid_tracks[*k].name, py::f(*lv, 1))).collect::<Vec<_>>().join(", ")));
            inner = Some((kids, kid_tracks));
        }
    }
    let lead: Option<&Track> = tops.first().map(|(_, _, i)| top[*i]);
    let lead_txt = lead.map(|l| {
        let mostly = match &inner {
            Some((kids, kt)) if !kids.is_empty() => format!(" (mostly {})", kt[kids[0].2].name),
            _ => String::new(),
        };
        format!("{}{}{mostly}", l.name, grp(l))
    });
    if res.premaster_peak > 0.0 {
        let d = (res.premaster_peak + 1.0).ceil();
        let tip = match (lead, &lead_txt) {
            (Some(l), Some(lt)) => format!("; loudest is {lt}: try track set {} vol={}", l.name, py::g(l.volume_db.v - d)),
            _ => String::new(),
        };
        flags.push(format!("the mix peaks {} dBFS before the master (over 0 dBFS): it arrives too hot{tip}", py::pf(res.premaster_peak, 1)));
    }
    if m.clipped_samples_pct > 2.0 {
        let tip = match (lead, &lead_txt) {
            (Some(l), Some(lt)) => format!("; loudest where it cuts is {lt}: clip its peaks (fx {} add clip 4dB)", l.name),
            _ => String::new(),
        };
        flags.push(format!(
            "the bus clipper cuts {} dB on {}% of samples: the peaks are too high for the loudness, so the master is doing the mix's work{tip}",
            py::f(m.clip_over_db, 1),
            py::f(m.clipped_samples_pct, 1)
        ));
    }
    if m.limiter_gr_db < -3.0 {
        flags.push(format!("the limiter takes {} dB: tame the peaks in the mix", py::f(m.limiter_gr_db.abs(), 1)));
    }

    // ------------------------------------------------ layers per bar
    let plain: Vec<&Track> = s.tracks.iter().filter(|t| t.kind == "track" && !t.mute).collect();
    let mut layers: Vec<i64> = vec![];
    let mut who: Vec<Vec<&str>> = vec![];
    for i in 0..nb {
        let mut names = vec![];
        for t in &plain {
            if let Some(x) = res.stems.get(&t.name) {
                if rms_db_ch(x, bar_at(i as i64), bar_at(i as i64 + 1)) > LAYER_FLOOR_DB {
                    names.push(t.name.as_str());
                }
            }
        }
        layers.push(names.len() as i64);
        who.push(names);
    }
    let per = if nb <= 24 { 8 } else { 16 };
    let mut i = 0;
    while i < nb {
        body.push(format!(
            "layers bars {}-{}: {}",
            first + i as i64,
            last.min(first + (i + per - 1) as i64),
            layers[i..(i + per).min(nb)].iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" ")
        ));
        i += per;
    }
    let map = if s.info.genre.is_empty() { None } else { load_map(cfg, &s.info.genre)? };
    let kinds = map.as_ref().map(|(_, m)| map_kinds(m)).unwrap_or_default();
    if s.info.genre.is_empty() {
        body.push("(no genre: layer, level and bass checks against a reference project skipped)".into());
    } else if map.is_none() {
        body.push(format!("(no reference section map for {}; layer, level and bass checks against it skipped)", s.info.genre));
    }
    for (name, a, b, kind) in &secs_in {
        let seg = &layers[(a - first) as usize..=(b - first) as usize];
        let med = median(seg);
        let (mn, mx) = (seg.iter().min().unwrap(), seg.iter().max().unwrap());
        match kind_of(&kinds, *kind) {
            Some(r) => {
                let k = kind.unwrap_or("None");
                body.push(format!("  {name}: median {} layers (min {mn}, max {mx}); reference {k} {}", py::g(med), rng(&r.layers)));
                let lo = r.layers.iter().copied().fold(f64::INFINITY, f64::min);
                let hi = r.layers.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                if med < lo - 0.5 {
                    flags.push(format!(
                        "too few layers in {name}: median {} per bar, the reference {k} sections have {} (add a layer: a pad, a top loop, a second bass track, a texture)",
                        py::g(med),
                        rng(&r.layers)
                    ));
                } else if med > hi + 2.0 {
                    flags.push(format!("many layers in {name}: median {} per bar, the reference {k} sections have {}", py::g(med), rng(&r.layers)));
                }
            }
            None => {
                if kind.is_none() && !kinds.is_empty() {
                    body.push(format!("  {name}: median {} layers (name it intro/build/drop/outro... to compare)", py::g(med)));
                }
            }
        }
    }

    // ------------------------------------------------ section levels
    let mut sec_lv: IndexMap<String, f64> = IndexMap::new();
    for (name, a, b, _) in &secs_in {
        sec_lv.insert(name.clone(), rms_db_ch(pre, bar_at(a - first), bar_at(b - first + 1)));
    }
    if sec_lv.len() >= 2 {
        let top_lv = sec_lv.values().copied().fold(f64::NEG_INFINITY, f64::max);
        let kinds_here: Vec<&KindData> = {
            let mut seen = HashSet::new();
            secs_in.iter().filter_map(|(_, _, _, k)| *k).filter(|k| seen.insert(*k)).filter_map(|k| kind_of(&kinds, Some(k))).collect()
        };
        let ref_top = if kinds_here.is_empty() { None } else { Some(kinds_here.iter().map(|d| d.level.iter().copied().fold(f64::NEG_INFINITY, f64::max)).fold(f64::NEG_INFINITY, f64::max)) };
        let mut parts = vec![];
        for (name, _, _, kind) in &secs_in {
            let rel = sec_lv[name] - top_lv;
            let mut txt = format!("{name} {}", py::pf(rel, 1));
            if let (Some(rt), Some(kd)) = (ref_top, kind_of(&kinds, *kind).filter(|_| kind.is_some())) {
                let k = kind.unwrap();
                let rl: Vec<f64> = kd.level.iter().map(|v| v - rt).collect();
                let rl_r = rng(&rl.iter().map(|v| py::round(*v, 1)).collect::<Vec<_>>());
                txt += &format!(" (reference {k} {rl_r})");
                let (lo, hi) = (rl.iter().copied().fold(f64::INFINITY, f64::min), rl.iter().copied().fold(f64::NEG_INFINITY, f64::max));
                if rel < lo - 4.0 {
                    flags.push(format!("{name} is {} dB against the loudest section; the reference {k} sits at {rl_r}: it is too quiet", py::pf(rel, 1)));
                } else if rel > hi + 4.0 {
                    flags.push(format!("{name} is {} dB against the loudest section; the reference {k} sits at {rl_r}: it is too loud", py::pf(rel, 1)));
                }
            }
            parts.push(txt);
        }
        body.push(format!("section levels (dB vs the loudest): {}", parts.join(", ")));
    }

    // ------------------------------------------------ bass slices in drops
    let bass_tracks: HashSet<&str> = s.tracks.iter().filter(|t| t.kind == "track" && !drumish(&[&t.name, &t.group])).map(|t| t.name.as_str()).collect();
    for (name, a, b, kind) in &secs_in {
        if *kind != Some("drop") {
            continue;
        }
        let cl: Vec<&music_model::song::Clip> = s.clips.iter().filter(|c| bass_tracks.contains(c.track.as_str()) && c.sample.contains('.') && *a <= c.bars[0] && c.bars[0] <= *b).collect();
        let nbars = (b - a + 1) as f64;
        let per_bar = cl.len() as f64 / nbars;
        let distinct = cl.iter().map(|c| c.sample.as_str()).collect::<HashSet<_>>().len();
        let mut covered = vec![false; grid_cells(&timing, *a, *b)];
        for c in &cl {
            let (t0, t1) = s.clip_span(c);
            let g0 = grid_cell(&timing, *a, t0);
            let g1 = grid_cell(&timing, *a, t1);
            let lo = g0.max(0) as usize;
            let hi = (covered.len() as i64).min(g1).max(0) as usize;
            for v in covered.iter_mut().take(hi).skip(lo) {
                *v = true;
            }
        }
        let pct = 100.0 * covered.iter().filter(|v| **v).count() as f64 / covered.len() as f64;
        let mut seq = cl.clone();
        seq.sort_by(|p, q| s.clip_span(p).0.partial_cmp(&s.clip_span(q).0).unwrap_or(std::cmp::Ordering::Equal));
        let changes = seq.windows(2).filter(|w| w[0].track != w[1].track).count();
        let mut line = format!("bass slices in {name}: {} clips per bar, {distinct} slices, {}% of beats, {changes} track changes", py::f(per_bar, 1), py::f(pct, 0));
        let refb = kind_of(&kinds, Some("drop")).map(|d| d.bass.clone()).unwrap_or_default();
        if !refb.is_empty() {
            let cpb: Vec<f64> = refb.iter().map(|e| e.0).collect();
            let sl: Vec<f64> = refb.iter().map(|e| e.1).collect();
            let cv: Vec<f64> = refb.iter().map(|e| e.2).collect();
            line += &format!("; reference drops {} per bar, {} slices, {}%", rng(&cpb), rng(&sl), rng(&cv));
            let lo = cpb.iter().copied().fold(f64::INFINITY, f64::min);
            if per_bar < lo - 1.0 {
                flags.push(format!("the bass in {name} changes too little: {} slice clips per bar, the reference drops have {} (use pattern with more slices)", py::f(per_bar, 1), rng(&cpb)));
            }
            if distinct < 3 && !cl.is_empty() {
                flags.push(format!("the bass in {name} uses {distinct} slice{}; the reference uses {}", if distinct != 1 { "s" } else { "" }, rng(&sl)));
            }
        }
        if cl.is_empty() {
            flags.push(format!("no sliced bass clips in {name}: riddim drops are a chopped bass (sample ... chop beats 1, then pattern)"));
        }
        body.push(line);
    }

    // ------------------------------------------------ phrases: fills and repeats
    for (name, _, _, kind) in &secs_in {
        if !matches!(kind, Some("drop") | Some("build")) {
            continue;
        }
        let sec = s.section(name)?;
        let mut p0 = sec.bars[0];
        while p0 <= sec.bars[1] {
            let p1 = (p0 + 7).min(sec.bars[1]);
            if !(p1 - p0 < 7 || p1 > last || p0 < first) {
                let end_sig = bar_sig(s, p1);
                let repeats = (p0..p1).any(|x| bar_sig(s, x) == end_sig);
                if repeats {
                    let mut union: HashSet<&str> = HashSet::new();
                    for x in p0..p1 {
                        union.extend(who[(x - first) as usize].iter().copied());
                    }
                    if who[(p1 - first) as usize].iter().all(|n| union.contains(n)) {
                        flags.push(format!(
                            "no fill at the end of the phrase {p0}-{p1} in {name}: bar {p1} repeats an earlier bar (change the bass, add a fill hit, cut the drums for a beat)"
                        ));
                    }
                }
            }
            p0 += 8;
        }
        if *kind == Some("drop") && sec.bars[1] - sec.bars[0] + 1 >= 16 {
            let a0 = sec.bars[0];
            if a0 >= first && a0 + 15 <= last && (0..8).all(|i| bar_sig(s, a0 + i) == bar_sig(s, a0 + 8 + i)) {
                flags.push(format!("the second 8 bars of {name} ({}-{}) repeat the first: change the bass pattern or add a layer", a0 + 8, a0 + 15));
            }
        }
    }

    // ------------------------------------------------ key
    let mut seen: IndexMap<String, (String, String)> = IndexMap::new();
    if s.info.key.is_empty() {
        body.push("key: not checked, the song has no key".into());
    } else {
        for c in &s.clips {
            // a section with its own key: the sample is checked against that key
            let want = s.clip_key(c);
            let label = if want == s.info.key { c.sample.clone() } else { format!("{} in {want}", c.sample) };
            if c.is_note() || c.sample.is_empty() || !(first <= c.bars[0] && c.bars[0] <= last) || seen.contains_key(&label) {
                continue;
            }
            let t = s.track(&c.track)?;
            let sd = s.sample(&c.sample)?;
            let leaf = sd.from.rsplit('/').next().unwrap_or("");
            if drumish(&[&c.track, &t.group, &c.sample, leaf]) {
                continue;
            }
            let smp = samples.get(s, &c.sample)?;
            let secs = smp.data.frames() as f64 / sr;
            if secs < 0.09 {
                continue;
            }
            let (found, kn) = if secs <= 4.0 {
                let Some(root) = samples.root(s, &c.sample)? else { continue };
                let kn = key_note(Some(root), want)?;
                (note_name(Some(root), true), kn)
            } else {
                let k = samples.chroma_key(s, &c.sample)?;
                let Some(pc) = k.pc else { continue };
                if k.corr < 0.6 {
                    continue;
                }
                let kn = if key_fits(pc, &k.mode, want)? { String::new() } else { format!("reads as {} {}, not {want}", NOTE_NAMES[pc as usize], k.mode) };
                (format!("{} {}", NOTE_NAMES[pc as usize], k.mode), kn)
            };
            if !kn.is_empty() {
                flags.push(format!("{} (on {}) measures {found}: {kn}", c.sample, c.track));
            }
            seen.insert(label, (found, kn));
        }
    }
    if !seen.is_empty() {
        let shown: Vec<String> = seen.iter().take(12).map(|(k, v)| format!("{k} {}{}", v.0, if v.1.is_empty() { "" } else { " OUT" })).collect();
        body.push(format!("key: {}{}", shown.join(", "), if seen.len() > 12 { format!(" (+{} more)", seen.len() - 12) } else { String::new() }));
    }

    // ------------------------------------------------ clipping
    let mut peaks: IndexMap<String, f64> = IndexMap::new();
    let mut over: IndexMap<(String, String), (f64, Vec<usize>)> = IndexMap::new();
    for (i, c) in s.clips.iter().enumerate() {
        // a note clip or a plugin track's clip plays no built sample: nothing to read its peak from
        if c.sample.is_empty() || !(first <= c.bars[0] && c.bars[0] <= last) {
            continue;
        }
        if !peaks.contains_key(&c.sample) {
            let pk = samples.get(s, &c.sample)?.peak_db();
            peaks.insert(c.sample.clone(), pk);
        }
        let pk = peaks[&c.sample] + c.gain_db.v;
        if pk > 0.05 {
            let o = over.entry((c.track.clone(), c.sample.clone())).or_insert((pk, vec![]));
            o.0 = o.0.max(pk);
            o.1.push(i);
        }
    }
    for ((track, smp), (pk, idx)) in &over {
        let which = if idx.len() == 1 { format!("clip [{}]", idx[0]) } else { format!("{} clips ([{}] ...)", idx.len(), idx[0]) };
        flags.push(format!(
            "{which} on {track} play {smp} at {} dBFS: lower their gain= or add normalize to {}",
            py::pf(*pk, 1),
            smp.split('.').next().unwrap()
        ));
    }
    for t in &s.tracks {
        let Some(x) = res.stems.get(&t.name) else { continue };
        let pk = db_of(peak_abs(x));
        if pk > 0.05 {
            flags.push(format!(
                "{}{} peaks {} dBFS after its fader: turn it down (track set {} vol={}) or clip it",
                t.name,
                grp(t),
                py::pf(pk, 1),
                t.name,
                py::g(t.volume_db.v - (pk + 1.0).ceil())
            ));
        }
    }

    // ------------------------------------------------ genre check
    if s.info.genre.is_empty() {
        body.push("genre check: skipped, the song has no genre (song genre=<id>)".into());
    } else {
        let gp = music_model::genres::file(&cfg.genres, &s.info.genre);
        let g: toml::Value = toml::from_str(&std::fs::read_to_string(&gp).map_err(|e| format!("{}: {e}", gp.display()))?).map_err(|e| format!("{}: {e}", gp.display()))?;
        let mut gr = genre::Report::default();
        genre::run(&mut gr, [&res.audio[0], &res.audio[1]], sr, &g, s.info.bpm.map(|b| b.v), 0.0, 4.0, bar_lines_s(s, first, last).as_deref());
        let npass = gr.lines.iter().filter(|l| l.starts_with("PASS")).count();
        let bad: Vec<&String> = gr.lines.iter().filter(|l| l.starts_with("WARN") || l.starts_with("FAIL")).collect();
        body.push(format!("genre check ({} [measured]): {npass} pass, {} warn, {} fail", s.info.genre, gr.warns, gr.fails));
        body.extend(bad.iter().map(|l| format!("  {l}")));
        if gr.fails > 0 {
            flags.push(format!("{} genre check{} failed (see genre check above)", gr.fails, if gr.fails != 1 { "s" } else { "" }));
        }
    }

    let mut out = head;
    out.extend(body);
    if flags.is_empty() {
        out.push("problems: none found".into());
    } else {
        out.push(format!("problems ({}):", flags.len()));
        out.extend(flags.iter().map(|t| format!("  - {t}")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_names_give_kinds() {
        assert_eq!(section_kind("false_drop1"), Some("false_drop"));
        assert_eq!(section_kind("Drop2a"), Some("drop"));
        assert_eq!(section_kind("breakdown"), Some("build"));
        assert_eq!(section_kind("end"), Some("impact"));
        assert_eq!(section_kind("verse"), None);
    }

    #[test]
    fn ranges_print_like_the_report() {
        assert_eq!(rng(&[4.0]), "4");
        assert_eq!(rng(&[4.0, 6.5, 5.0]), "4 to 6.5");
    }

    #[test]
    fn medians_of_counts() {
        assert_eq!(median(&[3, 1, 2]), 2.0);
        assert_eq!(median(&[1, 2, 3, 4]), 2.5);
    }

    const CHANGES: &str = "[song]
name = \"t\"
bpm = 120.0
bars = 8

[[tempo]]
bar = 3
bpm = 60.0

[[signature]]
bar = 2
num = 7
den = 8
";

    #[test]
    fn bars_follow_tempo_changes_and_a_7_8_bar() {
        // 4/4 at 120 (2 s), a 7/8 bar at 120 (1.75 s), then 7/8 at 60 (3.5 s a bar)
        let s = music_model::song::Song::loads(CHANGES, None).unwrap();
        let t = s.timing();
        let sr = SR as f64;
        assert_eq!(bar_starts(&s, 1, 3), [0, 96000, 180000, 348000]);
        for first in [1, 2, 3] {
            let got = bar_starts(&s, first, first + 3);
            assert_eq!(got.len(), 5);
            for (i, g) in got.iter().enumerate() {
                let want = ((t.bar_time((first + i as i64) as f64) - t.bar_time(first as f64)) * sr).round() as usize;
                assert!(g.abs_diff(want) <= 1, "first {first} bar {i}: {g} vs {want}");
            }
        }
        // the genre check bar lines of bars 2-3 and the close of bar 3: 0, 1.75, 5.25 s
        assert_eq!(bar_lines_s(&s, 2, 3), Some(vec![0.0, 1.75, 5.25]));
        // quarter-beat cells of bars 2-3: 3.5 + 3.5 beats
        assert_eq!(grid_cells(&t, 2, 3), 28);
        assert_eq!(grid_cell(&t, 2, 2.0), 0);
        assert_eq!(grid_cell(&t, 2, 3.75), 14);
        assert_eq!(grid_cell(&t, 2, 7.25), 28);
        assert_eq!(grid_cell(&t, 2, 5.5), 21);
    }

    #[test]
    fn a_steady_song_keeps_equal_bars_and_16_cells_a_bar() {
        let s = music_model::song::Song::loads("[song]
name = \"t\"
bpm = 140.0
bars = 8
", None).unwrap();
        let t = s.timing();
        let bar_n = (s.bar_s() * SR as f64).round_ties_even() as usize;
        assert_eq!(bar_starts(&s, 3, 5), [0, bar_n, 2 * bar_n, 3 * bar_n]);
        assert_eq!(bar_lines_s(&s, 1, 4), None);
        assert_eq!(grid_cells(&t, 3, 6), 64);
        assert_eq!(grid_cell(&t, 3, 2.0 * s.bar_s() + s.beat_s()), 4);
    }

    #[test]
    fn drum_words_match_the_names() {
        assert!(drumish(&["kick_a", ""]));
        assert!(drumish(&["bass", "drums"]));
        assert!(!drumish(&["bass", "", "pad.wav"]));
    }
}
