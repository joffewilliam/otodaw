//! Instrument files as engine devices (docs/instrument_files.md): the audio of an instrument's
//! zones, read when it is needed, for the player in `instruments::Sampler::instrument`.
//!
//! How much is read:
//! - An offline render reads the zones its notes play before it starts (`Load::Now`), every
//!   round-robin slot of them. A note the render didn't foresee reads its zone when it arrives:
//!   an offline render may wait for a file.
//! - Live play (`Load::Background`) reads on a thread of its own: first the zones the song's notes
//!   play, then the rest from the middle of the keyboard outwards until `PRELOAD_BYTES` are held
//!   by all live instruments together. After that only a zone a note asked for is read. A note
//!   whose zone isn't there yet is silent. The audio thread never reads a file.
//! - Two zones, or two tracks, that name the same file share one copy.
//!
//! `sound` measures what an instrument sounds like, for the `instruments` search, and keeps the
//! result in `sounds_file()`.

use instruments::sampler::p;
use instruments::{Later, SampleBuf, Sampler, Zone};
use music_model::instfile::{Def, Kind};
use music_model::seams::SoundFacts;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// Live play reads zones no note has asked for only while all live instruments together hold
/// less than this (decoded audio with its lower-rate copies: about 8 bytes a frame and channel).
pub const PRELOAD_BYTES: u64 = 1 << 30;

/// One audio file: planar channels (one or two) and its rate. FLAC or WAV, by its content.
pub fn decode(path: &Path) -> Result<(Vec<Vec<f32>>, f64), String> {
    decode_with_loop(path).map(|(c, r, _)| (c, r))
}

/// The first loop of a WAV file's sampler chunk (`smpl`): start, and the first frame after it.
pub fn wav_loop(bytes: &[u8]) -> Option<(u64, u64)> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let u32_at = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let size = u32_at(i + 4)? as usize;
        if &bytes[i..i + 4] == b"smpl" {
            let c = i + 8;
            // 36 bytes of header, then 24 bytes a loop: id, type, start, end (its last frame), ...
            if u32_at(c + 28)? == 0 {
                return None;
            }
            let (start, end) = (u32_at(c + 36 + 8)? as u64, u32_at(c + 36 + 12)? as u64);
            return (end >= start).then_some((start, end + 1));
        }
        // chunks are padded to an even size
        i = i.checked_add(8 + size + (size & 1))?;
    }
    None
}

/// A WAV file whose PCM or float format chunk is longer than the 16 or 18 bytes it should be
/// (some recorders write 20) with that chunk cut to 16 bytes, so the WAV reader takes it. Other
/// files are returned as they are.
pub fn plain_fmt(mut bytes: Vec<u8>) -> Vec<u8> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return bytes;
    }
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let size = u32::from_le_bytes([bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]]) as usize;
        if &bytes[i..i + 4] == b"fmt " {
            let tag = bytes.get(i + 8..i + 10).map(|b| u16::from_le_bytes([b[0], b[1]]));
            if size > 18 && size != 40 && matches!(tag, Some(1) | Some(3)) && i + 8 + size + (size & 1) <= bytes.len() {
                let cut = size + (size & 1) - 16;
                bytes.drain(i + 8 + 16..i + 8 + 16 + cut);
                bytes[i + 4..i + 8].copy_from_slice(&16u32.to_le_bytes());
                let riff = (bytes.len() - 8) as u32;
                bytes[4..8].copy_from_slice(&riff.to_le_bytes());
            }
            return bytes;
        }
        match i.checked_add(8 + size + (size & 1)) {
            Some(n) => i = n,
            None => return bytes,
        }
    }
    bytes
}

