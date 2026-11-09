//! Sounds of plugins on Spitfire's sample engine. The plugin has no preset list a host can read,
//! but its saved state names each patch it plays (`a_name`), and that name comes from the patch's
//! file name. So a host can choose any installed patch by writing its name into the plugin's own
//! default state. A name the plugin doesn't know plays nothing, which the sound check catches.

use std::path::Path;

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

/// Every patch of `plugin` in the vendor's settings file (`Spitfire.properties`, JSON).
pub fn patches(properties: &Path, plugin: &str, files: impl Fn(&Path) -> Vec<String>) -> Vec<Patch> {
    let Ok(text) = std::fs::read_to_string(properties) else { return vec![] };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { return vec![] };
    let roots = json[plugin]["patches"].as_array().cloned().unwrap_or_default();
    let mut out: Vec<Patch> = roots.iter().filter_map(|r| r.as_str()).flat_map(|r| files(Path::new(r))).filter_map(|rel| parse(&rel)).collect();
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

/// The plugin's default `state` playing `patch`. Our state: "MPV3", u32 length (little-endian),
/// then the plugin's: a "CcnK" header with a big-endian byte size, a big-endian chunk size right
/// before the chunk, and the chunk: "VC2!", u32 XML size (little-endian), XML.
pub fn state_with(state: &[u8], patch: &Patch) -> Result<Vec<u8>, String> {
    if state.len() < 8 || &state[..4] != b"MPV3" {
        return Err("the plugin returned an unknown state".into());
    }
    let i = find(state, b"VC2!").ok_or("the plugin's state has no patch list")?;
    if i < 4 {
        return Err("the plugin's state is truncated".into());
    }
    let size = u32::from_le_bytes(state.get(i + 4..i + 8).ok_or("the plugin's state is truncated")?.try_into().unwrap()) as usize;
    let xml = state.get(i + 8..i + 8 + size).ok_or("the plugin's state is truncated")?;
    let text = std::str::from_utf8(xml).map_err(|_| "the plugin's state isn't text")?;
    let (text2, n) = replace_values(text, "id=\"a_name\" value=\"", &escape(&patch.a_name));
    if n == 0 {
        return Err("the plugin's state names no patch".into());
    }
    let (text3, _) = replace_values(&text2, "<META family=\"", &escape(&patch.family));
    let (text4, _) = replace_values(&text3, "\" name=\"", &escape(&patch.name));
    let delta = text4.len() as i64 - xml.len() as i64;
    let mut head = state[..i].to_vec();
    add_u32(&mut head, 4, delta, false)?;
    let ccnk = find(&head, b"CcnK").ok_or("the plugin's state has no header")?;
    add_u32(&mut head, ccnk + 4, delta, true)?;
    add_u32(&mut head, i - 4, delta, true)?;
    let mut out = head;
    out.extend_from_slice(b"VC2!");
    out.extend_from_slice(&(text4.len() as u32).to_le_bytes());
    out.extend_from_slice(text4.as_bytes());
    out.extend_from_slice(&state[i + 8 + size..]);
    Ok(out)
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

    #[test]
    fn the_patch_name_and_every_length_change_together() {
        let xml = r#"<A><META family="Strings" name="Violins"/><SETTING id="a_name" value="b - Violins - Long"/><SETTING id="a_name" value="b - Violins - Short"/></A>"#;
        let out = state_with(&state(xml), &horn()).unwrap();
        let want = r#"<A><META family="Brass" name="Horn - Long (Muted)"/><SETTING id="a_name" value="a - Horn - Long (Muted)"/><SETTING id="a_name" value="a - Horn - Long (Muted)"/></A>"#;
        assert_eq!(out, state(want));
    }

    #[test]
    fn a_state_with_no_patch_name_is_refused() {
        assert!(state_with(&state("<A/>"), &horn()).is_err());
        assert!(state_with(b"nope", &horn()).is_err());
    }

    #[test]
    fn the_newest_version_of_a_patch_is_kept() {
        let d = std::env::temp_dir().join(format!("spitfire_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("p.json");
        std::fs::write(&f, r#"{"BBC": {"patches": ["R"]}}"#).unwrap();
        let got = patches(&f, "BBC", |_| vec!["v1/Discover Brass/X_a___Horn___Long".into(), "v2/Discover Brass/X_b___Horn___Long".into(), "v1/odd".into()]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].a_name, "b - Horn - Long");
        assert!(patches(&f, "Other", |_| vec![]).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
