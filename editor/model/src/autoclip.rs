//! Automation clips (`[[automation_clips]]`, docs/model.md "Automation clips"): a piece of
//! automation placed on the playlist. A clip keeps its points relative to itself; the clip plays
//! the part of them from `offset` for `len` bars, from bar position `start` of the song.
//! `Song::play_lanes` gives the lanes with the clips merged in: the render and the live player
//! play only those.

use crate::py;
use crate::song::{curve, fx_index, smooth, AutoPoint, Automation, Bend, FxRef, Num, Song};

/// Straight pieces a curve is cut into when a piece of it can't be written as one tension.
pub const MERGE_PIECES: usize = 64;
/// As `MERGE_PIECES`, for points written to the song file.
pub const CUT_PIECES: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct AutoClip {
    pub track: String,
    pub param: String,
    pub fx: Option<FxRef>,
    /// The bar position the clip starts at.
    pub start: Num,
    /// How long it plays, in bars.
    pub len: Num,
    /// Bars into its points where it starts playing (0 unless trimmed from the front).
    pub offset: Num,
    /// `bar` is bars from the clip's point 0, not a song bar.
    pub points: Vec<AutoPoint>,
}

/// A bar position as the song file keeps it.
pub fn round_bar(x: f64) -> f64 {
    py::round(x, 6)
}

fn point(bar: f64, value: f64, bend: Bend) -> AutoPoint {
    AutoPoint { bar: Num::f(bar), value: Num::f(value), bend }
}

/// The value at bar `x` of segment a to b.
fn seg_value(a: &AutoPoint, b: &AutoPoint, x: f64) -> f64 {
    let span = b.bar.v - a.bar.v;
    if span <= 0.0 {
        return b.value.v;
    }
    let t = ((x - a.bar.v) / span).clamp(0.0, 1.0);
    let f = match a.bend {
        Bend::Line => t,
        Bend::Hold => 0.0,
        Bend::Curve(c) => curve(t, c.v),
        Bend::Smooth => smooth(t),
    };
    a.value.v + (b.value.v - a.value.v) * f
}

/// The points before bar `x`, ending with a point at `x` with the value they reach there (empty
/// when no point is before `x`). A curve cut at its end keeps its tension, because x^p scaled is
/// x^p; half a cosine doesn't, so it becomes `pieces` straight pieces.
pub fn left_of(pts: &[AutoPoint], x: f64, pieces: usize) -> Vec<AutoPoint> {
    let n = pts.partition_point(|p| p.bar.v < x);
    if n == 0 {
        return vec![];
    }
    let mut out = pts[..n].to_vec();
    let a = pts[n - 1];
    let v = match pts.get(n) {
        Some(b) => seg_value(&a, b, x),
        None => a.value.v,
    };
    if let (Some(b), Bend::Smooth) = (pts.get(n), a.bend) {
        out[n - 1].bend = Bend::Line;
        for j in 1..pieces {
            let q = a.bar.v + (x - a.bar.v) * j as f64 / pieces as f64;
            out.push(point(q, seg_value(&a, b, q), Bend::Line));
        }
    }
    out.push(point(x, v, Bend::Line));
    out
}

/// A point at bar `x` with the value there, then the points after it. A straight line and a hold
/// cut exactly; the end of a curve isn't one tension, so it becomes `pieces` straight pieces.
pub fn right_of(pts: &[AutoPoint], x: f64, pieces: usize) -> Vec<AutoPoint> {
    let Some(first) = pts.first() else { return vec![] };
    let k = pts.partition_point(|p| p.bar.v <= x);
    let rest = &pts[k..];
    let mut out = vec![];
    if k == 0 {
        out.push(point(x, first.value.v, Bend::Line));
    } else {
        let a = pts[k - 1];
        match rest.first() {
            _ if a.bar.v == x => out.push(a),
            None => out.push(point(x, a.value.v, Bend::Line)),
            Some(b) => match a.bend {
                Bend::Line | Bend::Hold => out.push(point(x, seg_value(&a, b, x), a.bend)),
                Bend::Curve(_) | Bend::Smooth => {
                    for j in 0..pieces {
                        let q = x + (b.bar.v - x) * j as f64 / pieces as f64;
                        out.push(point(q, seg_value(&a, b, q), Bend::Line));
                    }
                }
            },
        }
    }
    out.extend_from_slice(rest);
    out
}

/// The points between bars `a` and `b`, with a point at each.
pub fn between(pts: &[AutoPoint], a: f64, b: f64, pieces: usize) -> Vec<AutoPoint> {
    left_of(&right_of(pts, a, pieces), b, pieces)
}

