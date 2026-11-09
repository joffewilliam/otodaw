//! Maps a render file to its bars and asks `engine::mix_check` about it, for `done` here and for
//! the `levels` tool in `editor/core`.

use crate::song::Song;
use crate::changes::ChangesLog;
use engine::mix_check::{self, Bars};
use engine::stem_balance as mix_stem;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The mark `done` writes when it stops the turn once.
pub const DONE_STOPPED: &str = "done stopped";

/// The bars a render covers, from the label in its file name (`<song>_all.wav`,
/// `<song>_b1-8.wav` or `<song>_<section>.wav`, as `render` names them). `None` for another file.
pub fn render_bars(song: &Song, name: &str, mix: &Path) -> Option<Bars> {
    let stem = mix.file_stem()?.to_string_lossy().to_string();
    let label = stem.strip_prefix(&format!("{name}_"))?;
    let (first, last) = if label == "all" {
        (1, song.info.bars)
    } else if let Some(sec) = song.info.sections.iter().find(|s| s.name == label) {
        (sec.bars[0], sec.bars[1])
    } else {
        let (a, b) = label.strip_prefix('b')?.split_once('-')?;
        (a.parse().ok()?, b.parse().ok()?)
    };
    if first < 1 || last < first {
        return None;
    }
    let start = song.bar_time(first as f64);
    let starts = (first..=last + 1).map(|b| song.bar_time(b as f64) - start).collect();
    Some(Bars { first, starts })
}

/// The line `done` adds when the last render has problems. It never stops the turn.
pub fn done_line(song: &Song, name: &str, renders: &[PathBuf]) -> Option<String> {
    let (mix, stems) = mix_check::last_render(renders)?;
    let bars = render_bars(song, name, &mix);
    let problems = mix_check::check_file(&mix, stems.as_deref(), bars.as_ref()).ok()?;
    mix_check::done_line(&problems)
}

/// What a turn did, from the changes log.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnScope {
    /// Tracks this turn added or gave new clips or an instrument.
    pub built: BTreeSet<String>,
    /// Every track this turn changed in any way.
    pub touched: BTreeSet<String>,
    /// When this turn last changed the song.
    pub last_change: Option<String>,
    /// `done` already stopped once this turn.
    pub stopped: bool,
}

/// The scope of `who`'s turn so far: its own rows after its last `done`.
pub fn turn_scope(log: &ChangesLog, who: &str) -> TurnScope {
    let mut t = TurnScope::default();
    for r in log.turn_rows(who) {
        if r.mark.as_deref() == Some(DONE_STOPPED) {
            t.stopped = true;
        }
        if r.mark.is_some() {
            continue;
        }
        if !r.changed.is_empty() && t.last_change.as_deref() < Some(r.time.as_str()) {
            t.last_change = Some(r.time.clone());
        }
        for c in &r.changed {
            let names: Vec<String> = c.touched.iter().filter_map(|x| x.strip_prefix("track:").map(str::to_string)).collect();
            t.touched.extend(names.iter().cloned());
            let adds_sound = c.detail == "added" || (c.detail.starts_with("added ") && c.subject.ends_with(" clips")) || c.subject.ends_with(" instrument");
            if adds_sound {
                t.built.extend(names);
            }
        }
    }
    t
}

/// An effect that changes the sound: not bypassed, and not a level trim or a meter.
fn treats_sound(spec: &str) -> bool {
    let w: Vec<&str> = spec.split_whitespace().collect();
    w.last() != Some(&"bypass") && !matches!(w.first(), Some(&"gain") | Some(&"spectrum") | None)
}

/// The tracks the song actually plays: they have an unmuted clip, a placed pattern plays them, or
/// a playing layer track sends notes to them.
fn playing(song: &Song) -> BTreeSet<&str> {
    let mut plays: BTreeSet<&str> = BTreeSet::new();
    for c in song.clips.iter().filter(|c| !c.mute) {
        plays.insert(c.track.as_str());
        if !c.pattern.is_empty() {
            if let Some(p) = song.patterns.iter().find(|p| p.name == c.pattern) {
                plays.extend(p.rows.iter().map(|r| r.track.as_str()));
                plays.extend(p.notes.iter().map(|n| n.track.as_str()));
            }
        }
    }
    let layered: Vec<&str> = song
        .tracks
        .iter()
        .filter(|t| !t.layer.is_empty() && plays.contains(t.name.as_str()))
        .flat_map(|t| t.layer.iter().filter_map(|child| child.get("track").map(|v| v.str())))
        .filter_map(|n| song.tracks.iter().find(|x| x.name == n).map(|x| x.name.as_str()))
        .collect();
    plays.extend(layered);
    plays
}

