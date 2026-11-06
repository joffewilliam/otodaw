use super::{db2a, Cursor, Smoothed};
use crate::device::{load_params, save_params, Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx};

const GAIN: u32 = 0;
const PAN: u32 = 1;

/// Gain (dB) and balance pan (-1..1), the same pan law as render.py: left g*min(1, 1-pan),
/// right g*min(1, 1+pan).
pub struct Gain {
    gain_db: Smoothed,
    pan: Smoothed,
    // the last dB value and its amplitude
    last: (f32, f32),
}

impl Gain {
    pub fn new(gain_db: f32) -> Gain {
        Gain { gain_db: Smoothed::new(gain_db.clamp(-90.0, 24.0)), pan: Smoothed::new(0.0), last: (f32::NAN, 0.0) }
    }
}

impl Device for Gain {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Gain".into(), kind: DeviceKind::Effect, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![ParamInfo::new(GAIN, "Gain", "dB", -90.0, 24.0, 0.0), ParamInfo::new(PAN, "Pan", "", -1.0, 1.0, 0.0)]
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        let n = (sample_rate * 0.005) as u32;
        self.gain_db.set_len(n);
        self.pan.set_len(n);
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let lg = c.lane(GAIN);
        let lp = c.lane(PAN);
        let [ol, or] = c.output;
        let [il, ir] = c.input;
        let mut cur = Cursor::default();
        for i in 0..c.frames {
            while let Some(e) = cur.due(c.events, i) {
                if let Event::Param { id, value, .. } = *e {
                    match id {
                        GAIN => self.gain_db.set((value as f32).clamp(-90.0, 24.0)),
                        PAN => self.pan.set((value as f32).clamp(-1.0, 1.0)),
                        _ => {}
                    }
                }
            }
            let gd = match lg {
                Some(v) => {
                    self.gain_db.jump(v[i]);
                    v[i]
                }
                None => self.gain_db.next(),
            };
            let pn = match lp {
                Some(v) => {
                    self.pan.jump(v[i]);
                    v[i]
                }
                None => self.pan.next(),
            };
            if gd != self.last.0 {
                self.last = (gd, db2a(gd));
            }
            let a = self.last.1;
            ol[i] = il[i] * a * (1.0 - pn).min(1.0);
            or[i] = ir[i] * a * (1.0 + pn).min(1.0);
        }
    }
    fn reset(&mut self) {}
    fn param(&self, id: u32) -> f64 {
        match id {
            GAIN => self.gain_db.target() as f64,
            PAN => self.pan.target() as f64,
            _ => 0.0,
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        match id {
            GAIN => self.gain_db.jump((value as f32).clamp(-90.0, 24.0)),
            PAN => self.pan.jump((value as f32).clamp(-1.0, 1.0)),
            _ => {}
        }
    }
    fn save_state(&self) -> Vec<u8> {
        save_params(b"GAIN", self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(b"GAIN", self, data)
    }
}