impl AutoClip {
    pub fn end(&self) -> f64 {
        self.start.v + self.len.v
    }

    /// What the clip plays, in song bars: a point at its start, one at its end. The last point
    /// holds, so a gap to the next clip of a target with no lane keeps the value.
    pub fn window(&self, pieces: usize) -> Vec<AutoPoint> {
        let d = self.start.v - self.offset.v;
        let mut out: Vec<AutoPoint> = between(&self.points, self.offset.v, self.offset.v + self.len.v, pieces)
            .into_iter()
            .map(|p| AutoPoint { bar: Num::f(p.bar.v + d), ..p })
            .collect();
        if let Some(l) = out.last_mut() {
            l.bend = Bend::Hold;
        }
        out
    }

    /// This clip's target with new bars and points given in song bars (bar `start` is its point 0).
    pub fn with_window(&self, start: f64, end: f64, song_points: &[AutoPoint]) -> AutoClip {
        let points = song_points.iter().map(|p| AutoPoint { bar: Num::f(round_bar(p.bar.v - start)), ..*p }).collect();
        AutoClip { start: Num::f(round_bar(start)), len: Num::f(round_bar(end - start)), offset: Num::f(0.0), points, track: self.track.clone(), param: self.param.clone(), fx: self.fx.clone() }
    }

    /// Move the clip's start or end to `at`; the points outside stay, for pulling the edge back.
    /// Past its points the clip holds the value.
    pub fn trim(&mut self, end: bool, at: f64) {
        if end {
            self.len = Num::f(round_bar(at - self.start.v));
            return;
        }
        let d = at - self.start.v;
        self.len = Num::f(round_bar(self.len.v - d));
        self.start = Num::f(round_bar(at));
        let o = self.offset.v + d;
        if o < 0.0 {
            for p in &mut self.points {
                p.bar = Num::f(round_bar(p.bar.v - o));
            }
            self.offset = Num::f(0.0);
        } else {
            self.offset = Num::f(round_bar(o));
        }
    }

    /// Move the clip's start or end to `at` and scale its points with it.
    pub fn stretch(&mut self, end: bool, at: f64) {
        let new_len = if end { at - self.start.v } else { self.end() - at };
        let f = new_len / self.len.v;
        for p in &mut self.points {
            p.bar = Num::f(round_bar(p.bar.v * f));
        }
        self.offset = Num::f(round_bar(self.offset.v * f));
        self.len = Num::f(round_bar(new_len));
        if !end {
            self.start = Num::f(round_bar(at));
        }
    }
}

/// `base`'s points with the clips, in start order, replacing what it plays in their ranges. With no
/// lane, `base` is empty and the clips are all there is: nothing follows the last clip.
fn merge(base: &[AutoPoint], lane: bool, clips: &[&AutoClip]) -> Vec<AutoPoint> {
    let mut sorted: Vec<&AutoClip> = clips.to_vec();
    sorted.sort_by(|a, b| a.start.v.total_cmp(&b.start.v));
    let mut out = base.to_vec();
    for c in sorted {
        let (s, e) = (c.start.v, c.end());
        let win = c.window(MERGE_PIECES);
        if out.is_empty() {
            out = win;
            continue;
        }
        let mut next = left_of(&out, s, MERGE_PIECES);
        next.extend(win);
        if lane || out.last().map(|p| p.bar.v > e).unwrap_or(false) {
            next.extend(right_of(&out, e, MERGE_PIECES));
        }
        out = next;
    }
    out
}

impl Song {
    /// Whether two `fx` values name the same place in the track's chain.
    fn same_fx(&self, track: &str, a: &Option<FxRef>, b: &Option<FxRef>) -> bool {
        if a == b {
            return true;
        }
        let (Some(x), Some(y), Ok(t)) = (a, b, self.track(track)) else { return false };
        matches!((fx_index(&t.fx, x, ""), fx_index(&t.fx, y, "")), (Ok(i), Ok(j)) if i == j)
    }

    /// The indexes (in the file) of the clips on a target.
    pub fn clip_indexes(&self, track: &str, param: &str, fx: &Option<FxRef>) -> Vec<usize> {
        self.automation_clips.iter().enumerate().filter(|(_, c)| c.track == track && c.param == param && self.same_fx(track, &c.fx, fx)).map(|(i, _)| i).collect()
    }

