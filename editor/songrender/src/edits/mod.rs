//! The sample editor: runs a song sample's edit chain on its source and caches the result, in
//! place of `tools/music/daw/edit.py`'s `Editor`. docs/songrender.md, "Sample edits".
//!
//! - `ops`: the audio of each edit (tune, pitch, stretch, trim, fade, reverse, chop, layer, drive,
//!   normalize).
//! - `recipe`, `surge`, `pyrandom`: `resample synth`, a Surge XT recipe of the genre drawn with
//!   Python's random numbers and rendered through the plug-in host.
//! - `track`: `resample track|group`, the effects output of a track or group from the engine.
//! - `key`, `npz`, `library`: the cache keys and files Python uses, and the source lookup.
//!
//! The cache is the Python editor's: `<tools>/cache/daw_edits/<name>_<key>.npz`, keyed by the hash
//! of the source file's path, size and modified time and of the edit chain (and what it depends
//! on). A changed source file gets a new key, so it is built again; both editors read each
//! other's files.

pub mod catalogue;
pub mod decode;
pub mod key;
pub mod library;
pub mod npz;
pub mod ops;
pub mod pyrandom;
pub mod recipe;
pub mod sfz;
pub mod surge;
pub mod track;

use crate::analysis;
use crate::samples::{load_audio, slice_of, Built, SampleSource, SR};
use engine::clip::AudioData;
use key::{render_chain_key, sha24, SampleKeys, EDIT_VERSION};
use music_model::edit::{note_number, parse_edit, Edit, PartOp, Time};
use music_model::py::PyVal;
use music_model::seams::{BuiltSample, KeyRead, SampleBuilder, SeamError, SliceFacts, SR as SeamResult};
use music_model::song::{filter_parts, pitch_parts, stretch_parts, transpose_parts, Song};
use music_model::warp::{warp_parts, WarpPlan};
use ops::Smp;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

/// Where the editor reads and writes.
#[derive(Clone, Debug)]
pub struct EditConfig {
    /// The repository (holds tools/music and docs/music_research/genres).
    pub repo: PathBuf,
    /// `<tools>/cache` (stems, framework_patches, library_index.json).
    pub cache: PathBuf,
    /// The built samples: `<cache>/daw_edits`.
    pub edit_cache: PathBuf,
    /// The library index: `<cache>/library_index.json`.
    pub index_file: PathBuf,
    /// Genre files: `<repo>/docs/music_research/genres`.
    pub genres: PathBuf,
    pub recipe: recipe::RecipeConfig,
    /// Read and write `edit_cache` (off: build every sample in memory only).
    pub disk_cache: bool,
    /// Engine worker threads for `resample track|group`.
    pub threads: usize,
}

impl EditConfig {
    /// The folders Python uses: the tools folder from the settings file, the repo given.
    pub fn new(repo: &Path) -> Result<EditConfig, String> {
        let st = music_model::settings::load(None)?;
        Ok(EditConfig::with_tools(repo, &st.tools, &st.plugin_folders))
    }

    /// The folders under a given tools folder (`<tools>/cache/...`).
    pub fn with_tools(repo: &Path, tools: &Path, plugin_folders: &[PathBuf]) -> EditConfig {
        // pathlib's spelling, so patch paths (part of the stem keys) match Python's
        let tools = music_model::paths::pyp(&tools.to_string_lossy());
        let cache = tools.join("cache");
        let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(4).saturating_sub(1).min(8);
        EditConfig {
            repo: repo.to_path_buf(),
            edit_cache: cache.join("daw_edits"),
            index_file: cache.join("library_index.json"),
            genres: repo.join("docs").join("music_research").join("genres"),
            recipe: recipe::RecipeConfig {
                recipes: repo.join("tools").join("music").join("framework").join("recipes"),
                repo: repo.to_path_buf(),
                tools: tools.clone(),
                sfizz: surge::find_bundle("sfizz.vst3", &[plugin_folders.to_vec(), vec![tools.join("sfizz_x/commoncf/VST3")]].concat()).unwrap_or_else(|| tools.join("sfizz_x/commoncf/VST3/sfizz.vst3")),
                cache: cache.clone(),
                surge: surge::SurgePaths::find(&tools, plugin_folders),
                no_cache: std::env::var("MUSIC_NO_CACHE").map(|v| !v.is_empty() && v != "0").unwrap_or(false),
            },
            cache,
            disk_cache: true,
            threads,
        }
    }

    /// Every cache folder under `root` instead (`root/daw_edits`, `root/stems`,
    /// `root/framework_patches`), for cold builds and tests.
    pub fn cache_root(mut self, root: &Path) -> EditConfig {
        let root = music_model::paths::pyp(&root.to_string_lossy());
        self.edit_cache = root.join("daw_edits");
        self.recipe.cache = root.clone();
        self.cache = root;
        self
    }
}

/// What went wrong in a build: the song or the request (shown to the user), or the audio side.
#[derive(Clone, Debug, PartialEq)]
pub enum BuildError {
    User(String),
    Internal(String),
}

impl From<String> for BuildError {
    fn from(s: String) -> BuildError {
        BuildError::User(s)
    }
}

impl BuildError {
    pub fn text(&self) -> &str {
        match self {
            BuildError::User(s) | BuildError::Internal(s) => s,
        }
    }
}

type BR<T> = Result<T, BuildError>;

