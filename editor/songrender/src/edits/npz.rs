//! The edit cache files: NumPy `.npz` as `edit.py` writes them (`np.savez(f, x=<float32 (2, n)>,
//! slices=<int64 (k, 2)>)`), read and written here so the Python and Rust editors share one cache.
//! An `.npz` is a zip of `.npy` files, stored without compression; NumPy writes zip64 records,
//! which the reader follows.

use std::io::Write;
use std::path::Path;

/// One cached sample: planar stereo and the slices.
pub struct Cached {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub slices: Vec<(usize, usize)>,
}

fn u16le(b: &[u8], i: usize) -> Result<u16, String> {
    b.get(i..i + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| "npz: truncated".to_string())
}

fn u32le(b: &[u8], i: usize) -> Result<u32, String> {
    b.get(i..i + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| "npz: truncated".to_string())
}

fn u64le(b: &[u8], i: usize) -> Result<u64, String> {
    b.get(i..i + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap())).ok_or_else(|| "npz: truncated".to_string())
}

/// The stored entries of a zip file: (name, data).
fn zip_entries(b: &[u8]) -> Result<Vec<(String, &[u8])>, String> {
    // end of central directory: the last "PK\5\6" with room for its 22 bytes
    let mut e = None;
    if b.len() >= 22 {
        let lo = b.len().saturating_sub(22 + 65535);
        for i in (lo..=b.len() - 22).rev() {
            if b[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
                e = Some(i);
                break;
            }
        }
    }
    let e = e.ok_or("npz: not a zip file")?;
    let mut count = u16le(b, e + 10)? as u64;
    let mut cd = u32le(b, e + 16)? as u64;
    if count == 0xffff || cd == 0xffff_ffff {
        // zip64 end of central directory locator, 20 bytes before
        let loc = e.checked_sub(20).ok_or("npz: bad zip64 locator")?;
        if u32le(b, loc)? != 0x0706_4b50 {
            return Err("npz: bad zip64 locator".into());
        }
        let rec = u64le(b, loc + 8)? as usize;
        if u32le(b, rec)? != 0x0606_4b50 {
            return Err("npz: bad zip64 record".into());
        }
        count = u64le(b, rec + 32)?;
        cd = u64le(b, rec + 48)?;
    }
    let mut out = vec![];
    let mut p = cd as usize;
    for _ in 0..count {
        if u32le(b, p)? != 0x0201_4b50 {
            return Err("npz: bad central directory".into());
        }
        let method = u16le(b, p + 10)?;
        let mut csize = u32le(b, p + 20)? as u64;
        let mut usize_ = u32le(b, p + 24)? as u64;
        let nlen = u16le(b, p + 28)? as usize;
        let xlen = u16le(b, p + 30)? as usize;
        let clen = u16le(b, p + 32)? as usize;
        let mut off = u32le(b, p + 42)? as u64;
        let name = String::from_utf8_lossy(b.get(p + 46..p + 46 + nlen).ok_or("npz: truncated")?).into_owned();
        // zip64 extra field: the 64-bit values of the fields that read 0xffffffff, in order
        let mut x = p + 46 + nlen;
        let xend = x + xlen;
        while x + 4 <= xend {
            let id = u16le(b, x)?;
            let sz = u16le(b, x + 2)? as usize;
            if id == 1 {
                let mut q = x + 4;
                if usize_ == 0xffff_ffff {
                    usize_ = u64le(b, q)?;
                    q += 8;
                }
                if csize == 0xffff_ffff {
                    csize = u64le(b, q)?;
                    q += 8;
                }
                if off == 0xffff_ffff {
                    off = u64le(b, q)?;
                }
            }
            x += 4 + sz;
        }
        if method != 0 {
            return Err(format!("npz: entry {name} is compressed (method {method}); the edit cache stores entries"));
        }
        if csize != usize_ {
            return Err(format!("npz: entry {name}: sizes differ"));
        }
        let lh = off as usize;
        if u32le(b, lh)? != 0x0403_4b50 {
            return Err("npz: bad local header".into());
        }
        let start = lh + 30 + u16le(b, lh + 26)? as usize + u16le(b, lh + 28)? as usize;
        let data = b.get(start..start + csize as usize).ok_or("npz: truncated entry")?;
        out.push((name, data));
        p = xend + clen;
    }
    Ok(out)
}

/// A parsed `.npy`: dtype descr, C or Fortran order, shape, data bytes.
struct Npy<'a> {
    descr: String,
    fortran: bool,
    shape: Vec<usize>,
    data: &'a [u8],
}

