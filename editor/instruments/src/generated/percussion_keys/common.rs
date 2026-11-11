//! Shared parts of the generated percussion and keys: the `Device` wrapper every model sits in,
//! the bank of decaying modes, and small filters.

use crate::params::{Params, CONTROL};
use crate::util::Cursor;
use engine::{cc, Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};

/// One instrument model. `Generated` drives it: events in order, a control step every
/// `CONTROL` frames of the device's own frame count (so the output doesn't depend on how the
/// engine splits blocks), and audio in runs of at most `CONTROL` frames.
pub trait Model: Send {
    const NAME: &'static str;
    /// Marks the saved state.
    const TAG: [u8; 4];
    /// Seconds the sound can last after the last note ends.
    const TAIL: f64;
    fn define(p: &mut Params);
    /// Off the audio thread: size everything for this rate.
    fn prepare(&mut self, sr: f32, p: &Params);
    /// Silence at once, keep parameters.
    fn reset(&mut self);
    fn note_on(&mut self, key: u8, velocity: f32, channel: u8, id: u32, p: &Params);
    fn note_off(&mut self, id: u32, p: &Params);
    /// Release every held note (as if every key and the pedal were let go).
    fn all_notes_off(&mut self, p: &Params);
    fn sustain(&mut self, _down: bool, _p: &Params) {}
    /// The pitch offset of each channel's notes in semitones (pitch bend and a note clip's bend)
    /// changed. A model that doesn't take it ignores pitch bend.
    fn bend(&mut self, _semis: &[f32; 16], _p: &Params) {}
    /// Every `CONTROL` frames, before the audio of those frames.
    fn control(&mut self, p: &Params);
    /// Write `l.len()` frames (at most `CONTROL`); the buffers hold silence on entry.
    fn render(&mut self, l: &mut [f32], r: &mut [f32], p: &Params);
}

/// A model as an `engine::Device`.
pub struct Generated<M: Model> {
    pub model: M,
    params: Params,
    frame: u64,
    sr: f64,
    /// Id of `Bend range`, the last parameter of every model.
    bend_range: u32,
    /// By channel: pitch bend (-1..1), a note clip's bend (semitones), and the offset in
    /// semitones the model has now, which glides to what those two ask for.
    bend: [f32; 16],
    clip_bend: [f32; 16],
    semis: [f32; 16],
    glide: f32,
}

impl<M: Model> Generated<M> {
    pub fn wrap(model: M) -> Generated<M> {
        let mut params = Params::new();
        M::define(&mut params);
        let bend_range = params.add("Bend range", "st", 0.0, 24.0, 2.0);
        let mut g = Generated { model, params, frame: 0, sr: 48000.0, bend_range, bend: [0.0; 16], clip_bend: [0.0; 16], semis: [0.0; 16], glide: 1.0 };
        g.prepare(48000.0, 1024);
        g
    }

    /// Id of the parameter called `name`.
    pub fn id(&self, name: &str) -> Option<u32> {
        self.params.id_of(name)
    }

    /// Set the parameter called `name`; false when there is none.
    pub fn set(&mut self, name: &str, value: f64) -> bool {
        match self.params.id_of(name) {
            Some(id) => {
                self.set_param(id, value);
                true
            }
            None => false,
        }
    }

    /// The offset channel `c` is asked to have.
    fn bend_target(&self, c: usize) -> f32 {
        self.bend[c] * self.params.cur(self.bend_range) + self.clip_bend[c]
    }

    /// A control step of the bends: each channel's offset glides to its target (`expr::SMOOTH_MS`,
    /// as on the synth and the sampler), and the model hears of a change.
    fn bend_step(&mut self) {
        let mut changed = false;
        for c in 0..16 {
            let d = self.bend_target(c) - self.semis[c];
            if d != 0.0 {
                self.semis[c] += if d.abs() > 1e-3 { d * self.glide } else { d };
                changed = true;
            }
        }
        if changed {
            self.model.bend(&self.semis, &self.params);
        }
    }

    /// Controllers back to rest.
    fn bend_reset(&mut self) {
        self.bend = [0.0; 16];
        self.clip_bend = [0.0; 16];
        self.semis = [0.0; 16];
        self.model.bend(&self.semis, &self.params);
    }

