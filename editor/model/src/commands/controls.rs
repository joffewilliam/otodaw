//! `fx <track> show <n|effect|instrument> [changed] [<words>]`: the controls of a track's
//! instrument or of an effect in its chain (docs/guide/synth.md, docs/guide/effects.md), with each
//! control's exact name, its value, its range or choices and the value it started from when that
//! differs. `changed` keeps only the controls that differ from the preset or the defaults.
//! Also what the other commands share with the list: a choice control's names, a switch's on and
//! off, and the names closest to a wrong one.

use super::*;
use crate::fx;
use crate::seams::PluginParamDesc;
use crate::song::{plugin_key_of, PluginInst, INSTRUMENT_FX};

/// The names of a choice control's values, lowest first: a stepped parameter whose unit lists
/// one name for each value (`sine, triangle, saw, square`).
pub(super) fn choices(p: &PluginParamDesc) -> Option<Vec<&str>> {
    if p.steps == 0 || !p.unit.contains(", ") {
        return None;
    }
    let v: Vec<&str> = p.unit.split(", ").collect();
    (v.len() == p.steps as usize + 1).then_some(v)
}

/// An on/off control: two values, 0 and 1, and no unit.
pub(super) fn is_switch(p: &PluginParamDesc) -> bool {
    p.steps == 1 && p.min == 0.0 && p.max == 1.0 && p.unit.is_empty()
}

/// The value a choice's name or a switch's word stands for, or None when `text` is neither (a
/// number, or a control with plain values). A choice is named in any case, with `_` for a space,
/// or by a start only one choice has.
pub(super) fn named_value(p: &PluginParamDesc, text: &str) -> Option<f64> {
    let t = py::strip(text).to_lowercase().replace('_', " ");
    if let Some(cs) = choices(p) {
        let step = (p.max - p.min) / p.steps as f64;
        if let Some(i) = cs.iter().position(|c| c.to_lowercase() == t) {
            return Some(p.min + i as f64 * step);
        }
        // a number is the value itself (`A shape=2`), not the start of a name
        if t.is_empty() || t.parse::<f64>().is_ok() {
            return None;
        }
        let starts: Vec<usize> = cs.iter().enumerate().filter(|(_, c)| c.to_lowercase().starts_with(&t)).map(|(i, _)| i).collect();
        return match starts.as_slice() {
            [i] => Some(p.min + *i as f64 * step),
            _ => None,
        };
    }
    if is_switch(p) {
        return match t.as_str() {
            "on" | "yes" | "true" => Some(1.0),
            "off" | "no" | "false" => Some(0.0),
            _ => None,
        };
    }
    None
}

/// What a control takes when `text` is not a value of it, for the error: its choices.
pub(super) fn named_hint(p: &PluginParamDesc) -> Option<String> {
    if let Some(cs) = choices(p) {
        return Some(format!("use one of {}", cs.join(", ")));
    }
    is_switch(p).then(|| "use on or off".to_string())
}

/// A value as the list and the replies show it: a choice's name, a built-in switch's `on` or
/// `off`, a number. `named` is false for a hosted plugin's switch, whose two values may mean
/// anything.
pub(super) fn value_word(p: &PluginParamDesc, v: f64, named: bool) -> String {
    if let Some(cs) = choices(p) {
        let step = (p.max - p.min) / p.steps as f64;
        let i = ((v - p.min) / step).round();
        if i >= 0.0 && (i as usize) < cs.len() {
            return cs[i as usize].to_string();
        }
    }
    if named && is_switch(p) {
        return if v >= 0.5 { "on" } else { "off" }.to_string();
    }
    py::g(v)
}

/// `value_word` with the unit after a number (`800 Hz`).
fn value_text(p: &PluginParamDesc, v: f64, named: bool) -> String {
    let w = value_word(p, v, named);
    if choices(p).is_some() || (named && is_switch(p)) || p.unit.is_empty() || p.unit.contains(", ") {
        return w;
    }
    format!("{w} {}", p.unit)
}

fn words_of(s: &str) -> Vec<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.to_string()).collect()
}

