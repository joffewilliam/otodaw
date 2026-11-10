//! Sounds of plugins on Spitfire's sample engine (BBC Symphony Orchestra). The plugin has no
//! preset list a host can read, but its state is XML that names each patch it plays, and the
//! vendor ships that same state for each of its own presets in the library's `NKS` folder.
//!
//! A slot (`<ARTIC>`) of the state is one articulation: `a_name` is the patch (the patch file's
//! name), and `rr_neighbourMin` / `rr_neighbourMax` are the keys it plays: a note outside them is
//! silent, whatever the patch holds. A sound here is one slot of one vendor preset, loaded alone
//! with the preset's own settings, so it plays that instrument and articulation across its keys.
//!
//! The library also holds a patch file for every articulation of the larger editions. In the
//! Discover edition most of those play the same audio as one of the preset's slots, and some play
//! nothing, so patch files alone are not a list of sounds.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    /// What the search shows: `Discover Brass/Horn - Long`.
    pub preset: String,
    pub a_name: String,
    pub family: String,
    pub name: String,
}

/// `v1.5.0/Discover Brass/BBCSODi_a___Horn___Long_(Muted)` -> the patch it names, or None for a
/// file not named this way.
fn parse(rel: &str) -> Option<Patch> {
    let mut path: Vec<&str> = rel.split('/').collect();
    let stem = path.pop()?;
    let folder = path.pop().unwrap_or_default();
    let parts: Vec<&str> = stem.split("___").collect();
    let [head, inst, artic] = parts.as_slice() else { return None };
    let letter = head.rsplit('_').next().filter(|l| !l.is_empty())?;
    let (inst, artic) = (inst.replace('_', " "), artic.replace('_', " "));
    let name = format!("{inst} - {artic}");
    Some(Patch {
        preset: format!("{folder}/{name}"),
        a_name: format!("{letter} - {name}"),
        family: folder.rsplit(' ').next().unwrap_or(folder).to_string(),
        name,
    })
}

/// The patch folders of `plugin` in the vendor's settings file (`Spitfire.properties`, JSON).
pub fn patch_roots(properties: &Path, plugin: &str) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(properties) else { return vec![] };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return vec![] };
    json[plugin]["patches"].as_array().map(|a| a.iter().filter_map(|r| r.as_str()).map(PathBuf::from).collect()).unwrap_or_default()
}

/// Every patch named the BBC way among `files` (patch files, relative to their root, no
/// extension).
pub fn patches(files: &[String]) -> Vec<Patch> {
    let mut out: Vec<Patch> = files.iter().filter_map(|rel| parse(rel)).collect();
    // the same patch in two versions of a library: keep the newest, which sorts last
    out.reverse();
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(p.preset.clone()));
    out.sort_by(|a, b| a.preset.cmp(&b.preset));
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// `xml` with each value after `before` (up to the next `"`) replaced by `value`.
fn replace_values(xml: &str, before: &str, value: &str) -> (String, usize) {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    let mut n = 0;
    while let Some(i) = rest.find(before) {
        let start = i + before.len();
        let Some(len) = rest[start..].find('"') else { break };
        out.push_str(&rest[..start]);
        out.push_str(value);
        rest = &rest[start + len..];
        n += 1;
    }
    out.push_str(rest);
    (out, n)
}

/// The value after the first `before` in `xml`, up to the next `"`.
fn value_after<'a>(xml: &'a str, before: &str) -> Option<&'a str> {
    let start = xml.find(before)? + before.len();
    let len = xml[start..].find('"')?;
    Some(&xml[start..start + len])
}

fn setting<'a>(xml: &'a str, id: &str) -> Option<&'a str> {
    value_after(xml, &format!("id=\"{id}\" value=\""))
}

fn with_setting(xml: &str, id: &str, value: &str) -> String {
    replace_values(xml, &format!("id=\"{id}\" value=\""), &escape(value)).0
}

