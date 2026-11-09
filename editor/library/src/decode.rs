//! Audio file decoding for the sample analysis.
//!
//! `read_audio` mirrors the Python reference in `sample_analysis.measure_file`:
//! `sf.info(path)` for the true length, then `sf.read(path, frames=min(total, max_frames),
//! dtype="float32", always_2d=True)`. Integer samples scale by 2^(bits-1), the same as
//! libsndfile's float read, so WAV, AIFF and FLAC results are bit-identical to libsndfile.
//!
//! Formats: WAV (PCM 8/16/24/32 bit, float 32/64, A-law, u-law, WAVE_FORMAT_EXTENSIBLE, RF64), AIFF
//! and AIFC (PCM 8/16/24/32 bit big-endian, `sowt` little-endian, `fl32`, `fl64`, `alaw`, `ulaw`),
//! FLAC (8 to 24 bit), MP3 (MPEG 1/2/2.5 Layer III, gapless trim from the LAME tag like libsndfile).
//! The ADPCM and GSM codings libsndfile also reads are not here: those files are reported as
//! unreadable and the scan goes on.
//!
//! WAV, AIFF and FLAC read only the header plus the first `max_frames` frames. MP3 scans the frame
//! headers for the length and decodes only the frames it needs.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

/// Decoded audio. `samples` holds only the first `max_frames` frames, interleaved.
pub struct Decoded {
    pub sample_rate: u32,
    pub channels: usize,
    /// The file's true length in frames, even when `max_frames` cuts `samples` short.
    pub total_frames: u64,
    pub samples: Vec<f32>,
}

type Reader = BufReader<File>;

/// Most samples allocated up front; larger reads grow as data arrives.
const PREALLOC_SAMPLES: u64 = 1 << 22;
/// Most channels accepted in any format.
const MAX_CHANNELS: usize = 256;

/// Reads `path` like `sf.info` + `sf.read(frames=min(total, max_frames))`.
///
/// Errors: `"empty file"` when the file holds no frames, otherwise `"{Kind}: {message}"` with the
/// message cut to 100 characters. A file cut short in the body returns the frames that are there
/// (`samples` shorter than `max_frames`), as `sf.read` does. Never panics.
pub fn read_audio(path: &Path, max_frames: u64) -> Result<Decoded, String> {
    match catch_unwind(AssertUnwindSafe(|| read_audio_inner(path, max_frames))) {
        Ok(result) => result,
        Err(_) => Err(err("DecodeError", "the decoder failed on this file")),
    }
}

fn err(kind: &str, message: impl std::fmt::Display) -> String {
    let message: String = message.to_string().chars().take(100).collect();
    format!("{kind}: {message}")
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Wav,
    Aiff,
    Flac,
    Mp3,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Wav => "WavError",
            Kind::Aiff => "AiffError",
            Kind::Flac => "FlacError",
            Kind::Mp3 => "Mp3Error",
        }
    }
}

fn read_audio_inner(path: &Path, max_frames: u64) -> Result<Decoded, String> {
    let file = File::open(path).map_err(|e| err("IoError", e))?;
    let file_len = file.metadata().map_err(|e| err("IoError", e))?.len();
    let mut r = BufReader::with_capacity(1 << 16, file);
    let mut head = [0u8; 12];
    let got = read_fill(&mut r, &mut head).map_err(|e| err("IoError", e))?;
    if got == 0 {
        return Err(err("UnsupportedFormat", "the file is empty (0 bytes)"));
    }
    let mut start = 0u64;
    if got >= 10 && &head[..3] == b"ID3" {
        start = id3v2_len(&head[..10]).min(file_len);
    }
    let mut at_start = [0u8; 12];
    if start > 0 {
        r.seek(SeekFrom::Start(start)).map_err(|e| err("IoError", e))?;
        let n = read_fill(&mut r, &mut at_start).map_err(|e| err("IoError", e))?;
        at_start[n..].fill(0);
    } else {
        at_start = head;
        at_start[got..].fill(0);
    }
    let kind = sniff(&at_start, start > 0).or_else(|| kind_from_extension(path));
    let kind = kind.ok_or_else(|| err("UnsupportedFormat", "unknown audio format"))?;
    // Every decoder starts from the byte after any ID3v2 tag.
    r.seek(SeekFrom::Start(start)).map_err(|e| err("IoError", e))?;
    match kind {
        Kind::Wav => {
            let spec = parse_wav(&mut r, file_len)?;
            read_pcm(&mut r, &spec, max_frames, kind)
        }
        Kind::Aiff => {
            let spec = parse_aiff(&mut r, file_len)?;
            read_pcm(&mut r, &spec, max_frames, kind)
        }
        Kind::Flac => read_flac(r, max_frames),
        Kind::Mp3 => read_mp3(r, max_frames),
    }
}

