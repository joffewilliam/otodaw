//! What the change log panel and the timeline show of each change (docs/editor.md, parts 2 and
//! 4): the commands with time, who and result, what each one changed, the outlines of what
//! changed this turn, and the clips that wait for new audio (striped until the player switches
//! to audio rendered from a song version that has the change).

use crate::live::{diff, ChangeRow, ClipSpan, LogLine, SongDoc, Touch};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Entries the panel keeps.
pub const KEEP: usize = 1000;
/// With no change for this long, the next change starts a new set of outlines (like a `done`).
pub const TURN_GAP: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub n: u64,
    pub time: String,
    pub who: String,
    pub result: String,
    pub command: String,
    /// The command changed the song.
    pub changed: bool,
}

/// What one command changed, kept by clip text so it survives later changes.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    pub tracks: BTreeSet<String>,
    pub sections: BTreeSet<String>,
    pub clips: Vec<String>,
    pub removed: Vec<ClipSpan>,
}

impl Marks {
    pub fn from_touch(t: &Touch, new: &SongDoc) -> Marks {
        Marks {
            tracks: t.tracks.clone(),
            sections: t.sections.clone(),
            clips: t.clips.iter().map(|&i| new.clips[i].0.clone()).collect(),
            removed: t.removed.clone(),
        }
    }

    /// From the changes log only: which tracks and sections, no clips.
    pub fn from_touched(touched: &[String]) -> Marks {
        let mut m = Marks::default();
        for t in touched {
            if let Some(x) = t.strip_prefix("track:") {
                m.tracks.insert(x.into());
            } else if let Some(x) = t.strip_prefix("section:") {
                m.sections.insert(x.into());
            }
        }
        m
    }

    /// The part of a whole update that belongs to one command, by the tracks and sections it
    /// touched (when the update held several commands and the history can't split it).
    pub fn part(whole: &Marks, touched: &[String], new: &SongDoc) -> Marks {
        let by = Marks::from_touched(touched);
        let track_of = |key: &String| new.clips.iter().find(|(k, _)| k == key).map(|(_, c)| c.get("track").and_then(|v| v.as_str()).unwrap_or("").to_string());
        Marks {
            clips: whole.clips.iter().filter(|k| track_of(k).map(|t| by.tracks.contains(&t)).unwrap_or(false)).cloned().collect(),
            removed: whole.removed.iter().filter(|r| by.tracks.contains(&r.track)).cloned().collect(),
            tracks: by.tracks,
            sections: by.sections,
        }
    }
}

/// A change from the changes log not yet matched to its line in the command log.
struct Pending {
    row: u64,
    who: String,
    command: String,
    marks: Marks,
}

#[derive(Default)]
pub struct ChangeLog {
    pub entries: VecDeque<Entry>,
    marks: HashMap<u64, Marks>,
    pending: VecDeque<Pending>,
    /// Lines of commands that changed nothing so far: not shown. A command that did change the
    /// song gets its change row later when the log was read without the lock, and then shows.
    held: VecDeque<LogLine>,
    /// changes-log row number -> entry number
    rows: HashMap<u64, u64>,
    next_n: u64,
    outline_tracks: BTreeMap<String, String>,
    outline_sections: BTreeMap<String, String>,
    outline_clips: HashMap<String, String>,
    /// Clips waiting for new audio: clip text -> the song version that has the change.
    waiting: HashMap<String, u64>,
    turn_over: bool,
    last_change: Option<Instant>,
    /// Goes up on every change of what the panel or timeline shows.
    pub version: u64,
}

impl ChangeLog {
    pub fn new() -> ChangeLog {
        ChangeLog { next_n: 1, ..Default::default() }
    }