    fn event(&mut self, e: &Event) {
        match *e {
            Event::NoteOn { key, velocity, channel, id, .. } => {
                if velocity > 0.0 {
                    // a note starts at the pitch its channel's bend asks for, without the glide
                    let c = channel as usize & 15;
                    let t = self.bend_target(c);
                    if self.semis[c] != t {
                        self.semis[c] = t;
                        self.model.bend(&self.semis, &self.params);
                    }
                    self.model.note_on(key & 127, velocity.clamp(0.0, 1.0), c as u8, id, &self.params)
                } else {
                    self.model.note_off(id, &self.params)
                }
            }
            Event::NoteOff { id, .. } => self.model.note_off(id, &self.params),
            Event::AllNotesOff { .. } => self.model.all_notes_off(&self.params),
            Event::Param { id, value, .. } => self.params.set_smooth(id, value),
            Event::PitchBend { channel, value, .. } => self.bend[channel as usize & 15] = value,
            Event::ClipBend { channel, semis, .. } => self.clip_bend[channel as usize & 15] = semis,
            Event::Cc { cc: c, value, .. } => match c {
                cc::SUSTAIN => self.model.sustain(value >= 0.5, &self.params),
                cc::ALL_NOTES_OFF => self.model.all_notes_off(&self.params),
                cc::ALL_SOUND_OFF => self.model.reset(),
                _ => {}
            },
            _ => {}
        }
    }
}

impl<M: Model> Device for Generated<M> {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: M::NAME.to_string(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        self.params.infos()
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
        self.frame = 0;
        self.params.prepare(sample_rate);
        self.params.settle();
        self.glide = 1.0 - (-(CONTROL as f64) / (sample_rate * crate::expr::SMOOTH_MS / 1000.0)).exp() as f32;
        self.model.prepare(sample_rate as f32, &self.params);
        self.model.reset();
        self.bend_reset();
        self.model.control(&self.params);
    }
    fn tail(&self) -> Tail {
        Tail::Frames((M::TAIL * self.sr) as u64)
    }
    fn process(&mut self, ctx: ProcessCtx<'_>) {
        let [out_l, out_r] = ctx.output;
        let n = ctx.frames;
        let mut cur = Cursor::default();
        let mut i = 0;
        while i < n {
            // the control step first: a note that starts on this frame is struck with the values
            // the lanes have here (a stroke reads the mallet, the place and the tuning once)
            let phase = (self.frame % CONTROL as u64) as usize;
            if phase == 0 {
                self.params.control(ctx.automation, i);
                self.bend_step();
                self.model.control(&self.params);
            }
            while let Some(e) = cur.due(ctx.events, i) {
                self.event(e);
            }
            let run = (CONTROL - phase).min(cur.next_offset(ctx.events, n) - i).max(1).min(n - i);
            let (l, r) = (&mut out_l[i..i + run], &mut out_r[i..i + run]);
            l.fill(0.0);
            r.fill(0.0);
            self.model.render(l, r, &self.params);
            i += run;
            self.frame += run as u64;
        }
        // events at the very end of the block (offset == frames) still count
        while let Some(e) = cur.due(ctx.events, n) {
            self.event(e);
        }
    }
    fn reset(&mut self) {
        self.params.settle();
        self.model.reset();
        self.bend_reset();
        self.model.control(&self.params);
    }
    fn param(&self, id: u32) -> f64 {
        self.params.get(id)
    }
    fn set_param(&mut self, id: u32, value: f64) {
        self.params.set(id, value);
        self.model.control(&self.params);
    }
    fn save_state(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.params.save(&M::TAG, &mut out);
        out
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        self.params.load(&M::TAG, data)?;
        self.model.control(&self.params);
        Ok(())
    }
}

/// ln(1000): a level falls 60 dB in `t60` seconds at `exp(-LN1000 / (t60 * rate))` a frame.
pub const LN1000: f32 = 6.907_755;

/// Gain a frame for a 60 dB fall in `t60` seconds.
#[inline]
pub fn decay_per_frame(t60: f32, sr: f32) -> f32 {
    (-LN1000 / (t60.max(1e-4) * sr)).exp()
}

