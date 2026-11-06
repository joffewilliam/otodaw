//! MIDI learn: control a parameter of any device from a knob or fader.
//!
//! A binding ties a controller (port, channel, controller number) to a parameter (device id,
//! parameter id) with the range the knob sweeps. To learn one, call `learn` with the target and
//! move a knob; the first controller message that arrives becomes the binding.
//!
//! **Soft takeover.** When the knob is not where the parameter is, turning it must not make the
//! parameter jump. A binding with `pickup` (the default) ignores the knob until it reaches the
//! parameter's value (within about 2% of its range) or sweeps across it between two messages;
//! from then on it follows the knob. When something else moves the parameter (the screen,
//! automation, a preset), call `note_param_set` and the binding waits for the knob to find the
//! value again. A binding without `pickup` follows the knob at once.
//!
//! Bindings save to a TOML file (`save`, `load`). The port is the port's name; an empty name
//! matches any port. Channels are 1 to 16; 0 matches any channel.

use crate::midi::MidiMessage;
use engine::DeviceId;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// How near the knob has to be to the parameter to pick it up, as a part of the range.
pub const PICKUP_WINDOW: f64 = 0.02;
pub const FILE_VERSION: u32 = 1;

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    /// The MIDI port's name; empty for any port.
    #[serde(default)]
    pub port: String,
    /// 1 to 16; 0 for any channel.
    #[serde(default)]
    pub channel: u8,
    pub controller: u8,
    pub device: u64,
    pub param: u32,
    /// The parameter value with the knob at 0 and at 127.
    pub min: f64,
    pub max: f64,
    #[serde(default)]
    pub invert: bool,
    #[serde(default = "yes")]
    pub pickup: bool,
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    #[serde(default)]
    binding: Vec<Binding>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamChange {
    pub device: DeviceId,
    pub param: u32,
    pub value: f64,
}

#[derive(Debug, Default)]
struct State {
    picked: bool,
    last_cc: Option<f64>,
    /// The value this binding last set.
    last_sent: Option<f64>,
}

#[derive(Debug)]
struct Learning {
    device: DeviceId,
    param: u32,
    min: f64,
    max: f64,
}

/// What `handle` did.
#[derive(Debug, Default, PartialEq)]
pub struct Handled {
    /// Parameter changes to send to the engine (`Engine::set_param`).
    pub changes: Vec<ParamChange>,
    /// The binding a learning step made.
    pub learned: Option<Binding>,
}

#[derive(Debug, Default)]
pub struct MidiLearn {
    bindings: Vec<Binding>,
    state: Vec<State>,
    learning: Option<Learning>,
}

impl MidiLearn {
    pub fn new() -> MidiLearn {
        MidiLearn::default()
    }

    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// Add a binding yourself (replacing the ones on the same controller or the same target).
    pub fn add(&mut self, b: Binding) -> Result<(), String> {
        check(&b)?;
        self.remove_matching(&b);
        self.bindings.push(b);
        self.state.push(State::default());
        Ok(())
    }

    pub fn remove(&mut self, index: usize) -> Option<Binding> {
        if index >= self.bindings.len() {
            return None;
        }
        self.state.remove(index);
        Some(self.bindings.remove(index))
    }

    pub fn clear(&mut self) {
        self.bindings.clear();
        self.state.clear();
    }

