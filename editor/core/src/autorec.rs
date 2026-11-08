//! Recording knob moves into automation lanes (touch mode). While automation record is on and the
//! song plays, a fader, pan, effect knob, instrument knob or plugin parameter that is held (or a
//! MIDI-learned control that moves) writes into its lane; releasing it ends the pass. A pass is
//! thinned to a few points and goes into the song as one `automate` line with the lane's whole new
//! point list, so it is one undo step. Outside the bars the pass covers the lane keeps its old
//! values (a new lane holds the value the control had when it was touched).
//!
//! The position is the player's (a bar from its timeline frame), so the points land where the
//! move was heard. docs/editor.md, "Recording knob moves".

use music_model::py;
use music_model::song::{AutoPoint, Bend, FxRef, Song};
use serde::{Deserialize, Serialize};

/// What a recorded lane moves, as `automate` names it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Lane {
    pub track: String,
    /// `volume`, `pan`, a built-in effect's parameter name or a plugin's parameter id.
    pub param: String,
    /// The effect's place in the chain (`"2"`), `"instrument"`, or None for volume and pan.
    #[serde(default)]
    pub fx: Option<String>,
}

impl Lane {
    /// The lane in the song this one is (param and fx as the song file has them).
    fn stored(&self) -> (String, Option<FxRef>) {
        let p = match self.param.to_lowercase().as_str() {
            "volume" | "vol" | "volume_db" => "volume_db".to_string(),
            "pan" => "pan".to_string(),
            _ => self.param.clone(),
        };
        let fx = self.fx.as_ref().map(|f| match f.parse::<i64>() {
            Ok(n) => FxRef::N(n),
            Err(_) => FxRef::Name(f.clone()),
        });
        (p, fx)
    }
}

/// One held stretch of a pass: (bar, value) in the order they came.
type Segment = Vec<(f64, f64)>;

struct Pass {
    lane: Lane,
    /// Values closer than this to the thinned line are left out.
    tol: f64,
    /// A loop jump back ends a segment and starts the next.
    segments: Vec<Segment>,
}

/// The passes being recorded.
#[derive(Default)]
pub struct Recorder {
    passes: Vec<Pass>,
}

impl Recorder {
    pub fn new() -> Recorder {
        Recorder::default()
    }

    /// Is the lane held now?
    pub fn holding(&self, lane: &Lane) -> bool {
        self.passes.iter().any(|p| p.lane == *lane)
    }

    /// The control was touched (or moved while not held): a pass starts at `bar`. `tol` is the
    /// thinning tolerance in the parameter's values (half a percent of its range, say).
    pub fn touch(&mut self, lane: Lane, bar: f64, value: f64, tol: f64) {
        if self.holding(&lane) {
            self.moved(&lane, bar, value);
            return;
        }
        self.passes.push(Pass { lane, tol, segments: vec![vec![(bar, value)]] });
    }

    /// The held control has `value` at `bar`.
    pub fn moved(&mut self, lane: &Lane, bar: f64, value: f64) {
        let Some(p) = self.passes.iter_mut().find(|p| p.lane == *lane) else { return };
        let seg = p.segments.last_mut().unwrap();
        let last = *seg.last().unwrap();
        if bar < last.0 {
            // the loop jumped back: the next segment starts here with the value held
            p.segments.push(vec![(bar, value)]);
        } else if bar == last.0 {
            *seg.last_mut().unwrap() = (bar, value);
        } else {
            seg.push((bar, value));
        }
    }

    /// The control was let go at `bar`: the pass ends. The `automate` line that puts it in the
    /// song, or None when the lane was not held.
    pub fn release(&mut self, lane: &Lane, song: &Song, bar: f64) -> Option<Result<String, String>> {
        let i = self.passes.iter().position(|p| p.lane == *lane)?;
        let mut p = self.passes.remove(i);
        let seg = p.segments.last_mut().unwrap();
        let last = *seg.last().unwrap();
        if bar > last.0 {
            seg.push((bar, last.1));
        }
        Some(pass_line(song, &p.lane, &p.segments, p.tol))
    }

    /// Drop the lane's pass without writing it.
    pub fn cancel(&mut self, lane: &Lane) {
        self.passes.retain(|p| p.lane != *lane);
    }

    /// The transport stopped: every held control's pass ends where it is.
    pub fn release_all(&mut self, song: &Song) -> Vec<Result<String, String>> {
        let lanes: Vec<Lane> = self.passes.iter().map(|p| p.lane.clone()).collect();
        lanes.iter().filter_map(|l| self.release(l, song, f64::NEG_INFINITY)).collect()
    }
}