/// `decode`, with the loop the file holds (a WAV file's sampler chunk). Also reads Ogg Vorbis.
pub fn decode_with_loop(path: &Path) -> Result<(Vec<Vec<f32>>, f64, Option<(u64, u64)>), String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let mut head = [0u8; 4];
    {
        use std::io::Read;
        let mut f = std::fs::File::open(path).map_err(|e| err(&e))?;
        f.read_exact(&mut head).map_err(|e| err(&e))?;
    }
    let mut file_loop = None;
    let (inter, ch, rate): (Vec<f32>, usize, u32) = if &head == b"OggS" {
        let bytes = std::fs::read(path).map_err(|e| err(&e))?;
        let mut dec = vorbis_rs::VorbisDecoder::new(std::io::Cursor::new(bytes)).map_err(|e| err(&e))?;
        let (ch, rate) = (dec.channels().get() as usize, dec.sampling_frequency().get());
        let mut inter = vec![];
        while let Some(block) = dec.decode_audio_block().map_err(|e| err(&e))? {
            let s = block.samples();
            let n = s.first().map(|c| c.len()).unwrap_or(0);
            inter.reserve(n * ch);
            for i in 0..n {
                for c in s.iter().take(ch) {
                    inter.push(c[i]);
                }
            }
        }
        (inter, ch, rate)
    } else if &head == b"fLaC" {
        let mut r = claxon::FlacReader::open(path).map_err(|e| err(&e))?;
        let info = r.streaminfo();
        let scale = 1.0 / (1u64 << (info.bits_per_sample - 1)) as f64;
        let s: Vec<f32> = r.samples().map(|s| s.map(|v| (v as f64 * scale) as f32)).collect::<Result<_, _>>().map_err(|e| err(&e))?;
        (s, info.channels as usize, info.sample_rate)
    } else if &head == b"RIFF" || &head == b"RF64" {
        let bytes = std::fs::read(path).map_err(|e| err(&e))?;
        file_loop = wav_loop(&bytes);
        let mut r = hound::WavReader::new(std::io::Cursor::new(plain_fmt(bytes))).map_err(|e| err(&e))?;
        let spec = r.spec();
        let s: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>(),
            hound::SampleFormat::Int => {
                let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f64;
                r.samples::<i32>().map(|s| s.map(|v| (v as f64 * scale) as f32)).collect::<Result<_, _>>()
            }
        }
        .map_err(|e| err(&e))?;
        (s, spec.channels as usize, spec.sample_rate)
    } else {
        return Err(err(&"not a FLAC, WAV or Ogg Vorbis file"));
    };
    if ch == 0 || rate == 0 || inter.len() < ch {
        return Err(err(&"no audio in it"));
    }
    let n = inter.len() / ch;
    let chans: Vec<Vec<f32>> = (0..ch.min(2)).map(|c| (0..n).map(|i| inter[i * ch + c]).collect()).collect();
    Ok((chans, rate as f64, file_loop.filter(|l| l.1 <= n as u64)))
}

type FileStamp = (Option<std::time::SystemTime>, u64);
type FileLoop = Option<(usize, usize)>;

/// The decoded files in use, so zones and tracks that name one file share its audio. An entry
/// lasts as long as something plays it. Second: the loop the file holds.
fn shared(path: &Path) -> Result<(Arc<SampleBuf>, FileLoop), String> {
    static FILES: Mutex<Option<HashMap<PathBuf, (FileStamp, Weak<SampleBuf>, FileLoop)>>> = Mutex::new(None);
    let m = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let stamp = (m.modified().ok(), m.len());
    {
        let mut g = FILES.lock().unwrap_or_else(|e| e.into_inner());
        let files = g.get_or_insert_with(HashMap::new);
        files.retain(|_, v| v.1.strong_count() > 0);
        if let Some((b, l)) = files.get(path).filter(|v| v.0 == stamp).and_then(|v| v.1.upgrade().map(|b| (b, v.2))) {
            return Ok((b, l));
        }
    }
    let (chans, rate, l) = decode_with_loop(path)?;
    let l = l.map(|(a, b)| (a as usize, b as usize));
    let b = Arc::new(SampleBuf::new(chans, rate));
    FILES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), (stamp, Arc::downgrade(&b), l));
    Ok((b, l))
}

/// Bytes a zone's audio holds, with its lower-rate copies.
fn bytes_of(b: &SampleBuf) -> u64 {
    (b.frames() * b.channels() * 8) as u64
}

/// The zones of one playing instrument and their audio.
pub struct Zones {
    pub def: Arc<Def>,
    laters: Vec<Arc<Later>>,
    /// A zone whose file could not be read: it is not tried again.
    failed: Vec<AtomicBool>,
    /// Bytes read without a note asking (live play).
    preloaded: AtomicU64,
}

impl std::fmt::Debug for Zones {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Zones({}, {} of {} ready)", self.def.id, self.ready(), self.laters.len())
    }
}