    fn remove_matching(&mut self, b: &Binding) {
        let mut i = 0;
        while i < self.bindings.len() {
            let o = &self.bindings[i];
            let same_knob = o.port == b.port && o.channel == b.channel && o.controller == b.controller;
            let same_target = o.device == b.device && o.param == b.param;
            if same_knob || same_target {
                self.bindings.remove(i);
                self.state.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Wait for the next controller message and bind it to this parameter. `min` and `max` are
    /// the values at the knob's two ends (the parameter's range).
    pub fn learn(&mut self, device: DeviceId, param: u32, min: f64, max: f64) {
        self.learning = Some(Learning { device, param, min, max });
    }

    pub fn cancel_learn(&mut self) {
        self.learning = None;
    }

    pub fn is_learning(&self) -> bool {
        self.learning.is_some()
    }

    /// Something other than a knob set this parameter: its bindings wait for the knob to find
    /// the value again.
    pub fn note_param_set(&mut self, device: DeviceId, param: u32, value: f64) {
        for (b, s) in self.bindings.iter().zip(self.state.iter_mut()) {
            if b.device == device.0 && b.param == param && s.last_sent.map(|v| (v - value).abs() > 1e-9).unwrap_or(true) {
                s.picked = false;
                s.last_cc = None;
            }
        }
    }

    /// Feed one message from `port`. `current` returns a parameter's value now (for the
    /// takeover); it may return `None` for a parameter it does not know, and the binding then
    /// follows the knob at once.
    pub fn handle(&mut self, port: &str, msg: &MidiMessage, current: &mut dyn FnMut(DeviceId, u32) -> Option<f64>) -> Handled {
        let MidiMessage::ControlChange { channel, controller, value } = *msg else {
            return Handled::default();
        };
        let mut out = Handled::default();
        if let Some(l) = self.learning.take() {
            let b = Binding { port: port.to_string(), channel: channel + 1, controller, device: l.device.0, param: l.param, min: l.min, max: l.max, invert: false, pickup: true };
            self.remove_matching(&b);
            self.bindings.push(b.clone());
            self.state.push(State::default());
            out.learned = Some(b);
            // the knob is where it is: the binding takes over when it meets the parameter
            return out;
        }
        let x = value as f64 / 127.0;
        for (b, s) in self.bindings.iter().zip(self.state.iter_mut()) {
            if b.controller != controller || (b.channel != 0 && b.channel != channel + 1) || (!b.port.is_empty() && b.port != port) {
                continue;
            }
            let knob = if b.invert { 1.0 - x } else { x };
            if b.pickup && !s.picked {
                // the parameter's place in its range, 0 at `min`
                let here = current(DeviceId(b.device), b.param).map(|v| if b.max != b.min { ((v - b.min) / (b.max - b.min)).clamp(0.0, 1.0) } else { 0.0 });
                match here {
                    None => s.picked = true,
                    Some(n) => {
                        // the controller value that gives the parameter's value now
                        let target = if b.invert { 1.0 - n } else { n };
                        let near = (x - target).abs() <= PICKUP_WINDOW;
                        let crossed = s.last_cc.map(|l| (l - target) * (x - target) <= 0.0).unwrap_or(false);
                        if near || crossed {
                            s.picked = true;
                        }
                    }
                }
                s.last_cc = Some(x);
            }
            if !b.pickup || s.picked {
                let v = b.min + knob * (b.max - b.min);
                s.last_sent = Some(v);
                out.changes.push(ParamChange { device: DeviceId(b.device), param: b.param, value: v });
            }
        }
        out
    }

    // -------------------------------------------------------------------------- files

    pub fn to_toml(&self) -> Result<String, String> {
        toml::to_string_pretty(&File { version: FILE_VERSION, binding: self.bindings.clone() }).map_err(|e| e.to_string())
    }

    pub fn from_toml(text: &str) -> Result<MidiLearn, String> {
        let f: File = toml::from_str(text).map_err(|e| format!("MIDI learn file: {e}"))?;
        if f.version != FILE_VERSION {
            return Err(format!("MIDI learn file: version {} is not one this program reads (it reads {FILE_VERSION})", f.version));
        }
        let mut m = MidiLearn::new();
        for (i, b) in f.binding.into_iter().enumerate() {
            check(&b).map_err(|e| format!("MIDI learn file: binding {}: {e}", i + 1))?;
            m.bindings.push(b);
            m.state.push(State::default());
        }
        Ok(m)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = self.to_toml()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        // write beside the file and rename, so a crash leaves the old file
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn load(path: &Path) -> Result<MidiLearn, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        MidiLearn::from_toml(&text)
    }
}

fn check(b: &Binding) -> Result<(), String> {
    if b.channel > 16 {
        return Err(format!("channel {} is not 0 to 16", b.channel));
    }
    if b.controller > 127 {
        return Err(format!("controller {} is not 0 to 127", b.controller));
    }
    if !b.min.is_finite() || !b.max.is_finite() {
        return Err("the range must be finite".into());
    }
    Ok(())
}