    /// Changes from the changes log, each with what it changed.
    pub fn add_changes(&mut self, rows: Vec<(ChangeRow, Option<Marks>)>) {
        for (row, marks) in rows {
            match row {
                ChangeRow::Mark { mark, .. } => {
                    if mark == "done" {
                        self.turn_over = true;
                    }
                }
                ChangeRow::Change { n: row, who, command, touched } => {
                    let marks = marks.unwrap_or_else(|| Marks::from_touched(&touched));
                    // its log line may already be here
                    let hit = self.held.iter().position(|l| l.who == who && l.command == command);
                    if let Some(i) = hit {
                        let l = self.held.remove(i).unwrap();
                        let n = self.next_n;
                        self.next_n += 1;
                        self.push_entry(Entry { n, time: l.time, who: l.who, result: l.result, command: l.command, changed: true });
                        self.marks.insert(n, marks);
                        self.rows.insert(row, n);
                    } else {
                        self.pending.push_back(Pending { row, who, command, marks });
                        while self.pending.len() > KEEP {
                            self.pending.pop_front();
                        }
                    }
                }
            }
        }
        self.version += 1;
    }

    fn push_entry(&mut self, e: Entry) {
        self.entries.push_back(e);
        while self.entries.len() > KEEP {
            if let Some(e) = self.entries.pop_front() {
                self.marks.remove(&e.n);
            }
        }
    }

    /// New lines of the command log. Only commands that changed the song (and failed ones) become entries.
    pub fn add_lines(&mut self, lines: Vec<LogLine>) {
        if lines.is_empty() {
            return;
        }
        for l in lines {
            if l.result == "ok" {
                // only a command that changed the song shows; the rest wait in case its change row comes later
                if let Some(i) = self.pending.iter().position(|p| p.who == l.who && p.command == l.command) {
                    let p = self.pending.remove(i).unwrap();
                    let n = self.next_n;
                    self.next_n += 1;
                    self.marks.insert(n, p.marks);
                    self.rows.insert(p.row, n);
                    self.push_entry(Entry { n, time: l.time, who: l.who, result: l.result, command: l.command, changed: true });
                } else {
                    self.held.push_back(l);
                    while self.held.len() > 100 {
                        self.held.pop_front();
                    }
                }
            } else {
                // a command that failed shows, so a failed edit is not silent
                let n = self.next_n;
                self.next_n += 1;
                self.push_entry(Entry { n, time: l.time, who: l.who, result: l.result, command: l.command, changed: false });
            }
        }
        self.version += 1;
    }

    /// The song changed from `old` to `new` (song version `version`). per: the changes in this
    /// update, in order, each with who made it and what it changed.
    pub fn song_changed(&mut self, version: u64, old: Option<&SongDoc>, new: &SongDoc, whole: &Touch, per: &[(String, Marks)], now: Instant) {
        let gap = self.last_change.map(|t| now.duration_since(t) > TURN_GAP).unwrap_or(false);
        if self.turn_over || gap {
            self.outline_tracks.clear();
            self.outline_sections.clear();
            self.outline_clips.clear();
        }
        self.turn_over = false;
        self.last_change = Some(now);
        let last_who = per.last().map(|(w, _)| w.clone()).unwrap_or_default();
        let who_of_track = |t: &str| per.iter().rev().find(|(_, m)| m.tracks.contains(t)).map(|(w, _)| w.clone()).unwrap_or_else(|| last_who.clone());
        for t in &whole.tracks {
            self.outline_tracks.insert(t.clone(), who_of_track(t));
        }
        for s in &whole.sections {
            let who = per.iter().rev().find(|(_, m)| m.sections.contains(s)).map(|(w, _)| w.clone()).unwrap_or_else(|| last_who.clone());
            self.outline_sections.insert(s.clone(), who);
        }
        for &i in &whole.clips {
            let (key, c) = &new.clips[i];
            let who = per.iter().rev().find(|(_, m)| m.clips.contains(key)).map(|(w, _)| w.clone())
                .unwrap_or_else(|| who_of_track(c.get("track").and_then(|v| v.as_str()).unwrap_or("")));
            self.outline_clips.insert(key.clone(), who);
        }
        let _ = old;
        // clips gone from the song can't be outlined or wait
        let have: BTreeSet<&str> = new.clips.iter().map(|(k, _)| k.as_str()).collect();
        self.outline_clips.retain(|k, _| have.contains(k.as_str()));
        self.waiting.retain(|k, _| have.contains(k.as_str()));
        for &i in &whole.audio {
            self.waiting.insert(new.clips[i].0.clone(), version);
        }
        self.version += 1;
    }