impl Zones {
    fn new(def: Arc<Def>) -> Zones {
        let n = def.zones.len();
        Zones { def, laters: (0..n).map(|_| Arc::new(Later::new())).collect(), failed: (0..n).map(|_| AtomicBool::new(false)).collect(), preloaded: AtomicU64::new(0) }
    }

    /// Zones whose audio is there.
    pub fn ready(&self) -> usize {
        self.laters.iter().filter(|l| l.ready()).count()
    }
    pub fn len(&self) -> usize {
        self.laters.len()
    }
    pub fn is_empty(&self) -> bool {
        self.laters.is_empty()
    }
    /// Every zone a note has asked for has its audio (or its file can't be read).
    pub fn settled(&self) -> bool {
        (0..self.laters.len()).all(|i| !self.laters[i].wanted() || self.laters[i].ready() || self.failed[i].load(Ordering::Relaxed))
    }

    /// Read zone `i`'s audio now. Ok(bytes read) when it is there after the call; a file that
    /// can't be read gives its error once and None after that.
    fn load(&self, i: usize) -> Result<u64, Option<String>> {
        if self.laters[i].ready() {
            return Ok(0);
        }
        if self.failed[i].load(Ordering::Relaxed) {
            return Err(None);
        }
        match shared(&self.def.dir.join(&self.def.zones[i].file)) {
            Ok((b, l)) => {
                let n = bytes_of(&b);
                // the loop first: the audio code reads it once the audio is there
                if let Some(l) = l {
                    self.laters[i].set_file_loop(l);
                }
                self.laters[i].set(b);
                Ok(n)
            }
            Err(e) => {
                self.failed[i].store(true, Ordering::Relaxed);
                Err(Some(format!("{}: {e}", self.def.name)))
            }
        }
    }

    /// Ask for the zones these notes (key, velocity 0..1) play.
    pub fn want(&self, notes: &[(u8, f32)]) {
        for (key, vel) in dedup(notes) {
            for i in self.def.zones_for(key, vel) {
                self.laters[i].want();
            }
        }
    }

    /// The device has been dropped: only this list still holds the zones.
    fn unused(&self) -> bool {
        self.laters.first().map(|l| Arc::strong_count(l) <= 1).unwrap_or(true)
    }
}

/// Each (key, velocity step) once.
fn dedup(notes: &[(u8, f32)]) -> Vec<(u8, f32)> {
    let mut seen = std::collections::HashSet::new();
    notes.iter().filter(|(k, v)| seen.insert((*k, (v.clamp(0.0, 1.0) * 1270.0).round() as u32))).copied().collect()
}

/// When an instrument's audio is read.
pub enum Load<'a> {
    /// Before the device is returned, the zones these notes (key, velocity 0..1) play; any other
    /// zone when a note needs it. For offline renders.
    Now(&'a [(u8, f32)]),
    /// On a thread of its own, the zones of these notes first. For live play.
    Background(&'a [(u8, f32)]),
}

static HOLD: AtomicBool = AtomicBool::new(false);
/// The instruments that read their audio in the background.
static LIVE: Mutex<Vec<Weak<Zones>>> = Mutex::new(Vec::new());

/// Zones a note has asked for that live play has not read yet, over every playing instrument.
/// 0: every note plays.
pub fn waiting() -> usize {
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    live.retain(|z| z.strong_count() > 0);
    live.iter().filter_map(|z| z.upgrade()).map(|z| (0..z.len()).filter(|&i| z.laters[i].wanted() && !z.laters[i].ready() && !z.failed[i].load(Ordering::Relaxed)).count()).sum()
}
static LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static PROBLEMS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Tests only: while on, background loading waits, so a test can play before the zones are there.
pub fn hold_loading(on: bool) {
    HOLD.store(on, Ordering::Relaxed);
}

/// Files the background loading could not read since the last call.
pub fn take_problems() -> Vec<String> {
    std::mem::take(&mut *PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()))
}

fn problem(text: String) {
    let mut p = PROBLEMS.lock().unwrap_or_else(|e| e.into_inner());
    if !p.contains(&text) {
        p.push(text);
    }
}

