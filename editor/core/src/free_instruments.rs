//! The free instruments the installer can't ship: sfizz, Surge XT and the sample libraries the
//! catalogue needs (the app only ships MIT/Apache/BSD/zlib/ISC/MPL code, and Surge XT is GPL). The
//! app fetches them on the customer's own machine from their upstream URLs, pinned and checked
//! against `tools/music/assets.lock.json`, the file `tools/music/setup.py` installs from.
//!
//! Each item lands in the folders the rest of the app already looks in: `<tools>/sfizz_x`,
//! `<tools>/surge-xt`, `<tools>/VSCO-2-CE`, `<tools>/VCSL` and `<tools>/libs/<name>`. An archive
//! downloads to `<tools>/dl/<file>.part` and is renamed when complete, so a cancelled or failed
//! download picks up where it stopped when the server allows it and restarts cleanly when it
//! doesn't. It unpacks into `<tools>/installing/<name>` and only then moves into place, so a
//! partial install never looks complete. No Python and no git: GitHub's zip for the pinned commit
//! stands in for a clone, and the small innoextract tool (zlib) unpacks the sfizz installer.

use reqwest::header::{CONTENT_RANGE, RANGE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// A connection that sends nothing for this long fails, and the download can resume.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// `notify` fires at most this often for progress; status changes always go out.
const NOTIFY_EVERY: Duration = Duration::from_millis(200);
const UNPACK_SHARE: f64 = 0.15;

/// The rows the app offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Synth,
    Orchestra,
}

impl Group {
    pub const ALL: [Group; 2] = [Group::Synth, Group::Orchestra];

    pub fn id(self) -> &'static str {
        match self {
            Group::Synth => "synth",
            Group::Orchestra => "orchestra",
        }
    }

    pub fn from_id(id: &str) -> Option<Group> {
        Group::ALL.into_iter().find(|g| g.id() == id)
    }

    fn name(self) -> &'static str {
        match self {
            Group::Synth => "Synth and sampler",
            Group::Orchestra => "Orchestra and drums",
        }
    }

    fn size(self) -> &'static str {
        match self {
            Group::Synth => "about 0.5 GB",
            Group::Orchestra => "about 18 GB",
        }
    }

    fn index(self) -> usize {
        match self {
            Group::Synth => 0,
            Group::Orchestra => 1,
        }
    }
}

/// How one item gets from its download to its folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    /// An Inno Setup installer, unpacked by innoextract (nothing is installed).
    Inno,
    /// GitHub's zip of a pinned commit: one top folder to drop.
    GitZip,
}

/// One file to fetch into `<tools>/dl`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetch {
    pub url: String,
    /// Its file name in `dl`.
    pub file: String,
    pub sha256: Option<String>,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub dest: String,
    pub kind: Kind,
    pub fetches: Vec<Fetch>,
    pub commit: Option<String>,
    /// `Some`: a sample library, `dest/.installed.json` written as setup.py writes it.
    pub stamp: Option<Value>,
    /// A path inside the unpacked folder that must exist, else the install is refused.
    pub expect: Option<&'static str>,
    pub move_third_party: bool,
    /// Bytes for the progress bar.
    pub weight: u64,
}

/// What each row downloads, in install order.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Plan {
    pub synth: Vec<Item>,
    pub orchestra: Vec<Item>,
}

impl Plan {
    pub fn items(&self, g: Group) -> &[Item] {
        match g {
            Group::Synth => &self.synth,
            Group::Orchestra => &self.orchestra,
        }
    }
}

#[derive(Deserialize)]
struct Lock {
    assets: Vec<LockAsset>,
    #[serde(default)]
    libraries: Vec<LockLibrary>,
}

#[derive(Deserialize)]
struct LockAsset {
    name: String,
    kind: String,
    url: String,
    #[serde(default)]
    sha256: Option<String>,
    dest: String,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    post: Option<String>,
}

#[derive(Deserialize)]
struct LockLibrary {
    name: String,
    kind: String,
    dest: String,
    #[serde(default)]
    manual: Option<String>,
    files: Vec<LockFile>,
}

#[derive(Deserialize)]
struct LockFile {
    /// The archive's file name; a `files` library names `path` instead, and the app doesn't install those.
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: Option<String>,
    size: u64,
    sha256: String,
}

/// The rough size of what `assets` download, for the progress bar (the lock has no size for them;
/// the two git repositories come from a server that doesn't say).
fn asset_weight(name: &str) -> u64 {
    match name {
        "innoextract" => 520_705,
        "sfizz" => 3_626_650,
        "surge-xt" => 301_759_660,
        "VSCO-2-CE" => 3_237_679_771,
        "VCSL" => 6_160_422_703,
        _ => 100_000_000,
    }
}

fn url_file(url: &str) -> String {
    url.rsplit('/').next().unwrap_or(url).to_string()
}

fn asset_item(a: &LockAsset) -> Result<Item, String> {
    let (kind, url, file, expect) = match a.kind.as_str() {
        "zip" => (Kind::Zip, a.url.clone(), url_file(&a.url), if a.name == "surge-xt" { Some("Surge Synth Team") } else { None }),
        "inno" => (Kind::Inno, a.url.clone(), url_file(&a.url), Some("commoncf/VST3")),
        "git" => {
            let commit = a.commit.as_deref().ok_or_else(|| format!("{}: git asset without a commit", a.name))?;
            let repo = a.url.strip_suffix(".git").unwrap_or(&a.url);
            (Kind::GitZip, format!("{repo}/archive/{commit}.zip"), format!("{}-{commit}.zip", a.name), None)
        }
        other => return Err(format!("{}: the app can't install kind {other}", a.name)),
    };
    Ok(Item {
        name: a.name.clone(),
        dest: a.dest.clone(),
        kind,
        fetches: vec![Fetch { url, file, sha256: a.sha256.clone(), size: None }],
        commit: a.commit.clone(),
        stamp: None,
        expect,
        move_third_party: a.post.as_deref() == Some("move_surge_3rdparty"),
        weight: asset_weight(&a.name),
    })
}

