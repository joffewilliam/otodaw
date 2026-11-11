//! The tools that also answer as lines of a `run` batch: `guide [<topic>]` and
//! `levels [<bars>|<section>|all]`. Agents often write them among their commands, so a batch gives
//! what the tool gives, each line under the batch's line number. A tool that needs the editor
//! itself (`levels` with source live, the transport, the project tools) can't run on the song
//! commands' thread: for those the batch's error names the tool call to make
//! (`music_model::commands::tool_call`).

use super::{guide, levels};
use crate::settings::Settings;
use music_model::commands::{tool_call, Session};

/// The first line of a `levels` reply that had to render the song first.
pub(super) const FIRST_RENDER: &str = "No render yet: rendered all bars with stems first.";

const LEVELS_USAGE: &str = "levels [<bars>|<section>|all]: with bars, a section or all it renders them first with stems (levels 9-16, levels all); alone it reads the last render";

/// A batch line that names one of the agent's tools. None: the tool can't run in a batch.
pub(super) fn line(settings: &Settings, s: &mut Session, toks: &[String]) -> Option<Result<Vec<String>, String>> {
    let name = toks.first()?.to_lowercase();
    let lines = |t: String| t.lines().map(str::to_string).collect::<Vec<_>>();
    match name.as_str() {
        "guide" => Some(match toks.get(1).map(|t| t.strip_prefix("topic=").unwrap_or(t).trim()).filter(|t| !t.is_empty()) {
            None => Ok(lines(guide::index(settings))),
            Some(topic) => guide::topic(settings, topic).map(lines),
        }),
        "levels" => {
            let mut range: Option<String> = None;
            for a in &toks[1..] {
                match a.split_once('=') {
                    Some(("render", v)) if !v.trim().is_empty() => range = Some(v.trim().to_string()),
                    Some(("source", "render")) => {}
                    // the live meters are the editor's: only the tool reads them
                    Some(("source", "live")) | Some(("seconds", _)) => return Some(Err(tool_call("levels", &["source=live".to_string()]))),
                    None if a == "live" => return Some(Err(tool_call("levels", &["source=live".to_string()]))),
                    None if range.is_none() => range = Some(a.clone()),
                    _ => return Some(Err(format!("levels: unexpected '{a}'\n  usage: {LEVELS_USAGE}"))),
                }
            }
            Some(levels_lines(settings, s, range))
        }
        _ => None,
    }
}

fn levels_lines(settings: &Settings, s: &mut Session, range: Option<String>) -> Result<Vec<String>, String> {
    let first_render = range.is_none() && !levels::has_render(&s.path, settings);
    if let Some(r) = range.or(first_render.then(|| "all".to_string())) {
        let render: Vec<String> = ["render", r.as_str(), "nomp3", "stems"].iter().map(|w| w.to_string()).collect();
        s.run_inner(&render)?;
    }
    let text = levels::last_render_text(&s.path, settings)?;
    let mut out: Vec<String> = if first_render { vec![FIRST_RENDER.to_string()] } else { vec![] };
    out.extend(text.lines().map(str::to_string));
    Ok(out)
}