/// Faults of the plug-in host, Surge XT or the engine (rs_bridge's "internal" errors).
fn internal(e: String) -> BuildError {
    BuildError::Internal(e)
}

/// The sample editor. Built samples stay in memory by chain key for its whole life.
pub struct Editor {
    pub cfg: EditConfig,
    mem: HashMap<String, Arc<Built>>,
    roots: HashMap<String, Option<f64>>,
    /// Slice measurements, per chain key and slice settings.
    slice_facts: HashMap<String, Arc<Vec<SliceFacts>>>,
    /// Chroma keys of `measure`, per chain key (and slice).
    chroma: HashMap<String, crate::measure::ChromaKey>,
    /// Chain keys while one request runs (the song stays as it is).
    keys: HashMap<String, String>,
    keying: HashSet<String>,
    building: HashSet<String>,
    /// Builds that ran (not from a cache) since `take_built`.
    built: Vec<String>,
}

fn slice_set_key(x: &music_model::song::SliceSet) -> String {
    format!("{}:{}:{}:{}", x.slice, x.pitch.repr(), x.gain_db.repr(), x.reverse as u8)
}

/// A slice's audio with its settings: reversed, then pitched (the `pitch` edit, length kept), then
/// the gain.
fn with_slice_settings(b: Built, x: &music_model::song::SliceSet) -> BR<Built> {
    let mut y = smp_of(&b);
    if x.reverse {
        ops::reverse(&mut y);
    }
    if x.pitch.v != 0.0 {
        y = ops::shift(&y, x.pitch.v, 1.0).map_err(internal)?;
    }
    if x.gain_db.v != 0.0 {
        let g = ops::db2a(x.gain_db.v) as f32;
        y.l.iter_mut().for_each(|v| *v *= g);
        y.r.iter_mut().for_each(|v| *v *= g);
    }
    Ok(built_of(y, vec![]))
}

fn smp_of(b: &Built) -> Smp {
    Smp { l: b.data.left().to_vec(), r: b.data.right().to_vec(), slices: b.slices.clone() }
}

fn built_of(x: Smp, slices: Vec<(usize, usize)>) -> Built {
    Built { data: Arc::new(AudioData::stereo(x.l, x.r)), slices }
}

/// A cache file's sample. A file written before the slices were kept inside the audio can hold
/// slices past its end: they are cut to it.
fn built_of_cache(c: npz::Cached) -> Built {
    let slices = ops::slices_within(&c.slices, c.left.len().min(c.right.len()));
    Built { data: Arc::new(AudioData::stereo(c.left, c.right)), slices }
}

fn mtime_s(m: &std::fs::Metadata) -> i64 {
    match m.modified() {
        Ok(t) => match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs_f64().ceil() as i64),
        },
        Err(_) => 0,
    }
}

impl Editor {
    pub fn new(cfg: EditConfig) -> Editor {
        Editor { cfg, mem: HashMap::new(), roots: HashMap::new(), slice_facts: HashMap::new(), chroma: HashMap::new(), keys: HashMap::new(), keying: HashSet::new(), building: HashSet::new(), built: vec![] }
    }

    /// Forget the chain keys (call when the song may have changed), and the builds a call that
    /// failed part way left marked as running. Every public call does it.
    pub fn new_request(&mut self) {
        self.keys.clear();
        self.keying.clear();
        self.building.clear();
    }

    /// Names of the samples built (not read from a cache) since the last call.
    pub fn take_built(&mut self) -> Vec<String> {
        std::mem::take(&mut self.built)
    }

    /// The cache file of a sample.
    pub fn cache_file(&mut self, song: &Song, name: &str) -> BR<PathBuf> {
        self.new_request();
        let k = self.chain_key(song, name)?;
        Ok(self.cfg.edit_cache.join(format!("{name}_{k}.npz")))
    }

    fn source(&self, song: &Song, from: &str) -> Result<PathBuf, String> {
        library::resolve_source(from, song.path.as_deref(), &self.cfg.repo, &self.cfg.index_file)
    }

    /// Whether sample `name` is read from a source file that cannot be found.
    pub fn source_missing(&self, song: &Song, name: &str) -> bool {
        match song.sample(name) {
            Ok(sd) => sd.from != "resample" && self.source(song, &sd.from).is_err(),
            Err(_) => false,
        }
    }

    /// `Editor._chain_key_of`: the sample's source identity and edit chain, hashed.
    pub fn chain_key(&mut self, song: &Song, name: &str) -> BR<String> {
        if let Some(k) = self.keys.get(name) {
            return Ok(k.clone());
        }
        if !self.keying.insert(name.to_string()) {
            return Err(BuildError::User(format!("sample '{name}' depends on itself (layer or resample loop)")));
        }
        let r = self.chain_key_of(song, name);
        self.keying.remove(name);
        let k = r?;
        self.keys.insert(name.to_string(), k.clone());
        Ok(k)
    }

