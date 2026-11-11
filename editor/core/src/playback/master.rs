//! The song's master stage, live: `songrender::master`'s bus clipper and true-peak limiter run
//! as a stream, frame by frame, as an engine device on the master node. Fed the same mix from the
//! same first frame with the same gain and ceiling, it gives the offline master's numbers
//! (`master_stage`), only later by `LATENCY` frames.
//!
//! Offline, the master works on the whole mix at once: zero-phase polyphase filters for the 8x
//! clipper (`ClipFilter`) and the oversampled peaks, a release follower with a hold in 16-frame
//! blocks from the start (`Follower`), then a
//! centred minimum and a centred mean of 145 frames each (1.5 ms each side) that reflect at the
//! ends. Every one of those looks ahead a bounded number of frames, so the stream holds the
//! input back by that much (`LATENCY`) and runs the same sums in the same order. The start
//! reflects as offline does (the frames it reflects are in hand by then). A play from the song's
//! start begins with a lead-in while the latency of the effects ahead fills; offline that lead-in
//! is cut before the master, so the stream starts again at frame 0 whatever the lead-in held (the
//! pitch shifter's window puts a little sound there; tests/live_engine_fx.rs). The only
//! difference is at the end of an offline render, which the live master never reaches.
//!
//! The gain that brings the song to its loudness target comes from an offline render
//! (`songrender::render_song`), since live it can't be found by trying gains on the whole song.

use engine::device::{Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx};
use engine::loudness::{limit_master_gain, MASTER_GAIN_MAX_DB, MASTER_GAIN_MIN_DB};
use songrender::master::{Follower, BUS_CLIP_DB, FOLLOW_BLOCK};
use songrender::resample::{ClipFilter, Poly};

pub const GAIN: u32 = 0;
pub const CEILING: u32 = 1;

const SR: f64 = 48000.0;
/// The limiter's look-ahead, as `tp_limit` has it.
const LOOKAHEAD_MS: f64 = 1.5;
const BLK: usize = FOLLOW_BLOCK;
/// `l` of `tp_limit`: the half width of its minimum and mean filters.
const HALF: usize = (SR * LOOKAHEAD_MS / 1000.0) as usize;

/// The clipper's oversampling and the frames each of its two filters reaches each side.
const OS: usize = ClipFilter::OS;
const CLIP_HALF: usize = ClipFilter::HALF;

/// Frames from input to output: the clipper's two filters (88), the oversampled peak filter (11),
/// a follower block (15), the minimum and the mean (72 each).
pub const LATENCY: usize = 2 * CLIP_HALF + 170;

const RING: usize = 1024;
const MASK: usize = RING - 1;
/// The clipper's input ring (it holds one window of the way up: 89 frames).
const XRING: usize = 128;
/// The clipper's oversampled ring (it holds one window of the way down: 705 frames).
const URING: usize = 1024;
const _: () = assert!(XRING > 2 * CLIP_HALF && URING > 2 * CLIP_HALF * OS && LATENCY < RING);

/// A gain or ceiling change glides over 50 ms.
const GAIN_GLIDE: u32 = 2400;

