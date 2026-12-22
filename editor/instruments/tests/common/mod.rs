//! Shared test helpers: driving a device, test signals, spectra, and the sample library path.
#![allow(dead_code)]

pub mod measure;

use engine::{Device, Event, ProcessCtx, Transport};
use instruments::SampleBuf;
use std::path::PathBuf;
use std::sync::Arc;

pub fn transport(sr: f64, bpm: f64) -> Transport {
    Transport { playing: true, frame: 0, sample_rate: sr, bpm, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() }
}

/// A timed event list for `render`: (frame, event with offset 0).
pub struct Script(pub Vec<(usize, Event)>);

impl Script {
    pub fn new() -> Script {
        Script(vec![])
    }
    pub fn on(mut self, frame: usize, key: u8, vel: f32, id: u32) -> Script {
        self.0.push((frame, Event::NoteOn { offset: 0, key, velocity: vel, channel: 0, id }));
        self
    }
    pub fn off(mut self, frame: usize, key: u8, id: u32) -> Script {
        self.0.push((frame, Event::NoteOff { offset: 0, key, channel: 0, id, velocity: 0.0 }));
        self
    }
    pub fn param(mut self, frame: usize, id: u32, value: f64) -> Script {
        self.0.push((frame, Event::Param { offset: 0, id, value }));
        self
    }
    /// Any event at `frame` (its offset is set by `render`).
    pub fn event(mut self, frame: usize, e: Event) -> Script {
        self.0.push((frame, e));
        self
    }
    pub fn on_ch(mut self, frame: usize, key: u8, vel: f32, id: u32, channel: u8) -> Script {
        self.0.push((frame, Event::NoteOn { offset: 0, key, velocity: vel, channel, id }));
        self
    }
    pub fn off_ch(mut self, frame: usize, key: u8, id: u32, channel: u8) -> Script {
        self.0.push((frame, Event::NoteOff { offset: 0, key, channel, id, velocity: 0.0 }));
        self
    }
    pub fn bend(self, frame: usize, channel: u8, value: f32) -> Script {
        self.event(frame, Event::PitchBend { offset: 0, channel, value })
    }
    pub fn cc(self, frame: usize, channel: u8, cc: u8, value: f32) -> Script {
        self.event(frame, Event::Cc { offset: 0, channel, cc, value })
    }
    pub fn expr(self, frame: usize, key: u8, id: u32, kind: engine::Expression, value: f32) -> Script {
        self.event(frame, Event::NoteExpression { offset: 0, key, channel: 0, id, kind, value })
    }
}

fn with_offset(e: Event, off: u32) -> Event {
    e.at(off)
}

/// Render `frames` of a device (prepared here) at `sr`, in blocks of `block`.
pub fn render(d: &mut dyn Device, sr: f64, block: usize, frames: usize, script: &Script) -> [Vec<f32>; 2] {
    d.prepare(sr, block);
    let mut ev = script.0.clone();
    ev.sort_by_key(|(f, e)| (*f, rank(e)));
    let t = transport(sr, 120.0);
    let mut l = vec![0f32; frames];
    let mut r = vec![0f32; frames];
    let z = vec![0f32; block];
    let mut done = 0;
    let mut k = 0;
    while done < frames {
        let n = block.min(frames - done);
        let mut evs = vec![];
        while k < ev.len() && ev[k].0 < done + n {
            evs.push(with_offset(ev[k].1, (ev[k].0.max(done) - done) as u32));
            k += 1;
        }
        let (a, b) = (&mut l[done..done + n], &mut r[done..done + n]);
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [a, b], sidechain: None, events: &evs, automation: &[], transport: &t });
        done += n;
    }
    [l, r]
}

fn rank(e: &Event) -> u8 {
    e.rank()
}

/// A band-limited saw sample (additive, harmonics under 0.45 of the rate).
pub fn saw_sample(sr: f64, hz: f64, secs: f64) -> Arc<SampleBuf> {
    let n = (sr * secs) as usize;
    let hmax = ((0.45 * sr) / hz) as usize;
    let x: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / sr;
            let mut s = 0.0;
            for h in 1..=hmax {
                s += (2.0 * std::f64::consts::PI * hz * h as f64 * t).sin() / h as f64;
            }
            (s * 0.5) as f32
        })
        .collect();
    Arc::new(SampleBuf::mono(x, sr))
}

