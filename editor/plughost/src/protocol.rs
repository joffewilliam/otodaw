//! Control messages between the client and a host process.
//!
//! Control traffic (load, prepare, parameters, state, editor) goes over two named pipes, one per
//! direction, as frames: `u32 json_len`, `u32 bin_len`, the JSON, then `bin_len` raw bytes (plugin
//! state). Audio never goes over the pipes; it goes through shared memory (`shm`).

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

/// Bumped when a message or the shared memory layout changes. The client checks it on start.
pub const PROTOCOL_VERSION: u32 = 5;

/// What the window around a plugin's editor allows.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
pub struct EditorFit {
    /// The window's DPI / 96 (1.5 at 150%), passed on to the plugin. None: the plugin isn't told.
    pub scale: Option<f64>,
    /// The largest editor that fits the monitor, in physical pixels. None: no limit.
    pub max_size: Option<(u32, u32)>,
}

/// Frames larger than this are refused (a broken or hostile peer can't make us allocate more).
pub const MAX_FRAME: usize = 512 << 20;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Vst3,
    Clap,
    /// Plugins built into the host for tests: `internal:sine`.
    Internal,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Vst3 => "vst3",
            Format::Clap => "clap",
            Format::Internal => "internal",
        }
    }
    pub fn parse(s: &str) -> Option<Format> {
        match s {
            "vst3" => Some(Format::Vst3),
            "clap" => Some(Format::Clap),
            "internal" => Some(Format::Internal),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Instrument,
    Effect,
    Other,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct BusInfo {
    pub name: String,
    pub channels: u32,
    /// The main bus; others are aux buses (sidechain inputs, extra outputs).
    pub main: bool,
}

/// What a loaded plugin reports.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct PluginInfo {
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub kind: Kind,
    /// VST3 class id (32 hex digits) or CLAP plugin id.
    pub class_id: String,
    pub inputs: Vec<BusInfo>,
    pub outputs: Vec<BusInfo>,
    pub has_editor: bool,
}

/// One parameter. Values on the client side are always normalized 0..1 (VST3 style); `min`
/// and `max` give the plugin's own range for display.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ParamInfo {
    pub id: u32,
    pub name: String,
    pub short_name: String,
    pub unit: String,
    pub group: String,
    pub min: f64,
    pub max: f64,
    /// Normalized default.
    pub default: f64,
    /// 0 = continuous, otherwise the number of steps (a switch has 1).
    pub steps: u32,
    pub automatable: bool,
    pub read_only: bool,
    pub hidden: bool,
    pub bypass: bool,
}

/// Which buses are active for processing, and how many flat channels that gives. The client
/// and the host both use this, so shared memory channel `n` means the same thing on both sides:
/// the main input bus, then the first aux input when `sidechain` is on; the main output bus only
/// (or the first output bus when none is flagged main), or with `multi_out` every output bus in
/// index order, up to `MAX_OUT_CHANNELS` flat channels.
/// The most flat output channels a plugin runs with (the shared block's limit).
pub const MAX_OUT_CHANNELS: u32 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveBuses {
    /// (bus index, channels) in shared-memory order.
    pub inputs: Vec<(usize, u32)>,
    pub outputs: Vec<(usize, u32)>,
}

