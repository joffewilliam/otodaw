//! Smoothing of values set while the sound plays (a fader, a pan, a send level, the master gain,
//! the listening level), so a drag makes no zipper noise.
//!
//! A control sends its value in steps: a pointer drag about once a display frame (60 Hz or more),
//! a MIDI controller up to a few hundred times a second, and each step reaches the audio thread at
//! the next block. A short fixed ramp to each step leaves the staircase in the gain: with 5 ms
//! ramps a 1 kHz tone gets sidebands at -41 dBc from 60 Hz steps and -33 dBc from 30 Hz steps.
//!
//! `Glide` ramps in a straight line to each new target over twice the time since the target last
//! changed, and never under 30 ms. While a control moves, each ramp is still under way when the
//! next step comes, so the value follows the moves as one line with no stairs. A single jump (a
//! click on the fader, a typed value) takes 30 ms.
//!
//! The steps reach the audio at the start of a device callback, so with a large callback their
//! spacing jitters (a 60 Hz drag through 1024-frame callbacks comes 0, 1 or 2 callbacks apart).
//! While a control moves, the glide's length uses the average spacing, and the glide goes through
//! a one-pole smoother with a time constant of that spacing, which takes out the bends the
//! jitter leaves. Steps at 30 and 60 Hz through callbacks of 256 to 1024 frames stay under
//! -70 dBc. A jump from rest has no smoother: it is a straight line.
//!
//! A level glides in dB (`Glide::db`), which is how a fader moves: a steady drag is then a
//! straight line, and the gain it makes has no bends at the steps.

/// Shortest glide, in seconds.
pub const GLIDE_MIN_S: f64 = 0.030;
/// A target that comes later than this after the one before starts a glide of `GLIDE_MIN_S`:
/// the control was at rest.
pub const GLIDE_GAP_S: f64 = 0.050;
/// A level under this is not heard: a dB glide runs down to here, then lands on its target.
pub const GLIDE_FLOOR_DB: f32 = -72.0;
/// The smoother lands on the target once it is this close (in the value's unit; 1e-5 dB is a
/// gain step of about 1e-6).
const LAND: f32 = 1e-5;

const NEVER: u64 = u64::MAX;

#[derive(Clone, Copy, Debug)]
pub struct Glide {
    /// The value now (after the smoother).
    pub cur: f32,
    pub target: f32,
    /// The straight-line glide, before the smoother.
    line: f32,
    step: f32,
    left: u32,
    /// The smoother's coefficient per frame; 0 while there is none (a jump from rest).
    coef: f64,
    /// The smoother's state (in f64: its steps near the end are under an f32's precision).
    smooth: f64,
    /// The spacing `coef` was set for.
    coef_spacing: u32,
    min_len: u32,
    gap: u32,
    floor: f32,
    /// Frame count (the caller's clock) when the target last changed.
    last_set: u64,
    /// The spacing of the targets while the control moves, averaged; 0 after a rest.
    spacing: u32,
}

impl Glide {
    /// A value that glides in its own unit (a pan).
    pub fn new(v: f32, sample_rate: f64) -> Glide {
        Glide {
            cur: v,
            target: v,
            line: v,
            step: 0.0,
            left: 0,
            coef: 0.0,
            smooth: 0.0,
            coef_spacing: 0,
            min_len: ((GLIDE_MIN_S * sample_rate).round() as u32).max(1),
            gap: ((GLIDE_GAP_S * sample_rate).round() as u32).max(1),
            floor: f32::NEG_INFINITY,
            last_set: NEVER,
            spacing: 0,
        }
    }

    /// A level in dB. The glide runs between `GLIDE_FLOOR_DB` and up; the part under it is a jump
    /// (a fader pulled to -inf dB takes the same 30 ms as one pulled to -72 dB).
    pub fn db(v: f32, sample_rate: f64) -> Glide {
        Glide { floor: GLIDE_FLOOR_DB, ..Glide::new(v, sample_rate) }
    }

