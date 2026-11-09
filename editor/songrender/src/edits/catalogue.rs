//! Selection of catalogue instruments from the framework recipes.
use super::pyrandom::PyRandom;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Selection {
    pub name: String,
    pub spec: Value,
    pub drum_note: Option<i64>,
}

/// Select with the same `random.choice` calls and table order as framework/sound.py.
pub fn select(repo: &Path, genre: &str, part: &str, rng: &mut PyRandom) -> Result<Selection, String> {
    let recipe_path = repo.join("tools/music/framework/recipes").join(format!("{genre}.toml"));
    let recipes: toml::Value = toml::from_str(&std::fs::read_to_string(&recipe_path).map_err(|e| format!("{}: {e}", recipe_path.display()))?).map_err(|e| format!("{}: {e}", recipe_path.display()))?;
    let (name, drum_note) = if let Some(piece) = part.strip_prefix("drums.") {
        let drums = recipes.get("drums").and_then(|v| v.as_table()).ok_or("genre has no drum recipes")?;
        let mut found = None;
        for (key, value) in drums {
            let choices = value.get("choices").and_then(|v| v.as_array()).filter(|a| !a.is_empty()).ok_or_else(|| format!("drums.{key} has no choices"))?;
            let choice = &choices[rng.randbelow(choices.len() as u64) as usize];
            if key == piece {
                let name = choice.get("instrument").and_then(|v| v.as_str()).ok_or_else(|| format!("drums.{key} choice has no instrument"))?;
                let note = choice.get("note").and_then(|v| v.as_integer()).ok_or_else(|| format!("drums.{key} choice has no note"))?;
                found = Some((name.to_owned(), Some(note)));
                break;
            }
        }
        found.ok_or_else(|| format!("unknown drum piece '{piece}'; use drums.<piece> from the genre recipes"))?
    } else {
        let choices = recipes.get("catalogue").and_then(|v| v.get(part)).and_then(|v| v.as_array()).filter(|a| !a.is_empty()).ok_or_else(|| format!("no recipe or catalogue entry for part '{part}'"))?;
        let name = choices[rng.randbelow(choices.len() as u64) as usize].as_str().ok_or("catalogue instrument name must be text")?;
        (name.to_owned(), None)
    };
    let mut files = vec![repo.join("tools/music/instruments.json")];
    let dir = repo.join("tools/music/instruments.d");
    if dir.is_dir() {
        let mut more: Vec<PathBuf> = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        more.sort();
        files.extend(more);
    }
    let mut found = None;
    for file in files {
        let data = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let json: Value = serde_json::from_str(&data).map_err(|e| format!("{}: {e}", file.display()))?;
        if let Some(spec) = json.get("instruments").and_then(|v| v.get(&name)) {
            if found.is_some() { return Err(format!("instrument '{name}' appears in more than one catalogue file")); }
            found = Some(spec.clone());
        }
    }
    Ok(Selection { spec: found.ok_or_else(|| format!("catalogue instrument '{name}' is missing"))?, name, drum_note })
}

pub fn is_catalogue(part: &str) -> bool {
    !matches!(part, "growl" | "bass" | "mid_bass" | "sub" | "lead" | "melody" | "hook" | "pad" | "fx" | "riser" | "impact")
}

static PLUGIN_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Render a selected catalogue instrument, applying its measured gain and transpose.
pub fn render(cfg: &super::recipe::RecipeConfig, selection: &Selection, note: i64, hold: f64) -> Result<[Vec<f32>; 2], String> {
    let engine = selection.spec["engine"].as_str().ok_or_else(|| format!("{}: catalogue engine is missing", selection.name))?;
    let source = selection.spec["source"].as_str().ok_or_else(|| format!("{}: catalogue source is missing", selection.name))?;
    let transpose = selection.spec["transpose"].as_i64().unwrap_or(0);
    let key = note + transpose;
    if !(0..=127).contains(&key) { return Err(format!("{}: MIDI note {key} after transpose is outside 0-127", selection.name)); }
    if !hold.is_finite() || hold <= 0.0 { return Err("resample synth beats must be positive and finite".into()); }
    let events = super::surge::notes_events(&[key], hold);
    // one plugin render at a time in this process, as Python's plugin_lock does: two hosts loading
    // big sample sets at once make each other miss the host's time limits
    let _one_at_a_time = PLUGIN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut audio = match engine {
        "surge" => {
            let patch = cfg.surge.patches.join(format!("{source}.fxp"));
            // Do not use the source-name-only stem cache: a factory patch can change in place.
            super::surge::render_surge(&cfg.surge, &patch, &events, hold + 1.0)?
        }
        "sfizz" => render_sfizz(cfg, &selection.spec, source, &events, hold + 1.0)?,
        other => return Err(format!("{}: unsupported catalogue engine '{other}'", selection.name)),
    };
    if !audio.iter().flatten().any(|s| s.is_finite() && s.abs() > 1e-8) {
        return Err(format!("{} rendered silence for MIDI note {key}; check the SFZ, sample files and playable range", selection.name));
    }
    let gain = super::ops::db2a(selection.spec["gain_db"].as_f64().unwrap_or(0.0)) as f32;
    for channel in &mut audio { for sample in channel { *sample *= gain; } }
    Ok(audio)
}

