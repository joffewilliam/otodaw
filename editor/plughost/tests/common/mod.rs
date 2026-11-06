//! Helpers shared by the integration tests.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use plughost::*;

pub fn opts() -> HostOptions {
    HostOptions { exe: PathBuf::from(env!("CARGO_BIN_EXE_music-plughost")), test_hooks: true, ..HostOptions::default() }
}

pub fn scan_opts() -> plughost::scan::ScanOptions {
    plughost::scan::ScanOptions { exe: PathBuf::from(env!("CARGO_BIN_EXE_music-plughost")), timeout: Duration::from_secs(60), parallel: 4, retry_failed: false }
}

/// The repository's `reports/plughost` folder (git-ignored).
pub fn reports() -> PathBuf {
    let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("reports").join("plughost");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A note held for `hold` seconds out of `seconds`, rendered offline in `block`-sized blocks.
/// Returns one Vec per output channel.
pub fn render_note(p: &mut Plugin, sr: f64, block: usize, seconds: f64, key: u8, velocity: f32, hold: f64, extra: &[(usize, Event)]) -> Vec<Vec<f32>> {
    let (_, outs) = p.channels().expect("prepared");
    let total = (seconds * sr) as usize;
    let off_at = (hold * sr) as usize;
    let mut out = vec![Vec::with_capacity(total); outs as usize];
    let mut bufs = vec![vec![0f32; block]; outs as usize];
    let mut pos = 0usize;
    let mut transport = Transport { playing: 1, tempo: 120.0, ..Transport::default() };
    while pos < total {
        let n = block.min(total - pos);
        let mut events = Vec::new();
        if pos == 0 {
            events.push(Event::note_on(0, key, velocity));
        }
        if off_at >= pos && off_at < pos + n {
            events.push(Event::note_off((off_at - pos) as u32, key));
        }
        for (at, e) in extra {
            if *at >= pos && *at < pos + n {
                let mut e = *e;
                e.offset = (*at - pos) as u32;
                events.push(e);
            }
        }
        transport.sample_pos = pos as i64;
        transport.beat_pos = pos as f64 / sr * transport.tempo / 60.0;
        let mut slices: Vec<&mut [f32]> = bufs.iter_mut().map(|b| &mut b[..n]).collect();
        let st = p.process(&[], &mut slices, &events, &transport, Deadline::Offline);
        assert_eq!(st, Status::Ok, "block at {pos}");
        for (o, b) in out.iter_mut().zip(bufs.iter()) {
            o.extend_from_slice(&b[..n]);
        }
        pos += n;
    }
    out
}

pub fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len() as f64).sqrt()
}

pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0f32, |m, &v| m.max(v.abs()))
}

/// Fundamental frequency by YIN (cumulative mean normalized difference) over `x`.
pub fn pitch(x: &[f32], sr: f64) -> Option<f64> {
    let w = 2048.min(x.len() / 2);
    let max_lag = (sr / 40.0) as usize;
    let min_lag = (sr / 2500.0) as usize;
    if x.len() < w + max_lag {
        return None;
    }
    let mut d = vec![0f64; max_lag + 2];
    for tau in 1..=max_lag + 1 {
        let mut s = 0f64;
        for i in 0..w {
            let v = x[i] as f64 - x[i + tau] as f64;
            s += v * v;
        }
        d[tau] = s;
    }
    let mut cmnd = vec![1f64; max_lag + 2];
    let mut run = 0f64;
    for tau in 1..=max_lag + 1 {
        run += d[tau];
        cmnd[tau] = if run > 0.0 { d[tau] * tau as f64 / run } else { 1.0 };
    }
    let mut tau = min_lag.max(2);
    while tau < max_lag {
        if cmnd[tau] < 0.15 {
            while tau + 1 < max_lag && cmnd[tau + 1] < cmnd[tau] {
                tau += 1;
            }
            let (a, b, c) = (cmnd[tau - 1], cmnd[tau], cmnd[tau + 1]);
            let den = a - 2.0 * b + c;
            let shift = if den.abs() > 1e-12 { 0.5 * (a - c) / den } else { 0.0 };
            return Some(sr / (tau as f64 + shift));
        }
        tau += 1;
    }
    None
}

pub fn cents(f: f64, target: f64) -> f64 {
    1200.0 * (f / target).log2()
}

pub fn midi_hz(key: u8) -> f64 {
    440.0 * 2f64.powf((key as f64 - 69.0) / 12.0)
}

/// A 32-bit float stereo (or n-channel) WAV.
pub fn write_wav(path: &Path, ch: &[Vec<f32>], sr: u32) {
    let n = ch[0].len();
    let c = ch.len() as u16;
    let data = n as u32 * c as u32 * 4;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&3u16.to_le_bytes());
    b.extend_from_slice(&c.to_le_bytes());
    b.extend_from_slice(&sr.to_le_bytes());
    b.extend_from_slice(&(sr * c as u32 * 4).to_le_bytes());
    b.extend_from_slice(&(c * 4).to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for i in 0..n {
        for chan in ch {
            b.extend_from_slice(&chan[i].to_le_bytes());
        }
    }
    std::fs::write(path, b).unwrap();
}

/// Largest per-sample difference between two renders.
pub fn max_diff(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).fold(0f32, |m, (x, y)| m.max((x - y).abs()))
}