    /// A new target at frame `now` of the caller's clock (any count of frames that only goes up).
    pub fn set(&mut self, v: f32, now: u64) {
        if v == self.target || v.is_nan() {
            return;
        }
        let since = if self.last_set == NEVER { u64::MAX } else { now.saturating_sub(self.last_set) };
        let len = if since > self.gap as u64 {
            // from rest: a straight line from where the value is
            self.spacing = 0;
            self.coef = 0.0;
            self.line = self.cur;
            self.min_len
        } else {
            // two targets in one callback are one step
            if since > 0 {
                let since = since as u32;
                self.spacing = if self.spacing == 0 { since } else { (7 * self.spacing + since + 4) / 8 };
                self.last_set = now;
            }
            // the smoother's time constant is the spacing; it changes only when the spacing has
            // moved by a quarter, since each change bends the value's slope
            if self.spacing > 0 && (4 * self.spacing.abs_diff(self.coef_spacing) > self.coef_spacing || self.coef == 0.0) {
                if self.coef == 0.0 {
                    self.smooth = self.cur.max(self.floor) as f64;
                }
                self.coef = 1.0 - (-1.0 / self.spacing as f64).exp();
                self.coef_spacing = self.spacing;
            }
            (2 * self.spacing).max(self.min_len)
        };
        if since > self.gap as u64 {
            self.last_set = now;
        }
        self.target = v;
        let from = self.line.max(self.floor);
        let to = v.max(self.floor);
        if from == to {
            self.line = v;
            self.left = 0;
            if self.coef == 0.0 {
                self.cur = v;
            }
            return;
        }
        self.line = from;
        self.left = len;
        self.step = (to - from) / len as f32;
    }

    /// Set the value with no glide. The next target glides as one that comes after a rest.
    pub fn jump(&mut self, v: f32) {
        self.cur = v;
        self.line = v;
        self.target = v;
        self.left = 0;
        self.coef = 0.0;
        self.last_set = NEVER;
        self.spacing = 0;
    }

    /// Go on from where `old` is (the same control in the graph before a switch), to this
    /// glide's own target.
    pub fn carry(&mut self, old: &Glide, now: u64) {
        let target = self.target;
        *self = Glide { min_len: self.min_len, gap: self.gap, floor: self.floor, ..*old };
        self.set(target, now);
    }

    /// The value moves: `next` gives a new one each frame.
    #[inline]
    pub fn active(&self) -> bool {
        self.left > 0 || self.cur != self.target
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.line = if self.left == 0 { self.target } else { self.line + self.step };
        }
        if self.coef == 0.0 {
            self.cur = self.line;
        } else if self.cur != self.target {
            let x = self.line.max(self.floor) as f64;
            self.smooth += self.coef * (x - self.smooth);
            self.cur = if self.left == 0 && (self.smooth - x).abs() < LAND as f64 { self.target } else { self.smooth as f32 };
        }
        self.cur
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(g: &mut Glide, n: usize) -> Vec<f32> {
        (0..n).map(|_| g.next()).collect()
    }

    #[test]
    fn a_single_jump_takes_the_shortest_glide_and_lands_on_the_target() {
        let mut g = Glide::new(0.0, 48000.0);
        g.set(1.0, 1000);
        assert!(g.active());
        let y = run(&mut g, 1500);
        assert!((y[0] - 1.0 / 1440.0).abs() < 1e-6);
        assert!(y[1438] < 1.0);
        assert_eq!(y[1439], 1.0);
        assert!(!g.active());
        assert!(y.windows(2).all(|w| w[1] >= w[0]));
    }