#[cfg(windows)]
fn render_sfizz(cfg: &super::recipe::RecipeConfig, spec: &Value, source: &str, events: &[super::surge::Midi], duration: f64) -> Result<[Vec<f32>; 2], String> {
    use engine::Device;
    use plugdev::{DeviceOptions, PluginDevice};
    use plughost::{HostOptions, PluginRef};
    let sfz = resolve_sfz(cfg, spec, source)?;
    require_plugin(&cfg.sfizz, "sfizz")?;
    if !cfg.surge.host_exe.is_file() { return Err(format!("plugin host not found: {} (build music-plughost or set MUSIC_PLUGHOST_EXE)", cfg.surge.host_exe.display())); }
    let (mut dev, handle) = PluginDevice::launch(HostOptions { exe: cfg.surge.host_exe.clone(), call_timeout: std::time::Duration::from_secs(120), ..Default::default() }, PluginRef::vst3(cfg.sfizz.to_string_lossy().to_string()), DeviceOptions::offline()).map_err(|e| format!("sfizz: {e}"))?;
    let state = handle.save_state().map_err(|e| format!("sfizz state: {e}"))?;
    let new_state = sfizz_state_with(&state, &sfz)?;
    dev.load_state(&new_state).map_err(|e| format!("sfizz cannot load {}: {e}", sfz.display()))?;
    let cents = spec["fine_tune_cents"].as_f64().unwrap_or(0.0);
    if cents != 0.0 {
        let p = dev.params().into_iter().find(|p| p.name.eq_ignore_ascii_case("Tuning Frequency") || p.name.eq_ignore_ascii_case("Tuning Frequency Hz")).ok_or("sfizz tuning frequency parameter is unavailable")?;
        dev.set_param(p.id, 440.0 * 2f64.powf(-cents / 1200.0));
    }
    // sfizz loads the SFZ asynchronously after state restoration.
    std::thread::sleep(std::time::Duration::from_millis(500));
    super::surge::render_device(dev, handle, events, duration, "sfizz")
}

/// sfizz's saved `state` with the SFZ file swapped for `sfz`. Our state: "MPV3", u32 length,
/// component state, controller state. sfizz's component state: 8 header bytes, i32 path length,
/// the path with a nul, the rest.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn sfizz_state_with(state: &[u8], sfz: &Path) -> Result<Vec<u8>, String> {
    if state.len() < 20 || &state[..4] != b"MPV3" { return Err("sfizz returned an invalid VST3 state".into()); }
    let len = u32::from_le_bytes(state[4..8].try_into().unwrap()) as usize;
    let comp = state.get(8..8 + len).ok_or("sfizz component state is truncated")?;
    let controller = &state[8 + len..];
    if comp.len() < 12 { return Err("sfizz component state is truncated".into()); }
    let old_len = i32::from_le_bytes(comp[8..12].try_into().unwrap());
    if old_len < 0 { return Err("sfizz state has an invalid path length".into()); }
    let rest = comp.get(12 + old_len as usize..).ok_or("sfizz state path is truncated")?;
    let mut path = sfz.to_string_lossy().as_bytes().to_vec();
    path.push(0);
    let mut new_comp = comp[..8].to_vec();
    new_comp.extend_from_slice(&(path.len() as i32).to_le_bytes());
    new_comp.extend_from_slice(&path);
    new_comp.extend_from_slice(rest);
    let mut new_state = b"MPV3".to_vec();
    new_state.extend_from_slice(&(new_comp.len() as u32).to_le_bytes());
    new_state.extend_from_slice(&new_comp);
    new_state.extend_from_slice(controller);
    Ok(new_state)
}