/// A bank of decaying sine modes, each a rotating pair of numbers (one multiply-rotate a frame).
/// `strike` adds energy to a mode: its output starts at zero and swings up as a sine, so a new
/// strike on a ringing mode adds to the motion the way a real second blow does, without a click.
#[derive(Clone)]
pub struct Bank<const N: usize> {
    pub re: [f32; N],
    pub im: [f32; N],
    cr: [f32; N],
    ci: [f32; N],
}

impl<const N: usize> Default for Bank<N> {
    fn default() -> Self {
        Bank { re: [0.0; N], im: [0.0; N], cr: [0.0; N], ci: [0.0; N] }
    }
}

impl<const N: usize> Bank<N> {
    /// Frequency and 60 dB decay time of mode `k`. A mode at or above 0.45 of the rate is
    /// parked at zero frequency; give it no energy.
    #[inline]
    pub fn tune(&mut self, k: usize, hz: f32, t60: f32, sr: f32) {
        let r = decay_per_frame(t60, sr);
        let w = if hz < 0.45 * sr { std::f32::consts::TAU * hz / sr } else { 0.0 };
        self.cr[k] = r * w.cos();
        self.ci[k] = r * w.sin();
    }
    #[inline]
    pub fn strike(&mut self, k: usize, amp: f32) {
        self.re[k] += amp;
    }
    /// Advance one frame; the sum of the modes.
    #[inline]
    pub fn tick(&mut self) -> f32 {
        let mut s = 0.0;
        for k in 0..N {
            let (a, b) = (self.re[k], self.im[k]);
            self.re[k] = a * self.cr[k] - b * self.ci[k];
            self.im[k] = a * self.ci[k] + b * self.cr[k];
            s += self.im[k];
        }
        s
    }
    /// The largest mode amplitude now; also turns modes that have died away into exact zeros
    /// (so they never become denormal numbers).
    pub fn settle(&mut self) -> f32 {
        let mut top = 0f32;
        for k in 0..N {
            let a = self.re[k].abs() + self.im[k].abs();
            if a < 1e-9 {
                self.re[k] = 0.0;
                self.im[k] = 0.0;
            } else {
                top = top.max(a);
            }
        }
        top
    }
    pub fn clear(&mut self) {
        self.re = [0.0; N];
        self.im = [0.0; N];
    }
}

/// A two-pole filter (state variable, trapezoidal): low, band and high outputs.
#[derive(Clone, Copy, Default)]
pub struct Svf {
    g: f32,
    k: f32,
    a1: f32,
    a2: f32,
    a3: f32,
    s1: f32,
    s2: f32,
}

impl Svf {
    pub fn set(&mut self, hz: f32, q: f32, sr: f32) {
        self.g = (std::f32::consts::PI * (hz / sr).min(0.49)).tan();
        self.k = 1.0 / q.max(0.05);
        self.a1 = 1.0 / (1.0 + self.g * (self.g + self.k));
        self.a2 = self.g * self.a1;
        self.a3 = self.g * self.a2;
    }
    /// (low, band, high)
    #[inline]
    pub fn tick(&mut self, x: f32) -> (f32, f32, f32) {
        let v3 = x - self.s2;
        let v1 = self.a1 * self.s1 + self.a2 * v3;
        let v2 = self.s2 + self.a2 * self.s1 + self.a3 * v3;
        self.s1 = 2.0 * v1 - self.s1;
        self.s2 = 2.0 * v2 - self.s2;
        (v2, v1, x - self.k * v1 - v2)
    }
    pub fn clear(&mut self) {
        self.s1 = 0.0;
        self.s2 = 0.0;
    }
}

/// One-pole low-pass coefficient for a corner at `hz`.
#[inline]
pub fn one_pole(hz: f32, sr: f32) -> f32 {
    1.0 - (-std::f32::consts::TAU * (hz / sr).min(0.49)).exp()
}

/// Piecewise-linear lookup in a table of (x, y) sorted by x; ends hold their value.
pub fn lerp_table(table: &[(f32, f32)], x: f32) -> f32 {
    if x <= table[0].0 {
        return table[0].1;
    }
    for w in table.windows(2) {
        if x <= w[1].0 {
            let t = (x - w[0].0) / (w[1].0 - w[0].0);
            return w[0].1 + t * (w[1].1 - w[0].1);
        }
    }
    table[table.len() - 1].1
}

#[inline]
pub fn db(x: f32) -> f32 {
    10f32.powf(x / 20.0)
}
