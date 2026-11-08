//! Named step patterns: the channel rack's data (docs/editor.md, "Channel rack").
//!
//! A pattern is a short loop of hits on a step grid. Each row plays one song sample on one plain
//! track. A pattern sits on the playlist at the bars in `placed`; the clips there are plain audio
//! clips made from the pattern, one per hit, so every renderer plays them as it plays any clip.
//! Editing the pattern makes the placed clips again (`restamp`).
//!
//! A hit starts at its step, plus the swing delay on every second step, and plays until the next
//! hit of its row or the end of the pattern. Its velocity is the clip's gain: 127 is 0 dB.

use crate::py::{self, PyVal};
use crate::song::{name_ok, val, Clip, Num, Pattern, PatternRow, Song};

type R<T> = Result<T, String>;

/// The step grids: note value and steps per bar.
pub const GRIDS: [(&str, usize); 8] =
    [("1/4", 4), ("1/8", 8), ("1/16", 16), ("1/32", 32), ("1/4T", 6), ("1/8T", 12), ("1/16T", 24), ("1/32T", 48)];
pub const DEFAULT_STEP: &str = "1/16";
pub const MAX_BARS: i64 = 64;
pub const SWING_MAX: f64 = 80.0;
pub const FULL: u8 = 127;

pub fn steps_per_bar(step: &str) -> Option<usize> {
    GRIDS.iter().find(|(n, _)| *n == step).map(|(_, k)| *k)
}

/// The signature of bar `k` (0-based) of the pattern. A pattern with no `sig` is 4/4 throughout;
/// a short `sig` repeats its last signature.
pub fn bar_sig(p: &Pattern, k: usize) -> (i64, i64) {
    match p.sig.len() {
        0 => (4, 4),
        n => p.sig[k.min(n - 1)],
    }
}

/// Quarter-note beats in bar `k` of the pattern.
pub fn bar_len(p: &Pattern, k: usize) -> f64 {
    let (n, d) = bar_sig(p, k);
    4.0 * n as f64 / d as f64
}

/// Steps of grid `step` in a bar of `len` beats, when a whole number of them fits.
pub fn steps_in(step: &str, len: f64) -> Option<usize> {
    let x = len * steps_per_bar(step)? as f64 / 4.0;
    ((x - x.round()).abs() < 1e-9 && x.round() >= 1.0).then(|| x.round() as usize)
}

/// Steps in each bar of the pattern.
pub fn layout(p: &Pattern) -> Vec<usize> {
    (0..p.bars as usize).map(|k| steps_in(&p.step, bar_len(p, k)).unwrap_or(0)).collect()
}

/// Beat (from the pattern's start) where each bar starts, and the end after the last: bars + 1 values.
pub fn bar_starts(p: &Pattern) -> Vec<f64> {
    let mut at = 0.0;
    let mut out = vec![at];
    for k in 0..p.bars as usize {
        at += bar_len(p, k);
        out.push(at);
    }
    out
}

/// Steps in the whole pattern.
pub fn step_count(p: &Pattern) -> usize {
    layout(p).iter().sum()
}

/// `3/4`, `7/8`: a signature the song file accepts.
pub fn parse_sig(text: &str) -> R<(i64, i64)> {
    let bad = || format!("'{text}' is not a time signature like 3/4 or 7/8");
    let (n, d) = text.split_once('/').ok_or_else(bad)?;
    let (n, d) = (n.trim().parse::<i64>().map_err(|_| bad())?, d.trim().parse::<i64>().map_err(|_| bad())?);
    if !(1..=64).contains(&n) || !crate::timing::SIG_DENS.contains(&d) {
        return Err(format!("signature {n}/{d}: the top is 1 to 64 and the bottom is 1, 2, 4, 8, 16 or 32"));
    }
    Ok((n, d))
}

/// `sig=` of a pattern: one signature for every bar, or one per bar with commas. -> one per bar.
pub fn parse_sigs(text: &str, bars: i64) -> R<Vec<(i64, i64)>> {
    let v: Vec<(i64, i64)> = text.split(',').map(parse_sig).collect::<R<_>>()?;
    match v.len() {
        1 => Ok(vec![v[0]; bars as usize]),
        n if n as i64 == bars => Ok(v),
        n => Err(format!("sig= is one signature or one per bar; the pattern has {bars} bar{} and got {n}", if bars == 1 { "" } else { "s" })),
    }
}

