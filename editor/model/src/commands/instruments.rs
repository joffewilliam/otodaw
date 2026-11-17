//! `instruments <the sound the part needs> [page=N]`: what on this computer can play a part. It lists the
//! instruments that load by name (`named.rs`: the instrument files and the synth's presets),
//! installed plugins and their presets, sampled instruments and the other built-in instruments.
//! Plugins and their sounds are what the `Plugins` seam reports, so it works with whatever each
//! user has installed.
//!
//! A search reads two things:
//! - Words that name an instrument (`lead`, `electric piano`) are looked for in the names. The
//!   kind of instrument comes first: a pad never comes before a lead when the part needs a lead.
//! - Words that describe a sound (`bright`, `plucked`, `slow attack`) are compared with what a
//!   test note of each sound measured. They order the sounds of the kind asked for.
//!
//! Sounds that fit equally are listed in turn from each plugin folder and from dark to bright,
//! fast to slow, so the first rows are different sounds. A sound is not ranked down for having
//! been used before, and nothing is random.

use super::*;
use crate::seams::{PluginDesc, SampledDesc, SoundFacts};
use crate::spread;

/// Rows of one page.
const PAGE_NAMED: usize = 10;
const PAGE_PLUGINS: usize = 10;
const PAGE_SAMPLED: usize = 8;
const PAGE_BUILT_IN: usize = 3;
/// How long one section of a search may spend testing sounds. Agents' tool calls time out.
const TEST_TIME: std::time::Duration = std::time::Duration::from_secs(15);

/// Words that say nothing about a sound.
const IGNORED: [&str; 13] = ["a", "an", "and", "the", "for", "with", "of", "in", "sound", "sounds", "instrument", "part", "that"];

/// Presets that are starting points or lessons, not sounds.
const NOT_SOUNDS: [&str; 3] = ["template", "tutorial", "init"];

/// A preset that is a starting point or a lesson, not a sound a search offers.
pub fn not_a_sound(preset: &str) -> bool {
    words(preset).iter().any(|w| NOT_SOUNDS.contains(&w.as_str()))
}

/// Words for the same kind of instrument. A plugin rarely names a preset the way a genre file
/// names its part: "electric piano" is "EP" in one and "Rhodes" in another.
const RELATED: [&[&str]; 17] = [
    &["piano", "key", "grand", "upright", "ep", "rhodes", "wurli", "wurlitzer", "epiano", "clav", "clavisynth"],
    &["electric", "ep", "rhodes", "wurli", "wurlitzer", "epiano"],
    &["organ", "hammond", "key"],
    &["bass", "sub", "reese", "bassline"],
    &["pad", "atmosphere", "ambient", "drone"],
    &["lead", "melody", "solo", "hook"],
    &["pluck", "pizz", "pizzicato", "stab", "stac", "staccato"],
    &["brass", "trumpet", "trombone", "horn", "tuba"],
    &["string", "violin", "viola", "cello", "celli", "orchestral"],
    &["woodwind", "wind", "flute", "clarinet", "oboe", "bassoon", "sax", "saxophone", "recorder", "ocarina"],
    &["drum", "kit", "percussion", "kick", "snare", "hat", "hihat", "clap", "bongo", "djembe", "cajon"],
    &["bell", "mallet", "glockenspiel", "vibraphone", "marimba", "xylophone", "kalimba"],
    &["guitar", "strum", "strumstick", "banjo", "ukulele", "nylon"],
    &["choir", "vox", "voice", "vocal", "ooh", "aah"],
    &["fx", "riser", "impact", "sweep", "noise"],
    &["chord", "polysynth", "poly"],
    &["synth", "polysynth"],
];

/// Words of `RELATED` that go with the name of an instrument and name none themselves: an upright
/// bass is a bass, not a piano. (Each is the form `word` gives it.)
const GOES_WITH_A_KIND: [&str; 7] = ["upright", "grand", "electric", "orchestral", "nylon", "solo", "ambient"];

/// Words of `GOES_WITH_A_KIND` that only describe an instrument (`solo` is also what a lead is).
/// In a name that names another kind of instrument they relate it to nothing: the `upright` of an
/// upright bass doesn't make it a piano.
const DESCRIBES_A_KIND: [&str; 6] = ["upright", "grand", "electric", "orchestral", "nylon", "ambient"];

/// `RELATED` with every word in the form `word` gives it.
fn related() -> &'static Vec<Vec<String>> {
    static R: std::sync::OnceLock<Vec<Vec<String>>> = std::sync::OnceLock::new();
    R.get_or_init(|| RELATED.iter().map(|g| g.iter().map(|w| word(w)).collect()).collect())
}

fn is_vowel(c: char) -> bool {
    "aeiou".contains(c)
}

/// `w` without `ending`, when what is left is a word of its own: three letters or more with a
/// vowel. A doubled last letter becomes one (`strummed` -> `strum`), but not `ll`, `ss`, `zz`.
fn without(w: &str, ending: &str) -> Option<String> {
    let rest = w.strip_suffix(ending)?;
    if rest.chars().count() < 3 || !rest.chars().any(is_vowel) {
        return None;
    }
    let mut cs: Vec<char> = rest.chars().collect();
    let n = cs.len();
    if cs[n - 1] == cs[n - 2] && !is_vowel(cs[n - 1]) && !"lsz".contains(cs[n - 1]) {
        cs.pop();
    }
    Some(cs.into_iter().collect())
}

/// A word in the one form names and searches are compared in: lower case, without a plural `s`,
/// without `ed`, `ing` or a last `y` or `e`. So `plucked`, `plucking` and `plucky` are `pluck`,
/// `sustained` is `sustain`, and `noisy` and `noise` are the same word.
fn word(w: &str) -> String {
    let mut w = w.to_lowercase();
    if w.ends_with("sses") {
        w.truncate(w.len() - 2);
    } else if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") {
        w.truncate(w.len() - 1);
    }
    if !w.is_ascii() {
        return w;
    }
    if let Some(rest) = without(&w, "ing").or_else(|| without(&w, "ed")) {
        w = rest;
    } else if w.len() >= 5 && w.ends_with('y') && !is_vowel(w.as_bytes()[w.len() - 2] as char) {
        w.truncate(w.len() - 1);
    }
    if w.len() >= 4 && w.ends_with('e') && !is_vowel(w.as_bytes()[w.len() - 2] as char) {
        w.truncate(w.len() - 1);
    }
    w
}

/// The words in a name: split at anything that isn't a letter or digit, and at camelCase.
fn words(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut after_lower = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if c.is_uppercase() && after_lower {
                out.push(word(&cur));
                cur.clear();
            }
            cur.push(c);
            after_lower = c.is_lowercase();
        } else {
            if !cur.is_empty() {
                out.push(word(&cur));
                cur.clear();
            }
            after_lower = false;
        }
    }
    if !cur.is_empty() {
        out.push(word(&cur));
    }
    out
}