    fn chain_key_of(&mut self, song: &Song, name: &str) -> BR<String> {
        let sd = song.sample(name)?.clone();
        let mut parts = vec![PyVal::Int(EDIT_VERSION), PyVal::Int(SR as i64), PyVal::List(sd.edits.iter().map(|e| PyVal::Str(e.clone())).collect())];
        if sd.from != "resample" {
            let p = self.source(song, &sd.from)?;
            let m = std::fs::metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            parts.push(PyVal::Str(music_model::paths::resolve(&p).to_string_lossy().to_lowercase()));
            parts.push(PyVal::Int(m.len() as i64));
            parts.push(PyVal::Int(mtime_s(&m)));
        }
        for t in &sd.edits {
            let e = parse_edit(t)?;
            let uses_bpm = match &e {
                Edit::Stretch(_) | Edit::ChopBeats(_) | Edit::ChopOnsets(_) | Edit::ChopAt(_) | Edit::ResampleSynth(..) | Edit::ResampleTrack(..) => true,
                Edit::Trim(a, b) | Edit::Silence(a, b) | Edit::Part(a, b, _) => matches!(a, Time::B(_)) || matches!(b, Time::B(_)),
                _ => false,
            };
            if uses_bpm {
                parts.push(key::num(song.info.bpm));
            }
            match &e {
                Edit::Layer(other, ..) => {
                    let k = self.chain_key(song, other)?;
                    parts.push(PyVal::Str(k));
                }
                Edit::ResampleSynth(part, kw) => {
                    parts.push(PyVal::Str(song.info.genre.clone()));
                    parts.push(PyVal::Str(song.info.key.clone()));
                    if catalogue::is_catalogue(part) && part != "drums" {
                        let genre_file = music_model::genres::file(&self.cfg.genres, &song.info.genre);
                        let text = std::fs::read_to_string(&genre_file).map_err(|e| format!("{}: {e}", genre_file.display()))?;
                        let genre: toml::Value = toml::from_str(&text).map_err(|e| format!("{}: {e}", genre_file.display()))?;
                        let gid = genre.get("meta").and_then(|v| v.get("id")).and_then(|v| v.as_str()).ok_or_else(|| format!("{}: no [meta] id", genre_file.display()))?;
                        let seed_text = kw.get("seed").map(String::as_str).unwrap_or("1");
                        let seed = seed_text.trim().parse::<i64>().map_err(|_| format!("invalid literal for int() with base 10: '{}'", seed_text))?;
                        parts.push(PyVal::Str(catalogue::dependency_key(&self.cfg.recipe, gid, part, seed)?));
                    }
                }
                Edit::ResampleTrack(kind, tname, first, last) => {
                    let k = self.resample_key(song, kind, tname, *first, *last)?;
                    parts.push(PyVal::Str(k));
                }
                _ => {}
            }
        }
        Ok(sha24(&PyVal::List(parts).json(true)))
    }

    /// `Renderer._resample_track(kind, name, first, last, key_only=True)`.
    fn resample_key(&mut self, song: &Song, kind: &str, name: &str, first: i64, last: i64) -> BR<String> {
        let t = song.track(name)?;
        if t.kind != kind {
            return Err(BuildError::User(format!("resample {kind} {name}: '{name}' is a {} track", t.kind)));
        }
        let (a0, _, a1) = crate::render::window(song, first, last);
        let mut ks = KeyCalc { ed: self, err: None };
        let r = render_chain_key(song, &mut ks, name, (a0, a1 - a0));
        if let Some(e) = ks.err {
            return Err(e);
        }
        Ok(r?)
    }

    /// The whole sample `name`, from memory, the cache file or built.
    pub fn whole(&mut self, song: &Song, name: &str) -> BR<Arc<Built>> {
        let key = self.chain_key(song, name)?;
        if let Some(b) = self.mem.get(&key) {
            return Ok(b.clone());
        }
        let f = self.cfg.edit_cache.join(format!("{name}_{key}.npz"));
        if self.cfg.disk_cache && f.is_file() {
            // a file that does not read (cut short, another version) is built again
            if let Ok(c) = npz::read(&f) {
                let b = Arc::new(built_of_cache(c));
                self.mem.insert(key, b.clone());
                return Ok(b);
            }
        }
        if !self.building.insert(name.to_string()) {
            return Err(BuildError::User(format!("sample '{name}' depends on itself (layer or resample loop)")));
        }
        let r = self.build_chain(song, name);
        self.building.remove(name);
        let b = Arc::new(r?);
        if self.cfg.disk_cache {
            npz::write(&f, b.data.left(), b.data.right(), &b.slices).map_err(internal)?;
        }
        self.built.push(name.to_string());
        self.mem.insert(key, b.clone());
        Ok(b)
    }

