//! SFZ preprocessing for catalogue libraries, preserving inherited opcodes.
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// The SFZ text with `#include` and `#define` resolved, and every file that was read, root first.
pub fn flatten_files(root: &Path) -> Result<(String, Vec<PathBuf>), String> {
    fn walk(root: &Path, file: &Path, depth: usize, defs: &mut HashMap<String, String>, out: &mut String, files: &mut Vec<PathBuf>) -> Result<(), String> {
        files.push(file.to_path_buf());
        if depth > 32 { return Err(format!("SFZ include nesting too deep: {}", file.display())); }
        let raw = std::fs::read_to_string(file).map_err(|e| format!("SFZ {}: {e}", file.display()))?;
        let comments = Regex::new(r"(?s)/\*.*?\*/").unwrap();
        for line in comments.replace_all(&raw, " ").lines() {
            let mut line = line.split("//").next().unwrap_or("").trim().to_string();
            if let Some(rest) = line.strip_prefix("#define ") {
                let (name, value) = rest.split_once(char::is_whitespace).ok_or_else(|| format!("bad SFZ define in {}", file.display()))?;
                let mut v = value.trim().to_string();
                let mut keys: Vec<_> = defs.keys().collect(); keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
                for k in keys { v = v.replace(k, &defs[k]); }
                defs.insert(name.to_string(), v); continue;
            }
            let mut keys: Vec<_> = defs.keys().collect(); keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
            for k in keys { line = line.replace(k, &defs[k]); }
            if let Some(rest) = line.strip_prefix("#include") {
                let name = rest.trim().trim_matches('"').replace('\\', "/");
                let top = root.parent().unwrap_or(Path::new("")).join(&name);
                let next = if top.is_file() { top } else { file.parent().unwrap_or(Path::new("")).join(name) };
                walk(root, &next, depth + 1, defs, out, files)?;
            } else { out.push_str(&line); out.push('\n'); }
        }
        Ok(())
    }
    let mut out = String::new(); let mut files = vec![];
    walk(root, root, 0, &mut HashMap::new(), &mut out, &mut files)?;
    Ok((out, files))
}

fn flatten(root: &Path) -> Result<String, String> { flatten_files(root).map(|(text, _)| text) }

/// Every sample file the SFZ text names (`sample=` under the `default_path`), once, in name order.
/// `dir` is the folder a relative `default_path` starts from.
pub fn referenced_samples(text: &str, dir: &Path) -> Vec<PathBuf> {
    let blocks = parse(text);
    let base = blocks.iter().flat_map(|b| &b.ops).find(|(k, _)| k == "default_path").map(|(_, v)| v.replace('\\', "/")).unwrap_or_default();
    let base = if base.is_empty() || Path::new(&base).is_absolute() { if base.is_empty() { dir.to_path_buf() } else { PathBuf::from(&base) } } else { dir.join(&base) };
    let mut set = std::collections::BTreeSet::new();
    for (k, v) in blocks.iter().flat_map(|b| &b.ops) {
        if k == "sample" && !v.starts_with('*') { set.insert(base.join(v.replace('\\', "/"))); }
    }
    set.into_iter().collect()
}

#[derive(Clone)]
struct Block { name: String, ops: Vec<(String, String)> }
fn parse(text: &str) -> Vec<Block> {
    let tokens = Regex::new(r"<([A-Za-z0-9_]+)>|(?:^|\s)([A-Za-z0-9_$]+)=").unwrap();
    let mut blocks = vec![Block { name: String::new(), ops: vec![] }];
    for line in text.lines() {
        let captures: Vec<_> = tokens.captures_iter(line).collect();
        for (i, cap) in captures.iter().enumerate() {
            if let Some(h) = cap.get(1) { blocks.push(Block { name: h.as_str().to_owned(), ops: vec![] }); }
            else if let Some(k) = cap.get(2) {
                let end = captures.get(i + 1).map(|c| c.get(0).unwrap().start()).unwrap_or(line.len());
                blocks.last_mut().unwrap().ops.push((k.as_str().into(), line[cap.get(0).unwrap().end()..end].trim().into()));
            }
        }
    }
    blocks
}
fn key(s: &str) -> Result<i32, String> {
    if let Ok(n) = s.parse() { return Ok(n); }
    let re = Regex::new(r"(?i)^([a-g])([#b]?)(-?\d+)$").unwrap();
    let c = re.captures(s.trim()).ok_or_else(|| format!("bad SFZ key '{s}'"))?;
    let pc = match c[1].to_ascii_lowercase().as_str() { "c" => 0, "d" => 2, "e" => 4, "f" => 5, "g" => 7, "a" => 9, _ => 11 };
    let accidental = match &c[2] { "#" => 1, "b" | "B" => -1, _ => 0 };
    Ok(12 * (c[3].parse::<i32>().map_err(|_| format!("bad SFZ key '{s}'"))? + 1) + pc + accidental)
}
fn map(ops: &[(String,String)]) -> HashMap<String,String> { ops.iter().cloned().collect() }
fn inherit<'a>(levels: &[&'a HashMap<String,String>], name: &str) -> Option<&'a str> { levels.iter().find_map(|m| m.get(name).map(String::as_str)) }
fn output(out: &mut String, name: &str, ops: &[(String,String)]) {
    if !name.is_empty() { out.push_str(&format!("<{name}>\n")); }
    for (k,v) in ops { out.push_str(&format!("{k}={v}\n")); }
}