pub fn db2a(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// One channel's clipper: x (gained input) -> u (8x, clipped) -> y (back at 1x). `x` and `u`
/// hold every value twice, a ring length apart, so the frames a filter reads are one slice.
struct ClipChan {
    x: Box<[f64; 2 * XRING]>,
    u: Box<[f64; 2 * URING]>,
    y: Box<[f32; RING]>,
}

impl ClipChan {
    fn new() -> ClipChan {
        ClipChan { x: Box::new([0.0; 2 * XRING]), u: Box::new([0.0; 2 * URING]), y: Box::new([0.0; RING]) }
    }
}

pub struct LiveMaster {
    clip: ClipFilter,
    up: Poly,
    gain_db: f64,
    /// The gain as `master_stage` applies it (an f32 factor), and its glide.
    gf: f32,
    gf_from: f32,
    gf_to: f32,
    glide: u32,
    /// Some input since it was made or reset wasn't silence. Until then a gain change jumps:
    /// nothing is heard yet, and the stream stays as `master_stage` would start it.
    heard: bool,
    /// Every frame played since it was made or reset was before the song's first frame: the
    /// lead-in the engine plays while the latency of the effects ahead of it fills. Offline that
    /// lead-in is cut before the master runs, so the stream starts again at frame 0 even when
    /// the lead-in had sound (an effect that looks ahead, such as the pitch shifter, puts a
    /// little of its window there).
    lead_in: bool,
    /// The ceiling asked for, and the one in use now (they differ while it glides).
    ceiling_db: f64,
    ceiling_now: f64,
    ceiling_from: f64,
    ceiling_glide: u32,
    thr: f64,
    c: f64,
    ch: [ClipChan; 2],
    /// Frames of input taken (x indices 0..n).
    n: usize,
    /// Next u index to work out, next y index, next ov/req index.
    nu: usize,
    ny: usize,
    nr: usize,
    req: Box<[f64; RING]>,
    /// The follower, and g (one value per frame).
    follow: Follower,
    ng: usize,
    g: Box<[f64; RING]>,
    /// The centred minimum of g, and the running sum of the centred mean.
    nm: usize,
    gm: Box<[f64; RING]>,
    nmean: usize,
    sum: f64,
    gg: Box<[f64; RING]>,
}

impl LiveMaster {
    /// `gain_db` before the clipper, and the limiter's ceiling (the clipper sits 0.5 dB over it).
    /// `master_stage` starts at -1.25 dBTP.
    pub fn new(gain_db: f64, ceiling_db: f64) -> LiveMaster {
        let up = Poly::new(4, 1, 1 << 16);
        let gain_db = limit_master_gain(gain_db);
        let gf = db2a(gain_db) as f32;
        let mut m = LiveMaster {
            clip: ClipFilter::new(),
            up,
            gain_db,
            gf,
            gf_from: gf,
            gf_to: gf,
            glide: 0,
            heard: false,
            lead_in: true,
            ceiling_db,
            ceiling_now: ceiling_db,
            ceiling_from: ceiling_db,
            ceiling_glide: 0,
            thr: 0.0,
            c: 0.0,
            ch: [ClipChan::new(), ClipChan::new()],
            n: 0,
            nu: 0,
            ny: 0,
            nr: 0,
            req: Box::new([0.0; RING]),
            follow: Follower::new(),
            ng: 0,
            g: Box::new([0.0; RING]),
            nm: 0,
            gm: Box::new([0.0; RING]),
            nmean: 0,
            sum: 0.0,
            gg: Box::new([0.0; RING]),
        };
        m.set_ceiling(ceiling_db);
        m
    }

    /// The ceiling, at once: the clipper's threshold and the limiter's ceiling jump.
    fn set_ceiling(&mut self, db: f64) {
        self.ceiling_db = db.clamp(-24.0, 0.0);
        self.ceiling_glide = 0;
        self.use_ceiling(self.ceiling_db);
    }

    fn use_ceiling(&mut self, db: f64) {
        self.ceiling_now = db;
        self.thr = db2a(db + BUS_CLIP_DB);
        self.c = db2a(db);
    }

    /// The ceiling, reached over 50 ms (in dB), so a change while sound plays makes no step.
    fn glide_ceiling(&mut self, db: f64) {
        self.ceiling_db = db.clamp(-24.0, 0.0);
        self.ceiling_from = self.ceiling_now;
        self.ceiling_glide = GAIN_GLIDE;
    }

    #[inline]
    fn next_ceiling(&mut self) {
        if self.ceiling_glide > 0 {
            self.ceiling_glide -= 1;
            let w = 1.0 - self.ceiling_glide as f64 / GAIN_GLIDE as f64;
            let db = if self.ceiling_glide == 0 { self.ceiling_db } else { self.ceiling_from + (self.ceiling_db - self.ceiling_from) * w };
            self.use_ceiling(db);
        }
    }

    fn set_gain(&mut self, db: f64) {
        self.gain_db = limit_master_gain(db);
        self.gf_from = self.gf;
        self.gf_to = db2a(self.gain_db) as f32;
        self.glide = GAIN_GLIDE;
    }

    #[inline]
    fn next_gain(&mut self) -> f32 {
        if self.glide > 0 {
            self.glide -= 1;
            let w = 1.0 - self.glide as f32 / GAIN_GLIDE as f32;
            self.gf = self.gf_from + (self.gf_to - self.gf_from) * w;
            if self.glide == 0 {
                self.gf = self.gf_to;
            }
        }
        self.gf
    }

    /// `Poly::at` with an unbounded input: output `k`, from `x` known up to `known` (exclusive).
    #[inline]
    fn fir(p: &Poly, x: &dyn Fn(usize) -> f64, k: usize) -> f64 {
        let q = (k + p.pre_remove) * p.down;
        let lh = p.h.len();
        let i_hi = q / p.up;
        let i_lo = if q + 1 > lh { (q + 1 - lh + p.up - 1) / p.up } else { 0 };
        let mut acc = 0.0;
        for i in i_lo..=i_hi {
            acc += p.h[q - p.up * i] * x(i);
        }
        acc
    }

    /// Highest input index output `k` of `p` reads.
    #[inline]
    fn reads_up_to(p: &Poly, k: usize) -> usize {
        (k + p.pre_remove) * p.down / p.up
    }

    /// Take one frame of the gained mix and work every stage as far as it can go.
    fn push(&mut self, l: f32, r: f32) {
        let i = self.n;
        let p = i & (XRING - 1);
        for (c, v) in [l as f64, r as f64].into_iter().enumerate() {
            self.ch[c].x[p] = v;
            self.ch[c].x[p + XRING] = v;
        }
        self.n += 1;
        // the clipper's 8x stream: frame m = OS * b + phase reads x[b - CLIP_HALF ..= b + CLIP_HALF]
        // (frames before the first are the zeros the rings start with, as offline pads with zeros)
        while self.nu / OS + CLIP_HALF < self.n {
            let m = self.nu;
            let end = ((m / OS + CLIP_HALF) & (XRING - 1)) + XRING;
            let q = m & (URING - 1);
            for c in 0..2 {
                let v = self.clip.up_at(m % OS, &self.ch[c].x[end - 2 * CLIP_HALF..=end]).clamp(-self.thr, self.thr);
                self.ch[c].u[q] = v;
                self.ch[c].u[q + URING] = v;
            }
            self.nu += 1;
        }
        // back to 1x: frame k reads u[OS * (k - CLIP_HALF) ..= OS * (k + CLIP_HALF)]
        while OS * (self.ny + CLIP_HALF) < self.nu {
            let k = self.ny;
            let end = ((OS * (k + CLIP_HALF)) & (URING - 1)) + URING;
            for c in 0..2 {
                let v = self.clip.down_at(&self.ch[c].u[end - 2 * CLIP_HALF * OS..=end]);
                self.ch[c].y[k & MASK] = v as f32;
            }
            self.ny += 1;
        }
        // oversampled peaks of the clipped signal -> the gain each frame asks for
        while Self::reads_up_to(&self.up, 4 * self.nr + 3) < self.ny {
            let i = self.nr;
            let mut m = 0f64;
            for c in 0..2 {
                let ys = &self.ch[c].y;
                for s in 0..4 {
                    let v = Self::fir(&self.up, &|j| ys[j & MASK] as f64, 4 * i + s).abs();
                    if v > m {
                        m = v;
                    }
                }
            }
            let y0 = self.ch[0].y[i & MASK].abs().max(self.ch[1].y[i & MASK].abs()) as f64;
            let p = m.max(y0);
            self.req[i & MASK] = (self.c / p.max(1e-12)).min(1.0);
            self.nr += 1;
        }
        // the release follower, one 16-frame block at a time
        while self.ng + BLK <= self.nr {
            let b0 = self.ng;
            let m = (b0..b0 + BLK).fold(1.0f64, |m, k| m.min(self.req[k & MASK]));
            let v = self.follow.step(m);
            for k in b0..b0 + BLK {
                self.g[k & MASK] = v;
            }
            self.ng += BLK;
        }
        // centred minimum (reflected at the start)
        while self.nm + HALF < self.ng {
            let cidx = self.nm as isize;
            let h = HALF as isize;
            let mut mn = f64::INFINITY;
            for j in cidx - h..=cidx + h {
                let k = if j < 0 { (-j - 1) as usize } else { j as usize };
                mn = mn.min(self.g[k & MASK]);
            }
            self.gm[self.nm & MASK] = mn;
            self.nm += 1;
        }
        // centred mean as a running sum (reflected at the start), as scipy keeps it
        while self.nmean + HALF < self.nm {
            let i = self.nmean as isize;
            let h = HALF as isize;
            let at = |j: isize| -> f64 {
                let k = if j < 0 { (-j - 1) as usize } else { j as usize };
                self.gm[k & MASK]
            };
            if i == 0 {
                let mut s = 0.0;
                for k in -h..=h {
                    s += at(k);
                }
                self.sum = s;
            } else {
                self.sum += at(i + h) - at(i - h - 1);
            }
            self.gg[self.nmean & MASK] = self.sum / (2 * HALF + 1) as f64;
            self.nmean += 1;
        }
    }

    /// The output for the frame just pushed: the input of `LATENCY` frames ago, mastered
    /// (silence before that).
    #[inline]
    fn pull(&mut self) -> (f32, f32) {
        let j = self.n - 1;
        if j < LATENCY {
            return (0.0, 0.0);
        }
        let k = j - LATENCY;
        debug_assert!(k < self.nmean, "live master: frame {k} not ready ({} done)", self.nmean);
        let gk = self.gg[k & MASK];
        ((self.ch[0].y[k & MASK] as f64 * gk) as f32, (self.ch[1].y[k & MASK] as f64 * gk) as f32)
    }

    pub fn gain_db(&self) -> f64 {
        self.gain_db
    }

    /// Start the stream again, as `new` leaves it, without allocating (on the audio thread).
    fn restart(&mut self) {
        for c in self.ch.iter_mut() {
            c.x.fill(0.0);
            c.u.fill(0.0);
            c.y.fill(0.0);
        }
        self.req.fill(0.0);
        self.g.fill(0.0);
        self.gm.fill(0.0);
        self.gg.fill(0.0);
        (self.n, self.nu, self.ny, self.nr, self.ng, self.nm, self.nmean) = (0, 0, 0, 0, 0, 0, 0);
        self.sum = 0.0;
        self.follow.reset();
        self.gf = self.gf_to;
        self.gf_from = self.gf_to;
        self.glide = 0;
        self.ceiling_glide = 0;
        self.use_ceiling(self.ceiling_db);
    }
}

impl Device for LiveMaster {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Master".into(), kind: DeviceKind::Effect, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![ParamInfo::new(GAIN, "Gain", "dB", MASTER_GAIN_MIN_DB, MASTER_GAIN_MAX_DB, 0.0), ParamInfo::new(CEILING, "Ceiling", "dBTP", -24.0, 0.0, -1.25)]
    }
    fn prepare(&mut self, _sample_rate: f64, _max_block: usize) {}
    fn latency(&self) -> u32 {
        LATENCY as u32
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let [il, ir] = c.input;
        let [ol, or] = c.output;
        let mut ev = 0;
        for i in 0..c.frames {
            while ev < c.events.len() && c.events[ev].offset() as usize <= i {
                if let Event::Param { id, value, .. } = c.events[ev] {
                    match id {
                        GAIN if value.is_finite() && self.heard => self.set_gain(value),
                        GAIN if value.is_finite() => Device::set_param(self, GAIN, value),
                        CEILING if value.is_finite() && self.heard => self.glide_ceiling(value),
                        CEILING if value.is_finite() => self.set_ceiling(value),
                        _ => {}
                    }
                }
                ev += 1;
            }
            // the song's first frame, with nothing heard before it or only the lead-in of this
            // play: the stream starts here, as the offline master starts at the first frame of
            // its buffer (a loop that comes round to frame 0 after sound goes on as it is)
            let f = c.transport.frame + i as i64;
            if c.transport.playing && f == 0 && (!self.heard || self.lead_in) {
                self.restart();
            }
            if c.transport.playing && f >= 0 {
                self.lead_in = false;
            }
            self.heard |= il[i] != 0.0 || ir[i] != 0.0;
            let g = self.next_gain();
            self.next_ceiling();
            self.push(il[i] * g, ir[i] * g);
            let (l, r) = self.pull();
            ol[i] = l;
            or[i] = r;
        }
    }
    fn reset(&mut self) {
        // as `new` leaves it, without allocating (the engine resets devices on the audio thread)
        self.gf_to = db2a(self.gain_db) as f32;
        self.restart();
        self.heard = false;
        self.lead_in = true;
    }
    fn param(&self, id: u32) -> f64 {
        match id {
            GAIN => self.gain_db,
            CEILING => self.ceiling_db,
            _ => 0.0,
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        match id {
            GAIN => {
                self.gain_db = limit_master_gain(value);
                self.gf = db2a(self.gain_db) as f32;
                self.gf_to = self.gf;
                self.glide = 0;
            }
            CEILING => self.set_ceiling(value),
            _ => {}
        }
    }
    fn save_state(&self) -> Vec<u8> {
        engine::device::save_params(b"MAST", self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        engine::device::load_params(b"MAST", self, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use songrender::master::{bus_clip, tp_limit};

    fn run_live(m: &mut LiveMaster, x: [&[f32]; 2], blocks: &[usize]) -> [Vec<f32>; 2] {
        let n = x[0].len() + LATENCY;
        let mut out = [vec![0f32; n], vec![0f32; n]];
        let zl = vec![0f32; LATENCY];
        let il: Vec<f32> = x[0].iter().copied().chain(zl.iter().copied()).collect();
        let ir: Vec<f32> = x[1].iter().copied().chain(zl.iter().copied()).collect();
        let tr = engine::time::Transport::default();
        let mut done = 0;
        let mut b = 0;
        while done < n {
            let k = blocks[b % blocks.len()].min(n - done);
            b += 1;
            let [ol, or] = &mut out;
            m.process(ProcessCtx {
                frames: k,
                input: [&il[done..done + k], &ir[done..done + k]],
                output: [&mut ol[done..done + k], &mut or[done..done + k]],
                sidechain: None,
                events: &[],
                automation: &[],
                transport: &tr,
            });
            done += k;
        }
        [out[0][LATENCY..].to_vec(), out[1][LATENCY..].to_vec()]
    }

    /// A loud test mix: a sine, a saw and noise bursts, so the clipper and the limiter both work.
    fn mix(n: usize) -> [Vec<f32>; 2] {
        let mut s: u32 = 12345;
        let mut l = vec![0f32; n];
        let mut r = vec![0f32; n];
        for i in 0..n {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (s >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
            let t = i as f64 / SR;
            let burst = if (i / 4000) % 3 == 0 { 0.9 } else { 0.1 };
            l[i] = (0.6 * (2.0 * std::f64::consts::PI * 110.0 * t).sin()) as f32 + noise * burst;
            r[i] = (0.5 * ((t * 220.0) % 1.0) - 0.25) as f32 * 2.0 + noise * burst * 0.7;
        }
        [l, r]
    }

    #[test]
    fn a_gain_over_the_limit_is_held_to_it() {
        // a level stored before the limit existed, or a value from outside
        let mut m = LiveMaster::new(410.0, -1.25);
        assert_eq!(m.gain_db(), engine::loudness::MASTER_GAIN_MAX_DB);
        Device::set_param(&mut m, GAIN, -500.0);
        assert_eq!(m.gain_db(), engine::loudness::MASTER_GAIN_MIN_DB);
    }

    #[test]
    fn the_stream_gives_the_offline_master_at_any_block_size() {
        let n = 30000;
        let x = mix(n);
        let (gain_db, ceiling) = (3.0, -1.25);
        // offline, as master_stage runs one step
        let gf = db2a(gain_db) as f32;
        let gained = [x[0].iter().map(|v| v * gf).collect::<Vec<f32>>(), x[1].iter().map(|v| v * gf).collect::<Vec<f32>>()];
        let clipped = bus_clip([&gained[0], &gained[1]], ceiling + BUS_CLIP_DB);
        let (want, gr) = tp_limit([&clipped[0], &clipped[1]], ceiling);
        assert!(gr < -1.0, "the limiter must work in this test ({gr} dB)");
        for blocks in [&[512usize][..], &[1], &[37, 256, 3, 1024]] {
            let mut m = LiveMaster::new(gain_db, ceiling);
            let got = run_live(&mut m, [&x[0], &x[1]], blocks);
            // the end of the offline render reflects and pads, which a stream can't: leave out
            // the last LATENCY frames
            let cmp = n - LATENCY;
            let mut worst = 0f32;
            for c in 0..2 {
                for k in 0..cmp {
                    worst = worst.max((got[c][k] - want[c][k]).abs());
                }
            }
            assert!(worst == 0.0, "blocks {blocks:?}: largest difference {worst}");
        }
    }

    #[test]
    fn a_gain_change_glides() {
        let mut m = LiveMaster::new(0.0, -1.25);
        m.set_gain(-6.0);
        let first = m.next_gain();
        assert!(first < 1.0 && first > 0.9);
        for _ in 0..GAIN_GLIDE {
            m.next_gain();
        }
        assert!((m.next_gain() - db2a(-6.0) as f32).abs() < 1e-7);
    }

    #[test]
    fn a_ceiling_change_glides_once_sound_was_heard() {
        let run = |m: &mut LiveMaster, value: f64, frames: usize| {
            let x = vec![0.5f32; frames];
            let mut out = [vec![0f32; frames], vec![0f32; frames]];
            let [ol, or] = &mut out;
            let ev = [Event::Param { offset: 0, id: CEILING, value }];
            m.process(ProcessCtx { frames, input: [&x, &x], output: [ol, or], sidechain: None, events: &ev, automation: &[], transport: &engine::time::Transport::default() });
        };
        // nothing heard yet: the change is in use from the first frame, as the offline master starts
        let mut m = LiveMaster::new(0.0, -1.25);
        run(&mut m, -6.0, 1);
        assert_eq!((m.c, m.thr), (db2a(-6.0), db2a(-6.0 + BUS_CLIP_DB)));
        // with sound playing it moves a little each frame and ends on the exact values
        run(&mut m, -12.0, 1);
        assert!(m.c < db2a(-6.0) && m.c > db2a(-6.01), "after one frame the ceiling is {} dB", 20.0 * m.c.log10());
        let mut last = m.c;
        for _ in 0..GAIN_GLIDE / 100 {
            let x = vec![0.5f32; 100];
            let mut out = [vec![0f32; 100], vec![0f32; 100]];
            let [ol, or] = &mut out;
            m.process(ProcessCtx { frames: 100, input: [&x, &x], output: [ol, or], sidechain: None, events: &[], automation: &[], transport: &engine::time::Transport::default() });
            assert!(m.c < last && last / m.c < db2a(0.3), "a step of {} dB in 100 frames", 20.0 * (last / m.c).log10());
            last = m.c;
        }
        assert_eq!((m.c, m.thr), (db2a(-12.0), db2a(-12.0 + BUS_CLIP_DB)));
        assert_eq!(Device::param(&m, CEILING), -12.0);
    }

    #[test]
    fn a_held_bass_tone_is_not_distorted() {
        // 50 Hz, 6 dB over the ceiling: the hold keeps the gain level between the peaks
        let n = 3 * 48000;
        let amp = 2.0 * db2a(-1.25);
        let x: Vec<f32> = (0..n).map(|i| (amp * (2.0 * std::f64::consts::PI * 50.0 * i as f64 / SR).sin()) as f32).collect();
        // gain 0 dB and a clipper that never clips, so only the limiter works
        let mut m = LiveMaster::new(0.0, -1.25);
        m.thr = f64::INFINITY;
        let y = run_live(&mut m, [&x, &x], &[512]);
        let seg = &y[0][n - 48000..];
        let amp_at = |hz: f64| {
            let (mut a, mut b) = (0f64, 0f64);
            for (i, v) in seg.iter().enumerate() {
                let p = 2.0 * std::f64::consts::PI * hz * i as f64 / SR;
                a += *v as f64 * p.cos();
                b += *v as f64 * p.sin();
            }
            2.0 * (a * a + b * b).sqrt() / seg.len() as f64
        };
        let harmonics: f64 = (2..=400).map(|k| amp_at(50.0 * k as f64).powi(2)).sum::<f64>().sqrt();
        let thd = 20.0 * (harmonics / amp_at(50.0)).log10();
        assert!(thd < -80.0, "THD {thd:.1} dB");
        let peak = seg.iter().fold(0f32, |m, v| m.max(v.abs())) as f64;
        assert!(peak <= db2a(-1.25) * 1.000001 && peak > db2a(-1.3), "peak {} dBFS", 20.0 * peak.log10());
    }
}
