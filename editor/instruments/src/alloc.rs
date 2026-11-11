//! Voice allocation shared by the instruments: poly with a voice limit, mono with a held-note
//! stack, and click-free stealing.
//!
//! Stealing never cuts a voice off. The stolen voice fades out over `STEAL_MS` in its own slot
//! while the new note starts in another; the pool has `SPARE` slots beyond the largest voice
//! limit for that. Only when every slot is busy is the quietest fading voice reused at once.

/// Fade of a stolen or choked voice.
pub const STEAL_MS: f32 = 4.0;
/// Longest fade of a stolen synth voice: a low note fades over one cycle of its pitch, up to this.
pub const STEAL_MAX_MS: f32 = 20.0;

/// Fade in frames for a stolen voice at `hz`: `STEAL_MS`, or one cycle for a note lower than
/// 250 Hz, up to `STEAL_MAX_MS`. A fade shorter than a cycle cuts the wave down within part of
/// one swing, which is a click at the note's own pitch.
pub fn steal_frames(sr: f64, hz: f64) -> f32 {
    let ms = (1000.0 / hz.max(1.0)).clamp(STEAL_MS as f64, STEAL_MAX_MS as f64);
    (ms / 1000.0 * sr) as f32
}
/// Extra slots for voices that are fading out.
pub const SPARE: usize = 8;

pub trait VoiceSlot {
    /// Sounding (in any stage, fading included).
    fn active(&self) -> bool;
    /// Note released, still sounding.
    fn released(&self) -> bool;
    /// Fading out after a steal or choke.
    fn fading(&self) -> bool;
    /// Current output level, for picking the quietest.
    fn level(&self) -> f32;
    /// Note-on counter value when it started.
    fn age(&self) -> u64;
}

/// Where a new note goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
    pub slot: usize,
    /// A voice to fade out because the limit is reached.
    pub steal: Option<usize>,
}

/// Pick a slot for a new note under `limit` sounding (not fading) voices.
pub fn pick<V: VoiceSlot>(voices: &[V], limit: usize) -> Pick {
    let limit = limit.max(1);
    let sounding = voices.iter().filter(|v| v.active() && !v.fading()).count();
    let steal = if sounding >= limit {
        // the quietest released voice, else the oldest held one
        let rel = voices
            .iter()
            .enumerate()
            .filter(|(_, v)| v.active() && !v.fading() && v.released())
            .min_by(|a, b| a.1.level().partial_cmp(&b.1.level()).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(i, _)| i);
        rel.or_else(|| voices.iter().enumerate().filter(|(_, v)| v.active() && !v.fading()).min_by_key(|(_, v)| v.age()).map(|(i, _)| i))
    } else {
        None
    };
    let free = voices.iter().position(|v| !v.active());
    let slot = match free {
        Some(i) => i,
        None => {
            // every slot busy: reuse the quietest fading voice, else the stolen one itself
            voices
                .iter()
                .enumerate()
                .filter(|(i, v)| v.fading() || Some(*i) == steal)
                .min_by(|a, b| a.1.level().partial_cmp(&b.1.level()).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(i, _)| i)
                .unwrap_or(0)
        }
    };
    Pick { slot, steal: if steal == Some(slot) { None } else { steal } }
}

/// Held keys for mono play, newest last; fixed size, no allocation.
#[derive(Clone, Copy, Debug)]
pub struct NoteStack {
    keys: [(u8, u8, u32, f32); 16],
    n: usize,
}

impl Default for NoteStack {
    fn default() -> Self {
        NoteStack { keys: [(0, 0, 0, 0.0); 16], n: 0 }
    }
}

impl NoteStack {
    /// key, channel, id, velocity.
    pub fn push(&mut self, key: u8, channel: u8, id: u32, vel: f32) {
        self.remove(id);
        if self.n == self.keys.len() {
            self.keys.copy_within(1.., 0);
            self.n -= 1;
        }
        self.keys[self.n] = (key, channel, id, vel);
        self.n += 1;
    }
    pub fn remove(&mut self, id: u32) -> bool {
        if let Some(i) = self.keys[..self.n].iter().position(|k| k.2 == id) {
            self.keys.copy_within(i + 1..self.n, i);
            self.n -= 1;
            true
        } else {
            false
        }
    }
    pub fn top(&self) -> Option<(u8, u8, u32, f32)> {
        if self.n > 0 {
            Some(self.keys[self.n - 1])
        } else {
            None
        }
    }
    pub fn clear(&mut self) {
        self.n = 0;
    }
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Default)]
    struct V {
        on: bool,
        rel: bool,
        fade: bool,
        lvl: f32,
        age: u64,
    }
    impl VoiceSlot for V {
        fn active(&self) -> bool {
            self.on
        }
        fn released(&self) -> bool {
            self.rel
        }
        fn fading(&self) -> bool {
            self.fade
        }
        fn level(&self) -> f32 {
            self.lvl
        }
        fn age(&self) -> u64 {
            self.age
        }
    }

    #[test]
    fn steals_released_then_oldest() {
        let mut v = [V::default(); 6];
        for i in 0..4 {
            v[i] = V { on: true, lvl: 1.0, age: i as u64 + 1, ..Default::default() };
        }
        // limit 4: steal the oldest, new note into a free slot
        assert_eq!(pick(&v, 4), Pick { slot: 4, steal: Some(0) });
        v[2].rel = true;
        v[2].lvl = 0.2;
        assert_eq!(pick(&v, 4), Pick { slot: 4, steal: Some(2) });
        // under the limit: no steal
        assert_eq!(pick(&v, 5), Pick { slot: 4, steal: None });
    }

    #[test]
    fn stack_returns_to_the_previous_key() {
        let mut s = NoteStack::default();
        s.push(60, 0, 1, 1.0);
        s.push(64, 0, 2, 1.0);
        assert_eq!(s.top().unwrap().0, 64);
        s.remove(2);
        assert_eq!(s.top().unwrap().0, 60);
        s.remove(1);
        assert!(s.top().is_none());
    }
}