/// The plain tracks that play in the song and have no active effect of their own, among the
/// tracks in `only`. Left out: muted and empty tracks, click tracks, layer tracks (their child
/// tracks are what play), a track a `bounce` baked the effects into, and a track with `raw=`.
///
/// An effect on a group or a send to a return doesn't count: they treat a mix of sounds or add a
/// copy, and the direct sound of the track is still untreated, which is the user's complaint.
pub fn raw_tracks(song: &Song, only: &BTreeSet<String>) -> Vec<String> {
    let plays = playing(song);
    let baked = |name: &str| song.clips.iter().any(|c| c.track == name && c.sample.starts_with("track_render"));
    song.tracks
        .iter()
        .filter(|t| t.kind == "track" && !t.mute && t.layer.is_empty() && t.output_of.is_empty() && t.raw.is_empty())
        .filter(|t| only.contains(&t.name) && plays.contains(t.name.as_str()) && !baked(&t.name))
        .filter(|t| !mix_stem::not_music(&t.name))
        .filter(|t| !t.fx.iter().any(|f| treats_sound(f)))
        .map(|t| t.name.clone())
        .collect()
}

/// The problem lines of this turn for `done`: raw tracks it built, and loud tracks it touched
/// from a render newer than its last change. Nothing else, so a small edit stays small.
pub fn turn_lines(song: &Song, name: &str, renders: &[PathBuf], t: &TurnScope) -> Vec<String> {
    let mut out = vec![];
    let raw = raw_tracks(song, &t.built);
    if !raw.is_empty() {
        out.push(format!("no effects: {} play with nothing on their own chain; add what the sound needs (fx <track> add ...), or say why: track set <track> raw=\"<why>\"", raw.join(", ")));
    }
    let render = mix_check::last_stems_render(renders).filter(|(_, _, when)| {
        let w: chrono::DateTime<chrono::Local> = (*when).into();
        t.last_change.as_deref().is_none_or(|c| w.format("%Y-%m-%d %H:%M:%S").to_string().as_str() >= c)
    });
    match render {
        // nothing touched, nothing to read: stems of a long song take seconds
        Some(_) if t.touched.is_empty() => {}
        Some((mix, stems, _)) => {
            let bars = render_bars(song, name, &mix);
            let plain: HashSet<String> = song.tracks.iter().filter(|t| t.kind == "track").map(|t| t.name.clone()).collect();
            for f in mix_stem::check(&stems, bars.as_ref(), &stated_jobs(song), &plain) {
                if f.tracks.iter().any(|n| t.touched.contains(n)) {
                    out.push(f.problem.line());
                }
            }
        }
        None if t.built.iter().any(|n| playing(song).contains(n.as_str())) => out.push("no stems newer than this turn's changes: send levels render=all (or render all stems), then done".to_string()),
        None => {}
    }
    out
}