    /// The key a build name's audio is kept under: the sample's chain key, with `.<slice>` for
    /// a slice and `~<stretch>` for a stretched clip's (`Clip::build_name`).
    pub fn build_key(&mut self, song: &Song, name: &str) -> BR<String> {
        // a filtered clip's sample (`<name>!<mHz>:<Q>`) is the key of its sample with the filter
        if let (rest, Some(_)) = filter_parts(name) {
            let k = self.build_key(song, rest)?;
            return Ok(format!("{k}!{}", name.rsplit_once('!').map(|x| x.1).unwrap_or_default()));
        }
        // a warped clip's sample (`<name>#<hash>`) is its sample's key with the hash
        if let Some(rest) = warp_parts(name) {
            let k = self.build_key(song, rest)?;
            return Ok(format!("{k}#{}", name.rsplit_once('#').map(|x| x.1).unwrap_or_default()));
        }
        // a pitched clip's sample (`<name>^<millionths>`) is the key of its sample, pitched
        if let (rest, Some(_)) = pitch_parts(name) {
            let k = self.build_key(song, rest)?;
            return Ok(format!("{k}^{}", name.rsplit_once('^').map(|x| x.1).unwrap_or_default()));
        }
        // a transposed clip's sample (`<name>%<millionths>`) is its sample's key with the shift
        if let (rest, Some(_)) = transpose_parts(name) {
            let k = self.build_key(song, rest)?;
            return Ok(format!("{k}%{}", name.rsplit_once('%').map(|x| x.1).unwrap_or_default()));
        }
        let (plain, r) = stretch_parts(name);
        let (base, sl) = match plain.split_once('.') {
            Some((b, s)) => (b, Some(s)),
            None => (plain, None),
        };
        let mut k = self.chain_key(song, base)?;
        if let Some(s) = sl {
            k = format!("{k}.{s}");
            // the slice's own settings change the audio
            if let (Ok(i), Some(sd)) = (s.parse::<i64>(), song.samples.get(base)) {
                let x = sd.slice_set(i);
                if !x.is_default() {
                    k = format!("{k}[{}]", slice_set_key(&x));
                }
            }
        } else if let Some(sd) = song.samples.get(base) {
            // a sampler plays the whole sample's slices with their settings
            if !sd.slices.is_empty() {
                k = format!("{k}[{}]", sd.slices.iter().map(slice_set_key).collect::<Vec<_>>().join(";"));
            }
        }
        if r.is_some() {
            k = format!("{k}~{}", name.rsplit_once('~').map(|x| x.1).unwrap_or_default());
        }
        Ok(k)
    }

    /// A warped clip's audio (`<name>#<hash>`, `music_model::warp`): its sample read along the
    /// clip's warp map, as long as the clip. The clip is the one in `song` with this name.
    fn warped(&mut self, song: &Song, name: &str, plain: &str) -> BR<Arc<Built>> {
        let key = self.build_key(song, name)?;
        if let Some(b) = self.mem.get(&key) {
            return Ok(b.clone());
        }
        let t = song.timing();
        let Some(c) = song.clips.iter().find(|c| c.warped() && filter_parts(&song.clip_build_name(&t, c)).0 == name) else {
            return Err(internal(format!("no warped clip builds as {name}")));
        };
        let base = plain.split_once('.').map(|x| x.0).unwrap_or(plain);
        let ck = self.chain_key(song, base)?;
        let f = self.cfg.edit_cache.join(format!("{name}_{ck}.npz"));
        if self.cfg.disk_cache && f.is_file() {
            if let Ok(c) = npz::read(&f) {
                let b = Arc::new(built_of_cache(c));
                self.mem.insert(key, b.clone());
                return Ok(b);
            }
        }
        let src = self.sample(song, plain)?;
        let sr = SR as f64;
        let data = if c.reverse { src.data.reversed() } else { (*src.data).clone() };
        let plan = WarpPlan::new(&t, c, data.frames() as f64 / sr, sr);
        let (t0, t1) = song.clip_span(c);
        // two frames over: a clip's frame count can differ by one with its place
        let n = ops::round_i((t1 - t0) * sr).max(0) as usize + 2;
        let y = ops::warp(&data, n, plan.looped(), &|j| plan.frame_at(j), c.transpose.v).map_err(internal)?;
        let b = Arc::new(built_of(y, vec![]));
        if self.cfg.disk_cache {
            npz::write(&f, b.data.left(), b.data.right(), &b.slices).map_err(internal)?;
        }
        self.built.push(name.to_string());
        self.mem.insert(key, b.clone());
        Ok(b)
    }

    /// A sample or slice played stretched (`<name>~<millionths>`, `Clip::build_name`) or
    /// transposed (`<name>%<millionths of a semitone>`): the built sample through the engine's
    /// stretcher, `r` times as long and `semis` semitones up.
    fn stretched(&mut self, song: &Song, name: &str, plain: &str, r: f64, semis: f64) -> BR<Arc<Built>> {
        let key = self.build_key(song, name)?;
        if let Some(b) = self.mem.get(&key) {
            return Ok(b.clone());
        }
        let base = plain.split_once('.').map(|x| x.0).unwrap_or(plain);
        let ck = self.chain_key(song, base)?;
        let f = self.cfg.edit_cache.join(format!("{name}_{ck}.npz"));
        if self.cfg.disk_cache && f.is_file() {
            if let Ok(c) = npz::read(&f) {
                let b = Arc::new(built_of_cache(c));
                self.mem.insert(key, b.clone());
                return Ok(b);
            }
        }
        let src = self.sample(song, plain)?;
        let y = ops::shift(&smp_of(&src), semis, 1.0 / r).map_err(internal)?;
        let slices = src.slices.iter().map(|(a, b)| (ops::round_i(*a as f64 * r) as usize, (ops::round_i(*b as f64 * r) as usize).min(y.frames()))).collect();
        let b = Arc::new(built_of(y, slices));
        if self.cfg.disk_cache {
            npz::write(&f, b.data.left(), b.data.right(), &b.slices).map_err(internal)?;
        }
        self.built.push(name.to_string());
        self.mem.insert(key, b.clone());
        Ok(b)
    }