/// Keep the points a straight line through the kept ones can't do without (Ramer-Douglas-Peucker,
/// on bars and values): every left-out value is within `tol` of the line. The ends stay.
pub fn thin(pts: &[(f64, f64)], tol: f64) -> Vec<(f64, f64)> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (x0, y0) = pts[a];
        let (x1, y1) = pts[b];
        let mut worst = (0.0f64, 0usize);
        for (k, &(x, y)) in pts.iter().enumerate().take(b).skip(a + 1) {
            let line = if x1 > x0 { y0 + (y1 - y0) * (x - x0) / (x1 - x0) } else { y0 };
            let d = (y - line).abs();
            if d > worst.0 {
                worst = (d, k);
            }
        }
        if worst.0 > tol {
            keep[worst.1] = true;
            stack.push((a, worst.1));
            stack.push((worst.1, b));
        }
    }
    pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/// The value of a lane's points at `bar` (the engine's shapes: a tension t is x^(8^t)).
pub fn value_at(pts: &[AutoPoint], bar: f64) -> Option<f64> {
    let first = pts.first()?;
    let i = pts.partition_point(|p| p.bar.v <= bar);
    if i == 0 {
        return Some(first.value.v);
    }
    if i == pts.len() {
        return Some(pts[i - 1].value.v);
    }
    let (a, b) = (&pts[i - 1], &pts[i]);
    let len = b.bar.v - a.bar.v;
    if len <= 0.0 {
        return Some(b.value.v);
    }
    let x = ((bar - a.bar.v) / len).clamp(0.0, 1.0);
    let k = match a.bend {
        Bend::Line => x,
        Bend::Hold => 0.0,
        Bend::Curve(t) => x.powf(8f64.powf(t.v)),
        Bend::Smooth => music_model::song::smooth(x),
    };
    Some(a.value.v + (b.value.v - a.value.v) * k)
}

fn pt(bar: f64, value: f64) -> AutoPoint {
    AutoPoint::line(music_model::song::Num::f(bar), music_model::song::Num::f(value))
}

/// Points with each smooth segment (a smooth LFO's) as 16 straight pieces, since an `automate`
/// line has no smooth segment.
pub fn unsmooth(pts: &[AutoPoint]) -> Vec<AutoPoint> {
    let mut out = Vec::with_capacity(pts.len());
    for (i, p) in pts.iter().enumerate() {
        let Some(n) = pts.get(i + 1).filter(|_| p.bend == Bend::Smooth) else {
            out.push(if p.bend == Bend::Smooth { pt(p.bar.v, p.value.v) } else { *p });
            continue;
        };
        for j in 0..16 {
            let x = j as f64 / 16.0;
            let v = p.value.v + (n.value.v - p.value.v) * music_model::song::smooth(x);
            out.push(pt(p.bar.v + (n.bar.v - p.bar.v) * x, v));
        }
    }
    out
}

/// The lane's new points: the old ones outside each segment, the thinned segment inside it, and
/// the old value again at both ends of it (the first touched value on a new lane).
pub fn merge(old: &[AutoPoint], segments: &[Segment], tol: f64, bars: i64) -> Vec<AutoPoint> {
    let hi = (bars + 1) as f64;
    let mut pts = old.to_vec();
    let rest = segments.iter().flatten().next().map(|p| p.1).unwrap_or(0.0);
    for seg in segments {
        let seg: Segment = seg.iter().map(|&(b, v)| (b.clamp(1.0, hi), v)).collect();
        let (s, e) = (seg[0].0, seg[seg.len() - 1].0);
        if e <= s {
            continue;
        }
        let before = value_at(&pts, s).unwrap_or(rest);
        let after = value_at(&pts, e).unwrap_or(rest);
        let mut out: Vec<AutoPoint> = pts.iter().filter(|p| p.bar.v < s).cloned().collect();
        let rec = thin(&seg, tol);
        if (rec[0].1 - before).abs() > 1e-12 {
            out.push(pt(s, before));
        }
        out.extend(rec.iter().map(|&(b, v)| pt(b, v)));
        if (rec[rec.len() - 1].1 - after).abs() > 1e-12 {
            out.push(pt(e, after));
        }
        out.extend(pts.iter().filter(|p| p.bar.v > e).cloned());
        pts = out;
    }
    pts
}

/// Bars to 4 places and values to 6 significant digits, as the line carries them.
fn num(v: f64) -> String {
    py::g(v)
}

