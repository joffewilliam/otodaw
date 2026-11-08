//! The transport tools (`play`, `stop`, `seek`, `loop`, `record`): the agent moves the playhead
//! of the open editor, under the user's rules.
//!
//! - They work only while an agent turn runs (`Turn`), and only with the settings `[agent] play`
//!   (default on) and `record` (default off), read at each call.
//! - The user's playback stays theirs. The agent starts playback only from a stop, and moves or
//!   stops only playback it started.
//! - While a recording the agent did not start is going, no tool runs (`Transports::user_recording`).
//! - A recording pass the agent started stops when its turn ends.
//!
//! The editor does the work (`Host::transport`). Sound goes to the device the editor opened, so
//! `MUSIC_EDITOR_MUTE=1` keeps it silent.

use super::{bar_beat, Host, Status};
use crate::mixer::BarGrid;
use rmcp::model::JsonObject;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One transport action for the editor.
#[derive(Clone, Debug, PartialEq)]
pub enum Transport {
    Play,
    Stop,
    /// Frame at the editor's sample rate.
    Seek(u64),
    /// Loop frames a..b (b exclusive).
    Loop(u64, u64),
    RecordStart(RecordPass),
    /// Stop recording; `keep` false drops the takes.
    RecordStop { keep: bool },
}

/// A recording pass, as the record panel starts one. Bars are 1-based and inclusive.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordPass {
    pub track: String,
    pub from_bar: i64,
    pub punch: Option<(i64, i64)>,
    pub loop_bars: Option<(i64, i64)>,
    pub count_in: u32,
}

/// What the settings let the agent do with the transport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentTransport {
    pub play: bool,
    pub record: bool,
}

impl Default for AgentTransport {
    fn default() -> Self {
        AgentTransport { play: true, record: false }
    }
}

/// Counts the agent turns that are running. The chat holds a guard from `enter` for each turn.
#[derive(Clone, Default)]
pub struct Turn {
    n: Arc<AtomicUsize>,
    end: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
}

/// A running turn; dropping it ends the turn.
pub struct TurnGuard(Turn);

impl Turn {
    pub fn new() -> Turn {
        Turn::default()
    }

    pub fn enter(&self) -> TurnGuard {
        self.n.fetch_add(1, Ordering::SeqCst);
        TurnGuard(self.clone())
    }

    pub fn running(&self) -> bool {
        self.n.load(Ordering::SeqCst) > 0
    }

    pub(super) fn on_end(&self, f: Arc<dyn Fn() + Send + Sync>) {
        *self.end.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        if self.0.n.fetch_sub(1, Ordering::SeqCst) == 1 {
            let f = self.0.end.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(f) = f {
                f();
            }
        }
    }
}

#[derive(Default)]
struct Owned {
    /// When the agent started playing; Some while the playback is the agent's.
    play: Option<Instant>,
    /// The agent's recording pass is going.
    rec: bool,
}

pub(super) struct Transports {
    pub turn: Turn,
    owned: Mutex<Owned>,
}

const USER_RECORDING: &str = "The user is recording. Nothing runs until they stop; try again then.";
const USER_PLAYING: &str = "The user is playing the song, so the transport is theirs. Try again when it is stopped.";
const NO_PLAY: &str = "The user has not allowed the agent to play. It is a switch in Settings, Agent.";
const NO_RECORD: &str = "The user has not allowed the agent to record. It is a switch in Settings, Agent.";
const NO_TURN: &str = "The transport works only during your turn.";
const OWN_RECORDING: &str = "A recording pass is running. Stop it with record action stop.";
/// A started playback may take this long to show in the status.
const SETTLE: Duration = Duration::from_millis(1500);

pub const TOOLS: [&str; 5] = ["play", "stop", "seek", "loop", "record"];