    /// A sample (or slice, stretched, pitched or warped) played through a clip's own low-pass
    /// (`<name>!<mHz>:<Q in thousandths>`, `Clip::build_name`): the built sample, filtered once,
    /// so a clip that uses it costs the audio thread nothing more than any other clip. Left and
    /// right run through the same filter, from rest, in f64. Lengths and slices stay.
    fn filtered(&mut self, song: &Song, name: &str, rest: &str, hz: f64, q: f64) -> BR<Arc<Built>> {
        let key = self.build_key(song, name)?;
        if let Some(b) = self.mem.get(&key) {
            return Ok(b.clone());
        }
        let src = self.sample(song, rest)?;
        let c = dsp::biquad::rbj(dsp::biquad::Kind::LowPass, hz, 0.0, q, SR as f64);
        let run = |x: &[f32]| -> Vec<f32> {
            let mut st = dsp::biquad::State::default();
            x.iter().map(|v| st.run(&c, *v as f64) as f32).collect()
        };
        let data = AudioData::stereo(run(src.data.left()), run(src.data.right()));
        let b = Arc::new(Built { data: Arc::new(data), slices: src.slices.clone() });
        self.built.push(name.to_string());
        self.mem.insert(key, b.clone());
        Ok(b)
    }

    /// A sample (or slice, or stretched sample) played pitched (`<name>^<millionths of a
    /// semitone>`, `Clip::build_name`): speed and pitch change together, as a sampler's keys do,
    /// so the sample is that much shorter or longer.
    fn pitched(&mut self, song: &Song, name: &str, rest: &str, semis: f64) -> BR<Arc<Built>> {
        let key = self.build_key(song, name)?;
        if let Some(b) = self.mem.get(&key) {
            return Ok(b.clone());
        }
        let src = self.sample(song, rest)?;
        let f = 2f64.powf(semis / 12.0);
        let data = src.data.resample_to((SR as f64 * f).round().max(1.0) as u32, SR as u32);
        let n = data.frames();
        let slices = src.slices.iter().map(|(a, b)| (ops::round_i(*a as f64 / f) as usize, (ops::round_i(*b as f64 / f) as usize).min(n))).collect();
        let b = Arc::new(Built { data: Arc::new(data), slices });
        self.built.push(name.to_string());
        self.mem.insert(key, b.clone());
        Ok(b)
    }

    /// A sample or one slice of it (`bass.3`), or either stretched (`bass~1500000`) or pitched
    /// (`bass^3000000`).
    pub fn sample(&mut self, song: &Song, name: &str) -> BR<Arc<Built>> {
        if let (rest, Some((hz, q))) = filter_parts(name) {
            return self.filtered(song, name, rest, hz, q);
        }
        if let Some(plain) = warp_parts(name) {
            return self.warped(song, name, plain);
        }
        if let (rest, Some(semis)) = pitch_parts(name) {
            return self.pitched(song, name, rest, semis);
        }
        let (rest, semis) = transpose_parts(name);
        let (plain, r) = stretch_parts(rest);
        if semis.is_some() || r.is_some() {
            return self.stretched(song, name, plain, r.unwrap_or(1.0), semis.unwrap_or(0.0));
        }
        match name.split_once('.') {
            Some((base, i)) => {
                let whole = self.whole(song, base)?;
                let cut = slice_of(&whole, name, i)?;
                let set = i.parse::<i64>().ok().and_then(|k| song.samples.get(base).map(|sd| sd.slice_set(k)));
                Ok(Arc::new(match set {
                    Some(x) if !x.is_default() => with_slice_settings(cut, &x)?,
                    _ => cut,
                }))
            }
            None => self.whole(song, name),
        }
    }

    /// What each slice of the whole sample measures. Kept in memory and in a small file beside the
    /// built sample, so a second listing reads neither the audio nor the file.
    pub fn slice_facts_of(&mut self, song: &Song, name: &str) -> BR<Arc<Vec<SliceFacts>>> {
        let chain = self.chain_key(song, name)?;
        let sets: Vec<music_model::song::SliceSet> = song.samples.get(name).map(|sd| sd.slices.iter().filter(|x| !x.is_default()).cloned().collect()).unwrap_or_default();
        let set_text: Vec<String> = sets.iter().map(slice_set_key).collect();
        let key = if set_text.is_empty() { chain } else { format!("{chain}_{:x}", Sha256::digest(set_text.join(",").as_bytes())) };
        if let Some(f) = self.slice_facts.get(&key) {
            return Ok(f.clone());
        }
        let file = self.cfg.edit_cache.join(format!("{name}_{key}.slices.json"));
        let kept = if self.cfg.disk_cache { analysis::slices::read_cache(&file) } else { None };
        let facts = match kept {
            Some(f) => f,
            None => {
                let whole = self.whole(song, name)?;
                let mut facts = analysis::slices::measure(whole.data.left(), whole.data.right(), SR as f64, &whole.slices);
                // a slice with its own settings is measured as it plays: on its own
                for x in &sets {
                    let i = x.slice as usize;
                    let Some(&(a, _)) = whole.slices.get(i) else { continue };
                    let cut = slice_of(&whole, name, &i.to_string())?;
                    let y = with_slice_settings(cut, x)?;
                    let one = analysis::slices::measure(y.data.left(), y.data.right(), SR as f64, &[(0, y.data.frames())]);
                    facts[i] = SliceFacts { start_s: a as f64 / SR as f64, ..one[0] };
                }
                if self.cfg.disk_cache {
                    analysis::slices::write_cache(&file, &facts);
                }
                facts
            }
        };
        let f = Arc::new(facts);
        self.slice_facts.insert(key, f.clone());
        Ok(f)
    }

