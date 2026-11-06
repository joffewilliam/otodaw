use super::{Cursor, Smoothed};
use crate::device::{load_params, save_params, Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};

const TIME: u32 = 0;
const FEEDBACK: u32 = 1;
const MIX: u32 = 2;
const MAX_S: f64 = 4.0;

/// A stereo feedback delay: time 1..4000 ms, feedback 0..0.95, dry/wet mix 0..1.
pub struct Delay {
    time_ms: Smoothed,
    feedback: Smoothed,
    mix: Smoothed,
    sr: f64,
    buf: [Vec<f32>; 2],
    w: usize,
}

impl Delay {
    pub fn new(time_ms: f32, feedback: f32, mix: f32) -> Delay {
        Delay {
            time_ms: Smoothed::new(time_ms.clamp(1.0, 4000.0)),
            feedback: Smoothed::new(feedback.clamp(0.0, 0.95)),
            mix: Smoothed::new(mix.clamp(0.0, 1.0)),
            sr: 48000.0,
            buf: [Vec::new(), Vec::new()],
            w: 0,
        }
    }
}

impl Device for Delay {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Delay".into(), kind: DeviceKind::Effect, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![
            ParamInfo::new(TIME, "Time", "ms", 1.0, 4000.0, 375.0),
            ParamInfo::new(FEEDBACK, "Feedback", "", 0.0, 0.95, 0.35),
            ParamInfo::new(MIX, "Mix", "", 0.0, 1.0, 1.0),
        ]
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
        let n = (MAX_S * sample_rate) as usize + 4;
        self.buf = [vec![0.0; n], vec![0.0; n]];
        self.w = 0;
        let s = (sample_rate * 0.05) as u32; // time moves over 50 ms (a tape-like glide, no clicks)
        self.time_ms.set_len(s);
        self.feedback.set_len((sample_rate * 0.005) as u32);
        self.mix.set_len((sample_rate * 0.005) as u32);
    }
    fn tail(&self) -> Tail {
        let t = self.time_ms.target() as f64 / 1000.0 * self.sr;
        let fb = self.feedback.target() as f64;
        if fb <= 1e-6 {
            return Tail::Frames(t.ceil() as u64);
        }
        // repeats until -80 dB
        let repeats = (1e-4f64).ln() / fb.ln();
        Tail::Frames((t * (repeats + 1.0)).ceil() as u64)
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let lt = c.lane(TIME);
        let lf = c.lane(FEEDBACK);
        let lm = c.lane(MIX);
        let [ol, or] = c.output;
        let [il, ir] = c.input;
        let n = self.buf[0].len();
        let mut cur = Cursor::default();
        for i in 0..c.frames {
            while let Some(e) = cur.due(c.events, i) {
                if let Event::Param { id, value, .. } = *e {
                    match id {
                        TIME => self.time_ms.set((value as f32).clamp(1.0, 4000.0)),
                        FEEDBACK => self.feedback.set((value as f32).clamp(0.0, 0.95)),
                        MIX => self.mix.set((value as f32).clamp(0.0, 1.0)),
                        _ => {}
                    }
                }
            }
            let t = match lt {
                Some(v) => {
                    self.time_ms.jump(v[i].clamp(1.0, 4000.0));
                    self.time_ms.cur
                }
                None => self.time_ms.next(),
            };
            let fb = match lf {
                Some(v) => {
                    self.feedback.jump(v[i].clamp(0.0, 0.95));
                    self.feedback.cur
                }
                None => self.feedback.next(),
            };
            let mx = match lm {
                Some(v) => {
                    self.mix.jump(v[i].clamp(0.0, 1.0));
                    self.mix.cur
                }
                None => self.mix.next(),
            };
            let d = (t as f64 / 1000.0 * self.sr).max(1.0);
            let di = d.floor() as usize;
            let fr = (d - di as f64) as f32;
            let r0 = (self.w + n - di) % n;
            let r1 = (self.w + n - di - 1) % n;
            let x = [il[i], ir[i]];
            let mut y = [0f32; 2];
            for ch in 0..2 {
                let b = &mut self.buf[ch];
                let wet = b[r0] * (1.0 - fr) + b[r1] * fr;
                let v = x[ch] + wet * fb;
                b[self.w] = if v.abs() < 1e-20 { 0.0 } else { v };
                y[ch] = x[ch] * (1.0 - mx) + wet * mx;
            }
            ol[i] = y[0];
            or[i] = y[1];
            self.w = (self.w + 1) % n;
        }
    }
    fn reset(&mut self) {
        for b in &mut self.buf {
            b.fill(0.0);
        }
    }
    fn param(&self, id: u32) -> f64 {
        match id {
            TIME => self.time_ms.target() as f64,
            FEEDBACK => self.feedback.target() as f64,
            MIX => self.mix.target() as f64,
            _ => 0.0,
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        match id {
            TIME => self.time_ms.jump((value as f32).clamp(1.0, 4000.0)),
            FEEDBACK => self.feedback.jump((value as f32).clamp(0.0, 0.95)),
            MIX => self.mix.jump((value as f32).clamp(0.0, 1.0)),
            _ => {}
        }
    }
    fn save_state(&self) -> Vec<u8> {
        save_params(b"DLAY", self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(b"DLAY", self, data)
    }
}

/// A pure delay that reports its length as latency, like a look-ahead plugin. For delay
/// compensation tests and checks.
pub struct LatencyDelay {
    frames: u32,
    buf: [Vec<f32>; 2],
    w: usize,
}

impl LatencyDelay {
    pub fn new(frames: u32) -> LatencyDelay {
        LatencyDelay { frames, buf: [vec![0.0; frames as usize + 1], vec![0.0; frames as usize + 1]], w: 0 }
    }
}

impl Device for LatencyDelay {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Latency".into(), kind: DeviceKind::Effect, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![]
    }
    fn prepare(&mut self, _sample_rate: f64, _max_block: usize) {}
    fn latency(&self) -> u32 {
        self.frames
    }
    fn tail(&self) -> Tail {
        Tail::Frames(self.frames as u64)
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let n = self.buf[0].len();
        let [ol, or] = c.output;
        for i in 0..c.frames {
            let r = (self.w + 1) % n;
            self.buf[0][self.w] = c.input[0][i];
            self.buf[1][self.w] = c.input[1][i];
            ol[i] = self.buf[0][r];
            or[i] = self.buf[1][r];
            self.w = r;
        }
    }
    fn reset(&mut self) {
        for b in &mut self.buf {
            b.fill(0.0);
        }
    }
    fn param(&self, _id: u32) -> f64 {
        0.0
    }
    fn set_param(&mut self, _id: u32, _value: f64) {}
    fn save_state(&self) -> Vec<u8> {
        self.frames.to_le_bytes().to_vec()
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let v: [u8; 4] = data.try_into().map_err(|_| "latency state is 4 bytes".to_string())?;
        if u32::from_le_bytes(v) != self.frames {
            return Err("the latency is fixed when the device is made".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Transport;

    fn run(d: &mut dyn Device, x: &[f32]) -> Vec<f32> {
        let mut l = vec![0f32; x.len()];
        let mut r = vec![0f32; x.len()];
        let t = Transport::default();
        d.process(ProcessCtx { frames: x.len(), input: [x, x], output: [&mut l, &mut r], sidechain: None, events: &[], automation: &[], transport: &t });
        l
    }

    #[test]
    fn latency_delay_shifts_by_its_latency() {
        let mut d = LatencyDelay::new(5);
        let mut x = vec![0f32; 20];
        x[2] = 1.0;
        let y = run(&mut d, &x);
        assert_eq!(y.iter().position(|v| *v == 1.0), Some(7));
    }

    #[test]
    fn delay_repeats_at_its_time() {
        let mut d = Delay::new(10.0, 0.5, 1.0);
        d.prepare(1000.0, 64); // 10 ms = 10 frames
        let mut x = vec![0f32; 40];
        x[0] = 1.0;
        let y = run(&mut d, &x);
        assert_eq!(y[10], 1.0);
        assert_eq!(y[20], 0.5);
        assert_eq!(y[30], 0.25);
        assert!(matches!(d.tail(), Tail::Frames(f) if f > 100));
    }
}
