use super::{db2a, Cursor};
use crate::device::{load_params, save_params, Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx};

const DEPTH: u32 = 0;
const ATTACK: u32 = 1;
const RELEASE: u32 = 2;
/// -6 dBFS: the key level for full depth.
const FULL: f32 = 0.501_187_2;

/// Sidechain ducking, as render.py's `_duck`: the key's peak level through an attack/release
/// follower; full depth when the key is at -6 dBFS or above, none below -40 dBFS, linear in dB
/// between. With no key connected it passes the audio unchanged.
pub struct Ducker {
    depth_db: f32,
    attack_ms: f32,
    release_ms: f32,
    sr: f64,
    env: f32,
    ca: f32,
    cr: f32,
}

impl Ducker {
    pub fn new(depth_db: f32, attack_ms: f32, release_ms: f32) -> Ducker {
        let mut d = Ducker { depth_db: depth_db.clamp(0.0, 60.0), attack_ms: attack_ms.clamp(0.1, 500.0), release_ms: release_ms.clamp(1.0, 2000.0), sr: 48000.0, env: 0.0, ca: 0.0, cr: 0.0 };
        d.coefs();
        d
    }
    fn coefs(&mut self) {
        self.ca = (1.0 - (-1.0 / (self.sr * self.attack_ms as f64 / 1000.0)).exp()) as f32;
        self.cr = (1.0 - (-1.0 / (self.sr * self.release_ms as f64 / 1000.0)).exp()) as f32;
    }
}

impl Device for Ducker {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Ducker".into(), kind: DeviceKind::Effect, sidechain: true }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![
            ParamInfo::new(DEPTH, "Depth", "dB", 0.0, 60.0, 6.0),
            ParamInfo::new(ATTACK, "Attack", "ms", 0.1, 500.0, 5.0),
            ParamInfo::new(RELEASE, "Release", "ms", 1.0, 2000.0, 120.0),
        ]
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
        self.coefs();
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let ld = c.lane(DEPTH);
        let [ol, or] = c.output;
        let [il, ir] = c.input;
        let mut cur = Cursor::default();
        for i in 0..c.frames {
            while let Some(e) = cur.due(c.events, i) {
                if let Event::Param { id, value, .. } = *e {
                    self.set_param(id, value);
                }
            }
            let Some([kl, kr]) = c.sidechain else {
                ol[i] = il[i];
                or[i] = ir[i];
                continue;
            };
            let depth = match ld {
                Some(v) => v[i].clamp(0.0, 60.0),
                None => self.depth_db,
            };
            let k = kl[i].abs().max(kr[i].abs());
            let coef = if k > self.env { self.ca } else { self.cr };
            self.env += (k - self.env) * coef;
            if self.env < 1e-20 {
                self.env = 0.0;
            }
            // amount: 0 at -40 dB, 1 at -6 dB, linear in dB; the gain 10^(-depth*amt/20) is
            // (100*env)^(-depth/34) between
            let g = if self.env <= 0.01 {
                1.0
            } else if self.env >= FULL {
                db2a(-depth)
            } else {
                (100.0 * self.env).powf(-depth / 34.0)
            };
            ol[i] = il[i] * g;
            or[i] = ir[i] * g;
        }
    }
    fn reset(&mut self) {
        self.env = 0.0;
    }
    fn param(&self, id: u32) -> f64 {
        match id {
            DEPTH => self.depth_db as f64,
            ATTACK => self.attack_ms as f64,
            RELEASE => self.release_ms as f64,
            _ => 0.0,
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        let v = value as f32;
        match id {
            DEPTH => self.depth_db = v.clamp(0.0, 60.0),
            ATTACK => {
                self.attack_ms = v.clamp(0.1, 500.0);
                self.coefs();
            }
            RELEASE => {
                self.release_ms = v.clamp(1.0, 2000.0);
                self.coefs();
            }
            _ => {}
        }
    }
    fn save_state(&self) -> Vec<u8> {
        save_params(b"DUCK", self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(b"DUCK", self, data)
    }
}
