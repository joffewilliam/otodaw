//! The render worker's output files: 32-bit float stereo WAV (format 3), read memory-mapped.

use memmap2::Mmap;
use std::fs::File;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct WavError(pub String);

impl std::fmt::Display for WavError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WavError {}

/// One memory-mapped output file. Frames past the end read as silence.
pub struct WavFile {
    pub path: PathBuf,
    map: Mmap,
    data: usize,
    pub frames: u64,
    pub sr: u32,
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

impl WavFile {
    pub fn open(path: &Path) -> Result<WavFile, WavError> {
        let err = |m: &str| WavError(format!("{}: {m}", path.display()));
        let f = File::open(path).map_err(|e| err(&e.to_string()))?;
        // SAFETY: the worker writes each file through a temp file and a rename, so a mapped file
        // never changes under us; it is deleted only when no result uses it.
        let map = unsafe { Mmap::map(&f) }.map_err(|e| err(&e.to_string()))?;
        let b = &map[..];
        if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
            return Err(err("not a WAV file"));
        }
        let (mut i, mut fmt_ok, mut sr) = (12usize, false, 0u32);
        while i + 8 <= b.len() {
            let id = &b[i..i + 4];
            let size = u32_at(b, i + 4) as usize;
            let body = i + 8;
            if id == b"fmt " {
                if size < 16 || body + 16 > b.len() {
                    return Err(err("short fmt chunk"));
                }
                let (format, ch, bits) = (u16_at(b, body), u16_at(b, body + 2), u16_at(b, body + 14));
                if format != 3 || ch != 2 || bits != 32 {
                    return Err(err(&format!("expected 32-bit float stereo, got format {format}, {ch} channels, {bits} bits")));
                }
                sr = u32_at(b, body + 4);
                fmt_ok = true;
            } else if id == b"data" {
                if !fmt_ok {
                    return Err(err("data before fmt"));
                }
                let size = size.min(b.len() - body);
                return Ok(WavFile { path: path.to_path_buf(), map, data: body, frames: (size / 8) as u64, sr });
            }
            i = body + size + (size & 1);
        }
        Err(err("no data chunk"))
    }

    /// One frame (left, right); silence past the end.
    #[inline]
    pub fn frame(&self, i: u64) -> (f32, f32) {
        if i >= self.frames {
            return (0.0, 0.0);
        }
        let o = self.data + i as usize * 8;
        let b = &self.map[o..o + 8];
        (f32::from_le_bytes([b[0], b[1], b[2], b[3]]), f32::from_le_bytes([b[4], b[5], b[6], b[7]]))
    }

    /// The raw bytes of frames start..start+n that exist (8 bytes a frame, little-endian L then R).
    #[inline]
    pub fn bytes(&self, start: u64, n: usize) -> &[u8] {
        if start >= self.frames {
            return &[];
        }
        let n = (n as u64).min(self.frames - start) as usize;
        let o = self.data + start as usize * 8;
        &self.map[o..o + n * 8]
    }

    /// Touch every page of frames start..start+n so the disk read happens here, not in the audio
    /// callback. Returns a value so the reads are not optimised away.
    pub fn prefetch(&self, start: u64, n: u64) -> u8 {
        let b = self.bytes(start, n as usize);
        let mut acc = 0u8;
        let mut i = 0;
        while i < b.len() {
            acc ^= b[i];
            i += 4096;
        }
        acc
    }
}

/// Write a file in the worker's format (tests and tools). `lr`: interleaved stereo.
pub fn write_f32_stereo(path: &Path, lr: &[f32], sr: u32) -> std::io::Result<()> {
    let n = (lr.len() / 2) as u32;
    let data = 8 * n;
    let mut h: Vec<u8> = Vec::with_capacity(58 + lr.len() * 4);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(4 + 26 + 12 + 8 + data).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&18u32.to_le_bytes());
    h.extend_from_slice(&3u16.to_le_bytes());
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&sr.to_le_bytes());
    h.extend_from_slice(&(sr * 8).to_le_bytes());
    h.extend_from_slice(&8u16.to_le_bytes());
    h.extend_from_slice(&32u16.to_le_bytes());
    h.extend_from_slice(&0u16.to_le_bytes());
    h.extend_from_slice(b"fact");
    h.extend_from_slice(&4u32.to_le_bytes());
    h.extend_from_slice(&n.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data.to_le_bytes());
    for v in lr {
        h.extend_from_slice(&v.to_le_bytes());
    }
    let tmp = path.with_extension("wav.tmp");
    std::fs::write(&tmp, h)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes_and_pads_with_silence() {
        let d = std::env::temp_dir().join(format!("me_wav_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.wav");
        let lr: Vec<f32> = (0..200).map(|i| i as f32 * 0.01 - 1.0).collect();
        write_f32_stereo(&p, &lr, 48000).unwrap();
        let w = WavFile::open(&p).unwrap();
        assert_eq!((w.frames, w.sr, w.data), (100, 48000, 58));
        assert_eq!(w.frame(3), (lr[6], lr[7]));
        assert_eq!(w.frame(100), (0.0, 0.0));
        assert_eq!(w.bytes(98, 10).len(), 16);
        drop(w);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
