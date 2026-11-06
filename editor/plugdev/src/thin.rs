//! Automation to parameter events. The engine gives a device one automated value per frame; a
//! plugin takes sample-accurate parameter events. Sending one event per frame would flood the
//! plugin (and its host), so `thin` sends a value only when it has moved far enough:
//!
//! - The first value, and any jump of at least `jump`, go out at once, at their exact frame.
//! - While the value moves, a new event goes out once it is `step` away from the last one sent,
//!   and no sooner than `min_gap` frames after it.
//! - When the value stops moving (a ramp ends), the exact end value goes out (within `min_gap`
//!   frames), so the plugin lands on the same value as the curve.
//! - Stepped parameters send every change at once (they change rarely, and a late step is heard).
//!
//! The state carries over between blocks, so the events don't depend on how frames are split.
//! With the defaults, a full-range linear ramp over one second at 48 kHz sends about 1000 events
//! instead of 48000, and the value the plugin holds is never more than `jump` from the curve.

/// How densely automation becomes events (normalized units and frames).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thinning {
    pub step: f64,
    pub min_gap: u32,
    pub jump: f64,
}

impl Default for Thinning {
    fn default() -> Thinning {
        Thinning { step: 1.0 / 1024.0, min_gap: 32, jump: 1.0 / 64.0 }
    }
}

/// What `thin` remembers about one automated parameter between blocks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaneState {
    /// The last value the plugin was sent (NaN: unknown, send the next value).
    pub sent: f64,
    /// The value at the previous frame.
    pub prev: f64,
    /// Frames since the last event.
    pub since: u32,
}

impl LaneState {
    pub const NEW: LaneState = LaneState { sent: f64::NAN, prev: f64::NAN, since: u32::MAX };

    /// The plugin now holds `value` (set from elsewhere): compare the next frames with it.
    pub fn sent_elsewhere(&mut self, value: f64) {
        self.sent = value;
        self.since = 0;
    }
}

impl Default for LaneState {
    fn default() -> LaneState {
        LaneState::NEW
    }
}

/// Turn one block of normalized values into events: `emit(frame offset, value)`. Returns how
/// many it emitted.
#[inline]
pub fn thin(values: impl Iterator<Item = f64>, st: &mut LaneState, stepped: bool, cfg: &Thinning, mut emit: impl FnMut(u32, f64)) -> usize {
    let mut n = 0;
    for (i, v) in values.enumerate() {
        if v != st.sent {
            let d = if st.sent.is_nan() { f64::INFINITY } else { (v - st.sent).abs() };
            let flat = v == st.prev;
            let go = stepped || d >= cfg.jump || (st.since >= cfg.min_gap && (d >= cfg.step || flat));
            if go {
                emit(i as u32, v);
                n += 1;
                st.sent = v;
                st.since = 0;
            }
        }
        st.prev = v;
        st.since = st.since.saturating_add(1);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thin a whole lane in blocks of `block` frames; returns (frame, value) events.
    fn run(lane: &[f64], block: usize, stepped: bool, cfg: &Thinning, st: &mut LaneState) -> Vec<(usize, f64)> {
        let mut out = vec![];
        let mut pos = 0;
        while pos < lane.len() {
            let n = block.min(lane.len() - pos);
            thin(lane[pos..pos + n].iter().copied(), st, stepped, cfg, |o, v| out.push((pos + o as usize, v)));
            pos += n;
        }
        out
    }

    /// The value the plugin holds at each frame (events applied at their frame).
    fn held(events: &[(usize, f64)], frames: usize, start: f64) -> Vec<f64> {
        let mut h = vec![start; frames];
        let mut k = 0;
        let mut cur = start;
        for (i, x) in h.iter_mut().enumerate() {
            while k < events.len() && events[k].0 <= i {
                cur = events[k].1;
                k += 1;
            }
            *x = cur;
        }
        h
    }

    #[test]
    fn a_ramp_is_thinned_and_lands_exactly() {
        let cfg = Thinning::default();
        let frames = 48000;
        // 0.25 s flat, 0.5 s ramp 0 -> 1, then flat
        let lane: Vec<f64> = (0..frames)
            .map(|i| {
                let t = (i as f64 - 12000.0) / 24000.0;
                t.clamp(0.0, 1.0)
            })
            .collect();
        let mut st = LaneState::NEW;
        let ev = run(&lane, 256, false, &cfg, &mut st);
        println!("ramp: {} events for {} frames", ev.len(), frames);
        assert!(ev.len() > 500 && ev.len() < 1100, "{} events", ev.len());
        // first value at frame 0, last value exact, nothing after the ramp settles
        assert_eq!(ev[0], (0, 0.0));
        assert_eq!(ev.last().unwrap().1, 1.0);
        assert!(ev.last().unwrap().0 <= 36000 + cfg.min_gap as usize);
        // never more than `jump` from the curve, and close on average
        let h = held(&ev, frames, f64::NAN);
        let worst = lane.iter().zip(&h).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        assert!(worst <= cfg.jump, "worst {worst}");
        assert!(worst <= 2.0 * cfg.step, "worst {worst}");
        // gaps respected
        assert!(ev.windows(2).all(|w| w[1].0 - w[0].0 >= cfg.min_gap as usize));
    }

    #[test]
    fn a_flat_lane_sends_once() {
        let cfg = Thinning::default();
        let lane = vec![0.3; 10000];
        let mut st = LaneState::NEW;
        assert_eq!(run(&lane, 256, false, &cfg, &mut st), vec![(0, 0.3)]);
        // the plugin already holds the value: nothing at all
        let mut st = LaneState::NEW;
        st.sent_elsewhere(0.3);
        assert!(run(&lane, 256, false, &cfg, &mut st).is_empty());
    }

    #[test]
    fn a_jump_goes_out_at_its_frame() {
        let cfg = Thinning::default();
        let lane: Vec<f64> = (0..2000).map(|i| if i < 1234 { 0.1 } else { 0.9 }).collect();
        let mut st = LaneState::NEW;
        assert_eq!(run(&lane, 256, false, &cfg, &mut st), vec![(0, 0.1), (1234, 0.9)]);
        // a small jump right after an event waits for the gap, then lands exactly
        let lane: Vec<f64> = (0..200).map(|i| if i < 5 { 0.5 } else { 0.505 }).collect();
        let mut st = LaneState::NEW;
        assert_eq!(run(&lane, 64, false, &cfg, &mut st), vec![(0, 0.5), (cfg.min_gap as usize, 0.505)]);
    }

    #[test]
    fn stepped_changes_go_out_at_once() {
        let cfg = Thinning::default();
        let lane: Vec<f64> = (0..1000).map(|i| ((i / 7) % 3) as f64 / 6.0).collect();
        let mut st = LaneState::NEW;
        let ev = run(&lane, 100, true, &cfg, &mut st);
        let changes: Vec<usize> = (0..1000).filter(|&i| i == 0 || lane[i] != lane[i - 1]).collect();
        assert_eq!(ev.iter().map(|e| e.0).collect::<Vec<_>>(), changes);
    }

    #[test]
    fn block_size_does_not_change_the_events() {
        let cfg = Thinning::default();
        let lane: Vec<f64> = (0..30000).map(|i| 0.5 + 0.45 * (i as f64 / 3000.0).sin()).collect();
        let mut a = LaneState::NEW;
        let mut b = LaneState::NEW;
        let ea = run(&lane, 256, false, &cfg, &mut a);
        let eb = run(&lane, 37, false, &cfg, &mut b);
        assert_eq!(ea, eb);
        assert!(ea.len() < 3000, "{}", ea.len());
    }
}