fn parse_npy(b: &[u8]) -> Result<Npy<'_>, String> {
    if b.len() < 10 || &b[..6] != b"\x93NUMPY" {
        return Err("npy: bad magic".into());
    }
    let (hlen, hstart) = match b[6] {
        1 => (u16le(b, 8)? as usize, 10),
        2 | 3 => (u32le(b, 8)? as usize, 12),
        v => return Err(format!("npy: version {v} not known")),
    };
    let h = std::str::from_utf8(b.get(hstart..hstart + hlen).ok_or("npy: truncated header")?).map_err(|_| "npy: header is not text")?;
    let field = |k: &str| -> Result<String, String> {
        let i = h.find(&format!("'{k}'")).ok_or_else(|| format!("npy: no {k}"))?;
        Ok(h[i + k.len() + 2..].trim_start().trim_start_matches(':').trim_start().to_string())
    };
    let d = field("descr")?;
    let descr = d.trim_start_matches('\'').split('\'').next().unwrap_or("").to_string();
    let fortran = field("fortran_order")?.starts_with("True");
    let s = field("shape")?;
    let inner = s.trim_start_matches('(').split(')').next().unwrap_or("");
    let shape = inner.split(',').map(|t| t.trim()).filter(|t| !t.is_empty()).map(|t| t.parse::<usize>().map_err(|_| format!("npy: bad shape {s}"))).collect::<Result<Vec<_>, _>>()?;
    Ok(Npy { descr, fortran, shape, data: &b[hstart + hlen..] })
}

fn npy_bytes(descr: &str, shape: &[usize], data: &[u8]) -> Vec<u8> {
    let sh = match shape.len() {
        1 => format!("({},)", shape[0]),
        _ => format!("({})", shape.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(", ")),
    };
    let mut h = format!("{{'descr': '{descr}', 'fortran_order': False, 'shape': {sh}, }}");
    // NumPy pads the header with spaces and a newline to a multiple of 64 bytes
    let total = 10 + h.len() + 1;
    let pad = (64 - total % 64) % 64;
    h.push_str(&" ".repeat(pad));
    h.push('\n');
    let mut out = Vec::with_capacity(10 + h.len() + data.len());
    out.extend_from_slice(b"\x93NUMPY\x01\x00");
    out.extend_from_slice(&(h.len() as u16).to_le_bytes());
    out.extend_from_slice(h.as_bytes());
    out.extend_from_slice(data);
    out
}

fn stereo_of(x: &Npy<'_>) -> Result<[Vec<f32>; 2], String> {
    if x.descr != "<f4" || x.shape.len() != 2 || x.shape[0] != 2 {
        return Err(format!("{} {:?}, not float32 (2, n)", x.descr, x.shape));
    }
    let n = x.shape[1];
    if x.data.len() < 8 * n {
        return Err("truncated".into());
    }
    let f = |i: usize| f32::from_le_bytes(x.data[4 * i..4 * i + 4].try_into().unwrap());
    Ok(if x.fortran {
        [(0..n).map(|i| f(2 * i)).collect(), (0..n).map(|i| f(2 * i + 1)).collect()]
    } else {
        [(0..n).map(f).collect(), (0..n).map(|i| f(n + i)).collect()]
    })
}

/// A `.npy` of float32 (2, n) as planar stereo (the plugin stem cache).
pub fn stereo_from_npy(b: &[u8]) -> Result<[Vec<f32>; 2], String> {
    stereo_of(&parse_npy(b)?)
}

/// Write planar stereo as a `.npy` of float32 (2, n).
pub fn write_npy_stereo(path: &Path, left: &[f32], right: &[f32]) -> Result<(), String> {
    let mut d = Vec::with_capacity(8 * left.len());
    for v in left.iter().chain(right) {
        d.extend_from_slice(&v.to_le_bytes());
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    std::fs::write(path, npy_bytes("<f4", &[2, left.len()], &d)).map_err(|e| format!("{}: {e}", path.display()))
}

/// Read an edit cache file.
pub fn read(path: &Path) -> Result<Cached, String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let ents = zip_entries(&b).map_err(|e| format!("{}: {e}", path.display()))?;
    let get = |n: &str| ents.iter().find(|(k, _)| k == n).map(|(_, d)| *d).ok_or_else(|| format!("{}: no {n}", path.display()));
    let [left, right] = stereo_of(&parse_npy(get("x.npy")?)?).map_err(|e| format!("{}: x is {e}", path.display()))?;
    let s = parse_npy(get("slices.npy")?)?;
    if s.descr != "<i8" || s.shape.len() != 2 || s.shape[1] != 2 {
        return Err(format!("{}: slices is {} {:?}, not int64 (k, 2)", path.display(), s.descr, s.shape));
    }
    let k = s.shape[0];
    if s.data.len() < 16 * k {
        return Err(format!("{}: slices are truncated", path.display()));
    }
    let g = |i: usize| i64::from_le_bytes(s.data[8 * i..8 * i + 8].try_into().unwrap()).max(0) as usize;
    let slices = (0..k).map(|i| if s.fortran { (g(i), g(k + i)) } else { (g(2 * i), g(2 * i + 1)) }).collect();
    Ok(Cached { left, right, slices })
}