/// The names closest to a wrong one, best first, at most `n`: the names that hold the text, then
/// the ones with every word of it, then the ones spelled most like it; when there are none of
/// those, the ones with a word of it or a word spelled like one.
pub(super) fn closest<'a>(names: &[&'a str], what: &str, n: usize) -> Vec<&'a str> {
    let w = what.to_lowercase().replace('_', " ");
    let ws = words_of(&w);
    let mut out: Vec<&'a str> = vec![];
    fn add<'a>(out: &mut Vec<&'a str>, hits: Vec<&'a str>) {
        for h in hits {
            if !out.contains(&h) {
                out.push(h);
            }
        }
    }
    if !w.is_empty() {
        add(&mut out, names.iter().filter(|x| x.to_lowercase().contains(&w)).copied().collect());
    }
    if !ws.is_empty() {
        add(&mut out, names.iter().filter(|x| ws.iter().all(|k| x.to_lowercase().contains(k.as_str()))).copied().collect());
    }
    let lower: Vec<String> = names.iter().map(|x| x.to_lowercase()).collect();
    let refs: Vec<&str> = lower.iter().map(|x| x.as_str()).collect();
    // in the order the device has them: names this near are as likely as each other
    let spelled = crate::difflib::get_close_matches(&w, &refs, n, 0.75);
    add(&mut out, names.iter().zip(&lower).filter(|(_, l)| spelled.contains(l)).map(|(x, _)| *x).collect());
    // nothing that near: the names with a word of it, then the ones with a word spelled like one
    if out.is_empty() {
        add(&mut out, names.iter().filter(|x| words_of(x).iter().any(|k| k.len() > 2 && ws.contains(k))).copied().collect());
        for k in ws.iter().filter(|k| k.len() > 2) {
            add(&mut out, names.iter().filter(|x| !crate::difflib::get_close_matches(k, &words_of(x).iter().map(|y| y.as_str()).collect::<Vec<_>>(), 1, 0.75).is_empty()).copied().collect());
        }
    }
    out.truncate(n);
    out
}

/// One control of a list.
struct Row {
    section: String,
    /// The exact name, as `set` and `automate` take it.
    name: String,
    /// What comes before the name in the row (a hosted plugin's parameter id).
    lead: String,
    /// The value, or nothing when the song doesn't know it (it is in a hosted plugin's state).
    value: String,
    /// The range, or the choices.
    range: String,
    /// The value it started from, when the value differs: `preset 2400 Hz`.
    base: String,
    /// A choice list long enough to be written once in a list.
    long_choices: bool,
    /// The value differs from the one it started from (a hosted plugin with a state: it is set in
    /// the song).
    changed: bool,
}

impl Row {
    fn text(&self, range: &str) -> String {
        let mut t = format!("  {}\"{}\"", self.lead, self.name);
        if !self.value.is_empty() {
            t.push_str(&format!(" = {}", self.value));
        }
        t.push_str(&format!(" [{range}]"));
        if !self.base.is_empty() {
            t.push_str(&format!(", {}", self.base));
        }
        t
    }
}

