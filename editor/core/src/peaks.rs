//! Waveform peaks for the timeline (docs/editor.md, part 1). For each sample a clip plays, the
//! min and max of the audio over runs of frames, at four zoom levels (64, 512, 4096 and 32768
//! frames a peak), one pair per channel.
//!
//! The audio is the sample after its edits, as the renderer cached it (`daw_edits/<name>_<key>.npz`;
//! the worker names the file in each render reply), or the source file for a sample with no edits
//! that is not cached yet. Peaks are kept in `%LOCALAPPDATA%\music-editor\cache\peaks\`, one file
//! per audio file, named by a hash of its path, size and modified time, so a changed file gets new
//! peaks and an unchanged one is never computed twice. A thread of its own computes them; the audio
//! thread and the UI never wait for it. When peaks land it calls the `notify` function.

use crossbeam_channel::{unbounded, Sender};
use memmap2::Mmap;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Frames a peak covers at each level, finest first. Each level is 8 times the one before, so
/// the timeline always finds a level with 1 to 8 peaks a pixel.
pub const LEVELS: [usize; 4] = [64, 512, 4096, 32768];

const MAGIC: &[u8; 4] = b"MPK1";
/// Bump when the peak math or the file layout changes: old cache files then get other names.
const FORMAT: u32 = 1;
/// Cache files not used for this long are deleted when the store starts.
const KEEP: Duration = Duration::from_secs(60 * 24 * 3600);

// ------------------------------------------------------------------ peak math

/// One channel of samples.
pub trait Chan {
    fn len(&self) -> usize;
    fn at(&self, i: usize) -> f32;
}

impl Chan for &[f32] {
    fn len(&self) -> usize {
        <[f32]>::len(self)
    }
    #[inline]
    fn at(&self, i: usize) -> f32 {
        self[i]
    }
}

/// Little-endian 32-bit floats in a byte slice (a memory-mapped .npy).
pub struct LeF32<'a>(pub &'a [u8]);

impl Chan for LeF32<'_> {
    fn len(&self) -> usize {
        self.0.len() / 4
    }
    #[inline]
    fn at(&self, i: usize) -> f32 {
        let b = &self.0[i * 4..i * 4 + 4];
        f32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }
}

/// One zoom level: `len` peaks of `spp` frames each, per channel. `data` holds, for channel c and
/// peak i, the min at `(c * len + i) * 2` and the max after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub spp: usize,
    pub len: usize,
    pub data: Vec<f32>,
}

