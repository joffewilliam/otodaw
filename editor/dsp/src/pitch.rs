//! Pitch shift in real time with Signalsmith Stretch (MIT, the engine's vendored copy, wrapped
//! in `pitch_wrapper.cpp`). `semitones` shifts the pitch, `formant` moves the vowel colour
//! separately (with `formant_comp` 1 the shifted pitch is kept while the formants move), `mix`
//! blends with the dry signal. `formant_base` is the rough pitch the formant envelope is smoothed
//! over (default 150 Hz). 0 leaves it to the stretcher's own guess, which on a test vowel moved a
//! 1 kHz formant by under a semitone when 5 were asked (tests/regression.rs).
//!
//! The stretcher works on fixed 32-frame chunks; the device collects input into a chunk and plays
//! the chunk before it, so the output does not depend on how the engine splits blocks. The
//! latency is the stretcher's own plus 32 frames. It is the same at every setting (also at 0
//! semitones), so changing the pitch never changes the latency.

use crate::common::{Bank, Core, Fx, PDef, Ring, Rng};
use engine::device::{ProcessCtx, Tail};
use std::os::raw::{c_float, c_int};

#[repr(C)]
struct RawPitch {
    _p: [u8; 0],
}

extern "C" {
    fn dsp_pitch_new(sample_rate: c_float) -> *mut RawPitch;
    fn dsp_pitch_free(h: *mut RawPitch);
    fn dsp_pitch_reset(h: *mut RawPitch);
    fn dsp_pitch_set_semitones(h: *mut RawPitch, semitones: c_float);
    fn dsp_pitch_set_formant(h: *mut RawPitch, semitones: c_float, compensate: c_int);
    fn dsp_pitch_set_formant_base(h: *mut RawPitch, base_hz: c_float, sample_rate: c_float);
    fn dsp_pitch_input_latency(h: *mut RawPitch) -> c_int;
    fn dsp_pitch_output_latency(h: *mut RawPitch) -> c_int;
    fn dsp_pitch_process(h: *mut RawPitch, inp: *const *const f32, out: *const *mut f32, frames: c_int);
}

struct Handle(*mut RawPitch);

// The handle is used from one thread at a time (the engine moves a device between threads, never
// shares it).
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { dsp_pitch_free(self.0) }
    }
}

pub const SEMITONES: usize = 0;
pub const FORMANT: usize = 1;
pub const FORMANT_COMP: usize = 2;
pub const MIX: usize = 3;
pub const FORMANT_BASE: usize = 4;

static DEFS: [PDef; 5] = [
    PDef::new("semitones", "st", -24.0, 24.0, 0.0).smooth(30.0),
    PDef::new("formant", "st", -12.0, 12.0, 0.0).smooth(30.0),
    PDef::new("formant_comp", "", 0.0, 1.0, 0.0).stepped(2),
    PDef::new("mix", "frac", 0.0, 1.0, 1.0),
    PDef::new("formant_base", "Hz", 0.0, 1000.0, 150.0),
];

const CHUNK: usize = 32;

pub struct PitchCore {
    h: Option<Handle>,
    lat: usize,
    fill: usize,
    inb: [[f32; CHUNK]; 2],
    outb: [[f32; CHUNK]; 2],
    dry: [Ring; 2],
    sr: f64,
}

impl Core for PitchCore {
    const NAME: &'static str = "Pitch Shift";
    const TAG: [u8; 4] = *b"DPIT";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        PitchCore { h: None, lat: 0, fill: 0, inb: [[0.0; CHUNK]; 2], outb: [[0.0; CHUNK]; 2], dry: [Ring::new(8), Ring::new(8)], sr: 48000.0 }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        let h = unsafe { dsp_pitch_new(sr as f32) };
        assert!(!h.is_null(), "could not create the pitch shifter");
        let h = Handle(h);
        self.lat = unsafe { dsp_pitch_input_latency(h.0) + dsp_pitch_output_latency(h.0) } as usize + CHUNK;
        self.dry = [Ring::new(self.lat + 8), Ring::new(self.lat + 8)];
        self.h = Some(h);
        // warm up so the stretcher's scratch buffers have reached their size before the audio
        // thread uses it, then reset it
        let mut rng = Rng::new(7);
        let mut a = [0f32; CHUNK];
        let mut b = [0f32; CHUNK];
        let h = self.h.as_ref().unwrap().0;
        for _ in 0..(sr as usize / CHUNK) {
            for v in a.iter_mut() {
                *v = rng.next_f32() * 0.1;
            }
            let inp = [a.as_ptr(), a.as_ptr()];
            let out = [b.as_mut_ptr(), b.as_mut_ptr()];
            unsafe { dsp_pitch_process(h, inp.as_ptr(), out.as_ptr(), CHUNK as c_int) };
        }
        unsafe { dsp_pitch_reset(h) };
    }
    fn latency(&self, _bank: &Bank) -> u32 {
        self.lat as u32
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames(self.lat as u64 + (0.1 * self.sr) as u64)
    }
    fn reset(&mut self) {
        if let Some(h) = &self.h {
            unsafe { dsp_pitch_reset(h.0) };
        }
        self.fill = 0;
        self.inb = [[0.0; CHUNK]; 2];
        self.outb = [[0.0; CHUNK]; 2];
        self.dry[0].clear();
        self.dry[1].clear();
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let Some(h) = self.h.as_ref().map(|h| h.0) else { return };
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            bank.clean();
            let (xl, xr) = (il[i], ir[i]);
            self.dry[0].push(xl);
            self.dry[1].push(xr);
            self.inb[0][self.fill] = xl;
            self.inb[1][self.fill] = xr;
            let (wl, wr) = (self.outb[0][self.fill], self.outb[1][self.fill]);
            let (dl, dr) = (self.dry[0].tap(self.lat), self.dry[1].tap(self.lat));
            let m = bank.get(MIX);
            ol[i] = dl + (wl - dl) * m;
            or[i] = dr + (wr - dr) * m;
            self.fill += 1;
            if self.fill == CHUNK {
                self.fill = 0;
                unsafe {
                    dsp_pitch_set_semitones(h, bank.get(SEMITONES));
                    dsp_pitch_set_formant(h, bank.get(FORMANT), bank.get(FORMANT_COMP) as c_int);
                    dsp_pitch_set_formant_base(h, bank.get(FORMANT_BASE), self.sr as f32);
                    let inp = [self.inb[0].as_ptr(), self.inb[1].as_ptr()];
                    let out = [self.outb[0].as_mut_ptr(), self.outb[1].as_mut_ptr()];
                    dsp_pitch_process(h, inp.as_ptr(), out.as_ptr(), CHUNK as c_int);
                }
            }
        }
    }
}

pub type PitchShiftFx = Fx<PitchCore>;