/// The background loading of one live instrument. It ends when the device is dropped.
fn load_in_background(z: Arc<Zones>) {
    let pause = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
    // the rest of the zones, from the middle of the range outwards
    let mid = (z.def.range.0 as i32 + z.def.range.1 as i32) / 2;
    let mut rest: Vec<usize> = (0..z.len()).collect();
    rest.sort_by_key(|&i| {
        let k = &z.def.zones[i];
        ((k.keys.0 as i32 + k.keys.1 as i32) / 2 - mid).abs()
    });
    let mut next = 0;
    while !z.unused() {
        if HOLD.load(Ordering::Relaxed) {
            pause(5);
            continue;
        }
        let asked = (0..z.len()).find(|&i| z.laters[i].wanted() && !z.laters[i].ready() && !z.failed[i].load(Ordering::Relaxed));
        let (i, preload) = match asked {
            Some(i) => (i, false),
            None => {
                while next < rest.len() && (z.laters[rest[next]].ready() || z.failed[rest[next]].load(Ordering::Relaxed)) {
                    next += 1;
                }
                if next >= rest.len() || LIVE_BYTES.load(Ordering::Relaxed) >= PRELOAD_BYTES {
                    // nothing to read: look again soon for a zone a note asks for
                    pause(if next >= rest.len() { 250 } else { 15 });
                    continue;
                }
                (rest[next], true)
            }
        };
        match z.load(i) {
            Ok(n) if preload => {
                z.preloaded.fetch_add(n, Ordering::Relaxed);
                LIVE_BYTES.fetch_add(n, Ordering::Relaxed);
            }
            Ok(_) => {}
            Err(Some(e)) => problem(e),
            Err(None) => {}
        }
    }
    LIVE_BYTES.fetch_sub(z.preloaded.load(Ordering::Relaxed), Ordering::Relaxed);
}

/// The player for `def` with its zones, values at the file's own. Second: the zones, to ask for
/// more (`Zones::want`) and to see how far the loading is. Third: files that could not be read
/// (`Load::Now` only; background loading reports through `take_problems`).
pub fn device(def: &Arc<Def>, load: Load<'_>) -> (Sampler, Arc<Zones>, Vec<String>) {
    let mut s = Sampler::instrument();
    s.set_own(p::GAIN, def.gain_db);
    s.set_own(p::ATTACK, def.envelope.attack_ms);
    s.set_own(p::DECAY, def.envelope.decay_ms);
    s.set_own(p::SUSTAIN, def.envelope.sustain);
    s.set_own(p::RELEASE, def.envelope.release_ms);
    s.set_own(p::XFADE, def.loop_crossfade_ms);
    s.set_own(p::VEL_AMP, music_model::builtin::file_values(def)[music_model::builtin::inst::VELOCITY as usize]);
    let (zones, problems) = attach(def, load, &mut s, |i, later| {
        let z = &def.zones[i];
        let (lo, hi) = z.vel_share();
        let mut zone = Zone::later(later, z.root as f32).keys(z.keys.0, z.keys.1).vels(lo, hi).rr(z.rr);
        zone.tune_cents = z.tune as f32;
        zone.gain_db = z.gain_db as f32;
        zone.loop_frames = z.loop_frames.map(|(a, b)| (a as usize, b as usize));
        zone.one_shot = z.one_shot;
        zone.choke = z.choke;
        zone
    });
    (s, zones, problems)
}

/// Give player `s` the zones of `def`, made by `zone` from each zone's index and the place its
/// audio comes in, and start reading their audio as `load` says. The zones, and files that could
/// not be read (`Load::Now` only).
pub(crate) fn attach(def: &Arc<Def>, load: Load<'_>, s: &mut Sampler, zone: impl Fn(usize, Arc<Later>) -> Zone) -> (Arc<Zones>, Vec<String>) {
    let zones = Arc::new(Zones::new(def.clone()));
    s.set_zones(zones.laters.iter().enumerate().map(|(i, later)| zone(i, later.clone())).collect());
    let mut problems = vec![];
    match load {
        Load::Now(notes) => {
            for (key, vel) in dedup(notes) {
                for i in def.zones_for(key, vel) {
                    if let Err(Some(e)) = zones.load(i) {
                        problems.push(e);
                    }
                }
            }
            let z = zones.clone();
            s.set_on_miss(Some(Box::new(move |i| {
                if let Err(Some(e)) = z.load(i) {
                    problem(e);
                }
            })));
        }
        Load::Background(notes) => {
            zones.want(notes);
            LIVE.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::downgrade(&zones));
            let z = zones.clone();
            if let Err(e) = std::thread::Builder::new().name(format!("instrument {}", def.id)).spawn(move || load_in_background(z)) {
                problems.push(format!("{}: its audio can't be read in the background: {e}", def.name));
            }
        }
    }
    (zones, problems)
}

