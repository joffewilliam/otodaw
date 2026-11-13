//! ADSR envelope, per frame.
//!
//! Attack is a straight rise to 1 in the attack time. Decay and release are exponential curves
//! aimed a little past their target, so they arrive exactly at the set time: decay reaches the
//! sustain level at the decay time, release reaches 0 at the release time. A retrigger or a
//! release starts from the current level, so the curve never jumps.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Off,
    Attack,
    /// Full level for the hold time, after the attack.
    Hold,
    Decay,
    Sustain,
    Release,
}

/// Overshoot of the exponential segments, as a share of the distance: the curve aims this far
/// past its target, which sets how curved it is (0.001 is about -60 dB).
const OVERSHOOT: f64 = 0.001;

#[derive(Clone, Copy, Debug, Default)]
pub struct Adsr {
    pub level: f32,
    pub stage: Stage,
    // per-frame step for attack; for exponential stages: level = target + (level - target) * coef
    step: f32,
    coef: f32,
    aim: f32,
    // the end value of the current exponential stage
    end: f32,
    left: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct AdsrTimes {
    /// frames
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    /// Frames at full level between the attack and the decay.
    pub hold: f32,
}

/// Shortest attack and release where a 0 ms setting would start or stop a wave mid-cycle in one
/// frame, which clicks (the synth's envelopes, the sampler's release).
pub const MIN_EDGE_MS: f32 = 1.0;

impl AdsrTimes {
    pub fn from_ms(a: f32, d: f32, s: f32, r: f32, sr: f64) -> AdsrTimes {
        let k = (sr / 1000.0) as f32;
        AdsrTimes { attack: a.max(0.0) * k, decay: d.max(0.0) * k, sustain: s.clamp(0.0, 1.0), release: r.max(0.0) * k, hold: 0.0 }
    }
    /// The same times with a hold of `ms` after the attack.
    pub fn with_hold_ms(mut self, ms: f32, sr: f64) -> AdsrTimes {
        self.hold = ms.max(0.0) * (sr / 1000.0) as f32;
        self
    }
}

impl Adsr {
    pub fn is_off(&self) -> bool {
        self.stage == Stage::Off
    }
    pub fn is_releasing(&self) -> bool {
        self.stage == Stage::Release
    }

    /// Start (or restart from the current level).
    pub fn gate_on(&mut self, t: &AdsrTimes) {
        self.enter_attack(t);
    }

    pub fn gate_off(&mut self, t: &AdsrTimes) {
        if self.stage != Stage::Off && self.stage != Stage::Release {
            self.enter_exp(Stage::Release, 0.0, t.release, 1.0);
        }
    }

    /// Release now over `frames` (voice stealing, chokes).
    pub fn fast_release(&mut self, frames: f32) {
        if self.stage != Stage::Off {
            self.enter_exp(Stage::Release, 0.0, frames, 1.0);
        }
    }

    pub fn kill(&mut self) {
        *self = Adsr::default();
    }

    fn enter_attack(&mut self, t: &AdsrTimes) {
        if t.attack < 1.0 {
            self.level = 1.0;
            self.enter_hold(t);
            return;
        }
        self.stage = Stage::Attack;
        let n = ((1.0 - self.level) * t.attack).round().max(1.0);
        self.left = n as u32;
        self.step = (1.0 - self.level) / n;
    }

    fn enter_hold(&mut self, t: &AdsrTimes) {
        if t.hold < 1.0 {
            self.enter_decay(t);
            return;
        }
        self.stage = Stage::Hold;
        self.left = t.hold.round().max(1.0) as u32;
    }

    fn enter_decay(&mut self, t: &AdsrTimes) {
        if t.decay < 1.0 || (self.level - t.sustain).abs() < 1e-7 {
            self.level = t.sustain;
            self.stage = Stage::Sustain;
            return;
        }
        self.enter_exp(Stage::Decay, t.sustain, t.decay, 1.0 - t.sustain);
    }