/// What setup.py writes to `dest/.installed.json` for a library.
fn library_stamp(lib: &LockLibrary) -> Value {
    let mut files: Vec<&str> = lib.files.iter().map(|f| f.sha256.as_str()).collect();
    files.sort_unstable();
    json!({ "name": lib.name, "files": files })
}

fn library_item(lib: &LockLibrary) -> Result<Item, String> {
    if lib.manual.is_some() {
        return Err(format!("{}: this library has no automatic download", lib.name));
    }
    let kind = match lib.kind.as_str() {
        "zip" => Kind::Zip,
        other => return Err(format!("{}: the app can't install kind {other}", lib.name)),
    };
    let mut fetches = vec![];
    for f in &lib.files {
        let url = f.url.clone().filter(|u| !u.is_empty()).ok_or_else(|| format!("{}: {} has no download address", lib.name, f.name))?;
        fetches.push(Fetch { url, file: f.name.clone(), sha256: Some(f.sha256.clone()), size: Some(f.size) });
    }
    Ok(Item {
        name: lib.name.clone(),
        dest: lib.dest.clone(),
        kind,
        fetches,
        commit: None,
        stamp: Some(library_stamp(lib)),
        expect: None,
        move_third_party: false,
        weight: lib.files.iter().map(|f| f.size).sum(),
    })
}

/// The libraries the catalogue's sfizz instruments play (`libs:<name>/...` sources).
fn catalogue_libraries(catalogues: &[String]) -> Result<HashSet<String>, String> {
    let mut names = HashSet::new();
    for text in catalogues {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("instrument catalogue: {e}"))?;
        for entry in v.get("instruments").and_then(Value::as_object).into_iter().flat_map(|m| m.values()) {
            if entry.get("engine").and_then(Value::as_str) != Some("sfizz") {
                continue;
            }
            if let Some(rest) = entry.get("source").and_then(Value::as_str).and_then(|s| s.strip_prefix("libs:")) {
                names.insert(rest.split('/').next().unwrap_or(rest).to_string());
            }
        }
    }
    Ok(names)
}

/// Build the two rows from the lock file and the catalogue texts.
pub fn plan_from(lock: &str, catalogues: &[String]) -> Result<Plan, String> {
    let lock: Lock = serde_json::from_str(lock).map_err(|e| format!("assets.lock.json: {e}"))?;
    let find = |name: &str| lock.assets.iter().find(|a| a.name == name);
    let mut plan = Plan::default();
    for name in ["innoextract", "sfizz", "surge-xt"] {
        if let Some(a) = find(name) {
            plan.synth.push(asset_item(a)?);
        }
    }
    for name in ["VSCO-2-CE", "VCSL"] {
        if let Some(a) = find(name) {
            plan.orchestra.push(asset_item(a)?);
        }
    }
    let wanted = catalogue_libraries(catalogues)?;
    for name in &wanted {
        if !lock.libraries.iter().any(|l| &l.name == name) {
            return Err(format!("The instrument catalogue needs {name}, which assets.lock.json doesn't have."));
        }
    }
    for lib in lock.libraries.iter().filter(|l| wanted.contains(&l.name)) {
        plan.orchestra.push(library_item(lib)?);
    }
    Ok(plan)
}

/// The plan from the files shipped in the code folder.
pub fn plan_for(code: &Path) -> Result<Plan, String> {
    let music = code.join("tools").join("music");
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let lock = read(&music.join("assets.lock.json"))?;
    let mut catalogues = vec![read(&music.join("instruments.json"))?];
    if let Ok(dir) = std::fs::read_dir(music.join("instruments.d")) {
        let mut files: Vec<PathBuf> = dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        files.sort();
        for f in files {
            catalogues.push(read(&f)?);
        }
    }
    plan_from(&lock, &catalogues)
}

// ------------------------------------------------------------------ one item on disk

/// Why an install stopped.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    Failed(String),
}

impl From<std::io::Error> for Stop {
    fn from(e: std::io::Error) -> Stop {
        if e.kind() == std::io::ErrorKind::StorageFull {
            Stop::Failed("There isn't enough free disk space.".into())
        } else {
            Stop::Failed(e.to_string())
        }
    }
}

/// How far one item is, for the progress bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Download { done: u64, total: Option<u64> },
    Check,
    Unpack { done: u64, total: u64 },
}

fn dest_of(tools: &Path, item: &Item) -> PathBuf {
    item.dest.split('/').fold(tools.to_path_buf(), |p, s| p.join(s))
}

fn temp_of(tools: &Path, item: &Item) -> PathBuf {
    tools.join("installing").join(item.dest.replace(['/', '\\'], "_"))
}

fn dir_has_entries(p: &Path) -> bool {
    std::fs::read_dir(p).map(|mut d| d.next().is_some()).unwrap_or(false)
}