/// What to say about the notes `def` has no samples for (nothing when every note plays).
pub fn outside(def: &Def, notes: &[(u8, f32)]) -> Vec<String> {
    let mut keys: Vec<u8> = notes.iter().map(|n| n.0).filter(|k| !def.zones.iter().any(|z| z.keys.0 <= *k && *k <= z.keys.1)).collect();
    keys.sort_unstable();
    keys.dedup();
    if keys.is_empty() {
        return vec![];
    }
    let names: Vec<String> = keys.iter().take(8).map(|k| music_model::instfile::key_name(*k)).collect();
    let more = if keys.len() > 8 { format!(" and {} more", keys.len() - 8) } else { String::new() };
    vec![format!("{} has no samples for {}{more}: those notes are silent (it plays {})", def.name, names.join(", "), def.keys_text())]
}

// ---------------------------------------------------------------- what an instrument sounds like

/// `%LOCALAPPDATA%\music-editor\instrument-sounds.json`, or `MUSIC_INSTRUMENT_SOUNDS`: the kept
/// measurements, by instrument id.
pub fn sounds_file() -> PathBuf {
    if let Some(p) = std::env::var_os("MUSIC_INSTRUMENT_SOUNDS") {
        return PathBuf::from(p);
    }
    music_model::settings::cache_folder().parent().map(|p| p.to_path_buf()).unwrap_or_default().join("instrument-sounds.json")
}

/// The measurement's version: raise it when what is measured changes, and kept results are redone.
const TEST: u64 = 2;
static SOUNDS_WRITE: Mutex<()> = Mutex::new(());

/// Changes when the definition or one of its audio files changes.
fn sound_key(def: &Def) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(def.stamp.as_bytes());
    let mut files: Vec<&str> = def.zones.iter().map(|z| z.file.as_str()).collect();
    files.sort_unstable();
    files.dedup();
    for f in files {
        h.update(f.as_bytes());
        let m = std::fs::metadata(def.dir.join(f)).ok();
        h.update(m.as_ref().map(|m| m.len()).unwrap_or(0).to_le_bytes());
        let t = m.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
        h.update(t.to_le_bytes());
    }
    format!("{:x}", h.finalize())[..24].to_string()
}

fn facts_json(f: &SoundFacts) -> serde_json::Value {
    serde_json::json!({ "sounds": f.sounds, "low": f.low, "high": f.high, "attack_ms": f.attack_ms, "sustains": f.sustains, "hold_ms": f.hold_ms, "tone": f.tone, "fingerprint": f.fingerprint, "mean_hz": f.mean_hz, "decay_ms": f.decay_ms, "noise": f.noise, "pitch": f.pitch, "off_semis": f.off_semis, "off_cents": f.off_cents })
}

fn facts_from(v: &serde_json::Value) -> Option<SoundFacts> {
    Some(SoundFacts {
        sounds: v["sounds"].as_bool()?,
        low: v["low"].as_i64()?,
        high: v["high"].as_i64()?,
        attack_ms: v["attack_ms"].as_i64()?,
        sustains: v["sustains"].as_bool()?,
        hold_ms: v["hold_ms"].as_i64().unwrap_or(0),
        tone: v["tone"].as_str()?.to_string(),
        load_ms: 0,
        fingerprint: v["fingerprint"].as_str().unwrap_or_default().to_string(),
        mean_hz: v["mean_hz"].as_f64().unwrap_or(0.0),
        decay_ms: v["decay_ms"].as_i64().unwrap_or(0),
        noise: v["noise"].as_f64().unwrap_or(0.0),
        pitch: v["pitch"].as_str().unwrap_or_default().to_string(),
        off_semis: v["off_semis"].as_i64().unwrap_or(0),
        off_cents: v["off_cents"].as_f64().unwrap_or(0.0),
        not_loaded: false,
    })
}

