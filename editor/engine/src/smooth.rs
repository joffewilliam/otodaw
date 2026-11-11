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
//! next step comes, so the value follows the moves as one line with no stairs: steps at 21 Hz to
//! 500 Hz stay under -70 dBc. A single jump (a click on the fader, a typed value) takes 30 ms.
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

const NEVER: u64 = u64::MAX;

#[derive(Clone, Copy, Debug)]
pub struct Glide {
    pub cur: f32,
    pub target: f32,
    step: f32,
    left: u32,
    min_len: u32,
    gap: u32,
    floor: f32,
    /// Frame count (the caller's clock) when the target last changed.
    last_set: u64,
}

impl Glide {
    /// A value that glides in its own unit (a pan).
    pub fn new(v: f32, sample_rate: f64) -> Glide {
        Glide {
            cur: v,
            target: v,
            step: 0.0,
            left: 0,
            min_len: ((GLIDE_MIN_S * sample_rate).round() as u32).max(1),
            gap: ((GLIDE_GAP_S * sample_rate).round() as u32).max(1),
            floor: f32::NEG_INFINITY,
            last_set: NEVER,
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
        let len = if since > self.gap as u64 { self.min_len } else { (2 * since as u32).max(self.min_len) };
        self.last_set = now;
        self.target = v;
        let from = self.cur.max(self.floor);
        let to = v.max(self.floor);
        if from == to {
            self.cur = v;
            self.left = 0;
            return;
        }
        self.cur = from;
        self.left = len;
        self.step = (to - from) / len as f32;
    }

    /// Set the value with no glide. The next target glides as one that comes after a rest.
    pub fn jump(&mut self, v: f32) {
        self.cur = v;
        self.target = v;
        self.left = 0;
        self.last_set = NEVER;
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
        self.left > 0
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.cur = if self.left == 0 { self.target } else { self.cur + self.step };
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