/// Is this item in place and complete? Only a finished install moves a folder there, but a folder
/// setup.py filled counts too, so a library's stamp and the expected path are checked as setup.py
/// and the scanner would.
pub fn is_installed(tools: &Path, item: &Item) -> bool {
    let dest = dest_of(tools, item);
    if let Some(want) = &item.stamp {
        let found = std::fs::read_to_string(dest.join(".installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        return found.as_ref() == Some(want);
    }
    if !dir_has_entries(&dest) {
        return false;
    }
    item.expect.is_none_or(|p| dest.join(p).exists())
}

fn has_partial(tools: &Path, item: &Item) -> bool {
    let dl = tools.join("dl");
    item.fetches.iter().any(|f| dl.join(&f.file).exists() || dl.join(format!("{}.part", f.file)).exists())
}

/// The stream's progress, with `Some(n)` when the server said how long the body is.
async fn fetch(client: &reqwest::Client, dl_dir: &Path, f: &Fetch, cancel: &AtomicBool, progress: &(dyn Fn(Step) + Sync)) -> Result<PathBuf, Stop> {
    std::fs::create_dir_all(dl_dir)?;
    let done_path = dl_dir.join(&f.file);
    let part = dl_dir.join(format!("{}.part", f.file));
    if done_path.exists() {
        // a complete earlier download, or setup.py's cache
        if check(&done_path, f, cancel, progress)? {
            return Ok(done_path);
        }
        std::fs::remove_file(&done_path)?;
    }
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if f.size.is_some_and(|s| have > s) {
        std::fs::remove_file(&part)?;
        have = 0;
    }
    let mut body = None;
    for _ in 0..2 {
        let mut req = client.get(&f.url);
        if have > 0 {
            req = req.header(RANGE, format!("bytes={have}-"));
        }
        let resp = req.send().await.map_err(net)?;
        let status = resp.status().as_u16();
        if have > 0 && status == 206 {
            let range = resp.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()).map(content_range);
            if let Some(Some((start, total))) = range {
                if start == have {
                    body = Some((resp, have, total));
                    break;
                }
            }
            std::fs::remove_file(&part)?;
            have = 0;
        } else if have > 0 && status == 416 {
            std::fs::remove_file(&part)?;
            have = 0;
        } else if status == 200 {
            let total = resp.content_length();
            body = Some((resp, 0, total));
            break;
        } else {
            return Err(Stop::Failed(format!("The server answered {status}.")));
        }
    }
    let (mut resp, start, total) = body.ok_or_else(|| Stop::Failed("The server refused to send the file.".into()))?;
    let want = f.size.or(total);
    let mut out = std::fs::OpenOptions::new().create(true).append(start > 0).write(true).truncate(start == 0).open(&part)?;
    let mut done = start;
    progress(Step::Download { done, total: want });
    while let Some(chunk) = resp.chunk().await.map_err(net)? {
        if cancel.load(SeqCst) {
            out.flush()?;
            return Err(Stop::Cancelled);
        }
        out.write_all(&chunk)?;
        done += chunk.len() as u64;
        progress(Step::Download { done, total: want });
    }
    out.flush()?;
    drop(out);
    if want.is_some_and(|w| done < w) {
        return Err(Stop::Failed("The download stopped before the end.".into())); // the .part stays, to resume
    }
    if !check(&part, f, cancel, progress)? {
        std::fs::remove_file(&part)?;
        return Err(Stop::Failed("The downloaded file doesn't match its checksum.".into()));
    }
    std::fs::rename(&part, &done_path)?;
    Ok(done_path)
}

/// `"bytes a-b/c"` -> (a, Some(c)); c is None when the server wrote `*`.
fn content_range(v: &str) -> Option<(u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes ")?;
    let (range, total) = rest.split_once('/')?;
    let start = range.split_once('-')?.0.trim().parse().ok()?;
    Some((start, total.trim().parse().ok()))
}

fn net(e: reqwest::Error) -> Stop {
    let mut msg = e.to_string();
    if e.is_connect() {
        msg = "Couldn't reach the download server.".into();
    } else if e.is_timeout() {
        msg = "The download stopped responding.".into();
    }
    Stop::Failed(msg)
}

/// Does the file match its size and checksum, when the lock gives them?
fn check(path: &Path, f: &Fetch, cancel: &AtomicBool, progress: &(dyn Fn(Step) + Sync)) -> Result<bool, Stop> {
    if let Some(size) = f.size {
        if std::fs::metadata(path)?.len() != size {
            return Ok(false);
        }
    }
    let Some(want) = &f.sha256 else { return Ok(true) };
    progress(Step::Check);
    let mut h = Sha256::new();
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(SeqCst) {
            return Err(Stop::Cancelled);
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(hex.eq_ignore_ascii_case(want))
}

fn strip_first(p: &Path) -> PathBuf {
    let mut c = p.components();
    c.next();
    c.as_path().to_path_buf()
}

/// Unpack a zip into `into`. `strip_top` drops the one top folder (a GitHub zip). `commit`, when
/// given, must match the archive comment when the archive has one (GitHub writes the commit
/// there). Refuses entries outside the folder. Returns the file count.
pub fn unzip(archive: &Path, into: &Path, strip_top: bool, commit: Option<&str>, cancel: &AtomicBool, progress: &(dyn Fn(Step) + Sync)) -> Result<u64, Stop> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| Stop::Failed(format!("The downloaded archive is damaged: {e}")))?;
    if let Some(want) = commit {
        let comment = String::from_utf8_lossy(zip.comment()).trim().to_string();
        if !comment.is_empty() && !comment.eq_ignore_ascii_case(want) {
            return Err(Stop::Failed("The download isn't the expected version.".into()));
        }
    }
    let total = zip.len() as u64;
    let mut top: Option<std::ffi::OsString> = None;
    let mut count = 0;
    let mut buf = vec![0u8; 1 << 20];
    for i in 0..zip.len() {
        if cancel.load(SeqCst) {
            return Err(Stop::Cancelled);
        }
        let mut entry = zip.by_index(i).map_err(|e| Stop::Failed(format!("The downloaded archive is damaged: {e}")))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(Stop::Failed(format!("The archive has an unsafe path: {}", entry.name().unwrap_or_default())));
        };
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(Stop::Failed(format!("The archive has an unsafe path: {}", entry.name().unwrap_or_default())));
        }
        let rel = if strip_top {
            let first = rel.components().next().map(|c| c.as_os_str().to_os_string());
            match (&top, first) {
                (None, Some(t)) => top = Some(t),
                (Some(t), Some(f)) if *t == f => {}
                _ => return Err(Stop::Failed("The archive doesn't have one top folder.".into())),
            }
            strip_first(&rel)
        } else {
            rel
        };
        if entry.is_symlink() || rel.as_os_str().is_empty() {
            continue;
        }
        let out = into.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut w = std::fs::File::create(&out)?;
        loop {
            if cancel.load(SeqCst) {
                return Err(Stop::Cancelled);
            }
            let n = entry.read(&mut buf).map_err(|e| Stop::Failed(format!("The downloaded archive is damaged: {e}")))?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
        }
        count += 1;
        progress(Step::Unpack { done: i as u64 + 1, total });
    }
    Ok(count)
}