fn read_sounds() -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(sounds_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// What `def` is known to sound like without playing it: the measurement in its file
/// (`[sound]`), else the kept one, if its files are as they were when it was made.
pub fn kept_sound(def: &Def) -> Option<SoundFacts> {
    if def.sound.is_some() {
        return def.sound.clone();
    }
    kept_under(&def.id, &sound_key(def))
}

/// The kept measurement under `id`, if it was made by this version of the test with `key`.
pub(crate) fn kept_under(id: &str, key: &str) -> Option<SoundFacts> {
    let all = read_sounds();
    let v = all.get(id)?;
    if v["test"].as_u64() != Some(TEST) || v["key"].as_str() != Some(key) {
        return None;
    }
    facts_from(v)
}

/// Keep measurement `f` under `id` with `key`.
pub(crate) fn keep_under(id: &str, key: &str, f: &SoundFacts) {
    let _one_writer = SOUNDS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read_sounds();
    let mut v = facts_json(f);
    v["test"] = TEST.into();
    v["key"] = key.into();
    all.insert(id.to_string(), v);
    let file = sounds_file();
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = file.with_extension("tmp");
    if std::fs::write(&tmp, serde_json::to_string_pretty(&serde_json::Value::Object(all)).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
}

/// Plays the sound test's notes on a device of this process (an instrument file's sampler, the
/// synth, a generated instrument).
struct Notes<D: engine::Device + ?Sized> {
    s: Box<D>,
    ids: HashMap<u8, u32>,
    next: u32,
    frame: i64,
}

impl<D: engine::Device + ?Sized> crate::sound_test::Player for Notes<D> {
    fn play(&mut self, on: &[u8], off: &[u8], blocks: usize) -> Result<Vec<f32>, String> {
        use crate::sound_test::{BLOCK, RATE};
        let mut events = vec![];
        for k in off {
            if let Some(id) = self.ids.remove(k) {
                events.push(engine::Event::NoteOff { offset: 0, key: *k, channel: 0, id, velocity: 0.0 });
            }
        }
        for k in on {
            self.next += 1;
            self.ids.insert(*k, self.next);
            events.push(engine::Event::NoteOn { offset: 0, key: *k, velocity: 0.8, channel: 0, id: self.next });
        }
        let (mut l, mut r, z) = (vec![0f32; BLOCK], vec![0f32; BLOCK], vec![0f32; BLOCK]);
        let mut out = Vec::with_capacity(blocks * BLOCK);
        for b in 0..blocks {
            let t = engine::Transport { playing: true, frame: self.frame, sample_rate: RATE, bpm: 120.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
            self.s.process(engine::ProcessCtx { frames: BLOCK, input: [&z, &z], output: [&mut l, &mut r], sidechain: None, events: if b == 0 { &events } else { &[] }, automation: &[], transport: &t });
            self.frame += BLOCK as i64;
            out.extend(l.iter().zip(&r).map(|(a, b)| (a + b) * 0.5));
        }
        Ok(out)
    }
    fn reset(&mut self) -> Result<(), String> {
        self.s.reset();
        self.ids.clear();
        Ok(())
    }
}

/// Measure a device of this process: test notes on `keys`, and `held_key` held for what the
/// sound is like. `one_shots`: its notes play to their end whatever the note's length, so it
/// does not sustain however long it rings. Takes a device of a known type or a `Box<dyn Device>`.
pub fn measure_device<D: engine::Device + ?Sized>(mut s: Box<D>, keys: Vec<u8>, held_key: Option<u8>, one_shots: bool) -> Result<SoundFacts, String> {
    use crate::sound_test::{self, Outcome};
    s.prepare(sound_test::RATE, sound_test::BLOCK);
    s.reset();
    let mut player = Notes { s, ids: HashMap::new(), next: 0, frame: 0 };
    let opt = sound_test::Options { keys, held_key, limit: std::time::Duration::ZERO, pause: std::time::Duration::ZERO };
    Ok(match sound_test::run(&mut player, &opt)? {
        Outcome::Sound(m) => SoundFacts {
            sounds: true,
            low: m.low as i64,
            high: m.high as i64,
            attack_ms: m.held.attack_ms,
            sustains: m.held.sustains && !one_shots,
            hold_ms: 0,
            tone: m.held.tone,
            load_ms: 0,
            fingerprint: m.held.fingerprint,
            mean_hz: m.held.mean_hz,
            decay_ms: m.held.decay_ms,
            noise: m.held.noise,
            pitch: m.pitch.kind.to_string(),
            off_semis: m.pitch.off_semis,
            off_cents: m.pitch.off_cents,
            not_loaded: false,
        },
        Outcome::NotLoaded | Outcome::Broken => SoundFacts::default(),
    })
}

/// Measure `def` now: test notes played on it in this process.
pub fn measure(def: &Arc<Def>) -> Result<SoundFacts, String> {
    let (s, _zones, _) = device(def, Load::Now(&[]));
    let keys: Vec<u8> = match def.kind {
        Kind::Kit => {
            let mut k: Vec<u8> = def.zones.iter().map(|z| z.keys.0).collect();
            k.sort_unstable();
            k.dedup();
            k
        }
        Kind::Pitched => (def.range.0..=def.range.1).collect(),
    };
    // the note that is described: the middle of a pitched instrument, a kit's lowest key
    let held_key = match def.kind {
        Kind::Pitched => keys.get(keys.len() / 2).copied(),
        Kind::Kit => keys.first().copied(),
    };
    // a hit that plays to its end whatever the note's length does not sustain, however short it is
    let one_shots = def.zones.iter().all(|z| z.one_shot);
    let mut f = measure_device(Box::new(s), keys, held_key, one_shots)?;
    if f.sustains {
        f.hold_ms = hold_ms(def);
    }
    Ok(f)
}

/// The length of an audio file in seconds: from its header, else by reading all of it.
fn file_seconds(path: &Path) -> Option<f64> {
    let mut head = [0u8; 4];
    {
        use std::io::Read;
        std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    }
    if &head == b"fLaC" {
        let info = claxon::FlacReader::open(path).ok()?.streaminfo();
        if let Some(n) = info.samples.filter(|_| info.sample_rate > 0) {
            return Some(n as f64 / info.sample_rate as f64);
        }
    }
    let (ch, rate) = decode(path).ok()?;
    Some(ch.first()?.len() as f64 / rate)
}

/// Milliseconds a held note of `def` plays before its recording ends: the shortest of the notes
/// whose zone has no loop, each on the highest key of its zone, where the file plays fastest.
/// 0 when every zone loops, so a note plays for as long as it is held, and for a kit.
pub fn hold_ms(def: &Def) -> i64 {
    if def.kind == Kind::Kit {
        return 0;
    }
    let mut seconds: HashMap<&str, Option<f64>> = HashMap::new();
    let mut least: Option<f64> = None;
    for z in def.zones.iter().filter(|z| z.loop_frames.is_none() && !z.one_shot) {
        let Some(s) = *seconds.entry(z.file.as_str()).or_insert_with(|| file_seconds(&def.dir.join(&z.file))) else { continue };
        let speed = 2f64.powf((z.keys.1 as f64 - z.root + z.tune / 100.0) / 12.0);
        let held = s / speed;
        least = Some(least.map_or(held, |l: f64| l.min(held)));
    }
    least.map_or(0, |s| ((s * 1000.0).round() as i64).max(1))
}

/// Drop the kept measurement of instrument `id`. Whether there was one.
pub fn forget_sound(id: &str) -> bool {
    let _one_writer = SOUNDS_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read_sounds();
    if all.remove(id).is_none() {
        return false;
    }
    std::fs::write(sounds_file(), serde_json::to_string_pretty(&serde_json::Value::Object(all)).unwrap_or_default()).is_ok()
}

/// What `def` sounds like: the measurement in its file, the kept one, or a new one that is then
/// kept.
pub fn sound(def: &Arc<Def>) -> Result<SoundFacts, String> {
    if let Some(f) = kept_sound(def) {
        return Ok(f);
    }
    sound_again(def)
}

/// Measure `def` now, whatever is kept, and keep the new result.
pub fn sound_again(def: &Arc<Def>) -> Result<SoundFacts, String> {
    let f = measure(def)?;
    keep_under(&def.id, &sound_key(def), &f);
    Ok(f)
}