    /// An exponential stage from the current level to `target` in `frames`. `range` scales the
    /// overshoot.
    fn enter_exp(&mut self, stage: Stage, target: f32, frames: f32, range: f32) {
        self.stage = stage;
        if frames < 1.0 {
            self.level = target;
            self.left = 0;
            self.end = target;
            if stage == Stage::Release {
                self.stage = Stage::Off;
                self.level = 0.0;
            } else {
                self.stage = Stage::Sustain;
            }
            return;
        }
        let dist = (self.level - target) as f64;
        let dir = if dist >= 0.0 { 1.0 } else { -1.0 };
        let over = OVERSHOOT * (range.max(1e-3) as f64).max(dist.abs());
        // aim past the target; after `frames` steps the curve crosses the target exactly
        let aim = target as f64 - dir * over;
        let n = frames.round().max(1.0) as f64;
        let ratio = (target as f64 - aim) / (self.level as f64 - aim);
        let coef = if ratio > 0.0 && ratio < 1.0 { ratio.powf(1.0 / n) } else { 0.0 };
        self.coef = coef as f32;
        self.aim = aim as f32;
        self.end = target;
        self.left = n as u32;
    }

    /// The level for this frame, then advance one frame.
    #[inline(always)]
    pub fn next(&mut self, t: &AdsrTimes) -> f32 {
        let out = self.level;
        match self.stage {
            Stage::Off | Stage::Sustain => {}
            Stage::Attack => {
                if self.left <= 1 {
                    self.level = 1.0;
                    self.left = 0;
                    self.enter_hold(t);
                } else {
                    self.left -= 1;
                    self.level += self.step;
                }
            }
            Stage::Hold => {
                if self.left <= 1 {
                    self.left = 0;
                    self.enter_decay(t);
                } else {
                    self.left -= 1;
                }
            }
            Stage::Decay | Stage::Release => {
                if self.left <= 1 {
                    self.level = self.end;
                    self.stage = if self.stage == Stage::Release { Stage::Off } else { Stage::Sustain };
                    self.left = 0;
                } else {
                    self.left -= 1;
                    self.level = self.aim + (self.level - self.aim) * self.coef;
                }
            }
        }
        out
    }

    /// Follow a sustain level change while sustaining (smoothly, through the caller's value).
    #[inline]
    pub fn track_sustain(&mut self, s: f32) {
        if self.stage == Stage::Sustain {
            self.level = s;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_take_their_times() {
        let t = AdsrTimes::from_ms(10.0, 20.0, 0.5, 30.0, 48000.0);
        let mut e = Adsr::default();
        e.gate_on(&t);
        let mut n = 0;
        while e.stage == Stage::Attack {
            e.next(&t);
            n += 1;
        }
        assert_eq!(n, 480);
        n = 0;
        while e.stage == Stage::Decay {
            e.next(&t);
            n += 1;
        }
        assert_eq!(n, 960);
        assert!((e.level - 0.5).abs() < 1e-6);
        e.gate_off(&t);
        n = 0;
        let mut last = e.level;
        while e.stage != Stage::Off {
            let v = e.next(&t);
            assert!(v <= last + 1e-7);
            last = v;
            n += 1;
        }
        assert_eq!(n, 1440);
        assert_eq!(e.level, 0.0);
    }

    #[test]
    fn the_hold_keeps_full_level_between_attack_and_decay() {
        let t = AdsrTimes::from_ms(10.0, 20.0, 0.5, 30.0, 48000.0).with_hold_ms(5.0, 48000.0);
        let mut e = Adsr::default();
        e.gate_on(&t);
        while e.stage == Stage::Attack {
            e.next(&t);
        }
        let mut n = 0;
        while e.stage == Stage::Hold {
            assert_eq!(e.next(&t), 1.0);
            n += 1;
        }
        assert_eq!(n, 240);
        assert_eq!(e.stage, Stage::Decay);
    }
}