    /// `edit.measure_root` of a sample or slice, kept per chain key.
    pub fn root_of(&mut self, song: &Song, name: &str) -> BR<Option<f64>> {
        let k = self.build_key(song, name)?;
        if let Some(r) = self.roots.get(&k) {
            return Ok(*r);
        }
        let b = self.sample(song, name)?;
        let r = analysis::measure_root([b.data.left(), b.data.right()], SR as f64);
        self.roots.insert(k, r);
        Ok(r)
    }

    /// `Editor._build`: the source, then each edit in turn.
    fn build_chain(&mut self, song: &Song, name: &str) -> BR<Built> {
        let sd = song.sample(name)?.clone();
        let bpm = song.tempo();
        let mut edits = vec![];
        for t in &sd.edits {
            edits.push((parse_edit(t)?, t.clone()));
        }
        let mut x: Option<Smp> = if sd.from == "resample" {
            if !matches!(edits.first(), Some((Edit::ResampleSynth(..), _)) | Some((Edit::ResampleTrack(..), _))) {
                return Err(BuildError::User(format!("samples.{name}: from = \"resample\" needs a resample edit first")));
            }
            None
        } else {
            let p = self.source(song, &sd.from)?;
            let a = load_audio(&p)?;
            Some(Smp::new(a.left().to_vec(), a.right().to_vec()))
        };
        let mut slices: Vec<(usize, usize)> = vec![];
        for (e, text) in &edits {
            match e {
                Edit::ResampleSynth(part, kw) => {
                    x = Some(self.resample_synth(song, part, kw)?);
                    slices.clear();
                    continue;
                }
                Edit::ResampleTrack(kind, tname, first, last) => {
                    x = Some(self.resample_track(song, kind, tname, *first, *last)?);
                    slices.clear();
                    continue;
                }
                _ => {}
            }
            let Some(cur) = x.as_mut() else {
                return Err(BuildError::User(format!("samples.{name}: no audio before '{text}'")));
            };
            match e {
                Edit::Tune(note) => {
                    let Some(r) = analysis::measure_root(cur.ch(), SR as f64) else {
                        return Err(BuildError::User(format!("samples.{name}: tune: no clear pitch measured, so it can't be tuned")));
                    };
                    *cur = ops::shift(cur, *note as f64 - r, 1.0).map_err(internal)?;
                }
                Edit::Pitch(s) => *cur = ops::shift(cur, *s, 1.0).map_err(internal)?,
                Edit::Stretch(v) => {
                    let dst = v.get(1).copied().unwrap_or(bpm);
                    *cur = ops::shift(cur, 0.0, dst / v[0]).map_err(internal)?;
                }
                Edit::Trim(a, b) => {
                    let n = cur.frames();
                    match ops::trim(cur, a, b, bpm) {
                        Some(y) => *cur = y,
                        None => return Err(BuildError::User(format!("samples.{name}: '{text}' leaves nothing (sample is {:.2} s)", n as f64 / SR as f64))),
                    }
                }
                Edit::Fade(dir, t) => ops::fade(cur, dir == "out", t, bpm),
                Edit::Reverse => {
                    ops::reverse(cur);
                    slices.clear();
                }
                Edit::ChopBeats(beats) => slices = ops::slices_from(&ops::beat_starts(cur.frames(), *beats, bpm), cur.frames()),
                Edit::ChopOnsets(db) => slices = ops::slices_from(&analysis::onsets(cur.ch(), SR as f64, *db, 0.05), cur.frames()),
                Edit::ChopAt(ts) => slices = ops::slices_from(&ops::starts_at(ts, cur.frames(), bpm), cur.frames()),
                Edit::Layer(other, gain_db, own_db) => {
                    let o = self.whole(song, other)?;
                    *cur = ops::layer(cur, &smp_of(&o), *gain_db, *own_db);
                }
                Edit::Drive(d) => *cur = ops::drive(cur, *d),
                Edit::Normalize(p) => ops::normalize(cur, *p),
                Edit::Gain(d) => {
                    let n = cur.frames();
                    ops::gain(cur, 0, n, *d);
                }
                Edit::Silence(a, b) | Edit::Part(a, b, _) => {
                    let n = cur.frames();
                    let Some((f, t)) = ops::span(n, a, b, bpm) else {
                        return Err(BuildError::User(format!("samples.{name}: '{text}' covers nothing (sample is {:.2} s)", n as f64 / SR as f64)));
                    };
                    match e {
                        Edit::Part(_, _, PartOp::Reverse) => {
                            ops::reverse_part(cur, f, t);
                            slices.clear();
                        }
                        Edit::Part(_, _, PartOp::Gain(d)) => ops::gain(cur, f, t, *d),
                        Edit::Part(_, _, PartOp::Normalize(p)) => ops::normalize_part(cur, f, t, *p),
                        Edit::Part(_, _, PartOp::FadeIn) => ops::fade_part(cur, f, t, false),
                        Edit::Part(_, _, PartOp::FadeOut) => ops::fade_part(cur, f, t, true),
                        _ => ops::silence(cur, f, t),
                    }
                }
                Edit::ResampleSynth(..) | Edit::ResampleTrack(..) => unreachable!(),
            }
        }
        let x = x.ok_or_else(|| BuildError::User(format!("samples.{name}: no audio")))?;
        let slices = ops::slices_within(&slices, x.frames());
        Ok(built_of(x, slices))
    }

