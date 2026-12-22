//! The MCP tools and the server's instructions.

use super::gaps;
use super::guide;
use super::in_batch;
use super::inbox::wrote_while_you_worked;
use super::levels;
use super::transport::{Transports, TOOLS as TRANSPORT_TOOLS};
use super::{status_text, Agent, Host, Inbox, Told, Turn};
use crate::session::{RunState, Sessions};
use crate::settings::Settings;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, JsonObject, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How often a long call tells a client that sent a progress token that it is still working.
const PROGRESS_EVERY: Duration = Duration::from_secs(10);

/// The instructions every agent gets, whatever the model: how the tools work, how to work, and what
/// makes music sound played and arranged. `instructions` adds what this computer has and the
/// guide's index. One text, with no wording for one model.
pub(super) const INSTRUCTIONS: &str = r#"You make the song that is open in the music editor by sending command lines, the way a producer
works in a DAW. The user hears the song and you can't, so you measure it. Aim for a song the user
would release. A song that only gets past the checks is not the job.

## Tools

- guide: how to do the work. With no topic it gives the order of work and the list of topics.
  Before each kind of work, call guide with its topic. Don't guess a command. guide with the
  topic instructions gives this whole text again: read it when you no longer have it.
- run: command lines, one a line. A batch stops at the first failing line: fix that line, then
  send it and the lines after it. help <command> prints a command's usage. A run still going
  after 50 seconds returns what it has and goes on in the background: call status with wait=true
  until it says the batch ended.
- changes and picks: start each turn with them. The user's hand edits are direction: carry them
  to similar places. Change one only when you must, and say so in done.
- levels: your ears. It renders bars, measures each track and the master, and lists each problem
  with its bars and track.
- save_file: saves a text file, such as a genre file.
- open_song, status and the project tools (guide topic projects) do what the editor's File menu
  does.
- play, stop, seek, loop and record move the editor's playhead, only when the user allows them in
  Settings. They refuse while the user plays or records: leave the transport to the user. Don't
  play to check the song; use levels.

## How to work

- Make every part, feel and length the user named. A missing part is the first thing they
  notice, and a reason in the summary doesn't replace it.
- Use the genre the user asked for, never a nearby one: genre show <id> gives its tempo, parts
  and rules. If it has no file, write one (guide topic genres). What the user asks for outranks
  the genre file.
- Plan first (guide topic plan): the sections, and in each section which track has which job.
- Write one section at a time. After each batch, run lists the problems of the bars it changed.
  Fix them before you write the next section: a song written in one go carries each fault into
  every section.
- Fix the fault a line names. Never add an effect, a lane or a note only to make a line go away:
  the lines are the only way you learn how the song sounds.
- Run levels all and repeats all before done. done going through is the least a song must be.
  Never run done a second time just to get past a line that stops it once: that sends the user a
  fault you know about.
- End each turn with done "<summary>". Say which track plays each part the user named and where,
  what changes between sections, which sounds you shaped and which are as loaded, and what is
  still wrong. If you know how to fix something, fix it before done. Don't claim to have heard
  the song.
- The user talks to you in the chat, so skip the note commands of the guide topic user. Messages
  the user sends while you work come after run's output.
- You run inside the editor. Never close, stop or restart it: that ends you too. If it stops
  answering, ask the user to restart it.

## How music works

This holds in every genre. The detail and worked examples are in the guide topics theory,
orchestration and performance. Read them before you write notes.

Parts:
- At any moment a listener follows one main line, at most one line that answers it, a bass, one
  harmony part and one rhythm part. In each section, give every track that plays one of these
  jobs. A track with no job of its own stays out of that section.
- Ten tracks that play the same chords in the same rhythm are one part played ten times. A big
  sound comes from parts that differ in rhythm, register and tone, and from thinner sections
  before it.
- Double a line only for weight or colour: at the unison or the octave, on a sound with another
  tone, and only in the sections that need it.

Register:
- Give each part its own range: bass below C3, chords from C3 to C5, the main line above the
  chords, high colour above that. Two parts in one range cover each other.
- Space the notes of a chord wide at the bottom and close at the top: octaves and fifths below
  C3, thirds and seconds only above it.
- Write each instrument where it sounds good and can play: the row that lists a sound gives its
  range.

Harmony:
- A progression goes somewhere. The 1 chord is rest, the 4 and 2 move away, the 5 pulls back to
  1. End a phrase on 5 to leave it open and on 1 to close it. In a minor key, the 5 chord with a
  raised 7th (n7) pulls harder.
- Move each voice of a chord to the nearest note of the next chord, and hold the notes two chords
  share. Chords that all jump together from root to root sound like blocks.
- Let the bass move against the top line where it can. The bass has the chord's root on strong
  beats and one note at a time.
- Colour comes from a 7th or 9th, a note held over from the last chord that then steps down, a
  bass note that stays while the chords change, or one chord from outside the key.
- chords writes a progression by name with smooth voices; harmony names what all the tracks play
  together and lists the notes that clash.