fn groups_of(w: &str) -> Vec<&'static Vec<String>> {
    related().iter().filter(|g| g.iter().any(|x| x == w)).collect()
}

/// A typed word names a kind of instrument: it is in `RELATED` as it stands, or as a plural.
/// `plucked` and `noisy` describe a sound; they don't ask for a pluck or a noise.
fn names_a_kind(typed: &str) -> bool {
    let single = typed.strip_suffix('s').filter(|t| !t.ends_with('s')).unwrap_or(typed);
    RELATED.iter().any(|g| g.contains(&typed) || g.contains(&single))
}

// ------------------------------------------------------------------------------ describing words

/// What a describing word asks of a sound's test note.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Bright,
    Dark,
    Warm,
    FastAttack,
    SlowAttack,
    /// Fast attack, and the note fades.
    Plucked,
    Short,
    Long,
    /// A held note dies away fast, or slowly. Only a note that fades says which.
    ShortTail,
    LongTail,
    Held,
    Noisy,
    Clean,
}

/// The describing words, by what they ask. Small on purpose: only words that say one clear thing
/// about brightness, attack, length or noise.
const DESCRIBING: [(Ask, &[&str]); 12] = [
    (Ask::Bright, &["bright", "brilliant", "crisp"]),
    (Ask::Dark, &["dark", "dull", "muffled"]),
    (Ask::Warm, &["warm", "mellow", "round"]),
    (Ask::FastAttack, &["fast", "quick", "sharp", "hard", "punchy", "snappy", "percussive"]),
    (Ask::SlowAttack, &["slow", "soft", "gentle", "swell"]),
    (Ask::Plucked, &["pluck", "pizzicato"]),
    (Ask::Short, &["short", "stab", "staccato", "tight"]),
    (Ask::Long, &["long"]),
    (Ask::LongTail, &["tail"]),
    (Ask::Held, &["sustain", "held", "hold"]),
    (Ask::Noisy, &["airy", "breathy", "noisy"]),
    (Ask::Clean, &["clean", "pure"]),
];

fn ask_of(w: &str) -> Option<Ask> {
    DESCRIBING.iter().find(|(_, ws)| ws.iter().any(|x| word(x) == w)).map(|(a, _)| *a)
}

/// Two words that describe together: `slow attack`, `long tail`, `short release`.
fn ask_of_pair(first: &str, second: &str) -> Option<Ask> {
    let slow = ["slow", "long", "soft", "gentle"].iter().any(|x| word(x) == first);
    let fast = ["fast", "quick", "short", "sharp", "hard"].iter().any(|x| word(x) == first);
    let end = ["tail", "decay", "release", "fade"].iter().any(|x| word(x) == second);
    match (second == "attack", end, slow, fast) {
        (true, _, true, _) => Some(Ask::SlowAttack),
        (true, _, _, true) => Some(Ask::FastAttack),
        (_, true, true, _) => Some(Ask::LongTail),
        (_, true, _, true) => Some(Ask::ShortTail),
        _ => None,
    }
}

/// The newer measurements (`mean_hz`, `decay_ms`, `noise`, `pitch`) are in this result. Older kept
/// results have only `tone`, `attack_ms` and `sustains`.
fn has_new_facts(f: &SoundFacts) -> bool {
    f.mean_hz > 0.0 || !f.pitch.is_empty()
}

fn fast_attack(f: &SoundFacts) -> f64 {
    match f.attack_ms {
        a if a <= 10 => 1.0,
        a if a <= 30 => 0.5,
        _ => 0.0,
    }
}

/// How well a measured sound fits what a describing word asks: 1 it does, 0.5 partly, 0 it doesn't.
/// None when this result has no measurement that says.
fn level(ask: Ask, f: &SoundFacts) -> Option<f64> {
    let hz = (f.mean_hz > 0.0).then_some(f.mean_hz);
    Some(match ask {
        // `tone` is dark under 500 Hz, warm under 1800 Hz, bright above
        Ask::Bright => match hz {
            Some(h) if h >= 1800.0 => 1.0,
            Some(h) if h >= 1000.0 => 0.5,
            Some(_) => 0.0,
            None => (f.tone == "bright") as u8 as f64,
        },
        Ask::Dark => match hz {
            Some(h) if h < 500.0 => 1.0,
            Some(h) if h < 800.0 => 0.5,
            Some(_) => 0.0,
            None => (f.tone == "dark") as u8 as f64,
        },
        Ask::Warm => match (hz, f.tone.as_str()) {
            (Some(h), _) if (500.0..1800.0).contains(&h) => 1.0,
            (Some(h), _) if h < 500.0 => 0.5,
            (Some(_), _) => 0.0,
            (None, "warm") => 1.0,
            (None, "dark") => 0.5,
            (None, _) => 0.0,
        },
        Ask::FastAttack => fast_attack(f),
        Ask::SlowAttack => match f.attack_ms {
            a if a >= 100 => 1.0,
            a if a >= 40 => 0.5,
            _ => 0.0,
        },
        Ask::Plucked => (fast_attack(f) + if f.sustains { 0.0 } else { 1.0 }) / 2.0,
        Ask::Short => match (f.sustains, f.decay_ms) {
            (true, _) => 0.0,
            // it fades, and how fast isn't measured
            (false, 0) => 1.0,
            (false, d) if d <= 500 => 1.0,
            (false, d) if d <= 1200 => 0.5,
            _ => 0.0,
        },
        Ask::Long => match (f.sustains, f.decay_ms) {
            (true, _) => 1.0,
            (false, d) if d >= 1500 => 1.0,
            (false, d) if d >= 700 => 0.5,
            _ => 0.0,
        },
        // a note that holds says nothing about its tail, and neither does a fade that wasn't timed
        Ask::ShortTail | Ask::LongTail if f.sustains || f.decay_ms <= 0 => return None,
        Ask::ShortTail => match f.decay_ms {
            d if d <= 500 => 1.0,
            d if d <= 1200 => 0.5,
            _ => 0.0,
        },
        Ask::LongTail => match f.decay_ms {
            d if d >= 1500 => 1.0,
            d if d >= 700 => 0.5,
            _ => 0.0,
        },
        // a note that ends with its recording holds, but not for as long as it is held
        Ask::Held => match (f.sustains, f.hold_ms) {
            (true, 0) => 1.0,
            (true, _) => 0.5,
            _ => 0.0,
        },
        Ask::Noisy if has_new_facts(f) => match f.noise {
            n if n >= 0.3 => 1.0,
            n if n >= 0.15 => 0.5,
            _ => 0.0,
        },
        Ask::Clean if has_new_facts(f) => match f.noise {
            n if n <= 0.05 => 1.0,
            n if n <= 0.15 => 0.5,
            _ => 0.0,
        },
        Ask::Noisy | Ask::Clean => return None,
    })
}

