//! The bars a batch of commands changed the sound of: what the agent's `run` measures after a
//! batch (core/src/mcp). Notes, clips, patterns, instruments, effects, sends and automation count;
//! a fader, a pan, a name or a colour does not.

use crate::song::{Song, Track};
use std::collections::BTreeSet;

/// The bars of `after` whose sound the change from `before` can have changed, 1-based and within
/// the song. Empty when nothing that sounds changed.
pub fn changed_bars(before: &Song, after: &Song) -> BTreeSet<i64> {
    let last = after.info.bars.max(0);
    let mut out: BTreeSet<i64> = BTreeSet::new();
    let mut all = false;

    // the tempo, the key and the time signatures move every bar
    if before.info.bpm != after.info.bpm || before.info.key != after.info.key || before.tempos != after.tempos || before.sigs != after.sigs {
        all = true;
    }
    if before.info.sections.iter().map(|s| (&s.bars, &s.key)).ne(after.info.sections.iter().map(|s| (&s.bars, &s.key))) {
        // a section's key: the clips that read their degrees in it
        for s in after.info.sections.iter().chain(&before.info.sections) {
            let same = before.info.sections.iter().any(|b| b.bars == s.bars && b.key == s.key) && after.info.sections.iter().any(|a| a.bars == s.bars && a.key == s.key);
            if !same && !s.key.is_empty() {
                out.extend(s.bars[0]..=s.bars[1]);
            }
        }
    }

    // clips that are new, gone or changed
    for c in &after.clips {
        if !before.clips.contains(c) {
            out.extend(c.bars[0]..=c.bars[1]);
        }
    }
    for c in &before.clips {
        if !after.clips.contains(c) {
            out.extend(c.bars[0]..=c.bars[1]);
        }
    }

    // patterns: where they are placed, before and after
    for p in after.patterns.iter().chain(&before.patterns) {
        let old = before.patterns.iter().find(|x| x.name == p.name);
        let new = after.patterns.iter().find(|x| x.name == p.name);
        if old == new {
            continue;
        }
        for q in [old, new].into_iter().flatten() {
            for at in &q.placed {
                out.extend(*at..at + q.bars.max(1));
            }
        }
        for s in [before, after] {
            for c in s.clips.iter().filter(|c| c.pattern == p.name) {
                out.extend(c.bars[0]..=c.bars[1]);
            }
        }
    }

    // samples: the clips and instruments that play one that changed
    for (name, def) in after.samples.iter() {
        if before.samples.get(name) != Some(def) {
            for s in [before, after] {
                for c in s.clips.iter().filter(|c| c.sample == *name || c.sample.strip_prefix(name.as_str()).is_some_and(|r| r.starts_with('.'))) {
                    out.extend(c.bars[0]..=c.bars[1]);
                }
                for t in s.tracks.iter().filter(|t| s.instrument(&t.name).is_some_and(|p| p.samples.iter().any(|x| x == name))) {
                    out.extend(track_bars(s, &t.name));
                }
            }
        }
    }

    // tracks: the instrument, the effects and what feeds them
    let mut tracks: BTreeSet<String> = BTreeSet::new();
    for t in &after.tracks {
        match before.tracks.iter().find(|b| b.name == t.name) {
            Some(b) if !sound_differs(b, t) => {}
            _ => {
                tracks.insert(t.name.clone());
            }
        }
    }
    for t in &before.tracks {
        if !after.tracks.iter().any(|a| a.name == t.name) {
            tracks.insert(t.name.clone());
        }
    }
    // a hosted plugin's settings: the tracks that load it
    for (key, p) in after.plugins.iter() {
        if before.plugins.get(key) != Some(p) {
            for s in [before, after] {
                for t in s.tracks.iter().filter(|t| t.instrument == *key || t.fx.iter().any(|f| crate::song::plugin_key_of(f) == Some(key.as_str()))) {
                    tracks.insert(t.name.clone());
                }
            }
        }
    }
    // automation: a lane holds its first value before its first point and its last after its
    // last, so a changed lane is every bar its track plays, and the bars its points cover
    for a in after.automation.iter().filter(|a| !before.automation.contains(a)).chain(before.automation.iter().filter(|a| !after.automation.contains(a))) {
        tracks.insert(a.track.clone());
        if !a.points.is_empty() {
            let lo = a.points.iter().map(|p| p.bar.v).fold(f64::INFINITY, f64::min).floor() as i64;
            let hi = a.points.iter().map(|p| p.bar.v).fold(f64::NEG_INFINITY, f64::max).ceil() as i64;
            out.extend(lo.max(1)..=hi);
        }
    }
    for a in after.automation_clips.iter().filter(|a| !before.automation_clips.contains(a)).chain(before.automation_clips.iter().filter(|a| !after.automation_clips.contains(a))) {
        let lo = a.start.v.floor() as i64;
        let hi = (a.start.v + a.len.v).ceil() as i64 - 1;
        out.extend(lo.max(1)..=hi.max(lo));
    }

    for name in &tracks {
        for s in [before, after] {
            match s.tracks.iter().find(|t| t.name == *name) {
                // a group or a return: everything that can reach it
                Some(t) if t.kind != "track" => all = true,
                Some(_) => out.extend(track_bars(s, name)),
                None => {}
            }
        }
    }

    if all {
        return sounding(after).into_iter().chain(sounding(before)).filter(|b| *b >= 1 && *b <= last).collect();
    }
    out.retain(|b| *b >= 1 && *b <= last);
    out
}

