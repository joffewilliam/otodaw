//! The song's sidechain duck (`render._duck` of the Python renderer) as an engine device.
//!
//! The key's level is its peak per 32-frame block, through an attack and release follower. The
//! duck is the full depth when the key is at -6 dBFS or above, none below -40 dBFS, linear in dB
//! between. One gain per block, applied to that block's frames. A block's gain is known when its
//! last key frame is in, so the device delays its audio by one block (32 frames of latency, which
//! the engine compensates). Blocks are counted on the timeline from `origin`, the frame the Python
//! renderer starts its window on, so the blocks fall on the same frames.

use engine::device::{Device, DeviceInfo, DeviceKind, ParamInfo, ProcessCtx, Tail};

pub const BLOCK: usize = 32;

const DEPTH: u32 = 0;
const ATTACK: u32 = 1;
const RELEASE: u32 = 2;

pub struct Duck {
    depth_db: f64,
    attack_ms: f64,
    release_ms: f64,
    origin: i64,
    sr: f64,
    aa: f64,
    ar: f64,
    /// Delay line of the input: one block.
    buf: [[f32; BLOCK]; 2],
    /// Key peak of the block being read, and its number.
    peak: f32,
    cur_block: i64,
    have_env: bool,
    env: f64,
    /// Gain per block for the last two blocks: (block, gain).
    gains: [(i64, f32); 2],
}

impl Duck {
    pub fn new(depth_db: f64, attack_ms: f64, release_ms: f64, origin: i64) -> Duck {
        let mut d = Duck {
            depth_db,
            attack_ms,
            release_ms,
            origin,
            sr: 48000.0,
            aa: 0.0,
            ar: 0.0,
            buf: [[0.0; BLOCK]; 2],
            peak: 0.0,
            cur_block: i64::MIN,
            have_env: false,
            env: 0.0,
            gains: [(i64::MIN, 1.0); 2],
        };
        d.coefs();
        d
    }

    fn coefs(&mut self) {
        let b = BLOCK as f64;
        self.aa = (-b / (self.sr * self.attack_ms.max(0.01) / 1000.0)).exp();
        self.ar = (-b / (self.sr * self.release_ms.max(0.1) / 1000.0)).exp();
    }

    /// The block's key peak is in: follow it and work out the block's gain.
    fn close_block(&mut self, block: i64) {
        let t = self.peak as f64;
        if !self.have_env {
            self.env = t;
            self.have_env = true;
        }
        self.env = if t > self.env { self.aa * self.env + (1.0 - self.aa) * t } else { self.ar * self.env + (1.0 - self.ar) * t };
        let db = 20.0 * self.env.max(1e-12).log10();
        let amt = ((db + 40.0) / 34.0).clamp(0.0, 1.0);
        let gdb = (-self.depth_db * amt) as f32;
        let g = 10f64.powf(gdb as f64 / 20.0) as f32;
        self.gains[(block & 1) as usize] = (block, g);
        self.peak = 0.0;
    }

    fn gain_of(&self, block: i64) -> f32 {
        let (b, g) = self.gains[(block & 1) as usize];
        if b == block {
            g
        } else {
            1.0
        }
    }
}

impl Device for Duck {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "duck".into(), kind: DeviceKind::Effect, sidechain: true }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![
            ParamInfo::new(DEPTH, "depth_db", "dB", 0.0, 48.0, 6.0),
            ParamInfo::new(ATTACK, "attack_ms", "ms", 0.0, 1000.0, 1.0),
            ParamInfo::new(RELEASE, "release_ms", "ms", 0.0, 5000.0, 120.0),
        ]
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
        self.coefs();
    }
    fn latency(&self) -> u32 {
        BLOCK as u32
    }
    fn tail(&self) -> Tail {
        Tail::Frames(BLOCK as u64)
    }
    fn process(&mut self, ctx: ProcessCtx<'_>) {
        let ProcessCtx { frames, input, output, sidechain, transport, .. } = ctx;
        let [ol, or] = output;
        for i in 0..frames {
            let p = transport.frame + i as i64 - self.origin;
            let block = p.div_euclid(BLOCK as i64);
            let j = p.rem_euclid(BLOCK as i64) as usize;
            if block != self.cur_block {
                self.cur_block = block;
                self.peak = 0.0;
            }
            // out: the frame one block back, with its block's gain (closed by now)
            let g = self.gain_of(block - 1);
            ol[i] = self.buf[0][j] * g;
            or[i] = self.buf[1][j] * g;
            self.buf[0][j] = input[0][i];
            self.buf[1][j] = input[1][i];
            if let Some(k) = sidechain {
                let m = k[0][i].abs().max(k[1][i].abs());
                if m > self.peak {
                    self.peak = m;
                }
            }
            if j == BLOCK - 1 {
                self.close_block(block);
            }
        }
    }
    fn reset(&mut self) {
        self.buf = [[0.0; BLOCK]; 2];
        self.peak = 0.0;
        self.cur_block = i64::MIN;
        self.have_env = false;
        self.env = 0.0;
        self.gains = [(i64::MIN, 1.0); 2];
    }
    fn param(&self, id: u32) -> f64 {
        match id {
            DEPTH => self.depth_db,
            ATTACK => self.attack_ms,
            _ => self.release_ms,
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        match id {
            DEPTH => self.depth_db = value,
            ATTACK => self.attack_ms = value,
            _ => self.release_ms = value,
        }
        self.coefs();
    }
    fn save_state(&self) -> Vec<u8> {
        engine::device::save_params(b"duck", self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        engine::device::load_params(b"duck", self, data)
    }
}