fn sniff(h: &[u8; 12], after_id3: bool) -> Option<Kind> {
    if matches!(&h[..4], b"RIFF" | b"RF64" | b"BW64") && &h[8..12] == b"WAVE" {
        return Some(Kind::Wav);
    }
    if &h[..4] == b"FORM" && matches!(&h[8..12], b"AIFF" | b"AIFC") {
        return Some(Kind::Aiff);
    }
    if &h[..4] == b"fLaC" {
        return Some(Kind::Flac);
    }
    if &h[..3] == b"ID3" || (h[0] == 0xFF && h[1] & 0xE0 == 0xE0) || after_id3 {
        return Some(Kind::Mp3);
    }
    None
}

fn kind_from_extension(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "wav" | "wave" => Some(Kind::Wav),
        "aif" | "aiff" | "aifc" => Some(Kind::Aiff),
        "flac" => Some(Kind::Flac),
        "mp3" => Some(Kind::Mp3),
        _ => None,
    }
}

/// Length of an ID3v2 tag from its 10-byte header, footer included.
fn id3v2_len(h: &[u8]) -> u64 {
    let size = h[6..10].iter().fold(0u64, |a, &b| (a << 7) | (b & 0x7F) as u64);
    10 + size + if h[5] & 0x10 != 0 { 10 } else { 0 }
}