impl ActiveBuses {
    pub fn new(info: &PluginInfo, sidechain: bool, multi_out: bool) -> ActiveBuses {
        let mut inputs = Vec::new();
        // an instrument whose only input is a sidechain gets no input unless asked
        if let Some(m) = info.inputs.iter().position(|b| b.main) {
            inputs.push((m, info.inputs[m].channels));
        }
        if sidechain {
            if let Some(a) = info.inputs.iter().position(|b| !b.main) {
                inputs.push((a, info.inputs[a].channels));
            }
        }
        // outputs: the main bus, or the first one when none is flagged main
        let out = info.outputs.iter().position(|b| b.main).or(if info.outputs.is_empty() { None } else { Some(0) });
        let mut outputs: Vec<(usize, u32)> = out.map(|m| vec![(m, info.outputs[m].channels)]).unwrap_or_default();
        if multi_out {
            let mut flat = outputs.iter().map(|b| b.1).sum::<u32>();
            for (i, b) in info.outputs.iter().enumerate() {
                if Some(i) != out && b.channels > 0 && flat + b.channels <= MAX_OUT_CHANNELS {
                    outputs.push((i, b.channels));
                    flat += b.channels;
                }
            }
            outputs.sort_unstable_by_key(|b| b.0);
        }
        ActiveBuses { inputs, outputs }
    }
    pub fn in_channels(&self) -> u32 {
        self.inputs.iter().map(|b| b.1).sum()
    }
    pub fn out_channels(&self) -> u32 {
        self.outputs.iter().map(|b| b.1).sum()
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Hello,
    Load { inst: u32, format: Format, path: String, class_id: Option<String> },
    Unload { inst: u32 },
    Prepare {
        inst: u32,
        sample_rate: f64,
        max_block: u32,
        offline: bool,
        sidechain: bool,
        multi_out: bool,
        shm: String,
        req_event: String,
        done_event: String,
    },
    /// Stops processing (audio thread exits, plugin deactivated). Prepare again to resume.
    Release { inst: u32 },
    Params { inst: u32 },
    GetParam { inst: u32, id: u32 },
    /// Every parameter's normalized value in one call.
    Values { inst: u32 },
    SetParam { inst: u32, id: u32, value: f64 },
    ParamText { inst: u32, id: u32, value: f64 },
    GetState { inst: u32 },
    /// State bytes follow in the frame's binary part.
    SetState { inst: u32 },
    OpenEditor { inst: u32, parent: u64, fit: EditorFit },
    /// The editor's window moved to a monitor with another scale, or another work area.
    FitEditor { inst: u32, fit: EditorFit },
    CloseEditor { inst: u32 },
    Latency { inst: u32 },
    /// Test only: the host process crashes right away (`internal` plugins only, or any instance
    /// when the host was started with `--test-hooks`).
    TestCrash { inst: u32 },
    /// Test only: the next process call on this instance never returns.
    TestHang { inst: u32 },
    Shutdown,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    Error { message: String },
    Hello { version: u32, pid: u32 },
    Loaded { info: PluginInfo },
    Prepared { latency: u32, tail: u32 },
    Params { params: Vec<ParamInfo> },
    Value { value: f64, text: String },
    /// (id, normalized value) for every parameter, in list order.
    Values { values: Vec<(u32, f64)> },
    Text { text: String },
    /// State bytes are in the frame's binary part.
    State,
    Editor { width: u32, height: u32 },
    Latency { latency: u32, tail: u32 },
}

/// Messages the host sends without being asked.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "notice", rename_all = "snake_case")]
pub enum Notice {
    LatencyChanged { inst: u32, latency: u32 },
    /// Parameter names, ranges or many values changed: read the list again.
    ParamsChanged { inst: u32 },
    EditorResized { inst: u32, width: u32, height: u32 },
    /// The plugin asks to be reloaded (VST3 kReloadComponent, CLAP request_restart).
    RestartRequested { inst: u32 },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct RequestFrame {
    pub id: u64,
    pub req: Request,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct HostFrame {
    /// 0 for notices.
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Reply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<Notice>,
}

pub fn write_frame(w: &mut impl Write, json: &[u8], bin: &[u8]) -> io::Result<()> {
    if json.len() > MAX_FRAME || bin.len() > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame too large"));
    }
    let mut head = [0u8; 8];
    head[..4].copy_from_slice(&(json.len() as u32).to_le_bytes());
    head[4..].copy_from_slice(&(bin.len() as u32).to_le_bytes());
    w.write_all(&head)?;
    w.write_all(json)?;
    w.write_all(bin)?;
    w.flush()
}

/// Reads one frame. `Ok(None)` at a clean end of stream (the peer closed the pipe).
pub fn read_frame(r: &mut impl Read) -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    let mut head = [0u8; 8];
    let mut got = 0;
    while got < 8 {
        match r.read(&mut head[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe && got == 0 => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    let jl = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
    let bl = u32::from_le_bytes(head[4..].try_into().unwrap()) as usize;
    if jl > MAX_FRAME || bl > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut json = vec![0u8; jl];
    r.read_exact(&mut json)?;
    let mut bin = vec![0u8; bl];
    r.read_exact(&mut bin)?;
    Ok(Some((json, bin)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let mut buf = Vec::new();
        let f = RequestFrame { id: 7, req: Request::SetParam { inst: 2, id: 9, value: 0.25 } };
        write_frame(&mut buf, &serde_json::to_vec(&f).unwrap(), b"\x00\x01\x02").unwrap();
        write_frame(&mut buf, b"{}", b"").unwrap();
        let mut r = &buf[..];
        let (j, b) = read_frame(&mut r).unwrap().unwrap();
        let back: RequestFrame = serde_json::from_slice(&j).unwrap();
        assert_eq!(back.id, 7);
        assert!(matches!(back.req, Request::SetParam { inst: 2, id: 9, value } if value == 0.25));
        assert_eq!(b, vec![0, 1, 2]);
        let (j, b) = read_frame(&mut r).unwrap().unwrap();
        assert_eq!(j, b"{}");
        assert!(b.is_empty());
        assert!(read_frame(&mut r).unwrap().is_none());
    }

    #[test]
    fn truncated_frame_is_an_error() {
        let mut buf = Vec::new();
        write_frame(&mut buf, b"{\"a\":1}", b"xyz").unwrap();
        buf.truncate(buf.len() - 2);
        assert!(read_frame(&mut &buf[..]).is_err());
    }

    #[test]
    fn oversize_header_is_refused() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(u32::MAX).to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        assert!(read_frame(&mut &buf[..]).is_err());
    }

    #[test]
    fn host_frames_carry_replies_or_notices() {
        let r = HostFrame { id: 3, reply: Some(Reply::Prepared { latency: 64, tail: 0 }), notice: None };
        let s = serde_json::to_string(&r).unwrap();
        assert!(!s.contains("notice"));
        let back: HostFrame = serde_json::from_str(&s).unwrap();
        assert!(matches!(back.reply, Some(Reply::Prepared { latency: 64, tail: 0 })));
        let n = HostFrame { id: 0, reply: None, notice: Some(Notice::ParamsChanged { inst: 1 }) };
        let back: HostFrame = serde_json::from_str(&serde_json::to_string(&n).unwrap()).unwrap();
        assert_eq!(back.notice, Some(Notice::ParamsChanged { inst: 1 }));
    }

    fn info(inputs: Vec<BusInfo>, outputs: Vec<BusInfo>) -> PluginInfo {
        PluginInfo { name: String::new(), vendor: String::new(), version: String::new(), kind: Kind::Other, class_id: String::new(), inputs, outputs, has_editor: false }
    }

    fn bus(channels: u32, main: bool) -> BusInfo {
        BusInfo { name: String::new(), channels, main }
    }

    #[test]
    fn active_buses_pick_main_and_sidechain() {
        // an effect with a sidechain
        let fx = info(vec![bus(2, true), bus(1, false)], vec![bus(2, true)]);
        assert_eq!(ActiveBuses::new(&fx, false, false), ActiveBuses { inputs: vec![(0, 2)], outputs: vec![(0, 2)] });
        let sc = ActiveBuses::new(&fx, true, false);
        assert_eq!(sc.inputs, vec![(0, 2), (1, 1)]);
        assert_eq!((sc.in_channels(), sc.out_channels()), (3, 2));
        // an instrument with only a sidechain input and three output buses (Surge XT)
        let synth = info(vec![bus(2, false)], vec![bus(2, true), bus(2, true), bus(2, true)]);
        assert_eq!(ActiveBuses::new(&synth, false, false), ActiveBuses { inputs: vec![], outputs: vec![(0, 2)] });
        assert_eq!(ActiveBuses::new(&synth, true, false).inputs, vec![(0, 2)]);
        // with multi-output on, all three
        assert_eq!(ActiveBuses::new(&synth, false, true).outputs, vec![(0, 2), (1, 2), (2, 2)]);
        // no output flagged main
        let odd = info(vec![], vec![bus(1, false), bus(2, false)]);
        assert_eq!(ActiveBuses::new(&odd, false, false).outputs, vec![(0, 1)]);
        assert_eq!(ActiveBuses::new(&odd, false, true).outputs, vec![(0, 1), (1, 2)]);
        // never more channels than the shared block has
        let many = info(vec![], vec![bus(8, true), bus(8, false), bus(2, false)]);
        assert_eq!(ActiveBuses::new(&many, false, true).out_channels(), 16);
    }
}