/// Run the innoextract the plan already installed into `tools`.
fn inno_unpack(tools: &Path, exe: &Path, into: &Path) -> Result<(), Stop> {
    let tool = tools.join("innoextract").join("innoextract.exe");
    if !tool.is_file() {
        return Err(Stop::Failed("innoextract is missing.".into()));
    }
    let mut cmd = std::process::Command::new(&tool);
    cmd.arg("-s").arg("-d").arg(into).arg(exe).current_dir(into);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().map_err(|e| Stop::Failed(format!("innoextract: {e}")))?;
    if !out.status.success() {
        return Err(Stop::Failed(format!("innoextract: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(())
}

/// Move the 3rd-party Surge content out of the install, as setup.py does (to `<tools>/surge_unused`).
fn move_surge_third_party(tools: &Path, unpacked: &Path) -> Result<(), Stop> {
    let data = unpacked.join("Surge Synth Team").join("SurgeXTData");
    for sub in ["patches_3rdparty", "wavetables_3rdparty"] {
        let from = data.join(sub);
        if !from.exists() {
            continue;
        }
        let parked = tools.join("surge_unused");
        std::fs::create_dir_all(&parked)?;
        let to = parked.join(sub);
        if to.exists() {
            std::fs::remove_dir_all(&to)?;
        }
        rename_retry(&from, &to)?;
    }
    Ok(())
}

/// A rename that survives a virus scanner still looking at the unpacked files for a moment.
fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut wait = 100;
    loop {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && wait <= 3200 => {
                std::thread::sleep(Duration::from_millis(wait));
                wait *= 2;
            }
            r => return r,
        }
    }
}

/// Download, unpack into the temp folder, then move into place. Returns the unpacked file count.
pub async fn install_item(client: &reqwest::Client, tools: &Path, item: &Item, cancel: &AtomicBool, progress: &(dyn Fn(Step) + Sync)) -> Result<u64, Stop> {
    let dl = tools.join("dl");
    let temp = temp_of(tools, item);
    let mut archives = vec![];
    for f in &item.fetches {
        archives.push(fetch(client, &dl, f, cancel, progress).await?);
    }
    if temp.exists() {
        std::fs::remove_dir_all(&temp)?;
    }
    std::fs::create_dir_all(&temp)?;
    let unpacked = unpack(tools, item, &archives, &temp, cancel, progress);
    let result = match unpacked {
        Ok(count) => publish(tools, item, &temp, count),
        Err(e) => Err(e),
    };
    match result {
        Ok(count) => {
            for a in &archives {
                let _ = std::fs::remove_file(a);
            }
            // both only go when empty
            let _ = std::fs::remove_dir(tools.join("installing"));
            let _ = std::fs::remove_dir(&dl);
            Ok(count)
        }
        Err(e) => {
            // a partial unpack must not stay; the downloads stay so the next try needs no network
            let _ = std::fs::remove_dir_all(&temp);
            if !matches!(e, Stop::Cancelled) {
                // an archive that wouldn't unpack won't unpack again
                for a in &archives {
                    let _ = std::fs::remove_file(a);
                }
            }
            Err(e)
        }
    }
}

fn unpack(tools: &Path, item: &Item, archives: &[PathBuf], temp: &Path, cancel: &AtomicBool, progress: &(dyn Fn(Step) + Sync)) -> Result<u64, Stop> {
    let mut count = 0;
    for a in archives {
        match item.kind {
            Kind::Zip => count += unzip(a, temp, false, None, cancel, progress)?,
            Kind::GitZip => count += unzip(a, temp, true, item.commit.as_deref(), cancel, progress)?,
            Kind::Inno => {
                inno_unpack(tools, a, temp)?;
                count += count_files(temp);
            }
        }
    }
    if let Some(p) = item.expect {
        if !temp.join(p).exists() {
            return Err(Stop::Failed(format!("{}: the download didn't contain the expected files.", item.name)));
        }
    }
    if item.move_third_party {
        move_surge_third_party(tools, temp)?;
    }
    if let Some(stamp) = &item.stamp {
        std::fs::write(temp.join(".installed.json"), stamp.to_string())?;
    }
    Ok(count)
}

fn publish(tools: &Path, item: &Item, temp: &Path, count: u64) -> Result<u64, Stop> {
    let dest = dest_of(tools, item);
    if let Some(p) = dest.parent() {
        std::fs::create_dir_all(p)?;
    }
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    rename_retry(temp, &dest).map_err(|e| Stop::Failed(format!("{}: couldn't move into place: {e}", dest.display())))?;
    Ok(count)
}

/// Every regular file under `p`.
pub fn count_files(p: &Path) -> u64 {
    let Ok(dir) = std::fs::read_dir(p) else { return 0 };
    dir.flatten().map(|e| if e.path().is_dir() { count_files(&e.path()) } else { 1 }).sum()
}

pub fn client() -> Result<reqwest::Client, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .user_agent("music-editor")
        .build()
        .map_err(|e| e.to_string())
}

// ------------------------------------------------------------------ the two rows

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Missing,
    Queued,
    Running,
    Installed,
    Failed,
}

/// One row, as the page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub id: &'static str,
    pub name: &'static str,
    pub size: &'static str,
    pub status: Status,
    /// 0..1 while running.
    pub percent: f64,
    /// What it is doing now, like "Downloading sfizz".
    pub line: String,
    pub error: Option<String>,
    /// A download is partly done: the row offers to resume.
    pub partial: bool,
}

type Notify = Box<dyn Fn(&[Row]) + Send + Sync>;
type Finished = Box<dyn Fn(&[Group]) + Send + Sync>;

struct Inner {
    tools: PathBuf,
    plan: Result<Plan, String>,
    rows: Mutex<[Row; 2]>,
    queue: Mutex<VecDeque<Group>>,
    cancel: [AtomicBool; 2],
    busy: AtomicBool,
    notify: Notify,
    finished: Finished,
    last: Mutex<Instant>,
}