/// The rows of a built-in instrument or a hosted plugin. `base`: every parameter's starting
/// value by id (None for a hosted plugin: its defaults, or its state).
fn param_rows(p: &PluginInst, ps: &[PluginParamDesc], builtin: bool) -> Vec<Row> {
    let base = builtin.then(|| crate::builtin::base_values(p));
    let base_word = if !p.preset.is_empty() { "preset" } else { "default" };
    ps.iter()
        .map(|q| {
            let start = match &base {
                Some(b) => b.get(q.id as usize).copied().or(Some(q.default)),
                // a hosted plugin with a state keeps its starting values there
                None => p.state.is_empty().then_some(q.default),
            };
            let set = p.param(q.id).map(|x| x.value.v);
            let now = set.or(start);
            let cs = choices(q);
            let range = match &cs {
                Some(c) => c.join("|"),
                None if builtin && is_switch(q) => "off|on".to_string(),
                None => format!("{}..{}{}", py::g(q.min), py::g(q.max), if q.steps > 0 { " whole" } else { "" }),
            };
            let differs = match (set, start) {
                (Some(a), Some(b)) => (a - b).abs() > 1e-12,
                _ => false,
            };
            let mut base = if differs { format!("{base_word} {}", value_text(q, start.unwrap_or(q.default), builtin)) } else { String::new() };
            if !builtin && start.is_none() {
                base = format!("default {}", value_text(q, q.default, false));
            }
            if q.read_only {
                base = if base.is_empty() { "read-only".to_string() } else { format!("{base}, read-only") };
            }
            Row {
                section: q.group.clone(),
                name: q.name.clone(),
                lead: if builtin { String::new() } else { format!("{} ", q.id) },
                value: now.map(|v| value_text(q, v, builtin)).unwrap_or_default(),
                long_choices: cs.is_some() && range.len() > 40,
                range,
                base,
                changed: differs || (start.is_none() && set.is_some()),
            }
        })
        .collect()
}

/// The rows of a built-in effect: its values as the chain writes them.
fn effect_rows(eff: &fx::Effect) -> Vec<Row> {
    eff.kind
        .params
        .iter()
        .map(|q| {
            let v = eff.get(q.name);
            let range = match q.unit {
                "choice" => q.choices.join("|"),
                "text" => "a name".to_string(),
                "pattern" => "x- steps".to_string(),
                _ if q.switch => "0|1".to_string(),
                _ => format!(
                    "{}..{}{}",
                    fx::fmt_value(&fx::Val::F(q.lo_f().unwrap_or(0.0)), q),
                    fx::fmt_value(&fx::Val::F(q.hi_f().unwrap_or(0.0)), q),
                    if q.whole() && !q.switch { " whole" } else { "" }
                ),
            };
            let now = fx::fmt_value(v, q);
            let start = fx::fmt_value(&q.default_val(), q);
            // the eq's bands: `b2_freq` is band 2's, the bare names are band 1's
            let section = if eff.kind.name == "eq" {
                match q.name.strip_prefix('b').and_then(|r| r.split_once('_')).filter(|(n, _)| py::is_digits(n)) {
                    Some((n, _)) => format!("Band {n}"),
                    None => "Band 1".to_string(),
                }
            } else {
                String::new()
            };
            Row {
                section,
                name: q.name.to_string(),
                lead: String::new(),
                value: if now.is_empty() && q.unit == "text" { "none".to_string() } else { now.clone() },
                long_choices: q.unit == "choice" && range.len() > 40,
                range,
                base: if now != start { format!("default {}", if start.is_empty() { "none" } else { &start }) } else { String::new() },
                changed: now != start,
            }
        })
        .collect()
}

/// The rows a word filter keeps: every word is a word of the control's name or section; a word
/// that is no whole word of any row is looked for inside the words (`env` finds `envelope`).
fn filter_rows(rows: Vec<Row>, words: &[String]) -> Vec<Row> {
    let ws: Vec<String> = words.iter().flat_map(|w| words_of(w)).collect();
    if ws.is_empty() {
        return rows;
    }
    let hay: Vec<(Vec<String>, String)> = rows.iter().map(|r| (words_of(&format!("{} {}", r.section, r.name)), format!("{} {}", r.section, r.name).to_lowercase())).collect();
    let whole: Vec<bool> = ws.iter().map(|w| hay.iter().any(|h| h.0.contains(w))).collect();
    rows.into_iter()
        .zip(hay)
        .filter(|(_, h)| ws.iter().zip(&whole).all(|(w, is_word)| if *is_word { h.0.contains(w) } else { h.1.contains(w.as_str()) }))
        .map(|(r, _)| r)
        .collect()
}

/// What the controls of a section share at the start of their names (`Mod 2 `, `B `), so two
/// sections with the same controls can be compared.
fn common_start(rows: &[&Row]) -> usize {
    let Some(first) = rows.first() else { return 0 };
    let mut n = 0;
    for (i, c) in first.name.char_indices() {
        if c == ' ' || c == '_' {
            let pre = &first.name[..=i];
            if rows.iter().all(|r| r.name.starts_with(pre)) {
                n = i + 1;
            } else {
                break;
            }
        }
    }
    n
}