/// Where each slot (`<ARTIC>...</ARTIC>`) of a state's XML starts and ends.
fn slots(xml: &str) -> Vec<(usize, usize)> {
    const OPEN: &str = "<ARTIC>";
    const CLOSE: &str = "</ARTIC>";
    let mut out = vec![];
    let mut at = 0;
    while let Some(i) = xml[at..].find(OPEN) {
        let start = at + i;
        let Some(len) = xml[start..].find(CLOSE) else { break };
        at = start + len + CLOSE.len();
        out.push((start, at));
    }
    out
}

/// Every key: the window of a slot whose patch has no vendor preset to take it from. The patch
/// then plays every key it holds.
const EVERY_KEY: (u8, u8) = (0, 127);

/// `xml` with only slot `index` left, selected, and optionally renamed and given a key window.
fn one_slot(xml: &str, index: usize, a_name: Option<&str>, window: Option<(u8, u8)>) -> Option<String> {
    let all = slots(xml);
    let &(start, end) = all.get(index)?;
    let mut slot = with_setting(&xml[start..end], "a_active", "2");
    if let Some(name) = a_name {
        slot = with_setting(&slot, "a_name", name);
    }
    if let Some((low, high)) = window {
        slot = with_setting(&with_setting(&slot, "rr_neighbourMin", &low.to_string()), "rr_neighbourMax", &high.to_string());
    }
    Some(format!("{}{slot}{}", &xml[..all[0].0], &xml[all[all.len() - 1].1..]))
}

/// `j - Basses - Long` -> `j - Basses`: the instrument a patch belongs to.
fn instrument(a_name: &str) -> &str {
    a_name.rsplit_once(" - ").map(|x| x.0).unwrap_or(a_name)
}

/// `j - Basses - Long` -> `Basses - Long`: a patch's name without its sorting letter.
fn without_letter(a_name: &str) -> &str {
    match a_name.split_once(" - ") {
        Some((letter, rest)) if !letter.contains(' ') && rest.contains(" - ") => rest,
        _ => a_name,
    }
}

/// One sound the plugin's own presets hold: one slot of a vendor preset.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    /// What the search shows: `Discover Strings/Basses - Long`.
    pub preset: String,
    pub a_name: String,
    pub family: String,
    /// The lowest and highest key the vendor's preset lets this slot play.
    pub low: u8,
    pub high: u8,
    /// The preset's state XML with only this slot, selected.
    xml: String,
}

impl Sound {
    /// The plugin's state playing this sound. `wrapper` is any state of the plugin: its XML is
    /// replaced.
    pub fn state(&self, wrapper: &[u8]) -> Result<Vec<u8>, String> {
        with_xml(wrapper, &self.xml)
    }
}

/// The plugin state XML inside an NKS preset file (`.nksf`): a RIFF file of kind `NIKS` whose
/// `PCHK` chunk holds the state chunk ("VC2!", u32 XML size, XML). In the vendor's files the XML
/// is shorter than its size says and a zero byte ends it, so it is read up to that byte or the
/// end of the chunk.
pub fn nks_xml(file: &[u8]) -> Option<String> {
    if file.get(..4)? != b"RIFF" || file.get(8..12)? != b"NIKS" {
        return None;
    }
    let mut at = 12;
    while let Some(head) = file.get(at..at + 8) {
        let size = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize;
        let body = file.get(at + 8..at + 8 + size)?;
        if &head[..4] == b"PCHK" {
            let i = find(body, b"VC2!")?;
            let n = u32::from_le_bytes(body.get(i + 4..i + 8)?.try_into().unwrap()) as usize;
            let xml = body.get(i + 8..)?;
            let xml = &xml[..n.min(xml.len())];
            let xml = &xml[..xml.iter().position(|b| *b == 0).unwrap_or(xml.len())];
            return std::str::from_utf8(xml).ok().filter(|s| s.contains("</ARTICS>")).map(|s| s.to_string());
        }
        at += 8 + size + (size & 1);
    }
    None
}