/// The signatures as the file and the command line write them: nothing when every bar is 4/4.
pub fn sig_text(p: &Pattern) -> String {
    if p.sig.iter().all(|s| *s == (4, 4)) {
        return String::new();
    }
    (0..p.bars as usize).map(|k| bar_sig(p, k)).map(|(n, d)| format!("{n}/{d}")).collect::<Vec<_>>().join(",")
}

fn fail<T>(w: &str, m: &str) -> R<T> {
    Err(format!("{w}: {m}"))
}

// ---------------------------------------------------------------- the step line
/// One step of a row: a velocity (0 = no hit), and for a hit its pan and pitch.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Step {
    pub vel: u8,
    /// Percent, -100 (left) to 100 (right); 0 is centred.
    pub pan: i16,
    /// Hundredths of a semitone; 0 plays the sample as it is.
    pub pitch: i32,
}

impl Step {
    pub const REST: Step = Step { vel: 0, pan: 0, pitch: 0 };
    pub fn hit(vel: u8) -> Step {
        Step { vel, pan: 0, pitch: 0 }
    }
}

pub const PAN_MAX: i16 = 100;
/// Most a step's pitch goes either way, in hundredths of a semitone.
pub const PITCH_MAX: i32 = 2400;

/// `-40`, `7`, `-3.5` after a `p` or `t` mark: a signed number with an optional `+`. Pitch may
/// have up to two decimals and comes back in hundredths.
fn mark_num(text: &str, what: &str, tk: &str) -> R<i32> {
    let bad = || format!("bad step '{tk}': {what} is a number like {}", if what == "pan" { "p-40" } else { "t7 or t-3.5" });
    let t = text.strip_prefix('+').unwrap_or(text);
    if what == "pan" {
        return t.parse::<i32>().map_err(|_| bad());
    }
    let (sign, body) = match t.strip_prefix('-') {
        Some(b) => (-1, b),
        None => (1, t),
    };
    let (whole, frac) = body.split_once('.').unwrap_or((body, ""));
    if whole.is_empty() || !whole.bytes().all(|c| c.is_ascii_digit()) || frac.len() > 2 || !frac.bytes().all(|c| c.is_ascii_digit()) {
        return Err(bad());
    }
    let w: i32 = whole.parse().map_err(|_| bad())?;
    let f: i32 = if frac.is_empty() { 0 } else { format!("{frac:0<2}").parse().map_err(|_| bad())? };
    Ok(sign * (w * 100 + f))
}

/// One step token: `-`, `x`, `x@80`, and after the velocity the marks `p<-100..100>` (pan, percent)
/// and `t<semitones>` (pitch), in that order: `x@80p-40t7`. A zero mark is the same as none.
fn parse_step(tk: &str) -> R<Step> {
    if tk == "-" {
        return Ok(Step::REST);
    }
    let bad = || format!("bad step '{tk}': use x, x@<1-127>, - or marks after it like x@90p-40t7");
    let rest = tk.strip_prefix('x').ok_or_else(bad)?;
    let (vel, marks) = match rest.strip_prefix('@') {
        Some(r) => {
            let n = r.bytes().take_while(|c| c.is_ascii_digit()).count();
            match r[..n].parse::<u8>() {
                Ok(v) if (1..=127).contains(&v) => (v, &r[n..]),
                _ => return Err(bad()),
            }
        }
        None => (FULL, rest),
    };
    let mut st = Step::hit(vel);
    let mut m = marks;
    if let Some(r) = m.strip_prefix('p') {
        let end = r.find('t').unwrap_or(r.len());
        let v = mark_num(&r[..end], "pan", tk)?;
        if !(-(PAN_MAX as i32)..=PAN_MAX as i32).contains(&v) {
            return Err(format!("bad step '{tk}': pan is -100 to 100"));
        }
        st.pan = v as i16;
        m = &r[end..];
    }
    if let Some(r) = m.strip_prefix('t') {
        let v = mark_num(r, "pitch", tk)?;
        if !(-PITCH_MAX..=PITCH_MAX).contains(&v) {
            return Err(format!("bad step '{tk}': pitch is -24 to 24 semitones"));
        }
        st.pitch = v;
        m = "";
    }
    if !m.is_empty() {
        return Err(bad());
    }
    Ok(st)
}

/// The step as the line writes it: `x`, `x@80`, `x@80p-40t7`, `-`. Marks of 0 are left out.
fn fmt_step(s: &Step) -> String {
    if s.vel == 0 {
        return "-".to_string();
    }
    let mut t = if s.vel == FULL { "x".to_string() } else { format!("x@{}", s.vel) };
    if s.pan != 0 {
        t.push_str(&format!("p{}", s.pan));
    }
    if s.pitch != 0 {
        let a = s.pitch.abs();
        t.push_str(&format!("t{}{}", if s.pitch < 0 { "-" } else { "" }, a / 100));
        match (a % 100, a % 10) {
            (0, _) => {}
            (f, 0) => t.push_str(&format!(".{}", f / 10)),
            (f, _) => t.push_str(&format!(".{f:02}")),
        }
    }
    t
}