/// A section as two sections are compared: every control without the section's own start.
fn shape(rows: &[&Row]) -> Vec<(String, String, String, String)> {
    let n = common_start(rows);
    rows.iter().map(|r| (r.name[n..].to_string(), r.value.clone(), r.range.clone(), r.base.clone())).collect()
}

/// The lines of the rows, under their sections. `fold`: sections in a row with the same controls
/// and values as the one before them become one line that names it (the whole list of a big
/// device).
fn lines_of(rows: &[Row], fold: bool) -> Vec<String> {
    let mut sections: Vec<(&str, Vec<&Row>)> = vec![];
    for r in rows {
        match sections.iter_mut().find(|s| s.0 == r.section) {
            Some(s) => s.1.push(r),
            None => sections.push((&r.section, vec![r])),
        }
    }
    let headed = sections.len() > 1;
    let mut out = vec![];
    // a long choice list is written once: later controls with the same one name the first
    let mut seen: Vec<(&str, &str)> = vec![];
    let mut i = 0;
    while i < sections.len() {
        let (title, rs) = &sections[i];
        if headed {
            out.push(format!("{title}:"));
        }
        for r in rs {
            let range = match seen.iter().find(|s| r.long_choices && s.0 == r.range) {
                Some(s) => format!("choices as \"{}\"", s.1),
                None => {
                    if r.long_choices {
                        seen.push((&r.range, &r.name));
                    }
                    r.range.clone()
                }
            };
            out.push(r.text(&range));
        }
        let mut j = i + 1;
        if fold && headed && common_start(rs) > 0 {
            let sh = shape(rs);
            while j < sections.len() && common_start(&sections[j].1) > 0 && shape(&sections[j].1) == sh {
                j += 1;
            }
            if j > i + 1 {
                let names = if j == i + 2 { sections[i + 1].0.to_string() } else { format!("{} to {}", sections[i + 1].0, sections[j - 1].0) };
                let own = &sections[i + 1].1;
                out.push(format!(
                    "{names}: the same controls and values as {title}, named like \"{}\"{}",
                    own[0].name,
                    if own.len() > 1 { format!(", \"{}\"", own[1].name) } else { String::new() }
                ));
            }
        }
        i = j;
    }
    out
}