/// The sounds of the vendor's presets. `presets` are the state XMLs of the library's NKS preset
/// files (`nks_xml`), `files` its patch files (relative to their root, no extension). A slot
/// whose patch file isn't installed is left out: the plugin would play nothing for it.
pub fn sounds(presets: &[String], files: &[String]) -> Vec<Sound> {
    let mut out: Vec<Sound> = vec![];
    for xml in presets {
        let family = value_after(xml, "<META family=\"").map(unescape).unwrap_or_default();
        for index in 0..slots(xml).len() {
            let Some(one) = one_slot(xml, index, None, None) else { continue };
            let Some(a_name) = setting(&one, "a_name").map(unescape) else { continue };
            // the patch file of `j - Basses - Long` ends in `_j___Basses___Long`
            let end = format!("_{}", a_name.replace(" - ", "___").replace(' ', "_"));
            let Some(file) = files.iter().rev().find(|f| f.ends_with(&end)) else { continue };
            let folder = file.rsplit('/').nth(1).unwrap_or_default();
            let key = |id: &str, or: u8| setting(&one, id).and_then(|v| v.parse::<u8>().ok()).unwrap_or(or);
            let (low, high) = (key("rr_neighbourMin", EVERY_KEY.0), key("rr_neighbourMax", EVERY_KEY.1));
            let preset = if folder.is_empty() { without_letter(&a_name).to_string() } else { format!("{folder}/{}", without_letter(&a_name)) };
            if out.iter().all(|s| s.preset != preset) {
                out.push(Sound { preset, a_name, family: family.clone(), low, high, xml: one });
            }
        }
    }
    out.sort_by(|a, b| a.preset.cmp(&b.preset));
    out
}

fn add_u32(bytes: &mut [u8], at: usize, delta: i64, big_endian: bool) -> Result<(), String> {
    let raw: [u8; 4] = bytes.get(at..at + 4).ok_or("the plugin's state is truncated")?.try_into().unwrap();
    let old = if big_endian { u32::from_be_bytes(raw) } else { u32::from_le_bytes(raw) };
    let new = u32::try_from(old as i64 + delta).map_err(|_| "the plugin's state has a bad length")?;
    bytes[at..at + 4].copy_from_slice(&if big_endian { new.to_be_bytes() } else { new.to_le_bytes() });
    Ok(())
}

/// The plugin has finished loading its default sound: until then its state names no patch.
pub fn names_a_patch(state: &[u8]) -> bool {
    find(state, b"id=\"a_name\"").is_some()
}

fn find(hay: &[u8], what: &[u8]) -> Option<usize> {
    hay.windows(what.len()).position(|w| w == what)
}

/// Where the XML of a plugin state starts and ends. Our state: "MPV3", u32 length
/// (little-endian), then the plugin's: a "CcnK" header with a big-endian byte size, a big-endian
/// chunk size right before the chunk, and the chunk: "VC2!", u32 XML size (little-endian), XML.
fn xml_span(state: &[u8]) -> Result<(usize, usize), String> {
    if state.len() < 8 || &state[..4] != b"MPV3" {
        return Err("the plugin returned an unknown state".into());
    }
    let i = find(state, b"VC2!").ok_or("the plugin's state has no patch list")?;
    if i < 4 {
        return Err("the plugin's state is truncated".into());
    }
    let size = u32::from_le_bytes(state.get(i + 4..i + 8).ok_or("the plugin's state is truncated")?.try_into().unwrap()) as usize;
    if state.len() < i + 8 + size {
        return Err("the plugin's state is truncated".into());
    }
    Ok((i + 8, i + 8 + size))
}

/// The XML of a plugin state.
fn xml_of(state: &[u8]) -> Result<&str, String> {
    let (start, end) = xml_span(state)?;
    std::str::from_utf8(&state[start..end]).map_err(|_| "the plugin's state isn't text".into())
}

