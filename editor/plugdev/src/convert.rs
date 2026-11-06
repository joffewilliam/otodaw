//! Parameter values. The engine uses plain values in each parameter's own range (Hz, dB, steps);
//! the plugin host uses normalized 0..1 values. `Range` converts between them with the range and
//! step count the plugin reports, and `ParamMap` holds the converted list and a sorted id index
//! that the audio thread can search without allocating.
//!
//! The mapping is linear: `plain = min + v * (max - min)`, rounded to a whole step for stepped
//! parameters (`steps` = n gives n + 1 values, VST3's step count). It is exact for CLAP, whose
//! host side uses the same formula. VST3 plugins may map normalized to plain on a curve of their
//! own; for them the engine's plain value is the linear one, and `param_text` gives the plugin's
//! own display text.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use engine::ParamInfo as EngineParam;
use plughost::ParamInfo as PluginParam;

/// The plain range of one parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
    /// 0 = continuous; n = n + 1 whole values from min to max.
    pub steps: u32,
}

impl Range {
    /// The plugin's range. A range that is empty, reversed or not a number is shown as 0..1.
    pub fn of(p: &PluginParam) -> Range {
        if p.min.is_finite() && p.max.is_finite() && p.max > p.min {
            Range { min: p.min, max: p.max, steps: p.steps }
        } else {
            Range { min: 0.0, max: 1.0, steps: p.steps }
        }
    }

    pub fn stepped(&self) -> bool {
        self.steps > 0
    }

    /// Normalized 0..1 to plain.
    #[inline]
    pub fn to_plain(&self, normalized: f64) -> f64 {
        let v = if normalized.is_nan() { 0.0 } else { normalized.clamp(0.0, 1.0) };
        if self.steps > 0 {
            let n = self.steps as f64;
            let k = (v * n).round();
            if k >= n {
                self.max
            } else {
                self.min + k * (self.max - self.min) / n
            }
        } else if v >= 1.0 {
            self.max
        } else {
            self.min + v * (self.max - self.min)
        }
    }

    /// Plain to normalized 0..1 (clamped to the range, whole steps for stepped parameters).
    #[inline]
    pub fn to_normalized(&self, plain: f64) -> f64 {
        let t = (plain - self.min) / (self.max - self.min);
        let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
        if self.steps > 0 {
            let n = self.steps as f64;
            (t * n).round() / n
        } else {
            t
        }
    }
}

/// The parameters of one plugin, in the plugin's list order, with both views.
#[derive(Clone, Debug)]
pub struct ParamMap {
    /// As the plugin host reports them (normalized defaults, flags, groups).
    pub plugin: Vec<PluginParam>,
    /// As the engine sees them (plain values, same order and ids).
    pub engine: Vec<EngineParam>,
    ranges: Vec<Range>,
    /// (id, index), sorted by id.
    by_id: Vec<(u32, u32)>,
}

impl ParamMap {
    pub fn new(plugin: Vec<PluginParam>) -> ParamMap {
        let ranges: Vec<Range> = plugin.iter().map(Range::of).collect();
        let engine = plugin
            .iter()
            .zip(&ranges)
            .map(|(p, r)| EngineParam {
                id: p.id,
                name: p.name.clone(),
                unit: intern(&p.unit),
                min: r.min,
                max: r.max,
                default: r.to_plain(p.default),
                steps: if r.steps > 0 { Some(r.steps.saturating_add(1)) } else { None },
            })
            .collect();
        let mut by_id: Vec<(u32, u32)> = plugin.iter().enumerate().map(|(i, p)| (p.id, i as u32)).collect();
        by_id.sort_unstable();
        by_id.dedup_by_key(|x| x.0);
        ParamMap { plugin, engine, ranges, by_id }
    }

    pub fn len(&self) -> usize {
        self.plugin.len()
    }

    pub fn is_empty(&self) -> bool {
        self.plugin.is_empty()
    }

    /// The list index of a parameter id. Audio-thread safe (a binary search).
    #[inline]
    pub fn index(&self, id: u32) -> Option<usize> {
        self.by_id.binary_search_by_key(&id, |x| x.0).ok().map(|k| self.by_id[k].1 as usize)
    }

    #[inline]
    pub fn range(&self, index: usize) -> Range {
        self.ranges[index]
    }

    /// The host may set it (not a read-only meter).
    #[inline]
    pub fn writable(&self, index: usize) -> bool {
        !self.plugin[index].read_only
    }