impl Transports {
    pub fn new(turn: Turn) -> Transports {
        Transports { turn, owned: Mutex::new(Owned::default()) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Owned> {
        self.owned.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A recording is going that the agent did not start.
    pub fn user_recording(&self, host: &dyn Host) -> bool {
        let rec = host.recording();
        let mut o = self.lock();
        if !rec {
            o.rec = false;
        }
        rec && !o.rec
    }

    /// The turn ended: the agent's recording pass stops and keeps its takes; playback it started
    /// is the user's from now.
    pub fn turn_ended(&self, host: &dyn Host) {
        let mut o = self.lock();
        if o.rec && host.recording() {
            let _ = host.transport(Transport::RecordStop { keep: true });
        }
        o.rec = false;
        o.play = None;
    }

    /// Run one transport tool. Err is a refusal or a failure the agent reads.
    pub fn call(&self, host: &dyn Host, name: &str, args: &JsonObject) -> Result<String, String> {
        let st = host.status();
        if st.song_path.is_none() {
            return Err("No song is open. Call open_song with a song name first.".into());
        }
        if !self.turn.running() {
            return Err(NO_TURN.into());
        }
        let recording = host.recording();
        let mut o = self.lock();
        if !recording {
            o.rec = false;
        }
        if recording && !o.rec {
            return Err(USER_RECORDING.into());
        }
        if !st.playing && o.play.is_some_and(|t| t.elapsed() > SETTLE) {
            o.play = None;
        }
        let may = host.agent_transport();
        let mine = o.play.is_some();
        let grid = grid_of(&st);
        match name {
            "play" => {
                if o.rec {
                    return Err(OWN_RECORDING.into());
                }
                if !may.play {
                    return Err(NO_PLAY.into());
                }
                let from = match args.get("from") {
                    Some(v) if !v.is_null() => Some(bar_of(v, &st)?),
                    _ => None,
                };
                if st.playing && !mine {
                    return Err(USER_PLAYING.into());
                }
                if let Some(b) = from {
                    host.transport(Transport::Seek(grid.line(b as u64 - 1)))?;
                }
                if st.playing {
                    return Ok(format!("Already playing{}.", from.map(|b| format!("; moved to bar {b}")).unwrap_or_default()));
                }
                host.transport(Transport::Play)?;
                o.play = Some(Instant::now());
                Ok(match from {
                    Some(b) => format!("Playing from bar {b}."),
                    None => format!("Playing from bar {}.", bar_beat(st.pos.min(grid.end()), &grid)),
                })
            }
            "stop" => {
                if o.rec {
                    return Err(OWN_RECORDING.into());
                }
                if st.playing && !mine {
                    return Err(USER_PLAYING.into());
                }
                if !st.playing && !mine {
                    return Ok("Already stopped.".into());
                }
                host.transport(Transport::Stop)?;
                o.play = None;
                Ok("Stopped.".into())
            }
            "seek" => {
                if o.rec {
                    return Err(OWN_RECORDING.into());
                }
                if !may.play {
                    return Err(NO_PLAY.into());
                }
                if st.playing && !mine {
                    return Err(USER_PLAYING.into());
                }
                let Some(v) = args.get("to") else {
                    return Err("seek takes to: a bar number or a section name".into());
                };
                let b = bar_of(v, &st)?;
                host.transport(Transport::Seek(grid.line(b as u64 - 1)))?;
                Ok(format!("At bar {b}."))
            }
            "loop" => {
                if o.rec {
                    return Err(OWN_RECORDING.into());
                }
                if !may.play {
                    return Err(NO_PLAY.into());
                }
                if st.playing && !mine {
                    return Err(USER_PLAYING.into());
                }
                let (a, b) = loop_of(args, &st)?;
                let (fa, fb) = if a == 1 && b == st.bars { (0, grid.end()) } else { (grid.line(a as u64 - 1), grid.line(b as u64)) };
                host.transport(Transport::Loop(fa, fb))?;
                Ok(if a == 1 && b == st.bars {
                    "Looping the whole song.".to_string()
                } else if a == b {
                    format!("Looping bar {a}.")
                } else {
                    format!("Looping bars {a}-{b}.")
                })
            }
            "record" => {
                let action = args.get("action").and_then(Value::as_str).unwrap_or("");
                match action {
                    "start" => {
                        if !may.record {
                            return Err(NO_RECORD.into());
                        }
                        if o.rec {
                            return Err(OWN_RECORDING.into());
                        }
                        if st.playing {
                            return Err("Stop playing before you record.".into());
                        }
                        let pass = pass_of(args, &st)?;
                        let (track, from) = (pass.track.clone(), pass.from_bar);
                        host.transport(Transport::RecordStart(pass))?;
                        o.rec = true;
                        o.play = None;
                        Ok(format!("Recording on {track} from bar {from}. Stop it with record action stop."))
                    }
                    "stop" | "cancel" => {
                        if !o.rec {
                            return Err("The agent has no recording pass running.".into());
                        }
                        let keep = action == "stop";
                        host.transport(Transport::RecordStop { keep })?;
                        o.rec = false;
                        Ok(if keep { "Stopped recording. The takes go into the song.".into() } else { "Cancelled. Nothing was kept.".into() })
                    }
                    _ => Err("record takes action: start, stop or cancel".into()),
                }
            }
            _ => Err(format!("no tool {name}")),
        }
    }
}

fn grid_of(st: &Status) -> BarGrid {
    st.grid.clone().unwrap_or_else(|| BarGrid::new(st.bpm.max(1.0), st.bars, st.sr.max(1)))
}

/// A bar number (1-based) or a section name, as the first bar it names.
fn bar_of(v: &Value, st: &Status) -> Result<u32, String> {
    let n = match v {
        Value::Number(n) => n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64),
        Value::String(s) => {
            let s = s.trim();
            match s.parse::<i64>() {
                Ok(n) => Some(n),
                Err(_) => {
                    return st
                        .sections
                        .iter()
                        .find(|(n, _)| n.eq_ignore_ascii_case(s))
                        .map(|(_, b)| b[0])
                        .ok_or_else(|| format!("No section {s}. The sections: {}.", names(st)));
                }
            }
        }
        _ => None,
    };
    match n {
        Some(n) if n >= 1 && n <= st.bars as i64 => Ok(n as u32),
        Some(n) => Err(format!("Bar {n} is outside the song: bars 1-{}.", st.bars)),
        None => Err("A bar is a whole number, or a section name.".into()),
    }
}

fn names(st: &Status) -> String {
    if st.sections.is_empty() {
        "none".into()
    } else {
        st.sections.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")
    }
}

fn int(args: &JsonObject, key: &str, st: &Status) -> Result<Option<i64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => Ok(Some(bar_of(v, st)? as i64)),
    }
}