- These are habits, not laws. Break one on purpose where it gives the song its character, and keep
  it: a chord nobody expects, a rub, a bar of silence, a scale the style doesn't use.

Melody:
- Start from a short idea with a rhythm of its own. Repeat it, change it, and answer it.
- Write in phrases of 2, 4 or 8 bars that end on a longer note and a rest, like a breath.
- Move mostly by step. After a leap, step back the other way. Put the highest note once, near the
  end of the phrase or section.
- Put chord notes on the strong beats and pass between them on the weak ones.

Playing:
- How a note is played matters as much as which note it is. Before you write for a sound, read
  its attack and whether it holds or fades.
- A sound that holds (strings, brass, woodwinds, organ, choir, pads) plays phrases: the notes of
  a phrase touch, a note the next chord keeps is held across the bar line, and the sound stops
  only where a player would breathe or lift the bow. One note a bar with a gap at every bar line
  is the mark of a song typed in, not played.
- A phrase rises to a peak and falls. On a struck or plucked sound, shape it with velocity. On a
  sound that holds, velocity sets only the start of the note: shape the phrase with a volume
  lane, or the instrument's filter or mod wheel.
- No player hits every note the same. Accent the strong beats, soften the notes between, and
  change it from bar to bar.
- A note has to last longer than the sound's attack to be heard. Give fast figures to sounds
  with a short attack (plucked, struck, short synth notes) and long notes to slow ones.

Rhythm:
- Kick and bass work as one: the bass plays with the kick or in its gaps.
- When one part is busy, the others hold or rest. Parts that lock into each other's gaps make a
  groove; parts that all play every step make noise.
- Change the last bar before a new section: a fill, a rest, a pickup.

Balance:
- The main line is heard first. Drums drive a dance, hip-hop or rock song; in orchestral and
  acoustic music they sit under the instruments that carry the tune.
- Set a balance with the faders. Don't raise every other track to meet one that is too loud, and
  don't boost the low end of a part that already covers the rest.

Form:
- Each section has more or less energy than the one before it and differs from it in at least
  two things: which parts play, the register, the rhythm, the level, the brightness.
- Build to one biggest section and keep something for it that no other section has. Lead into
  each change, and end on purpose."#;

/// What the MCP `initialize` reply carries as the server's instructions. Clients cut this field
/// short (Claude Code at 2048 characters), so it only says where the instructions are: the
/// agent has them from its first prompt (the app's chat) or its first tool result (`Told`).
pub(super) const POINTER: &str = "\
Tools for the music editor: you make the song that is open in the editor by sending command lines. \
The full instructions (how to work, how music works, what you have) come with your first message \
or with the result of your first tool call here. Follow them. If you don't have them, or no longer \
have them, call guide with the topic instructions before anything else.";

/// The line above the instructions when they come with a tool result.
pub(super) const WITH_RESULT: &str = "Your instructions for this session follow. Read them before the next call. The result of this call is under them.";

/// The whole text an agent works from, for these settings: `INSTRUCTIONS`, what this computer
/// has to make music with (`inventory`), and the guide's index. Every agent gets exactly this:
/// the built-in agent as its system message, Claude and Codex with the first prompt of a
/// session (`src-tauri/src/acp_mcp.rs`), and any other MCP client with its first tool result.
pub fn instructions(settings: &Settings) -> String {
    format!("{INSTRUCTIONS}\n\n{}\n\n{}", super::inventory::text(settings), guide::index(settings).trim_end())
}

#[derive(Clone)]
pub(super) struct Tools {
    inner: Arc<Inner>,
}

struct Inner {
    host: Arc<dyn Host>,
    settings: Settings,
    sessions: Arc<Sessions>,
    run_wait: Duration,
    inbox: Inbox,
    halt: super::Halt,
    transports: Arc<Transports>,
    list: Vec<Tool>,
}

pub(super) fn schema(v: Value) -> Arc<JsonObject> {
    match v {
        Value::Object(m) => Arc::new(m),
        _ => unreachable!("tool schemas are objects"),
    }
}

/// The line that refuses a call with arguments its tool's schema doesn't list, so a misnamed
/// argument can't be dropped without a word (`levels` with `bars` in place of `render` would read
/// the last render, whatever bars it had). `None` when every argument is listed, or for a tool
/// whose schema allows other arguments. `run` checks its own (it also takes `command`).
pub(super) fn unknown_arguments(list: &[Tool], name: &str, args: &JsonObject) -> Option<String> {
    if name == "run" {
        return None;
    }
    let t = list.iter().find(|t| t.name == name)?;
    if t.input_schema.get("additionalProperties") != Some(&Value::Bool(false)) {
        return None;
    }
    let known: Vec<&str> = t.input_schema.get("properties").and_then(Value::as_object).map(|p| p.keys().map(String::as_str).collect()).unwrap_or_default();
    let unknown: Vec<&str> = args.keys().map(String::as_str).filter(|k| !known.contains(k)).collect();
    if unknown.is_empty() {
        return None;
    }
    let what = if unknown.len() == 1 { "argument" } else { "arguments" };
    let takes = if known.is_empty() { "no arguments".to_string() } else { known.join(", ") };
    Some(format!("{name} has no {what} {}; it takes {takes}.", unknown.join(", ")))
}