    /// The same ids in the same order.
    pub fn same_ids(&self, other: &[PluginParam]) -> bool {
        self.plugin.len() == other.len() && self.plugin.iter().zip(other).all(|(a, b)| a.id == b.id)
    }
}

/// The engine's `ParamInfo::unit` is `&'static str`; plugin units are strings read at load. Each
/// distinct unit is kept once for the life of the process (a few dozen in practice; capped).
fn intern(unit: &str) -> &'static str {
    const COMMON: [&str; 10] = ["", "Hz", "dB", "%", "ms", "s", "st", "ct", "smp", "x"];
    if let Some(c) = COMMON.iter().find(|c| **c == unit) {
        return c;
    }
    if unit.len() > 32 {
        return "";
    }
    static SET: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut set = SET.get_or_init(|| Mutex::new(HashSet::new())).lock().unwrap();
    if let Some(s) = set.get(unit) {
        return s;
    }
    if set.len() >= 1024 {
        return "";
    }
    let s: &'static str = Box::leak(unit.to_string().into_boxed_str());
    set.insert(s);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(id: u32, min: f64, max: f64, default: f64, steps: u32) -> PluginParam {
        PluginParam {
            id,
            name: format!("p{id}"),
            short_name: String::new(),
            unit: "Hz".into(),
            group: String::new(),
            min,
            max,
            default,
            steps,
            automatable: true,
            read_only: false,
            hidden: false,
            bypass: false,
        }
    }

    #[test]
    fn continuous_round_trip() {
        let r = Range { min: 20.0, max: 20000.0, steps: 0 };
        assert_eq!(r.to_plain(0.0), 20.0);
        assert_eq!(r.to_plain(1.0), 20000.0);
        assert!((r.to_plain(0.5) - 10010.0).abs() < 1e-9);
        for k in 0..=1000 {
            let v = k as f64 / 1000.0;
            assert!((r.to_normalized(r.to_plain(v)) - v).abs() < 1e-12, "{v}");
        }
        // outside the range clamps, NaN goes to the minimum
        assert_eq!(r.to_normalized(-5.0), 0.0);
        assert_eq!(r.to_normalized(1e9), 1.0);
        assert_eq!(r.to_normalized(f64::NAN), 0.0);
        assert_eq!(r.to_plain(f64::NAN), 20.0);
        assert_eq!(r.to_plain(2.0), 20000.0);
    }

    #[test]
    fn stepped_values_land_on_steps() {
        // Surge's "Osc Octave": seven values -3..+3, VST3 step count 6
        let r = Range { min: -3.0, max: 3.0, steps: 6 };
        for k in 0..=6 {
            let v = k as f64 / 6.0;
            assert_eq!(r.to_plain(v), -3.0 + k as f64);
            assert_eq!(r.to_normalized(-3.0 + k as f64), v);
        }
        // between steps rounds to the nearest
        assert_eq!(r.to_plain(0.55), 0.0);
        assert_eq!(r.to_normalized(1.4), 4.0 / 6.0);
        // a switch
        let s = Range { min: 0.0, max: 1.0, steps: 1 };
        assert_eq!(s.to_plain(0.49), 0.0);
        assert_eq!(s.to_plain(0.51), 1.0);
    }

    #[test]
    fn engine_view_matches_the_plugin_list() {
        let m = ParamMap::new(vec![param(7, 20.0, 20000.0, 0.25, 0), param(3, -3.0, 3.0, 0.5, 6), param(9, 1.0, 1.0, 0.0, 0)]);
        assert_eq!(m.len(), 3);
        assert_eq!(m.index(3), Some(1));
        assert_eq!(m.index(7), Some(0));
        assert_eq!(m.index(4), None);
        let e = &m.engine;
        assert_eq!((e[0].id, e[0].min, e[0].max, e[0].steps), (7, 20.0, 20000.0, None));
        assert!((e[0].default - (20.0 + 0.25 * 19980.0)).abs() < 1e-9);
        assert_eq!(e[0].unit, "Hz");
        // engine steps count values, the host counts steps
        assert_eq!(e[1].steps, Some(7));
        assert_eq!(e[1].default, 0.0);
        // the engine's own clamp agrees with the conversion
        assert_eq!(e[1].clamp(1.4), 1.0);
        // an empty range becomes 0..1
        assert_eq!((e[2].min, e[2].max), (0.0, 1.0));
    }

    #[test]
    fn units_are_kept_once() {
        let a = intern("Semitones");
        let b = intern(&String::from("Semitones"));
        assert!(std::ptr::eq(a, b));
        assert_eq!(intern("dB"), "dB");
    }
}
