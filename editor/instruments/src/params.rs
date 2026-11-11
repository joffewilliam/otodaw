//! A device's parameter table: names and ranges for the UI and automation, plain values, and the
//! smoothed values the audio code reads.
//!
//! A parameter's id is its index in the table, so ids stay stable as long as new parameters are
//! only added at the end.
//!
//! Timing: the audio code calls `control` every `CONTROL` frames of the device's own frame count.
//! Set values (`Event::Param`) glide to their target over `SMOOTH_MS`; an automation lane gives
//! the value at that frame. Because the steps follow the device's frame count, not the block
//! edges, the output doesn't depend on how the engine splits blocks.

use engine::{ParamInfo, ParamLane};

/// Frames between control updates (modulation, filter coefficients, smoothing steps).
pub const CONTROL: usize = 16;
/// Time a set value takes to reach its target.
pub const SMOOTH_MS: f64 = 20.0;

#[derive(Clone, Debug)]
pub struct Def {
    pub name: String,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub steps: Option<u32>,
    /// Glide to new values (continuous knobs); stepped and switch values jump.
    pub smooth: bool,
    /// Retired: kept so its id stays taken and older states load, but not listed, and set
    /// values and automation are ignored. Its saved value stays readable with `get`.
    pub hidden: bool,
}

pub struct Params {
    pub defs: Vec<Def>,
    /// Plain target values.
    value: Vec<f64>,
    /// What the audio code reads.
    cur: Vec<f32>,
    step: Vec<f32>,
    left: Vec<u32>,
    smooth_steps: u32,
}

impl Params {
    pub fn new() -> Params {
        Params { defs: Vec::new(), value: Vec::new(), cur: Vec::new(), step: Vec::new(), left: Vec::new(), smooth_steps: 60 }
    }

    /// Add a continuous parameter; returns its id.
    pub fn add(&mut self, name: &str, unit: &'static str, min: f64, max: f64, default: f64) -> u32 {
        self.push(Def { name: name.to_string(), unit, min, max, default, steps: None, smooth: true, hidden: false })
    }
    /// Add a parameter with `n` whole steps from min to max (a switch has 2).
    pub fn add_steps(&mut self, name: &str, unit: &'static str, min: f64, max: f64, default: f64, n: u32) -> u32 {
        self.push(Def { name: name.to_string(), unit, min, max, default, steps: Some(n), smooth: false, hidden: false })
    }
    pub fn add_switch(&mut self, name: &str, default: bool) -> u32 {
        self.add_steps(name, "", 0.0, 1.0, default as u32 as f64, 2)
    }
    fn push(&mut self, d: Def) -> u32 {
        let id = self.defs.len() as u32;
        self.value.push(d.default);
        self.cur.push(d.default as f32);
        self.step.push(0.0);
        self.left.push(0);
        self.defs.push(d);
        id
    }