/// `state` with its XML replaced by `xml`, and every length that counts it.
fn with_xml(state: &[u8], xml: &str) -> Result<Vec<u8>, String> {
    let (start, end) = xml_span(state)?;
    let i = start - 8;
    let delta = xml.len() as i64 - (end - start) as i64;
    let mut head = state[..i].to_vec();
    add_u32(&mut head, 4, delta, false)?;
    let ccnk = find(&head, b"CcnK").ok_or("the plugin's state has no header")?;
    add_u32(&mut head, ccnk + 4, delta, true)?;
    add_u32(&mut head, i - 4, delta, true)?;
    let mut out = head;
    out.extend_from_slice(b"VC2!");
    out.extend_from_slice(&(xml.len() as u32).to_le_bytes());
    out.extend_from_slice(xml.as_bytes());
    out.extend_from_slice(&state[end..]);
    Ok(out)
}

/// The plugin's default `state` playing `patch`, for a library with no vendor presets to take
/// the sound's settings from: the default state's first slot alone, renamed, playing every key.
pub fn patch_state(state: &[u8], patch: &Patch) -> Result<Vec<u8>, String> {
    let xml = one_slot(xml_of(state)?, 0, Some(&patch.a_name), Some(EVERY_KEY)).ok_or("the plugin's state names no patch")?;
    let (xml, _) = replace_values(&xml, "<META family=\"", &escape(&patch.family));
    let (xml, _) = replace_values(&xml, "\" name=\"", &escape(&patch.name));
    with_xml(state, &xml)
}

/// The patch and family of a state the first version of this module made: the plugin's default
/// state with every slot given the same patch name (and the default's key window, so a patch
/// played only where its keys met the default's) and the preset renamed to the patch's name
/// without its letter. No vendor preset or plugin window makes such a state.
fn first_version(xml: &str) -> Option<(String, String)> {
    let all = slots(xml);
    if all.len() < 2 {
        return None;
    }
    let name = setting(&xml[all[0].0..all[0].1], "a_name")?;
    if all.iter().any(|&(a, b)| setting(&xml[a..b], "a_name") != Some(name)) {
        return None;
    }
    let family = value_after(xml, "<META family=\"")?;
    let preset = value_after(&xml[xml.find("<META ")?..], "\" name=\"")?;
    let name = unescape(name);
    (unescape(preset) == without_letter(&name)).then(|| (name, unescape(family)))
}

/// `state` is one the first version of this module made: `repaired` rebuilds it.
pub fn is_first_version(state: &[u8]) -> bool {
    xml_of(state).ok().and_then(first_version).is_some()
}