fn range(args: &JsonObject, a: &str, b: &str, st: &Status) -> Result<Option<(i64, i64)>, String> {
    match (int(args, a, st)?, int(args, b, st)?) {
        (None, None) => Ok(None),
        (Some(x), Some(y)) if x <= y => Ok(Some((x, y))),
        (Some(_), Some(_)) => Err(format!("{a} comes after {b}.")),
        _ => Err(format!("Give both {a} and {b}.")),
    }
}

/// The loop range in bars, first and last, from a section, `all`, or `from` and `to`.
fn loop_of(args: &JsonObject, st: &Status) -> Result<(u32, u32), String> {
    if args.get("all").and_then(Value::as_bool) == Some(true) {
        return Ok((1, st.bars));
    }
    if let Some(s) = args.get("section").and_then(Value::as_str) {
        return st
            .sections
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(s.trim()))
            .map(|(_, b)| (b[0], b[1]))
            .ok_or_else(|| format!("No section {s}. The sections: {}.", names(st)));
    }
    match range(args, "from", "to", st)? {
        Some((a, b)) => Ok((a as u32, b as u32)),
        None => Err("loop takes section, all, or from and to (bars)".into()),
    }
}

fn pass_of(args: &JsonObject, st: &Status) -> Result<RecordPass, String> {
    let track = args.get("track").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or("record start takes track: the track to record on")?;
    let count_in = match args.get("count_in") {
        None | Some(Value::Null) => 1,
        Some(v) => v.as_u64().filter(|n| *n <= 4).ok_or("count_in is 0 to 4 bars")? as u32,
    };
    Ok(RecordPass {
        track: track.to_string(),
        from_bar: int(args, "from", st)?.unwrap_or(1),
        punch: range(args, "punch_from", "punch_to", st)?,
        loop_bars: range(args, "loop_from", "loop_to", st)?,
        count_in,
    })
}
