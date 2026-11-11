//! A small song on generated samples, played by the live player with the test driving its port
//! (no sound device), and the same song rendered offline for comparison.

#![allow(dead_code)]

use editor_core::playback::master::LATENCY;
use editor_core::playback::{Player, Port};
use music_model::song::Song;
use songrender::edits::{EditConfig, Editor};
use songrender::master::{bus_clip, db2a, tp_limit, BUS_CLIP_DB};
use songrender::render::{render_song, RenderConfig, RenderRequest, Rendered};
use songrender::samples::write_wav;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub const SR: f64 = 48000.0;

/// 8 bars at 120 bpm (2 s a bar): a kick and a hat in a compressed group, the hat sending to a
/// reverb return, and a lead tone on its own track in bar `lead_bar`.
pub fn song_text(lead_bar: i64, lead_edits: &str, kick_db: f64) -> String {
    format!(
        r#"[song]
name = "live"
bpm = 120.0
key = "C minor"
bars = 8

[samples.k]
from = "kick.wav"

[samples.h]
from = "hat.wav"

[samples.l]
from = "lead.wav"
edits = [{lead_edits}]

[[tracks]]
name = "kick"
group = "drums"
volume_db = {kick_db}

[[tracks]]
name = "hat"
group = "drums"
pan = 0.25
sends = {{ verb = -8.0 }}

[[tracks]]
name = "lead"
volume_db = -4.0
fx = ["eq lowcut 80Hz"]

[[tracks]]
name = "drums"
kind = "group"
fx = ["comp threshold=-12dB ratio=3 attack=10ms release=80ms"]

[[tracks]]
name = "verb"
kind = "return"
fx = ["reverb size=60% wet=100%"]

[[clips]]
track = "kick"
bars = [1, 8]
sample = "k"
loop = true

[[clips]]
track = "hat"
bars = [1, 8]
sample = "h"
loop = true

[[clips]]
track = "lead"
bars = [{lead_bar}, {lead_bar}]
sample = "l"
"#
    )
}

/// A folder of its own with the three samples.
pub fn folder(tag: &str) -> PathBuf {
    // numbered per call: tests in one binary run at once, and a helper can reuse a tag
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("editor_live_{tag}_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let n = 48000usize;
    let wave = |f: &dyn Fn(f64) -> f64| -> Vec<f32> { (0..n).map(|i| f(i as f64 / SR) as f32).collect() };
    let pi2 = 2.0 * std::f64::consts::PI;
    // a kick each half second: a falling sine
    let kick = wave(&|t| {
        let u = t % 0.5;
        0.8 * (pi2 * (50.0 + 120.0 * (-u * 30.0).exp()) * u).sin() * (-u * 9.0).exp()
    });
    // a hat each quarter second, offbeat: noise from a fixed hash
    let hat = wave(&|t| {
        let u = (t + 0.125) % 0.25;
        let k = (t * SR) as u64;
        let r = ((k.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407) >> 33) as f64 / (1u64 << 31) as f64) - 1.0;
        0.3 * r * (-u * 60.0).exp()
    });
    let lead = wave(&|t| 0.35 * ((pi2 * 440.0 * t).sin() + 0.3 * (pi2 * 880.0 * t).sin()) * (1.0 - t).max(0.0));
    write_wav(&d.join("kick.wav"), [&kick, &kick], 32).unwrap();
    let hat_r: Vec<f32> = hat.iter().map(|v| v * 0.9).collect();
    write_wav(&d.join("hat.wav"), [&hat, &hat_r], 32).unwrap();
    write_wav(&d.join("lead.wav"), [&lead, &lead], 32).unwrap();
    // a click at -20 dBFS 5 ms in (past any declick fade), and a steady -20 dBFS tone (the routing tests)
    let mut click = vec![0f32; n];
    click[240] = 0.1;
    write_wav(&d.join("click.wav"), [&click, &click], 32).unwrap();
    let tone = wave(&|t| 0.1 * (pi2 * 220.0 * t).sin());
    write_wav(&d.join("tone.wav"), [&tone, &tone], 32).unwrap();
    // eight 5 ms bursts, -20 dBFS, a half second apart from 0.05 s (the warp tests)
    let mut bursts = vec![0f32; 4 * n];
    for b in 0..8 {
        for k in 0..240 {
            bursts[2400 + b * 24000 + k] = 0.1 * (pi2 * 3000.0 * k as f64 / SR).sin() as f32;
        }
    }
    write_wav(&d.join("bursts.wav"), [&bursts, &bursts], 32).unwrap();
    d
}