    #[test]
    fn steps_that_follow_each_other_glide_over_twice_their_spacing() {
        // 30 steps a second: each glide lasts 66.7 ms, so the next step comes half way
        let mut g = Glide::new(0.0, 48000.0);
        let mut now = 0u64;
        g.set(1.0, now);
        let mut y = run(&mut g, 1600);
        now += 1600;
        g.set(2.0, now);
        assert_eq!(g.left, 3200);
        y.extend(run(&mut g, 1600));
        now += 1600;
        g.set(3.0, now);
        y.extend(run(&mut g, 1600));
        // no stairs: after the first step (a glide of 30 ms from rest), the value never rests
        // between the steps
        assert!(y[1600..].windows(2).all(|w| w[1] > w[0]), "the value keeps moving");
        // a step after a rest starts a short glide again
        let _ = run(&mut g, 4000);
        now += 1600 + 4000;
        g.set(0.0, now);
        assert_eq!(g.left, 1440);
    }

    #[test]
    fn a_db_glide_stops_at_the_floor_and_lands_on_silence() {
        let mut g = Glide::db(0.0, 48000.0);
        g.set(-150.0, 0);
        let y = run(&mut g, 1440);
        assert!((y[0] - (-72.0 / 1440.0)).abs() < 1e-4);
        assert!(y[1438] > -72.0 && y[1438] < -71.9);
        assert_eq!(y[1439], -150.0);
        // and back up: from the floor, not from -150
        g.set(0.0, 100_000);
        let y = run(&mut g, 1440);
        assert!(y[0] > -72.0);
        assert_eq!(y[1439], 0.0);
        // both ends under the floor: nothing to hear, no glide
        let mut g = Glide::db(-150.0, 48000.0);
        g.set(-100.0, 0);
        assert!(!g.active());
        assert_eq!(g.cur, -100.0);
    }

    #[test]
    fn two_targets_in_one_callback_are_one_step() {
        let mut g = Glide::new(0.0, 48000.0);
        g.set(1.0, 0);
        let _ = run(&mut g, 1600);
        g.set(2.0, 1600);
        assert_eq!(g.left, 3200);
        let _ = run(&mut g, 1600);
        g.set(2.5, 3200);
        g.set(3.0, 3200);
        assert_eq!(g.left, 3200, "the spacing is still 1600 frames");
    }

    #[test]
    fn a_drag_through_jittered_callbacks_moves_smoothly_and_lands() {
        // 30 steps a second reaching the audio at 1024-frame callbacks: 1024 or 2048 frames apart
        let mut g = Glide::new(0.0, 48000.0);
        let mut y = Vec::new();
        let mut last = -1i64;
        for cb in 0..90u64 {
            let now = cb * 1024;
            let k = (now as f64 / 1600.0).floor() as i64;
            if k != last && k <= 25 {
                last = k;
                g.set(k as f32, now);
            }
            y.extend(run(&mut g, 1024));
        }
        assert!(y.windows(2).all(|w| w[1] >= w[0]), "never goes back");
        // the slope changes by little from frame to frame once the drag is under way
        let bend = y[8000..40000].windows(3).map(|w| ((w[2] - w[1]) - (w[1] - w[0])).abs()).fold(0f32, f32::max);
        assert!(bend < 2e-6, "largest slope change {bend}");
        assert_eq!(*y.last().unwrap(), 25.0, "lands on the last target");
        assert!(!g.active());
    }

    #[test]
    fn the_same_target_again_changes_nothing() {
        let mut g = Glide::new(0.5, 48000.0);
        g.set(0.5, 10);
        assert!(!g.active());
        g.set(1.0, 20);
        let left = g.left;
        let _ = run(&mut g, 100);
        g.set(1.0, 120);
        assert_eq!(g.left, left - 100, "the glide goes on");
    }

    #[test]
    fn carry_goes_on_from_the_old_value() {
        let mut old = Glide::db(0.0, 48000.0);
        old.set(-12.0, 0);
        let _ = run(&mut old, 720);
        // the same target: the glide goes on as it was
        let mut same = Glide::db(-12.0, 48000.0);
        same.carry(&old, 720);
        assert_eq!(same.left, 720);
        assert_eq!(same.cur, old.cur);
        // another target: from the value the old one had reached
        let mut other = Glide::db(-24.0, 48000.0);
        other.carry(&old, 720);
        assert_eq!(other.cur, old.cur);
        assert_eq!(other.target, -24.0);
        assert!(other.active());
    }
}