fn bar_text(b: f64) -> String {
    let s = format!("{:.4}", b);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The `automate` line that writes a pass into the song.
pub fn pass_line(song: &Song, lane: &Lane, segments: &[Segment], tol: f64) -> Result<String, String> {
    let (param, fx) = lane.stored();
    let old = song.automation.iter().find(|a| a.track == lane.track && a.param == param && a.fx == fx).map(|a| unsmooth(&song.lane_points(a))).unwrap_or_default();
    // bars rounded as the line writes them, so the merge sees the same points the song gets
    let segs: Vec<Segment> = segments.iter().map(|s| s.iter().map(|&(b, v)| (bar_text(b).parse().unwrap_or(b), v)).collect()).collect();
    let pts = merge(&old, &segs, tol, song.info.bars);
    if pts.is_empty() {
        return Err("nothing was recorded".into());
    }
    let name = |v: &str| {
        if !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) {
            v.to_string()
        } else {
            crate::daw::quote(v)
        }
    };
    let mut words = vec!["automate".to_string(), name(&lane.track), name(&lane.param)];
    for p in &pts {
        let bend = match p.bend {
            Bend::Line => String::new(),
            Bend::Curve(t) => format!("~{}", num(t.v)),
            Bend::Hold => "~hold".into(),
            // `unsmooth` left none: the line has no smooth segment
            Bend::Smooth => String::new(),
        };
        words.push(format!("{}:{}{bend}", bar_text(p.bar.v), num(p.value.v)));
    }
    if let Some(f) = &lane.fx {
        words.push(format!("fx={f}"));
    }
    Ok(words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_is_thinned_to_a_few_points() {
        // a fader pulled down over a bar at 60 updates a second, then held
        let mut pts: Vec<(f64, f64)> = (0..=120).map(|i| (1.0 + i as f64 / 120.0, -20.0 * i as f64 / 120.0)).collect();
        pts.extend((1..=60).map(|i| (2.0 + i as f64 / 60.0, -20.0)));
        let t = thin(&pts, 0.1);
        assert_eq!(t, vec![(1.0, 0.0), (2.0, -20.0), (3.0, -20.0)], "a ramp and a hold are three points");
        // a wobble keeps its turns, within the tolerance everywhere
        let w: Vec<(f64, f64)> = (0..=240).map(|i| (1.0 + i as f64 / 240.0, 10.0 * (i as f64 / 240.0 * 4.0 * std::f64::consts::PI).sin())).collect();
        let t = thin(&w, 0.2);
        assert!(t.len() >= 9 && t.len() <= 40, "{} points", t.len());
        for &(b, v) in &w {
            let i = t.partition_point(|p| p.0 <= b).clamp(1, t.len() - 1);
            let (a, c) = (t[i - 1], t[i]);
            let line = a.1 + (c.1 - a.1) * (b - a.0) / (c.0 - a.0);
            assert!((line - v).abs() <= 0.2 + 1e-9, "{b}: {v} vs {line}");
        }
    }

    #[test]
    fn a_pass_keeps_the_lane_outside_it() {
        let old = vec![pt(1.0, -10.0), pt(9.0, -10.0)];
        let segs = vec![vec![(3.0, -10.0), (3.5, -30.0), (4.0, -30.0)]];
        let m = merge(&old, &segs, 0.01, 8);
        let v: Vec<(f64, f64)> = m.iter().map(|p| (p.bar.v, p.value.v)).collect();
        assert_eq!(v, vec![(1.0, -10.0), (3.0, -10.0), (3.5, -30.0), (4.0, -30.0), (4.0, -10.0), (9.0, -10.0)]);
        // a new lane: the touched value before and after
        let m = merge(&[], &[vec![(2.0, -6.0), (2.5, -12.0)]], 0.01, 8);
        let v: Vec<(f64, f64)> = m.iter().map(|p| (p.bar.v, p.value.v)).collect();
        assert_eq!(v, vec![(2.0, -6.0), (2.5, -12.0), (2.5, -6.0)]);
        // a loop jump: two segments, both written
        let m = merge(&old, &[vec![(7.0, -10.0), (8.0, -20.0)], vec![(2.0, -20.0), (3.0, -20.0)]], 0.01, 8);
        let v: Vec<(f64, f64)> = m.iter().map(|p| (p.bar.v, p.value.v)).collect();
        assert_eq!(v, vec![(1.0, -10.0), (2.0, -10.0), (2.0, -20.0), (3.0, -20.0), (3.0, -10.0), (7.0, -10.0), (8.0, -20.0), (8.0, -10.0), (9.0, -10.0)]);
    }

    #[test]
    fn the_recorder_ends_a_pass_on_release() {
        let song = Song::loads("[song]\nname = \"t\"\nbpm = 120.0\nbars = 8\n\n[[tracks]]\nname = \"pad\"\n\n[[tracks]]\nname = \"lead\"\nfx = [\n  \"filter lp 2kHz\",\n]\n", None).unwrap();
        let mut r = Recorder::new();
        let vol = Lane { track: "pad".into(), param: "volume".into(), fx: None };
        r.touch(vol.clone(), 2.0, 0.0, 0.05);
        for i in 1..=30 {
            r.moved(&vol, 2.0 + i as f64 / 30.0, -(i as f64) / 3.0);
        }
        assert!(r.holding(&vol));
        let line = r.release(&vol, &song, 3.5).unwrap().unwrap();
        assert_eq!(line, "automate pad volume 2:0 3:-10 3.5:-10 3.5:0");
        assert!(!r.holding(&vol) && r.release(&vol, &song, 4.0).is_none());
        let cut = Lane { track: "lead".into(), param: "cutoff".into(), fx: Some("1".into()) };
        r.touch(cut.clone(), 5.0, 2000.0, 1.0);
        r.moved(&cut, 5.25, 500.0);
        let lines = r.release_all(&song);
        assert_eq!(lines, vec![Ok("automate lead cutoff 5:2000 5.25:500 5.25:2000 fx=1".to_string())]);
    }
}
