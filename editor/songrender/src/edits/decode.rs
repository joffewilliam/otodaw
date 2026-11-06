//! Sample sources that are not WAV: MP3 (nanomp3, a port of minimp3, with the encoder delay and
//! padding trimmed as libsndfile's mpg123 does) and AIFF / AIFF-C (PCM, `sowt`, `fl32`).
//!
//! Each returns planar channels as float and the file's rate; `samples::load_audio` takes it on
//! from there (mono to both sides, rate to 48 kHz) as for a WAV.

/// The file's format from its first bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Wav,
    Aiff,
    Mp3,
}

pub fn kind(head: &[u8]) -> Option<Kind> {
    if head.len() >= 4 && (&head[..4] == b"RIFF" || &head[..4] == b"RF64" || &head[..4] == b"BW64") {
        return Some(Kind::Wav);
    }
    if head.len() >= 12 && &head[..4] == b"FORM" && (&head[8..12] == b"AIFF" || &head[8..12] == b"AIFC") {
        return Some(Kind::Aiff);
    }
    if nanomp3::detect(head) {
        return Some(Kind::Mp3);
    }
    None
}

/// Planar channels and the rate.
pub type Decoded = (Vec<Vec<f32>>, u32);

pub fn mp3(data: &[u8]) -> Result<Decoded, String> {
    let d = nanomp3::decode_all::<f32>(data);
    let ch = d.channels.map(|c| c.num() as usize).ok_or("MP3: no audio (or it switches between mono and stereo)")?;
    if d.format_changed {
        return Err("MP3: the rate or layer changes partway".into());
    }
    let n = d.samples.len() / ch;
    let out = (0..ch).map(|c| (0..n).map(|i| d.samples[i * ch + c]).collect()).collect();
    Ok((out, d.sample_rate))
}

/// An 80-bit IEEE extended float (the AIFF sample rate).
fn extended(b: &[u8]) -> f64 {
    let exp = (((b[0] as i32) & 0x7f) << 8 | b[1] as i32) - 16383;
    let mant = u64::from_be_bytes(b[2..10].try_into().unwrap());
    let v = mant as f64 * 2f64.powi(exp - 63);
    if b[0] & 0x80 != 0 {
        -v
    } else {
        v
    }
}

pub fn aiff(data: &[u8]) -> Result<Decoded, String> {
    let bad = |w: &str| format!("AIFF: {w}");
    let aifc = &data[8..12] == b"AIFC";
    let mut i = 12;
    let mut comm: Option<(usize, usize, usize, f64, [u8; 4])> = None;
    let mut ssnd: Option<&[u8]> = None;
    while i + 8 <= data.len() {
        let id = &data[i..i + 4];
        let size = u32::from_be_bytes(data[i + 4..i + 8].try_into().unwrap()) as usize;
        let body = data.get(i + 8..(i + 8 + size).min(data.len())).ok_or_else(|| bad("truncated chunk"))?;
        if id == b"COMM" {
            if body.len() < 18 {
                return Err(bad("short COMM chunk"));
            }
            let ch = i16::from_be_bytes([body[0], body[1]]).max(0) as usize;
            let frames = u32::from_be_bytes(body[2..6].try_into().unwrap()) as usize;
            let bits = i16::from_be_bytes([body[6], body[7]]).max(0) as usize;
            let rate = extended(&body[8..18]);
            let comp = if aifc && body.len() >= 22 { body[18..22].try_into().unwrap() } else { *b"NONE" };
            comm = Some((ch, frames, bits, rate, comp));
        } else if id == b"SSND" {
            if body.len() < 8 {
                return Err(bad("short SSND chunk"));
            }
            let off = u32::from_be_bytes(body[0..4].try_into().unwrap()) as usize;
            ssnd = Some(body.get(8 + off..).unwrap_or(&[]));
        }
        i += 8 + size + (size & 1);
    }
    let (ch, frames, bits, rate, comp) = comm.ok_or_else(|| bad("no COMM chunk"))?;
    let raw = ssnd.ok_or_else(|| bad("no SSND chunk"))?;
    if ch == 0 {
        return Err(bad("no channels"));
    }
    let (bytes, little, float) = match &comp {
        b"NONE" | b"twos" => ((bits + 7) / 8, false, false),
        b"sowt" => ((bits + 7) / 8, true, false),
        b"fl32" | b"FL32" => (4, false, true),
        c => return Err(bad(&format!("compression '{}' is not supported", String::from_utf8_lossy(c)))),
    };
    if bytes == 0 || bytes > 4 {
        return Err(bad(&format!("{bits}-bit samples are not supported")));
    }
    let n = frames.min(raw.len() / (bytes * ch));
    let scale = 1.0 / (1u64 << (bytes * 8 - 1)) as f64;
    let read = |k: usize| -> f32 {
        let s = &raw[k * bytes..(k + 1) * bytes];
        if float {
            return f32::from_be_bytes(s.try_into().unwrap());
        }
        // the sample as a signed number of `bytes` bytes, as libsndfile scales it
        let mut v: i64 = 0;
        for j in 0..bytes {
            let b = if little { s[bytes - 1 - j] } else { s[j] };
            v = (v << 8) | b as i64;
        }
        let shift = 64 - 8 * bytes;
        v = (v << shift) >> shift;
        (v as f64 * scale) as f32
    };
    let out = (0..ch).map(|c| (0..n).map(|f| read(f * ch + c)).collect()).collect();
    Ok((out, rate.round() as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aiff_pcm16() {
        let mut d = b"FORM\0\0\0\0AIFF".to_vec();
        d.extend_from_slice(b"COMM");
        d.extend_from_slice(&18u32.to_be_bytes());
        d.extend_from_slice(&2i16.to_be_bytes());
        d.extend_from_slice(&2u32.to_be_bytes());
        d.extend_from_slice(&16i16.to_be_bytes());
        // 44100 as an 80-bit extended float
        d.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        d.extend_from_slice(b"SSND");
        d.extend_from_slice(&16u32.to_be_bytes());
        d.extend_from_slice(&[0; 8]);
        for v in [16384i16, -16384, 32767, -32768] {
            d.extend_from_slice(&v.to_be_bytes());
        }
        assert_eq!(kind(&d), Some(Kind::Aiff));
        let (ch, rate) = aiff(&d).unwrap();
        assert_eq!(rate, 44100);
        assert_eq!(ch[0], vec![0.5, 32767.0 / 32768.0]);
        assert_eq!(ch[1], vec![-0.5, -1.0]);
    }
}