/// `fx <track> show <n|effect|instrument> [<words>]`.
pub(super) fn fx_show(s: &mut Session, track: &str, rest: &[String]) -> CR<Vec<String>> {
    const USAGE: &str = "fx <track> show <n|effect|instrument> [changed] [<words>]";
    if rest.is_empty() {
        return bad(USAGE);
    }
    let song = s.need()?;
    let t = song.track(track)?.clone();
    let which = rest[0].as_str();
    let changed_only = rest[1..].iter().any(|w| py::lower(w) == "changed");
    let words: Vec<String> = rest[1..].iter().filter(|w| py::lower(w) != "changed").cloned().collect();
    let words = &words[..];
    // what `changed` compares with
    let mut from = "the defaults";
    // (what the header calls it, how `set` names it, its rows, lines after the header, whether to fold)
    let (title, target, rows, mut notes, big): (String, String, Vec<Row>, Vec<String>, bool);
    let mut builtin_effect = false;
    let plugin = if which == INSTRUMENT_FX {
        if t.instrument.is_empty() {
            return bad(format!("{track} has no instrument; put one on it with: track set {track} instrument=\"<name>\" (instruments <words> lists them)"));
        }
        Some((format!("{track} instrument"), song.plugins[&t.instrument].clone()))
    } else {
        let i = super::cmds::cmd_fx_index_pub(&t.fx, which)?;
        plugin_key_of(&t.fx[i]).map(|k| (format!("{track} effect {}", i + 1), song.plugins[k].clone()))
    };
    match plugin {
        Some((head, p)) => {
            let builtin = p.is_builtin();
            let kind = crate::builtin::kind_of(&p.id);
            let ps = match super::plugins::params_of(s, &p.id) {
                Ok(ps) => ps,
                Err(CmdError::Bad(m)) => return bad(format!("{}: its controls can't be read here: {m}", p.name)),
                Err(e) => return Err(e),
            };
            notes = vec![];
            match kind {
                Some("synth") => notes.push(format!("  preset: {} (preset=<name> loads one and takes back the values set)", if p.preset.is_empty() { "none" } else { &p.preset })),
                Some("sampler") => notes.push(format!("  sample: {} (sample=<sample name>)", p.samples.first().filter(|x| !x.is_empty()).map(|x| x.as_str()).unwrap_or("none"))),
                Some("drums") => {
                    let pads: Vec<String> = p.samples.iter().enumerate().filter(|(_, n)| !n.is_empty()).map(|(i, n)| format!("pad{}={n}", i + 1)).collect();
                    notes.push(format!("  pads: {} (pad<n>=<sample name>, pad1 to pad{}; pad 1 plays the base key)", if pads.is_empty() { "none".to_string() } else { pads.join(" ") }, crate::builtin::PADS));
                }
                None if !p.state.is_empty() => notes.push("  a control with no value has the one in the plugin's state".to_string()),
                _ => {}
            }
            title = format!("{head}: {}", super::plugins::desc_text(&p));
            from = if !p.preset.is_empty() && builtin {
                "the preset"
            } else if !builtin && !p.state.is_empty() {
                "the plugin's state"
            } else {
                "the defaults"
            };
            target = which.to_string();
            big = ps.len() > 40;
            rows = param_rows(&p, &ps, builtin);
        }
        None => {
            let i = super::cmds::cmd_fx_index_pub(&t.fx, which)?;
            let eff = fx::parse(&t.fx[i]).or_else(bad)?;
            title = format!("{track} effect {}: {}", i + 1, t.fx[i]);
            target = (i + 1).to_string();
            notes = vec![];
            big = eff.kind.params.len() > 40;
            builtin_effect = true;
            rows = effect_rows(&eff);
        }
    }
    let total = rows.len();
    let mut sections: Vec<String> = vec![];
    for r in &rows {
        if !r.section.is_empty() && !sections.contains(&r.section) {
            sections.push(r.section.clone());
        }
    }
    let mut rows = filter_rows(rows, words);
    if changed_only {
        rows.retain(|r| r.changed);
        let has = if words.is_empty() { String::new() } else { format!(" with {}", words.join(" ")) };
        if rows.is_empty() {
            return Ok(vec![format!("{title}: no control{has} differs from {from}")]);
        }
        let mut out = vec![format!("{title}: {} of {total} controls{has} differ from {from}", rows.len())];
        if words.is_empty() {
            out.append(&mut notes);
        }
        out.extend(lines_of(&rows, false));
        out.push(if builtin_effect { format!("set one with: fx {track} set {target} <name>=<value>") } else { format!("set one with: fx {track} set {target} \"<name>\"=<value>") });
        return Ok(out);
    }
    if rows.is_empty() {
        return bad(format!(
            "{title}: no control has {}{}",
            words.join(" "),
            if sections.len() > 1 { format!("; its sections: {}", sections.join(", ")) } else { format!("; fx {track} show {target} lists them all") }
        ));
    }
    let count = if words.is_empty() { format!("{total} control{}", if total == 1 { "" } else { "s" }) } else { format!("{} of {total} controls have {}", rows.len(), words.join(" ")) };
    let mut out = vec![format!("{title}: {count}")];
    if words.is_empty() {
        out.append(&mut notes);
    }
    out.extend(lines_of(&rows, big && words.is_empty()));
    let mut last = if builtin_effect { format!("set one with: fx {track} set {target} <name>=<value>") } else { format!("set one with: fx {track} set {target} \"<name>\"=<value>") };
    if big && words.is_empty() {
        last.push_str(&format!("; one section or word: fx {track} show {target} <words>"));
    }
    out.push(last);
    Ok(out)
}
