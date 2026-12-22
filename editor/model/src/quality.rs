//! What `done` judges on a whole song, beside the mix lines of `engine::mix_check` and
//! `engine::stem_balance`: bars that only repeat, a genre's drums or bass that no track plays,
//! what the user's first message asked for, and the render-wide checks of `engine::song_sound`
//! with the limits of the song's genre file. `levels` and `measure` print the render lines too.
//!
//! Each finding is one line with the bars and tracks and a change that fixes it. A `Must` line
//! keeps `done` from going through; a `Once` line stops it once; a `Note` is only printed.

use crate::song::Song;
use engine::song_sound::{self, Finding, Heard, Limits, Part, Tier, TrackFacts};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

/// The file the user's first message for the song is kept in, in the song's logs folder.
pub const BRIEF_FILE: &str = "brief.txt";

/// Loop lengths a stretch of bars is checked for, in bars.
const LOOPS: [i64; 4] = [1, 2, 4, 8];
/// A song shorter than this many sounding bars is not judged for repeats or automation.
const SHORT_SONG_BARS: usize = 32;
/// A part never changes: a track that isn't drums plays for at least this many bars, and plays
/// its different bars at least this many times over.
const PART_BARS: usize = 24;
const PART_TIMES: usize = 6;
/// An instrument the first message names plays in at least this share of the sounding bars.
const ASKED_SHARE: (usize, usize) = (1, 3);
/// The song's length is within this share of the length the first message asks for.
const LENGTH_OFF: f64 = 0.15;
/// `done` prints at most this many problem lines.
pub const SHOWN: usize = 8;

/// What the song's genre file sets for the checks, with the defaults for what it leaves out.
#[derive(Clone, Debug, PartialEq)]
pub struct Checks {
    pub limits: Limits,
    /// More bars than this in which every track only loops get a line; 0 allows any, and allows
    /// a part that never changes.
    pub loop_bars_max: i64,
    /// At least this share of the sounding bars, in percent, is not a bar heard before.
    pub new_bars_min: f64,
    /// The genre has drums, and a bass.
    pub drums: bool,
    pub bass: bool,
    /// The pieces of the genre's drum kit, for the line that says none plays.
    pub kit: Vec<String>,
    pub genre: String,
    /// The most the drums may measure over all the pitched tracks together, dB (`[checks]
    /// drums_over_pitched_max_db`). None: `DRUMS_OVER_ORCHESTRA` for a song whose pitched tracks
    /// are mostly orchestral instruments, else `DRUMS_OVER`.
    pub drums_over_max_db: Option<f64>,
    /// The most the drums may measure under all the pitched tracks together in the usual bar
    /// both play, dB (`[checks] drums_under_pitched_max_db`). None: `DRUMS_UNDER`, and a song
    /// whose pitched tracks are mostly orchestral instruments is not judged.
    pub drums_under_max_db: Option<f64>,
    /// More bars in a row than this in which the drums only play the same 1 or 2 bars get a
    /// line (`[checks] drum_loop_bars_max`); 0 allows any.
    pub drum_loop_bars_max: i64,
}

impl Default for Checks {
    fn default() -> Checks {
        Checks { limits: Limits::default(), loop_bars_max: 16, new_bars_min: 20.0, drums: false, bass: false, kit: vec![], genre: String::new(), drums_over_max_db: None, drums_under_max_db: None, drum_loop_bars_max: DRUM_LOOP_BARS }
    }
}

fn num(v: Option<&toml::Value>) -> Option<f64> {
    v.and_then(|x| x.as_float().or_else(|| x.as_integer().map(|i| i as f64)))
}

impl Checks {
    /// From the text of a genre file. `[measured]` gives the band and width limits (the least
    /// and most its reference tracks measured); `[drums] kit` and `[bass]` say the genre has
    /// them; `[checks]` overrides: `same_bars_max`, `loop_bars_max`, `new_bars_min_percent`,
    /// `drums`, `bass`, `mono`, `drums_over_pitched_max_db`, `drums_under_pitched_max_db`,
    /// `drum_loop_bars_max`.
    pub fn of(genre: &str, text: &str) -> Checks {
        let mut c = Checks { genre: genre.to_string(), ..Checks::default() };
        let Ok(g) = text.parse::<toml::Table>() else { return c };
        let m = g.get("measured");
        let range = |key: &str| {
            let t = m.and_then(|m| m.get(key));
            num(t.and_then(|t| t.get("min"))).zip(num(t.and_then(|t| t.get("max"))))
        };
        let bands = ["band_sub_percent", "band_low_percent", "band_mid_percent", "band_presence_percent", "band_air_percent"].map(range);
        if let [Some(sub), Some(low), Some(mid), Some(pres), Some(air)] = bands {
            c.limits.bands = [sub, low, mid, pres, air];
            c.limits.lows_max = 100.0 - (mid.0 + pres.0 + air.0);
            c.limits.highs_min = pres.0 + air.0;
            c.limits.source = format!("the {genre} reference tracks");
            if let Some((_, most)) = range("stereo_correlation") {
                c.limits.corr_max = (most + 0.03).min(1.0);
            }
        }
        c.kit = g
            .get("drums")
            .and_then(|d| d.get("kit"))
            .and_then(|k| k.as_array())
            .map(|k| k.iter().filter_map(|p| p.get("piece").and_then(|x| x.as_str()).map(str::to_string)).collect())
            .unwrap_or_default();
        c.drums = !c.kit.is_empty();
        c.bass = g.get("bass").and_then(|b| b.as_table()).is_some_and(|t| !t.is_empty());
        if let Some(k) = g.get("checks") {
            if let Some(v) = num(k.get("same_bars_max")) {
                c.limits.same_bars_max = v as i64;
            }
            if let Some(v) = num(k.get("loop_bars_max")) {
                c.loop_bars_max = v as i64;
            }
            if let Some(v) = num(k.get("new_bars_min_percent")) {
                c.new_bars_min = v;
            }
            if let Some(v) = k.get("drums").and_then(|x| x.as_bool()) {
                c.drums = v;
            }
            if let Some(v) = k.get("bass").and_then(|x| x.as_bool()) {
                c.bass = v;
            }
            if k.get("mono").and_then(|x| x.as_bool()) == Some(true) {
                c.limits.corr_max = 1.0;
            }
            c.drums_over_max_db = num(k.get("drums_over_pitched_max_db"));
            c.drums_under_max_db = num(k.get("drums_under_pitched_max_db"));
            if let Some(v) = num(k.get("drum_loop_bars_max")) {
                c.drum_loop_bars_max = v as i64;
            }
        }
        c
    }

    /// For a song: its genre's file among the shipped ones (`built_in`) and the user's (`own`),
    /// and a return track with a reverb for the lines that propose a send.
    pub fn for_song(song: &Song, built_in: &Path, own: Option<&Path>) -> Checks {
        let id = song.info.genre.as_str();
        let file: Option<PathBuf> = crate::genres::valid_id(id).then(|| match own {
            Some(o) => crate::genres::file_in(built_in, o, id),
            None => crate::genres::file(built_in, id),
        });
        let mut c = match file.and_then(|f| std::fs::read_to_string(f).ok()) {
            Some(text) => Checks::of(id, &text),
            None => Checks::default(),
        };
        c.limits.reverb_return = song.tracks.iter().find(|t| t.kind == "return" && t.fx.iter().any(|f| is_space(f))).map(|t| t.name.clone());
        c
    }
}

pub(crate) fn is_space(fx: &str) -> bool {
    let w = fx.split_whitespace().next().unwrap_or("");
    !fx.trim_end().ends_with(" bypass") && ["reverb", "plate", "hall", "room", "delay", "echo", "shimmer"].iter().any(|k| w.contains(k))
}

/// The song's sections in order, the bars outside them cut in 8-bar blocks.
pub fn parts(song: &Song) -> Vec<Part> {
    crate::commands::repeats::parts(song).into_iter().map(|(name, first, last)| Part { name, first, last }).collect()
}

/// The fader of every track, and whether it has a reverb or a delay of its own or a send.
pub fn track_facts(song: &Song) -> Vec<TrackFacts> {
    song.tracks.iter().map(|t| TrackFacts { name: t.name.clone(), vol: t.volume_db.v, lane: song.automation.iter().any(|a| a.track == t.name && a.param == "volume_db" && a.fx.is_none()), space: t.fx.iter().any(|f| is_space(f)) || !t.sends.is_empty() }).collect()
}

fn bars_text(a: i64, b: i64) -> String {
    if a == b {
        format!("bar {a}")
    } else {
        format!("bars {a}-{b}")
    }
}