/// Write an edit cache file: a temporary `.tmp.npz` beside it, then renamed (as edit.py does).
pub fn write(path: &Path, left: &[f32], right: &[f32], slices: &[(usize, usize)]) -> Result<(), String> {
    let n = left.len();
    let mut xd = Vec::with_capacity(8 * n);
    for v in left.iter().chain(right) {
        xd.extend_from_slice(&v.to_le_bytes());
    }
    let mut sd = Vec::with_capacity(16 * slices.len());
    for (a, b) in slices {
        sd.extend_from_slice(&(*a as i64).to_le_bytes());
        sd.extend_from_slice(&(*b as i64).to_le_bytes());
    }
    let files = [("x.npy", npy_bytes("<f4", &[2, n], &xd)), ("slices.npy", npy_bytes("<i8", &[slices.len(), 2], &sd))];
    let mut zip: Vec<u8> = vec![];
    let mut central: Vec<u8> = vec![];
    for (name, data) in &files {
        if data.len() >= u32::MAX as usize {
            return Err(format!("{}: a sample of {} frames is too long for the edit cache", path.display(), n));
        }
        let crc = crc32fast::hash(data);
        let off = zip.len() as u32;
        let hdr = |sig: u32, central_dir: bool| {
            let mut h = vec![];
            h.extend_from_slice(&sig.to_le_bytes());
            if central_dir {
                h.extend_from_slice(&20u16.to_le_bytes()); // made by
            }
            h.extend_from_slice(&20u16.to_le_bytes()); // needed
            h.extend_from_slice(&0u16.to_le_bytes()); // flags
            h.extend_from_slice(&0u16.to_le_bytes()); // stored
            h.extend_from_slice(&0u16.to_le_bytes()); // time
            h.extend_from_slice(&0x21u16.to_le_bytes()); // date 1980-01-01
            h.extend_from_slice(&crc.to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(data.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes()); // extra
            if central_dir {
                h.extend_from_slice(&0u16.to_le_bytes()); // comment
                h.extend_from_slice(&0u16.to_le_bytes()); // disk
                h.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
                h.extend_from_slice(&0u32.to_le_bytes()); // external attributes
                h.extend_from_slice(&off.to_le_bytes());
            }
            h.extend_from_slice(name.as_bytes());
            h
        };
        let local = hdr(0x0403_4b50, false);
        let cent = hdr(0x0201_4b50, true);
        zip.extend_from_slice(&local);
        zip.extend_from_slice(data);
        central.extend_from_slice(&cent);
        if zip.len() >= u32::MAX as usize {
            return Err(format!("{}: too long for the edit cache", path.display()));
        }
    }
    let cd_off = zip.len() as u32;
    zip.extend_from_slice(&central);
    zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    zip.extend_from_slice(&[0, 0, 0, 0]);
    zip.extend_from_slice(&(files.len() as u16).to_le_bytes());
    zip.extend_from_slice(&(files.len() as u16).to_le_bytes());
    zip.extend_from_slice(&(central.len() as u32).to_le_bytes());
    zip.extend_from_slice(&cd_off.to_le_bytes());
    zip.extend_from_slice(&0u16.to_le_bytes());
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    // two render threads can build the same sample at once: each writes its own temporary file
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!("{}.{}.{n}.tmp.npz", name.trim_end_matches(".npz"), std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(&zip).map_err(|e| format!("{}: {e}", tmp.display()))?;
    }
    std::fs::rename(&tmp, path).or_else(|e| {
        let _ = std::fs::remove_file(&tmp);
        // the name holds the hash of what's in it: another writer's file (being read, so Windows
        // refused to replace it) is this same file
        if path.is_file() {
            Ok(())
        } else {
            Err(format!("{}: {e}", path.display()))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let d = std::env::temp_dir().join(format!("songrender_npz_{}", std::process::id()));
        let p = d.join("a_0123.npz");
        let l: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.01).sin()).collect();
        let r: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.02).cos()).collect();
        write(&p, &l, &r, &[(0, 500), (500, 1000)]).unwrap();
        let c = read(&p).unwrap();
        assert_eq!(c.left, l);
        assert_eq!(c.right, r);
        assert_eq!(c.slices, vec![(0, 500), (500, 1000)]);
        write(&p, &l, &r, &[]).unwrap();
        assert!(read(&p).unwrap().slices.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn threads_writing_the_same_sample_all_succeed() {
        let d = std::env::temp_dir().join(format!("songrender_npz_race_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("a_0123.npz");
        let l = vec![0.1f32; 200_000];
        std::thread::scope(|s| {
            for _ in 0..16 {
                s.spawn(|| {
                    for _ in 0..20 {
                        write(&p, &l, &l, &[]).unwrap();
                    }
                });
            }
        });
        assert_eq!(read(&p).unwrap().left.len(), l.len());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "no temporary file is left");
        let _ = std::fs::remove_dir_all(&d);
    }
}
