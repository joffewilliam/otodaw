//! Helpers shared by the integration tests.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Once;

use engine::{AudioSide, Engine};
use plughost::HostOptions;

/// `music-plughost.exe`: `MUSIC_PLUGHOST_EXE`, or the one cargo builds into this target folder.
/// A test binary of another crate can't depend on that binary, so the first call builds it
/// (quick when it is up to date).
pub fn host_exe() -> PathBuf {
    if let Some(p) = std::env::var_os("MUSIC_PLUGHOST_EXE") {
        return PathBuf::from(p);
    }
    let me = std::env::current_exe().unwrap();
    // the profile folder: cargo puts a test in <profile>/deps, newer ones in <profile>/build/<crate>/<hash>/out
    let dir = me.ancestors().find(|d| d.file_name().is_some_and(|n| n == "debug" || n == "release")).expect("the test runs from a cargo target folder").to_path_buf();
    let exe = dir.join("music-plughost.exe");
    static BUILD: Once = Once::new();
    BUILD.call_once(|| {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut cmd = std::process::Command::new(cargo);
        cmd.args(["build", "-q", "-p", "music-plughost", "--bin", "music-plughost"]).current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."));
        if dir.file_name().map(|n| n == "release").unwrap_or(false) {
            cmd.arg("--release");
        }
        let st = cmd.status().expect("run cargo to build music-plughost");
        assert!(st.success(), "building music-plughost failed");
    });
    assert!(exe.exists(), "{} is missing", exe.display());
    exe
}

pub fn host_opts() -> HostOptions {
    HostOptions { exe: host_exe(), test_hooks: true, ..HostOptions::default() }
}

/// The repository's `reports/plugdev` folder (git-ignored).
pub fn reports() -> PathBuf {
    let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("reports").join("plugdev");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs the real-time path for `frames`, in callbacks of the given sizes; returns stereo.
pub fn play(eng: &mut Engine, audio: &mut AudioSide, frames: usize, sizes: &[usize], mut at: impl FnMut(usize, &mut Engine)) -> [Vec<f32>; 2] {
    let mut l = vec![0f32; frames];
    let mut r = vec![0f32; frames];
    let mut done = 0;
    let mut k = 0;
    while done < frames {
        at(done, eng);
        let n = sizes[k % sizes.len()].min(frames - done);
        k += 1;
        audio.process(&mut l[done..done + n], &mut r[done..done + n]);
        done += n;
        eng.poll();
    }
    [l, r]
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

pub fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

/// Fundamental frequency by YIN over `x`.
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

/// First frame whose absolute value is above `thr`.
pub fn first_above(x: &[f32], thr: f32) -> Option<usize> {
    x.iter().position(|v| v.abs() > thr)
}
