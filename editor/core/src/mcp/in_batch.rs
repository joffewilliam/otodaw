//! The tools that also answer as lines of a `run` batch: `guide [<topic>]` and
//! `levels [<bars>|<section>|all]`. Agents often write them among their commands, so a batch gives
//! what the tool gives, each line under the batch's line number. A tool that needs the editor
//! itself (`levels` with source live, the transport, the project tools) can't run on the song
//! commands' thread: for those the batch's error names the tool call to make
//! (`music_model::commands::tool_call`).

use super::{guide, levels};
use crate::settings::Settings;
use music_model::batch_bars::{ranges, ranges_text};
use music_model::commands::{tool_call, Session};
use std::collections::BTreeSet;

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

/// The most bars the check after a batch renders: a longer render takes too long to wait for.
pub(super) const AUTO_BARS: i64 = 32;
/// The most problem lines the check after a batch prints.
pub(super) const AUTO_LINES: usize = 8;

/// The check after a batch that changed the sound of `bars`: renders them with stems and prints the
/// problem lines `levels` would print for them, the worst first, or one line when there are none.
/// Nothing when the batch already rendered those bars with stems after its last change (it ended
/// with its own `levels` line).
pub(crate) fn after_batch(settings: &Settings, s: &mut Session, bars: &BTreeSet<i64>) -> Vec<String> {
    check_bars(settings, s, bars, AUTO_BARS)
}

/// `after_batch` with the most bars it renders at once.
pub(super) fn check_bars(settings: &Settings, s: &mut Session, bars: &BTreeSet<i64>, most: i64) -> Vec<String> {
    let (Some(&lo), Some(&hi)) = (bars.first(), bars.last()) else { return vec![] };
    if rendered_since_change(settings, s, lo, hi) {
        return vec![];
    }
    let (range, what) = measured(bars, most);
    let render: Vec<String> = ["render", range.as_str(), "nomp3", "stems", "check"].iter().map(|w| w.to_string()).collect();
    if let Err(e) = s.run_inner(&render) {
        return vec![format!("{what}: the render failed: {}", e.lines().next().unwrap_or(""))];
    }
    match levels::last_render_problems(&s.path, settings) {
        Err(e) => vec![format!("{what}: {e}")],
        Ok(lines) if lines.is_empty() => vec![format!("{what}: no problems found")],
        Ok(lines) => {
            let mut out = vec![format!("{what}: {} problem{}, the worst first:", lines.len(), if lines.len() == 1 { "" } else { "s" })];
            out.extend(lines.iter().take(AUTO_LINES).map(|l| format!("- {l}")));
            if lines.len() > AUTO_LINES {
                out.push(format!("and {} more: levels {range} lists them all", lines.len() - AUTO_LINES));
            }
            out
        }
    }
}

/// The bars the check renders (`lo-last`, at most `most` of them from the first changed bar) and
/// the start of its reply, which says which bars it measured and how to measure the rest.
fn measured(bars: &BTreeSet<i64>, most: i64) -> (String, String) {
    let (lo, hi) = (bars.first().copied().unwrap_or(1), bars.last().copied().unwrap_or(1));
    let last = (lo + most - 1).min(hi);
    let range = if lo == last { lo.to_string() } else { format!("{lo}-{last}") };
    let what = if last < hi {
        let rest: BTreeSet<i64> = bars.iter().copied().filter(|b| *b > last).collect();
        let rest = ranges(&rest);
        let (a, b) = (rest.first().map(|r| r.0).unwrap_or(last + 1), rest.last().map(|r| r.1).unwrap_or(hi));
        let more = if a == b { a.to_string() } else { format!("{a}-{b}") };
        format!("measured bars {range} of the bars that changed ({}); levels {more} measures the rest", ranges_text(bars))
    } else {
        format!("measured bars {range}, the bars that changed")
    };
    (range, what)
}

/// The newest render with stems was written after the song file and covers bars lo..=hi.
fn rendered_since_change(settings: &Settings, s: &Session, lo: i64, hi: i64) -> bool {
    let Ok(song) = s.need() else { return false };
    let lay = crate::project::Layout::of(&s.path, settings);
    let Some((mix, _, when)) = engine::mix_check::last_stems_render(&[lay.renders.clone(), lay.outputs.join(music_model::layout::MEASURED_RENDERS)]) else { return false };
    let Some(b) = music_model::render_check::render_bars(song, &s.name, &mix) else { return false };
    let changed = std::fs::metadata(&s.path).and_then(|m| m.modified()).ok();
    changed.is_some_and(|c| when >= c) && b.first <= lo && b.first + b.starts.len() as i64 - 2 >= hi
}

fn levels_lines(settings: &Settings, s: &mut Session, range: Option<String>) -> Result<Vec<String>, String> {
    let first_render = range.is_none() && !levels::has_render(&s.path, settings);
    if let Some(r) = range.or(first_render.then(|| "all".to_string())) {
        let render: Vec<String> = ["render", r.as_str(), "nomp3", "stems", "check"].iter().map(|w| w.to_string()).collect();
        s.run_inner(&render)?;
    }
    let text = levels::last_render_text(&s.path, settings)?;
    let mut out: Vec<String> = if first_render { vec![FIRST_RENDER.to_string()] } else { vec![] };
    out.extend(text.lines().map(str::to_string));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_says_which_bars_it_measured() {
        let bars: BTreeSet<i64> = (9..=16).collect();
        assert_eq!(measured(&bars, AUTO_BARS), ("9-16".to_string(), "measured bars 9-16, the bars that changed".to_string()));
        let one: BTreeSet<i64> = [5].into_iter().collect();
        assert_eq!(measured(&one, AUTO_BARS).0, "5");
        // more than it renders at once: the first ones, and the levels line for the rest
        let many: BTreeSet<i64> = (1..=8).chain(17..=64).collect();
        let (range, what) = measured(&many, 32);
        assert_eq!(range, "1-32");
        assert_eq!(what, "measured bars 1-32 of the bars that changed (1-8, 17-64); levels 33-64 measures the rest");
    }
}
