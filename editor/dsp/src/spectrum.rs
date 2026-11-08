//! Spectrum analyser: a display and nothing else. The output is the input, frame for frame. The
//! effect reads the mono sum of both channels, windows the latest 2048 frames with a Hann window,
//! takes the FFT every 512 frames, and publishes the level of 64 bands from 20 Hz to 20 kHz (equal
//! steps on a log scale) in dB re full scale (a sine of amplitude 1 reads 0 dB), through the
//! device's `tap` (a row of atomics the editor reads, as it reads the meters). A band narrower than
//! one FFT bin reads the interpolated bin; a wider one reads its loudest bin. A rise shows at once;
//! a fall takes `fall` ms for 60 dB. `floor` is the lowest level shown.
//!
//! The tap has 64 band values (the bits of an f32 in dB) and, after them, a count that grows with
//! every update, so a reader can tell a live signal from a stopped one.
//!
//! FFT: the `rustfft` crate (MIT or Apache-2.0).

use crate::common::{Bank, Core, Fx, PDef};
use engine::device::{ProcessCtx, Tail};
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

pub const FLOOR: usize = 0;
pub const FALL: usize = 1;

static DEFS: [PDef; 2] = [PDef::new("floor", "dB", -120.0, -30.0, -90.0).smooth(0.0), PDef::new("fall", "ms", 50.0, 3000.0, 400.0).log()];

pub const BANDS: usize = 64;
pub const F_LOW: f64 = 20.0;
pub const F_HIGH: f64 = 20000.0;
const N: usize = 2048;
const HOP: usize = 512;

/// The edges of band `b` (0..=64) in Hz.
pub fn band_edge(b: usize) -> f64 {
    F_LOW * (F_HIGH / F_LOW).powf(b as f64 / BANDS as f64)
}

pub struct SpectrumCore {
    sr: f64,
    fft: Option<Arc<dyn Fft<f32>>>,
    scratch: Vec<Complex32>,
    buf: Vec<Complex32>,
    window: Vec<f32>,
    /// The latest `N` mono frames, written at `w`.
    ring: Vec<f32>,
    w: usize,
    since: usize,
    shown: [f32; BANDS],
    tap: Arc<[AtomicU32]>,
    updates: u32,
}

fn new_tap() -> Arc<[AtomicU32]> {
    let v: Vec<AtomicU32> = (0..BANDS + 1).map(|i| AtomicU32::new(if i < BANDS { (-120.0f32).to_bits() } else { 0 })).collect();
    Arc::from(v.into_boxed_slice())
}

impl SpectrumCore {
    fn publish(&mut self, floor: f32) {
        for (k, &v) in self.shown.iter().enumerate() {
            self.tap[k].store(v.max(floor).to_bits(), Ordering::Relaxed);
        }
        self.updates = self.updates.wrapping_add(1);
        self.tap[BANDS].store(self.updates, Ordering::Relaxed);
    }

    /// Analyse the latest `N` frames and move the shown levels.
    fn analyse(&mut self, floor: f32, fall_ms: f32) {
        let Some(fft) = self.fft.clone() else { return };
        for i in 0..N {
            let v = self.ring[(self.w + i) % N] * self.window[i];
            self.buf[i] = Complex32::new(v, 0.0);
        }
        fft.process_with_scratch(&mut self.buf, &mut self.scratch);
        let df = self.sr / N as f64;
        // a sine of amplitude A reads A * N / 4 in its bin under a Hann window
        let norm = 4.0 / N as f32;
        let mag = |k: usize| -> f32 {
            let b = self.buf[k.min(N / 2)];
            (b.re * b.re + b.im * b.im).sqrt() * norm
        };
        let drop = 60.0 * (HOP as f64 / self.sr * 1000.0 / fall_ms.max(1.0) as f64) as f32;
        for b in 0..BANDS {
            let (k0, k1) = (band_edge(b) / df, band_edge(b + 1) / df);
            let m = if k1 - k0 < 1.0 {
                let kc = 0.5 * (k0 + k1);
                let i = kc.floor() as usize;
                let f = (kc - i as f64) as f32;
                mag(i) * (1.0 - f) + mag(i + 1) * f
            } else {
                let (a, z) = (k0.ceil() as usize, (k1.floor() as usize).min(N / 2));
                (a..=z.max(a)).map(mag).fold(0f32, f32::max)
            };
            let db = (20.0 * m.max(1e-9).log10()).max(floor);
            let fell = self.shown[b] - drop;
            self.shown[b] = if db > fell { db } else { fell.max(floor) };
        }
        self.publish(floor);
    }
}

impl Core for SpectrumCore {
    const NAME: &'static str = "Spectrum";
    const TAG: [u8; 4] = *b"DSPC";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        SpectrumCore {
            sr: 48000.0,
            fft: None,
            scratch: vec![],
            buf: vec![],
            window: vec![],
            ring: vec![0.0; N],
            w: 0,
            since: 0,
            shown: [-120.0; BANDS],
            tap: new_tap(),
            updates: 0,
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        let fft = FftPlanner::<f32>::new().plan_fft_forward(N);
        self.scratch = vec![Complex32::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        self.buf = vec![Complex32::new(0.0, 0.0); N];
        self.fft = Some(fft);
        self.window = (0..N).map(|i| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / N as f64).cos() as f32).collect();
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::None
    }
    fn reset(&mut self) {
        self.ring.iter_mut().for_each(|v| *v = 0.0);
        self.w = 0;
        self.since = 0;
        self.shown = [-120.0; BANDS];
        for k in 0..BANDS {
            self.tap[k].store((-120.0f32).to_bits(), Ordering::Relaxed);
        }
    }
    fn tap(&self) -> Option<Arc<[AtomicU32]>> {
        Some(self.tap.clone())
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                bank.clean();
            }
            ol[i] = il[i];
            or[i] = ir[i];
            self.ring[self.w] = 0.5 * (il[i] + ir[i]);
            self.w = (self.w + 1) % N;
            self.since += 1;
            if self.since == HOP {
                self.since = 0;
                self.analyse(bank.get(FLOOR), bank.get(FALL));
            }
        }
    }
}

pub type SpectrumFx = Fx<SpectrumCore>;