fn no_args() -> Arc<JsonObject> {
    schema(json!({"type": "object", "properties": {}, "additionalProperties": false}))
}

pub(super) fn read_only() -> ToolAnnotations {
    let mut a = ToolAnnotations::new();
    a.read_only_hint = Some(true);
    a.destructive_hint = Some(false);
    a.open_world_hint = Some(false);
    a
}

/// The song tools change only the open song, and every change can be undone (version history,
/// docs/editor.md part 7). Not destructive and not open-world: Codex's default approval mode
/// (`auto`) then runs them without asking, the same as `read_only` tools.
pub(super) fn song_edit() -> ToolAnnotations {
    let mut a = ToolAnnotations::new();
    a.read_only_hint = Some(false);
    a.destructive_hint = Some(false);
    a.open_world_hint = Some(false);
    a
}

fn tool_list() -> Vec<Tool> {
    let mut list = vec![
        Tool::new(
            "open_song",
            "Opens a song in the editor by name. Without a name, lists the songs.",
            schema(json!({
                "type": "object",
                "properties": {"name": {"type": "string", "description": "Song name, like riddim_01"}},
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "run",
            "Runs command lines on the song open in the editor, one per line (# starts a comment), and returns \
             their output. It stops at the first failing line; the lines before it are saved. A batch still \
             running after 50 seconds goes on in the background; status shows the rest. Two tools also work as \
             a line of a batch: guide <topic>, and levels <bars>, levels <section> or levels all. The other \
             tools are tool calls only: as a line they fail the batch, and the error gives the call to make. \
             After a batch that changes the sound, it renders the bars the batch changed and lists their problems.",
            schema(json!({
                "type": "object",
                "properties": {"commands": {"type": "string", "description": "Command lines, one per line"}},
                "required": ["commands"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new("changes", "What the user or another agent changed since your last changes.", no_args()).with_annotations(song_edit()),
        Tool::new("picks", "The user's picks from the sound options since your last picks, and the offers still open.", no_args())
            .with_annotations(song_edit()),
        Tool::new(
            "status",
            "The open song, the play position in bars, the loop, whether the render worker is busy, and a \
             batch running in the background with its output. With wait=true, it first waits for that batch \
             to end, up to as long as a run waits, so you need not call it again and again.",
            schema(json!({
                "type": "object",
                "properties": {
                    "wait": {"type": "boolean", "description": "Wait for a batch running in the background to end first."}
                },
                "additionalProperties": false
            })),
        )
        .with_annotations(read_only()),
        Tool::new(
            "guide",
            "The guide to making a song. With no topic: how commands are run, the order of work and the list of \
             topics. Call it first. With a topic: that topic's commands, examples and rules. Read a topic \
             before you do what it covers. The topic instructions gives your whole instructions again.",
            schema(json!({
                "type": "object",
                "properties": {"topic": {"type": "string", "description": "A topic name from the index, like clips or effects. Leave it out for the index."}},
                "additionalProperties": false
            })),
        )
        .with_annotations(read_only()),
        Tool::new(
            "play",
            "Starts playing the open song, from a bar or section when given, else from the play position. Only \
             from a stop, and only when the user allows the agent to play (Settings, Agent).",
            schema(json!({
                "type": "object",
                "properties": {"from": {"type": ["integer", "string"], "description": "A bar number (1-based) or a section name"}},
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new("stop", "Stops playback that this agent started. Playback the user started is left alone.", no_args()).with_annotations(song_edit()),
        Tool::new(
            "seek",
            "Moves the play position to a bar or the start of a section. Refused while the user plays.",
            schema(json!({
                "type": "object",
                "properties": {"to": {"type": ["integer", "string"], "description": "A bar number (1-based) or a section name"}},
                "required": ["to"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "loop",
            "Sets the loop range: a section, all (the whole song), or bars from..to (both included). Refused while the user plays.",
            schema(json!({
                "type": "object",
                "properties": {
                    "section": {"type": "string", "description": "A section name"},
                    "all": {"type": "boolean", "description": "Loop the whole song"},
                    "from": {"type": ["integer", "string"], "description": "First bar"},
                    "to": {"type": ["integer", "string"], "description": "Last bar"}
                },
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "record",
            "Starts or stops a recording pass on a track, as the record panel does. It opens the default input if none is open, and adds the track with the take if the song does not have it. \
             Off unless the user allows the agent to record (Settings, Agent). stop keeps the takes; cancel drops them.",
            schema(json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["start", "stop", "cancel"]},
                    "track": {"type": "string", "description": "Track to record on (start)"},
                    "from": {"type": ["integer", "string"], "description": "Bar to start at (default 1)"},
                    "count_in": {"type": "integer", "description": "Count-in bars, 0 to 4 (default 1)"},
                    "punch_from": {"type": "integer"}, "punch_to": {"type": "integer"},
                    "loop_from": {"type": "integer"}, "loop_to": {"type": "integer"}
                },
                "required": ["action"],
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
        Tool::new(
            "levels",
            "What the song measures, in place of hearing: for each track and the master, peak, true peak, loudness \
             (LUFS), energy by band, stereo width and clipping, then a line for each problem with its bars and \
             track. With render (bars, a section or all) it renders those bars first, with a stem for each \
             track, and checks the key. With nothing it reads the last render; when the song has none, it \
             renders all bars first and says so. With source live it measures what plays now for a few seconds \
             (the song must be playing). The guide topic levels explains the report.",
            schema(json!({
                "type": "object",
                "properties": {
                    "render": {"type": "string", "description": "Bars like 9-16, a section name or all: render these first"},
                    "source": {"type": "string", "enum": ["render", "live"]},
                    "seconds": {"type": "number", "description": "Live: how long to listen, 0.5 to 10 (default 3)"}
                },
                "additionalProperties": false
            })),
        )
        .with_annotations(song_edit()),
    ];
    list.extend(gaps::tool_list());
    list
}

impl Tools {
    pub(super) fn new(host: Arc<dyn Host>, settings: Settings, sessions: Arc<Sessions>, run_wait: Duration, inbox: Inbox, halt: super::Halt, turn: Turn) -> Tools {
        let transports = Arc::new(Transports::new(turn.clone()));
        // `levels` and `guide` typed as lines of a run answer as the tools do
        let for_batch = settings.clone();
        sessions.set_host_tools(Arc::new(move |s, toks| in_batch::line(&for_batch, s, toks)));
        // a batch that changed the sound ends with the problems of the bars it changed
        let for_after = settings.clone();
        sessions.set_after_batch(Arc::new(move |s, bars| in_batch::after_batch(&for_after, s, bars)));
        // a recording pass the agent started stops with its turn
        let (weak, h) = (Arc::downgrade(&transports), host.clone());
        turn.on_end(Arc::new(move || {
            if let Some(t) = weak.upgrade() {
                t.turn_ended(&*h);
            }
        }));
        Tools { inner: Arc::new(Inner { host, settings, sessions, run_wait, inbox, halt, transports, list: tool_list() }) }
    }
}

fn text(s: impl Into<String>) -> Result<CallToolResponse, ErrorData> {
    Ok(CallToolResult::success(vec![ContentBlock::text(s.into())]).into())
}

fn fail(s: impl Into<String>) -> Result<CallToolResponse, ErrorData> {
    Ok(CallToolResult::error(vec![ContentBlock::text(s.into())]).into())
}

/// The agent's name for `agent:<name>`: the name the request's token was issued for. Nothing
/// the client sends changes it.
fn agent_name(ctx: &RequestContext<RoleServer>) -> String {
    ctx.extensions
        .get::<http::request::Parts>()
        .and_then(|p| p.extensions.get::<Agent>())
        .map(|a| a.0.clone())
        .unwrap_or_else(|| "agent".into())
}

/// Whether the request's token has had the instructions (`Told`). None for a request with no
/// token check in front of it.
fn told_of(ctx: &RequestContext<RoleServer>) -> Option<Told> {
    ctx.extensions.get::<http::request::Parts>().and_then(|p| p.extensions.get::<Told>()).cloned()
}

/// `3 min 5 s`, `12 s`.
pub(super) fn minutes(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 60 {
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{s} s")
    }
}

/// Where a running batch is: `line 7 of 12: synth lead ..., 4 min 10 s so far, by agent:claude`.
pub(super) fn progress(st: &RunState) -> String {
    let at = match &st.running {
        Some((i, line)) => format!("line {i} of {}: {line}", st.lines),
        None => format!("{} of {} lines", st.lines, st.lines),
    };
    let secs = st.started.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
    format!("{at}, {} so far, by {}", minutes(secs), st.who)
}

impl Inner {
    /// Wait while the editor is still opening a song (`Status::opening`), up to the run wait.
    async fn opened(&self, ct: &CancellationToken) -> Result<(), String> {
        let end = tokio::time::Instant::now() + self.run_wait;
        loop {
            let Some(p) = self.host.status().opening else { return Ok(()) };
            if tokio::time::Instant::now() >= end {
                return Err(format!("The editor is still opening {}. Call status with wait=true until it shows that song, then call again.", crate::project::name_of(&p)));
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                _ = ct.cancelled() => return Err("Stopped.".into()),
            }
        }
    }

    /// `status wait=true`: wait while a batch runs in the background, up to the run wait. A batch
    /// that is still running then is shown as running, as without the wait.
    async fn batch_ended(&self, ct: &CancellationToken) -> Result<(), String> {
        let end = tokio::time::Instant::now() + self.run_wait;
        while self.sessions.background().is_some_and(|r| r.state().ok.is_none()) && tokio::time::Instant::now() < end {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                _ = ct.cancelled() => return Err("Stopped.".into()),
            }
        }
        Ok(())
    }

    fn open_song_path(&self) -> Result<PathBuf, String> {
        self.host.status().song_path.ok_or_else(|| "No song is open. Call open_song with a song name first.".to_string())
    }

    /// A batch still running in the background, as the refusal a new call gets. Batches run one
    /// at a time and in order; refusing at once tells the agent where things are, where waiting
    /// would use up the call's time limit.
    fn busy(&self) -> Option<String> {
        let r = self.sessions.background()?;
        let st = r.state();
        if st.ok.is_some() {
            return None;
        }
        Some(format!(
            "The last batch is still running ({}). Batches run one at a time: call status with wait=true to follow it, then send this again.",
            progress(&st)
        ))
    }

    /// `status`'s lines about a batch that went on in the background: its progress and the
    /// output `run` did not return, each line once. Once its end has been shown, it is dropped.
    fn batch_status(&self) -> Option<String> {
        let r = self.sessions.background()?;
        let (st, new) = r.with(|s| {
            let new: Vec<String> = s.out[s.shown.min(s.out.len())..].to_vec();
            s.shown = s.out.len();
            (s.clone(), new)
        });
        let mut out = vec![];
        match st.ok {
            None => out.push(format!("batch: still running, {}", progress(&st))),
            Some(ok) => {
                let took = st.took.map(|d| d.as_secs_f64()).unwrap_or(0.0);
                out.push(format!("batch: ended{} after {}, by {}", if ok { "" } else { " at a failing line" }, minutes(took), st.who));
                self.sessions.clear_background(&r);
            }
        }
        if !new.is_empty() {
            out.push(if st.ok.is_some() { "The rest of its output:".into() } else { "Its output since the last look:".into() });
            out.extend(new);
        }
        Some(out.join("\n"))
    }

    /// `import_midi`: the page's MIDI file import, as one song change by `who`.
    async fn import_midi(&self, args: &JsonObject, who: &str) -> Result<CallToolResponse, ErrorData> {
        let song = match self.open_song_path() {
            Ok(p) => p,
            Err(e) => return fail(e),
        };
        if !self.transports.turn.running() {
            return fail("import_midi works only during your turn.");
        }
        if self.host.recording() {
            return fail("A recording is going. Nothing changes the project until it stops.");
        }
        let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let (Some(track), Some(path)) = (arg("track"), arg("path")) else {
            return fail("import_midi takes track and path");
        };
        let at_bar = args.get("at_bar").and_then(Value::as_i64).unwrap_or(1);
        let settings = self.host.settings_now().unwrap_or_else(|| self.settings.clone());
        let file = match gaps::import_path(&settings, &song, path, gaps::MIDI_EXT) {
            Ok(f) => f,
            Err(e) => return fail(e),
        };
        let line = match music_model::song::Song::load(&song).map_err(|e| e.to_string()).and_then(|s| crate::midi::file_line(&s, track, &file, at_bar)) {
            Ok(l) => l,
            Err(e) => return fail(e),
        };
        if let Some(busy) = self.busy() {
            return fail(busy);
        }
        let _running = match self.halt.start() {
            Ok(r) => r,
            Err(line) => return fail(line),
        };
        let (out, ok) = self.sessions.batch(&song, who, &line).finish().await;
        if ok {
            text(format!("Added the notes of {} to {track} from bar {}.", file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), at_bar.max(1)))
        } else {
            fail(format!("The MIDI file was not added: {}", out.join("\n")))
        }
    }

    /// `levels`: the last render's figures, a render first when asked, or a few seconds of the
    /// live meters.
    async fn levels(&self, args: &JsonObject, who: &str, ct: &CancellationToken) -> Result<CallToolResponse, ErrorData> {
        let song = match self.open_song_path() {
            Ok(p) => p,
            Err(e) => return fail(e),
        };
        let source = args.get("source").and_then(Value::as_str).unwrap_or("render");
        if source == "live" {
            let secs = args.get("seconds").and_then(Value::as_f64).unwrap_or(3.0).clamp(0.5, 10.0);
            return self.live(secs, ct).await;
        }
        if source != "render" {
            return fail("source is render or live");
        }
        let asked = args.get("render").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        // no render to read yet: the whole song is rendered first, and the reply says so
        let first_render = asked.is_none() && !levels::has_render(&song, &self.settings);
        if let Some(range) = asked.or(first_render.then_some("all")) {
            if let Some(busy) = self.busy() {
                return fail(busy);
            }
            let _running = match self.halt.start() {
                Ok(r) => r,
                Err(line) => return fail(line),
            };
            // a batch of one line, so a long render goes on in the background as a long run does
            let ticket = self.sessions.batch(&song, who, &format!("render {range} nomp3 stems check"));
            let run = ticket.run.clone();
            let mut done = ticket.done;
            tokio::select! {
                _ = &mut done => {}
                _ = tokio::time::sleep(self.run_wait) => {}
                _ = ct.cancelled() => {
                    run.stop();
                    return fail("Stopped.");
                }
            }
            let st = run.with(|s| {
                if s.ok.is_none() {
                    s.background = true;
                    s.shown = s.out.len();
                }
                s.clone()
            });
            match st.ok {
                Some(true) => {}
                Some(false) => return fail(st.out.join("\n")),
                None => {
                    self.sessions.set_background(&run);
                    return text(format!(
                        "The render is still running ({}) and goes on in the background. Call status with wait=true until it says the batch ended, then call levels with no render to read it.",
                        progress(&st)
                    ));
                }
            }
        }
        let settings = self.settings.clone();
        match tokio::task::spawn_blocking(move || levels::last_render_text(&song, &settings)).await.map_err(|e| ErrorData::internal_error(e.to_string(), None))? {
            Ok(t) => text(if first_render { format!("{}
{t}", in_batch::FIRST_RENDER) } else { t }),
            Err(e) => fail(e),
        }
    }

    /// The live meters over `secs`: the highest peak of each output and the loudest momentary
    /// loudness.
    async fn live(&self, secs: f64, ct: &CancellationToken) -> Result<CallToolResponse, ErrorData> {
        if self.host.live_levels().is_none() {
            return fail("The editor has no live engine to measure.");
        }
        let mut peaks: indexmap::IndexMap<String, f64> = Default::default();
        let (mut master, mut lufs) = (0f64, f64::NEG_INFINITY);
        let end = std::time::Instant::now() + Duration::from_secs_f64(secs);
        loop {
            if let Some(v) = self.host.live_levels() {
                if let Some(o) = v["outputs"].as_object() {
                    for (k, p) in o {
                        let e = peaks.entry(k.clone()).or_insert(0.0);
                        *e = e.max(p.as_f64().unwrap_or(0.0));
                    }
                }
                master = master.max(v["master"].as_f64().unwrap_or(0.0));
                lufs = lufs.max(v["lufs"].as_f64().unwrap_or(f64::NEG_INFINITY));
            }
            if std::time::Instant::now() >= end {
                break;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(40)) => {}
                _ = ct.cancelled() => return fail("Stopped."),
            }
        }
        if master <= 0.0 && peaks.values().all(|p| *p <= 0.0) {
            return text(format!("live, {secs:.1} s: silent. The song is not playing; play it first, or use the last render."));
        }
        let db = |p: f64| if p > 0.0 { format!("{:.1}", 20.0 * p.log10()) } else { "silent".to_string() };
        let mut out = vec![format!(
            "live, {secs:.1} s: master peak {} dBFS, loudest momentary {} LUFS",
            db(master),
            if lufs.is_finite() { format!("{lufs:.1}") } else { "none".into() }
        )];
        out.push(format!("outputs, peak dBFS: {}", peaks.iter().map(|(k, p)| format!("{k} {}", db(*p))).collect::<Vec<_>>().join(", ")));
        text(out.join("\n"))
    }

    /// One tool call by `agent:<agent>`. `ct` is the caller's cancel: the MCP request's, or the
    /// built-in agent's Stop.
    async fn call(&self, name: &str, args: &JsonObject, agent: &str, ct: &CancellationToken) -> Result<CallToolResponse, ErrorData> {
        let who = format!("agent:{agent}");
        if let Some(line) = unknown_arguments(&self.list, name, args) {
            return fail(line);
        }
        // while the user records, only status and guide answer (the transport tools say so themselves)
        if !matches!(name, "status" | "guide") && !TRANSPORT_TOOLS.contains(&name) && self.transports.user_recording(&*self.host) {
            return fail("The user is recording. Nothing runs until they stop; try again then.");
        }
        // a song the editor is still opening: wait for it, so this call acts on that song and not
        // on the one before (open_song waits on its own)
        if !matches!(name, "status" | "guide" | "open_song") {
            if let Err(e) = self.opened(ct).await {
                return fail(e);
            }
        }
        match name {
            n if TRANSPORT_TOOLS.contains(&n) => {
                let (host, tr, args) = (self.host.clone(), self.transports.clone(), args.clone());
                let n = n.to_string();
                match tokio::task::spawn_blocking(move || tr.call(&*host, &n, &args)).await.map_err(|e| ErrorData::internal_error(e.to_string(), None))? {
                    Ok(t) => text(t),
                    Err(e) => fail(e),
                }
            }
            "levels" => self.levels(args, &who, ct).await,
            n if gaps::TOOLS.contains(&n) => {
                // opening another project or another state of this one under a batch that still
                // runs would pull the song away from it
                if matches!(n, "save_as" | "rename_project" | "open_backup" | "restore_version") {
                    if let Some(busy) = self.busy() {
                        return fail(busy);
                    }
                }
                let cx = gaps::Ctx { host: &self.host, settings: &self.settings, sessions: &self.sessions, turn: &self.transports.turn, who: &who, ct };
                match gaps::call(cx, n, args).await {
                    Ok(t) => text(t),
                    Err(e) => fail(e),
                }
            }
            "import_midi" => self.import_midi(args, &who).await,
            "open_song" => {
                let Some(song) = args.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    let open = self.host.status().song_name;
                    let names = self.host.songs();
                    if names.is_empty() {
                        return text("No songs in the song folders.");
                    }
                    let lines: Vec<String> = names.iter().map(|n| if *n == open { format!("{n} (open)") } else { n.clone() }).collect();
                    return text(lines.join("\n"));
                };
                // the lines of a batch still running would go on in the song opened under it
                if let Some(busy) = self.busy() {
                    return fail(busy);
                }
                let song = song.to_string();
                let host = self.host.clone();
                let opened = tokio::task::spawn_blocking(move || host.open_song(&song).map(|p| (song, p)))
                    .await
                    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
                let (song, path) = match opened {
                    Ok(x) => x,
                    Err(e) => return fail(e),
                };
                self.sessions.warm(&path);
                // The editor opens on its own thread, after what it is doing (a song with many
                // plugins can keep it a while): wait until it shows the song, so the next run goes
                // to it. Past the wait, the calls after this one wait for it themselves.
                let end = tokio::time::Instant::now() + self.run_wait;
                let mut asked = false;
                loop {
                    let st = self.host.status();
                    let pending = st.opening.as_deref() == Some(path.as_path());
                    asked |= pending;
                    if st.song_path.as_deref() == Some(path.as_path()) && !pending {
                        return text(format!("Opened {song}.\n{}", status_text(&st)));
                    }
                    // asked for and no longer pending, yet not open: the open failed
                    if (asked && !pending) || tokio::time::Instant::now() >= end {
                        break;
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                        _ = ct.cancelled() => return fail("Stopped."),
                    }
                }
                let st = self.host.status();
                if st.opening.as_deref() == Some(path.as_path()) {
                    return text(format!("The editor is still opening {song}. The next calls wait for it; status shows when it is open."));
                }
                let e = st.error;
                fail(format!("The editor did not open {song}{}", if e.is_empty() { ".".into() } else { format!(": {e}") }))
            }
            "run" => {
                // A tool error, not a protocol error: the agent reads it and calls again.
                // Agents often write `command`: it means the same, so it is taken as `commands`.
                let Some(commands) = args.get("commands").or_else(|| args.get("command")).and_then(Value::as_str) else {
                    let got: Vec<&str> = args.keys().map(String::as_str).collect();
                    let got = if got.is_empty() { "no arguments".to_string() } else { format!("got {}", got.join(", ")) };
                    return fail(format!("run takes one argument, commands: the command lines, one per line ({got})"));
                };
                let song = match self.open_song_path() {
                    Ok(p) => p,
                    Err(e) => return fail(e),
                };
                if let Some(busy) = self.busy() {
                    return fail(busy);
                }
                // the spending limit: a batch runs whole or not at all
                let _running = match self.halt.start() {
                    Ok(r) => r,
                    Err(line) => return fail(line),
                };
                let ticket = self.sessions.batch(&song, &who, commands);
                let run = ticket.run.clone();
                let mut done = ticket.done;
                tokio::select! {
                    _ = &mut done => {}
                    _ = tokio::time::sleep(self.run_wait) => {}
                    _ = ct.cancelled() => {
                        // the lines run so far stay; the rest is not run
                        run.stop();
                        return fail("Stopped.");
                    }
                }
                // still running: it goes on without this call (unless it ended just now)
                let st = run.with(|s| {
                    if s.ok.is_none() {
                        s.background = true;
                        s.shown = s.out.len();
                    }
                    s.clone()
                });
                let mut out = st.out.join("\n");
                let ok = match st.ok {
                    Some(ok) => {
                        let took = st.took.map(|d| d.as_secs_f64()).unwrap_or(0.0);
                        out.push_str(&format!("\n({} s)", music_model::py::f(took, 1)));
                        ok
                    }
                    None => {
                        self.sessions.set_background(&run);
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(&format!(
                            "The batch is still running ({}) and goes on in the background. Call status with wait=true for its progress and the rest of its output; send the next run once it has ended.",
                            progress(&st)
                        ));
                        true
                    }
                };
                if let Some(m) = wrote_while_you_worked(&self.inbox.drain()) {
                    out.push_str("\n\n");
                    out.push_str(&m);
                }
                if ok {
                    text(out)
                } else {
                    fail(out)
                }
            }
            "changes" | "picks" => {
                let song = match self.open_song_path() {
                    Ok(p) => p,
                    Err(e) => return fail(e),
                };
                if let Some(busy) = self.busy() {
                    return fail(busy);
                }
                let (lines, ok) = self.sessions.one(&song, &who, &[name.to_string()]).await;
                if ok {
                    text(lines.join("\n"))
                } else {
                    fail(lines.join("\n"))
                }
            }
            "status" => {
                // a client with the tool list from before `wait` existed sends it as text
                let wait = match args.get("wait") {
                    Some(Value::Bool(b)) => *b,
                    Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "1"),
                    _ => false,
                };
                if wait {
                    if let Err(e) = self.batch_ended(ct).await {
                        return fail(e);
                    }
                }
                let mut t = status_text(&self.host.status());
                if let Some(b) = self.batch_status() {
                    t.push('\n');
                    t.push_str(&b);
                }
                text(t)
            }
            "guide" => match args.get("topic").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()) {
                None => text(guide::index(&self.settings)),
                Some(topic) => match guide::topic(&self.settings, topic) {
                    Ok(t) => text(t),
                    Err(e) => fail(e),
                },
            },
            _ => Err(ErrorData::invalid_params(format!("no tool {name}"), None)),
        }
    }
}

impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("music-editor", env!("CARGO_PKG_VERSION")))
            .with_instructions(POINTER)
    }

    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, _context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.inner.list.clone()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.inner.list.iter().find(|t| t.name == name).cloned()
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.clone().unwrap_or_default();
        // A client that sent a progress token hears from a long call every few seconds, so one
        // that restarts its time limit on progress doesn't give up on a long render.
        let ticker = context.meta.get_progress_token().map(|token| {
            let peer = context.peer.clone();
            let name = request.name.to_string();
            tokio::spawn(async move {
                let mut n = 0u32;
                loop {
                    tokio::time::sleep(PROGRESS_EVERY).await;
                    n += 1;
                    let secs = n * PROGRESS_EVERY.as_secs() as u32;
                    let p = rmcp::model::ProgressNotificationParam::new(token.clone(), f64::from(n)).with_message(format!("{name}: {secs} s"));
                    if peer.notify_progress(p).await.is_err() {
                        break;
                    }
                }
            })
        });
        let result = self.inner.call(&request.name, &args, &agent_name(&context), &context.ct).await;
        if let Some(t) = ticker {
            t.abort();
        }
        // a session that has not had the instructions gets them with its first result; when
        // that call asks for them by name, the result is already the text
        let asks = request.name == "guide" && args.get("topic").and_then(Value::as_str).map(str::trim) == Some("instructions");
        match result {
            // marked only when a result goes back, so a call that failed outright loses nothing
            Ok(CallToolResponse::Complete(mut r)) => {
                if told_of(&context).is_some_and(|t| t.take_first()) && !asks {
                    r.content.insert(0, ContentBlock::text(format!("{WITH_RESULT}\n\n{}", instructions(&self.inner.settings))));
                }
                Ok(CallToolResponse::Complete(r))
            }
            other => other,
        }
    }
}

/// The same tools for the app's built-in agent (src/builtin): the same list and the same calls,
/// in this process, with no HTTP and no token. Calls show as `agent:<name>`.
#[derive(Clone)]
pub struct Direct {
    tools: Tools,
    name: String,
}

impl Direct {
    pub(super) fn new(tools: Tools, name: &str) -> Direct {
        Direct { tools, name: super::clean_name(name) }
    }

    /// The same tools for another agent name.
    pub fn named(&self, name: &str) -> Direct {
        Direct::new(self.tools.clone(), name)
    }

    /// The agent name `commands.log` shows (`agent:<name>`).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The tools the MCP server lists: name, description and input schema.
    pub fn list(&self) -> Vec<(String, String, Value)> {
        self.tools
            .inner
            .list
            .iter()
            .map(|t| (t.name.to_string(), t.description.as_deref().unwrap_or("").to_string(), Value::Object((*t.input_schema).clone())))
            .collect()
    }

    /// The whole text an agent works from (`instructions`). The built-in agent sends it as its
    /// system message; the app's chat sends it with the first prompt of a Claude or Codex session.
    pub fn instructions(&self) -> String {
        instructions(&self.tools.inner.settings)
    }

    /// The stop for new batches (the spending limit), the same one the server checks.
    pub fn halt(&self) -> super::Halt {
        self.tools.inner.halt.clone()
    }

    /// Run one tool call the way the server runs it. Returns the text and whether it failed. An
    /// unknown tool is a failed call the agent can read.
    pub async fn call(&self, tool: &str, args: &Value, ct: &CancellationToken) -> (String, bool) {
        let empty = JsonObject::new();
        let args = args.as_object().unwrap_or(&empty);
        if !self.tools.inner.list.iter().any(|t| t.name == tool) {
            return (format!("There is no tool {tool}."), true);
        }
        match self.tools.inner.call(tool, args, &self.name, ct).await {
            Ok(r) => {
                let CallToolResponse::Complete(r) = r else { return (String::new(), false) };
                let v = serde_json::to_value(&r.content).unwrap_or(Value::Null);
                let text = v.as_array().map(|a| a.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("
")).unwrap_or_default();
                (text, r.is_error == Some(true))
            }
            Err(e) => (e.message.to_string(), true),
        }
    }
}