    /// The index of the clip that plays at bar position `bar` on a target: the one that wins there.
    pub fn clip_at(&self, track: &str, param: &str, fx: &Option<FxRef>, bar: f64) -> Option<usize> {
        let mut hit: Option<usize> = None;
        for i in self.clip_indexes(track, param, fx) {
            let c = &self.automation_clips[i];
            if c.start.v <= bar && bar < c.end() && hit.map(|h| c.start.v >= self.automation_clips[h].start.v).unwrap_or(true) {
                hit = Some(i);
            }
        }
        hit
    }

    /// The index of the lane on a target.
    pub fn lane_index(&self, track: &str, param: &str, fx: &Option<FxRef>) -> Option<usize> {
        self.automation.iter().position(|a| a.track == track && a.param == param && self.same_fx(track, &a.fx, fx))
    }

    /// Turn the lane's bars `from` to `to` into a clip: the points in the range go to the clip and
    /// the lane keeps its shape on both sides, with a point at each edge. A lane left with no
    /// points goes.
    pub fn lift_clip(&self, lane: usize, from: f64, to: f64) -> (AutoClip, Automation) {
        let a = &self.automation[lane];
        let shell = AutoClip { track: a.track.clone(), param: a.param.clone(), fx: a.fx.clone(), start: Num::f(from), len: Num::f(to - from), offset: Num::f(0.0), points: vec![] };
        let clip = shell.with_window(from, to, &between(&a.points, from, to, CUT_PIECES));
        let mut left = left_of(&a.points, from, CUT_PIECES);
        if a.points.last().map(|p| p.bar.v > to).unwrap_or(false) {
            left.extend(right_of(&a.points, to, CUT_PIECES));
        }
        (clip, Automation { points: left, ..a.clone() })
    }

    /// The lanes as they play: with no clips, the song's lanes; each lane a clip plays on with the
    /// clips merged in (a clip on a lane that doesn't exist makes one). The render and the live
    /// player read this, never `automation` directly.
    pub fn play_lanes(&self) -> Vec<Automation> {
        if self.automation_clips.is_empty() {
            return self.automation.clone();
        }
        let mut out = Vec::with_capacity(self.automation.len());
        let mut done = vec![false; self.automation_clips.len()];
        for a in &self.automation {
            let idx = self.clip_indexes(&a.track, &a.param, &a.fx);
            if idx.is_empty() {
                out.push(a.clone());
                continue;
            }
            for &i in &idx {
                done[i] = true;
            }
            let clips: Vec<&AutoClip> = idx.iter().map(|&i| &self.automation_clips[i]).collect();
            out.push(Automation { points: merge(&self.lane_points(a), true, &clips), lfo: None, ..a.clone() });
        }
        for i in 0..self.automation_clips.len() {
            if done[i] {
                continue;
            }
            let c = &self.automation_clips[i];
            let idx = self.clip_indexes(&c.track, &c.param, &c.fx);
            for &j in &idx {
                done[j] = true;
            }
            let clips: Vec<&AutoClip> = idx.iter().map(|&j| &self.automation_clips[j]).collect();
            out.push(Automation { track: c.track.clone(), param: c.param.clone(), fx: c.fx.clone(), points: merge(&[], false, &clips), lfo: None });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(b: f64, v: f64, bend: Bend) -> AutoPoint {
        AutoPoint { bar: Num::f(b), value: Num::f(v), bend }
    }
    fn clip(start: f64, len: f64, offset: f64, pts: Vec<AutoPoint>) -> AutoClip {
        AutoClip { track: "a".into(), param: "volume_db".into(), fx: None, start: Num::f(start), len: Num::f(len), offset: Num::f(offset), points: pts }
    }
    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn window_cuts_at_the_edges_and_shifts_to_song_bars() {
        let c = clip(5.0, 2.0, 1.0, vec![pt(0.0, 0.0, Bend::Line), pt(4.0, 4.0, Bend::Line)]);
        let w = c.window(8);
        assert_eq!(w.len(), 2);
        assert!(close(w[0].bar.v, 5.0) && close(w[0].value.v, 1.0));
        assert!(close(w[1].bar.v, 7.0) && close(w[1].value.v, 3.0));
        assert_eq!(w[1].bend, Bend::Hold);
    }

    #[test]
    fn a_clip_wins_inside_its_range_and_the_lane_plays_outside() {
        let base = vec![pt(1.0, 0.0, Bend::Line), pt(9.0, 8.0, Bend::Line)];
        let c = clip(3.0, 2.0, 0.0, vec![pt(0.0, -6.0, Bend::Line), pt(2.0, -6.0, Bend::Line)]);
        let m = merge(&base, true, &[&c]);
        // lane to bar 3, jump to the clip, clip to bar 5, jump to the lane, lane on
        let v: Vec<(f64, f64)> = m.iter().map(|p| (p.bar.v, p.value.v)).collect();
        assert_eq!(v, [(1.0, 0.0), (3.0, 2.0), (3.0, -6.0), (5.0, -6.0), (5.0, 4.0), (9.0, 8.0)]);
    }

    #[test]
    fn with_no_lane_the_value_holds_between_clips_and_after() {
        let a = clip(2.0, 1.0, 0.0, vec![pt(0.0, -3.0, Bend::Line)]);
        let b = clip(5.0, 1.0, 0.0, vec![pt(0.0, -9.0, Bend::Line)]);
        let m = merge(&[], false, &[&b, &a]);
        assert_eq!(m.first().unwrap().value.v, -3.0);
        assert_eq!(m.last().unwrap().value.v, -9.0);
        assert_eq!(m.last().unwrap().bar.v, 6.0);
        // bar 3 holds the first clip's value until the second clip takes over
        let held = m.iter().find(|p| p.bar.v == 3.0 && p.value.v == -3.0).unwrap();
        assert_eq!(held.bend, Bend::Hold);
    }

    #[test]
    fn the_later_start_wins_where_clips_overlap() {
        let a = clip(1.0, 8.0, 0.0, vec![pt(0.0, 0.0, Bend::Line), pt(8.0, 0.0, Bend::Line)]);
        let b = clip(3.0, 2.0, 0.0, vec![pt(0.0, -12.0, Bend::Line), pt(2.0, -12.0, Bend::Line)]);
        let m = merge(&[], false, &[&a, &b]);
        let at = |x: f64| {
            let k = m.partition_point(|p| p.bar.v <= x);
            m[k - 1].value.v
        };
        assert_eq!(at(2.0), 0.0);
        assert_eq!(at(4.0), -12.0);
        assert_eq!(at(6.0), 0.0);
    }

    #[test]
    fn a_curve_cut_at_its_end_keeps_its_tension() {
        let t = Num::f(0.5);
        let pts = vec![AutoPoint { bar: Num::f(1.0), value: Num::f(0.0), bend: Bend::Curve(t) }, pt(5.0, 8.0, Bend::Line)];
        let l = left_of(&pts, 3.0, 8);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].bend, Bend::Curve(t));
        let vx = seg_value(&pts[0], &pts[1], 3.0);
        assert!(close(l[1].value.v, vx));
    }