    /// The player switched to audio rendered from song version `v`: clips whose change is in it
    /// stop waiting. Returns how many stopped.
    pub fn switched(&mut self, v: u64) -> usize {
        let before = self.waiting.len();
        self.waiting.retain(|_, w| *w > v);
        let n = before - self.waiting.len();
        if n > 0 {
            self.version += 1;
        }
        n
    }

    /// The exact change of changes-log row `row`, once the song update that holds it is read
    /// (its log line may be shown already, with the tracks from the changes log).
    pub fn set_marks(&mut self, row: u64, marks: Marks) {
        if let Some(n) = self.rows.get(&row) {
            if self.entries.iter().any(|e| e.n == *n) {
                self.marks.insert(*n, marks);
                self.version += 1;
            }
        } else if let Some(p) = self.pending.iter_mut().find(|p| p.row == row) {
            p.marks = marks;
        }
    }

    pub fn waiting_count(&self) -> usize {
        self.waiting.len()
    }

    /// Forget everything (another song opened). Entry numbers go on, so the UI sees the change.
    pub fn reset(&mut self) {
        let (v, n) = (self.version, self.next_n);
        *self = ChangeLog::new();
        self.version = v + 1;
        self.next_n = n;
    }

    /// What the timeline draws for the song `doc`: outlines by who, and the waiting clips.
    pub fn marks_json(&self, doc: &SongDoc) -> Value {
        let idx = doc.index();
        let mut clips = vec![];
        for (k, who) in &self.outline_clips {
            for &i in idx.get(k.as_str()).map(|v| v.as_slice()).unwrap_or(&[]) {
                clips.push(json!([i, who]));
            }
        }
        let mut striped: Vec<usize> = self.waiting.keys().flat_map(|k| idx.get(k.as_str()).cloned().unwrap_or_default()).collect();
        striped.sort_unstable();
        json!({ "tracks": self.outline_tracks, "sections": self.outline_sections, "clips": clips, "striped": striped })
    }

    /// What entry n changed, for the song `doc`.
    pub fn entry_json(&self, n: u64, doc: &SongDoc) -> Value {
        let Some(m) = self.marks.get(&n) else { return json!(null) };
        let idx = doc.index();
        let mut clips: Vec<usize> = m.clips.iter().flat_map(|k| idx.get(k.as_str()).cloned().unwrap_or_default()).collect();
        clips.sort_unstable();
        clips.dedup();
        json!({ "tracks": m.tracks, "sections": m.sections, "clips": clips, "removed": m.removed })
    }

    pub fn entries_since(&self, n: u64) -> Vec<&Entry> {
        self.entries.iter().filter(|e| e.n > n).collect()
    }
}