/// Every catalogue instrument, by name, from all the catalogue files.
#[cfg_attr(not(windows), allow(dead_code))]
fn entries(repo: &Path) -> Vec<(String, Value)> {
    let mut files = vec![repo.join("tools/music/instruments.json")];
    if let Ok(d) = std::fs::read_dir(repo.join("tools/music/instruments.d")) {
        let mut more: Vec<PathBuf> = d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        more.sort();
        files.extend(more);
    }
    let mut out = vec![];
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let Ok(json) = serde_json::from_str::<Value>(&text) else { continue };
        if let Some(all) = json.get("instruments").and_then(|v| v.as_object()) {
            out.extend(all.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    out
}

/// The catalogue's SFZ instruments whose files are on this computer. Surge patches aren't here:
/// they come from the plugin's own presets.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn playable(cfg: &super::recipe::RecipeConfig) -> Vec<(String, Value)> {
    let present = |source: &str| match source.strip_prefix("libs:") {
        Some(rel) => library_file(cfg, rel).is_ok(),
        None => template_text(cfg, source).is_ok(),
    };
    entries(&cfg.repo)
        .into_iter()
        .filter(|(_, spec)| spec["engine"] == "sfizz" && spec["transpose"].as_i64().unwrap_or(0) == 0 && spec["source"].as_str().is_some_and(present))
        .collect()
}

/// The SFZ file to play this catalogue instrument on a track, at the level and tuning a catalogue
/// render uses.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn track_sfz(cfg: &super::recipe::RecipeConfig, spec: &Value) -> Result<PathBuf, String> {
    let source = spec["source"].as_str().ok_or("catalogue source is missing")?;
    let base = resolve_sfz(cfg, spec, source)?;
    let gain = spec["gain_db"].as_f64().unwrap_or(0.0);
    let trims: serde_json::Map<String, Value> = (0..128).map(|k: i32| (k.to_string(), serde_json::json!(gain))).collect();
    // the plugin's tuning frequency goes down for a positive correction: see render_sfizz
    let tune = -spec["fine_tune_cents"].as_f64().unwrap_or(0.0);
    super::sfz::build(&base, &serde_json::json!({ "trim_db": trims, "tune_add": tune }), &cfg.cache)
}

#[cfg(not(windows))]
fn render_sfizz(_: &super::recipe::RecipeConfig, _: &Value, _: &str, _: &[super::surge::Midi], _: f64) -> Result<[Vec<f32>; 2], String> {
    Err("sfizz rendering requires the Windows plugin host".into())
}

/// The repo SFZ template for `source` with `$VSCO` and `$VCSL` filled in, and its path.
fn template_text(cfg: &super::recipe::RecipeConfig, source: &str) -> Result<(PathBuf, String), String> {
    let file = if source.ends_with(".sfz") { source.to_string() } else { format!("{source}.sfz") };
    let path = cfg.repo.join("tools/music/sfz").join(&file);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("SFZ template {} cannot be read ({e}); check the catalogue source '{source}' in instruments.json", path.display()))?;
    for (token, dir) in [("$VSCO", cfg.tools.join("VSCO-2-CE")), ("$VCSL", cfg.tools.join("VCSL"))] {
        if text.contains(token) && !dir.is_dir() { return Err(format!("sample library {} is missing; install it with setup.py before rendering {source}", dir.display())); }
    }
    let posix = |p: PathBuf| p.to_string_lossy().replace('\\', "/");
    let text = text.replace("$VSCO", &posix(cfg.tools.join("VSCO-2-CE"))).replace("$VCSL", &posix(cfg.tools.join("VCSL")));
    Ok((path, text))
}

fn library_file(cfg: &super::recipe::RecipeConfig, rel: &str) -> Result<PathBuf, String> {
    let path = cfg.tools.join("libs").join(rel);
    if !path.is_file() { return Err(format!("{} is missing; install library '{}' using setup.py --libs", path.display(), rel.split('/').next().unwrap_or(rel))); }
    Ok(path)
}