    /// `edit.render_synth`: one held note of a Surge XT recipe of the song's genre.
    fn resample_synth(&mut self, song: &Song, part: &str, kw: &indexmap::IndexMap<String, String>) -> BR<Smp> {
        if song.info.genre.is_empty() {
            return Err(BuildError::User("synth sounds come from the genre's recipes; set the genre first: song genre=riddim".into()));
        }
        let bpm = match song.info.bpm {
            Some(b) if b.v != 0.0 => b.v,
            _ => return Err(BuildError::User("the song has no BPM yet; set it first: song bpm=140".into())),
        };
        if song.info.key.is_empty() && !kw.contains_key("note") && !part.starts_with("drums.") {
            return Err(BuildError::User("the song has no key yet; set it (song key=\"F minor\") or give note=".into()));
        }
        let gpath = music_model::genres::file(&self.cfg.genres, &song.info.genre);
        let gtext = std::fs::read_to_string(&gpath).map_err(|e| format!("{}: {e}", gpath.display()))?;
        let genre: toml::Value = toml::from_str(&gtext).map_err(|e| format!("{}: {e}", gpath.display()))?;
        let gid = genre.get("meta").and_then(|m| m.get("id")).and_then(|i| i.as_str()).ok_or_else(|| format!("{}: no [meta] id", gpath.display()))?;
        let seed_text = kw.get("seed").map(|s| s.as_str()).unwrap_or("1");
        let seed: i64 = seed_text.trim().parse().map_err(|_| format!("invalid literal for int() with base 10: '{seed_text}'"))?;
        let mut rng = pyrandom::PyRandom::new(seed);
        if catalogue::is_catalogue(part) {
            if part == "drums" { return Err(BuildError::User("drums selects several instruments; use drums.kick, drums.snare, drums.hat_closed, drums.hat_open or drums.perc".into())); }
            if kw.contains_key("recipe") { return Err(BuildError::User("recipe= applies to Surge recipes, not catalogue instruments".into())); }
            let selected = catalogue::select(&self.cfg.repo, gid, part, &mut rng)?;
            let note = match kw.get("note") {
                Some(n) => note_number(n)?,
                None if selected.drum_note.is_some() => selected.drum_note.unwrap(),
                None => { let (root, _) = music_model::song::key_root_mode(&song.info.key)?; note_number(&format!("{root}2"))? }
            };
            let beats_text = kw.get("beats").map(|s| s.as_str()).unwrap_or("4");
            let beats = music_model::py::parse_float(beats_text).ok_or_else(|| format!("could not convert string to float: '{beats_text}'"))?;
            let [l, r] = catalogue::render(&self.cfg.recipe, &selected, note, beats * 60.0 / bpm)?;
            return Ok(Smp::new(l, r));
        }
        let words = kw.get("words").map(|w| w.replace(',', " ")).unwrap_or_default();
        let spec = recipe::build(&self.cfg.recipe, gid, part, &words, &mut rng, bpm, kw.get("recipe").map(|s| s.as_str())).map_err(|e| {
            // Surge XT, the host or the patch files failing is the audio side's fault
            if e.starts_with("Surge XT") || e.starts_with("the plug-in host") || e.contains("are silent") || e.contains("no pitch found") {
                BuildError::Internal(e)
            } else {
                BuildError::User(e)
            }
        })?;
        let note = match kw.get("note") {
            Some(n) => note_number(n)?,
            None => {
                let (root, _) = music_model::song::key_root_mode(&song.info.key)?;
                note_number(&format!("{root}2"))?
            }
        };
        let beats_text = kw.get("beats").map(|s| s.as_str()).unwrap_or("4");
        let beats = music_model::py::parse_float(beats_text).ok_or_else(|| format!("could not convert string to float: '{beats_text}'"))?;
        let hold = beats * 60.0 / bpm;
        let y = recipe::render_note(&self.cfg.recipe, &spec, note, hold).map_err(internal)?;
        let [l, r] = y;
        Ok(Smp::new(l, r))
    }

    /// `Renderer._resample_track`: the effects output of a track or group, bars first..last.
    fn resample_track(&mut self, song: &Song, kind: &str, name: &str, first: i64, last: i64) -> BR<Smp> {
        let t = song.track(name)?;
        if t.kind != kind {
            return Err(BuildError::User(format!("resample {kind} {name}: '{name}' is a {} track", t.kind)));
        }
        let threads = self.cfg.threads;
        let mut src = WithSong { ed: self, song, err: None };
        let r = track::render_chain_out(song, &mut src, name, first, last, threads);
        if let Some(e) = src.err {
            return Err(e);
        }
        let [l, r] = r.map_err(|e| if e.starts_with("render:") { BuildError::Internal(e) } else { BuildError::User(e) })?;
        Ok(Smp::new(l, r))
    }
}

/// The render keys' view of the editor (errors kept with their kind).
struct KeyCalc<'a> {
    ed: &'a mut Editor,
    err: Option<BuildError>,
}

impl SampleKeys for KeyCalc<'_> {
    fn sample_chain_key(&mut self, song: &Song, base: &str) -> Result<String, String> {
        self.ed.chain_key(song, base).map_err(|e| {
            let t = e.text().to_string();
            self.err = Some(e);
            t
        })
    }
}

/// Samples for the engine while a track renders for `resample`: always looked up in the whole
/// song (the render maps only the part of it that feeds the track).
struct WithSong<'a> {
    ed: &'a mut Editor,
    song: &'a Song,
    err: Option<BuildError>,
}

