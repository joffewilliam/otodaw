//! Ogg Vorbis export: variable bit rate at quality 0.6 (about 192 kbps for stereo), at the
//! render's sample rate. The encoder is the `vorbis_rs` crate over the aoTuV build of libvorbis
//! and libogg (BSD-3-Clause). The stream serial is fixed, so the same audio gives the same file.

use std::num::{NonZeroU32, NonZeroU8};
use vorbis_rs::{VorbisBitrateManagementStrategy, VorbisEncoderBuilder};

pub const QUALITY: f32 = 0.6;

/// The error text of an encode stopped by its `stop` hook.
pub const CANCELLED: &str = "cancelled";

/// Encode planar float stereo (`[-1, 1]`) as an Ogg Vorbis file. `stop` is asked between chunks
/// of about a second of audio; when it says true the encode ends with the error `CANCELLED`.
pub fn encode(left: &[f32], right: &[f32], sample_rate: u32, stop: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
    if left.len() != right.len() {
        return Err(format!("ogg: channel length mismatch: {} vs {}", left.len(), right.len()));
    }
    let rate = NonZeroU32::new(sample_rate).ok_or("ogg: sample rate 0")?;
    let mut builder = VorbisEncoderBuilder::new_with_serial(rate, NonZeroU8::new(2).unwrap(), Vec::new(), 0x6d75_7369);
    builder.bitrate_management_strategy(VorbisBitrateManagementStrategy::QualityVbr { target_quality: QUALITY });
    let mut enc = builder.build().map_err(|e| format!("ogg: {e}"))?;
    const CHUNK: usize = 48000;
    for (l, r) in left.chunks(CHUNK).zip(right.chunks(CHUNK)) {
        if stop() {
            return Err(CANCELLED.into());
        }
        enc.encode_audio_block([l, r]).map_err(|e| format!("ogg: {e}"))?;
    }
    enc.finish().map_err(|e| format!("ogg: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unequal_channels_are_an_error() {
        assert!(encode(&[0.0; 10], &[0.0; 9], 48000, &|| false).unwrap_err().contains("mismatch"));
    }

    #[test]
    fn a_stop_ends_the_encode() {
        assert_eq!(encode(&[0.0; 10], &[0.0; 10], 48000, &|| true).unwrap_err(), CANCELLED);
    }

    #[test]
    fn silence_and_short_inputs_encode() {
        for n in [0usize, 1, 1000] {
            let x = vec![0f32; n];
            assert!(encode(&x, &x, 48000, &|| false).is_ok(), "{n} frames");
        }
    }
}
