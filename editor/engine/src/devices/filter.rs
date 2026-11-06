use super::{Cursor, Smoothed};
use crate::device::{load_params, save_params, Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx};

const MODE: u32 = 0;
const CUTOFF: u32 = 1;
const RES: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    LowPass,
    HighPass,
    BandPass,
}

/// A 12 dB/octave state-variable filter (the trapezoidal "TPT" form), stable under fast cutoff
/// automation. Cutoff 20 Hz..20 kHz, resonance 0..1.
pub struct Filter {
    mode: FilterMode,
    cutoff: Smoothed,
    res: Smoothed,
    sr: f64,
    s: [[f32; 2]; 2],
    // coefficients for the last (cutoff, res)
    last: (f32, f32),
    g: f32,
    k: f32,
    a: [f32; 3],
}

impl Filter {
    pub fn new(mode: FilterMode, cutoff_hz: f32, resonance: f32) -> Filter {
        Filter {
            mode,
            cutoff: Smoothed::new(cutoff_hz.clamp(20.0, 20000.0)),
            res: Smoothed::new(resonance.clamp(0.0, 1.0)),
            sr: 48000.0,
            s: [[0.0; 2]; 2],
            last: (f32::NAN, f32::NAN),
            g: 0.0,
            k: 0.0,
            a: [0.0; 3],
        }
    }

    #[inline]
    fn coefs(&mut self, fc: f32, r: f32) {
        if (fc, r) != self.last {
            let f = fc.min((self.sr * 0.49) as f32);
            self.g = (std::f32::consts::PI * f / self.sr as f32).tan();
            self.k = 2.0 - 1.98 * r; // damping: 2 (no resonance) .. 0.02
            let a1 = 1.0 / (1.0 + self.g * (self.g + self.k));
            self.a = [a1, self.g * a1, self.g * self.g * a1];
            self.last = (fc, r);
        }
    }
}

fn mode_of(v: f64) -> FilterMode {
    match v.round() as i64 {
        1 => FilterMode::HighPass,
        2 => FilterMode::BandPass,
        _ => FilterMode::LowPass,
    }
}

impl Device for Filter {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Filter".into(), kind: DeviceKind::Effect, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![
            ParamInfo::new(MODE, "Mode", "", 0.0, 2.0, 0.0).stepped(3),
            ParamInfo::new(CUTOFF, "Cutoff", "Hz", 20.0, 20000.0, 1000.0),
            ParamInfo::new(RES, "Resonance", "", 0.0, 1.0, 0.0),
        ]
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
        let n = (sample_rate * 0.005) as u32;
        self.cutoff.set_len(n);
        self.res.set_len(n);
        self.last = (f32::NAN, f32::NAN);
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let lc = c.lane(CUTOFF);
        let lr = c.lane(RES);
        let [ol, or] = c.output;
        let [il, ir] = c.input;
        let mut cur = Cursor::default();
        for i in 0..c.frames {
            while let Some(e) = cur.due(c.events, i) {
                if let Event::Param { id, value, .. } = *e {
                    match id {
                        CUTOFF => self.cutoff.set((value as f32).clamp(20.0, 20000.0)),
                        RES => self.res.set((value as f32).clamp(0.0, 1.0)),
                        MODE => self.mode = mode_of(value),
                        _ => {}
                    }
                }
            }
            let fc = match lc {
                Some(v) => {
                    let x = v[i].clamp(20.0, 20000.0);
                    self.cutoff.jump(x);
                    x
                }
                None => self.cutoff.next(),
            };
            let r = match lr {
                Some(v) => {
                    let x = v[i].clamp(0.0, 1.0);
                    self.res.jump(x);
                    x
                }
                None => self.res.next(),
            };
            self.coefs(fc, r);
            let k = self.k;
            let [a1, a2, a3] = self.a;
            let x2 = [il[i], ir[i]];
            let mut y2 = [0f32; 2];
            for ch in 0..2 {
                let x = x2[ch];
                let [ic1, ic2] = self.s[ch];
                let v3 = x - ic2;
                let v1 = a1 * ic1 + a2 * v3;
                let v2 = ic2 + a2 * ic1 + a3 * v3;
                self.s[ch] = [2.0 * v1 - ic1, 2.0 * v2 - ic2];
                y2[ch] = match self.mode {
                    FilterMode::LowPass => v2,
                    FilterMode::BandPass => v1,
                    FilterMode::HighPass => x - k * v1 - v2,
                };
            }
            ol[i] = y2[0];
            or[i] = y2[1];
        }
        // flush tiny state (denormals); per frame would cost more than it saves
        for s in self.s.iter_mut().flatten() {
            if s.abs() < 1e-20 {
                *s = 0.0;
            }
        }
    }
    fn reset(&mut self) {
        self.s = [[0.0; 2]; 2];
    }
    fn param(&self, id: u32) -> f64 {
        match id {
            MODE => self.mode as u32 as f64,
            CUTOFF => self.cutoff.target() as f64,
            RES => self.res.target() as f64,
            _ => 0.0,
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        match id {
            MODE => self.mode = mode_of(value),
            CUTOFF => self.cutoff.jump((value as f32).clamp(20.0, 20000.0)),
            RES => self.res.jump((value as f32).clamp(0.0, 1.0)),
            _ => {}
        }
    }
    fn save_state(&self) -> Vec<u8> {
        save_params(b"FILT", self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(b"FILT", self, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Transport;

    fn run(f: &mut Filter, x: &[f32]) -> Vec<f32> {
        let mut l = vec![0f32; x.len()];
        let mut r = vec![0f32; x.len()];
        let t = Transport::default();
        f.process(ProcessCtx { frames: x.len(), input: [x, x], output: [&mut l, &mut r], sidechain: None, events: &[], automation: &[], transport: &t });
        l
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn lowpass_passes_lows_and_cuts_highs() {
        let sr = 48000.0;
        let tone = |hz: f64| -> Vec<f32> { (0..9600).map(|i| (2.0 * std::f64::consts::PI * hz * i as f64 / sr).sin() as f32).collect() };
        let mut f = Filter::new(FilterMode::LowPass, 1000.0, 0.0);
        f.prepare(sr, 9600);
        let lo = rms(&run(&mut f, &tone(100.0))[4800..]);
        f.reset();
        let hi = rms(&run(&mut f, &tone(10000.0))[4800..]);
        assert!(lo > 0.68, "{lo}");
        assert!(hi < 0.01, "{hi}");
    }

    #[test]
    fn state_round_trip() {
        let mut f = Filter::new(FilterMode::HighPass, 300.0, 0.4);
        let s = f.save_state();
        let mut g = Filter::new(FilterMode::LowPass, 1000.0, 0.0);
        g.load_state(&s).unwrap();
        assert_eq!(g.param(MODE), 1.0);
        assert_eq!(g.param(CUTOFF), 300.0);
        assert!((g.param(RES) - 0.4).abs() < 1e-6);
        assert!(g.load_state(b"GAIN\0\0\0\0").is_err());
        f.set_param(CUTOFF, 1e9);
        assert_eq!(f.param(CUTOFF), 20000.0);
    }
}