impl WithSong<'_> {
    fn keep<T>(&mut self, r: BR<T>) -> Result<T, String> {
        r.map_err(|e| {
            let t = e.text().to_string();
            if self.err.is_none() {
                self.err = Some(e);
            }
            t
        })
    }
}

impl SampleSource for WithSong<'_> {
    fn get(&mut self, _: &Song, name: &str) -> Result<Arc<Built>, String> {
        let r = self.ed.sample(self.song, name);
        self.keep(r)
    }
    fn root(&mut self, _: &Song, name: &str) -> Result<Option<f64>, String> {
        let r = self.ed.root_of(self.song, name);
        self.keep(r)
    }
}

impl SampleKeys for Editor {
    fn sample_chain_key(&mut self, song: &Song, base: &str) -> Result<String, String> {
        self.chain_key(song, base).map_err(|e| e.text().to_string())
    }
}

/// The editor as the renderer's sample source.
impl SampleSource for Editor {
    fn get(&mut self, song: &Song, name: &str) -> Result<Arc<Built>, String> {
        self.new_request();
        self.sample(song, name).map_err(|e| e.text().to_string())
    }
    fn root(&mut self, song: &Song, name: &str) -> Result<Option<f64>, String> {
        self.new_request();
        self.root_of(song, name).map_err(|e| e.text().to_string())
    }
    /// The chain key (and the slice): it changes whenever the built sample can.
    fn content_key(&mut self, song: &Song, name: &str) -> Result<String, String> {
        self.new_request();
        self.build_key(song, name).map_err(|e| e.text().to_string())
    }
}

/// The chroma key of `measure` (sample_analysis.chroma_key on the mono mix), kept per chain key.
impl crate::measure::KeySource for Editor {
    fn chroma_key(&mut self, song: &Song, name: &str) -> Result<crate::measure::ChromaKey, String> {
        let k = SampleSource::content_key(self, song, name)?;
        if let Some(c) = self.chroma.get(&k) {
            return Ok(c.clone());
        }
        let r = SampleBuilder::chroma_key(self, song, name).map_err(|e| match e {
            SeamError::User(s) | SeamError::Internal(s) => s,
        })?;
        let c = crate::measure::ChromaKey { pc: r.pc, mode: r.mode, corr: r.corr };
        self.chroma.insert(k, c.clone());
        Ok(c)
    }
}

fn seam(e: BuildError) -> SeamError {
    match e {
        BuildError::User(s) => SeamError::User(s),
        BuildError::Internal(s) => SeamError::Internal(s),
    }
}

/// The model's `SampleBuilder` seam (rs_bridge.py's build, root_midi, chroma_key, write_wav).
impl SampleBuilder for Editor {
    fn build(&mut self, song: &Song, name: &str) -> SeamResult<BuiltSample> {
        self.new_request();
        let t0 = Instant::now();
        let b = self.sample(song, name).map_err(seam)?;
        let took = t0.elapsed().as_secs_f64();
        let slices = if name.contains('.') { vec![] } else { b.slices.clone() };
        Ok(BuiltSample { sr: SR, frames: b.data.frames(), peak_db: b.peak_db(), slices, build_s: took })
    }
    fn root_midi(&mut self, song: &Song, name: &str) -> SeamResult<Option<f64>> {
        self.new_request();
        self.root_of(song, name).map_err(seam)
    }
    fn chroma_key(&mut self, song: &Song, name: &str) -> SeamResult<KeyRead> {
        self.new_request();
        let b = self.sample(song, name).map_err(seam)?;
        let m: Vec<f32> = b.data.left().iter().zip(b.data.right()).map(|(l, r)| (l + r) / 2.0).collect();
        let k = analysis::chroma_key(&m, SR as f64);
        Ok(KeyRead { pc: k.pc, mode: k.mode, corr: k.corr })
    }
    fn write_wav(&mut self, song: &Song, name: &str, path: &Path) -> SeamResult<()> {
        self.new_request();
        let b = self.sample(song, name).map_err(seam)?;
        crate::samples::write_wav(path, [b.data.left(), b.data.right()], 24).map_err(|e| SeamError::Internal(e))
    }
    fn write_wav32(&mut self, song: &Song, name: &str, path: &Path) -> SeamResult<()> {
        self.new_request();
        let b = self.sample(song, name).map_err(seam)?;
        crate::samples::write_wav(path, [b.data.left(), b.data.right()], 32).map_err(|e| SeamError::Internal(e))
    }
    fn slice_facts(&mut self, song: &Song, name: &str) -> SeamResult<Vec<SliceFacts>> {
        self.new_request();
        Ok(self.slice_facts_of(song, name).map_err(seam)?.to_vec())
    }
    fn pitch_classes(&mut self, song: &Song, name: &str) -> SeamResult<Option<music_model::theory::PitchRead>> {
        self.new_request();
        let b = self.sample(song, name).map_err(seam)?;
        let h = analysis::tones::tones(&analysis::tones::mono_mix(b.data.left(), b.data.right()), SR as f64).read_all();
        if h.total <= 0.0 {
            return Ok(None);
        }
        Ok(Some(music_model::theory::PitchRead { pcs: h.pcs, pitched: h.pitched() / h.total, held: h.held / h.total, cents: h.cents, agree: h.agree }))
    }
}