/// The tools folder the player and the offline editor use: the test folder's own, or
/// `LIVE_TOOLS` when set (a song whose samples come from the library needs a tools folder with
/// its index, `cache/library_index.json`; the edit caches are written there).
pub fn tools(dir: &Path) -> PathBuf {
    std::env::var("LIVE_TOOLS").map(PathBuf::from).unwrap_or_else(|_| dir.join("tools"))
}

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

pub struct Rig {
    pub dir: PathBuf,
    pub path: PathBuf,
    pub player: Player,
    pub port: Port,
    pub version: u64,
    /// Frames the port has filled. The engine renders 256-frame blocks and takes the transport
    /// commands between blocks, so a play starts at the next multiple of 256 (`align`).
    pub fed: usize,
}

impl Rig {
    pub fn new(tag: &str, text: &str) -> Rig {
        let dir = folder(tag);
        let path = dir.join("live.song.toml");
        std::fs::write(&path, text).unwrap();
        let (player, port) = Player::start(&repo(), &tools(&dir), &[], &dir.join("cache"), 2).unwrap();
        let r = Rig { dir, path, player, port, version: 1, fed: 0 };
        let song = r.song(text);
        r.player.open(&r.path.clone(), 1, song);
        r
    }

    /// `new` with a hook the sample builder calls before each build (counts, holds and failures).
    pub fn new_hooked(tag: &str, text: &str, hook: std::sync::Arc<dyn editor_core::playback::samples::BuildHook>) -> Rig {
        let dir = folder(tag);
        let path = dir.join("live.song.toml");
        std::fs::write(&path, text).unwrap();
        let (player, port) = Player::start_with(&repo(), &tools(&dir), &[], &dir.join("cache"), 2, Some(hook)).unwrap();
        let r = Rig { dir, path, player, port, version: 1, fed: 0 };
        let song = r.song(text);
        r.player.open(&r.path.clone(), 1, song);
        r
    }

    pub fn song(&self, text: &str) -> Song {
        Song::loads(text, Some(&self.path)).unwrap()
    }

    /// A new version of the song, as the control thread hands it over.
    pub fn change(&mut self, text: &str) {
        std::fs::write(&self.path, text).unwrap();
        self.version += 1;
        let s = self.song(text);
        self.player.song_changed(self.version, s);
    }