/// One row's step line -> a step each. Tokens: `x` (velocity 127), `x@80`, `-`, each hit with
/// optional pan and pitch marks (`x@80p-40t7`); `|` between bars is allowed anywhere and ignored.
pub fn parse_steps(text: &str, want: usize) -> R<Vec<Step>> {
    let mut out = vec![];
    for tk in py::split(&text.replace('|', " ")) {
        out.push(parse_step(tk)?);
    }
    if out.len() != want {
        return Err(format!("the row has {} steps; the pattern has {want}", out.len()));
    }
    Ok(out)
}

/// A step each -> the step line, one bar per `|`.
pub fn fmt_steps(steps: &[Step], per_bar: usize) -> String {
    steps.chunks(per_bar.max(1)).map(|bar| bar.iter().map(fmt_step).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" | ")
}

/// Velocities -> the step line (hits with no marks).
pub fn fmt_vels(vel: &[u8], per_bar: usize) -> String {
    fmt_steps(&vel.iter().map(|&v| if v == 0 { Step::REST } else { Step::hit(v) }).collect::<Vec<_>>(), per_bar)
}

/// A step each -> the step line, one bar per `|`, with `layout` steps in each bar.
pub fn fmt_bars(steps: &[Step], layout: &[usize]) -> String {
    let mut at = 0;
    let bars: Vec<String> = layout
        .iter()
        .map(|&n| {
            let bar = fmt_steps(&steps[at..at + n], n);
            at += n;
            bar
        })
        .collect();
    bars.join(" | ")
}

/// A line of rests as long as the pattern.
pub fn empty_steps(bars: i64, step: &str) -> String {
    fmt_steps(&vec![Step::REST; steps_per_bar(step).unwrap_or(16) * bars as usize], steps_per_bar(step).unwrap_or(16))
}

/// A line of rests laid out as the pattern's bars.
pub fn empty_line(p: &Pattern) -> String {
    let l = layout(p);
    fmt_bars(&vec![Step::REST; l.iter().sum()], &l)
}

pub fn row_steps(p: &Pattern, r: &PatternRow) -> R<Vec<Step>> {
    parse_steps(&r.steps, step_count(p)).map_err(|e| format!("pattern {} row {}: {e}", p.name, r.track))
}

// ---------------------------------------------------------------- hits and clips
/// One hit: the row, its start and length in beats from the pattern's start, and its velocity.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub row: usize,
    pub start: f64,
    pub len: f64,
    pub vel: u8,
    pub pan: i16,
    pub pitch: i32,
}

/// The swing delay of step `step` of a bar, in beats: every second step plays late, `swing` percent of the way
/// through its pair (50 is straight).
pub fn delay(p: &Pattern, step: usize) -> f64 {
    if step % 2 == 1 {
        let len = 4.0 / steps_per_bar(&p.step).unwrap_or(16) as f64;
        (p.swing.v - 50.0) / 100.0 * 2.0 * len
    } else {
        0.0
    }
}

pub fn hits(p: &Pattern) -> R<Vec<Hit>> {
    let per = steps_per_bar(&p.step).ok_or_else(|| format!("pattern {}: step {} is not a grid", p.name, p.step))?;
    let len = 4.0 / per as f64;
    let l = layout(p);
    let starts = bar_starts(p);
    let end = starts[p.bars as usize];
    // step -> (beat it starts at, swing delay): every second step of a bar plays late
    let mut at = vec![];
    for (k, &n) in l.iter().enumerate() {
        for j in 0..n {
            at.push(starts[k] + j as f64 * len + delay(p, j));
        }
    }
    let mut out = vec![];
    for (ri, r) in p.rows.iter().enumerate() {
        let vel = row_steps(p, r)?;
        let on: Vec<usize> = (0..vel.len()).filter(|&i| vel[i].vel > 0).collect();
        for (k, &i) in on.iter().enumerate() {
            let start = at[i];
            let stop = match on.get(k + 1) {
                Some(&j) => at[j],
                None => end,
            };
            out.push(Hit { row: ri, start, len: stop - start, vel: vel[i].vel, pan: vel[i].pan, pitch: vel[i].pitch });
        }
    }
    Ok(out)
}