    /// Retire parameter `id` (see `Def::hidden`).
    pub fn retire(&mut self, id: u32) {
        self.defs[id as usize].hidden = true;
    }
    pub fn is_hidden(&self, id: u32) -> bool {
        self.defs.get(id as usize).map(|d| d.hidden).unwrap_or(true)
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    pub fn infos(&self) -> Vec<ParamInfo> {
        self.defs
            .iter()
            .enumerate()
            .filter(|(_, d)| !d.hidden)
            .map(|(i, d)| {
                let p = ParamInfo::new(i as u32, &d.name, d.unit, d.min, d.max, d.default);
                match d.steps {
                    Some(n) => p.stepped(n),
                    None => p,
                }
            })
            .collect()
    }

    pub fn id_of(&self, name: &str) -> Option<u32> {
        self.defs.iter().position(|d| d.name == name && !d.hidden).map(|i| i as u32)
    }

    pub fn clamp(&self, id: u32, v: f64) -> f64 {
        let d = &self.defs[id as usize];
        let v = if v.is_finite() { v.clamp(d.min, d.max) } else { d.default };
        match d.steps {
            Some(n) if n > 1 => {
                let s = (d.max - d.min) / (n - 1) as f64;
                d.min + ((v - d.min) / s).round() * s
            }
            _ => v,
        }
    }

    pub fn prepare(&mut self, sample_rate: f64) {
        self.smooth_steps = ((SMOOTH_MS / 1000.0 * sample_rate) / CONTROL as f64).round().max(1.0) as u32;
    }

    /// Plain value (the target while smoothing).
    pub fn get(&self, id: u32) -> f64 {
        self.value.get(id as usize).copied().unwrap_or(0.0)
    }

    /// Set at once (off the audio thread, or a jump on it).
    pub fn set(&mut self, id: u32, v: f64) {
        let i = id as usize;
        if i >= self.defs.len() {
            return;
        }
        let v = self.clamp(id, v);
        self.value[i] = v;
        self.cur[i] = v as f32;
        self.left[i] = 0;
    }

    /// Set from an event: smooth for continuous parameters. Audio thread safe.
    pub fn set_smooth(&mut self, id: u32, v: f64) {
        let i = id as usize;
        if i >= self.defs.len() || self.defs[i].hidden {
            return;
        }
        let v = self.clamp(id, v);
        self.value[i] = v;
        if self.defs[i].smooth {
            self.left[i] = self.smooth_steps;
            self.step[i] = (v as f32 - self.cur[i]) / self.smooth_steps as f32;
        } else {
            self.cur[i] = v as f32;
            self.left[i] = 0;
        }
    }

    /// One control step at block frame `i`: advance smoothing, then apply automation lanes.
    pub fn control(&mut self, automation: &[ParamLane<'_>], i: usize) {
        self.step();
        for lane in automation {
            if let Some(&v) = lane.values.get(i) {
                self.lane(lane.id, v);
            }
        }
    }

    /// The smoothing part of `control`.
    pub fn step(&mut self) {
        for k in 0..self.cur.len() {
            if self.left[k] > 0 {
                self.left[k] -= 1;
                self.cur[k] = if self.left[k] == 0 { self.value[k] as f32 } else { self.cur[k] + self.step[k] };
            }
        }
    }

    /// An automation lane's value for parameter `id` at this control step.
    pub fn lane(&mut self, id: u32, v: f32) {
        let k = id as usize;
        if k < self.cur.len() && !self.defs[k].hidden {
            let v = self.clamp(id, v as f64);
            self.value[k] = v;
            self.cur[k] = v as f32;
            self.left[k] = 0;
        }
    }

    /// The value the audio code uses now.
    #[inline]
    pub fn cur(&self, id: u32) -> f32 {
        self.cur[id as usize]
    }
    #[inline]
    pub fn int(&self, id: u32) -> i32 {
        crate::util::round_i32(self.cur[id as usize])
    }
    #[inline]
    pub fn on(&self, id: u32) -> bool {
        self.cur[id as usize] >= 0.5
    }

    /// Jump every value to its target (after a reset).
    pub fn settle(&mut self) {
        for k in 0..self.cur.len() {
            self.cur[k] = self.value[k] as f32;
            self.left[k] = 0;
        }
    }

    /// Values as (id, value) pairs after a 4-byte tag and a count, little-endian.
    pub fn save(&self, tag: &[u8; 4], out: &mut Vec<u8>) {
        out.extend_from_slice(tag);
        out.extend_from_slice(&(self.value.len() as u32).to_le_bytes());
        for (i, v) in self.value.iter().enumerate() {
            out.extend_from_slice(&(i as u32).to_le_bytes());
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    /// Reads what `save` wrote; returns the bytes after it. Unknown ids are an error; missing ids
    /// keep their values (a state from an older version).
    pub fn load<'a>(&mut self, tag: &[u8; 4], data: &'a [u8]) -> Result<&'a [u8], String> {
        if data.len() < 8 || &data[..4] != tag {
            return Err(format!("not a {} state", String::from_utf8_lossy(tag)));
        }
        let n = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let end = 8 + n * 12;
        if data.len() < end {
            return Err("state is cut short".into());
        }
        for k in 0..n {
            let o = 8 + k * 12;
            let id = u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
            let v = f64::from_le_bytes(data[o + 4..o + 12].try_into().unwrap());
            if id as usize >= self.defs.len() {
                return Err(format!("state names parameter {id}, which this device lacks"));
            }
            self.set(id, v);
        }
        Ok(&data[end..])
    }
}

impl Default for Params {
    fn default() -> Self {
        Params::new()
    }
}

/// Little-endian readers for the extra state after the parameters.
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn u32(&mut self) -> Result<u32, String> {
        if self.0.len() < 4 {
            return Err("state is cut short".into());
        }
        let v = u32::from_le_bytes(self.0[..4].try_into().unwrap());
        self.0 = &self.0[4..];
        Ok(v)
    }
    pub fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    pub fn u64(&mut self) -> Result<u64, String> {
        let lo = self.u32()? as u64;
        let hi = self.u32()? as u64;
        Ok(lo | (hi << 32))
    }
}

pub fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
pub fn put_f32(out: &mut Vec<u8>, v: f32) {
    put_u32(out, v.to_bits());
}
pub fn put_u64(out: &mut Vec<u8>, v: u64) {
    put_u32(out, v as u32);
    put_u32(out, (v >> 32) as u32);
}