/// The per-command parts of an update. texts: the chain from the history (None when it doesn't
/// line up); changes: the commands' (who, touched) in order.
pub fn split(texts: Option<&[String]>, changes: &[(String, Vec<String>)], whole: &Marks, new: &SongDoc) -> Vec<Marks> {
    if let Some(texts) = texts {
        if texts.len() == changes.len() + 1 {
            let docs: Vec<Option<SongDoc>> = texts.iter().map(|t| SongDoc::parse(t).ok()).collect();
            if docs.iter().all(|d| d.is_some()) {
                return docs.windows(2).map(|w| {
                    let (a, b) = (w[0].as_ref().unwrap(), w[1].as_ref().unwrap());
                    Marks::from_touch(&diff(Some(a), b), b)
                }).collect();
            }
        }
    }
    if changes.len() == 1 {
        return vec![whole.clone()];
    }
    changes.iter().map(|(_, touched)| Marks::part(whole, touched, new)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "[song]\nname = \"t\"\nbpm = 120.0\nbars = 4\n\n[[tracks]]\nname = \"drums\"\nkind = \"group\"\n\n[[tracks]]\nname = \"hat\"\ngroup = \"drums\"\n\n[[tracks]]\nname = \"zap\"\n\n[[clips]]\ntrack = \"hat\"\nbars = [1, 2]\nsample = \"h\"\n\n[[clips]]\ntrack = \"zap\"\nbars = [3, 3]\nsample = \"z\"\n";

    fn doc(t: &str) -> SongDoc {
        SongDoc::parse(t).unwrap()
    }

    fn line(who: &str, result: &str, cmd: &str) -> LogLine {
        LogLine { time: "2026-11-06 10:00:00".into(), who: who.into(), result: result.into(), command: cmd.into() }
    }

    fn change(n: u64, who: &str, cmd: &str, touched: &[&str]) -> ChangeRow {
        ChangeRow::Change { n, who: who.into(), command: cmd.into(), touched: touched.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn lines_match_their_changes_in_either_order() {
        let mut log = ChangeLog::new();
        let new = doc(A);
        log.add_changes(vec![(change(1, "claude", "track set hat vol=-6", &["track:hat"]), None)]);
        log.add_lines(vec![line("claude", "ok", "notes"), line("claude", "ok", "track set hat vol=-6"), line("claude", "error: no track x", "track set x vol=1")]);
        let e: Vec<_> = log.entries.iter().map(|e| (e.command.as_str(), e.changed)).collect();
        assert_eq!(e, vec![("track set hat vol=-6", true), ("track set x vol=1", false)], "a read-only command (notes) does not show; a failed one does");
        assert_eq!(log.entry_json(1, &new)["tracks"], json!(["hat"]));
        assert_eq!(log.entry_json(2, &new), json!(null));
        // the log line first, its change after (read without the lock): it shows once the change comes
        log.add_lines(vec![line("user", "ok", "clip remove zap 3")]);
        assert_eq!(log.entries.len(), 2, "not shown until its change row comes");
        log.add_changes(vec![(change(2, "user", "clip remove zap 3", &["track:zap"]), None)]);
        assert!(log.entries.back().unwrap().changed);
        assert_eq!(log.entries.back().unwrap().command, "clip remove zap 3");
        assert_eq!(log.entry_json(3, &new)["tracks"], json!(["zap"]));
        // the exact change comes with the song update, after the line was shown
        let mut exact = Marks::from_touched(&["track:zap".to_string()]);
        exact.removed.push(ClipSpan { track: "zap".into(), a: 3.0, b: 4.0 });
        log.set_marks(2, exact);
        assert_eq!(log.entry_json(3, &new)["removed"][0]["a"], json!(3.0));
        // and for a change whose line is not here yet
        log.add_changes(vec![(change(3, "claude", "track set zap vol=-2", &["track:zap"]), None)]);
        let mut m = Marks::default();
        m.sections.insert("a".into());
        log.set_marks(3, m);
        log.add_lines(vec![line("claude", "ok", "track set zap vol=-2")]);
        assert_eq!(log.entry_json(4, &new)["sections"], json!(["a"]));
    }

    #[test]
    fn read_only_commands_never_show() {
        let mut log = ChangeLog::new();
        log.add_lines(vec![line("user", "ok", "measure"), line("user", "ok", "help"), line("claude", "ok", "changes"), line("user", "ok", "list tracks")]);
        assert!(log.entries.is_empty());
        assert!(log.entries_since(0).is_empty());
    }

    #[test]
    fn waiting_clips_clear_when_the_player_has_their_version() {
        let mut log = ChangeLog::new();
        let a = doc(A);
        let b = doc(&A.replace("sample = \"h\"", "sample = \"h\"\ngain_db = -3.0"));
        let whole = diff(Some(&a), &b);
        let m = Marks::from_touch(&whole, &b);
        let t0 = Instant::now();
        log.song_changed(2, Some(&a), &b, &whole, &[("claude".into(), m)], t0);
        let j = log.marks_json(&b);
        assert_eq!(j["striped"], json!([0]));
        assert_eq!(j["clips"], json!([[0, "claude"]]));
        assert_eq!(j["tracks"], json!({"hat": "claude"}));
        // a newer change to the zap clip, by the user
        let c = doc(&A.replace("sample = \"h\"", "sample = \"h\"\ngain_db = -3.0").replace("sample = \"z\"", "sample = \"z\"\ngain_db = 2.0"));
        let w2 = diff(Some(&b), &c);
        log.song_changed(3, Some(&b), &c, &w2, &[("user".into(), Marks::from_touch(&w2, &c))], t0);
        assert_eq!(log.marks_json(&c)["striped"], json!([0, 1]));
        assert_eq!(log.marks_json(&c)["tracks"], json!({"hat": "claude", "zap": "user"}), "outlines add up within a turn");
        assert_eq!(log.switched(1), 0, "older audio clears nothing");
        assert_eq!(log.switched(2), 1);
        assert_eq!(log.marks_json(&c)["striped"], json!([1]));
        assert_eq!(log.switched(3), 1);
        assert_eq!(log.marks_json(&c)["striped"], json!([]));
        assert_eq!(log.marks_json(&c)["clips"].as_array().unwrap().len(), 2, "outlines stay after the switch");
    }

    #[test]
    fn done_or_a_long_gap_starts_new_outlines() {
        let mut log = ChangeLog::new();
        let a = doc(A);
        let b = doc(&A.replace("bars = [3, 3]", "bars = [4, 4]"));
        let w = diff(Some(&a), &b);
        let t0 = Instant::now();
        log.song_changed(2, Some(&a), &b, &w, &[], t0);
        assert_eq!(log.marks_json(&b)["tracks"], json!({"zap": ""}));
        log.add_changes(vec![(ChangeRow::Mark { n: 5, who: "claude".into(), mark: "done".into() }, None)]);
        assert_eq!(log.marks_json(&b)["tracks"], json!({"zap": ""}), "kept until the next change");
        let c = doc(&A.replace("bars = [3, 3]", "bars = [4, 4]").replace("bars = [1, 2]", "bars = [1, 1]"));
        let w = diff(Some(&b), &c);
        log.song_changed(3, Some(&b), &c, &w, &[], t0 + Duration::from_secs(1));
        assert_eq!(log.marks_json(&c)["tracks"], json!({"hat": ""}));
        let d = doc(A);
        let w = diff(Some(&c), &d);
        log.song_changed(4, Some(&c), &d, &w, &[], t0 + Duration::from_secs(1) + TURN_GAP + Duration::from_secs(1));
        assert_eq!(log.marks_json(&d)["tracks"], json!({"hat": "", "zap": ""}));
        assert_eq!(log.marks_json(&d)["clips"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn split_by_history_is_exact_and_by_track_otherwise() {
        let a = A.to_string();
        let b = A.replace("sample = \"h\"", "sample = \"h\"\ngain_db = -3.0");
        let c = b.replace("sample = \"z\"", "sample = \"z\"\ngain_db = 2.0");
        let d = c.replace("gain_db = -3.0", "gain_db = -9.0");
        let new = doc(&d);
        let whole = Marks::from_touch(&diff(Some(&doc(&a)), &new), &new);
        let ch = vec![
            ("claude".to_string(), vec!["track:hat".to_string()]),
            ("claude".to_string(), vec!["track:zap".to_string()]),
            ("claude".to_string(), vec!["track:hat".to_string()]),
        ];
        let texts = vec![a.clone(), b.clone(), c.clone(), d.clone()];
        let exact = split(Some(&texts), &ch, &whole, &new);
        assert_eq!(exact.len(), 3);
        assert_eq!(exact[0].tracks, ["hat".to_string()].into());
        assert_eq!(exact[1].clips.len(), 1);
        assert!(exact[1].clips[0].contains("\"z\""));
        assert_eq!(exact[2].removed.len(), 1, "the -3 dB hat clip went");
        // without the history: by track, so both hat commands get the hat clip
        let rough = split(None, &ch, &whole, &new);
        assert_eq!(rough[0].clips, rough[2].clips);
        assert!(rough[1].clips[0].contains("\"z\""));
    }
}