pub fn build(src: &Path, spec: &Value, cache: &Path) -> Result<PathBuf, String> {
    let flat = flatten(src)?;
    let root = format!("{}/", src.parent().unwrap_or(Path::new("")).to_string_lossy().replace('\\', "/").trim_end_matches('/'));
    let trims: BTreeMap<i32, f64> = spec["trim_db"].as_object().map(|v| v.iter().filter_map(|(k,v)| Some((k.parse().ok()?,v.as_f64()?))).collect()).unwrap_or_default();
    let keep: Option<Vec<i32>> = spec["keep_keys"].as_array().filter(|a| !a.is_empty()).map(|a| a.iter().filter_map(|x| x.as_i64().map(|x| x as i32)).collect());
    let mut out = format!("<control>\ndefault_path={root}\n");
    let (mut global, mut master, mut group) = (HashMap::new(), HashMap::new(), HashMap::new());
    for mut b in parse(&flat) {
        let d = map(&b.ops);
        match b.name.as_str() {
            "control" => {
                let mut has = false;
                for (k,v) in &mut b.ops { if k == "default_path" { has = true; if !Path::new(v).is_absolute() && !v.contains(':') { *v = format!("{root}{v}"); } } }
                if !has { b.ops.insert(0,("default_path".into(),root.clone())); }
            }
            "global" => { global = d.clone(); master.clear(); group.clear(); }
            "master" => { master = d.clone(); group.clear(); }
            "group" => { group = d.clone(); }
            _ => {}
        }
        if b.name != "region" { output(&mut out, &b.name, &b.ops); continue; }
        let levels = [&d,&group,&master,&global];
        let selected = levels.iter().find(|l| l.contains_key("lokey") || l.contains_key("hikey") || l.contains_key("key"));
        let (lo,hi) = if let Some(l) = selected { (key(l.get("lokey").or_else(|| l.get("key")).map(String::as_str).unwrap_or("0"))?,key(l.get("hikey").or_else(|| l.get("key")).map(String::as_str).unwrap_or("127"))?) } else { (0,127) };
        let keys: Vec<i32> = (lo.max(0)..=hi.min(127)).filter(|k| keep.as_ref().map_or(true, |v| v.contains(k))).collect();
        if keys.is_empty() { continue; }
        let vol = inherit(&levels,"volume").unwrap_or("0").parse::<f64>().map_err(|_| "invalid SFZ volume")?;
        let vlo = inherit(&levels,"lovel").unwrap_or("0").parse::<i32>().map_err(|_| "invalid SFZ lovel")?;
        let vhi = inherit(&levels,"hivel").unwrap_or("127").parse::<i32>().map_err(|_| "invalid SFZ hivel")?;
        let first = *trims.get(&keys[0]).unwrap_or(&0.0);
        let split = keys.iter().any(|k| *trims.get(k).unwrap_or(&0.0) != first) || (keep.is_some() && keys.len() != (hi-lo+1).max(0) as usize);
        let pieces: Vec<(Option<i32>,f64)> = if split { keys.iter().map(|k| (Some(*k), *trims.get(k).unwrap_or(&0.0))).collect() } else { vec![(None, first)] };
        for (one, trim) in pieces {
            let mut ops = b.ops.clone();
            if let Some(add) = spec["tune_add"].as_f64().filter(|a| *a != 0.0) {
                let tune = inherit(&levels,"tune").or_else(|| inherit(&levels,"pitch")).unwrap_or("0").parse::<f64>().map_err(|_| "invalid SFZ tune")?;
                ops.retain(|(k,_)| k != "pitch" && k != "tune");
                ops.push(("tune".into(),format!("{}",(tune+add).round() as i64)));
            }
            if let Some(k) = one { ops.push(("lokey".into(),k.to_string())); ops.push(("hikey".into(),k.to_string())); if !d.contains_key("pitch_keycenter") { if let Some(center) = d.get("key") { ops.push(("pitch_keycenter".into(),center.clone())); } } }
            if trim != 0.0 { let v = format!("{:.3}",vol+trim).trim_end_matches('0').trim_end_matches('.').to_string(); ops.push(("volume".into(),v)); }
            let (klo,khi) = one.map(|k| (k,k)).unwrap_or((lo,hi));
            if let Some(rules) = spec["sfz_overrides"].as_array() { for rule in rules {
                let bounds = |field: &str, default: (i32,i32)| -> (i32,i32) { rule[field].as_array().filter(|a| a.len()==2).map(|a| (a[0].as_i64().unwrap_or(default.0 as i64) as i32,a[1].as_i64().unwrap_or(default.1 as i64) as i32)).unwrap_or(default) };
                let (rlo,rhi)=bounds("keys",(0,127)); let (wlo,whi)=bounds("vel",(0,127));
                if klo<=rhi && khi>=rlo && vlo<=whi && vhi>=wlo { if let Some(extra)=rule["opcodes"].as_object() { for (k,v) in extra { ops.push((k.clone(),v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string()))); } } }
            } }
            output(&mut out,"region",&ops);
        }
    }
    let folder = cache.join("sfz_wrap"); std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}",folder.display()))?;
    let path = folder.join(format!("{}_{}.sfz",src.file_stem().unwrap_or_default().to_string_lossy(),super::key::sha24(&out)));
    if !path.exists() { std::fs::write(&path,out).map_err(|e| format!("{}: {e}",path.display()))?; }
    Ok(path)
}