/// The jobs the agent gave the song's tracks.
pub fn stated_jobs(song: &Song) -> HashMap<String, String> {
    song.tracks.iter().filter(|t| !t.job.is_empty()).map(|t| (t.name.clone(), t.job.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Song {
        let text = "[song]\nname = \"t\"\nbpm = 120.0\nbars = 32\nsections = [ { name = \"drop\", bars = [9, 16] } ]\n";
        Song::loads(text, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    #[test]
    fn a_range_a_section_and_all_give_their_bars() {
        let s = song();
        let bars = render_bars(&s, "t", Path::new("x/t_b5-8.wav")).unwrap();
        assert_eq!(bars.first, 5);
        assert_eq!(bars.starts.len(), 5);
        assert!((bars.starts[1] - 2.0).abs() < 1e-9, "{bars:?}");
        assert_eq!(render_bars(&s, "t", Path::new("t_drop.wav")).unwrap().first, 9);
        let all = render_bars(&s, "t", Path::new("t_all.wav")).unwrap();
        assert_eq!((all.first, all.starts.len()), (1, 33));
        assert_eq!(render_bars(&s, "t", Path::new("other.wav")), None);
        assert_eq!(render_bars(&s, "t", Path::new("t_nothing.wav")), None);
    }

    fn song_with(fx: &str) -> Song {
        let text = format!(
            "[song]\nname = \"t\"\nbpm = 120.0\nbars = 8\n\n[[tracks]]\nname = \"pad\"\n{fx}\n\n[[tracks]]\nname = \"kick\"\nfx = [\"eq lowcut 30Hz\"]\n\n[[clips]]\ntrack = \"pad\"\nbars = [1, 8]\nsample = \"a\"\n\n[[clips]]\ntrack = \"kick\"\nbars = [1, 8]\nsample = \"a\"\n\n[samples.a]\nfrom = \"a.wav\"\n"
        );
        Song::loads(&text, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn set_of(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_a_track_with_no_active_effect_of_its_own_is_raw() {
        let only = set_of(&["pad", "kick"]);
        assert_eq!(raw_tracks(&song_with(""), &only), vec!["pad"]);
        assert_eq!(raw_tracks(&song_with("fx = [\"gain -3\"]"), &only), vec!["pad"]);
        assert_eq!(raw_tracks(&song_with("fx = [\"eq lowcut 120Hz bypass\"]"), &only), vec!["pad"]);
        assert_eq!(raw_tracks(&song_with("fx = [\"eq lowcut 120Hz\"]"), &only), Vec::<String>::new());
        assert_eq!(raw_tracks(&song_with("mute = true"), &only), Vec::<String>::new());
        assert_eq!(raw_tracks(&song_with("raw = \"lo-fi\""), &only), Vec::<String>::new());
        // only the tracks this turn built count
        assert_eq!(raw_tracks(&song_with(""), &set_of(&["kick"])), Vec::<String>::new());
    }

    /// 16 s of 16-bit stereo at 48 kHz.
    fn write_wav(path: &Path, f: impl Fn(f64) -> f64) {
        let frames = 48000u32 * 16;
        let bytes = frames * 4;
        let mut w: Vec<u8> = vec![];
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + bytes).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&48000u32.to_le_bytes());
        w.extend_from_slice(&192000u32.to_le_bytes());
        w.extend_from_slice(&4u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&bytes.to_le_bytes());
        for i in 0..frames {
            let v = (f(i as f64 / 48000.0) * 32000.0) as i16;
            w.extend_from_slice(&v.to_le_bytes());
            w.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(path, w).unwrap();
    }

    fn scope(last_change: &str, built: &[&str], touched: &[&str]) -> TurnScope {
        TurnScope { built: set_of(built), touched: set_of(touched), last_change: Some(last_change.to_string()), stopped: false }
    }

    #[test]
    fn the_loud_line_needs_a_track_this_turn_touched_and_a_render_newer_than_its_changes() {
        let d = std::env::temp_dir().join(format!("render-check-turn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("t_all_stems")).unwrap();
        let tau = 2.0 * std::f64::consts::PI;
        write_wav(&d.join("t_all.wav"), |t| 0.5 * (tau * 440.0 * t).sin());
        write_wav(&d.join("t_all_stems").join("kick.wav"), |t| {
            let t = t % 0.5;
            0.3 * (-t * 26.0).exp() * (tau * 55.0 * t).sin()
        });
        write_wav(&d.join("t_all_stems").join("pad.wav"), |t| 0.9 * (tau * 440.0 * t).sin());
        let song = song_with("fx = [\"eq lowcut 120Hz\"]");
        let renders = [d.clone()];
        let old = "2000-01-01 00:00:00";
        let later = "2999-01-01 00:00:00";

        let lines = turn_lines(&song, "t", &renders, &scope(old, &[], &["pad"]));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("too loud: bars 1-") && lines[0].contains("pad:"), "{lines:?}");
        // a turn that changed something else isn't told about the pad
        assert!(turn_lines(&song, "t", &renders, &scope(old, &[], &["kick"])).is_empty());
        // the render is older than the turn: a turn that only changed a level has nothing to run
        assert!(turn_lines(&song, "t", &renders, &scope(later, &[], &["pad"])).is_empty());
        // a turn that added sound has to render
        let lines = turn_lines(&song, "t", &renders, &scope(later, &["pad"], &["pad"]));
        assert!(lines.len() == 1 && lines[0].starts_with("no stems newer"), "{lines:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