// -------------------------------------------------------------------------------------- the query

/// One thing the search asks for.
#[derive(Clone, Debug, PartialEq)]
struct Term {
    /// As typed.
    text: String,
    /// The word to look for in names. None for two words that describe together.
    name: Option<String>,
    /// It names a kind of instrument.
    kind: bool,
    /// What it asks of the measured sound.
    ask: Option<Ask>,
}

/// What a search asks for, and the page of results to show.
#[derive(Clone, Debug, PartialEq)]
struct Want {
    terms: Vec<Term>,
    page: usize,
}

impl Want {
    fn names_a_kind(&self) -> bool {
        self.terms.iter().any(|t| t.kind)
    }
}

fn parse(a: &[String]) -> CR<Want> {
    let mut page = 1;
    let mut typed: Vec<(String, String)> = vec![];
    for arg in a {
        if let Some(v) = arg.strip_prefix("page=") {
            page = v.parse::<usize>().ok().filter(|n| *n >= 1).ok_or_else(|| CmdError::Bad(format!("page={v}: use a number from 1")))?;
            continue;
        }
        for raw in arg.split(|c: char| !c.is_alphanumeric()).filter(|x| !x.is_empty()) {
            typed.push((raw.to_lowercase(), word(raw)));
        }
    }
    typed.retain(|(_, w)| !IGNORED.contains(&w.as_str()));
    let mut terms = vec![];
    let mut i = 0;
    while i < typed.len() {
        let (text, w) = &typed[i];
        if let Some(ask) = typed.get(i + 1).and_then(|next| ask_of_pair(w, &next.1)) {
            terms.push(Term { text: format!("{text} {}", typed[i + 1].0), name: None, kind: false, ask: Some(ask) });
            i += 2;
            continue;
        }
        terms.push(Term { text: text.clone(), name: Some(w.clone()), kind: names_a_kind(text), ask: ask_of(w) });
        i += 1;
    }
    Ok(Want { terms, page })
}

// --------------------------------------------------------------------------------------- the rows

/// One sound a search can list.
struct Row {
    text: String,
    /// The plugin and preset to test, or None for a built-in instrument.
    test: Option<(String, Option<String>)>,
    /// The words of its name. For a preset, its plugin's name too.
    have: Vec<String>,
    /// The words of its own name alone.
    own: Vec<String>,
    /// What it is listed with when sounds fit equally: its plugin and preset folder.
    group: String,
    /// Points for the kind of instrument: 3 for each kind word in the name, 2 for a related one.
    kind: u32,
    /// Half points for everything else: 2 for each other word in the name and for each
    /// describing word the sound fits, 1 for one it partly fits.
    fit: i32,
    /// The search is this instrument's whole name: it is listed first of its kind.
    whole: bool,
    /// Per term of the search: this row matched it.
    hit: Vec<bool>,
    facts: Option<SoundFacts>,
    /// An instrument that loads by name: what `named_rows` knows about it.
    named: Option<NamedRow>,
}

/// What a row of the Instruments section has more than a plugin's row.
struct NamedRow {
    /// The command that loads it.
    cmd: String,
    /// A kit's keys that have a name: the key, its name, the words of the name.
    keys: Vec<(u8, String, Vec<String>)>,
    /// The keys (indexes into `keys`) whose names the search asked for.
    key_hits: Vec<usize>,
    /// A generated instrument: the controls that shape it (`builtin::Generated::set`).
    set: String,
}

/// These words have a word for a kind of instrument that `asked` (the kind words of the search)
/// doesn't ask for.
fn names_another_kind(words: &[String], asked: &[&String]) -> bool {
    words.iter().any(|h| {
        let groups = groups_of(h);
        !groups.is_empty() && !GOES_WITH_A_KIND.contains(&h.as_str()) && !groups.iter().any(|g| asked.iter().any(|a| g.contains(a)))
    })
}

impl Row {
    fn new(text: String, test: Option<(String, Option<String>)>, own: Vec<String>, more: Vec<String>, group: String) -> Row {
        let mut have = own.clone();
        have.extend(more);
        Row { text, test, have, own, group, kind: 0, fit: 0, whole: false, hit: vec![], facts: None, named: None }
    }

    /// Points from the name alone.
    fn read_name(&mut self, want: &Want) {
        self.hit = vec![false; want.terms.len()];
        self.kind = 0;
        self.fit = 0;
        self.whole = false;
        let asked: Vec<&String> = want.terms.iter().filter(|t| t.kind).filter_map(|t| t.name.as_ref()).collect();
        // a describing word relates a name to a kind only when the name names no other kind
        let another = names_another_kind(&self.have, &asked);
        let relates = |h: &String| !(another && DESCRIBES_A_KIND.contains(&h.as_str()));
        let mut key_hits: Vec<usize> = vec![];
        for (i, t) in want.terms.iter().enumerate() {
            let Some(w) = &t.name else { continue };
            // a word that only describes a sound is read from the measurement, not from a name
            if !t.kind && t.ask.is_some() {
                continue;
            }
            let in_name = self.have.contains(w);
            // a kit is found by the name of one of its keys too: its cowbell, its congas
            let on_keys: Vec<usize> = match &self.named {
                Some(n) if !in_name => n.keys.iter().enumerate().filter(|(_, k)| k.2.contains(w)).map(|(j, _)| j).collect(),
                _ => vec![],
            };
            let exact = in_name || !on_keys.is_empty();
            if t.kind {
                let groups = groups_of(w);
                let n = if exact {
                    3
                } else if groups.iter().any(|g| self.have.iter().any(|h| g.contains(h) && relates(h))) {
                    2
                } else {
                    0
                };
                self.kind += n;
                self.hit[i] = n > 0;
            } else if exact {
                self.fit += 2;
                self.hit[i] = true;
            }
            // an instrument whose own name has the word comes before one found by a search word
            if exact && self.named.is_some() && self.own.contains(w) {
                self.fit += 1;
            }
            key_hits.extend(on_keys);
        }
        // an instrument asked for by its whole name comes first, whatever its words say about a
        // sound: `warm pad` is the Warm pad before the pads that measure warmer. It is not points:
        // `harp` still lists the Folk harp after the Harp
        if self.named.is_some() && !self.own.is_empty() {
            let typed: Vec<&String> = want.terms.iter().filter_map(|t| t.name.as_ref()).collect();
            if typed.len() == want.terms.len() && typed.len() == self.own.len() && self.own.iter().all(|w| typed.contains(&w)) {
                self.whole = true;
            }
        }
        key_hits.sort_unstable();
        key_hits.dedup();
        if let Some(n) = &mut self.named {
            n.key_hits = key_hits;
        }
        // a name that names another kind of instrument too fits a little less: a Bass Flute is
        // not what a bass part needs
        if self.kind > 0 && names_another_kind(&self.own, &asked) {
            self.fit -= 2;
        }
    }