/// What changes a track's sound, beside its clips: the fader, pan, mute, name, colour, job and
/// notes about it don't count.
fn sound_differs(a: &Track, b: &Track) -> bool {
    a.kind != b.kind
        || a.group != b.group
        || a.sends != b.sends
        || a.pre_sends != b.pre_sends
        || a.sidechain != b.sidechain
        || a.fx != b.fx
        || a.instrument != b.instrument
        || a.layer != b.layer
        || a.arp != b.arp
        || a.frozen != b.frozen
        || a.polarity != b.polarity
        || a.stereo_sep != b.stereo_sep
        || a.output_of != b.output_of
        || a.swing != b.swing
        || a.accent != b.accent
}

/// The bars a track plays in: its clips, the patterns that play on it, and the clips of the layer
/// tracks that send it their notes.
pub fn track_bars(song: &Song, track: &str) -> BTreeSet<i64> {
    let mut out = BTreeSet::new();
    let feeds: Vec<&str> = song
        .tracks
        .iter()
        .filter(|t| t.layer.iter().any(|l| l.get("track").is_some_and(|v| v.str() == track)))
        .map(|t| t.name.as_str())
        .chain(std::iter::once(track))
        .collect();
    for c in &song.clips {
        let on = if c.pattern.is_empty() {
            feeds.contains(&c.track.as_str())
        } else {
            song.patterns.iter().find(|p| p.name == c.pattern).is_some_and(|p| p.rows.iter().any(|r| feeds.contains(&r.track.as_str())) || p.notes.iter().any(|n| feeds.contains(&n.track.as_str())))
        };
        if on {
            out.extend(c.bars[0]..=c.bars[1]);
        }
    }
    out
}

/// The bars any clip plays in.
fn sounding(song: &Song) -> BTreeSet<i64> {
    song.clips.iter().flat_map(|c| c.bars[0]..=c.bars[1]).collect()
}

/// Bars as short ranges: `1-8, 17-24`.
pub fn ranges_text(bars: &BTreeSet<i64>) -> String {
    ranges(bars).iter().map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect::<Vec<_>>().join(", ")
}

/// Runs of bars that follow each other, first and last.
pub fn ranges(bars: &BTreeSet<i64>) -> Vec<(i64, i64)> {
    let mut out: Vec<(i64, i64)> = vec![];
    for b in bars {
        match out.last_mut() {
            Some(r) if r.1 + 1 == *b => r.1 = *b,
            _ => out.push((*b, *b)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(extra: &str) -> Song {
        let text = format!(
            "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 32\n\n[samples.a]\nfrom = \"a.wav\"\n\n[plugins.syn]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"syn\"\n\n[[tracks]]\nname = \"drums\"\n\n[[tracks]]\nname = \"verb\"\nkind = \"return\"\n\n[[clips]]\ntrack = \"lead\"\nbars = [9, 16]\nsample = \"\"\nnotes = \"1 . 3 . 5 . 3 .\"\n\n[[clips]]\ntrack = \"drums\"\nbars = [1, 24]\nsample = \"a\"\n{extra}"
        );
        Song::loads(&text, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn set(r: std::ops::RangeInclusive<i64>) -> BTreeSet<i64> {
        r.collect()
    }

    #[test]
    fn nothing_that_sounds_changed_is_no_bars() {
        let a = song("");
        let mut b = a.clone();
        b.tracks[0].volume_db = crate::song::Num::i(-6);
        b.tracks[0].color = "#ff0000".into();
        b.tracks[0].job = "lead".into();
        assert!(changed_bars(&a, &b).is_empty());
        assert!(changed_bars(&a, &a).is_empty());
    }

    #[test]
    fn a_new_or_changed_clip_is_its_bars() {
        let a = song("");
        let b = song("\n[[clips]]\ntrack = \"lead\"\nbars = [17, 20]\nsample = \"\"\nnotes = \"1 . . .\"\n");
        assert_eq!(changed_bars(&a, &b), set(17..=20));
        // a removed clip is its bars too
        assert_eq!(changed_bars(&b, &a), set(17..=20));
        let mut c = a.clone();
        c.clips[0].notes = Some("1 . 4 . 5 . 4 .".into());
        assert_eq!(changed_bars(&a, &c), set(9..=16));
    }

    #[test]
    fn an_instrument_or_effect_change_is_every_bar_the_track_plays() {
        let a = song("");
        let mut b = a.clone();
        b.tracks[0].fx.push("eq lowcut 120Hz".into());
        assert_eq!(changed_bars(&a, &b), set(9..=16));
        let mut c = a.clone();
        c.plugins.get_mut("syn").unwrap().preset = "Pad".into();
        assert_eq!(changed_bars(&a, &c), set(9..=16));
        // an effect on a return reaches every bar that plays
        let mut d = a.clone();
        d.tracks[2].fx.push("reverb".into());
        assert_eq!(changed_bars(&a, &d), set(1..=24));
        // a new tempo or key too
        let mut e = a.clone();
        e.info.key = "D minor".into();
        assert_eq!(changed_bars(&a, &e), set(1..=24));
    }

    #[test]
    fn automation_is_the_bars_its_track_plays_and_its_points() {
        let a = song("");
        let b = song("\n[[automation]]\ntrack = \"lead\"\nparam = \"volume_db\"\npoints = [[11.0, -6.0], [19.0, 0.0]]\n");
        assert_eq!(changed_bars(&a, &b), set(9..=19));
    }

    #[test]
    fn ranges_read_as_short_text() {
        let b: BTreeSet<i64> = [1, 2, 3, 5, 9, 10].into_iter().collect();
        assert_eq!(ranges_text(&b), "1-3, 5, 9-10");
    }
}