impl Level {
    pub fn get(&self, ch: usize, i: usize) -> (f32, f32) {
        let o = (ch * self.len + i) * 2;
        (self.data[o], self.data[o + 1])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Peaks {
    pub sr: u32,
    pub frames: u64,
    pub channels: usize,
    /// Chop slices of the sample, as frame ranges `[start, end)` (empty without a chop edit).
    pub slices: Vec<[u64; 2]>,
    pub levels: Vec<Level>,
}

/// Peaks of the given channels (all the same length) at every level in `LEVELS`.
pub fn compute<C: Chan>(sr: u32, chans: &[C], slices: Vec<[u64; 2]>) -> Peaks {
    let frames = chans.first().map(|c| c.len()).unwrap_or(0);
    let nch = chans.len();
    let mut levels: Vec<Level> = Vec::with_capacity(LEVELS.len());
    // the finest level from the samples
    let spp = LEVELS[0];
    let len = frames.div_ceil(spp);
    let mut data = vec![0f32; nch * len * 2];
    for (c, ch) in chans.iter().enumerate() {
        for i in 0..len {
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for k in i * spp..((i + 1) * spp).min(frames) {
                let v = ch.at(k);
                // NaN would poison a whole run: treat it as silence
                let v = if v.is_nan() { 0.0 } else { v };
                lo = lo.min(v);
                hi = hi.max(v);
            }
            data[(c * len + i) * 2] = lo;
            data[(c * len + i) * 2 + 1] = hi;
        }
    }
    levels.push(Level { spp, len, data });
    // each coarser level from the one before
    for w in LEVELS.windows(2) {
        let ratio = w[1] / w[0];
        let prev = levels.last().unwrap();
        let len = prev.len.div_ceil(ratio);
        let mut data = vec![0f32; nch * len * 2];
        for c in 0..nch {
            for i in 0..len {
                let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                for k in i * ratio..((i + 1) * ratio).min(prev.len) {
                    let (a, b) = prev.get(c, k);
                    lo = lo.min(a);
                    hi = hi.max(b);
                }
                data[(c * len + i) * 2] = lo;
                data[(c * len + i) * 2 + 1] = hi;
            }
        }
        levels.push(Level { spp: w[1], len, data });
    }
    Peaks { sr, frames: frames as u64, channels: nch, slices, levels }
}

impl Peaks {
    /// The coarsest level that still has a peak for every `frames_per_pixel` frames or finer:
    /// the largest `spp` not above it (the finest level when even that is coarser).
    pub fn level_for(&self, frames_per_pixel: f64) -> usize {
        let mut best = 0;
        for (i, l) in self.levels.iter().enumerate() {
            if l.spp as f64 <= frames_per_pixel {
                best = i;
            }
        }
        best
    }

    /// Min and max per peak over all channels (stereo as one shape): `[min, max]` pairs.
    pub fn combined(&self, level: usize) -> Vec<f32> {
        let l = &self.levels[level.min(self.levels.len() - 1)];
        let mut out = Vec::with_capacity(l.len * 2);
        for i in 0..l.len {
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for c in 0..self.channels {
                let (a, b) = l.get(c, i);
                lo = lo.min(a);
                hi = hi.max(b);
            }
            out.push(lo);
            out.push(hi);
        }
        out
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&FORMAT.to_le_bytes());
        b.extend_from_slice(&self.sr.to_le_bytes());
        b.extend_from_slice(&self.frames.to_le_bytes());
        b.extend_from_slice(&(self.channels as u32).to_le_bytes());
        b.extend_from_slice(&(self.slices.len() as u32).to_le_bytes());
        b.extend_from_slice(&(self.levels.len() as u32).to_le_bytes());
        for s in &self.slices {
            b.extend_from_slice(&s[0].to_le_bytes());
            b.extend_from_slice(&s[1].to_le_bytes());
        }
        for l in &self.levels {
            b.extend_from_slice(&(l.spp as u32).to_le_bytes());
            b.extend_from_slice(&(l.len as u32).to_le_bytes());
            for v in &l.data {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        b
    }

    pub fn from_bytes(b: &[u8]) -> Result<Peaks, String> {
        let mut r = Reader { b, i: 0 };
        if r.take(4)? != MAGIC {
            return Err("not a peaks file".into());
        }
        if r.u32()? != FORMAT {
            return Err("peaks file of another format".into());
        }
        let sr = r.u32()?;
        let frames = r.u64()?;
        let channels = r.u32()? as usize;
        let ns = r.u32()? as usize;
        let nl = r.u32()? as usize;
        if channels == 0 || channels > 8 || nl != LEVELS.len() || ns > 1 << 20 {
            return Err("bad peaks header".into());
        }
        let mut slices = Vec::with_capacity(ns);
        for _ in 0..ns {
            slices.push([r.u64()?, r.u64()?]);
        }
        let mut levels = Vec::with_capacity(nl);
        for expect in LEVELS {
            let spp = r.u32()? as usize;
            let len = r.u32()? as usize;
            if spp != expect || len != (frames as usize).div_ceil(spp) {
                return Err("bad peaks level".into());
            }
            let bytes = r.take(channels * len * 2 * 4)?;
            let data = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            levels.push(Level { spp, len, data });
        }
        if r.i != b.len() {
            return Err("peaks file has extra bytes".into());
        }
        Ok(Peaks { sr, frames, channels, slices, levels })
    }
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.i + n > self.b.len() {
            return Err("peaks file ends early".into());
        }
        let s = &self.b[self.i..self.i + n];
        self.i += n;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
}

// ------------------------------------------------------------------ reading audio files

fn le16(b: &[u8], i: usize) -> Result<u16, String> {
    b.get(i..i + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| "file ends early".to_string())
}
fn le32(b: &[u8], i: usize) -> Result<u32, String> {
    b.get(i..i + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| "file ends early".to_string())
}
fn le64(b: &[u8], i: usize) -> Result<u64, String> {
    b.get(i..i + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap())).ok_or_else(|| "file ends early".to_string())
}

/// A stored (not compressed) entry of a zip file: where its bytes are.
struct ZipEntry {
    name: String,
    start: usize,
    size: usize,
}

/// The entries of a zip file made by `numpy.savez`: stored, with zip64 sizes.
fn zip_entries(b: &[u8]) -> Result<Vec<ZipEntry>, String> {
    // end of central directory: the last 0x06054b50 in the final 64 KB
    let from = b.len().saturating_sub(22 + 65535);
    let eocd = (from..=b.len().saturating_sub(22))
        .rev()
        .find(|&i| b.get(i..i + 4) == Some(&[0x50, 0x4b, 0x05, 0x06]))
        .ok_or("not a zip file")?;
    let (mut n, mut cd) = (le16(b, eocd + 10)? as u64, le32(b, eocd + 16)? as u64);
    if n == 0xFFFF || cd == 0xFFFF_FFFF {
        // zip64: the locator sits 20 bytes before, and points at the zip64 end record
        let loc = eocd.checked_sub(20).ok_or("bad zip64 locator")?;
        if le32(b, loc)? != 0x0706_4b50 {
            return Err("bad zip64 locator".into());
        }
        let rec = le64(b, loc + 8)? as usize;
        if le32(b, rec)? != 0x0606_4b50 {
            return Err("bad zip64 end record".into());
        }
        n = le64(b, rec + 32)?;
        cd = le64(b, rec + 48)?;
    }
    let mut out = vec![];
    let mut p = cd as usize;
    for _ in 0..n {
        if le32(b, p)? != 0x0201_4b50 {
            return Err("bad zip directory".into());
        }
        let method = le16(b, p + 10)?;
        let (mut csize, mut usize_, mut off) = (le32(b, p + 20)? as u64, le32(b, p + 24)? as u64, le32(b, p + 42)? as u64);
        let (nl, el, cl) = (le16(b, p + 28)? as usize, le16(b, p + 30)? as usize, le16(b, p + 32)? as usize);
        let name = String::from_utf8_lossy(b.get(p + 46..p + 46 + nl).ok_or("file ends early")?).to_string();
        // the zip64 extra holds, in this order, the values that did not fit in 32 bits
        let mut e = p + 46 + nl;
        let end = e + el;
        while e + 4 <= end {
            let (id, sz) = (le16(b, e)?, le16(b, e + 2)? as usize);
            if id == 1 {
                let mut q = e + 4;
                if usize_ == 0xFFFF_FFFF {
                    usize_ = le64(b, q)?;
                    q += 8;
                }
                if csize == 0xFFFF_FFFF {
                    csize = le64(b, q)?;
                    q += 8;
                }
                if off == 0xFFFF_FFFF {
                    off = le64(b, q)?;
                }
            }
            e += 4 + sz;
        }
        if method != 0 {
            return Err(format!("{name}: compressed .npz files are not supported"));
        }
        let lh = off as usize;
        if le32(b, lh)? != 0x0403_4b50 {
            return Err("bad zip entry".into());
        }
        let start = lh + 30 + le16(b, lh + 26)? as usize + le16(b, lh + 28)? as usize;
        if start + usize_ as usize > b.len() {
            return Err(format!("{name}: file ends early"));
        }
        out.push(ZipEntry { name, start, size: usize_ as usize });
        p += 46 + nl + el + cl;
    }
    Ok(out)
}

/// A `.npy` array: dtype text (`<f4`), shape, and where its data starts.
struct Npy {
    descr: String,
    shape: Vec<usize>,
    data: usize,
}

fn npy_header(b: &[u8]) -> Result<Npy, String> {
    if b.len() < 10 || &b[0..6] != b"\x93NUMPY" {
        return Err("not an .npy array".into());
    }
    let (hl, at) = if b[6] == 1 { (le16(b, 8)? as usize, 10) } else { (le32(b, 8)? as usize, 12) };
    let text = std::str::from_utf8(b.get(at..at + hl).ok_or("file ends early")?).map_err(|_| "bad .npy header")?;
    let after = |key: &str| -> Result<&str, String> {
        let i = text.find(key).ok_or_else(|| format!(".npy header has no {key}"))?;
        Ok(text[i + key.len()..].trim_start_matches([':', ' ']))
    };
    let descr = after("'descr'")?.trim_start_matches('\'').split('\'').next().unwrap_or("").to_string();
    if !after("'fortran_order'")?.starts_with("False") {
        return Err("Fortran-order arrays are not supported".into());
    }
    let sh = after("'shape'")?;
    let inner = sh.trim_start_matches('(').split(')').next().unwrap_or("");
    let shape = inner.split(',').filter(|s| !s.trim().is_empty()).map(|s| s.trim().parse::<usize>().map_err(|_| "bad .npy shape".to_string())).collect::<Result<Vec<_>, _>>()?;
    Ok(Npy { descr, shape, data: at + hl })
}

/// Peaks of the edited sample in a `.npz` from `daw_edits`: `x` (2, n) float32 and `slices` (k, 2).
fn compute_npz(path: &Path, sr: u32) -> Result<Peaks, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    // SAFETY: the renderer writes a cache file through a temp file and a rename; it is never
    // changed in place.
    let map = unsafe { Mmap::map(&f) }.map_err(|e| e.to_string())?;
    let entries = zip_entries(&map)?;
    let find = |n: &str| entries.iter().find(|e| e.name == n);
    let x = find("x.npy").ok_or("the .npz has no x array")?;
    let xb = &map[x.start..x.start + x.size];
    let h = npy_header(xb)?;
    if h.descr != "<f4" || h.shape.len() != 2 || h.shape[0] == 0 || h.shape[0] > 8 {
        return Err(format!("x is {} {:?}, expected float32 (channels, frames)", h.descr, h.shape));
    }
    let (nch, n) = (h.shape[0], h.shape[1]);
    if h.data + nch * n * 4 > xb.len() {
        return Err("x ends early".into());
    }
    let mut slices = vec![];
    if let Some(s) = find("slices.npy") {
        let sb = &map[s.start..s.start + s.size];
        let h = npy_header(sb)?;
        if h.descr == "<i8" && h.shape.len() == 2 && h.shape[1] == 2 && h.data + h.shape[0] * 16 <= sb.len() {
            for i in 0..h.shape[0] {
                let a = le64(sb, h.data + i * 16)?;
                let b = le64(sb, h.data + i * 16 + 8)?;
                slices.push([a, b]);
            }
        }
    }
    let chans: Vec<LeF32> = (0..nch).map(|c| LeF32(&xb[h.data + c * n * 4..h.data + (c + 1) * n * 4])).collect();
    Ok(compute(sr, &chans, slices))
}

/// Peaks of a PCM or float WAV file (8, 16, 24, 32-bit integer; 32 and 64-bit float). The first
/// two channels count.
fn compute_wav(path: &Path) -> Result<Peaks, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    // SAFETY: a sample library file is not written while it is read.
    let map = unsafe { Mmap::map(&f) }.map_err(|e| e.to_string())?;
    let b = &map[..];
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let (mut i, mut fmt) = (12usize, None);
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let size = le32(b, i + 4)? as usize;
        let body = i + 8;
        if id == b"fmt " {
            let mut tag = le16(b, body)?;
            let (ch, sr, bits) = (le16(b, body + 2)? as usize, le32(b, body + 4)?, le16(b, body + 14)? as usize);
            if tag == 0xFFFE && size >= 26 {
                tag = le16(b, body + 24)?; // WAVE_FORMAT_EXTENSIBLE: the sub-format's first two bytes
            }
            fmt = Some((tag, ch, sr, bits));
        } else if id == b"data" {
            let (tag, ch, sr, bits) = fmt.ok_or("data before fmt")?;
            let size = size.min(b.len() - body);
            let bytes = bits / 8;
            if ch == 0 || bytes == 0 || !((tag == 1 && matches!(bits, 8 | 16 | 24 | 32)) || (tag == 3 && matches!(bits, 32 | 64))) {
                return Err(format!("WAV format {tag}, {bits} bits is not supported"));
            }
            let frames = size / (bytes * ch);
            let data = &b[body..body + frames * bytes * ch];
            let nch = ch.min(2);
            let chans: Vec<Vec<f32>> = (0..nch)
                .map(|c| {
                    (0..frames)
                        .map(|k| {
                            let o = (k * ch + c) * bytes;
                            let s = &data[o..o + bytes];
                            match (tag, bits) {
                                (1, 8) => (s[0] as f32 - 128.0) / 128.0,
                                (1, 16) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
                                (1, 24) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8388608.0,
                                (1, _) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2147483648.0,
                                (_, 32) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                                _ => f64::from_le_bytes(s.try_into().unwrap()) as f32,
                            }
                        })
                        .collect()
                })
                .collect();
            let views: Vec<&[f32]> = chans.iter().map(|c| c.as_slice()).collect();
            return Ok(compute(sr, &views, vec![]));
        }
        i = body + size + (size & 1);
    }
    Err("no data chunk".into())
}

