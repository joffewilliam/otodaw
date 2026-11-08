//! A hosted plugin's presets and the stars on them (docs/editor.md, the plugin presets list). The
//! page's `plugin_presets` and `plugin_favourite` and the agent's tools of the same names call
//! these.

use music_model::seams::Plugins;
use music_model::song::{plugin_key_of, Song, INSTRUMENT_FX};
use serde_json::{json, Value};
use std::path::Path;

/// The `[plugins]` key of the plugin at `fx` ("instrument", or the effect's place from 1) on
/// `track`.
pub fn plugin_key(song: &Song, track: &str, fx: &str) -> Result<String, String> {
    let t = song.track(track)?;
    if fx == INSTRUMENT_FX {
        if t.instrument.is_empty() {
            return Err(format!("{track} has no plugin instrument"));
        }
        return Ok(t.instrument.clone());
    }
    let n: usize = fx.parse().map_err(|_| format!("effect '{fx}': use its place in the chain"))?;
    let spec = t.fx.get(n.wrapping_sub(1)).ok_or_else(|| format!("{track} has no effect {fx}"))?;
    plugin_key_of(spec).map(|k| k.to_string()).ok_or_else(|| format!("effect {fx} on {track} is not a plugin"))
}

/// The presets of the hosted plugin at `fx` (an effect's place, or "instrument") on `track`, and the
/// ones starred for it in the settings `file`: `{ names: [...], favourites: [...], state }`. A
/// built-in effect or instrument, or a plugin that reports no presets, has none.
pub fn preset_list(song: &Song, track: &str, fx: &str, plugins: &mut dyn Plugins, settings_file: &Path) -> Value {
    let none = json!({ "names": [], "favourites": [], "state": "" });
    let Ok(key) = plugin_key(song, track, fx) else { return none };
    let p = &song.plugins[&key];
    if p.is_builtin() {
        return none;
    }
    let names = plugins.presets(&p.id).unwrap_or_default();
    if names.is_empty() {
        return none;
    }
    // a star on a preset the plugin no longer has is not shown
    let favourites: Vec<String> = crate::settings::favourites(settings_file, &p.id).into_iter().filter(|f| names.contains(f)).collect();
    json!({ "names": names, "favourites": favourites, "state": p.state })
}

/// Star (`on`) or unstar preset `name` of the plugin at `fx` on `track`, kept per plugin in the
/// settings `file`, not in the song. Returns the plugin's starred presets.
pub fn set_favourite(song: &Song, track: &str, fx: &str, name: &str, on: bool, settings_file: &Path, code: &Path) -> Result<Vec<String>, String> {
    let key = plugin_key(song, track, fx)?;
    let id = song.plugins[&key].id.clone();
    crate::settings::set_favourite(settings_file, code, &id, name, on)
}