fn section_of(song: &Song, a: i64, b: i64) -> String {
    let mut secs: Vec<&crate::song::Section> = song.info.sections.iter().filter(|s| s.bars[0] <= b && a <= s.bars[1]).collect();
    secs.sort_by_key(|s| s.bars[0]);
    if secs.is_empty() {
        String::new()
    } else {
        format!(" ({})", secs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "))
    }
}

pub(crate) fn is_drum(song: &Song, name: &str) -> bool {
    let Some(t) = song.tracks.iter().find(|t| t.name == name) else { return false };
    // an orchestra's drums: timpani, taiko, bass drum
    let l = format!("{} {}", t.name, t.group).to_lowercase();
    crate::theory::names_drum(&[&t.name, &t.group])
        || ["timp", "taiko", "cassa", "tympani"].iter().any(|w| l.contains(w))
        || ["kick", "drum", "hat"].contains(&t.job.as_str())
        || crate::render_check::loads_drums(song, name) == Some(true)
}

/// The longest stretch of bars in which every track only plays what it played 1, 2, 4 or 8 bars
/// before, and the share of sounding bars that no earlier bar already played.
///
/// A bar that the render plays at another level or brightness than the bar it repeats (an
/// automated filter, a fade) counts as changed: `heard` is the last whole-song render.
pub fn repetition(song: &Song, c: &Checks, heard: Option<&Heard>) -> Vec<Finding> {
    let Some((tracks, what, held)) = crate::commands::repeats::bar_ids(song) else { return vec![] };
    // a track strikes a note or a hit in the bar; a bar of held notes alone repeats nothing
    let struck = |t: usize, b: i64| what[t][b as usize - 1] != 0 && !held[t][b as usize - 1];
    let total = song.info.bars.max(0);
    // the bars in which something is struck
    let sounding = (1..=total).filter(|b| (0..what.len()).any(|t| what[t][*b as usize - 1] != 0 && !held[t][*b as usize - 1])).count();
    let mut out = vec![];
    if sounding < SHORT_SONG_BARS {
        return out;
    }
    let differs = |a: i64, b: i64| heard.is_some_and(|h| h.differs(a, b));

    // every track loops
    if c.loop_bars_max > 0 {
        // (first bar, last bar, loop length) of the longest stretch, the shortest loop first
        let mut best: Option<(i64, i64, i64)> = None;
        for p in LOOPS {
            let same = |b: i64| b > p && (0..tracks.len()).any(|t| struck(t, b)) && what.iter().all(|t| t[b as usize - 1] == t[(b - p) as usize - 1]) && !differs(b, b - p);
            let mut b = 1;
            while b <= total {
                if !same(b) {
                    b += 1;
                    continue;
                }
                let a = b;
                while b <= total && same(b) {
                    b += 1;
                }
                let (first, last) = (a - p, b - 1);
                if last - first + 1 >= 2 * p && best.is_none_or(|x| last - first > x.1 - x.0) {
                    best = Some((first, last, p));
                }
            }
        }
        if let Some((a, b, p)) = best.filter(|x| x.1 - x.0 + 1 > c.loop_bars_max) {
            let len = b - a + 1;
            let on: Vec<&str> = (0..tracks.len()).filter(|t| (a..=b).any(|x| what[*t][x as usize - 1] != 0)).map(|t| tracks[t].as_str()).collect();
            let half = a + c.loop_bars_max.min(len / 2);
            let end = (half + p - 1).min(b);
            let drum = on.iter().find(|n| is_drum(song, n));
            let tuned: Vec<&&str> = on.iter().filter(|n| !is_drum(song, n)).collect();
            let mut fix = vec![];
            if let Some(t) = tuned.first() {
                fix.push(format!("write {t} a different ending (clip split {t} {end}, then clip set {t} {end} notes=\"...\")"));
            }
            if let Some(t) = tuned.get(1).or(tuned.first()) {
                fix.push(format!("take {t} out for a few bars (clip remove {t} {})", bars_text(half, end).trim_start_matches("bars ").trim_start_matches("bar ")));
            }
            if let Some(t) = tuned.last().filter(|_| tuned.len() > 2) {
                fix.push(format!("play {t} an octave up from bar {half} (clip split {t} {half}, then clip set {t} {half} octave=<one more>)"));
            }
            if let Some(t) = drum {
                fix.push(format!("write a fill on {t} in bar {} (clip split {t} {}, then its own steps or notes)", half - 1, half - 1));
            }
            if let Some(t) = tuned.first() {
                fix.push(format!("in a build or a fade, a volume ramp also counts (automate {t} volume {a}:-6 {b}:0, topic automation)"));
            }
            out.push(Finding::new(
                "only repeats",
                Tier::Must,
                30.0 + (len - c.loop_bars_max) as f64,
                format!(
                    "{}{}: for {len} bars every track plays the same {p} bar{} over again ({}); change something at least every {} bars: {}",
                    bars_text(a, b),
                    section_of(song, a, b),
                    if p == 1 { "" } else { "s" },
                    on.join(", "),
                    c.loop_bars_max,
                    fix.join("; ")
                ),
            ));
        }
    }

    // bars no earlier bar already played
    let new = new_bars(&what, &held, total);
    let share = 100.0 * new as f64 / sounding as f64;
    if share < c.new_bars_min && !out.is_empty() {
        out[0].line.push_str(&format!("; over the whole song only {new} of {sounding} sounding bars are new, and at least {:.0}% have to be", c.new_bars_min));
    } else if share < c.new_bars_min {
        out.push(Finding::new(
            "only repeats",
            Tier::Must,
            25.0 + c.new_bars_min - share,
            format!(
                "{new} of the song's {sounding} sounding bars are new; the other {} play what an earlier bar already played on every track, and at least {:.0}% have to be new; repeats all lists where: rewrite the later copies (a new ending every 4 or 8 bars, a second chord progression or a new melody in the second half, a fill before each section)",
                sounding - new,
                c.new_bars_min
            ),
        ));
    }

    // a part that is one short loop from its first bar to its last
    if c.loop_bars_max > 0 {
        let mut same = vec![];
        let mut first_fix = None;
        for (t, name) in tracks.iter().enumerate() {
            if is_drum(song, name) || song.automation.iter().any(|a| a.track == *name) || song.automation_clips.iter().any(|a| a.track == *name) {
                continue;
            }
            let on: Vec<i64> = (1..=total).filter(|b| struck(t, *b)).collect();
            let kinds: HashSet<u32> = on.iter().map(|b| what[t][*b as usize - 1]).collect();
            if on.len() < PART_BARS || on.len() < PART_TIMES * kinds.len() {
                continue;
            }
            same.push(format!("{name} plays the same {} bar{} {} times over ({})", kinds.len(), if kinds.len() == 1 { "" } else { "s" }, on.len() / kinds.len(), bars_text(on[0], *on.last().unwrap())));
            // the first bar of a four-bar group in the second half of what it plays
            let at = (on[on.len() / 2] - 1) / 4 * 4 + 1;
            first_fix.get_or_insert_with(|| format!("clip split {name} {at}, then clip set {name} {at} notes=\"...\""));
        }
        if let Some(fix) = first_fix {
            let more = if same.len() > 4 { format!(" and {} more", same.len() - 4) } else { String::new() };
            out.push(Finding::new(
                "part never changes",
                Tier::Once,
                8.0 + same.len() as f64,
                format!(
                    "{}{more}; write each a second version for the later sections ({fix}); a part meant to repeat, such as an ostinato, can instead move with its filter or volume automated (topic automation)",
                    same.iter().take(4).cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
    }
    out
}

/// How many of the bars in which something is struck play something no earlier bar played, over
/// all the tracks together.
fn new_bars(what: &[Vec<u32>], held: &[Vec<bool>], total: i64) -> usize {
    let mut seen: HashSet<Vec<u32>> = HashSet::new();
    (1..=total).filter(|b| (0..what.len()).any(|t| what[t][*b as usize - 1] != 0 && !held[t][*b as usize - 1])).filter(|b| seen.insert(what.iter().map(|t| t[*b as usize - 1]).collect())).count()
}

/// The genre's drums and bass, when no track plays them. `no_drums` and `no_bass`: the user's
/// first message says the song has none.
pub fn roles(song: &Song, c: &Checks, heard: Option<&Heard>, brief: Option<&Brief>) -> Vec<Finding> {
    use engine::stem_balance::Job;
    let plays = crate::render_check::playing(song);
    let has_stem = |jobs: &[Job]| heard.is_some_and(|h| h.stems.iter().any(|s| jobs.contains(&s.job) && h.plays_in(&s.name).is_some()));
    let mut out = vec![];
    if c.drums && !brief.is_some_and(|b| b.no_drums) && !plays.iter().any(|n| is_drum(song, n)) && !has_stem(&[Job::Kick, Job::Drum, Job::Hat]) {
        let kit = if c.kit.is_empty() { String::new() } else { format!(" ({})", c.kit.iter().take(4).cloned().collect::<Vec<_>>().join(", ")) };
        out.push(Finding::new(
            "no drums",
            Tier::Must,
            40.0,
            format!(
                "the {} genre file has a drum kit{kit} and no track plays drums; add them (genre show {} drums lists the patterns; find kick, find clap and find hat list the sounds); if the user asked for none, write \"no drums\" and why in the done summary",
                c.genre, c.genre
            ),
        ));
    }
    let named_bass = |n: &str| {
        let l = n.to_lowercase();
        song.tracks.iter().any(|t| t.name == n && t.job == "bass") || ["bass", "sub", "808"].iter().any(|w| l.contains(w))
    };
    if c.bass && !brief.is_some_and(|b| b.no_bass) && !plays.iter().any(|n| named_bass(n)) && !has_stem(&[Job::Bass]) {
        out.push(Finding::new(
            "no bass",
            Tier::Must,
            39.0,
            format!(
                "the {} genre file has a bass and no track plays one; add it (genre show {} bass says how it moves; instruments bass lists the sounds), and say what it is with track set <track> job=bass; if the user asked for none, write \"no bass\" and why in the done summary",
                c.genre, c.genre
            ),
        ));
    }
    out
}

// ---------------------------------------------------------------- the user's first message

/// An instrument or part a message names, with the words that a track's name, group, job,
/// instrument, preset or samples show it by.
const ASKED: [(&str, &[&str]); 40] = [
    ("electric piano", &["electric piano", "electric_piano", "epiano", "e-piano", "e_piano", "rhodes", "wurli", "ep", "keys"]),
    ("grand piano", &["piano", "grand"]),
    ("piano", &["piano", "grand", "upright", "keys"]),
    ("organ", &["organ", "hammond", "b3"]),
    ("strings", &["string", "violin", "viola", "cello", "contrabass"]),
    ("violin", &["violin"]),
    ("cello", &["cello"]),
    ("brass", &["brass", "horn", "trumpet", "trombone", "tuba"]),
    ("trumpet", &["trumpet"]),
    ("trombone", &["trombone"]),
    ("horns", &["horn", "brass"]),
    ("choir", &["choir", "voices", "chorus", "vox", "aah", "ooh"]),
    ("timpani", &["timpani", "timp"]),
    ("harp", &["harp"]),
    ("flute", &["flute"]),
    ("clarinet", &["clarinet"]),
    ("oboe", &["oboe"]),
    ("woodwinds", &["woodwind", "flute", "clarinet", "oboe", "bassoon"]),
    ("sax", &["sax"]),
    ("saxophone", &["sax"]),
    ("guitar", &["guitar", "nylon", "strat", "gtr"]),
    ("bells", &["bell", "glock", "celesta", "chime"]),
    ("marimba", &["marimba"]),
    ("vibraphone", &["vibraphone", "vibes"]),
    ("pads", &["pad"]),
    ("pad", &["pad"]),
    ("arpeggio", &["arp"]),
    ("arp", &["arp"]),
    ("lead", &["lead", "melody", "hook"]),
    ("pluck", &["pluck"]),
    ("vocals", &["vocal", "vox", "voice"]),
    ("vocal", &["vocal", "vox", "voice"]),
    ("808", &["808"]),
    ("bass", &["bass", "sub", "808"]),
    ("kick", &["kick"]),
    ("snare", &["snare"]),
    ("clap", &["clap"]),
    ("hats", &["hat"]),
    ("hi-hats", &["hat"]),
    ("drums", &["drum", "kick", "snare", "hat", "clap", "perc"]),
];

/// What the user's first message for the song asks for, as far as the song can show it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Brief {
    pub text: String,
    /// The instruments and parts it names, as it names them, with the words that show them.
    pub asks: Vec<(String, Vec<String>)>,
    /// The length it asks for, in seconds, and as it says it.
    pub seconds: Option<(f64, String)>,
    /// The length it asks for, in bars.
    pub bars: Option<i64>,
    pub no_drums: bool,
    pub no_bass: bool,
}

fn word_at(text: &str, at: usize, len: usize) -> bool {
    let b = text.as_bytes();
    let before = at == 0 || !b[at - 1].is_ascii_alphanumeric();
    let mut end = at + len;
    // a plural
    if end < b.len() && b[end] == b's' {
        end += 1;
    }
    before && (end >= b.len() || !b[end].is_ascii_alphanumeric())
}

fn find_word(text: &str, word: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = text[from..].find(word) {
        let at = from + i;
        if word_at(text, at, word.len()) {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

impl Brief {
    pub fn parse(text: &str) -> Brief {
        let low = text.to_lowercase();
        let mut b = Brief { text: text.trim().to_string(), ..Brief::default() };
        let without = |what: &str| ["no ", "without ", "no-"].iter().any(|n| low.contains(&format!("{n}{what}")));
        b.no_drums = without("drum") || without("percussion") || without("beat") || low.contains("beatless") || low.contains("drumless");
        b.no_bass = without("bass");
        let solo = find_word(&low, "solo").is_some() || low.contains("unaccompanied");
        if solo || find_word(&low, "drone").is_some() {
            b.no_drums = true;
            b.no_bass = true;
        }
        // the longest names first, each place in the text once
        let mut taken: Vec<(usize, usize)> = vec![];
        let mut order: Vec<&(&str, &[&str])> = ASKED.iter().collect();
        order.sort_by_key(|x| std::cmp::Reverse(x.0.len()));
        let mut found: Vec<(usize, String, Vec<String>)> = vec![];
        for (name, words) in order {
            let Some(at) = find_word(&low, name) else { continue };
            if taken.iter().any(|(a, z)| at < *z && *a < at + name.len()) {
                continue;
            }
            // "no drums" asks for none
            if ["no ", "without ", "no-"].iter().any(|n| low[..at].ends_with(n)) {
                continue;
            }
            taken.push((at, at + name.len()));
            found.push((at, name.to_string(), words.iter().map(|w| w.to_string()).collect()));
        }
        found.sort_by_key(|x| x.0);
        b.asks = found.into_iter().map(|x| (x.1, x.2)).collect();

        // a length: "2 minutes", "90 seconds", "2:30", "64 bars"
        let re = |p: &str| regex::Regex::new(p).unwrap();
        if let Some(m) = re(r"(\d+):([0-5]\d)\b").captures(&low) {
            let s = m[1].parse::<f64>().unwrap_or(0.0) * 60.0 + m[2].parse::<f64>().unwrap_or(0.0);
            b.seconds = Some((s, m[0].to_string()));
        } else if let Some(m) = re(r"(\d+(?:\.\d+)?)[ -]?(minutes?|mins?)\b").captures(&low) {
            b.seconds = Some((m[1].parse::<f64>().unwrap_or(0.0) * 60.0, m[0].to_string()));
        } else if let Some(m) = re(r"(\d+)[ -]?(seconds?|secs?)\b").captures(&low) {
            b.seconds = Some((m[1].parse::<f64>().unwrap_or(0.0), m[0].to_string()));
        }
        if let Some(m) = re(r"(\d+)[ -]?bars?\b").captures(&low) {
            b.bars = m[1].parse().ok().filter(|n| *n >= 4);
        }
        b.seconds = b.seconds.filter(|s| s.0 >= 5.0);
        b
    }

    /// The first message kept for the song, if there is one.
    pub fn load(logs: &Path) -> Option<Brief> {
        let text = std::fs::read_to_string(logs.join(BRIEF_FILE)).ok()?;
        (!text.trim().is_empty()).then(|| Brief::parse(&text))
    }

    /// Keeps `text` as the song's first message. The caller says when a message is the first:
    /// the app keeps the message of a turn that starts on a song with no clips.
    pub fn store(logs: &Path, text: &str) -> Result<(), String> {
        let f = logs.join(BRIEF_FILE);
        if text.trim().is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(logs).map_err(|e| format!("{}: {e}", logs.display()))?;
        std::fs::write(&f, text.trim()).map_err(|e| format!("{}: {e}", f.display()))
    }
}

/// The text a track shows an instrument by: its name, group, job, instrument, preset and samples.
fn track_text(song: &Song, name: &str) -> String {
    let Some(t) = song.tracks.iter().find(|t| t.name == name) else { return String::new() };
    let mut bits = vec![t.name.clone(), t.group.clone(), t.job.clone()];
    if let Some(p) = song.instrument(name) {
        bits.extend([p.key.clone(), p.name.clone(), p.preset.clone(), p.id.clone()]);
        bits.extend(p.samples.iter().cloned());
    }
    if !t.arp.is_empty() {
        bits.push("arp".to_string());
    }
    let samples: BTreeSet<&str> = song.clips.iter().filter(|c| c.track == name && !c.sample.is_empty()).map(|c| c.sample.as_str()).collect();
    bits.extend(samples.into_iter().map(str::to_string));
    bits.join(" ").to_lowercase().replace('_', " ")
}

/// What `done` says about the first message: a line per thing the song lacks, and one line that
/// lists what was found, for a `done` that goes through. `summary` is the `done` summary: a
/// missing instrument it names is the agent telling the user, and doesn't stop `done`.
pub fn asked(song: &Song, brief: &Brief, summary: &str) -> (Vec<Finding>, String) {
    let mut out = vec![];
    let plays = crate::render_check::playing(song);
    let ids = crate::commands::repeats::bar_ids(song);
    let total = song.info.bars.max(0);
    let sounding = ids.as_ref().map(|(_, what, _)| (1..=total).filter(|b| what.iter().any(|t| t[*b as usize - 1] != 0)).count()).unwrap_or(0);
    let summary = summary.to_lowercase();
    let mut found = vec![];
    for (name, words) in &brief.asks {
        let on: Vec<&str> = plays.iter().copied().filter(|t| {
            let text = track_text(song, t);
            words.iter().any(|w| if w.len() <= 3 { text.split(|c: char| !c.is_alphanumeric()).any(|x| x == w) } else { text.contains(w.as_str()) })
        }).collect();
        if on.is_empty() {
            if find_word(&summary, name).is_none() {
                out.push(Finding::new(
                    "asked for",
                    Tier::Must,
                    45.0,
                    format!("the user asked for {name} (\"{}\") and no track plays one: add it (instruments {name} lists the sounds), or name the track or its job so it shows; if it can't be done, say so with the word \"{name}\" in the done summary", brief.text),
                ));
            } else {
                found.push(format!("{name}: no track or sound has that name; the summary mentions it"));
            }
            continue;
        }
        // the bars any of its tracks plays in
        let bars: Vec<i64> = match &ids {
            Some((tracks, what, _)) => (1..=total).filter(|b| tracks.iter().enumerate().any(|(i, t)| on.contains(&t.as_str()) && what[i][*b as usize - 1] != 0)).collect(),
            None => vec![],
        };
        found.push(format!("{name}: {} in {} of {sounding} bars", on.join(", "), bars.len()));
        if sounding >= 8 && !bars.is_empty() && bars.len() * ASKED_SHARE.1 < sounding * ASKED_SHARE.0 {
            out.push(Finding::new(
                "asked for",
                Tier::Once,
                7.0,
                format!(
                    "the user asked for {name} and {} plays in only {} of the song's {sounding} sounding bars ({}); let it play in more of the song: new clips in the sections it misses",
                    on.join(", "),
                    bars.len(),
                    bars_text(bars[0], *bars.last().unwrap())
                ),
            ));
        }
    }
    let have = song.length_s();
    let bar_s = if total > 0 { have / total as f64 } else { 0.0 };
    let mut length = |want_s: f64, said: &str| {
        if bar_s > 0.0 && (have - want_s).abs() > LENGTH_OFF * want_s {
            let need = (want_s / bar_s).round().max(1.0) as i64;
            let how = if need > total { format!("song bars={need}, then write the new bars") } else { format!("song bars={need}, or time delete the bars that go") };
            out.push(Finding::new("asked for", Tier::Must, 44.0, format!("the user asked for {said} and the song is {total} bars, {have:.0} s; {want_s:.0} s is {need} bars at this tempo: {how}")));
        } else {
            found.push(format!("{said}: the song is {have:.0} s"));
        }
    };
    if let Some(n) = brief.bars {
        length(n as f64 * bar_s, &format!("{n} bars"));
    } else if let Some((s, said)) = &brief.seconds {
        length(*s, said);
    }
    let line = format!(
        "the user's first message: \"{}\"; found: {}; the rest of it (the feel, the sound, anything not listed) isn't checked: read it again and say in your reply what the song leaves out",
        brief.text,
        if found.is_empty() { "nothing it names that can be checked".to_string() } else { found.join("; ") }
    );
    (out, line)
}

/// What never stops `done`: a long song with nothing automated, and instruments left as loaded.
pub fn notes(song: &Song) -> Vec<Finding> {
    let mut out = vec![];
    let plays = crate::render_check::playing(song);
    let sounding: BTreeSet<i64> = song.clips.iter().filter(|c| !c.mute).flat_map(|c| c.bars[0]..=c.bars[1]).collect();
    let held: Vec<&str> = song.tracks.iter().filter(|t| plays.contains(t.name.as_str()) && !t.instrument.is_empty() && !is_drum(song, &t.name)).map(|t| t.name.as_str()).collect();
    if sounding.len() >= SHORT_SONG_BARS && song.automation.is_empty() && song.automation_clips.is_empty() {
        let (a, b) = (*sounding.first().unwrap(), *sounding.last().unwrap());
        let example = match held.first() {
            Some(t) => format!("automate {t} volume {a}:-9 {}:0 fades it in; fx {t} show instrument lists the controls automate can move", (a + 7).min(b)),
            None => "topic automation shows how".to_string(),
        };
        out.push(Finding::new("nothing moves", Tier::Note, 3.0, format!("no automation in {} bars: every sound stays as it starts; a filter that opens into a section or a volume ramp on a build makes it move ({example})", sounding.len())));
    }
    let untouched: Vec<&str> = held.iter().copied().filter(|t| song.instrument(t).is_some_and(|p| p.params.is_empty() && p.state.is_empty())).collect();
    if untouched.len() >= 2 && untouched.len() == held.len() {
        out.push(Finding::new(
            "sounds as loaded",
            Tier::Note,
            2.0,
            format!("{} play their instrument as it loads, no control changed; fx {} show instrument lists what can be set (attack, release, filter, tone) to fit the sound to the song", untouched.join(", "), untouched[0]),
        ));
    }
    out
}

/// `drums on top`: the most the drum tracks may measure over all the pitched tracks together, in
/// the bars both play, when the genre file sets no `drums_over_pitched_max_db`. Drum-led styles
/// put the kick and snare on top, so only drums that bury the rest get a line.
pub const DRUMS_OVER: f64 = 9.0;
/// The same for a song whose pitched tracks are mostly orchestral instruments: percussion
/// supports the orchestra and does not measure over it.
pub const DRUMS_OVER_ORCHESTRA: f64 = 0.0;
/// The line is written from this many bars in which drums and pitched tracks both play.
const DRUMS_OVER_BARS: usize = 8;
/// The families of recorded instruments that make an orchestra.
const ORCHESTRA: [&str; 5] = ["strings", "brass", "woodwind", "choir", "reed"];

/// Half or more of the pitched tracks that play, and at least three, load a recorded instrument
/// of an orchestral family.
fn mostly_orchestral(song: &Song) -> bool {
    let plays = crate::render_check::playing(song);
    let lib = crate::instfile::library();
    let pitched: Vec<&str> = plays.iter().copied().filter(|n| song.tracks.iter().any(|t| t.name == *n && t.kind == "track") && !is_drum(song, n)).collect();
    let orch = pitched.iter().filter(|n| song.instrument(n).and_then(|p| lib.of_plugin(&p.id)).is_some_and(|d| ORCHESTRA.contains(&d.family.as_str()))).count();
    orch >= 3 && orch * 2 >= pitched.len()
}

/// The drum tracks measured against all the pitched tracks together, over the bars both play.
/// `limit`: `Checks::drums_over_max_db`, else by what the song's tracks load.
pub fn drums_on_top(song: &Song, c: &Checks, heard: &Heard) -> Option<Finding> {
    let limit = c.drums_over_max_db.unwrap_or_else(|| if mostly_orchestral(song) { DRUMS_OVER_ORCHESTRA } else { DRUMS_OVER });
    drums_on_top_at(song, heard, limit, c.drums_over_max_db.is_some().then_some(c.genre.as_str()))
}

/// The drum tracks and the pitched tracks of a render, bar by bar.
struct DrumBars {
    /// The energy of all the drum tracks and of all the pitched tracks in each bar.
    drum: Vec<f64>,
    pitched: Vec<f64>,
    /// Each drum track with its energy over the render, and each pitched track with its energy
    /// over the bars both play, the loudest first.
    drum_tracks: Vec<(String, f64)>,
    pitched_tracks: Vec<(String, f64)>,
    /// The bars, counted from 0, in which drums and pitched tracks are both heard.
    both: Vec<usize>,
}

/// None with fewer than `DRUMS_OVER_BARS` bars in which both play.
fn drum_bars(song: &Song, heard: &Heard) -> Option<DrumBars> {
    let n = heard.bars.len();
    let (mut drum, mut pitched) = (vec![0f64; n], vec![0f64; n]);
    let stems: Vec<(&song_sound::StemHeard, bool)> = heard.stems.iter().filter(|st| st.bars.len() == n && song.tracks.iter().any(|t| t.name == st.name && t.kind == "track")).map(|st| (st, is_drum(song, &st.name))).collect();
    for (st, is) in &stems {
        let into = if *is { &mut drum } else { &mut pitched };
        for (i, e) in st.bars.iter().enumerate() {
            into[i] += e;
        }
    }
    // a bar counts when both are heard in it: over a thousandth of the loudest bar of each
    let floor = |v: &[f64]| v.iter().cloned().fold(0.0, f64::max) / 1000.0;
    let (fd, fp) = (floor(&drum), floor(&pitched));
    let both: Vec<usize> = (0..n).filter(|i| drum[*i] > fd && pitched[*i] > fp && fd > 0.0 && fp > 0.0).collect();
    if both.len() < DRUMS_OVER_BARS {
        return None;
    }
    let mut drum_tracks: Vec<(String, f64)> = stems.iter().filter(|x| x.1).map(|(st, _)| (st.name.clone(), st.bars.iter().sum())).collect();
    let mut pitched_tracks: Vec<(String, f64)> = stems.iter().filter(|x| !x.1).map(|(st, _)| (st.name.clone(), both.iter().map(|i| st.bars[*i]).sum())).collect();
    drum_tracks.sort_by(|a, b| b.1.total_cmp(&a.1));
    pitched_tracks.sort_by(|a, b| b.1.total_cmp(&a.1));
    Some(DrumBars { drum, pitched, drum_tracks, pitched_tracks, both })
}

fn drums_on_top_at(song: &Song, heard: &Heard, limit: f64, genre: Option<&str>) -> Option<Finding> {
    let DrumBars { drum, pitched, drum_tracks, both, .. } = drum_bars(song, heard)?;
    let (d, p): (f64, f64) = (both.iter().map(|i| drum[*i]).sum(), both.iter().map(|i| pitched[*i]).sum());
    let over = 10.0 * (d / p).log10();
    if over <= limit + 0.5 {
        return None;
    }
    let names: Vec<&str> = drum_tracks.iter().map(|x| x.0.as_str()).collect();
    let facts = track_facts(song);
    let by = -(over - limit).ceil();
    // one fader when the drum tracks share a group, else the loudest of them
    let group = song.tracks.iter().find(|t| t.name == names[0]).map(|t| t.group.clone()).filter(|g| !g.is_empty() && names.iter().all(|n| song.tracks.iter().any(|t| t.name == *n && t.group == *g)) && song.tracks.iter().any(|t| t.name == *g));
    let change = song_sound::vol_change(&facts, group.as_deref().unwrap_or(names[0]), by);
    let (a, b) = (heard.first + both[0] as i64, heard.first + both[both.len() - 1] as i64);
    let why = match genre {
        Some(g) => format!("the {g} genre file allows {limit:.0} dB"),
        None if limit <= DRUMS_OVER_ORCHESTRA => "most of this song's pitched tracks are orchestral instruments, and in an orchestra the percussion sits under the strings and brass".to_string(),
        None => format!("more than {limit:.0} dB leaves the music as a backing for its own drums"),
    };
    Some(Finding::new(
        "drums on top",
        Tier::Once,
        9.5,
        format!(
            "{} measure{} {over:.1} dB over all the pitched tracks together in the {} bars both play ({}); {why}. Turn the drums down, {change}; don't raise every other track to meet them and don't boost the drums' low end with eq. If the pitched parts are thin where the drums play, that is the arrangement (topic orchestration)",
            names.iter().take(4).cloned().collect::<Vec<_>>().join(", "),
            if names.len() == 1 { "s" } else { "" },
            both.len(),
            bars_text(a, b),
        ),
    ))
}

/// `drums too quiet`: the most the drum tracks may measure under all the pitched tracks together
/// in the usual bar both play (the median of the bars), when the genre file sets no
/// `drums_under_pitched_max_db`. Set from the songs a listening model reviewed twice: 7.1 and
/// 7.2 dB under where both reviews heard the kick and snare behind the synths, 5.3 dB or less
/// where neither did (two songs against six: a narrow base). A song of mostly orchestral instruments is not judged.
pub const DRUMS_UNDER: f64 = 6.0;

/// The drum tracks measured against all the pitched tracks together in the usual bar both play.
pub fn drums_too_quiet(song: &Song, c: &Checks, heard: &Heard) -> Option<Finding> {
    let limit = match c.drums_under_max_db {
        Some(l) => l,
        None if mostly_orchestral(song) => return None,
        None => DRUMS_UNDER,
    };
    drums_too_quiet_at(song, heard, limit, c.drums_under_max_db.is_some().then_some(c.genre.as_str()))
}

fn drums_too_quiet_at(song: &Song, heard: &Heard, limit: f64, genre: Option<&str>) -> Option<Finding> {
    let DrumBars { drum, pitched, drum_tracks, pitched_tracks, both } = drum_bars(song, heard)?;
    let mut by_bar: Vec<f64> = both.iter().map(|i| 10.0 * (drum[*i] / pitched[*i]).log10()).collect();
    let under_bars = by_bar.iter().filter(|x| **x < -limit).count();
    by_bar.sort_by(|a, b| a.total_cmp(b));
    let m = by_bar.len();
    let under = -(by_bar[(m - 1) / 2] + by_bar[m / 2]) / 2.0;
    if under <= limit + 0.5 {
        return None;
    }
    let names: Vec<String> = drum_tracks.iter().map(|x| x.0.clone()).collect();
    let over = &pitched_tracks.first()?.0;
    let duck = match names.iter().find(|n| n.to_lowercase().contains("kick")) {
        Some(k) => format!(", or duck it on every kick: sidechain {over} from {k} depth=6dB"),
        None => String::new(),
    };
    let change = song_sound::vol_change(&track_facts(song), over, -(under - limit).ceil());
    let (a, b) = (heard.first + both[0] as i64, heard.first + both[both.len() - 1] as i64);
    let why = match genre {
        Some(g) => format!("the {g} genre file allows {limit:.0} dB"),
        None => format!("more than {limit:.0} dB under and the drums are heard behind the music, with no punch"),
    };
    Some(Finding::new(
        "drums too quiet",
        Tier::Once,
        9.0,
        format!(
            "{} measure{} {under:.1} dB under all the pitched tracks together in the usual bar both play ({under_bars} of {m} bars more than {limit:.0} dB under, {}); {why}. {over} is the loudest track over them: turn it down, {change}{duck}. Don't make up for it with eq or a limiter on the drums",
            list_and(&names),
            if names.len() == 1 { "s" } else { "" },
            bars_text(a, b),
        ),
    ))
}

/// `repeating drums`: the most bars in a row in which the drum tracks together may play the same
/// 1 or 2 bars over again, when the genre file sets no `drum_loop_bars_max`. A fill or a change
/// every 8 bars keeps the longest stretch at 8.
pub const DRUM_LOOP_BARS: i64 = 8;
/// A drum track is read when it strikes in at least this many bars: a crash, a riser or an impact
/// that plays a few times is not the groove.
const DRUM_TRACK_BARS: usize = 8;
/// Loop lengths the drums are checked for, in bars. A pattern of 4 bars or more has a last bar
/// of its own.
const DRUM_LOOPS: [i64; 2] = [1, 2];

/// The longest stretch of bars in which the drum tracks together play the same 1 or 2 bars over
/// again, when it is longer than `Checks::drum_loop_bars_max`: the tracks, the first and last
/// bar and the loop's length. A track that comes in or leaves, and a hit moved, added or left
/// out, all end a stretch; a velocity alone does not.
pub fn drum_loop(song: &Song, c: &Checks) -> Option<(Vec<String>, i64, i64, i64)> {
    if c.drum_loop_bars_max <= 0 {
        return None;
    }
    let (tracks, what, held) = crate::commands::repeats::bar_ids(song)?;
    let total = song.info.bars.max(0);
    let struck = |t: usize, b: i64| what[t][b as usize - 1] != 0 && !held[t][b as usize - 1];
    let drums: Vec<usize> = (0..tracks.len()).filter(|t| is_drum(song, &tracks[*t]) && (1..=total).filter(|b| struck(*t, *b)).count() >= DRUM_TRACK_BARS).collect();
    let mut best: Option<(i64, i64, i64)> = None;
    for p in DRUM_LOOPS {
        let same = |b: i64| b > p && drums.iter().any(|t| struck(*t, b)) && drums.iter().all(|t| what[*t][b as usize - 1] == what[*t][(b - p) as usize - 1]);
        let mut b = 1;
        while b <= total {
            if !same(b) {
                b += 1;
                continue;
            }
            let a = b;
            while b <= total && same(b) {
                b += 1;
            }
            let (first, last) = (a - p, b - 1);
            if best.is_none_or(|x| last - first > x.1 - x.0) {
                best = Some((first, last, p));
            }
        }
    }
    let (a, b, p) = best.filter(|x| x.1 - x.0 + 1 > c.drum_loop_bars_max)?;
    let on: Vec<String> = drums.iter().filter(|t| (a..=b).any(|x| struck(**t, x))).map(|t| tracks[*t].clone()).collect();
    Some((on, a, b, p))
}

/// The line for `drum_loop`. `range`: only when the stretch reaches into these bars.
pub fn repeating_drums(song: &Song, c: &Checks, range: Option<(i64, i64)>) -> Option<Finding> {
    let (on, a, b, p) = drum_loop(song, c)?;
    if range.is_some_and(|(x, y)| a > y || b < x) {
        return None;
    }
    let len = b - a + 1;
    // the last bar of each 8 bars, as the song counts them
    let ends: Vec<i64> = (a + 1..=b).filter(|x| x % 8 == 0).collect();
    let fills = match ends.len() {
        0 => format!("bar {b}"),
        1 => format!("bar {}", ends[0]),
        n if n <= 4 => format!("bars {} and {}", ends[..n - 1].iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "), ends[n - 1]),
        _ => format!("bars {}, {}, {} and every 8th bar to {}", ends[0], ends[1], ends[2], ends[ends.len() - 1]),
    };
    let fill = ends.first().copied().unwrap_or(b);
    // the fill goes on the snare or the clap when there is one
    let t = on.iter().find(|n| ["snare", "clap", "tom"].iter().any(|w| n.to_lowercase().contains(w))).or(on.first())?;
    Some(Finding::new(
        "repeating drums",
        Tier::Once,
        8.0 + (len - c.drum_loop_bars_max) as f64 / 8.0,
        format!(
            "{} play{} the same {} for {len} bars ({}) with no fill and no change; a drummer marks the end of every 4 or 8 bars. Write a fill in {fills}: a snare run, toms going down, or the kick left out (clip split {t} {fill}, then clip set {t} {fill} notes=\"...\"; for a named pattern: pattern clone <groove> fill, pattern row fill ..., pattern place fill {fill}). Change the groove between sections too: an open hat, ghost notes, the hat at half or twice the rate (topic writing, \"Drums\")",
            list_and(&on),
            if on.len() == 1 { "s" } else { "" },
            if p == 1 { "bar".to_string() } else { format!("{p} bars") },
            bars_text(a, b),
        ),
    ))
}

/// `kick, clap and hat`; at most four names, then `and N more`.
fn list_and(names: &[String]) -> String {
    let mut shown: Vec<String> = names.iter().take(4).cloned().collect();
    if names.len() > 4 {
        return format!("{} and {} more", shown.join(", "), names.len() - 4);
    }
    match shown.len() {
        0 | 1 => shown.join(""),
        _ => {
            let last = shown.pop().unwrap();
            format!("{} and {last}", shown.join(", "))
        }
    }
}

/// What the written notes show without a render: bars that only repeat, the lines of
/// `performance`, and drums that only loop.
pub fn unheard_findings(song: &Song, c: &Checks) -> Vec<Finding> {
    let mut out = repetition(song, c, None);
    out.extend(crate::performance::findings(song, None));
    out.extend(crate::harmony::findings(song, None));
    out.extend(repeating_drums(song, c, None));
    out
}

/// How to get past lines that stop `done` once.
pub const ONCE_HOW: &str = "do what each line says, then done (each kind of line stops done once; a done with no change to the song since is refused again)";

/// What `done` prints when it refuses: the lines that have to be fixed, then the ones that stop
/// it once, the worst first, at most `SHOWN` of them, and where the rest are.
pub fn refusal(must: &[String], once: &[String]) -> String {
    let mut lines = vec![];
    let total = must.len() + once.len();
    let head = if must.is_empty() {
        format!("not done yet; {ONCE_HOW}:")
    } else {
        format!("not done: {} thing{} to fix first, the worst first; done goes through when {} gone:", must.len(), if must.len() == 1 { "" } else { "s" }, if must.len() == 1 { "it is" } else { "they are" })
    };
    lines.push(head);
    let mut left = SHOWN;
    for (i, l) in must.iter().take(left).enumerate() {
        lines.push(format!("{}. {l}", i + 1));
    }
    left -= must.len().min(left);
    if !must.is_empty() && !once.is_empty() && left > 0 {
        lines.push(format!("fix these too; {ONCE_HOW}:"));
    }
    for l in once.iter().take(left) {
        lines.push(format!("- {l}"));
    }
    let shown = must.len().min(SHOWN) + once.len().min(left);
    if shown < total {
        lines.push(format!("and {} more: levels lists what the render shows, repeats all the repeated bars", total - shown));
    }
    lines.join("\n")
}

/// Lines that can be right to leave as they are (notes outside the key or a rub that are meant): a second
/// `done` goes past them with no change to the song.
pub const KEEP_IF_MEANT: [&str; 5] = [crate::harmony::SAME_CHORDS, "notes outside the key", crate::harmony::CLASHING, crate::harmony::MUDDY, crate::harmony::GROOVES];

/// What `done` prints when it stopped for these lines before and the song has not changed since.
pub fn unchanged_refusal(once: &[String]) -> String {
    let mut lines = vec!["not done: the song has not changed since done stopped for these; do what each line says, then done:".to_string()];
    lines.extend(once.iter().take(SHOWN).map(|l| format!("- {l}")));
    if once.len() > SHOWN {
        lines.push(format!("and {} more: levels lists what the render shows, repeats all the repeated bars", once.len() - SHOWN));
    }
    lines.join("\n")
}

/// What a render of the song shows, whole or part: the spectrum and the width are judged only
/// on a render of the whole song.
pub fn heard_findings(song: &Song, c: &Checks, mut heard: Heard) -> Vec<Finding> {
    heard.whole = heard.first == 1 && heard.bars.len() as i64 == song.info.bars;
    let mut out = song_sound::findings(&heard, &parts(song), &track_facts(song), &c.limits);
    out.extend(drums_on_top(song, c, &heard));
    out.extend(drums_too_quiet(song, c, &heard));
    // the written notes of the bars this render plays
    let range = (!heard.whole && heard.first > 0 && !heard.bars.is_empty()).then(|| (heard.first, heard.first + heard.bars.len() as i64 - 1));
    if heard.whole || range.is_some() {
        out.extend(crate::performance::findings(song, range));
        out.extend(crate::harmony::findings(song, range));
        out.extend(repeating_drums(song, c, range));
    }
    song_sound::sort(&mut out);
    out
}

/// The lines `levels` prints for a render file after the mix lines, the worst first.
pub fn levels_lines(song: &Song, built_in: &Path, mix: &Path, stems: Option<&Path>, bars: Option<&engine::mix_check::Bars>) -> Vec<String> {
    let c = Checks::for_song(song, built_in, None);
    let plain: HashSet<String> = song.tracks.iter().filter(|t| t.kind == "track").map(|t| t.name.clone()).collect();
    match song_sound::listen(mix, stems, bars, &crate::render_check::stated_jobs(song), &plain) {
        Ok(h) => heard_findings(song, &c, h).into_iter().map(|f| f.line).collect(),
        Err(_) => vec![],
    }
}

/// The findings of the last whole-song render and of the song itself, the worst first.
pub fn song_findings(song: &Song, c: &Checks, heard: &Heard, brief: Option<&Brief>) -> Vec<Finding> {
    let mut out = song_sound::findings(heard, &parts(song), &track_facts(song), &c.limits);
    out.extend(repetition(song, c, Some(heard)));
    out.extend(crate::performance::findings(song, None));
    out.extend(crate::harmony::findings(song, None));
    out.extend(repeating_drums(song, c, None));
    out.extend(drums_on_top(song, c, heard));
    out.extend(drums_too_quiet(song, c, heard));
    out.extend(roles(song, c, Some(heard), brief));
    out.extend(notes(song));
    song_sound::sort(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(text: &str) -> Song {
        Song::loads(text, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    /// A song of `bars` bars: each `(track, extra track lines, clips)`; a clip is `(first, last, notes)`.
    fn build(bars: i64, genre: &str, tracks: &[(&str, &str, Vec<(i64, i64, String)>)]) -> Song {
        build_with("", bars, genre, tracks)
    }

    /// `build`, with `head` (plugin tables) in the file.
    fn build_with(head: &str, bars: i64, genre: &str, tracks: &[(&str, &str, Vec<(i64, i64, String)>)]) -> Song {
        let mut t = format!("[song]\nname = \"s\"\ngenre = \"{genre}\"\nbpm = 120.0\nkey = \"C major\"\nbars = {bars}\n\n[samples.tone]\nfrom = \"tone.wav\"\n\n{head}");
        for (name, extra, _) in tracks {
            t.push_str(&format!("[[tracks]]\nname = \"{name}\"\n{extra}\n\n"));
        }
        for (name, extra, clips) in tracks {
            let sample = if extra.contains("instrument") { "" } else { "tone" };
            for (a, b, notes) in clips {
                t.push_str(&format!("[[clips]]\ntrack = \"{name}\"\nbars = [{a}, {b}]\nsample = \"{sample}\"\nnotes = \"{notes}\"\n\n"));
            }
        }
        song(&t)
    }

    /// `n` clips of 4 bars from bar `from`, all with the same notes.
    fn looped(from: i64, n: i64, notes: &str) -> Vec<(i64, i64, String)> {
        (0..n).map(|k| (from + 4 * k, from + 4 * k + 3, notes.to_string())).collect()
    }

    const A: &str = "1 . . . 3 . . . 5 . . . 3 . . . | 4 . . . 6 . . . 1 . . . 6 . . . | 5 . . . 7 . . . 2 . . . 7 . . . | 1 . . . . . . . . . . . . . . .";
    const B: &str = "1 . 1 . 1 . 1 . 1 . 1 . 1 . 1 . | 4 . 4 . 4 . 4 . 4 . 4 . 4 . 4 . | 5 . 5 . 5 . 5 . 5 . 5 . 5 . 5 . | 1 . 1 . 1 . 1 . 1 . 1 . 1 . 1 .";

    fn kinds(f: &[Finding]) -> Vec<&'static str> {
        f.iter().map(|x| x.kind).collect()
    }

    #[test]
    fn a_four_bar_clip_copied_through_the_song_only_repeats() {
        let s = build(48, "", &[("pad", "", looped(1, 12, A)), ("bass", "", looped(1, 12, B)), ("lead", "", looped(9, 10, A))]);
        let f = repetition(&s, &Checks::default(), None);
        assert_eq!(kinds(&f), ["only repeats", "part never changes"], "{f:#?}");
        assert_eq!(f[0].tier, Tier::Must);
        assert!(f[0].line.ends_with("over the whole song only 8 of 48 sounding bars are new, and at least 20% have to be"), "{}", f[0].line);
        let l = &f[0].line;
        assert!(l.starts_with("only repeats: bars 9-48: for 40 bars every track plays the same 4 bars over again (pad, bass, lead); change something at least every 16 bars: "), "{l}");
        assert!(l.contains("clip split pad ") && l.contains("clip remove bass ") && l.contains("automate pad volume 9:-6 48:0"), "{l}");
        // the musical fixes come first; the ramp is for a build or a fade
        assert!(l.find("clip split pad ").unwrap() < l.find("automate ").unwrap() && l.contains("in a build or a fade"), "{l}");
    }

    #[test]
    fn a_loop_that_gains_a_track_or_a_new_ending_every_16_bars_passes() {
        // 64 bars of a 4-bar loop: a track comes in every 16 bars. Nothing stops for good, and
        // the parts that are one loop all the way stop done once
        let s = build(64, "", &[("pad", "", looped(1, 16, A)), ("bass", "", looped(17, 12, B)), ("lead", "", looped(33, 8, A)), ("keys", "", looped(49, 4, B))]);
        let f = repetition(&s, &Checks::default(), None);
        assert_eq!(f.iter().map(|x| (x.kind, x.tier)).collect::<Vec<_>>(), [("part never changes", Tier::Once)], "{f:#?}");
        assert!(f[0].line.starts_with("part never changes: pad plays the same 4 bars 16 times over (bars 1-64), bass plays the same 3 bars 16 times over (bars 17-64), lead plays the same 4 bars 8 times over (bars 33-64); write each a second version for the later sections (clip split pad 33, then clip set pad 33 notes=\"...\")"), "{}", f[0].line);
        // a genre whose file says loops stay
        assert_eq!(kinds(&repetition(&s, &Checks::of("loops", "[checks]\nloop_bars_max = 0\n"), None)), Vec::<&str>::new());
        // 48 bars: a second version in the middle 16 and a new ending every 16 bars
        let part = |one: &str, two: &str| {
            let mut clips = looped(1, 12, one);
            for k in 4..8 {
                clips[k].2 = two.to_string();
            }
            for k in [3usize, 7, 11] {
                let cut = clips[k].2.rfind('|').unwrap();
                clips[k].2 = format!("{}| {} . . . 5 . . . 3 . . . . . . .", &clips[k].2[..cut], k % 5 + 2);
            }
            clips
        };
        let s = build(48, "", &[("pad", "", part(A, B)), ("bass", "", part(B, A))]);
        assert_eq!(kinds(&repetition(&s, &Checks::default(), None)), Vec::<&str>::new());
    }

    #[test]
    fn a_genre_file_can_allow_a_long_loop_and_a_short_song_is_not_judged() {
        let s = build(48, "", &[("pad", "", looped(1, 12, A)), ("bass", "", looped(1, 12, B))]);
        assert_eq!(kinds(&repetition(&s, &Checks::default(), None)), ["only repeats", "part never changes"]);
        let c = Checks::of("drone", "[checks]\nloop_bars_max = 0\nnew_bars_min_percent = 0\n");
        assert_eq!(kinds(&repetition(&s, &c, None)), Vec::<&str>::new());
        // a 16-bar sketch
        let s = build(16, "", &[("pad", "", looped(1, 4, A))]);
        assert_eq!(kinds(&repetition(&s, &Checks::default(), None)), Vec::<&str>::new());
    }

    #[test]
    fn one_long_clip_that_holds_a_drone_is_not_a_loop() {
        // an ambient drone: one note held for 48 bars in one clip per track, and a slow melody
        let hold = (0..48).map(|b| if b == 0 { "1 - - - - - - - - - - - - - - -" } else { "- - - - - - - - - - - - - - - -" }).collect::<Vec<_>>().join(" | ");
        let tune = (0..48).map(|b| format!("{} . . . . . . . {} . . . . . . .", b % 7 + 1, (b / 7) % 7 + 1)).collect::<Vec<_>>().join(" | ");
        let s = build(48, "", &[("drone", "", vec![(1, 48, hold.clone())]), ("bells", "", vec![(1, 48, tune)])]);
        assert_eq!(kinds(&repetition(&s, &Checks::default(), None)), Vec::<&str>::new());
        // the drone alone: nothing is struck again, so nothing repeats
        let s = build(48, "", &[("drone", "", vec![(1, 48, hold)])]);
        assert_eq!(kinds(&repetition(&s, &Checks::default(), None)), Vec::<&str>::new());
    }

    #[test]
    fn the_genre_file_gives_the_limits() {
        let text = "[measured]\nband_sub_percent = { min = 10.2, max = 26.7, median = 25.8 }\nband_low_percent = { min = 40.4, max = 56.9, median = 41.9 }\nband_mid_percent = { min = 12, max = 38.3, median = 18.3 }\nband_presence_percent = { min = 0.9, max = 10.8, median = 7 }\nband_air_percent = { min = 2.6, max = 4.6, median = 3.5 }\nstereo_correlation = { min = 0.85, max = 0.95, median = 0.92 }\n[drums]\nkit = [ { piece = \"kick\" }, { piece = \"clap\" } ]\n[bass]\na = 1\n";
        let c = Checks::of("deep_house", text);
        assert_eq!(c.limits.bands[1], (40.4, 56.9));
        assert!((c.limits.lows_max - 84.5).abs() < 1e-9 && (c.limits.highs_min - 3.5).abs() < 1e-9 && (c.limits.corr_max - 0.98).abs() < 1e-9, "{:?}", c.limits);
        assert_eq!(c.limits.source, "the deep_house reference tracks");
        assert!(c.drums && c.bass && c.kit == ["kick", "clap"]);
        // a genre with no measured tracks keeps the defaults; [checks] overrides
        let c = Checks::of("ambient", "[drums]\nnotes = \"none\"\n[bass]\na = 1\n[checks]\nbass = false\nsame_bars_max = 0\nmono = true\n");
        assert_eq!(c.limits.bands, Limits::default().bands);
        assert!(!c.drums && !c.bass && c.limits.same_bars_max == 0 && c.limits.corr_max == 1.0);
    }

    #[test]
    fn the_shipped_loop_genres_allow_longer_loops() {
        let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/music_research/genres");
        let read = |id: &str| Checks::of(id, &std::fs::read_to_string(d.join(format!("{id}.toml"))).unwrap());
        let (lofi, deep) = (read("lofi_hip_hop"), read("deep_house"));
        assert_eq!((lofi.loop_bars_max, lofi.new_bars_min), (32, 10.0));
        assert_eq!((deep.loop_bars_max, deep.new_bars_min), (32, Checks::default().new_bars_min));
        // the rest stays as the defaults and the rest of the file give it
        for c in [&lofi, &deep] {
            assert!(c.drums && c.bass && c.limits.same_bars_max == Limits::default().same_bars_max, "{}", c.genre);
        }
        // 32 bars of one loop, then a bass joins for 32 more: too long a loop under the defaults,
        // not in these genres
        let s = build(64, "", &[("pad", "", looped(1, 16, A)), ("bass", "", looped(33, 8, B))]);
        let long_loop = |c: &Checks| repetition(&s, c, None).iter().any(|f| f.line.contains("every track plays the same"));
        assert!(long_loop(&Checks::default()));
        assert!(!long_loop(&deep) && !long_loop(&lofi));
        // 8 of the 64 bars are new: too few for deep house's 20%, enough for lofi's 10%
        assert!(kinds(&repetition(&s, &deep, None)).contains(&"only repeats"));
        assert!(!kinds(&repetition(&s, &lofi, None)).contains(&"only repeats"));
    }

    #[test]
    fn a_genre_with_a_kit_needs_drums_and_a_bass_unless_the_user_asked_for_none() {
        let c = Checks { drums: true, bass: true, kit: vec!["kick".into(), "clap".into()], genre: "synthwave".into(), ..Checks::default() };
        let s = build(8, "synthwave", &[("pad", "", looped(1, 2, A)), ("lead", "", looped(1, 2, A))]);
        let f = roles(&s, &c, None, None);
        assert_eq!(kinds(&f), ["no drums", "no bass"], "{f:#?}");
        assert!(f[0].tier == Tier::Must && f[0].line.contains("synthwave genre file has a drum kit (kick, clap)"), "{}", f[0].line);
        // tracks that are named for the job, or say it
        let s = build(8, "synthwave", &[("pad", "job = \"bass\"", looped(1, 2, A)), ("kick", "", looped(1, 2, A))]);
        assert_eq!(kinds(&roles(&s, &c, None, None)), Vec::<&str>::new());
        // an orchestra's drums
        let s = build(8, "synthwave", &[("timp", "", looped(1, 2, A)), ("basses", "", looped(1, 2, A))]);
        assert_eq!(kinds(&roles(&s, &c, None, None)), Vec::<&str>::new());
        // a solo piano piece, and a genre without either
        let s = build(8, "synthwave", &[("piano", "", looped(1, 2, A))]);
        assert_eq!(kinds(&roles(&s, &c, None, Some(&Brief::parse("a solo piano piece")))), Vec::<&str>::new());
        assert_eq!(kinds(&roles(&s, &c, None, Some(&Brief::parse("ambient pads, no drums")))), ["no bass"]);
        assert_eq!(kinds(&roles(&s, &Checks::default(), None, None)), Vec::<&str>::new());
    }

    #[test]
    fn a_message_is_read_for_instruments_and_a_length() {
        let b = Brief::parse("cinematic orchestral build, strings brass choir and timpani, 2 minutes");
        assert_eq!(b.asks.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["strings", "brass", "choir", "timpani"]);
        assert_eq!(b.seconds, Some((120.0, "2 minutes".to_string())));
        let b = Brief::parse("make a 90s house track with a piano hook and an organ bass");
        assert_eq!(b.asks.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["piano", "organ", "bass"]);
        assert_eq!((b.seconds.clone(), b.bars), (None, None), "90s is not a length");
        let b = Brief::parse("lo-fi hip hop beat, nylon guitar, electric piano, dusty drums");
        assert_eq!(b.asks.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["guitar", "electric piano", "drums"]);
        let b = Brief::parse("synthwave, big analog pads and an arpeggio lead, 64 bars, no drums");
        assert_eq!(b.asks.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["pads", "arpeggio", "lead"]);
        assert!(b.no_drums && !b.no_bass && b.bars == Some(64));
        assert_eq!(Brief::parse("make the hats quieter").asks.len(), 1);
    }

    #[test]
    fn an_instrument_the_user_named_has_to_play_or_be_named_in_the_summary() {
        let b = Brief::parse("strings, choir and timpani, 2 minutes");
        // 60 bars at 120 BPM is 2 minutes; the choir sings 8 of them; no timpani
        let s = build(60, "", &[("violins", "", looped(1, 15, A)), ("choir", "", looped(49, 2, A))]);
        let (f, line) = asked(&s, &b, "built the piece");
        assert_eq!(f.iter().map(|x| (x.kind, x.tier)).collect::<Vec<_>>(), [("asked for", Tier::Once), ("asked for", Tier::Must)], "{f:#?}");
        assert!(f[0].line.contains("choir plays in only 8 of the song's 60 sounding bars (bars 49-56)"), "{}", f[0].line);
        assert!(f[1].line.contains("the user asked for timpani") && f[1].line.contains("instruments timpani"), "{}", f[1].line);
        assert!(line.contains("strings: violins in 60 of 60 bars") && line.contains("2 minutes: the song is 120 s"), "{line}");
        // the summary tells the user
        let (f, line) = asked(&s, &b, "no timpani: none of the instruments on this computer is one");
        assert_eq!(f.len(), 1, "{f:#?}");
        assert!(line.contains("timpani: no track or sound has that name; the summary mentions it"), "{line}");
    }

    #[test]
    fn a_song_far_from_the_length_asked_for_says_how_many_bars_it_needs() {
        let b = Brief::parse("strings, 2 minutes");
        let s = build(32, "", &[("strings", "", looped(1, 8, A))]);
        let (f, _) = asked(&s, &b, "done");
        assert_eq!(f.len(), 1, "{f:#?}");
        assert_eq!(f[0].line, "asked for: the user asked for 2 minutes and the song is 32 bars, 64 s; 120 s is 60 bars at this tempo: song bars=60, then write the new bars");
        assert_eq!(f[0].tier, Tier::Must);
    }

    #[test]
    fn a_long_song_with_nothing_automated_and_untouched_instruments_gets_notes() {
        let text = "[plugins.a]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Pad\"\n\n[plugins.b]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Saw lead\"\n\n";
        let s = build_with(text, 32, "", &[("pad", "instrument = \"a\"", looped(1, 8, A)), ("lead", "instrument = \"b\"", looped(1, 8, B))]);
        let f = notes(&s);
        assert_eq!(kinds(&f), ["nothing moves", "sounds as loaded"], "{f:#?}");
        assert!(f.iter().all(|x| x.tier == Tier::Note));
        assert!(f[1].line.contains("pad, lead play their instrument as it loads") && f[1].line.contains("fx pad show instrument"), "{}", f[1].line);
        // a short sketch gets no automation note
        let s = build(8, "", &[("pad", "", looped(1, 2, A))]);
        assert_eq!(kinds(&notes(&s)), Vec::<&str>::new());
    }

    /// A render of `n` bars from bar 1 with one stem a track, each at one energy in the bars it
    /// plays (`from` to `to`, 1-based).
    fn heard_with(n: usize, stems: &[(&str, f64, usize, usize)]) -> Heard {
        use engine::song_sound::{BarSound, StemHeard};
        Heard {
            first: 1,
            bars: vec![BarSound { e: 1.0, centroid: 1000.0 }; n],
            shares: [20.0; 5],
            corr: 0.3,
            width: 30.0,
            stems: stems
                .iter()
                .map(|(name, e, from, to)| StemHeard { name: name.to_string(), job: engine::stem_balance::Job::Held, bands: [1.0; 7], width: 30.0, bars: (1..=n).map(|b| if b >= *from && b <= *to { *e } else { 0.0 }).collect() })
                .collect(),
            whole: true,
        }
    }

    #[test]
    fn drums_far_over_the_pitched_tracks_get_a_line() {
        let hold = "1 . . . . . . . . . . . . . . . | . . . . . . . . 5 . . . . . . . | 4 . . . . . . . . . . . . . . . | . . . . . . . . 3 . . . . . . .";
        let s = build(16, "", &[("violins", "", looped(1, 4, hold)), ("horns", "", looped(1, 4, hold)), ("drums", "volume_db = -6.0", looped(1, 4, B)), ("taiko", "", looped(9, 2, B))]);
        // violins and horns at 1 each; the drums at 10, the taiko at 0.5 in half the bars: 164 over 32 is 7.1 dB
        let h = heard_with(16, &[("violins", 1.0, 1, 16), ("horns", 1.0, 1, 16), ("drums", 10.0, 1, 16), ("taiko", 0.5, 9, 16)]);
        // a drum-led style allows 9 dB
        assert!(drums_on_top(&s, &Checks::default(), &h).is_none());
        // a genre file that allows 3
        let c = Checks { drums_over_max_db: Some(3.0), genre: "cinematic_orchestral".into(), ..Checks::default() };
        let f = drums_on_top(&s, &c, &h).unwrap();
        assert_eq!((f.kind, f.tier), ("drums on top", Tier::Once));
        assert!(f.line.starts_with("drums on top: drums, taiko measure 7.1 dB over all the pitched tracks together in the 16 bars both play (bars 1-16); the cinematic_orchestral genre file allows 3 dB. Turn the drums down, track set drums vol=-11 (it is -6 now)"), "{}", f.line);
        // an orchestra's limit of 0, by what the tracks load
        let f = drums_on_top_at(&s, &h, DRUMS_OVER_ORCHESTRA, None).unwrap();
        assert!(f.line.contains("in an orchestra the percussion sits under the strings and brass") && f.line.contains("track set drums vol=-14"), "{}", f.line);
        // drums that bury everything stop a drum-led song too
        let loud = heard_with(16, &[("violins", 1.0, 1, 16), ("horns", 1.0, 1, 16), ("drums", 40.0, 1, 16)]);
        assert!(drums_on_top(&s, &Checks::default(), &loud).unwrap().line.contains("more than 9 dB leaves the music as a backing for its own drums"));
        // drums under the orchestra, drums alone, and fewer than 8 bars together
        let under = heard_with(16, &[("violins", 1.0, 1, 16), ("horns", 1.0, 1, 16), ("drums", 1.5, 1, 16)]);
        assert!(drums_on_top(&s, &c, &under).is_none());
        let alone = heard_with(16, &[("violins", 1.0, 9, 16), ("drums", 10.0, 1, 8)]);
        assert!(drums_on_top(&s, &c, &alone).is_none());
        let short = heard_with(16, &[("violins", 1.0, 1, 6), ("drums", 10.0, 1, 16)]);
        assert!(drums_on_top(&s, &c, &short).is_none());
        // the genre file's key is read
        assert_eq!(Checks::of("x", "[checks]\ndrums_over_pitched_max_db = 3\n").drums_over_max_db, Some(3.0));
        assert_eq!(Checks::of("x", "[checks]\nloop_bars_max = 32\n").drums_over_max_db, None);
        let shipped = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/music_research/genres/cinematic_orchestral.toml")).unwrap();
        assert_eq!(Checks::of("cinematic_orchestral", &shipped).drums_over_max_db, Some(3.0));
    }

    #[test]
    fn drums_far_under_the_pitched_tracks_in_the_usual_bar_get_a_line() {
        let hold = "1 . . . . . . . . . . . . . . . | . . . . . . . . 5 . . . . . . . | 4 . . . . . . . . . . . . . . . | . . . . . . . . 3 . . . . . . .";
        let s = build(16, "", &[("bass", "volume_db = -3.0", looped(1, 4, hold)), ("lead", "", looped(1, 4, hold)), ("kick", "", looped(1, 4, B)), ("snare", "", looped(1, 4, B))]);
        // bass at 8 and lead at 2; kick and snare at 1 each: 2 against 10 is 7.0 dB under
        let h = heard_with(16, &[("bass", 8.0, 1, 16), ("lead", 2.0, 1, 16), ("kick", 1.0, 1, 16), ("snare", 1.0, 1, 16)]);
        let f = drums_too_quiet(&s, &Checks::default(), &h).unwrap();
        assert_eq!((f.kind, f.tier), ("drums too quiet", Tier::Once));
        assert!(f.line.starts_with("drums too quiet: kick and snare measure 7.0 dB under all the pitched tracks together in the usual bar both play (16 of 16 bars more than 6 dB under, bars 1-16); more than 6 dB under and the drums are heard behind the music, with no punch. bass is the loudest track over them: turn it down, track set bass vol=-4 (it is -3 now), or duck it on every kick: sidechain bass from kick depth=6dB."), "{}", f.line);
        // 5 dB under passes, and stops a song whose genre file allows 3
        let near = heard_with(16, &[("bass", 8.0, 1, 16), ("lead", 2.0, 1, 16), ("kick", 1.6, 1, 16), ("snare", 1.6, 1, 16)]);
        assert!(drums_too_quiet(&s, &Checks::default(), &near).is_none());
        let c = Checks { drums_under_max_db: Some(3.0), genre: "dubstep".into(), ..Checks::default() };
        assert!(drums_too_quiet(&s, &c, &near).unwrap().line.contains("4.9 dB under") && drums_too_quiet(&s, &c, &near).unwrap().line.contains("the dubstep genre file allows 3 dB"));
        // a breakdown where only a hat ticks does not count against a groove that is loud enough:
        // the usual bar is judged
        let s2 = build(16, "", &[("bass", "", looped(1, 4, hold)), ("kick", "", looped(1, 4, B)), ("hat", "", looped(1, 4, B))]);
        let breakdown = heard_with(16, &[("bass", 10.0, 1, 16), ("hat", 0.1, 1, 16), ("kick", 5.0, 7, 16)]);
        assert!(drums_too_quiet(&s2, &Checks::default(), &breakdown).is_none());
        // no kick to duck under
        let s3 = build(16, "", &[("bass", "", looped(1, 4, hold)), ("timpani", "", looped(1, 4, B))]);
        let f = drums_too_quiet(&s3, &Checks::default(), &heard_with(16, &[("bass", 8.0, 1, 16), ("timpani", 1.0, 1, 16)])).unwrap();
        assert!(f.line.starts_with("drums too quiet: timpani measures 9.0 dB under") && !f.line.contains("sidechain"), "{}", f.line);
        // drums alone, and fewer than 8 bars together
        let alone = heard_with(16, &[("bass", 8.0, 9, 16), ("kick", 1.0, 1, 8)]);
        assert!(drums_too_quiet(&s, &Checks::default(), &alone).is_none());
        let short = heard_with(16, &[("bass", 8.0, 1, 6), ("kick", 1.0, 1, 16)]);
        assert!(drums_too_quiet(&s, &Checks::default(), &short).is_none());
        // the genre file's key is read
        assert_eq!(Checks::of("x", "[checks]\ndrums_under_pitched_max_db = 3\n").drums_under_max_db, Some(3.0));
        assert_eq!(Checks::of("x", "[checks]\nloop_bars_max = 32\n").drums_under_max_db, None);
    }

    const KICK: &str = "1 . . . 1 . . . 1 . . . 1 . . .";
    const SNARE: &str = "- - - - 1 . . . - - - - 1 . . .";
    const HAT: &str = "1 . 1 . 1 . 1 . 1 . 1 . 1 . 1 .";
    const SNARE_FILL: &str = "- - - - 1 . . . 1 . 1 . 1 1 1 1";

    /// One clip from bar `from`: `bar` written `n` times, with `last` as the last bar of each
    /// `every` bars.
    fn groove(from: i64, n: i64, bar: &str, every: i64, last: &str) -> Vec<(i64, i64, String)> {
        let bars: Vec<&str> = (1..=n).map(|i| if every > 0 && i % every == 0 { last } else { bar }).collect();
        vec![(from, from + n - 1, bars.join(" | "))]
    }

    #[test]
    fn drums_that_play_one_bar_for_more_than_8_bars_get_a_line() {
        let s = build(16, "", &[("kick", "", groove(1, 16, KICK, 0, "")), ("snare", "", groove(1, 16, SNARE, 0, "")), ("hat", "", groove(1, 16, HAT, 0, ""))]);
        let c = Checks::default();
        let f = repeating_drums(&s, &c, None).unwrap();
        assert_eq!((f.kind, f.tier), ("repeating drums", Tier::Once));
        assert!(f.line.starts_with("repeating drums: kick, snare and hat play the same bar for 16 bars (bars 1-16) with no fill and no change"), "{}", f.line);
        assert!(f.line.contains("Write a fill in bars 8 and 16") && f.line.contains("clip split snare 8, then clip set snare 8 notes=") && f.line.contains("pattern place fill 8"), "{}", f.line);
        // a groove of 2 bars that never changes, in 4-bar clips
        let two = format!("{SNARE} | {SNARE_FILL}");
        let s = build(24, "", &[("kick", "", groove(1, 24, KICK, 0, "")), ("snare", "", (0..6).map(|k| (1 + 4 * k, 4 + 4 * k, format!("{two} | {two}"))).collect())]);
        let f = repeating_drums(&s, &c, None).unwrap();
        assert!(f.line.starts_with("repeating drums: kick and snare play the same 2 bars for 24 bars (bars 1-24)"), "{}", f.line);
        assert!(f.line.contains("Write a fill in bars 8, 16 and 24"), "{}", f.line);
        // only the bars asked about
        assert!(repeating_drums(&s, &c, Some((25, 32))).is_none() && repeating_drums(&s, &c, Some((9, 12))).is_some());
        // done and levels read it, with and without a render
        assert!(kinds(&unheard_findings(&s, &c)).contains(&"repeating drums"));
        let stems = [("kick", 1.0, 1, 24), ("snare", 1.0, 1, 24)];
        assert!(kinds(&song_findings(&s, &c, &heard_with(24, &stems), None)).contains(&"repeating drums"));
        assert!(kinds(&heard_findings(&s, &c, heard_with(24, &stems))).contains(&"repeating drums"));
    }

    #[test]
    fn a_fill_every_8_bars_a_part_that_comes_in_and_a_4_bar_pattern_are_not_a_drum_loop() {
        let c = Checks::default();
        let none = |tracks: &[(&str, &str, Vec<(i64, i64, String)>)]| assert!(repeating_drums(&build(32, "", tracks), &c, None).is_none(), "{:?}", drum_loop(&build(32, "", tracks), &c));
        // four on the floor with a snare fill in bars 8, 16, 24 and 32
        none(&[("kick", "", groove(1, 32, KICK, 0, "")), ("snare", "", groove(1, 32, SNARE, 8, SNARE_FILL)), ("hat", "", groove(1, 32, HAT, 0, ""))]);
        // the hat comes in at bar 9 and the snare at bar 17: the groove changes every 8 bars
        none(&[("kick", "", groove(1, 24, KICK, 0, "")), ("hat", "", groove(9, 16, HAT, 0, "")), ("snare", "", groove(17, 8, SNARE, 0, ""))]);
        // a pattern of 4 bars has a last bar of its own
        none(&[("kick", "", groove(1, 32, KICK, 0, "")), ("snare", "", groove(1, 32, SNARE, 4, SNARE_FILL))]);
        // exactly 8 bars of one bar
        none(&[("kick", "", groove(1, 8, KICK, 0, "")), ("snare", "", groove(1, 8, SNARE, 0, ""))]);
        // a piano that loops is not drums (`part never changes` reads it)
        none(&[("piano", "", groove(1, 32, KICK, 0, ""))]);
        // a genre file sets the limit, and 0 allows any loop
        let s = build(32, "", &[("kick", "", groove(1, 32, KICK, 0, "")), ("snare", "", groove(1, 32, SNARE, 16, SNARE_FILL))]);
        assert_eq!(drum_loop(&s, &c), Some((vec!["kick".to_string(), "snare".to_string()], 1, 15, 1)));
        assert!(repeating_drums(&s, &Checks::of("x", "[checks]\ndrum_loop_bars_max = 16\n"), None).is_none());
        let s = build(32, "", &[("kick", "", groove(1, 32, KICK, 0, ""))]);
        assert!(repeating_drums(&s, &c, None).is_some() && repeating_drums(&s, &Checks::of("x", "[checks]\ndrum_loop_bars_max = 0\n"), None).is_none());
    }

    #[test]
    fn a_crash_that_plays_a_few_times_does_not_end_a_drum_loop() {
        // a crash on bars 1 and 9 is not a fill: the groove under it is still one bar 16 times
        let crash = vec![(1, 1, "1 . . . . . . . . . . . . . . .".to_string()), (9, 9, "1 . . . . . . . . . . . . . . .".to_string())];
        let s = build(16, "", &[("kick", "", groove(1, 16, KICK, 0, "")), ("hat", "", groove(1, 16, HAT, 0, "")), ("crash", "", crash)]);
        let f = repeating_drums(&s, &Checks::default(), None).unwrap();
        assert!(f.line.starts_with("repeating drums: kick and hat play the same bar for 16 bars (bars 1-16)"), "{}", f.line);
        // with no snare or clap the fill is proposed on the first drum track
        assert!(f.line.contains("clip split kick 8"), "{}", f.line);
    }

    #[test]
    fn the_lines_about_the_written_notes_are_in_what_done_and_levels_read() {
        // 8 tracks typed in bar by bar, the same rhythm on each
        let bar_by_bar = "1 . . . . . . . . . . . . . . - | 4 . . . . . . . . . . . . . . - | 5 . . . . . . . . . . . . . . - | 3 . . . . . . . . . . . . . . -";
        let names = ["violins", "violas", "cellos", "horns", "trumpets", "trombones", "organ", "choir"];
        let tracks: Vec<(&str, &str, Vec<(i64, i64, String)>)> = names.iter().map(|n| (*n, "", looped(1, 8, bar_by_bar))).collect();
        let s = build(32, "", &tracks);
        let c = Checks::default();
        // no render: done still reads the notes
        let f = unheard_findings(&s, &c);
        assert!(kinds(&f).contains(&"same rhythm") && kinds(&f).contains(&"no space"), "{f:#?}");
        // a render of the whole song
        let stems: Vec<(&str, f64, usize, usize)> = names.iter().map(|n| (*n, 1.0, 1, 32)).collect();
        let f = song_findings(&s, &c, &heard_with(32, &stems), None);
        assert!(kinds(&f).contains(&"same rhythm") && kinds(&f).contains(&"no space"), "{f:#?}");
        // levels on bars 9-16 lists what those bars show, and leaves the whole-song lines out
        let mut part = heard_with(8, &stems.iter().map(|x| (x.0, 1.0, 1, 8)).collect::<Vec<_>>());
        part.first = 9;
        let f = heard_findings(&s, &c, part);
        assert!(kinds(&f).contains(&"same rhythm") && !kinds(&f).contains(&"no space"), "{f:#?}");
    }

    #[test]
    fn a_refusal_lists_at_most_eight_lines_and_says_how_many_more() {
        let must: Vec<String> = (1..=3).map(|i| format!("must {i}")).collect();
        let once: Vec<String> = (1..=9).map(|i| format!("once {i}")).collect();
        let text = refusal(&must, &once);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "not done: 3 things to fix first, the worst first; done goes through when they are gone:");
        assert_eq!(lines[1], "1. must 1");
        assert_eq!(lines[4], format!("fix these too; {ONCE_HOW}:"));
        assert_eq!(lines[9], "- once 5");
        assert_eq!(lines[10], "and 4 more: levels lists what the render shows, repeats all the repeated bars");
        assert_eq!(lines.len(), 11);
        let alone = refusal(&[], &["a".to_string()]);
        assert!(alone.starts_with("not done yet; do what each line says, then done (each kind"), "{alone}");
        assert!(!text.contains("say why") && !alone.contains("say why"), "{text}
{alone}");
    }
}