/// Reads until `buf` is full or the file ends. Returns the bytes read.
fn read_fill<R: Read>(r: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn u16le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn u32le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn u64le(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}
fn u16be(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn u32be(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

// ------------------------------------------------------------------------------------ raw PCM

#[derive(Clone, Copy, Debug, PartialEq)]
enum Enc {
    /// Unsigned 8-bit, WAV.
    U8,
    /// Signed 8-bit, AIFF.
    S8,
    S16,
    S24,
    S32,
    F32,
    F64,
    /// G.711 A-law, 8 bits a sample.
    Alaw,
    /// G.711 u-law, 8 bits a sample.
    Ulaw,
}

impl Enc {
    fn width(self) -> usize {
        match self {
            Enc::U8 | Enc::S8 | Enc::Alaw | Enc::Ulaw => 1,
            Enc::S16 => 2,
            Enc::S24 => 3,
            Enc::S32 | Enc::F32 => 4,
            Enc::F64 => 8,
        }
    }
}

/// Where the samples of a WAV or AIFF file sit and how to read them.
struct PcmSpec {
    sample_rate: u32,
    channels: usize,
    enc: Enc,
    big_endian: bool,
    data_offset: u64,
    total_frames: u64,
}

fn read_pcm(r: &mut Reader, spec: &PcmSpec, max_frames: u64, kind: Kind) -> Result<Decoded, String> {
    if spec.total_frames == 0 {
        return Err("empty file".to_string());
    }
    if max_frames == 0 {
        return Ok(Decoded { sample_rate: spec.sample_rate, channels: spec.channels, total_frames: spec.total_frames, samples: Vec::new() });
    }
    let ch = spec.channels;
    let width = spec.enc.width();
    let want_frames = spec.total_frames.min(max_frames);
    let want_samples = want_frames.saturating_mul(ch as u64);
    let mut samples: Vec<f32> = Vec::with_capacity(want_samples.min(PREALLOC_SAMPLES) as usize);
    r.seek(SeekFrom::Start(spec.data_offset)).map_err(|e| err(kind.name(), e))?;
    let chunk_samples = (1usize << 16) / ch * ch;
    let mut bytes = vec![0u8; chunk_samples * width];
    let mut left = want_samples;
    while left > 0 {
        let n = (chunk_samples as u64).min(left) as usize;
        let got = read_fill(r, &mut bytes[..n * width]).map_err(|e| err(kind.name(), e))?;
        let whole = got / width;
        convert(&bytes[..whole * width], spec.enc, spec.big_endian, &mut samples);
        if whole < n {
            break; // the file ends before its header says
        }
        left -= n as u64;
    }
    // Keep whole frames only.
    samples.truncate(samples.len() / ch * ch);
    if samples.is_empty() {
        return Err(err(kind.name(), "no sample data"));
    }
    Ok(Decoded { sample_rate: spec.sample_rate, channels: ch, total_frames: spec.total_frames, samples })
}

/// One G.711 A-law byte as a 16-bit sample, as libsndfile's table has it.
fn alaw(b: u8) -> i16 {
    let a = b ^ 0x55;
    let seg = (a & 0x70) >> 4;
    let mant = ((a & 0x0F) as i32) << 4;
    let v = match seg {
        0 => mant + 8,
        1 => mant + 0x108,
        _ => (mant + 0x108) << (seg - 1),
    };
    (if a & 0x80 != 0 { v } else { -v }) as i16
}

/// One G.711 u-law byte as a 16-bit sample, as libsndfile's table has it.
fn ulaw(b: u8) -> i16 {
    let u = !b;
    let seg = (u & 0x70) >> 4;
    let v = ((((u & 0x0F) as i32) << 3) + 0x84 << seg) - 0x84;
    (if u & 0x80 != 0 { -v } else { v }) as i16
}

fn convert(bytes: &[u8], enc: Enc, big: bool, out: &mut Vec<f32>) {
    match enc {
        Enc::Alaw => out.extend(bytes.iter().map(|&b| alaw(b) as f32 / 32768.0)),
        Enc::Ulaw => out.extend(bytes.iter().map(|&b| ulaw(b) as f32 / 32768.0)),
        Enc::U8 => out.extend(bytes.iter().map(|&b| (b as i32 - 128) as f32 / 128.0)),
        Enc::S8 => out.extend(bytes.iter().map(|&b| (b as i8) as f32 / 128.0)),
        Enc::S16 => out.extend(bytes.chunks_exact(2).map(|c| {
            let v = if big { i16::from_be_bytes([c[0], c[1]]) } else { i16::from_le_bytes([c[0], c[1]]) };
            v as f32 / 32768.0
        })),
        Enc::S24 => out.extend(bytes.chunks_exact(3).map(|c| {
            let v = if big {
                i32::from_be_bytes([c[0], c[1], c[2], 0]) >> 8
            } else {
                i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8
            };
            v as f32 / 8388608.0
        })),
        Enc::S32 => out.extend(bytes.chunks_exact(4).map(|c| {
            let v = if big {
                i32::from_be_bytes([c[0], c[1], c[2], c[3]])
            } else {
                i32::from_le_bytes([c[0], c[1], c[2], c[3]])
            };
            v as f32 / 2147483648.0
        })),
        Enc::F32 => out.extend(bytes.chunks_exact(4).map(|c| {
            let bits = if big {
                u32::from_be_bytes([c[0], c[1], c[2], c[3]])
            } else {
                u32::from_le_bytes([c[0], c[1], c[2], c[3]])
            };
            f32::from_bits(bits)
        })),
        Enc::F64 => out.extend(bytes.chunks_exact(8).map(|c| {
            let a: [u8; 8] = c.try_into().unwrap();
            let bits = if big { u64::from_be_bytes(a) } else { u64::from_le_bytes(a) };
            f64::from_bits(bits) as f32
        })),
    }
}

// ------------------------------------------------------------------------------------ WAV

fn parse_wav(r: &mut Reader, file_len: u64) -> Result<PcmSpec, String> {
    let bad = |m: &str| err("WavError", m);
    let mut head = [0u8; 12];
    read_exact(r, &mut head, "WavError")?;
    let mut ds64_data: Option<u64> = None;
    let mut fmt: Option<(u16, usize, u32, u16, u16)> = None; // tag, channels, rate, block align, bits
    let mut pos = 12u64;
    loop {
        if pos + 8 > file_len {
            return Err(bad(if fmt.is_some() { "no data chunk" } else { "no fmt chunk" }));
        }
        r.seek(SeekFrom::Start(pos)).map_err(|e| err("WavError", e))?;
        let mut ch = [0u8; 8];
        read_exact(r, &mut ch, "WavError")?;
        let id = [ch[0], ch[1], ch[2], ch[3]];
        let size = u32le(&ch[4..8]) as u64;
        let body = pos + 8;
        match &id {
            b"ds64" if size >= 24 => {
                let mut d = [0u8; 24];
                read_exact(r, &mut d, "WavError")?;
                ds64_data = Some(u64le(&d[8..16]));
            }
            b"fmt " => {
                if size < 16 {
                    return Err(bad("fmt chunk too short"));
                }
                let n = size.min(40) as usize;
                let mut f = [0u8; 40];
                read_exact(r, &mut f[..n], "WavError")?;
                let mut tag = u16le(&f[0..2]);
                if tag == 0xFFFE {
                    if n < 26 {
                        return Err(bad("extensible fmt chunk too short"));
                    }
                    tag = u16le(&f[24..26]);
                }
                fmt = Some((tag, u16le(&f[2..4]) as usize, u32le(&f[4..8]), u16le(&f[12..14]), u16le(&f[14..16])));
            }
            b"data" => {
                let (tag, channels, rate, block_align, bits) = fmt.ok_or_else(|| bad("data chunk before fmt chunk"))?;
                if channels == 0 || channels > MAX_CHANNELS {
                    return Err(bad(&format!("bad channel count {channels}")));
                }
                if rate == 0 {
                    return Err(bad("sample rate is 0"));
                }
                let enc = wav_encoding(tag, bits, block_align, channels)?;
                let remaining = file_len - body;
                let mut data = size;
                if size == 0xFFFF_FFFF {
                    data = ds64_data.unwrap_or(remaining);
                }
                let data = data.min(remaining);
                let frame_bytes = (channels * enc.width()) as u64;
                return Ok(PcmSpec {
                    sample_rate: rate,
                    channels,
                    enc,
                    big_endian: false,
                    data_offset: body,
                    total_frames: data / frame_bytes,
                });
            }
            _ => {}
        }
        pos = body + size + (size & 1);
    }
}

fn wav_encoding(tag: u16, bits: u16, block_align: u16, channels: usize) -> Result<Enc, String> {
    let from_block = (block_align as usize) / channels;
    let bytes = if block_align as usize % channels == 0 && (1..=8).contains(&from_block) {
        from_block
    } else {
        (bits as usize).div_ceil(8)
    };
    match (tag, bytes) {
        (1, 1) => Ok(Enc::U8),
        (1, 2) => Ok(Enc::S16),
        (1, 3) => Ok(Enc::S24),
        (1, 4) => Ok(Enc::S32),
        (3, 4) => Ok(Enc::F32),
        (3, 8) => Ok(Enc::F64),
        (6, 1) => Ok(Enc::Alaw),
        (7, 1) => Ok(Enc::Ulaw),
        (1 | 3, _) => Err(err("UnsupportedFormat", format!("WAV sample size of {bits} bits in {bytes} bytes"))),
        _ => Err(err("UnsupportedFormat", format!("WAV format tag 0x{tag:04X}"))),
    }
}

fn read_exact<R: Read>(r: &mut R, buf: &mut [u8], kind: &str) -> Result<(), String> {
    r.read_exact(buf).map_err(|e| err(kind, e))
}

// ------------------------------------------------------------------------------------ AIFF

fn parse_aiff(r: &mut Reader, file_len: u64) -> Result<PcmSpec, String> {
    let bad = |m: &str| err("AiffError", m);
    let mut head = [0u8; 12];
    read_exact(r, &mut head, "AiffError")?;
    let aifc = &head[8..12] == b"AIFC";
    // channels, frames, bits, rate, encoding, big endian
    let mut comm: Option<(usize, u64, u16, u32, Enc, bool)> = None;
    let mut pos = 12u64;
    loop {
        if pos + 8 > file_len {
            return Err(bad(if comm.is_some() { "no SSND chunk" } else { "no COMM chunk" }));
        }
        r.seek(SeekFrom::Start(pos)).map_err(|e| err("AiffError", e))?;
        let mut ch = [0u8; 8];
        read_exact(r, &mut ch, "AiffError")?;
        let id = [ch[0], ch[1], ch[2], ch[3]];
        let size = u32be(&ch[4..8]) as u64;
        let body = pos + 8;
        match &id {
            b"COMM" => {
                let need = if aifc { 22 } else { 18 };
                if size < need {
                    return Err(bad("COMM chunk too short"));
                }
                let mut c = [0u8; 22];
                read_exact(r, &mut c[..need as usize], "AiffError")?;
                let channels = u16be(&c[0..2]) as usize;
                let frames = u32be(&c[2..6]) as u64;
                let bits = u16be(&c[6..8]);
                let rate = extended_to_rate(&c[8..18]);
                if channels == 0 || channels > MAX_CHANNELS {
                    return Err(bad(&format!("bad channel count {channels}")));
                }
                if rate == 0 {
                    return Err(bad("bad sample rate"));
                }
                let (enc, big) = if aifc { aifc_encoding(&c[18..22], bits)? } else { (aiff_pcm(bits)?, true) };
                comm = Some((channels, frames, bits, rate, enc, big));
            }
            b"SSND" => {
                let (channels, frames, _bits, rate, enc, big) = comm.ok_or_else(|| bad("SSND chunk before COMM chunk"))?;
                if size < 8 {
                    return Err(bad("SSND chunk too short"));
                }
                let mut s = [0u8; 8];
                read_exact(r, &mut s, "AiffError")?;
                let offset = u32be(&s[0..4]) as u64;
                let data_offset = body + 8 + offset;
                if data_offset > file_len {
                    return Err(bad("sample data starts past the end of the file"));
                }
                let in_chunk = (size - 8).saturating_sub(offset);
                let available = in_chunk.min(file_len - data_offset);
                let frame_bytes = (channels * enc.width()) as u64;
                return Ok(PcmSpec {
                    sample_rate: rate,
                    channels,
                    enc,
                    big_endian: big,
                    data_offset,
                    total_frames: frames.min(available / frame_bytes),
                });
            }
            _ => {}
        }
        pos = body + size + (size & 1);
    }
}

fn aiff_pcm(bits: u16) -> Result<Enc, String> {
    match bits {
        1..=8 => Ok(Enc::S8),
        9..=16 => Ok(Enc::S16),
        17..=24 => Ok(Enc::S24),
        25..=32 => Ok(Enc::S32),
        _ => Err(err("UnsupportedFormat", format!("AIFF sample size of {bits} bits"))),
    }
}

fn aifc_encoding(tag: &[u8], bits: u16) -> Result<(Enc, bool), String> {
    match tag {
        b"NONE" | b"twos" | b"in24" | b"in32" => Ok((aiff_pcm(bits)?, true)),
        b"sowt" => Ok((aiff_pcm(bits)?, false)),
        b"raw " => Ok((Enc::U8, true)),
        b"fl32" | b"FL32" => Ok((Enc::F32, true)),
        b"fl64" | b"FL64" => Ok((Enc::F64, true)),
        b"alaw" | b"ALAW" => Ok((Enc::Alaw, true)),
        b"ulaw" | b"ULAW" => Ok((Enc::Ulaw, true)),
        _ => Err(err("UnsupportedFormat", format!("AIFC compression {:?}", String::from_utf8_lossy(tag)))),
    }
}

/// An 80-bit IEEE extended number to a whole sample rate.
fn extended_to_rate(b: &[u8]) -> u32 {
    let exp = (u16be(&b[0..2]) & 0x7FFF) as i32;
    let mant = u64::from_be_bytes(b[2..10].try_into().unwrap());
    if exp == 0 || mant == 0 {
        return 0;
    }
    let value = mant as f64 * 2f64.powi(exp - 16383 - 63);
    if !(1.0..=4.0e9).contains(&value) {
        return 0;
    }
    value.round() as u32
}

// ------------------------------------------------------------------------------------ FLAC

fn read_flac(r: Reader, max_frames: u64) -> Result<Decoded, String> {
    let bad = |e: claxon::Error| err("FlacError", e);
    let mut reader = claxon::FlacReader::new(r).map_err(bad)?;
    let info = reader.streaminfo();
    let ch = info.channels as usize;
    if ch == 0 || ch > MAX_CHANNELS || info.sample_rate == 0 || !(1..=32).contains(&info.bits_per_sample) {
        return Err(err("FlacError", "bad stream info"));
    }
    let scale = 1.0 / (1u64 << (info.bits_per_sample - 1)) as f32;
    let declared = info.samples.filter(|&n| n > 0);
    if info.samples == Some(0) {
        return Err("empty file".to_string());
    }
    // Decode far enough for `max_frames`; the whole file only when the length is not in the header.
    if max_frames == 0 {
        if let Some(total) = declared {
            return Ok(Decoded { sample_rate: info.sample_rate, channels: ch, total_frames: total, samples: Vec::new() });
        }
    }
    let want_frames = declared.map_or(max_frames, |n| n.min(max_frames));
    let mut samples: Vec<f32> = Vec::with_capacity(want_frames.saturating_mul(ch as u64).min(PREALLOC_SAMPLES) as usize);
    let mut counted = 0u64;
    let mut first_error: Option<claxon::Error> = None;
    let mut blocks = reader.blocks();
    let mut buffer = Vec::new();
    loop {
        if declared.is_some() && counted >= want_frames {
            break;
        }
        match blocks.read_next_or_eof(buffer) {
            Ok(Some(block)) => {
                let dur = block.duration() as u64;
                let take = dur.min(want_frames.saturating_sub(counted)) as usize;
                for i in 0..take {
                    for c in 0..ch {
                        samples.push(block.channel(c as u32)[i] as f32 * scale);
                    }
                }
                counted += dur;
                buffer = block.into_buffer();
            }
            Ok(None) => break,
            Err(e) => {
                first_error = Some(e);
                break;
            }
        }
    }
    if samples.is_empty() {
        return match first_error {
            Some(e) => Err(err("FlacError", e)),
            None if declared.is_none() && counted == 0 => Err("empty file".to_string()),
            None => Err(err("FlacError", "no sample data")),
        };
    }
    let total = declared.unwrap_or(counted);
    Ok(Decoded { sample_rate: info.sample_rate, channels: ch, total_frames: total, samples })
}


// ------------------------------------------------------------------------------------ MP3

/// Reads MP3 with nanomp3 (a pure Rust port of minimp3). Its `Reader` skips ID3 tags, scans the
/// frame headers for the length, trims the encoder delay and padding from the LAME tag like
/// libsndfile does, and decodes only as far as asked.
fn read_mp3(mut r: Reader, max_frames: u64) -> Result<Decoded, String> {
    r.seek(SeekFrom::Start(0)).map_err(|e| err("Mp3Error", e))?;
    let mut reader = nanomp3::Reader::<_, f32>::new(r).map_err(|e| err("Mp3Error", e))?;
    let ch = match reader.channels() {
        Some(c) => c.num() as usize,
        None => return Err(err("Mp3Error", "no MPEG audio frames found")),
    };
    let total = reader.total_samples().unwrap_or(0);
    if total == 0 {
        return Err("empty file".to_string());
    }
    let want_frames = total.min(max_frames);
    let want_samples = want_frames.saturating_mul(ch as u64);
    let mut samples: Vec<f32> = Vec::with_capacity(want_samples.min(PREALLOC_SAMPLES) as usize);
    let mut chunk = vec![0f32; 1152 * 2 * 4];
    let mut first_error = None;
    while (samples.len() as u64) < want_samples {
        let room = ((want_samples - samples.len() as u64) as usize).min(chunk.len());
        match reader.read(&mut chunk[..room]) {
            Ok(0) => break,
            Ok(n) => samples.extend_from_slice(&chunk[..n]),
            Err(e) => {
                first_error = Some(e);
                break;
            }
        }
    }
    samples.truncate(samples.len() / ch * ch);
    if samples.is_empty() && want_samples > 0 {
        return Err(match first_error {
            Some(e) => err("Mp3Error", e),
            None => err("Mp3Error", "no audio decoded"),
        });
    }
    Ok(Decoded { sample_rate: reader.sample_rate(), channels: ch, total_frames: total, samples })
}