    /// Points for the describing words, from the measured sound. A sound with no measurement for
    /// a word gets the points when the word is in its name.
    fn read_facts(&mut self, want: &Want) {
        for (i, t) in want.terms.iter().enumerate() {
            let Some(ask) = t.ask else { continue };
            let measured = self.facts.as_ref().and_then(|f| level(ask, f));
            let named = t.name.as_ref().is_some_and(|w| self.have.contains(w));
            let half_points = match measured {
                Some(l) => (l * 2.0).round() as i32,
                None if named => 2,
                None => 0,
            };
            self.fit += half_points;
            self.hit[i] |= half_points > 0;
        }
    }
}

/// What a plugin's row says about the sound.
fn facts_text(f: &SoundFacts) -> String {
    facts_text_as(f, false)
}

/// `names`: the notes it plays as note names (`A#1-F4`), for an instrument that loads by name; a
/// plugin's row has MIDI numbers.
fn facts_text_as(f: &SoundFacts, names: bool) -> String {
    let mut bits = vec![f.tone.clone()];
    bits.push(match (f.sustains, f.decay_ms) {
        // its recordings end: the fade when that comes first, else how long a note plays
        (true, d) if f.hold_ms > 0 && d > 0 && d < f.hold_ms => format!("fades out in {d} ms"),
        (true, _) if f.hold_ms > 0 => format!("holds {:.1} s", f.hold_ms as f64 / 1000.0),
        (true, _) => "sustains".into(),
        (false, d) if d > 0 => format!("fades out in {d} ms"),
        _ => "fades".into(),
    });
    bits.push(format!("attack {} ms", f.attack_ms));
    if has_new_facts(f) && f.noise >= 0.3 {
        bits.push("noisy".into());
    }
    // an instrument that plays every key says nothing about its range
    match names {
        true if (f.low, f.high) == (0, 127) => {}
        true => bits.push(format!("plays {}-{}", crate::roll::midi_name(f.low), crate::roll::midi_name(f.high))),
        false => bits.push(format!("plays notes {}-{}", f.low, f.high)),
    }
    match f.pitch.as_str() {
        "follows" => {
            let octaves = f.off_semis / 12;
            if octaves != 0 {
                let n = octaves.abs();
                bits.push(format!("sounds {} {} than written", if n == 1 { "an octave".to_string() } else { format!("{n} octaves") }, if octaves > 0 { "higher" } else { "lower" }));
            }
            if f.off_cents.abs() > 15.0 {
                bits.push(format!("{} cents {}", f.off_cents.abs().round() as i64, if f.off_cents > 0.0 { "sharp" } else { "flat" }));
            }
        }
        "fixed" => bits.push("the same pitch on every key".into()),
        "many" => bits.push("more than one pitch on a key".into()),
        "none" => bits.push("no clear pitch".into()),
        _ => {}
    }
    bits.join(", ")
}

/// A sound that follows the keys but not in whole octaves can't be played in key as written.
fn off_key(f: &SoundFacts) -> bool {
    f.pitch == "follows" && f.off_semis % 12 != 0
}

/// The rows of one section that fit, in the order to list them.
#[derive(Default)]
struct Ranked {
    rows: Vec<Row>,
    /// Sounds that fit by name and have no kept test result: the time ran out before their test.
    untested: usize,
}

/// The rows whose names fit. With `named` (some name in some section matched a word of the
/// search), a row has to match by name. Without it the search only describes a sound, and every
/// row stays in for its measurements to decide.
fn fit_by_name(mut rows: Vec<Row>, want: &Want, named: bool) -> Vec<Row> {
    if want.names_a_kind() {
        // the kind of instrument decides who is in: rows under half the best are another kind
        let top = rows.iter().map(|r| r.kind).max().unwrap_or(0);
        rows.retain(|r| r.kind > 0 && r.kind * 2 >= top);
    } else if named {
        rows.retain(|r| r.hit.iter().any(|h| *h));
    }
    rows
}

/// Best first: the kind of instrument, then the rest. Then the shortest name: `Violins - Long` is
/// the plain form of `Violins - Long Flautando`.
fn by_fit(a: &Row, b: &Row) -> std::cmp::Ordering {
    b.kind.cmp(&a.kind).then_with(|| b.whole.cmp(&a.whole)).then_with(|| b.fit.cmp(&a.fit)).then_with(|| a.text.len().cmp(&b.text.len())).then_with(|| a.text.cmp(&b.text))
}

/// Reads the kept test result of every row, tests the rows that have none while there is time,
/// and leaves out what can't be used: a sound that is silent or fails to load, one that can't be
/// played in key, and one that plays the same audio as a better row of its plugin.
fn with_facts(s: &Session, want: &Want, mut rows: Vec<Row>) -> Ranked {
    // the rows that fit best by name are tested first
    rows.sort_by(by_fit);
    let sounds: Vec<(String, Option<String>)> = rows.iter().filter_map(|r| r.test.clone()).collect();
    let mut kept = s.plugins.borrow_mut().kept_sounds(&sounds).into_iter();
    let t0 = std::time::Instant::now();
    let mut out = Ranked::default();
    for mut r in rows {
        let Some((id, preset)) = r.test.clone() else {
            out.rows.push(r);
            continue;
        };
        let kept = kept.next().flatten();
        // an instrument file that says what it sounds like is not tested
        if r.facts.is_some() {
            r.read_facts(want);
            out.rows.push(r);
            continue;
        }
        let facts = match kept {
            Some(f) => Some(f),
            None if t0.elapsed() > TEST_TIME => {
                out.untested += 1;
                continue;
            }
            // results of tests are kept, so a search that runs out of time gets further the next time
            None => match s.plugins.borrow_mut().check_sound(&id, preset.as_deref()) {
                Ok(f) => f,
                // a sound that fails to load is no more use than a silent one
                Err(_) => continue,
            },
        };
        if facts.as_ref().is_some_and(|f| !f.sounds || off_key(f)) {
            continue;
        }
        r.facts = facts;
        r.read_facts(want);
        out.rows.push(r);
    }
    out
}