/// A state the first version of this module made, rebuilt so its patch plays its own keys; None
/// for any other state. The patch keeps its name. It gets the settings of the vendor's preset for
/// it; when the vendor has none (a patch of a larger edition), those of a preset of the same
/// instrument, or else of the same family, and every key.
pub fn repaired(state: &[u8], sounds: &[Sound]) -> Option<Vec<u8>> {
    let xml = xml_of(state).ok()?;
    let (a_name, family) = first_version(xml)?;
    let xml = if let Some(s) = sounds.iter().find(|s| s.a_name == a_name) {
        s.xml.clone()
    } else if let Some(s) = sounds.iter().find(|s| instrument(&s.a_name) == instrument(&a_name)).or_else(|| sounds.iter().find(|s| s.family == family)) {
        one_slot(&s.xml, 0, Some(&a_name), Some(EVERY_KEY))?
    } else {
        one_slot(xml, 0, None, Some(EVERY_KEY))?
    };
    with_xml(state, &xml).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn horn() -> Patch {
        parse("v1.5.0/Discover Brass/BBCSODi_a___Horn___Long_(Muted)").unwrap()
    }

    #[test]
    fn a_patch_file_gives_the_name_the_plugin_uses() {
        let p = horn();
        assert_eq!(p.a_name, "a - Horn - Long (Muted)");
        assert_eq!(p.preset, "Discover Brass/Horn - Long (Muted)");
        assert_eq!(p.family, "Brass");
        assert!(parse("v1/LABS_Electric_Piano_Chorus").is_none());
    }

    fn state(xml: &str) -> Vec<u8> {
        let mut chunk = b"VC2!".to_vec();
        chunk.extend_from_slice(&(xml.len() as u32).to_le_bytes());
        chunk.extend_from_slice(xml.as_bytes());
        let mut body = b"CcnK".to_vec();
        body.extend_from_slice(&((16 + chunk.len()) as u32).to_be_bytes());
        body.extend_from_slice(b"FBChpad_");
        body.extend_from_slice(&(chunk.len() as u32).to_be_bytes());
        body.extend_from_slice(&chunk);
        let mut s = b"MPV3".to_vec();
        s.extend_from_slice(&((body.len() + 5) as u32).to_le_bytes());
        s.extend_from_slice(&body);
        s.extend_from_slice(b"TAIL!");
        s
    }

    fn slot(name: &str, active: u8, keyswitch: u8, low: u8, high: u8) -> String {
        format!(
            r#"<ARTIC><SETTING id="a_name" value="{name}"/><SETTING id="a_active" value="{active}"/><SETTING id="t_keyswitch" value="{keyswitch}"/><SETTING id="rr_neighbourMin" value="{low}"/><SETTING id="rr_neighbourMax" value="{high}"/><MIX><SETTING id="m_mono" value="0.0" micId="1"/></MIX></ARTIC>"#
        )
    }

    fn preset(family: &str, name: &str, tight: &str, slots: &[String]) -> String {
        format!(
            r#"<?xml version="0" encoding="UTF-8"?> <A><META family="{family}" name="{name}" productMode="10"/><ARTICS><SETTING id="p_octave" value="0"/>{}</ARTICS><PARAMETERS><PARAM id="i_tight" value="{tight}" cc="18"/></PARAMETERS></A>"#,
            slots.concat()
        )
    }

    fn basses() -> String {
        preset("Strings", "Discover - Basses", "0.0", &[slot("j - Basses - Long", 2, 0, 24, 54), slot("j - Basses - Short Pizzicato", 0, 2, 24, 54)])
    }

    fn horns() -> String {
        preset("Brass", "Discover - Horns a4", "0.5", &[slot("b - Horns a4 - Long", 2, 0, 33, 77), slot("b - Horns a4 - Short Staccatissimo", 0, 1, 33, 77)])
    }

    fn piano() -> String {
        preset("Piano", "Discover - Piano", "0.5", &[slot("Piano", 2, 0, 21, 108)])
    }

    fn files() -> Vec<String> {
        [
            "v1.5.0/Discover Brass/BBCSODi_a___Horn___Long_(Muted)",
            "v1.5.0/Discover Brass/BBCSODi_b___Horns_a4___Long",
            "v1.5.0/Discover Brass/BBCSODi_b___Horns_a4___Long_(Muted)",
            "v1.5.0/Discover Brass/BBCSODi_b___Horns_a4___Short_Staccatissimo",
            "v1.5.0/Discover Strings/BBCSODi_j___Basses___Long",
            "v1.5.0/Discover Strings/BBCSODi_j___Basses___Short_Pizzicato",
            "v1.7.0/Discover Piano/BBCSO_Discover_Piano_Piano",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    fn all() -> Vec<Sound> {
        sounds(&[horns(), piano(), basses()], &files())
    }

    fn nksf(xml: &str) -> Vec<u8> {
        let mut pchk = 1u32.to_le_bytes().to_vec();
        pchk.extend_from_slice(b"VC2!");
        // as in the vendor's files: the size is that of a longer XML, and a zero byte ends this one
        pchk.extend_from_slice(&(xml.len() as u32 + 4725).to_le_bytes());
        pchk.extend_from_slice(xml.as_bytes());
        pchk.push(0);
        let mut body = b"NIKS".to_vec();
        for (id, data) in [(b"PLID", &b"odd"[..]), (b"PCHK", &pchk[..]), (b"NISI", &b"x"[..])] {
            body.extend_from_slice(id);
            body.extend_from_slice(&(data.len() as u32).to_le_bytes());
            body.extend_from_slice(data);
            if data.len() % 2 == 1 {
                body.push(0);
            }
        }
        let mut f = b"RIFF".to_vec();
        f.extend_from_slice(&(body.len() as u32).to_le_bytes());
        f.extend_from_slice(&body);
        f
    }

    #[test]
    fn a_preset_file_gives_the_state_the_vendor_made() {
        assert_eq!(nks_xml(&nksf(&basses())).as_deref(), Some(&basses()[..]));
        assert_eq!(nks_xml(b"RIFF\x04\0\0\0WAVE"), None);
        assert_eq!(nks_xml(&nksf(&basses())[..40]), None);
    }

    #[test]
    fn each_slot_of_a_vendor_preset_is_one_sound() {
        let got = all();
        let names: Vec<&str> = got.iter().map(|s| s.preset.as_str()).collect();
        assert_eq!(names, ["Discover Brass/Horns a4 - Long", "Discover Brass/Horns a4 - Short Staccatissimo", "Discover Piano/Piano", "Discover Strings/Basses - Long", "Discover Strings/Basses - Short Pizzicato"]);
        let pizz = &got[4];
        assert_eq!((pizz.a_name.as_str(), pizz.family.as_str(), pizz.low, pizz.high), ("j - Basses - Short Pizzicato", "Strings", 24, 54));
        // its own slot alone, selected, with the preset's own settings around it
        assert_eq!(pizz.xml, preset("Strings", "Discover - Basses", "0.0", &[slot("j - Basses - Short Pizzicato", 2, 2, 24, 54)]));
        assert_eq!(got[0].xml, preset("Brass", "Discover - Horns a4", "0.5", &[slot("b - Horns a4 - Long", 2, 0, 33, 77)]));
    }

    #[test]
    fn a_patch_file_with_no_vendor_slot_is_not_a_sound() {
        assert!(patches(&files()).iter().any(|p| p.preset == "Discover Brass/Horn - Long (Muted)"));
        assert!(all().iter().all(|s| !s.preset.contains("Muted")));
    }

    #[test]
    fn a_slot_whose_patch_file_is_missing_is_not_a_sound() {
        let got = sounds(&[basses()], &["v1.5.0/Discover Strings/BBCSODi_j___Basses___Long".to_string()]);
        assert_eq!(got.iter().map(|s| s.preset.as_str()).collect::<Vec<_>>(), ["Discover Strings/Basses - Long"]);
    }

    #[test]
    fn a_sound_replaces_the_xml_and_every_length_that_counts_it() {
        let got = all();
        let out = got[3].state(&state("<A>the plugin's default</A>")).unwrap();
        assert_eq!(out, state(&preset("Strings", "Discover - Basses", "0.0", &[slot("j - Basses - Long", 2, 0, 24, 54)])));
        assert!(got[3].state(b"nope").is_err());
    }

    #[test]
    fn a_patch_with_no_vendor_preset_plays_alone_on_every_key() {
        let default = preset("Strings", "Violins", "0.0", &[slot("b - Violins - Long", 2, 0, 55, 97), slot("b - Violins - Short", 0, 1, 55, 97)]);
        let out = patch_state(&state(&default), &horn()).unwrap();
        assert_eq!(out, state(&preset("Brass", "Horn - Long (Muted)", "0.0", &[slot("a - Horn - Long (Muted)", 2, 0, 0, 127)])));
        assert!(patch_state(&state("<A/>"), &horn()).is_err());
        assert!(patch_state(b"nope", &horn()).is_err());
    }

    /// What the first version of this module made for `a_name`: the default state (Violins 1,
    /// keys 55-97) with every slot renamed.
    fn first(family: &str, a_name: &str) -> Vec<u8> {
        state(&preset(family, without_letter(a_name), "0.0", &[slot(a_name, 2, 0, 55, 97), slot(a_name, 0, 1, 55, 97), slot(a_name, 0, 2, 55, 97)]))
    }

    #[test]
    fn a_first_version_state_is_rebuilt_with_the_keys_of_its_patch() {
        let got = all();
        // a vendor sound: exactly what choosing it now gives
        let basses = repaired(&first("Strings", "j - Basses - Long"), &got).unwrap();
        assert_eq!(basses, got[3].state(&state("")).unwrap());
        // a patch of a larger edition: its own name, its instrument's settings, every key
        let muted = repaired(&first("Brass", "b - Horns a4 - Long (Muted)"), &got).unwrap();
        assert_eq!(muted, state(&preset("Brass", "Discover - Horns a4", "0.5", &[slot("b - Horns a4 - Long (Muted)", 2, 0, 0, 127)])));
        // an instrument with no vendor preset: the settings of its family
        let solo = repaired(&first("Brass", "a - Horn - Long"), &got).unwrap();
        assert_eq!(solo, state(&preset("Brass", "Discover - Horns a4", "0.5", &[slot("a - Horn - Long", 2, 0, 0, 127)])));
        // no vendor preset at all: its own first slot, every key
        let alone = repaired(&first("Brass", "a - Horn - Long"), &[]).unwrap();
        assert_eq!(alone, state(&preset("Brass", "Horn - Long", "0.0", &[slot("a - Horn - Long", 2, 0, 0, 127)])));
    }

    #[test]
    fn any_other_state_is_left_alone() {
        let got = all();
        // the vendor's preset, a sound chosen now, a rebuilt state, one slot, no slots, not a state
        assert_eq!(repaired(&state(&basses()), &got), None);
        assert_eq!(repaired(&got[0].state(&state("")).unwrap(), &got), None);
        assert_eq!(repaired(&repaired(&first("Brass", "a - Horn - Long"), &got).unwrap(), &got), None);
        assert_eq!(repaired(&state("<A/>"), &got), None);
        assert_eq!(repaired(b"nope", &got), None);
        // the same patch in every slot, but under the vendor's preset name: a user's own state
        let own = state(&preset("Strings", "Discover - Basses", "0.0", &[slot("j - Basses - Long", 2, 0, 24, 54), slot("j - Basses - Long", 0, 1, 24, 54)]));
        assert_eq!(repaired(&own, &got), None);
    }

    #[test]
    fn the_newest_version_of_a_patch_is_kept() {
        let got = patches(&["v1/Discover Brass/X_a___Horn___Long".into(), "v2/Discover Brass/X_b___Horn___Long".into(), "v1/odd".into()]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].a_name, "b - Horn - Long");
        let got = sounds(&[horns()], &["v1/Old/X_b___Horns_a4___Long".into(), "v2/New/X_b___Horns_a4___Long".into()]);
        assert_eq!(got[0].preset, "New/Horns a4 - Long");
    }

    #[test]
    fn the_settings_file_names_the_patch_folders() {
        let d = std::env::temp_dir().join(format!("spitfire_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("p.json");
        std::fs::write(&f, r#"{"BBC": {"patches": ["R", "S"]}}"#).unwrap();
        assert_eq!(patch_roots(&f, "BBC"), [PathBuf::from("R"), PathBuf::from("S")]);
        assert!(patch_roots(&f, "Other").is_empty());
        assert!(patch_roots(&d.join("none.json"), "BBC").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