    #[test]
    fn the_end_of_a_curve_becomes_straight_pieces_that_stay_on_it() {
        let pts = vec![AutoPoint { bar: Num::f(1.0), value: Num::f(0.0), bend: Bend::Curve(Num::f(0.5)) }, pt(5.0, 8.0, Bend::Line)];
        let r = right_of(&pts, 3.0, 8);
        assert_eq!(r.len(), 9);
        assert!(r.iter().take(8).all(|p| p.bend == Bend::Line));
        assert!(close(r[4].value.v, seg_value(&pts[0], &pts[1], 4.0)));
    }

    #[test]
    fn trim_keeps_the_points_and_stretch_scales_them() {
        let mut c = clip(5.0, 4.0, 0.0, vec![pt(0.0, 0.0, Bend::Line), pt(4.0, 4.0, Bend::Line)]);
        c.trim(false, 6.0);
        assert_eq!((c.start.v, c.len.v, c.offset.v), (6.0, 3.0, 1.0));
        assert_eq!(c.points[1].bar.v, 4.0);
        c.trim(false, 5.0);
        assert_eq!((c.start.v, c.len.v, c.offset.v), (5.0, 4.0, 0.0));
        c.trim(false, 4.0);
        assert_eq!((c.start.v, c.len.v, c.offset.v), (4.0, 5.0, 0.0));
        assert_eq!(c.points[0].bar.v, 1.0);
        let mut d = clip(5.0, 4.0, 1.0, vec![pt(0.0, 0.0, Bend::Line), pt(8.0, 4.0, Bend::Line)]);
        d.stretch(true, 7.0);
        assert_eq!((d.start.v, d.len.v, d.offset.v), (5.0, 2.0, 0.5));
        assert_eq!(d.points[1].bar.v, 4.0);
        d.stretch(false, 4.0);
        assert_eq!((d.start.v, d.len.v, d.offset.v), (4.0, 3.0, 0.75));
        assert_eq!(d.points[1].bar.v, 6.0);
    }
}