/// Orders the rows: the kind of instrument first, then how well the rest fits. Rows that fit
/// equally are spread (see `spread`): plugin folders take turns, and so do bright and dark, fast
/// and slow, held and fading sounds.
fn in_order(mut rows: Vec<Row>, want: &Want) -> Vec<Row> {
    if !want.names_a_kind() {
        // nothing names the instrument: what fits under half as well as the best is left out
        let top = rows.iter().map(|r| r.fit).max().unwrap_or(0);
        rows.retain(|r| r.fit > 0 && r.fit * 2 >= top);
    }
    rows.sort_by(by_fit);
    // the same audio twice in one plugin: the better row stays
    let mut heard = std::collections::HashSet::new();
    rows.retain(|r| match (&r.test, &r.facts) {
        (Some((id, _)), Some(f)) if !f.fingerprint.is_empty() => heard.insert((id.clone(), f.fingerprint.clone())),
        _ => true,
    });
    let mut out: Vec<Row> = Vec::with_capacity(rows.len());
    let mut rest = rows.into_iter().peekable();
    while let Some(first) = rest.next() {
        let mut same = vec![first];
        while rest.peek().is_some_and(|r| r.kind == same[0].kind && r.whole == same[0].whole && r.fit == same[0].fit) {
            same.extend(rest.next());
        }
        out.extend(spread_rows(same));
    }
    out
}

fn spread_rows(rows: Vec<Row>) -> Vec<Row> {
    if rows.len() < 3 {
        return rows;
    }
    let fact = |get: &dyn Fn(&SoundFacts) -> f64| rows.iter().map(|r| r.facts.as_ref().map(|f| get(f))).collect::<Vec<_>>();
    // brightness in Hz when every result has it, else the tone word
    let all_hz = rows.iter().all(|r| r.facts.as_ref().is_some_and(|f| f.mean_hz > 0.0));
    let bright: Vec<usize> = if all_hz {
        spread::thirds(&fact(&|f| f.mean_hz))
    } else {
        rows.iter().map(|r| r.facts.as_ref().map_or(1, |f| ["dark", "warm", "bright"].iter().position(|t| *t == f.tone).unwrap_or(1))).collect()
    };
    let attack = spread::thirds(&fact(&|f| f.attack_ms as f64));
    let items: Vec<spread::Item> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let nine = spread::place_of(bright[i], attack[i]);
            let held = r.facts.as_ref().is_some_and(|f| f.sustains) as usize;
            // a round of 18: the nine pairs of brightness and attack, held and fading in turn
            spread::Item { group: r.group.clone(), place: nine + 9 * ((held + 2 - nine % 2) % 2), id: r.text.clone() }
        })
        .collect();
    let order = spread::order(&items, 18);
    let mut rows: Vec<Option<Row>> = rows.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| rows[i].take()).collect()
}

fn plugin_cmd(plugin: &str, preset: Option<&str>) -> String {
    match preset {
        Some(p) => format!("track set <track> instrument=plugin:\"{plugin}\" preset=\"{p}\""),
        None => format!("track set <track> instrument=plugin:\"{plugin}\""),
    }
}

/// What a preset is listed with: its plugin and its folder (`Leads/Bee` is in `Leads`), or the
/// instrument it is one way of playing (`Violins 1 - Long` is `Violins 1`).
fn group_of(plugin: &str, preset: &str) -> String {
    let folder = match (preset.rsplit_once('/'), preset.rsplit_once(" - ")) {
        (Some((f, _)), _) => f,
        (None, Some((f, _))) => f,
        _ => "",
    };
    format!("{plugin}/{}", folder.to_lowercase())
}

/// A row for every preset of every instrument plugin, and for a plugin with no preset list a row
/// for its default sound.
fn plugin_rows(s: &Session) -> Vec<Row> {
    let mut list: Vec<PluginDesc> = s.plugins.borrow_mut().list().unwrap_or_default();
    list.retain(|d| d.kind == "instrument" && !d.name.to_lowercase().starts_with("sfizz"));
    list.sort_by_key(|d| d.format != "vst3");
    let mut seen: Vec<String> = vec![];
    let mut rows = vec![];
    for d in list {
        if seen.contains(&d.name) {
            continue;
        }
        seen.push(d.name.clone());
        let presets = s.plugins.borrow_mut().presets(&d.id).unwrap_or_default();
        if presets.is_empty() {
            // the name and the category are all that says what its one sound is
            rows.push(Row::new(plugin_cmd(&d.name, None), Some((d.id.clone(), None)), words(&d.name), words(&d.category), d.name.clone()));
            continue;
        }
        for p in &presets {
            let own = words(p);
            if own.iter().any(|w| NOT_SOUNDS.contains(&w.as_str())) {
                continue;
            }
            // the plugin's name says what all its presets are; its category does not (an
            // orchestra can be filed under Synth)
            rows.push(Row::new(plugin_cmd(&d.name, Some(p)), Some((d.id.clone(), Some(p.clone()))), own, words(&d.name), group_of(&d.name, p)));
        }
    }
    rows
}

fn sampled_row(d: &SampledDesc) -> Row {
    let mut what: Vec<&str> = vec![&d.name];
    if !d.about.is_empty() {
        what.push(&d.about);
    }
    let keys = format!("MIDI notes {}", d.keys);
    if !d.keys.is_empty() {
        what.push(&keys);
    }
    let text = format!("{}: {}", what.join(", "), plugin_cmd(&d.plugin, Some(&d.name)));
    Row::new(text, Some((d.plugin_id.clone(), Some(d.name.clone()))), words(&d.name), words(&d.about), group_of(&d.plugin, &d.name))
}

/// A row for every instrument that loads by name. Its family and search words count as part of
/// its name, and a kit is found by the names of its keys too. What it sounds like is in its file
/// (`[sound]`); one without it, and every generated instrument, is tested through the `Plugins`
/// seam under its plugin id.
fn named_rows(s: &Session) -> Vec<Row> {
    crate::named::list_in(&s.env.settings)
        .items
        .iter()
        .map(|n| {
            let cmd = n.load_command("<track>");
            let text = if n.kit { format!("{}, keys {}: {cmd}", n.name, n.keys) } else { cmd.clone() };
            let mut more = words(&n.family);
            // the synth presets filed under keys are plucks, stabs, brass and bells too: the
            // family does not make each of them a piano or an organ
            if !n.preset.is_empty() {
                more.retain(|w| w != "key");
            }
            more.extend(n.words.iter().flat_map(|w| words(w)));
            if n.kit {
                more.extend(words("drum kit drums percussion"));
            }
            let keys = match &n.file {
                Some(d) if n.kit => d.key_names.iter().map(|(k, name)| (*k, name.clone(), words(name))).collect(),
                _ => vec![],
            };
            let preset = (!n.preset.is_empty()).then(|| n.preset.clone());
            let mut r = Row::new(text, Some((n.plugin_id.clone(), preset)), words(&n.name), more, n.family.clone());
            // a file says what it sounds like; a synth preset's sound is in `synth_sounds`; a
            // generated instrument has neither and is tested under its plugin id
            r.facts = match &n.file {
                Some(d) => d.sound.clone(),
                None => crate::synth_sounds::of(&n.preset),
            };
            let set = if n.preset.is_empty() { crate::builtin::generated(&n.plugin_id).map(|g| g.set.to_string()).unwrap_or_default() } else { String::new() };
            r.named = Some(NamedRow { cmd, keys, key_hits: vec![], set });
            r
        })
        .collect()
}

