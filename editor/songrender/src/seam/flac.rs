//! FLAC export: 24-bit stereo at the render's sample rate, lossless. The numbers in the file are
//! the ones a 24-bit WAV export holds (`samples::quantize`). The encoder is the `flacenc` crate
//! (pure Rust, Apache-2.0).

use crate::samples::quantize;
use flacenc::bitsink::ByteSink;
use flacenc::component::BitRepr;
use flacenc::error::Verify;

pub const BITS: u16 = 24;

/// The error text of an encode stopped by its `stop` hook.
pub const CANCELLED: &str = "cancelled";

/// Encode planar float stereo (`[-1, 1]`) as a 24-bit FLAC file. `stop` is asked before and after
/// the encode; when it says true the encode ends with the error `CANCELLED`.
pub fn encode(left: &[f32], right: &[f32], sample_rate: u32, stop: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
    if left.len() != right.len() {
        return Err(format!("flac: channel length mismatch: {} vs {}", left.len(), right.len()));
    }
    if stop() {
        return Err(CANCELLED.into());
    }
    let mut pcm: Vec<i32> = Vec::with_capacity(left.len() * 2);
    for (l, r) in left.iter().zip(right) {
        pcm.push(quantize(*l, BITS));
        pcm.push(quantize(*r, BITS));
    }
    let n = left.len();
    // FLAC wants every block but the last to hold at least 16 frames, and the stream info takes
    // the shortest block as the smallest, so a tail of 1 to 15 frames would make a file some
    // decoders refuse. The block size steps down from 4096 until the tail is empty or long enough.
    if n < 16 {
        return Err(format!("flac: {n} frames are too few for a FLAC file (16 at least)"));
    }
    let mut block = n.clamp(32, 4096);
    while n % block != 0 && n % block < 16 {
        block -= 1;
    }
    let mut config = flacenc::config::Encoder::default();
    config.block_size = block;
    let config = config.into_verified().map_err(|e| format!("flac: {e:?}"))?;
    let source = flacenc::source::MemSource::from_samples(&pcm, 2, BITS as usize, sample_rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size).map_err(|e| format!("flac: {e}"))?;
    let mut sink = ByteSink::new();
    stream.write(&mut sink).map_err(|e| format!("flac: {e}"))?;
    if stop() {
        return Err(CANCELLED.into());
    }
    Ok(sink.as_slice().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unequal_channels_are_an_error() {
        assert!(encode(&[0.0; 10], &[0.0; 9], 48000, &|| false).unwrap_err().contains("mismatch"));
    }

    #[test]
    fn short_and_empty_inputs_encode() {
        // lengths with a tail of 1 to 15 frames after the last whole block decode too
        for n in [240077usize, 16, 17, 31, 32, 33, 4095, 4096, 4097, 4098, 4100, 4111, 4112, 8193, 8200, 12289] {
            let x: Vec<f32> = (0..n).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
            let bytes = encode(&x, &x, 48000, &|| false).unwrap_or_else(|e| panic!("{n} frames: {e}"));
            let mut r = claxon::FlacReader::new(std::io::Cursor::new(&bytes)).unwrap_or_else(|e| panic!("{n} frames: {e}"));
            let got: Vec<i32> = r.samples().map(|v| v.unwrap()).collect();
            assert_eq!(got.len(), n * 2, "{n} frames");
            assert_eq!(got[2 * (n - 1)], crate::samples::quantize(x[n - 1], 24), "{n} frames");
        }
        for n in [0usize, 1, 15] {
            assert!(encode(&vec![0.0; n], &vec![0.0; n], 48000, &|| false).unwrap_err().contains("too few"), "{n} frames");
        }
    }

    #[test]
    fn a_stop_ends_the_encode() {
        assert_eq!(encode(&[0.0; 10], &[0.0; 10], 48000, &|| true).unwrap_err(), CANCELLED);
    }
}