fn resolve_sfz(cfg: &super::recipe::RecipeConfig, spec: &Value, source: &str) -> Result<PathBuf, String> {
    if let Some(rel) = source.strip_prefix("libs:") {
        let path = library_file(cfg, rel)?;
        if ["trim_db", "sfz_overrides", "keep_keys"].iter().any(|k| spec.get(*k).is_some_and(|v| !v.is_null())) {
            return super::sfz::build(&path, spec, &cfg.cache);
        }
        return Ok(path);
    }
    let (path, text) = template_text(cfg, source)?;
    let dir = cfg.cache.join("sfz"); std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let out = dir.join(format!("{}_{}.sfz", path.file_stem().unwrap_or_default().to_string_lossy(), super::key::sha24(&text)));
    if !out.exists() { std::fs::write(&out, text).map_err(|e| format!("{}: {e}", out.display()))?; }
    Ok(out)
}

fn require_plugin(path: &Path, what: &str) -> Result<(), String> {
    if path.exists() { Ok(()) } else { Err(format!("{what} plugin not found: {}; install it (setup.py) or add its VST3 folder to plugin_folders in the settings", path.display())) }
}

/// Include the catalogue entry, the recipe, the plugin and every file the sound is made from in the
/// edit cache key: the SFZ template or library file with its includes, each sample file it names
/// (size and modified time), the Surge patch. Unrelated files in a sample library do not count.
pub fn dependency_key(cfg: &super::recipe::RecipeConfig, genre: &str, part: &str, seed: i64) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let selected = select(&cfg.repo, genre, part, &mut PyRandom::new(seed))?;
    let mut h = Sha256::new();
    h.update(selected.name.as_bytes()); h.update(selected.spec.to_string().as_bytes()); h.update(format!("{:?}", selected.drum_note).as_bytes());
    let recipe = cfg.recipes.join(format!("{genre}.toml"));
    h.update(std::fs::read(&recipe).map_err(|e| format!("{}: {e}", recipe.display()))?);
    let source = selected.spec["source"].as_str().ok_or("catalogue source is missing")?;
    let engine = selected.spec["engine"].as_str().ok_or("catalogue engine is missing")?;
    let mut todo = vec![];
    match engine {
        "surge" => {
            require_plugin(&cfg.surge.vst3, "Surge XT")?;
            let patch = cfg.surge.patches.join(format!("{source}.fxp"));
            if !patch.is_file() { return Err(format!("Surge patch {} is missing; check the catalogue source '{source}' and the Surge XT factory patches folder", patch.display())); }
            todo.push(patch); todo.push(cfg.surge.vst3.clone());
        }
        "sfizz" => {
            require_plugin(&cfg.sfizz, "sfizz")?;
            todo.push(cfg.sfizz.clone());
            if let Some(rel) = source.strip_prefix("libs:") {
                let src = library_file(cfg, rel)?;
                let (text, files) = super::sfz::flatten_files(&src)?;
                todo.extend(files);
                todo.extend(super::sfz::referenced_samples(&text, src.parent().unwrap_or(Path::new(""))));
            } else {
                let (path, text) = template_text(cfg, source)?;
                todo.push(path);
                todo.extend(super::sfz::referenced_samples(&text, &cfg.repo.join("tools/music/sfz")));
            }
        }
        other => return Err(format!("unsupported catalogue engine '{other}'")),
    }
    // a sample file the SFZ names but the library lacks plays nothing; hash it as absent
    todo.sort(); todo.dedup();
    while let Some(path) = todo.pop() {
        h.update(path.to_string_lossy().as_bytes());
        match std::fs::symlink_metadata(&path) {
            Ok(m) => {
                if m.file_type().is_symlink() { return Err(format!("catalogue dependency {} is a symbolic link; replace it with the file", path.display())); }
                h.update(m.len().to_le_bytes());
                h.update(m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0).to_le_bytes());
                if m.is_dir() {
                    // a plugin bundle: a few files
                    let mut children: Vec<_> = std::fs::read_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?.map(|e| e.map(|e| e.path()).map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
                    children.sort();
                    todo.extend(children.into_iter().rev());
                }
            }
            Err(_) => h.update(b"absent"),
        }
    }
    Ok(h.finalize().iter().map(|x| format!("{x:02x}")).collect())
}