/// The devices to build a sound on. The synth's presets are not here: each is an instrument
/// that loads by name (`named_rows`).
fn built_in_rows() -> Vec<Row> {
    let mut rows = vec![Row::new("track set <track> instrument=synth".into(), None, words("synth synthesizer"), vec![], "synth".into())];
    rows.push(Row::new("track set <track> instrument=drums".into(), None, words("drum kit percussion"), vec![], "drums".into()));
    rows.push(Row::new("track set <track> instrument=sampler sample=<sample>".into(), None, words("sampler sample one shot"), vec![], "sampler".into()));
    rows
}

fn line(r: &Row) -> String {
    match (&r.named, &r.facts) {
        // a kit found by the names of its keys: the keys asked for, in place of the whole list
        // and of the measured sound, which is that of its lowest key
        (Some(n), _) if !n.key_hits.is_empty() => {
            let keys: Vec<String> = n.key_hits.iter().map(|i| format!("{} is key {}", n.keys[*i].1, crate::instfile::key_name(n.keys[*i].0))).collect();
            format!("  {}   ({})", n.cmd, keys.join(", "))
        }
        // a generated instrument's row ends with what can be changed about it
        (Some(n), Some(f)) if !n.set.is_empty() => format!("  {} ({}; set {})", r.text, facts_text_as(f, true), n.set),
        (Some(n), None) if !n.set.is_empty() => format!("  {} (set {})", r.text, n.set),
        (Some(_), Some(f)) => format!("  {} ({})", r.text, facts_text_as(f, true)),
        (None, Some(f)) => format!("  {} ({})", r.text, facts_text(f)),
        (_, None) => format!("  {}", r.text),
    }
}

/// One page of a section: its heading with the rows shown and how many fit, then the rows.
fn section(title: &str, rest: &str, rows: &[Row], page: usize, per_page: usize) -> Vec<String> {
    let from = (page - 1) * per_page;
    let shown: Vec<String> = rows.iter().skip(from).take(per_page).map(line).collect();
    let count = match (rows.len(), shown.len()) {
        (0, _) => String::new(),
        (n, 0) => format!(", no more than the {n} on the pages before"),
        (1, 1) => ", 1 that fits".to_string(),
        (n, k) if k == n => format!(", {n} that fit"),
        (n, k) => format!(", {}-{} of {n} that fit", from + 1, from + k),
    };
    let mut out = vec![format!("{title}{count}{rest}:")];
    if shown.is_empty() {
        out.push("  none".into());
    }
    out.extend(shown);
    out
}