    /// Run the control side and a stopped audio side until `cond`, or fail after a minute
    /// (`LIVE_WAIT_S` seconds when set).
    pub fn wait(&mut self, what: &str, cond: impl Fn(&Player) -> bool) {
        let t0 = Instant::now();
        let mut buf = vec![0f32; 2 * 256];
        loop {
            let _ = self.player.tick();
            self.port.process(&mut buf);
            self.fed += 256;
            if cond(&self.player) {
                return;
            }
            // LIVE_WAIT_S: longer for unoptimized builds (`--profile dev`)
            let limit = std::env::var("LIVE_WAIT_S").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
            assert!(t0.elapsed() < Duration::from_secs(limit), "timed out waiting for {what}: {:?}", self.player.status());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Every sample of version `v` built and its graph playing, and the master's level found.
    pub fn ready(&mut self, v: u64) {
        self.wait("the samples and the master level", |p| {
            let s = p.status();
            s.master_error.is_some() || (s.complete_version >= v && s.master_db.is_some() && s.settled)
        });
        let s = self.player.status();
        assert!(s.master_error.is_none(), "no master level: {:?}", s.master_error);
    }

    /// Play `frames` of output in callbacks of the given sizes (interleaved), running the control
    /// side between callbacks as the editor does.
    pub fn run(&mut self, frames: usize, sizes: &[usize]) -> Vec<f32> {
        let mut out = vec![0f32; 2 * frames];
        let mut done = 0;
        let mut k = 0;
        while done < frames {
            let n = sizes[k % sizes.len()].min(frames - done);
            k += 1;
            self.port.process(&mut out[2 * done..2 * (done + n)]);
            self.fed += n;
            done += n;
            if k % 4 == 0 {
                let _ = self.player.tick();
            }
        }
        out
    }

    /// Run the audio side to the end of the block it is in, then `blocks` blocks more (stopped,
    /// unless playing), so a transport command sent next takes effect at the next frame filled.
    pub fn align(&mut self, blocks: usize) {
        let n = (256 - self.fed % 256) % 256 + 256 * blocks;
        let mut buf = vec![0f32; 2 * n];
        self.port.process(&mut buf);
        self.fed += n;
    }

    /// The timeline frame the engine has processed up to (audible position plus the latency).
    pub fn timeline(&self) -> i64 {
        self.player.eng.position.load(Ordering::Relaxed) + self.player.eng.live_latency.load(Ordering::Relaxed) as i64
    }

    pub fn latency(&self) -> usize {
        self.player.eng.live_latency.load(Ordering::Relaxed) as usize
    }

    pub fn editor(&self) -> Editor {
        Editor::new(EditConfig::with_tools(&repo(), &tools(&self.dir), &[]))
    }
}

/// The whole song rendered offline with the master, as the builder's level render does it.
pub fn render(song: &Song, ed: &mut Editor, master: bool) -> Rendered {
    let cfg = RenderConfig { threads: 2, ..RenderConfig::new(&repo()) };
    let r = render_song(song, ed, &cfg, &RenderRequest { first: 1, last: song.info.bars, stems: false, master }).unwrap();
    // a plugin that failed or lost blocks makes the render silent there: no reference to compare with
    let notes = songrender::plugins::take_notes();
    assert!(notes.is_empty(), "the offline render had plugin problems: {notes:?}");
    r
}

/// One step of the master stage at a fixed gain and ceiling (the step `master_stage` ends on).
pub fn master_fixed(mix: &[Vec<f32>; 2], gain_db: f64, ceiling_db: f64) -> [Vec<f32>; 2] {
    let gf = db2a(gain_db) as f32;
    let g: [Vec<f32>; 2] = [mix[0].iter().map(|v| v * gf).collect(), mix[1].iter().map(|v| v * gf).collect()];
    let c = bus_clip([&g[0], &g[1]], ceiling_db + BUS_CLIP_DB);
    tp_limit([&c[0], &c[1]], ceiling_db).0
}

/// Compare interleaved live output (after `lat` frames of latency) with planar offline audio,
/// over the offline frames that don't depend on the end of the offline buffer. Returns the
/// largest difference and the first frame that differs.
/// A play while something still sounds (a tail rings after a stop) fades the output out over 5 ms
/// first and starts on the frame after: this many frames after the call.
pub const PLAY_FADE: usize = 240;

pub fn compare(live: &[f32], lat: usize, offline: &[Vec<f32>; 2]) -> (f32, Option<usize>, usize) {
    let n = (live.len() / 2).saturating_sub(lat).min(offline[0].len().saturating_sub(LATENCY));
    let mut worst = 0f32;
    let mut first = None;
    for i in 0..n {
        for c in 0..2 {
            let d = (live[2 * (lat + i) + c] - offline[c][i]).abs();
            if d > 0.0 && first.is_none() {
                first = Some(i);
            }
            worst = worst.max(d);
        }
    }
    (worst, first, n)
}

pub fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}
