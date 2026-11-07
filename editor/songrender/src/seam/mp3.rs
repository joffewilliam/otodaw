//! MP3 export: 320 kbps CBR, 48 kHz stereo, with the Info tag that makes the file gapless in
//! ffmpeg and other LAME-tag-aware players. The encoder is the `rusty_mp3` crate (pure Rust,
//! Apache-2.0, no dependencies). `docs/songrender.md` has its measurements against LAME 320, which
//! the Python renderer uses through ffmpeg.

use std::path::Path;
use std::sync::Once;

pub const KBPS: u32 = 320;

/// `rusty_mp3` reads a few `MP3_*` environment variables meant for its own tuning (and one that
/// dumps files). A user's environment must not change an export, so they are cleared once before
/// the first encode.
fn scrub_env() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let names: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).filter(|k| k.starts_with("MP3_") || k.starts_with("RFF_MP3_")).collect();
        for k in names {
            std::env::remove_var(k);
        }
    });
}

/// Encode planar float stereo (`[-1, 1]`) as CBR MP3 bytes, Info tag included.
pub fn encode(left: &[f32], right: &[f32], sample_rate: u32, kbps: u32) -> Result<Vec<u8>, String> {
    encode_with(left, right, sample_rate, kbps, &|| false)
}

/// The error text of an encode stopped by its `stop` hook.
pub const CANCELLED: &str = "cancelled";

/// `encode` that asks `stop` between chunks of about 0.8 s of audio; when it says true the
/// encode ends with the error `CANCELLED`.
pub fn encode_with(left: &[f32], right: &[f32], sample_rate: u32, kbps: u32, stop: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
    use rusty_mp3::{Mp3Encoder, Mp3EncoderConfig};
    if left.len() != right.len() {
        return Err(format!("mp3: channel length mismatch: {} vs {}", left.len(), right.len()));
    }
    scrub_env();
    let mut enc = Mp3Encoder::new(Mp3EncoderConfig { bitrate_kbps: kbps, vbr_quality: None });
    let mut out: Vec<u8> = Vec::new();
    let drain = |enc: &mut Mp3Encoder, out: &mut Vec<u8>| {
        while let Ok(p) = enc.next_packet() {
            out.extend_from_slice(&p);
        }
    };
    const CHUNK: usize = 1152 * 32;
    let mut il: Vec<f32> = Vec::with_capacity(2 * CHUNK);
    for (l, r) in left.chunks(CHUNK).zip(right.chunks(CHUNK)) {
        if stop() {
            return Err(CANCELLED.into());
        }
        il.clear();
        for (a, b) in l.iter().zip(r) {
            il.push(*a);
            il.push(*b);
        }
        enc.push_pcm_f32(&il, 2, sample_rate).map_err(|e| format!("mp3: {e}"))?;
        drain(&mut enc, &mut out);
    }
    enc.finish();
    drain(&mut enc, &mut out);
    // The Info tag is the first packet; its counts are final only after finish().
    if let Some(tag) = enc.lame_tag_frame() {
        if out.len() >= tag.len() {
            out[..tag.len()].copy_from_slice(tag);
        }
    }
    Ok(out)
}

/// Encode and write `path` (folders are made).
pub fn write(path: &Path, left: &[f32], right: &[f32], sample_rate: u32) -> Result<(), String> {
    let bytes = encode(left, right, sample_rate, KBPS)?;
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(n: usize, hz: f64) -> Vec<f32> {
        (0..n).map(|i| (0.5 * (2.0 * std::f64::consts::PI * hz * i as f64 / 48000.0).sin()) as f32).collect()
    }

    #[test]
    fn frames_have_the_320_kbps_size() {
        let x = sine(48000, 440.0);
        let b = encode(&x, &x, 48000, 320).unwrap();
        // MPEG-1 Layer III, 48 kHz, 320 kbps: 1152 * 320000 / 8 / 48000 = 960 bytes a frame
        assert_eq!(b.len() % 960, 0, "{} bytes", b.len());
        assert!(b.len() >= 960 * (48000 / 1152));
        // the first frame is the Info tag: sync word, MPEG-1 layer III header, "Info" at the side info end
        assert_eq!(b[0], 0xFF);
        assert!(b[..200].windows(4).any(|w| w == b"Info"));
    }

    #[test]
    fn silence_and_short_inputs_encode() {
        for n in [0usize, 1, 1151, 1153] {
            let x = vec![0f32; n];
            assert!(encode(&x, &x, 48000, 320).is_ok(), "{n} frames");
        }
    }

    #[test]
    fn unequal_channels_are_an_error() {
        assert!(encode(&[0.0; 10], &[0.0; 9], 48000, 320).unwrap_err().contains("mismatch"));
    }
}