pub(super) fn c_instruments(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let want = parse(a)?;
    if want.terms.is_empty() {
        return bad("describe the sound the part needs, like: instruments bright plucked lead");
    }
    let mut plugins = plugin_rows(s);
    // a plugin with no preset list and no fitting name is still listed, with its default sound
    let mut sampled: Vec<Row> = s.plugins.borrow_mut().sampled().unwrap_or_default().iter().map(sampled_row).collect();
    let mut built_in = built_in_rows();
    let mut by_name = named_rows(s);
    for r in plugins.iter_mut().chain(sampled.iter_mut()).chain(built_in.iter_mut()).chain(by_name.iter_mut()) {
        r.read_name(&want);
    }
    let named = plugins.iter().chain(&sampled).chain(&built_in).chain(&by_name).any(|r| r.hit.iter().any(|h| *h));
    let (mut defaults, with_presets): (Vec<Row>, Vec<Row>) = plugins.into_iter().partition(|r| matches!(&r.test, Some((_, None))));
    let mut fitting_defaults = vec![];
    if want.names_a_kind() || named {
        // default sounds whose plugin name fits rank with the presets; the others are listed apart
        let (fit, other): (Vec<Row>, Vec<Row>) = defaults.into_iter().partition(|r| if want.names_a_kind() { r.kind > 0 } else { r.hit.iter().any(|h| *h) });
        fitting_defaults = fit;
        defaults = other;
    } else {
        fitting_defaults.append(&mut defaults);
    }
    let mut plugin_rows: Vec<Row> = with_presets;
    plugin_rows.extend(fitting_defaults);
    let plugins = with_facts(s, &want, fit_by_name(plugin_rows, &want, named));
    let sampled = with_facts(s, &want, fit_by_name(sampled, &want, named));
    let defaults = with_facts(s, &want, defaults);
    let built_in = fit_by_name(built_in, &want, named);
    let by_name = with_facts(s, &want, fit_by_name(by_name, &want, named));
    let untested = plugins.untested + sampled.untested + defaults.untested + by_name.untested;
    let (plugins, sampled, built_in, by_name) = (in_order(plugins.rows, &want), in_order(sampled.rows, &want), in_order(built_in, &want), in_order(by_name.rows, &want));

    // the instruments that come with the app first: they play on every computer
    let mut out = if by_name.is_empty() && crate::named::list_in(&s.env.settings).items.is_empty() { vec![] } else { section("Instruments", "", &by_name, want.page, PAGE_NAMED) };
    out.extend(section("Plugins", "", &plugins, want.page, PAGE_PLUGINS));
    if want.page == 1 && !defaults.rows.is_empty() {
        out.push("Other plugins, their default sound only:".into());
        out.extend(defaults.rows.iter().map(line));
    }
    out.extend(section("Sampled instruments", "", &sampled, want.page, PAGE_SAMPLED));
    out.extend(section("Built-in", ", to build a sound yourself (guide topic synth) or play your own samples", &built_in, want.page, PAGE_BUILT_IN));
    let unused: Vec<&str> = want
        .terms
        .iter()
        .enumerate()
        .filter(|(i, _)| !plugins.iter().chain(&sampled).chain(&built_in).chain(&by_name).any(|r| r.hit[*i]))
        .map(|(_, t)| t.text.as_str())
        .collect();
    if !unused.is_empty() {
        out.push(format!("No name and no measurement matched: {}. Say it another way.", unused.join(", ")));
    }
    let more = by_name.len() > want.page * PAGE_NAMED || plugins.len() > want.page * PAGE_PLUGINS || sampled.len() > want.page * PAGE_SAMPLED || built_in.len() > want.page * PAGE_BUILT_IN;
    if more {
        let asked: Vec<String> = a.iter().filter(|x| !x.starts_with("page=")).cloned().collect();
        out.push(format!("Next rows: instruments {} page={}", super::join_tokens(&asked), want.page + 1));
    }
    if untested > 0 {
        out.push(format!("{untested} sounds aren't tested yet. Run the same search again for more."));
    }
    if want.page == 1 {
        // an instrument folder that doesn't pass its checks is not in the lists: say why
        out.extend(crate::instfile::library_in(&s.env.settings).errors.iter().map(|e| format!("Instrument not loaded: {e}")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str) -> Vec<String> {
        words(text)
    }

    fn want(text: &str) -> Want {
        parse(&text.split(' ').map(String::from).collect::<Vec<_>>()).unwrap()
    }

    fn facts(tone: &str, attack_ms: i64, sustains: bool) -> SoundFacts {
        SoundFacts { sounds: true, low: 24, high: 96, attack_ms, sustains, tone: tone.into(), ..Default::default() }
    }

    /// A preset row of the plugin `Synth`, read for `want` with these facts.
    fn row(want: &Want, preset: &str, f: Option<SoundFacts>) -> Row {
        let mut r = Row::new(plugin_cmd("Synth", Some(preset)), Some(("vst3:S".into(), Some(preset.into()))), words(preset), vec![], group_of("Synth", preset));
        r.read_name(want);
        r.facts = f;
        r.read_facts(want);
        r
    }

    #[test]
    fn names_split_into_words() {
        assert_eq!(w("Keys/EP Dream"), ["key", "ep", "dream"]);
        assert_eq!(w("trumpet_stac"), ["trumpet", "stac"]);
        assert_eq!(w("WarmPads"), ["warm", "pad"]);
        assert_eq!(w("Bass Basses"), ["bass", "bass"]);
    }

    #[test]
    fn word_endings_are_taken_off() {
        for (typed, same_as) in [("plucked", "pluck"), ("plucking", "pluck"), ("plucky", "pluck"), ("sustained", "sustain"), ("strummed", "strum"), ("noisy", "noise"), ("detuned", "detune"), ("breathy", "breath"), ("leads", "lead"), ("rolled", "roll")] {
            assert_eq!(word(typed), word(same_as), "{typed}");
        }
        // words that only look like they have an ending stay whole
        for whole in ["string", "ring", "swing", "bed", "reed", "key", "bass", "brass", "bee"] {
            assert_eq!(word(whole), whole);
        }
    }

    #[test]
    fn a_short_word_is_not_found_inside_another() {
        let want = want("ep");
        assert_eq!(row(&want, "Deep Step", None).kind, 0);
        assert!(row(&want, "Keys/EP", None).kind > 0);
    }

    #[test]
    fn a_search_is_read_as_kinds_names_and_descriptions() {
        let q = want("glassy plucked lead with a slow tail page=2");
        let got: Vec<(&str, bool, Option<Ask>)> = q.terms.iter().map(|t| (t.text.as_str(), t.kind, t.ask)).collect();
        assert_eq!(got, [("glassy", false, None), ("plucked", false, Some(Ask::Plucked)), ("lead", true, None), ("slow tail", false, Some(Ask::LongTail))]);
        // the noun asks for the kind of instrument too; the describing form doesn't
        assert!(want("pluck").terms[0].kind && want("strings").terms[0].kind);
        assert!(!want("noisy").terms[0].kind);
        assert_eq!(q.page, 2);
        assert_eq!(want("soft attack").terms[0].ask, Some(Ask::SlowAttack));
        assert_eq!(want("short release").terms[0].ask, Some(Ask::ShortTail));
        assert_eq!(want("slow pad").terms[0].ask, Some(Ask::SlowAttack));
        assert!(parse(&["page=0".to_string()]).is_err());
    }

    #[test]
    fn the_kind_of_instrument_counts_before_the_description() {
        let want = want("warm electric piano");
        let ep = row(&want, "Keys/Mellow EP", Some(facts("bright", 5, false)));
        let pad = row(&want, "Pads/Warm Thing", Some(facts("warm", 5, true)));
        assert!(ep.kind > 0 && pad.kind == 0, "{} {}", ep.kind, pad.kind);
        let warm_ep = row(&want, "Keys/Dream EP", Some(facts("warm", 5, false)));
        assert_eq!(warm_ep.kind, ep.kind);
        assert!(warm_ep.fit > ep.fit);
        // the pad is not an electric piano, however warm
        let listed = in_order(fit_by_name(vec![pad, ep, warm_ep], &want, true), &want);
        let names: Vec<&str> = listed.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(names, [plugin_cmd("Synth", Some("Keys/Dream EP")), plugin_cmd("Synth", Some("Keys/Mellow EP"))]);
    }

    #[test]
    fn a_whole_name_is_listed_first_and_the_other_names_with_the_word_stay() {
        for search in ["harp", "banjo thing"] {
            let want = want(search);
            let named = |name: &str| {
                let mut r = Row::new(name.to_string(), None, words(name), vec![], "strings".into());
                r.named = Some(NamedRow { cmd: String::new(), keys: vec![], key_hits: vec![], set: String::new() });
                r.read_name(&want);
                r
            };
            let first = words(search).join(" ");
            let rows = vec![named(&format!("folk {first}")), named(&first), named(&format!("big wide {first}"))];
            let listed = in_order(fit_by_name(rows, &want, true), &want);
            let names: Vec<&str> = listed.iter().map(|r| r.text.as_str()).collect();
            assert_eq!(names.len(), 3, "{search}: {names:?}");
            assert_eq!(names[0], first, "{search}: {names:?}");
        }
    }

    #[test]
    fn a_describing_word_reads_the_measurement_not_the_name() {
        let want = want("bright lead");
        let named_bright = row(&want, "Leads/Bright Star", Some(facts("dark", 5, true)));
        let measures_bright = row(&want, "Leads/Owl", Some(facts("bright", 5, true)));
        assert!(measures_bright.fit > named_bright.fit);
        assert!(!named_bright.hit[0] && measures_bright.hit[0]);
        // with no measurement the name is all there is
        assert!(row(&want, "Leads/Bright Star", None).hit[0]);
    }

    #[test]
    fn levels_use_the_newer_measurements_when_they_are_set() {
        let old = facts("warm", 5, false);
        assert_eq!(level(Ask::Bright, &old), Some(0.0));
        assert_eq!(level(Ask::Warm, &old), Some(1.0));
        assert_eq!(level(Ask::Short, &old), Some(1.0));
        assert_eq!(level(Ask::Long, &old), Some(0.0));
        assert_eq!(level(Ask::Plucked, &old), Some(1.0));
        assert_eq!(level(Ask::Noisy, &old), None);
        // it fades, and how fast wasn't measured
        assert_eq!(level(Ask::LongTail, &old), None);
        assert_eq!(level(Ask::LongTail, &facts("warm", 5, true)), None);
        let new = SoundFacts { mean_hz: 1200.0, decay_ms: 2000, noise: 0.4, pitch: "follows".into(), ..old };
        assert_eq!(level(Ask::LongTail, &new), Some(1.0));
        assert_eq!(level(Ask::ShortTail, &new), Some(0.0));
        assert_eq!(level(Ask::Bright, &new), Some(0.5));
        assert_eq!(level(Ask::Short, &new), Some(0.0));
        assert_eq!(level(Ask::Long, &new), Some(1.0));
        assert_eq!(level(Ask::Noisy, &new), Some(1.0));
        assert_eq!(level(Ask::Clean, &new), Some(0.0));
    }

    #[test]
    fn a_name_with_another_kind_of_instrument_fits_less() {
        let want = want("bass");
        let flute = row(&want, "Bass Flute", None);
        let sub = row(&want, "Sub Bass", None);
        assert_eq!(flute.kind, sub.kind);
        assert!(sub.fit > flute.fit);
        // an upright bass is a bass: `upright` goes with a piano too, but names no instrument
        let upright = row(&want, "upright_bass", None);
        assert_eq!((upright.kind, upright.fit), (sub.kind, sub.fit));
        for w in GOES_WITH_A_KIND {
            assert_eq!(word(w), w);
            assert!(!groups_of(w).is_empty(), "{w} is in no group of RELATED");
        }
    }

    #[test]
    fn rows_that_fit_equally_are_spread_and_the_order_is_fixed() {
        let want = want("lead");
        let mut rows = vec![];
        for (i, name) in ["Bee", "Hof", "Owl", "Pet", "Tok", "Boll", "Cell", "Cray"].iter().enumerate() {
            rows.push(row(&want, &format!("Leads/{name}"), Some(SoundFacts { fingerprint: format!("a{i}"), ..facts("warm", 2, true) })));
        }
        rows.push(row(&want, "Leads/Zebra Bright", Some(SoundFacts { fingerprint: "b".into(), ..facts("bright", 300, true) })));
        rows.push(row(&want, "Mono Leads/Zither Dark", Some(SoundFacts { fingerprint: "c".into(), ..facts("dark", 40, false) })));
        let names = |rows: Vec<Row>| in_order(rows, &want).into_iter().map(|r| r.text.split("preset=").nth(1).unwrap().to_string()).collect::<Vec<_>>();
        let first = names(rows);
        // the other folder and the other sounds come in the first rows, though their names sort last
        assert!(first[..3].contains(&"\"Mono Leads/Zither Dark\"".to_string()), "{first:?}");
        assert!(first[..3].contains(&"\"Leads/Zebra Bright\"".to_string()), "{first:?}");
        // given in another order, the result is the same
        let mut again = vec![];
        again.push(row(&want, "Mono Leads/Zither Dark", Some(SoundFacts { fingerprint: "c".into(), ..facts("dark", 40, false) })));
        again.push(row(&want, "Leads/Zebra Bright", Some(SoundFacts { fingerprint: "b".into(), ..facts("bright", 300, true) })));
        for (i, name) in ["Bee", "Hof", "Owl", "Pet", "Tok", "Boll", "Cell", "Cray"].iter().enumerate().rev() {
            again.push(row(&want, &format!("Leads/{name}"), Some(SoundFacts { fingerprint: format!("a{i}"), ..facts("warm", 2, true) })));
        }
        assert_eq!(names(again), first);
    }

    #[test]
    fn the_row_says_what_was_measured_about_the_pitch() {
        let f = facts("warm", 5, true);
        assert_eq!(facts_text(&f), "warm, sustains, attack 5 ms, plays notes 24-96");
        // an instrument file whose recordings end says how long a note plays, not "sustains"
        assert_eq!(facts_text(&SoundFacts { hold_ms: 5940, ..f.clone() }), "warm, holds 5.9 s, attack 5 ms, plays notes 24-96");
        assert_eq!(facts_text(&SoundFacts { hold_ms: 5940, decay_ms: 9000, ..f.clone() }), "warm, holds 5.9 s, attack 5 ms, plays notes 24-96");
        assert_eq!(facts_text(&SoundFacts { hold_ms: 5940, decay_ms: 3000, ..f.clone() }), "warm, fades out in 3000 ms, attack 5 ms, plays notes 24-96");
        assert_eq!(level(Ask::Held, &f), Some(1.0));
        assert_eq!(level(Ask::Held, &SoundFacts { hold_ms: 5940, ..f.clone() }), Some(0.5));
        let at = |pitch: &str, off_semis: i64, off_cents: f64| facts_text(&SoundFacts { pitch: pitch.into(), off_semis, off_cents, mean_hz: 900.0, ..f.clone() });
        assert_eq!(at("follows", 0, 4.0), "warm, sustains, attack 5 ms, plays notes 24-96");
        assert_eq!(at("follows", -12, 0.0), "warm, sustains, attack 5 ms, plays notes 24-96, sounds an octave lower than written");
        assert_eq!(at("follows", 24, -22.4), "warm, sustains, attack 5 ms, plays notes 24-96, sounds 2 octaves higher than written, 22 cents flat");
        assert_eq!(at("follows", 0, 15.0), "warm, sustains, attack 5 ms, plays notes 24-96");
        assert_eq!(at("follows", 0, 18.0), "warm, sustains, attack 5 ms, plays notes 24-96, 18 cents sharp");
        assert_eq!(at("many", 0, 0.0), "warm, sustains, attack 5 ms, plays notes 24-96, more than one pitch on a key");
        assert_eq!(at("fixed", 0, 0.0), "warm, sustains, attack 5 ms, plays notes 24-96, the same pitch on every key");
        assert_eq!(at("none", 0, 0.0), "warm, sustains, attack 5 ms, plays notes 24-96, no clear pitch");
        assert!(off_key(&SoundFacts { pitch: "follows".into(), off_semis: 7, ..f.clone() }));
        assert!(!off_key(&SoundFacts { pitch: "follows".into(), off_semis: -12, ..f.clone() }));
        assert!(!off_key(&SoundFacts { pitch: "many".into(), off_semis: 7, ..f.clone() }));
        let fading = SoundFacts { sustains: false, decay_ms: 400, noise: 0.5, mean_hz: 900.0, ..f };
        assert_eq!(facts_text(&fading), "warm, fades out in 400 ms, attack 5 ms, noisy, plays notes 24-96");
    }
}