/// Peaks of an audio file: `.npz` (the renderer's edited samples, 48 kHz) or `.wav`.
pub fn compute_file(path: &Path) -> Result<Peaks, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "npz" => compute_npz(path, 48000),
        "wav" | "wave" => compute_wav(path),
        _ => Err(format!("{}: waveforms for .{ext} files are not supported", path.display())),
    }
}

// ------------------------------------------------------------------ the cache and the store

fn fnv64(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for p in parts {
        for &b in *p {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= 0xff; // a separator, so ("ab", "c") and ("a", "bc") differ
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// The cache name of an audio file: a hash of its path, size and modified time and the peak
/// format. `None` when the file can't be read.
pub fn asset_id(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let ns = m.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let p = path.to_string_lossy().to_lowercase().replace('\\', "/");
    Some(format!("{:016x}", fnv64(&[p.as_bytes(), &m.len().to_le_bytes(), &ns.to_le_bytes(), &FORMAT.to_le_bytes()])))
}

/// `%LOCALAPPDATA%\music-editor\cache\peaks`.
pub fn default_cache_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache"));
    base.join("music-editor").join("cache").join("peaks")
}

/// What the worker says about one song sample (the `samples` of a render reply).
#[derive(Clone, Debug)]
pub struct SampleFile {
    pub name: String,
    /// The edited sample the renderer cached, when it exists.
    pub file: Option<PathBuf>,
    /// The source file, when the sample comes from one.
    pub source: Option<PathBuf>,
    pub edits: usize,
}

impl SampleFile {
    /// The file that holds what the sample sounds like: the cached edited audio, else the source
    /// file when the sample has no edits and it is a WAV.
    pub fn audio(&self) -> Option<PathBuf> {
        if let Some(f) = self.file.as_ref().filter(|f| f.exists()) {
            return Some(f.clone());
        }
        let s = self.source.as_ref()?;
        let wav = s.extension().map(|e| e.to_string_lossy().to_lowercase() == "wav").unwrap_or(false);
        (self.edits == 0 && wav && s.exists()).then(|| s.clone())
    }

    /// The `samples` object of a render reply.
    pub fn from_reply(v: &Value) -> Vec<SampleFile> {
        let Some(o) = v.as_object() else { return vec![] };
        let path = |x: &Value| x.as_str().filter(|s| !s.is_empty()).map(PathBuf::from);
        o.iter()
            .map(|(name, s)| SampleFile { name: name.clone(), file: path(&s["file"]), source: path(&s["source"]), edits: s["edits"].as_u64().unwrap_or(0) as usize })
            .collect()
    }
}

#[derive(Default)]
struct State {
    version: u64,
    /// Sample name -> asset id.
    names: HashMap<String, String>,
    assets: HashMap<String, Arc<Peaks>>,
    /// Assets being computed, and assets that failed (kept so a bad file isn't tried every render).
    pending: HashSet<String>,
    failed: HashMap<String, String>,
}

/// Counters, for the tests and the status line.
#[derive(Default)]
pub struct Stats {
    pub computed: AtomicU64,
    pub disk_hits: AtomicU64,
}

type Notify = Box<dyn Fn() + Send + Sync>;

pub struct PeakStore {
    dir: PathBuf,
    state: Arc<Mutex<State>>,
    tx: Sender<(String, PathBuf)>,
    notify: Arc<Mutex<Option<Notify>>>,
    pub stats: Arc<Stats>,
}

impl PeakStore {
    /// A store caching in `dir`, with its computing thread. Cache files not used for 60 days are
    /// deleted by that thread first.
    pub fn new(dir: PathBuf) -> PeakStore {
        let (tx, rx) = unbounded::<(String, PathBuf)>();
        let state = Arc::new(Mutex::new(State::default()));
        let notify: Arc<Mutex<Option<Notify>>> = Arc::new(Mutex::new(None));
        let stats = Arc::new(Stats::default());
        let (st, nf, sts, d) = (state.clone(), notify.clone(), stats.clone(), dir.clone());
        let _ = std::thread::Builder::new().name("peaks".into()).spawn(move || {
            prune(&d);
            for (id, path) in rx {
                let r = load_or_compute(&d, &id, &path, &sts);
                {
                    let mut s = st.lock().unwrap();
                    s.pending.remove(&id);
                    match r {
                        Ok(p) => {
                            s.assets.insert(id, Arc::new(p));
                        }
                        Err(e) => {
                            eprintln!("peaks: {}: {e}", path.display());
                            s.failed.insert(id, e);
                        }
                    }
                    s.version += 1;
                }
                if let Some(f) = nf.lock().unwrap().as_ref() {
                    f();
                }
            }
        });
        PeakStore { dir, state, tx, notify, stats }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Call `f` each time the samples or their peaks change (from the computing thread when peaks land).
    pub fn set_notify(&self, f: Notify) {
        *self.notify.lock().unwrap() = Some(f);
    }

    /// The samples of the song as the worker last rendered it. Peaks already known stay; the rest
    /// are queued. Assets no sample uses any more are dropped from memory (their cache files stay).
    pub fn set_samples(&self, samples: &[SampleFile]) {
        let mut s = self.state.lock().unwrap();
        let mut names = HashMap::new();
        for f in samples {
            let Some(path) = f.audio() else { continue };
            let Some(id) = asset_id(&path) else { continue };
            names.insert(f.name.clone(), id.clone());
            if !s.assets.contains_key(&id) && !s.pending.contains(&id) && !s.failed.contains_key(&id) {
                s.pending.insert(id.clone());
                let _ = self.tx.send((id, path));
            }
        }
        let used: HashSet<&String> = names.values().collect();
        s.assets.retain(|k, _| used.contains(k));
        s.failed.retain(|k, _| used.contains(k));
        let changed = names != s.names;
        if changed {
            s.names = names;
            s.version += 1;
        }
        drop(s);
        if changed {
            self.fire();
        }
    }

    fn fire(&self) {
        if let Some(f) = self.notify.lock().unwrap().as_ref() {
            f();
        }
    }

    /// Forget every sample (a new song opened): its clips show plain blocks until its render.
    pub fn clear(&self) {
        let mut s = self.state.lock().unwrap();
        let changed = !s.names.is_empty();
        if changed {
            s.names.clear();
            s.assets.clear();
            s.version += 1;
        }
        drop(s);
        if changed {
            self.fire();
        }
    }

    pub fn version(&self) -> u64 {
        self.state.lock().unwrap().version
    }

    /// The peaks of a sample, when they are ready.
    pub fn peaks(&self, name: &str) -> Option<Arc<Peaks>> {
        let s = self.state.lock().unwrap();
        s.assets.get(s.names.get(name)?).cloned()
    }

    /// What the timeline needs to draw: per sample the asset id, and when ready its frames, rate,
    /// chop slices and the frames per peak of each level.
    pub fn info(&self) -> Value {
        let s = self.state.lock().unwrap();
        let mut samples = serde_json::Map::new();
        for (name, id) in &s.names {
            samples.insert(
                name.clone(),
                match s.assets.get(id) {
                    Some(p) => json!({"id": id, "ready": true, "frames": p.frames, "sr": p.sr, "slices": p.slices,
                                      "levels": p.levels.iter().map(|l| l.spp).collect::<Vec<_>>()}),
                    None => json!({"id": id, "ready": false}),
                },
            );
        }
        json!({"version": s.version, "samples": samples})
    }

    /// One level of an asset as little-endian f32 `[min, max]` pairs, stereo combined.
    pub fn data(&self, id: &str, level: usize) -> Option<Vec<u8>> {
        let p = self.state.lock().unwrap().assets.get(id).cloned()?;
        if level >= p.levels.len() {
            return None;
        }
        Some(p.combined(level).iter().flat_map(|v| v.to_le_bytes()).collect())
    }
}

fn cache_file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.peaks"))
}

/// The peaks from the cache, or computed from the audio file and cached.
fn load_or_compute(dir: &Path, id: &str, path: &Path, stats: &Stats) -> Result<Peaks, String> {
    let cf = cache_file(dir, id);
    if let Ok(bytes) = std::fs::read(&cf) {
        if let Ok(p) = Peaks::from_bytes(&bytes) {
            stats.disk_hits.fetch_add(1, Ordering::Relaxed);
            // touch it, so the cleanup keeps what is in use
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&cf) {
                let _ = f.set_modified(SystemTime::now());
            }
            return Ok(p);
        }
    }
    let p = compute_file(path)?;
    stats.computed.fetch_add(1, Ordering::Relaxed);
    if std::fs::create_dir_all(dir).is_ok() {
        // a temp file and a rename, so a reader never sees half a file
        let tmp = cf.with_extension("peaks.tmp");
        if std::fs::write(&tmp, p.to_bytes()).is_ok() {
            let _ = std::fs::rename(&tmp, &cf);
        }
    }
    Ok(p)
}

/// Delete cache files not used for 60 days.
fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok()).map(|d| d > KEEP).unwrap_or(false);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::bounded;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("me_peaks_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn peaks_of(l: &[f32], r: &[f32]) -> Peaks {
        compute(48000, &[l, r], vec![])
    }

    #[test]
    fn silence_has_zero_peaks_at_every_level() {
        let z = vec![0f32; 100_000];
        let p = peaks_of(&z, &z);
        assert_eq!(p.levels.len(), 4);
        for l in &p.levels {
            assert!(l.data.iter().all(|&v| v == 0.0), "level {}", l.spp);
            assert_eq!(l.len, 100_000usize.div_ceil(l.spp));
        }
    }

    #[test]
    fn full_scale_square_has_min_and_max_at_full_scale() {
        // 100 frames high, 100 low: every 64-frame run is all +1 or all -1 except where it crosses
        let x: Vec<f32> = (0..20_000).map(|i| if (i / 100) % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let p = peaks_of(&x, &x);
        let l0 = &p.levels[0];
        assert_eq!(l0.get(0, 0), (1.0, 1.0)); // frames 0..64: high
        assert_eq!(l0.get(0, 1), (-1.0, 1.0)); // frames 64..128: high, then low from 100
        assert_eq!(l0.get(1, 2), (-1.0, -1.0)); // frames 128..192: low
        // a run of 512 or more frames always holds both (the last, short run is all low)
        for l in &p.levels[1..] {
            for i in 0..l.len - 1 {
                assert_eq!(l.get(0, i), (-1.0, 1.0), "level {} peak {i}", l.spp);
            }
        }
    }

    #[test]
    fn sine_peaks_follow_the_amplitude_and_each_channel_keeps_its_own() {
        let n = 48_000;
        let l: Vec<f32> = (0..n).map(|i| 0.5 * (2.0 * std::f32::consts::PI * 100.0 * i as f32 / 48000.0).sin()).collect();
        let r: Vec<f32> = l.iter().map(|v| v * 0.5).collect();
        let p = peaks_of(&l, &r);
        // 100 Hz at 48 kHz is 480 frames a cycle: a 512-frame peak spans a whole cycle
        let lv = &p.levels[1];
        for i in 0..lv.len - 1 {
            let (lo, hi) = lv.get(0, i);
            assert!((hi - 0.5).abs() < 1e-3 && (lo + 0.5).abs() < 1e-3, "left {i}: {lo} {hi}");
            let (lo, hi) = lv.get(1, i);
            assert!((hi - 0.25).abs() < 1e-3 && (lo + 0.25).abs() < 1e-3, "right {i}: {lo} {hi}");
        }
        let c = p.combined(1);
        assert_eq!(c.len(), lv.len * 2);
        assert!((c[0] + 0.5).abs() < 1e-3 && (c[1] - 0.5).abs() < 1e-3); // combined: the louder channel
    }

    #[test]
    fn coarse_levels_are_the_min_and_max_of_the_finer_ones() {
        // a ramp with one spike
        let mut x: Vec<f32> = (0..70_001).map(|i| (i as f32 / 70_001.0) - 0.5).collect();
        x[40_000] = 0.99;
        x[1] = -0.99;
        let p = peaks_of(&x, &x);
        for (k, l) in p.levels.iter().enumerate() {
            // brute force from the samples
            for i in [0, l.len / 2, l.len - 1] {
                let s = &x[i * l.spp..((i + 1) * l.spp).min(x.len())];
                let lo = s.iter().cloned().fold(f32::INFINITY, f32::min);
                let hi = s.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
                assert_eq!(l.get(0, i), (lo, hi), "level {k} peak {i}");
            }
        }
        assert_eq!(p.levels[3].len, 3); // 70001 frames, 32768 a peak
        assert_eq!(p.levels[3].get(0, 1).1, 0.99);
    }

    #[test]
    fn level_for_takes_the_coarsest_level_that_is_not_coarser_than_a_pixel() {
        let p = peaks_of(&[0.0; 1000], &[0.0; 1000]);
        assert_eq!(p.level_for(10.0), 0);
        assert_eq!(p.level_for(64.0), 0);
        assert_eq!(p.level_for(511.0), 0);
        assert_eq!(p.level_for(512.0), 1);
        assert_eq!(p.level_for(3000.0), 1);
        assert_eq!(p.level_for(4096.0), 2);
        assert_eq!(p.level_for(1e9), 3);
    }

    #[test]
    fn short_and_empty_audio_make_peaks_too() {
        let p = peaks_of(&[0.25, -0.5, 0.1], &[0.0, 0.0, 0.0]);
        assert_eq!(p.levels[0].len, 1);
        assert_eq!(p.levels[0].get(0, 0), (-0.5, 0.25));
        assert_eq!(p.levels[3].len, 1);
        let e = peaks_of(&[], &[]);
        assert!(e.levels.iter().all(|l| l.len == 0));
        assert!(e.combined(0).is_empty());
    }

    #[test]
    fn peaks_survive_the_cache_file_format() {
        let x: Vec<f32> = (0..5000).map(|i| (i as f32 * 0.01).sin()).collect();
        let mut p = peaks_of(&x, &x);
        p.slices = vec![[0, 2500], [2500, 5000]];
        let q = Peaks::from_bytes(&p.to_bytes()).unwrap();
        assert_eq!(p, q);
        let mut bad = p.to_bytes();
        bad.truncate(bad.len() - 3);
        assert!(Peaks::from_bytes(&bad).is_err());
        assert!(Peaks::from_bytes(b"nope").is_err());
    }

    /// A real `numpy.savez` file (np.savez(f, x=float32 (2, 200) ramp, slices=int64 [[0,100],[100,200]]))
    /// holds zip64 sizes, which the reader has to follow.
    #[test]
    fn reads_a_numpy_npz() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/ramp.npz");
        let k = compute_file(&p).unwrap();
        assert_eq!((k.sr, k.frames, k.channels), (48000, 200, 2));
        assert_eq!(k.slices, vec![[0, 100], [100, 200]]);
        // left channel i/200, right channel -i/200
        let l = &k.levels[0];
        assert_eq!(l.len, 4);
        assert!((l.get(0, 0).0 - 0.0).abs() < 1e-6 && (l.get(0, 0).1 - 63.0 / 200.0).abs() < 1e-6);
        assert!((l.get(1, 3).0 + 199.0 / 200.0).abs() < 1e-6);
        assert!(k.combined(3)[1] > 0.99 - 1e-3); // left max
    }

    fn write_wav16(path: &Path, frames: &[i16], ch: u16) {
        let data: Vec<u8> = frames.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&ch.to_le_bytes());
        b.extend_from_slice(&44100u32.to_le_bytes());
        b.extend_from_slice(&(44100 * 2 * ch as u32).to_le_bytes());
        b.extend_from_slice(&(2 * ch).to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn reads_wav_files_mono_and_stereo() {
        let d = temp("wav");
        let m = d.join("m.wav");
        write_wav16(&m, &[0, 16384, -32768, 8192], 1);
        let p = compute_file(&m).unwrap();
        assert_eq!((p.sr, p.frames, p.channels), (44100, 4, 1));
        assert_eq!(p.levels[0].get(0, 0), (-1.0, 0.5));
        let s = d.join("s.wav");
        write_wav16(&s, &[16384, 0, 0, -16384], 2);
        let p = compute_file(&s).unwrap();
        assert_eq!((p.frames, p.channels), (2, 2));
        assert_eq!(p.levels[0].get(0, 0), (0.0, 0.5));
        assert_eq!(p.levels[0].get(1, 0), (-0.5, 0.0));
        assert!(compute_file(&d.join("x.mp3")).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn wait_ready(rx: &crossbeam_channel::Receiver<()>, store: &PeakStore, name: &str) -> Arc<Peaks> {
        for _ in 0..200 {
            if let Some(p) = store.peaks(name) {
                return p;
            }
            let _ = rx.recv_timeout(Duration::from_millis(50));
        }
        panic!("peaks for {name} did not arrive");
    }

    fn sample(name: &str, p: &Path) -> SampleFile {
        SampleFile { name: name.into(), file: None, source: Some(p.to_path_buf()), edits: 0 }
    }

    #[test]
    fn cache_misses_then_hits_then_rebuilds_when_the_file_changes() {
        let d = temp("cache");
        let wav = d.join("kick.wav");
        write_wav16(&wav, &[0, 1000, -2000, 3000], 1);
        let cache = d.join("cache");

        // first run: a miss, computed and written
        let store = PeakStore::new(cache.clone());
        let (tx, rx) = bounded(64);
        store.set_notify(Box::new(move || {
            let _ = tx.try_send(());
        }));
        let v0 = store.version();
        store.set_samples(&[sample("kick", &wav)]);
        let p1 = wait_ready(&rx, &store, "kick");
        assert_eq!((store.stats.computed.load(Ordering::Relaxed), store.stats.disk_hits.load(Ordering::Relaxed)), (1, 0));
        assert!(store.version() > v0);
        let id1 = asset_id(&wav).unwrap();
        assert!(cache.join(format!("{id1}.peaks")).exists());
        // the same file again: nothing is queued
        store.set_samples(&[sample("kick", &wav)]);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(store.stats.computed.load(Ordering::Relaxed), 1);

        // a new store (the app restarted): a hit from disk, no compute
        let store2 = PeakStore::new(cache.clone());
        let (tx2, rx2) = bounded(64);
        store2.set_notify(Box::new(move || {
            let _ = tx2.try_send(());
        }));
        store2.set_samples(&[sample("kick", &wav)]);
        let p2 = wait_ready(&rx2, &store2, "kick");
        assert_eq!((store2.stats.computed.load(Ordering::Relaxed), store2.stats.disk_hits.load(Ordering::Relaxed)), (0, 1));
        assert_eq!(*p1, *p2);

        // the file changes (new size): new id, a miss, new peaks
        write_wav16(&wav, &[0, 1000, -2000, 3000, 32767, 5], 1);
        let id2 = asset_id(&wav).unwrap();
        assert_ne!(id1, id2);
        store2.set_samples(&[sample("kick", &wav)]);
        for _ in 0..100 {
            if store2.peaks("kick").map(|p| p.frames) == Some(6) {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        assert_eq!(store2.peaks("kick").unwrap().frames, 6);
        assert_eq!(store2.stats.computed.load(Ordering::Relaxed), 1);
        assert!(cache.join(format!("{id2}.peaks")).exists());

        // same size, other modified time: also a new id
        let before = asset_id(&wav).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&wav).unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(5)).unwrap();
        drop(f);
        assert_ne!(before, asset_id(&wav).unwrap());

        // a damaged cache file is computed again
        let id3 = asset_id(&wav).unwrap();
        std::fs::write(cache.join(format!("{id3}.peaks")), b"junk").unwrap();
        let store3 = PeakStore::new(cache.clone());
        let (tx3, rx3) = bounded(64);
        store3.set_notify(Box::new(move || {
            let _ = tx3.try_send(());
        }));
        store3.set_samples(&[sample("kick", &wav)]);
        wait_ready(&rx3, &store3, "kick");
        assert_eq!(store3.stats.computed.load(Ordering::Relaxed), 1);
        assert!(Peaks::from_bytes(&std::fs::read(cache.join(format!("{id3}.peaks"))).unwrap()).is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_new_song_clears_the_samples_and_a_bad_file_is_not_retried() {
        let d = temp("clear");
        let wav = d.join("a.wav");
        write_wav16(&wav, &[1, 2, 3], 1);
        let bad = d.join("b.wav");
        std::fs::write(&bad, b"not a wav").unwrap();
        let store = PeakStore::new(d.join("cache"));
        let (tx, rx) = bounded(64);
        store.set_notify(Box::new(move || {
            let _ = tx.try_send(());
        }));
        store.set_samples(&[sample("a", &wav), sample("b", &bad)]);
        wait_ready(&rx, &store, "a");
        for _ in 0..100 {
            if store.info()["samples"]["b"]["ready"] == json!(false) && store.state.lock().unwrap().failed.len() == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let info = store.info();
        assert_eq!(info["samples"]["a"]["ready"], json!(true));
        assert_eq!(info["samples"]["a"]["frames"], json!(3));
        assert_eq!(info["samples"]["b"]["ready"], json!(false));
        let n = store.version();
        store.set_samples(&[sample("a", &wav), sample("b", &bad)]); // nothing new
        assert_eq!(store.version(), n);
        assert_eq!(store.data(info["samples"]["a"]["id"].as_str().unwrap(), 0).unwrap().len(), 8);
        store.clear();
        assert!(store.peaks("a").is_none());
        assert_eq!(store.info()["samples"].as_object().unwrap().len(), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_audio_comes_from_the_cached_edit_or_an_unedited_wav_source() {
        let d = temp("pick");
        let npz = d.join("x.npz");
        let wav = d.join("s.wav");
        std::fs::write(&wav, b"x").unwrap();
        let mk = |file: Option<&Path>, edits| SampleFile { name: "s".into(), file: file.map(Path::to_path_buf), source: Some(wav.clone()), edits };
        assert_eq!(mk(None, 0).audio(), Some(wav.clone()));
        assert_eq!(mk(None, 2).audio(), None); // edited, not rendered yet: plain block
        assert_eq!(mk(Some(&npz), 0).audio(), Some(wav.clone())); // the file named is not there
        std::fs::write(&npz, b"x").unwrap();
        assert_eq!(mk(Some(&npz), 2).audio(), Some(npz.clone()));
        let reply = json!({"kick": {"file": null, "source": "C:/k.wav", "edits": 1}, "bass": {"file": "C:/b.npz", "source": null, "edits": 3}});
        let mut v = SampleFile::from_reply(&reply);
        v.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!((v[0].name.as_str(), v[0].file.is_some(), v[0].source.is_none(), v[0].edits), ("bass", true, true, 3));
        assert_eq!((v[1].file.is_none(), v[1].source.is_some()), (true, true));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn old_cache_files_are_pruned() {
        let d = temp("prune");
        let old = d.join("old.peaks");
        let new = d.join("new.peaks");
        std::fs::write(&old, b"1").unwrap();
        std::fs::write(&new, b"2").unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&old).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(61 * 24 * 3600)).unwrap();
        drop(f);
        prune(&d);
        assert!(!old.exists() && new.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