/// The gain of a velocity, in dB (127 = 0 dB).
pub fn gain_of(vel: u8) -> f64 {
    py::round(20.0 * (vel as f64 / 127.0).log10(), 2)
}

/// The velocity a gain stands for.
pub fn vel_of(gain_db: f64) -> u8 {
    ((127.0 * 10f64.powf(gain_db / 20.0)).round() as i64).clamp(1, 127) as u8
}

/// The clips of one placement of the pattern, starting at bar `at`.
pub fn clips_at(p: &Pattern, at: i64) -> R<Vec<Clip>> {
    let mut out = vec![];
    let starts = bar_starts(p);
    // the 0-based bar of the pattern that holds a beat
    let bar_of = |x: f64| starts[..p.bars as usize].iter().rposition(|s| *s <= x).unwrap_or(0);
    for h in hits(p)? {
        let r = &p.rows[h.row];
        let k = bar_of(h.start + 1e-9);
        let bar = at + k as i64;
        let beat = h.start - starts[k];
        let end = at + bar_of(h.start + h.len - 1e-9) as i64;
        let mut c = Clip::new(&r.track, [bar, end.max(bar)], &r.sample);
        c.beat = Num::f(py::round(1.0 + beat, 6));
        c.beats = Some(Num::f(py::round(h.len, 6)));
        c.gain_db = Num::f(gain_of(h.vel));
        c.pan = Num::f(py::round(h.pan as f64 / 100.0, 6));
        c.pitch = Num::f(py::round(h.pitch as f64 / 100.0, 6));
        out.push(c);
    }
    Ok(out)
}

fn same(a: &Clip, b: &Clip) -> bool {
    a.track == b.track
        && a.bars == b.bars
        && a.sample == b.sample
        && a.notes.is_none()
        && b.notes.is_none()
        && (a.beat.v - b.beat.v).abs() < 1e-5
        && match (a.beats, b.beats) {
            (Some(x), Some(y)) => (x.v - y.v).abs() < 1e-5,
            _ => false,
        }
        && (a.gain_db.v - b.gain_db.v).abs() < 0.006
        && (a.pan.v - b.pan.v).abs() < 1e-5
        && (a.pitch.v - b.pitch.v).abs() < 1e-5
}

/// Take the clips of one placement out of the song. -> how many were found. A clip the user
/// moved or changed no longer matches, so it stays.
pub fn take_placed(song: &mut Song, p: &Pattern, at: i64) -> R<usize> {
    let mut found = 0;
    for g in clips_at(p, at)? {
        if let Some(i) = song.clips.iter().position(|c| same(c, &g)) {
            song.clips.remove(i);
            found += 1;
        }
    }
    Ok(found)
}

/// The pattern changed from `old` to `new`: replace the clips of every placement. A placement
/// whose clips are all gone (the user deleted or moved them) is dropped. -> (placements kept,
/// placements dropped).
pub fn restamp(song: &mut Song, old: &Pattern, new: &mut Pattern) -> R<(usize, usize)> {
    let mut kept = vec![];
    let mut dropped = 0;
    for &at in &old.placed {
        let n = clips_at(old, at)?.len();
        let found = take_placed(song, old, at)?;
        if n == 0 || found > 0 {
            kept.push(at);
        } else {
            dropped += 1;
        }
    }
    new.placed = kept.clone();
    for &at in &kept {
        let end = at + new.bars - 1;
        if end > song.info.bars {
            return Err(format!("pattern {} placed at bar {at} would end at bar {end}; the song has {} bars", new.name, song.info.bars));
        }
        song.clips.extend(clips_at(new, at)?);
    }
    Ok((kept.len(), dropped))
}

// ---------------------------------------------------------------- checks
/// The song's bars from `at` on must be as long as the pattern's bars, or the steps would not
/// land on the beats the grid shows.
pub fn fits(song: &Song, p: &Pattern, at: i64) -> R<()> {
    if at < 1 || at + p.bars - 1 > song.info.bars {
        return Ok(()); // the caller reports a run past the song
    }
    let t = song.timing();
    for k in 0..p.bars as usize {
        let bar = at + k as i64;
        let (n, d) = t.sig_at_bar(bar);
        let (have, want) = (t.bar_beats(bar), bar_len(p, k));
        if (have - want).abs() > 1e-9 {
            let (pn, pd) = bar_sig(p, k);
            return Err(format!(
                "pattern {} placed at bar {at}: bar {bar} is {n}/{d} but bar {} of the pattern is {pn}/{pd}; use pattern set {} sig=... or move the signature change",
                p.name,
                k + 1,
                p.name
            ));
        }
    }
    Ok(())
}