/// The background downloads. It outlives every dialog; the page asks for `rows` and listens to
/// `notify`. One row runs at a time, the other waits its turn.
#[derive(Clone)]
pub struct Downloader(Arc<Inner>);

impl Downloader {
    /// `finished` runs on the worker thread when the queue empties, with the rows that installed.
    pub fn new(tools: PathBuf, plan: Result<Plan, String>, notify: Notify, finished: Finished) -> Downloader {
        let row = |g: Group| Row { id: g.id(), name: g.name(), size: g.size(), status: Status::Missing, percent: 0.0, line: String::new(), error: None, partial: false };
        Downloader(Arc::new(Inner {
            tools,
            plan,
            rows: Mutex::new([row(Group::Synth), row(Group::Orchestra)]),
            queue: Mutex::new(VecDeque::new()),
            cancel: [AtomicBool::new(false), AtomicBool::new(false)],
            busy: AtomicBool::new(false),
            notify,
            finished,
            last: Mutex::new(Instant::now() - NOTIFY_EVERY),
        }))
    }

    /// The rows as they stand, read from the disk unless a row is waiting or running.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = self.0.rows.lock().unwrap();
        for g in Group::ALL {
            let r = &mut rows[g.index()];
            if matches!(r.status, Status::Queued | Status::Running) {
                continue;
            }
            let Ok(plan) = &self.0.plan else { continue };
            let items = plan.items(g);
            let done = !items.is_empty() && items.iter().all(|i| is_installed(&self.0.tools, i));
            let partial = items.iter().any(|i| !is_installed(&self.0.tools, i) && has_partial(&self.0.tools, i));
            r.partial = partial;
            if done {
                r.status = Status::Installed;
                r.error = None;
                r.percent = 1.0;
            } else if r.status != Status::Failed {
                r.status = Status::Missing;
            }
        }
        rows.to_vec()
    }

    /// Queue a row; a missing plan or a row already going is reported or ignored.
    pub fn start(&self, g: Group) -> Result<(), String> {
        let plan = self.0.plan.as_ref().map_err(|e| e.clone())?;
        if plan.items(g).is_empty() {
            return Err("There is nothing to download.".into());
        }
        {
            let mut rows = self.0.rows.lock().unwrap();
            let r = &mut rows[g.index()];
            if matches!(r.status, Status::Queued | Status::Running) {
                return Ok(());
            }
            r.status = Status::Queued;
            r.percent = 0.0;
            r.line = String::new();
            r.error = None;
        }
        self.0.cancel[g.index()].store(false, SeqCst);
        self.0.queue.lock().unwrap().push_back(g);
        self.0.push(true);
        if !self.0.busy.swap(true, SeqCst) {
            let me = self.0.clone();
            std::thread::Builder::new().name("free-instruments".into()).spawn(move || me.run()).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Stop a row. Its partial download stays for the next try.
    pub fn cancel(&self, g: Group) {
        self.0.cancel[g.index()].store(true, SeqCst);
        let mut queue = self.0.queue.lock().unwrap();
        let waiting = queue.iter().position(|x| *x == g);
        if let Some(i) = waiting {
            queue.remove(i);
            drop(queue);
            let mut rows = self.0.rows.lock().unwrap();
            rows[g.index()].status = Status::Missing;
            rows[g.index()].line = String::new();
            drop(rows);
            self.0.push(true);
        }
    }
}

impl Inner {
    fn push(&self, always: bool) {
        let mut last = self.last.lock().unwrap();
        if !always && last.elapsed() < NOTIFY_EVERY {
            return;
        }
        *last = Instant::now();
        drop(last);
        let rows = self.rows.lock().unwrap().to_vec();
        (self.notify)(&rows);
    }

    fn run(self: Arc<Self>) {
        let mut installed = vec![];
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
        let client = client();
        loop {
            let next = {
                let mut q = self.queue.lock().unwrap();
                let n = q.pop_front();
                if n.is_none() {
                    // cleared under the queue's lock, so a start after this spawns a new worker
                    self.busy.store(false, SeqCst);
                }
                n
            };
            let Some(g) = next else { break };
            let result = match (&rt, &client) {
                (Ok(rt), Ok(client)) => rt.block_on(self.run_group(g, client)),
                (Err(e), _) => Err(Stop::Failed(e.to_string())),
                (_, Err(e)) => Err(Stop::Failed(e.clone())),
            };
            let mut rows = self.rows.lock().unwrap();
            let r = &mut rows[g.index()];
            r.line = String::new();
            match result {
                Ok(()) => {
                    r.status = Status::Installed;
                    r.percent = 1.0;
                    r.error = None;
                    installed.push(g);
                }
                Err(Stop::Cancelled) => {
                    r.status = Status::Missing;
                    r.percent = 0.0;
                }
                Err(Stop::Failed(why)) => {
                    eprintln!("free instruments: {}: {why}", g.id());
                    r.status = Status::Failed;
                    r.percent = 0.0;
                    r.error = Some(why);
                }
            }
            drop(rows);
            self.push(true);
        }
        (self.finished)(&installed);
    }

    async fn run_group(self: &Arc<Self>, g: Group, client: &reqwest::Client) -> Result<(), Stop> {
        let plan = self.plan.as_ref().map_err(|e| Stop::Failed(e.clone()))?;
        let items = plan.items(g);
        let total: u64 = items.iter().map(|i| i.weight).sum::<u64>().max(1);
        let mut done_weight = 0u64;
        {
            let mut rows = self.rows.lock().unwrap();
            rows[g.index()].status = Status::Running;
        }
        for item in items {
            if !is_installed(&self.tools, item) {
                let me = self.clone();
                let (name, weight, base) = (item.name.clone(), item.weight, done_weight);
                let progress = move |step: Step| {
                    let (line, fraction) = match step {
                        Step::Download { done, total } => {
                            let t = total.filter(|t| *t > 0).unwrap_or(weight.max(1)) as f64;
                            (format!("Downloading {name}"), (done as f64 / t).min(1.0) * (1.0 - UNPACK_SHARE))
                        }
                        Step::Check => (format!("Checking {name}"), 1.0 - UNPACK_SHARE),
                        Step::Unpack { done, total } => (format!("Unpacking {name}"), (1.0 - UNPACK_SHARE) + UNPACK_SHARE * done as f64 / total.max(1) as f64),
                    };
                    let percent = (base as f64 + weight as f64 * fraction) / total as f64;
                    {
                        let mut rows = me.rows.lock().unwrap();
                        let r = &mut rows[g.index()];
                        r.status = Status::Running;
                        r.percent = percent.min(0.99);
                        r.line = line;
                    }
                    me.push(false);
                };
                install_item(client, &self.tools, item, &self.cancel[g.index()], &progress).await?;
            }
            done_weight += item.weight;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ the first-launch offer

fn asked_file() -> PathBuf {
    crate::settings::settings_file().with_file_name("free_instruments.toml")
}

/// Did the user already answer the first-launch offer?
pub fn was_asked() -> bool {
    was_asked_in(&asked_file())
}

fn was_asked_in(file: &Path) -> bool {
    std::fs::read_to_string(file).ok().and_then(|t| t.parse::<toml::Table>().ok()).and_then(|t| t.get("asked").and_then(|v| v.as_bool())).unwrap_or(false)
}

pub fn set_asked() -> Result<(), String> {
    set_asked_in(&asked_file())
}

fn set_asked_in(file: &Path) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    music_model::durable::write(file, &file.with_extension("toml.tmp"), b"asked = true\n")
}

/// The page's view: the rows, and whether to show the first-launch offer now.
pub fn state_json(rows: &[Row]) -> Value {
    let missing = rows.iter().any(|r| matches!(r.status, Status::Missing | Status::Failed));
    json!({ "groups": rows, "offer": missing && !was_asked() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicUsize;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("music_free_instruments_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn none() -> impl Fn(Step) + Sync {
        |_| {}
    }

    fn sha(data: &[u8]) -> String {
        Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// A zip of (name, bytes), with `comment` as the archive comment.
    fn zip_bytes(entries: &[(&str, &[u8])], comment: &str) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut out);
            z.set_comment(comment.to_string()).unwrap();
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            for (name, data) in entries {
                z.start_file(*name, opts).unwrap();
                z.write_all(data).unwrap();
            }
            z.finish().unwrap();
        }
        out.into_inner()
    }

    fn fetch_of(url: String, file: &str, data: &[u8]) -> Fetch {
        Fetch { url, file: file.into(), sha256: Some(sha(data)), size: Some(data.len() as u64) }
    }

    fn item(name: &str, dest: &str, kind: Kind, fetches: Vec<Fetch>, commit: Option<&str>) -> Item {
        Item { name: name.into(), dest: dest.into(), kind, fetches, commit: commit.map(str::to_string), stamp: None, expect: None, move_third_party: false, weight: 1 }
    }

    /// A one-file HTTP server. `ranges` false: it ignores Range, like GitHub's commit zips.
    /// Counts requests and keeps the last Range header.
    struct Server {
        url: String,
        requests: Arc<AtomicUsize>,
        last_range: Arc<Mutex<Option<String>>>,
    }

    fn serve(data: Vec<u8>, ranges: bool) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(AtomicUsize::new(0));
        let last_range = Arc::new(Mutex::new(None));
        let (rq, lr) = (requests.clone(), last_range.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                rq.fetch_add(1, SeqCst);
                handle(stream, &data, ranges, &lr);
            }
        });
        Server { url: format!("http://127.0.0.1:{port}/file"), requests, last_range }
    }

    fn handle(mut stream: TcpStream, data: &[u8], ranges: bool, last_range: &Mutex<Option<String>>) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut range = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                break;
            }
            let lower = line.to_ascii_lowercase();
            if let Some(v) = lower.strip_prefix("range: bytes=") {
                range = v.trim().trim_end_matches('-').parse::<usize>().ok();
                *last_range.lock().unwrap() = Some(v.trim().to_string());
            }
        }
        match range.filter(|_| ranges) {
            Some(start) if start <= data.len() => {
                let head = format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len() - 1, data.len(), data.len() - start);
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&data[start..]);
            }
            _ => {
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len());
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(data);
            }
        }
    }

    fn block<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    fn install(tools: &Path, it: &Item) -> Result<u64, Stop> {
        let c = client().unwrap();
        block(install_item(&c, tools, it, &AtomicBool::new(false), &none()))
    }

    #[test]
    fn unzip_keeps_the_top_folder_for_a_plain_zip() {
        let d = scratch("zip_plain");
        let bytes = zip_bytes(&[("Top/a.wav", b"aa"), ("Top/sub/b.wav", b"bb")], "");
        let z = d.join("a.zip");
        std::fs::write(&z, bytes).unwrap();
        let n = unzip(&z, &d.join("out"), false, None, &AtomicBool::new(false), &none()).unwrap();
        assert_eq!(n, 2);
        assert_eq!(std::fs::read(d.join("out/Top/sub/b.wav")).unwrap(), b"bb");
    }

    #[test]
    fn unzip_drops_github_s_top_folder_and_checks_the_commit() {
        let d = scratch("zip_git");
        let bytes = zip_bytes(&[("repo-abc123/a.wav", b"aa"), ("repo-abc123/sub/b.wav", b"bb")], "abc123");
        let z = d.join("a.zip");
        std::fs::write(&z, &bytes).unwrap();
        let n = unzip(&z, &d.join("out"), true, Some("abc123"), &AtomicBool::new(false), &none()).unwrap();
        assert_eq!(n, 2);
        assert_eq!(std::fs::read(d.join("out/sub/b.wav")).unwrap(), b"bb");
        let e = unzip(&z, &d.join("out2"), true, Some("deadbeef"), &AtomicBool::new(false), &none()).unwrap_err();
        assert!(matches!(e, Stop::Failed(m) if m.contains("expected version")));
    }

    #[test]
    fn unzip_refuses_a_path_outside_the_folder() {
        let d = scratch("zip_slip");
        let bytes = zip_bytes(&[("../evil.txt", b"x")], "");
        let z = d.join("a.zip");
        std::fs::write(&z, bytes).unwrap();
        let e = unzip(&z, &d.join("out"), false, None, &AtomicBool::new(false), &none()).unwrap_err();
        assert!(matches!(e, Stop::Failed(m) if m.contains("unsafe path")));
        assert!(!d.join("evil.txt").exists());
    }

    #[test]
    fn a_hash_mismatch_fails_and_leaves_nothing_behind() {
        let d = scratch("hash");
        let tools = d.join("tools");
        let zipdata = zip_bytes(&[("Top/a.wav", b"aa")], "");
        let srv = serve(zipdata.clone(), true);
        let mut f = fetch_of(srv.url.clone(), "x.zip", &zipdata);
        f.sha256 = Some("00".repeat(32));
        let it = item("x", "libs/x", Kind::Zip, vec![f], None);
        let e = install(&tools, &it).unwrap_err();
        assert!(matches!(&e, Stop::Failed(m) if m.contains("checksum")), "{e:?}");
        assert!(!tools.join("libs/x").exists(), "no folder");
        assert!(!tools.join("dl/x.zip").exists(), "no final file");
        assert!(!tools.join("dl/x.zip.part").exists(), "the bad bytes are gone, so the next try starts clean");
        assert!(!is_installed(&tools, &it));
    }

    #[test]
    fn a_damaged_zip_leaves_no_partial_install_and_can_be_retried() {
        let d = scratch("partial");
        let tools = d.join("tools");
        let broken = b"this is not a zip".to_vec();
        let srv = serve(broken.clone(), true);
        let it = item("x", "libs/x", Kind::Zip, vec![fetch_of(srv.url.clone(), "x.zip", &broken)], None);
        assert!(install(&tools, &it).is_err());
        assert!(!tools.join("libs/x").exists(), "no folder in place");
        assert!(!is_installed(&tools, &it));
        assert_eq!(count_files(&tools.join("installing")), 0, "no leftover unpack");
        assert!(!tools.join("dl/x.zip").exists(), "a bad archive isn't kept");
    }

    #[test]
    fn a_library_installs_with_setup_py_s_stamp() {
        let d = scratch("stamp");
        let tools = d.join("tools");
        let zipdata = zip_bytes(&[("Top/a.wav", b"aa"), ("Top/b.sfz", b"<region>")], "");
        let srv = serve(zipdata.clone(), true);
        let mut it = item("lib", "libs/lib", Kind::Zip, vec![fetch_of(srv.url.clone(), "lib.zip", &zipdata)], None);
        let hash = sha(&zipdata);
        it.stamp = Some(json!({ "name": "lib", "files": [hash] }));
        assert!(!is_installed(&tools, &it));
        assert_eq!(install(&tools, &it).unwrap(), 2);
        assert!(is_installed(&tools, &it), "stamp matches");
        assert_eq!(std::fs::read(tools.join("libs/lib/Top/a.wav")).unwrap(), b"aa");
        assert!(!tools.join("dl/lib.zip").exists(), "the archive is deleted once installed");
        assert!(!tools.join("installing/libs_lib").exists());
        // a lock change means a new install
        it.stamp = Some(json!({ "name": "lib", "files": ["other"] }));
        assert!(!is_installed(&tools, &it));
    }

    #[test]
    fn a_partial_download_resumes_with_a_range_request() {
        let d = scratch("resume");
        let tools = d.join("tools");
        let zipdata = zip_bytes(&[("Top/a.wav", &vec![7u8; 200_000])], "");
        let srv = serve(zipdata.clone(), true);
        let it = item("x", "libs/x", Kind::Zip, vec![fetch_of(srv.url.clone(), "x.zip", &zipdata)], None);
        std::fs::create_dir_all(tools.join("dl")).unwrap();
        std::fs::write(tools.join("dl/x.zip.part"), &zipdata[..50_000]).unwrap();
        install(&tools, &it).unwrap();
        assert_eq!(srv.requests.load(SeqCst), 1);
        assert_eq!(srv.last_range.lock().unwrap().as_deref(), Some("50000-"));
        assert_eq!(std::fs::read(tools.join("libs/x/Top/a.wav")).unwrap().len(), 200_000);
    }

    #[test]
    fn a_server_without_ranges_restarts_from_zero() {
        let d = scratch("noranges");
        let tools = d.join("tools");
        let zipdata = zip_bytes(&[("Top/a.wav", b"aa")], "");
        let srv = serve(zipdata.clone(), false);
        let it = item("x", "libs/x", Kind::Zip, vec![fetch_of(srv.url.clone(), "x.zip", &zipdata)], None);
        std::fs::create_dir_all(tools.join("dl")).unwrap();
        std::fs::write(tools.join("dl/x.zip.part"), b"stale bytes from before").unwrap();
        install(&tools, &it).unwrap();
        assert_eq!(std::fs::read(tools.join("libs/x/Top/a.wav")).unwrap(), b"aa");
    }

    #[test]
    fn a_cancel_keeps_the_partial_download_and_no_install() {
        let d = scratch("cancel");
        let tools = d.join("tools");
        let zipdata = zip_bytes(&[("Top/a.wav", &vec![1u8; 2_000_000])], "");
        let srv = serve(zipdata.clone(), true);
        let it = item("x", "libs/x", Kind::Zip, vec![fetch_of(srv.url.clone(), "x.zip", &zipdata)], None);
        let c = client().unwrap();
        let cancel = AtomicBool::new(false);
        let stop = || cancel.store(true, SeqCst);
        let progress = move |s: Step| {
            if matches!(s, Step::Download { .. }) {
                stop();
            }
        };
        let r = block(install_item(&c, &tools, &it, &cancel, &progress));
        assert_eq!(r, Err(Stop::Cancelled));
        assert!(!tools.join("libs/x").exists());
        assert!(!is_installed(&tools, &it));
        assert!(tools.join("dl/x.zip.part").exists(), "the partial download stays");
        assert!(has_partial(&tools, &it));
        // the next run resumes and finishes
        install(&tools, &it).unwrap();
        assert!(is_installed(&tools, &it));
    }

    #[test]
    fn a_stale_temp_folder_is_cleared_before_unpacking() {
        let d = scratch("stale");
        let tools = d.join("tools");
        std::fs::create_dir_all(tools.join("installing/libs_x/old")).unwrap();
        std::fs::write(tools.join("installing/libs_x/old/leftover.wav"), b"from a crash").unwrap();
        let zipdata = zip_bytes(&[("Top/a.wav", b"aa")], "");
        let srv = serve(zipdata.clone(), true);
        let it = item("x", "libs/x", Kind::Zip, vec![fetch_of(srv.url.clone(), "x.zip", &zipdata)], None);
        install(&tools, &it).unwrap();
        assert!(!tools.join("libs/x/old").exists(), "the crash's files did not land in the install");
        assert!(tools.join("libs/x/Top/a.wav").exists());
    }

    #[test]
    fn surge_third_party_content_moves_out_before_install() {
        let d = scratch("surge");
        let tools = d.join("tools");
        let zipdata = zip_bytes(
            &[
                ("Surge Synth Team/SurgeXTData/patches_factory/a.fxp", b"a"),
                ("Surge Synth Team/SurgeXTData/patches_3rdparty/b.fxp", b"b"),
                ("Surge Synth Team/SurgeXTData/wavetables_3rdparty/c.wav", b"c"),
            ],
            "",
        );
        let srv = serve(zipdata.clone(), true);
        let mut it = item("surge-xt", "surge-xt", Kind::Zip, vec![fetch_of(srv.url.clone(), "s.zip", &zipdata)], None);
        it.expect = Some("Surge Synth Team");
        it.move_third_party = true;
        install(&tools, &it).unwrap();
        let data = tools.join("surge-xt/Surge Synth Team/SurgeXTData");
        assert!(data.join("patches_factory/a.fxp").exists());
        assert!(!data.join("patches_3rdparty").exists());
        assert!(!data.join("wavetables_3rdparty").exists());
        assert!(tools.join("surge_unused/patches_3rdparty/b.fxp").exists());
        assert!(tools.join("surge_unused/wavetables_3rdparty/c.wav").exists());
        assert!(is_installed(&tools, &it));
    }

    #[test]
    fn a_download_missing_the_expected_path_is_refused() {
        let d = scratch("expect");
        let tools = d.join("tools");
        let zipdata = zip_bytes(&[("something/else.txt", b"x")], "");
        let srv = serve(zipdata.clone(), true);
        let mut it = item("surge-xt", "surge-xt", Kind::Zip, vec![fetch_of(srv.url.clone(), "s.zip", &zipdata)], None);
        it.expect = Some("Surge Synth Team");
        assert!(matches!(install(&tools, &it), Err(Stop::Failed(m)) if m.contains("expected files")));
        assert!(!tools.join("surge-xt").exists());
    }

    #[test]
    fn the_real_lock_and_catalogue_give_the_expected_rows() {
        let code = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let plan = plan_for(&code).unwrap();
        let names = |v: &[Item]| v.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&plan.synth), ["innoextract", "sfizz", "surge-xt"]);
        let orch = names(&plan.orchestra);
        assert_eq!(&orch[..2], ["VSCO-2-CE", "VCSL"]);
        for lib in ["big_rusty_drums", "gogodze_phu_1", "gogodze_phu_2", "jsteeldrum", "swirly_drums"] {
            assert!(orch.iter().any(|n| n == lib), "{lib} missing from {orch:?}");
        }
        for it in plan.synth.iter().chain(plan.orchestra.iter()) {
            assert!(!it.fetches.is_empty(), "{} has no download", it.name);
            for f in &it.fetches {
                assert!(f.url.starts_with("https://github.com/"), "{} comes from {}", it.name, f.url);
                if it.kind != Kind::GitZip {
                    assert!(f.sha256.as_deref().is_some_and(|s| s.len() == 64), "{} has no sha256", it.name);
                }
            }
        }
        let vsco = plan.orchestra.iter().find(|i| i.name == "VSCO-2-CE").unwrap();
        assert_eq!(vsco.kind, Kind::GitZip);
        assert!(vsco.fetches[0].url.ends_with("/archive/440300901dfe9275fd84e0b7763af1f8443ae62e.zip"), "{}", vsco.fetches[0].url);
        assert_eq!(vsco.dest, "VSCO-2-CE");
    }

    #[test]
    fn a_catalogue_entry_for_a_library_the_lock_lacks_is_an_error() {
        let lock = r#"{"assets": [], "libraries": []}"#;
        let cat = r#"{"instruments": {"a": {"engine": "sfizz", "source": "libs:gone/a.sfz"}}}"#.to_string();
        let e = plan_from(lock, &[cat]).unwrap_err();
        assert!(e.contains("gone"), "{e}");
    }

    #[test]
    fn an_unsupported_library_kind_is_an_error() {
        let lock = r#"{"assets": [], "libraries": [{"name":"s","kind":"rar","dest":"libs/s","files":[{"name":"s.rar","url":"https://x/s.rar","size":1,"sha256":"aa"}]}]}"#;
        let cat = r#"{"instruments": {"a": {"engine": "sfizz", "source": "libs:s/a.sfz"}}}"#.to_string();
        assert!(plan_from(lock, &[cat]).unwrap_err().contains("rar"));
    }

    #[test]
    fn asked_is_kept_between_runs() {
        let d = scratch("asked");
        let f = d.join("free_instruments.toml");
        assert!(!was_asked_in(&f));
        set_asked_in(&f).unwrap();
        assert!(was_asked_in(&f));
    }
}