pub fn sine_sample(sr: f64, hz: f64, secs: f64) -> Arc<SampleBuf> {
    let n = (sr * secs) as usize;
    Arc::new(SampleBuf::mono((0..n).map(|i| (2.0 * std::f64::consts::PI * hz * i as f64 / sr).sin() as f32 * 0.5).collect(), sr))
}

/// Frequency of the strongest peak near `guess` by parabolic interpolation of a Hann-windowed
/// DFT evaluated on a fine grid around the guess (golden-section refinement).
pub fn measure_freq(x: &[f32], sr: f64, guess: f64) -> f64 {
    let n = x.len();
    let w: Vec<f64> = (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()).collect();
    let mag = |f: f64| -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        let dw = 2.0 * std::f64::consts::PI * f / sr;
        let (c, s) = (dw.cos(), dw.sin());
        let (mut cr, mut ci) = (1.0f64, 0.0f64);
        for i in 0..n {
            let v = x[i] as f64 * w[i];
            re += v * cr;
            im -= v * ci;
            let t = cr * c - ci * s;
            ci = cr * s + ci * c;
            cr = t;
        }
        re * re + im * im
    };
    // coarse scan within ±3% then golden section
    let (mut best, mut bm) = (guess, 0.0);
    for k in -60..=60 {
        let f = guess * (1.0 + k as f64 * 0.0005);
        let m = mag(f);
        if m > bm {
            bm = m;
            best = f;
        }
    }
    let (mut a, mut b) = (best * 0.9995, best * 1.0005);
    let gr = 0.618_033_988_75;
    for _ in 0..60 {
        let c = b - gr * (b - a);
        let d = a + gr * (b - a);
        if mag(c) > mag(d) {
            b = d;
        } else {
            a = c;
        }
    }
    0.5 * (a + b)
}

pub fn cents(f: f64, want: f64) -> f64 {
    1200.0 * (f / want).log2()
}

/// Power spectrum (Blackman-Harris window), `n` a power of two; returns |X|^2 for bins 0..n/2.
pub fn spectrum(x: &[f32], n: usize) -> Vec<f64> {
    assert!(n.is_power_of_two() && x.len() >= n);
    let mut re: Vec<f64> = (0..n)
        .map(|i| {
            let t = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
            let w = 0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos();
            x[i] as f64 * w
        })
        .collect();
    let mut im = vec![0f64; n];
    fft(&mut re, &mut im);
    (0..=n / 2).map(|k| re[k] * re[k] + im[k] * im[k]).collect()
}

pub fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f64::consts::PI / len as f64;
        for s in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (c, si) = ((ang * k as f64).cos(), (ang * k as f64).sin());
                let (ar, ai) = (re[s + k + len / 2], im[s + k + len / 2]);
                let (tr, ti) = (ar * c - ai * si, ar * si + ai * c);
                re[s + k + len / 2] = re[s + k] - tr;
                im[s + k + len / 2] = im[s + k] - ti;
                re[s + k] += tr;
                im[s + k] += ti;
            }
        }
        len <<= 1;
    }
}

#[path = "../../../test_support/tools.rs"]
mod tools;

/// The sample libraries, or None (with the reason printed) on a PC without them.
pub fn libs() -> Option<PathBuf> {
    let libs = tools::tools_dir().join("libs");
    if libs.join("edmprod").is_dir() {
        return Some(libs);
    }
    tools::skip(&format!("needs the sample libraries in {} (set MUSIC_TOOLS_DIR)", libs.display()));
    None
}

pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0f32, |m, v| m.max(v.abs()))
}

pub fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / x.len().max(1) as f64).sqrt() as f32
}

/// Largest frame-to-frame step, the usual click measure.
pub fn max_step(x: &[f32]) -> f32 {
    x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

pub fn write_wav(path: &std::path::Path, sr: u32, l: &[f32], r: &[f32]) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    let spec = hound::WavSpec { channels: 2, sample_rate: sr, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for (a, b) in l.iter().zip(r) {
        w.write_sample(*a).unwrap();
        w.write_sample(*b).unwrap();
    }
    w.finalize().unwrap();
}