pub fn check_all(song: &Song) -> R<()> {
    let mut seen = std::collections::HashSet::new();
    for p in &song.patterns {
        let w = format!("pattern {}", p.name);
        if !name_ok(&p.name) {
            return fail("pattern name", &format!("'{}': use letters, digits, '_' and '-' only", p.name));
        }
        if !seen.insert(p.name.clone()) {
            return fail(&w, "appears twice");
        }
        if !(1..=MAX_BARS).contains(&p.bars) {
            return fail(&w, &format!("bars {} is outside 1 .. {MAX_BARS}", p.bars));
        }
        if steps_per_bar(&p.step).is_none() {
            return fail(&w, &format!("step '{}': use one of {}", p.step, GRIDS.iter().map(|g| g.0).collect::<Vec<_>>().join(", ")));
        }
        if !p.sig.is_empty() && p.sig.len() as i64 != p.bars {
            return fail(&w, &format!("sig has {} signatures; the pattern has {} bars", p.sig.len(), p.bars));
        }
        for (k, &n) in layout(p).iter().enumerate() {
            if n == 0 {
                let (a, b) = bar_sig(p, k);
                return fail(&w, &format!("step {} does not fit a {a}/{b} bar (bar {}); use a finer step", p.step, k + 1));
            }
        }
        if !(p.swing.v >= 50.0 && p.swing.v <= SWING_MAX) {
            return fail(&w, &format!("swing {} is outside 50 .. {}", p.swing.repr(), py::g(SWING_MAX)));
        }
        let mut last = 0;
        for &b in &p.placed {
            if b <= last {
                return fail(&w, "placed bars must be in order, each once");
            }
            if b < 1 || b + p.bars - 1 > song.info.bars {
                return fail(&w, &format!("placed at bar {b}: the pattern runs past the song's {} bars", song.info.bars));
            }
            if b < last + p.bars && last > 0 {
                return fail(&w, &format!("placed at bar {b} overlaps its placement at bar {last}"));
            }
            fits(song, p, b)?;
            last = b;
        }
        let mut tracks = std::collections::HashSet::new();
        for r in &p.rows {
            let t = song.track(&r.track).map_err(|e| format!("{w}: {e}"))?;
            if t.kind != "track" {
                return fail(&w, &format!("'{}' is a {} track; rows go on plain tracks", r.track, t.kind));
            }
            if !tracks.insert(r.track.clone()) {
                return fail(&w, &format!("two rows on track {}", r.track));
            }
            if r.sample.contains('.') {
                return fail(&w, &format!("sample '{}': a row plays a whole sample, not a slice", r.sample));
            }
            song.sample(&r.sample).map_err(|e| format!("{w}: {e}"))?;
            row_steps(p, r)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- file
pub fn from_value(d: &PyVal, i: usize) -> R<Pattern> {
    let w = format!("patterns[{i}]");
    let PyVal::Dict(m) = d else { return fail(&w, "must be a table") };
    const ALLOWED: [&str; 7] = ["name", "bars", "step", "swing", "sig", "placed", "rows"];
    let mut bad: Vec<&String> = m.keys().filter(|k| !ALLOWED.contains(&k.as_str())).collect();
    bad.sort();
    if !bad.is_empty() {
        return fail(&w, &format!("unknown key {}; allowed: {}", bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "), ALLOWED.join(", ")));
    }
    let Some(PyVal::Str(name)) = m.get("name") else { return fail(&w, "needs a name") };
    let w = format!("pattern {name}");
    let bars = match m.get("bars") {
        None => 1,
        Some(PyVal::Int(n)) => *n,
        Some(o) => return fail(&w, &format!("bars must be a whole number, got {}", o.repr())),
    };
    let step = match m.get("step") {
        None => DEFAULT_STEP.to_string(),
        Some(PyVal::Str(s)) => s.clone(),
        Some(o) => return fail(&w, &format!("step must be a note value like 1/16, got {}", o.repr())),
    };
    let swing = match m.get("swing") {
        None => Num::f(50.0),
        Some(PyVal::Int(n)) => Num::i(*n),
        Some(PyVal::Float(x)) => Num::f(*x),
        Some(o) => return fail(&w, &format!("swing must be a number, got {}", o.repr())),
    };
    let mut sig = vec![];
    if let Some(v) = m.get("sig") {
        let PyVal::List(l) = v else { return fail(&w, "sig must be a list of signatures like [\"3/4\", \"4/4\"]") };
        for s in l {
            let PyVal::Str(t) = s else { return fail(&w, &format!("sig: {} is not a signature like 3/4", s.repr())) };
            sig.push(parse_sig(t).map_err(|e| format!("{w}: sig: {e}"))?);
        }
    }
    let mut placed = vec![];
    if let Some(v) = m.get("placed") {
        let PyVal::List(l) = v else { return fail(&w, "placed must be a list of bar numbers") };
        for b in l {
            let PyVal::Int(n) = b else { return fail(&w, &format!("placed: {} is not a bar number", b.repr())) };
            placed.push(*n);
        }
    }
    let mut rows = vec![];
    if let Some(v) = m.get("rows") {
        let PyVal::List(l) = v else { return fail(&w, "rows must be a list of { track, sample, steps }") };
        for (j, r) in l.iter().enumerate() {
            let PyVal::Dict(rm) = r else { return fail(&w, &format!("rows[{j}] must be a table")) };
            if let Some(k) = rm.keys().find(|k| !["track", "sample", "steps"].contains(&k.as_str())) {
                return fail(&w, &format!("rows[{j}]: unknown key {k}; allowed: track, sample, steps"));
            }
            let get = |k: &str| -> R<String> {
                match rm.get(k) {
                    Some(PyVal::Str(s)) => Ok(s.clone()),
                    _ => fail(&w, &format!("rows[{j}] needs {k}")),
                }
            };
            rows.push(PatternRow { track: get("track")?, sample: get("sample")?, steps: get("steps")? });
        }
    }
    Ok(Pattern { name: name.clone(), bars, step, swing, sig, placed, rows })
}

pub fn dump(p: &Pattern) -> Vec<String> {
    let q = |s: &str| py::json_str(s, false);
    let mut out = vec!["[[patterns]]".to_string(), format!("name = {}", q(&p.name)), format!("bars = {}", p.bars), format!("step = {}", q(&p.step))];
    if p.swing.v != 50.0 {
        out.push(format!("swing = {}", val(&p.swing.pyval())));
    }
    if !sig_text(p).is_empty() {
        let list: Vec<String> = (0..p.bars as usize).map(|k| { let (n, d) = bar_sig(p, k); q(&format!("{n}/{d}")) }).collect();
        out.push(format!("sig = [{}]", list.join(", ")));
    }
    if !p.placed.is_empty() {
        out.push(format!("placed = [{}]", p.placed.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(", ")));
    }
    if !p.rows.is_empty() {
        out.push("rows = [".into());
        for r in &p.rows {
            out.push(format!("  {{ track = {}, sample = {}, steps = {} }},", q(&r.track), q(&r.sample), q(&r.steps)));
        }
        out.push("]".into());
    }
    out
}

/// Move the hits of a row to a new grid, length or signatures (`sig`: one per new bar, or empty
/// for 4/4). A hit goes to the same beat of its bar; hits past the end of a shorter bar or pattern
/// go. Hits that don't land on a step of the new grid are an error (the caller says which
/// pattern).
pub fn convert(p: &Pattern, step: &str, bars: i64, sig: &[(i64, i64)]) -> R<Vec<(String, String)>> {
    steps_per_bar(&p.step).ok_or("bad step")?;
    if steps_per_bar(step).is_none() {
        return Err(format!("step '{step}': use one of {}", GRIDS.iter().map(|g| g.0).collect::<Vec<_>>().join(", ")));
    }
    let q = Pattern { bars, step: step.to_string(), sig: sig.to_vec(), ..p.clone() };
    let to = layout(&q);
    if let Some(k) = to.iter().position(|&n| n == 0) {
        let (a, b) = bar_sig(&q, k);
        return Err(format!("step {step} does not fit a {a}/{b} bar (bar {}); use a finer step", k + 1));
    }
    let from = layout(p);
    let old_len = 4.0 / steps_per_bar(&p.step).unwrap() as f64;
    let new_len = 4.0 / steps_per_bar(step).unwrap() as f64;
    let mut out = vec![];
    for r in &p.rows {
        let vel = row_steps(p, r)?;
        let mut new = vec![Step::REST; to.iter().sum()];
        let mut at = 0;
        for (bar, &n) in from.iter().enumerate() {
            for j in 0..n {
                let v = vel[at + j];
                if v.vel == 0 || bar >= to.len() {
                    continue;
                }
                let pos = j as f64 * old_len; // beats into the bar
                if pos >= bar_len(&q, bar) - 1e-9 {
                    continue;
                }
                let x = pos / new_len;
                if (x - x.round()).abs() > 1e-9 {
                    return Err(format!("row {} has hits that don't land on the {step} grid; clear them or choose a finer step", r.track));
                }
                new[to[..bar].iter().sum::<usize>() + x.round() as usize] = v;
            }
            at += n;
        }
        out.push((r.track.clone(), fmt_bars(&new, &to)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steps per bar that every grid divides.
    const UNIT: usize = 96;

    #[test]
    fn convert_between_every_pair_of_grids() {
        assert!(GRIDS.iter().all(|g| UNIT % g.1 == 0));
        // a hit on every downbeat lands on every grid; 1/8 to 1/32 was out of bounds before
        for (from, n) in GRIDS {
            let mut steps = vec!["-"; n];
            steps[0] = "x";
            let p = pat(from, 1, 50.0, vec![("kick", &steps.join(" "))]);
            for (to, m) in GRIDS {
                let rows = convert(&p, to, 1, &[]).unwrap_or_else(|e| panic!("{from} to {to}: {e}"));
                let mut want = vec![0u8; m];
                want[0] = 127;
                assert_eq!(rows[0].1, fmt_vels(&want, m), "{from} to {to}");
            }
        }
        // a hit on the 3rd eighth is beat 2: fine on 1/32, not on 1/4T
        let p = pat("1/8", 1, 50.0, vec![("hat", "- - x - - - - -")]);
        assert!(convert(&p, "1/32", 1, &[]).is_ok());
        assert!(convert(&p, "1/4T", 1, &[]).is_err());
    }

    fn pat(step: &str, bars: i64, swing: f64, rows: Vec<(&str, &str)>) -> Pattern {
        Pattern {
            name: "p".into(),
            bars,
            step: step.into(),
            swing: Num::f(swing),
            sig: vec![],
            placed: vec![],
            rows: rows.into_iter().map(|(t, s)| PatternRow { track: t.into(), sample: t.into(), steps: s.into() }).collect(),
        }
    }

    #[test]
    fn step_lines() {
        let vels = |t: &str, n: usize| parse_steps(t, n).unwrap().iter().map(|s| s.vel).collect::<Vec<_>>();
        assert_eq!(vels("x - x@64 - | - - - x", 8), vec![127, 0, 64, 0, 0, 0, 0, 127]);
        assert!(parse_steps("x - y", 3).unwrap_err().contains("bad step 'y'"));
        assert!(parse_steps("x@0", 1).is_err() && parse_steps("x@128", 1).is_err());
        assert!(parse_steps("x -", 3).unwrap_err().contains("2 steps"));
        assert_eq!(fmt_vels(&[127, 0, 64, 0, 0, 0, 0, 1], 4), "x - x@64 - | - - - x@1");
        assert_eq!(empty_steps(1, "1/8"), "- - - - - - - -");
    }

    #[test]
    fn pan_and_pitch_marks() {
        let one = |t: &str| parse_steps(t, 1).unwrap()[0];
        assert_eq!(one("x@80p-40t7"), Step { vel: 80, pan: -40, pitch: 700 });
        assert_eq!(one("xp+40"), Step { vel: 127, pan: 40, pitch: 0 });
        assert_eq!(one("xt-3.5"), Step { vel: 127, pan: 0, pitch: -350 });
        assert_eq!(one("x@9t0.25"), Step { vel: 9, pan: 0, pitch: 25 });
        // a zero mark is no mark, and the line is written the short way
        assert_eq!(fmt_steps(&[one("x@80p0t0.0"), one("xp100t-24"), one("xt1.05"), one("xt0.5")], 4), "x@80 xp100t-24 xt1.05 xt0.5");
        assert_eq!(parse_steps(&fmt_steps(&[one("x@3p-7t-11.2")], 1), 1).unwrap(), vec![one("x@3p-7t-11.2")]);
        for bad in ["xp101", "xp-101", "xt24.01", "xt-25", "xt1.234", "xt", "xp", "xpt3", "xt3p4", "x@5q", "-p3", "xt.5", "xtx"] {
            assert!(parse_steps(bad, 1).is_err(), "{bad}");
        }
    }

    #[test]
    fn marks_reach_the_clips() {
        let mut p = pat("1/4", 1, 50.0, vec![("k", "x@100p-50t7 - x -")]);
        p.rows[0].sample = "kick".into();
        let c = clips_at(&p, 1).unwrap();
        assert_eq!((c[0].pan.v, c[0].pitch.v), (-0.5, 7.0));
        assert_eq!((c[1].pan.v, c[1].pitch.v), (0.0, 0.0));
        assert!(!same(&c[0], &c[1]));
    }

    #[test]
    fn hits_hold_until_the_next_hit() {
        let p = pat("1/4", 1, 50.0, vec![("k", "x - x@64 -")]);
        let h = hits(&p).unwrap();
        assert_eq!(h, vec![Hit { row: 0, start: 0.0, len: 2.0, vel: 127, pan: 0, pitch: 0 }, Hit { row: 0, start: 2.0, len: 2.0, vel: 64, pan: 0, pitch: 0 }]);
    }

    #[test]
    fn swing_delays_every_second_step() {
        // 1/16 steps are 0.25 beat; 2/3 swing puts the second of a pair 2/3 of the way (0.5 beat pair)
        let p = pat("1/16", 1, 200.0 / 3.0, vec![("h", "x x x x - - - - - - - - - - - -")]);
        let h = hits(&p).unwrap();
        let third = 0.5 / 6.0 * 2.0 * 0.5; // (66.7-50)/100 * 2 * 0.25
        assert!((h[1].start - (0.25 + third)).abs() < 1e-9);
        assert!((h[0].len - (0.25 + third)).abs() < 1e-9);
        assert!((h[1].len - (0.25 - third)).abs() < 1e-9);
        assert!((h[3].start + h[3].len - 4.0).abs() < 1e-9);
    }

    #[test]
    fn clips_carry_position_length_and_gain() {
        let mut p = pat("1/8", 2, 50.0, vec![("k", "x - - - - - - x@64 | - - - - x - - -")]);
        p.rows[0].sample = "kick".into();
        let c = clips_at(&p, 5).unwrap();
        assert_eq!(c.len(), 3);
        assert_eq!((c[0].bars, c[0].beat.v, c[0].beats.unwrap().v, c[0].gain_db.v), ([5, 5], 1.0, 3.5, 0.0));
        assert_eq!((c[1].bars, c[1].beat.v, c[1].beats.unwrap().v), ([5, 6], 4.5, 2.5));
        assert_eq!(c[1].gain_db.v, -5.95);
        assert_eq!((c[2].bars, c[2].beat.v, c[2].beats.unwrap().v), ([6, 6], 3.0, 2.0));
        assert_eq!(c[2].sample, "kick");
    }

    #[test]
    fn the_file_checks_patterns() {
        let base = "[song]\nname = \"t\"\nbars = 4\n\n[samples.k]\nfrom = \"a.wav\"\nedits = []\n\n[[tracks]]\nname = \"kick\"\n\n";
        let ok = format!("{base}[[patterns]]\nname = \"a\"\nbars = 1\nstep = \"1/8\"\nswing = 60.0\nplaced = [2]\nrows = [\n  {{ track = \"kick\", sample = \"k\", steps = \"x - - - x@90 - - -\" }},\n]\n");
        assert_eq!(Song::loads(&ok, None).unwrap().dumps(), ok);
        let bad = |from: &str, to: &str| Song::loads(&ok.replace(from, to), None).unwrap_err();
        assert!(bad("bars = 1", "bars = 0").contains("bars 0 is outside 1 .. 64"));
        assert!(bad("1/8", "1/7").contains("step '1/7'"));
        assert!(bad("60.0", "99.0").contains("swing 99.0 is outside 50 .. 80"));
        assert!(bad("[2]", "[5]").contains("runs past the song's 4 bars"));
        assert!(bad("\"kick\", sample", "\"nope\", sample").contains("no track 'nope'"));
        assert!(bad("\"k\", steps", "\"zz\", steps").contains("no sample 'zz'"));
        assert!(bad("x - - - x@90", "x - - x@90").contains("7 steps; the pattern has 8"));
        assert!(bad("name = \"a\"", "name = \"a\"\ncolor = 3").contains("unknown key color"));
        assert!(bad("name = \"a\"", "name = \"a b\"").contains("letters, digits"));
    }

    #[test]
    fn velocity_and_gain_round_trip() {
        for v in 1..=127u8 {
            assert_eq!(vel_of(gain_of(v)), v, "velocity {v}");
        }
    }

    #[test]
    fn converting_keeps_hits_on_the_grid() {
        let p = pat("1/8", 1, 50.0, vec![("k", "x - x@50 - - - - -")]);
        let c = convert(&p, "1/16", 2, &[]).unwrap();
        assert_eq!(c[0].1, "x - - - x@50 - - - - - - - - - - - | - - - - - - - - - - - - - - - -");
        let q = pat("1/16", 1, 50.0, vec![("k", "x x - - - - - - - - - - - - - -")]);
        assert!(convert(&q, "1/8", 1, &[]).unwrap_err().contains("don't land"));
        assert!(convert(&p, "1/3", 1, &[]).is_err());
    }
}
