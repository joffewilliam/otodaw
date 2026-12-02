//! The song sessions on scratch copies of the repository's songs, with fake audio seams. Each
//! test makes its own folder and its own sessions thread.

use super::*;
use std::sync::atomic::AtomicU32;

pub(crate) fn code() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// A folder with a song folder, a projects folder and reports, and a copy of a repository song
/// named `name`.
pub(crate) struct Scratch {
    pub dir: PathBuf,
    pub song: PathBuf,
    pub settings: music_model::settings::Settings,
}

impl Scratch {
    pub fn new(tag: &str, from: &str, name: &str) -> Scratch {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("music_session_{}_{tag}_{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("songs")).unwrap();
        std::fs::create_dir_all(dir.join("projects")).unwrap();
        let src = code().join("tools/music/songs").join(format!("{from}.song.toml"));
        let text = std::fs::read_to_string(src).unwrap().replacen(&format!("name = \"{from}\""), &format!("name = \"{name}\""), 1);
        let song = dir.join("songs").join(format!("{name}.song.toml"));
        std::fs::write(&song, text).unwrap();
        let settings = music_model::settings::Settings {
            tools: dir.join("tools"),
            projects: dir.join("projects"),
            sample_folders: vec![],
            instrument_folders: vec![],
            plugin_folders: vec![],
            song_folders: vec![dir.join("songs")],
            reports: dir.join("reports"),
            mcp_port: 7391,
            file: None,
            code: code(),
        };
        Scratch { dir, song, settings }
    }

    pub fn log(&self, name: &str) -> Vec<Vec<String>> {
        let f = self.dir.join("reports").join(name).join("commands.log");
        std::fs::read_to_string(f).unwrap_or_default().lines().map(|l| l.split('\t').map(String::from).collect()).collect()
    }

    pub fn text(&self) -> String {
        std::fs::read_to_string(&self.song).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Audio seams that only measure: each `measure` waits `delay`, then returns one line. Every
/// other audio call fails.
pub(crate) struct SlowMeasure(pub Duration);

impl Renderer for SlowMeasure {
    fn render(&mut self, _: &Song, _: i64, _: i64, _: &Path, _: bool, _: bool) -> SR<RenderReport> {
        Err(SeamError::User("no render in this test".into()))
    }
    fn sounding(&mut self, _: &Song, _: i64, _: i64, _: f64) -> SR<IndexMap<String, Vec<bool>>> {
        Err(SeamError::User("no render in this test".into()))
    }
    fn measure(&mut self, _: &Song, first: i64, last: i64) -> SR<Vec<String>> {
        std::thread::sleep(self.0);
        Ok(vec![format!("measured bars {first}-{last}")])
    }
}

/// A hold for `GatedMeasure`: each `measure` waits here for a permit. A test lets measures
/// through one at a time, so what it checks is the order things ran in, not how long they took.
#[derive(Default)]
pub(crate) struct Gate {
    state: Mutex<(u32, u32)>, // (permits, measures started)
    changed: std::sync::Condvar,
}

/// How long a test waits for the gate before it gives up (a hung test fails instead of hanging).
const GATE_LIMIT: Duration = Duration::from_secs(120);

impl Gate {
    pub fn new() -> Arc<Gate> {
        Arc::new(Gate::default())
    }

    /// Let `n` more measures finish.
    pub fn open(&self, n: u32) {
        self.state.lock().unwrap().0 += n;
        self.changed.notify_all();
    }

    /// Wait until `n` measures have started (they stand at the gate or are through it).
    pub fn wait_started(&self, n: u32) {
        let mut st = self.state.lock().unwrap();
        let deadline = Instant::now() + GATE_LIMIT;
        while st.1 < n {
            let left = deadline.checked_duration_since(Instant::now()).expect("the measure never started");
            st = self.changed.wait_timeout(st, left).unwrap().0;
        }
    }

    pub fn started(&self) -> u32 {
        self.state.lock().unwrap().1
    }

    fn pass(&self) -> bool {
        let mut st = self.state.lock().unwrap();
        st.1 += 1;
        self.changed.notify_all();
        let deadline = Instant::now() + GATE_LIMIT;
        while st.0 == 0 {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else { return false };
            st = self.changed.wait_timeout(st, left).unwrap().0;
        }
        st.0 -= 1;
        true
    }
}

/// Audio seams like `SlowMeasure`, but each `measure` holds at the gate until the test opens it.
pub(crate) struct GatedMeasure(pub Arc<Gate>);

impl Renderer for GatedMeasure {
    fn render(&mut self, _: &Song, _: i64, _: i64, _: &Path, _: bool, _: bool) -> SR<RenderReport> {
        Err(SeamError::User("no render in this test".into()))
    }
    fn sounding(&mut self, _: &Song, _: i64, _: i64, _: f64) -> SR<IndexMap<String, Vec<bool>>> {
        Err(SeamError::User("no render in this test".into()))
    }
    fn measure(&mut self, _: &Song, first: i64, last: i64) -> SR<Vec<String>> {
        if !self.0.pass() {
            return Err(SeamError::User("the test never opened the gate".into()));
        }
        Ok(vec![format!("measured bars {first}-{last}")])
    }
}

/// Audio seams whose `render` holds at the gate until the test opens it, then fails as a test
/// with no renderer does. Every other audio call fails.
pub(crate) struct GatedRender(pub Arc<Gate>);

impl Renderer for GatedRender {
    fn render(&mut self, _: &Song, _: i64, _: i64, _: &Path, _: bool, _: bool) -> SR<RenderReport> {
        if !self.0.pass() {
            return Err(SeamError::User("the test never opened the gate".into()));
        }
        Err(SeamError::User("no render in this test".into()))
    }
    fn sounding(&mut self, _: &Song, _: i64, _: i64, _: f64) -> SR<IndexMap<String, Vec<bool>>> {
        Err(SeamError::User("no render in this test".into()))
    }
    fn measure(&mut self, _: &Song, _: i64, _: i64) -> SR<Vec<String>> {
        Err(SeamError::User("no measure in this test".into()))
    }
}

/// Sessions whose `render` holds at `gate`.
pub(crate) fn gated_render_sessions_on(settings: music_model::settings::Settings, gate: Arc<Gate>) -> Sessions {
    let make: MakeAudio = Box::new(move || {
        Audio::of(Backends {
            samples: Box::new(NoSound("no samples in this test".into())),
            render: Box::new(GatedRender(gate.clone())),
            library: Box::new(NoSound("no library in this test".into())),
        })
    });
    Sessions::start(settings, make, None).unwrap()
}

/// Sessions whose `measure` holds at `gate`.
pub(crate) fn gated_sessions_on(settings: music_model::settings::Settings, gate: Arc<Gate>) -> Sessions {
    let make: MakeAudio = Box::new(move || {
        Audio::of(Backends {
            samples: Box::new(NoSound("no samples in this test".into())),
            render: Box::new(GatedMeasure(gate.clone())),
            library: Box::new(NoSound("no library in this test".into())),
        })
    });
    Sessions::start(settings, make, None).unwrap()
}

/// Sessions with `SlowMeasure` for rendering and no other audio.
pub(crate) fn slow_sessions(s: &Scratch, delay: Duration) -> Sessions {
    slow_sessions_on(s.settings.clone(), delay)
}

/// `slow_sessions` on any model settings.
pub(crate) fn slow_sessions_on(settings: music_model::settings::Settings, delay: Duration) -> Sessions {
    let make: MakeAudio = Box::new(move || {
        Audio::of(Backends {
            samples: Box::new(NoSound("no samples in this test".into())),
            render: Box::new(SlowMeasure(delay)),
            library: Box::new(NoSound("no library in this test".into())),
        })
    });
    Sessions::start(settings, make, None).unwrap()
}

fn lines(text: &str) -> String {
    text.to_string()
}

#[test]
fn a_user_batch_runs_saves_and_logs_the_user() {
    let s = Scratch::new("batch", "daw_test_riddim", "sess_batch");
    let ss = slow_sessions(&s, Duration::ZERO);
    let (out, ok) = ss.batch(&s.song, USER, &lines("# hand edits\ntrack add hand_a vol=-3\ntrack set hand_a vol=-6")).wait();
    assert!(ok, "{out:?}");
    assert_eq!(out.last().unwrap(), "ok: 2 commands");
    assert!(!out.iter().any(|l| l.contains("run changes")), "the window gets no waiting line: {out:?}");
    let text = s.text();
    assert!(text.contains("name = \"hand_a\""), "{text}");
    let log = s.log("sess_batch");
    let rows: Vec<_> = log.iter().map(|r| (r[1].as_str(), r[2].as_str(), r[3].as_str())).collect();
    assert_eq!(rows, [("user", "ok", "track add hand_a vol=-3"), ("user", "ok", "track set hand_a vol=-6")]);
    let changes = std::fs::read_to_string(s.dir.join("reports/sess_batch/changes.jsonl")).unwrap();
    assert_eq!(changes.lines().count(), 2, "{changes}");
    assert!(changes.lines().all(|l| l.contains("\"who\": \"user\"") || l.contains("\"who\":\"user\"")), "{changes}");
}

#[test]
fn a_failing_line_stops_the_batch_and_keeps_the_lines_before() {
    let s = Scratch::new("error", "daw_test_riddim", "sess_error");
    let ss = slow_sessions(&s, Duration::ZERO);
    let before = s.text();
    let (out, ok) = ss.batch(&s.song, USER, "track add hand_b\ntrack set hand_b vol=99\ntrack add hand_c").wait();
    assert!(!ok);
    assert!(out.iter().any(|l| l == "line 2 failed: track set hand_b vol=99"), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("  error: ")), "{out:?}");
    assert_eq!(out.last().unwrap(), "stopped: 1 command before line 2 are saved; line 2 and after were not run (the song is as it was before line 2)");
    let text = s.text();
    assert!(text.contains("hand_b") && !text.contains("hand_c"), "{text}");
    assert_ne!(text, before);
    assert_eq!(crate::daw::error_line(&out), out.iter().find(|l| l.starts_with("  error: ")).unwrap().trim()[6..].trim());
    // no song open in that place: an error, not a crash
    let (out, ok) = ss.batch(&s.dir.join("songs/nope.song.toml"), USER, "track add x").wait();
    assert!(!ok && out.iter().any(|l| l.contains("no song file nope.song.toml yet")), "{out:?}");
}

#[test]
fn undo_and_redo_step_through_the_same_history() {
    let s = Scratch::new("undo", "daw_test_riddim", "sess_undo");
    let ss = slow_sessions(&s, Duration::ZERO);
    let original = s.text();
    assert!(ss.batch(&s.song, USER, "track add hand_d").wait().1);
    let edited = s.text();
    // an agent change on top, then the user undoes both and redoes one
    let (out, ok) = ss.batch(&s.song, "agent:claude", "track add agent_e").wait();
    assert!(ok, "{out:?}");
    assert!(ss.batch(&s.song, USER, "undo").wait().1);
    assert_eq!(s.text(), edited, "undo takes back the agent's change");
    assert!(ss.batch(&s.song, USER, "undo").wait().1);
    assert_eq!(s.text(), original);
    assert!(ss.batch(&s.song, USER, "redo").wait().1);
    assert_eq!(s.text(), edited);
    // a new change clears the redo steps
    assert!(ss.batch(&s.song, USER, "track add hand_f").wait().1);
    let (out, ok) = ss.batch(&s.song, USER, "redo").wait();
    assert!(!ok, "{out:?}");
    let who: Vec<_> = s.log("sess_undo").iter().map(|r| (r[1].clone(), r[3].clone())).collect();
    assert_eq!(who[1], ("agent:claude".to_string(), "track add agent_e".to_string()));
    assert!(who.iter().filter(|(_, c)| c == "undo" || c == "redo").all(|(w, _)| w == "user"), "{who:?}");
}

/// A gesture from the window is one undo step however many commands it holds; an agent's batch
/// keeps one step per command.
#[test]
fn a_user_batch_is_one_undo_step_and_an_agent_batch_is_not() {
    let s = Scratch::new("onestep", "daw_test_riddim", "sess_onestep");
    let ss = slow_sessions(&s, Duration::ZERO);
    let original = s.text();
    let (out, ok) = ss.batch(&s.song, USER, "track add hand_g\ntrack add hand_h\ntrack set hand_g vol=-6").wait();
    assert!(ok, "{out:?}");
    let three = s.text();
    assert_ne!(three, original);
    // one undo takes the whole gesture back, one redo brings it back
    let (out, ok) = ss.batch(&s.song, USER, "undo").wait();
    assert!(ok && out.iter().any(|l| l.contains("undid 1 change")), "{out:?}");
    assert_eq!(s.text(), original);
    assert!(ss.batch(&s.song, USER, "redo").wait().1);
    assert_eq!(s.text(), three);
    // a second gesture on top is its own step
    assert!(ss.batch(&s.song, USER, "track add hand_i\ntrack add hand_j").wait().1);
    assert!(ss.batch(&s.song, USER, "undo").wait().1);
    assert_eq!(s.text(), three);
    // every command is still in the log; only the undo steps were joined
    assert_eq!(s.log("sess_onestep").iter().filter(|r| r[3].starts_with("track")).count(), 5);
    // an agent's batch of two commands takes two undos
    assert!(ss.batch(&s.song, "agent:claude", "track add agent_k\ntrack add agent_l").wait().1);
    assert!(ss.batch(&s.song, USER, "undo").wait().1);
    assert!(s.text().contains("agent_k") && !s.text().contains("agent_l"));
}

/// The agent sees the window's edits as the user's, between its own batches and inside them.
#[test]
fn the_who_column_and_the_agent_sees_hand_edits() {
    let s = Scratch::new("who", "daw_test_riddim", "sess_who");
    let ss = slow_sessions(&s, Duration::ZERO);
    let (out, _) = ss.batch(&s.song, "agent:claude", "changes").wait();
    assert!(out.iter().any(|l| l.contains("no changes by others")), "{out:?}");
    assert!(ss.batch(&s.song, USER, "track add hand_g vol=-3").wait().1);
    let (out, ok) = ss.batch(&s.song, "agent:claude", "track set hand_g vol=-4").wait();
    assert!(ok, "{out:?}");
    assert!(out.iter().any(|l| l.contains("you changed")), "the agent hears it touched a hand edit: {out:?}");
    assert!(out.last().unwrap().contains("1 hand edit") && out.last().unwrap().contains("run changes"), "{out:?}");
    // said once: the next batch is quiet about the same edit, and a new one is said again
    let (out, ok) = ss.batch(&s.song, "agent:claude", "track set hand_g vol=-5").wait();
    assert!(ok && !out.iter().any(|l| l.contains("hand edit")), "{out:?}");
    assert!(ss.batch(&s.song, USER, "track set hand_g vol=-6").wait().1);
    let (out, ok) = ss.batch(&s.song, "agent:claude", "track set hand_g vol=-7").wait();
    assert!(ok && out.last().unwrap().contains("2 hand edits"), "{out:?}");
    let (out, _) = ss.batch(&s.song, "agent:claude", "track").wait();
    assert!(!out.iter().any(|l| l.contains("hand edit")), "{out:?}");
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let (out, ok) = rt.block_on(ss.one(&s.song, "agent:claude", &["changes".to_string()]));
    assert!(ok && out.iter().any(|l| l.contains("track add hand_g")), "{out:?}");
    let rows: Vec<_> = s.log("sess_who").iter().map(|r| r[1].clone()).collect();
    assert_eq!(rows, ["agent:claude", "user", "agent:claude", "agent:claude", "user", "agent:claude", "agent:claude", "agent:claude"]);
}

/// A hand edit runs between two lines of an agent batch, the way it ran between two daw.py
/// commands: it doesn't wait for the batch. The batch's measures hold at a gate, so the test
/// decides what has run when; nothing here depends on how fast the machine is.
#[test]
fn hand_edits_run_between_the_lines_of_an_agent_batch() {
    let s = Scratch::new("between", "daw_test_riddim", "sess_between");
    let gate = Gate::new();
    let ss = gated_sessions_on(s.settings.clone(), gate.clone());
    let agent = ss.batch(&s.song, "agent:claude", "measure 1-4
measure 5-8
measure 9-12
track add agent_h");
    // the first measure stands at the gate; the hand edit queues behind it
    gate.wait_started(1);
    let hand = ss.batch(&s.song, USER, "track add hand_i");
    // let that one measure finish. The hand edit runs before the batch's next line, so it ends
    // while the batch is held at its second measure.
    gate.open(1);
    let (out, ok) = hand.wait();
    assert!(ok, "{out:?}");
    assert!(!agent.run.over(), "the agent's batch ended before the hand edit did");
    assert!(gate.started() <= 2, "the batch ran past its second line before the hand edit: {}", gate.started());
    assert!(s.text().contains("hand_i") && !s.text().contains("agent_h"), "the hand edit is in, the batch's last line is not");
    // let the rest of the batch through
    gate.open(2);
    let (out, ok) = agent.wait();
    assert!(ok, "{out:?}");
    assert_eq!(out.iter().filter(|l| l.contains("measured bars")).count(), 3, "{out:?}");
    let rows: Vec<_> = s.log("sess_between").iter().map(|r| format!("{} {}", r[1], r[3])).collect();
    assert_eq!(rows[0], "agent:claude measure 1-4");
    assert_eq!(rows[1], "user track add hand_i", "{rows:?}");
    assert_eq!(rows.last().unwrap(), "agent:claude track add agent_h");
}

/// Agent batches run in the order they came, one at a time.
#[test]
fn agent_batches_stay_in_order() {
    let s = Scratch::new("order", "daw_test_riddim", "sess_order");
    let ss = slow_sessions(&s, Duration::from_millis(100));
    let a = ss.batch(&s.song, "agent:claude", "measure 1-4\ntrack add first_a");
    let b = ss.batch(&s.song, "agent:codex", "track add second_b");
    let (_, ok_b) = b.wait();
    let (_, ok_a) = a.wait();
    assert!(ok_a && ok_b);
    let rows: Vec<_> = s.log("sess_order").iter().map(|r| r[3].clone()).collect();
    assert_eq!(rows, ["measure 1-4", "track add first_a", "track add second_b"]);
}

#[test]
fn a_stopped_batch_ends_before_its_next_line() {
    let s = Scratch::new("stop", "daw_test_riddim", "sess_stop");
    let ss = slow_sessions(&s, Duration::from_millis(200));
    let t = ss.batch(&s.song, "agent:claude", "measure 1-4\ntrack add never_j");
    // stop while line 1 runs (a fixed sleep can land before it starts on a busy machine)
    let deadline = Instant::now() + Duration::from_secs(10);
    while t.run.state().running.as_ref().map(|r| r.0) != Some(1) {
        assert!(Instant::now() < deadline, "line 1 never started: {:?}", t.run.state());
        std::thread::sleep(Duration::from_millis(1));
    }
    t.run.stop();
    let (out, ok) = t.wait();
    assert!(!ok);
    assert!(
        out.iter().any(|l| l == "stopped (the run was stopped): 1 command before line 2 are saved; line 2 and after were not run"),
        "{out:?}"
    );
    assert!(!s.text().contains("never_j"));
}

/// With no Python the song commands work and the audio commands say why they can't run.
#[test]
fn no_python_song_edits_work_and_audio_commands_say_so() {
    let s = Scratch::new("nopy", "daw_test_riddim", "sess_nopy");
    let why = no_python_text(Path::new("C:/nowhere/python.exe"));
    let w = why.clone();
    let ss = Sessions::start(s.settings.clone(), Box::new(move || Audio::no_python(&w)), Some(why.clone())).unwrap();
    assert_eq!(ss.no_sound(), Some(why.as_str()));
    let (out, ok) = ss.batch(&s.song, USER, "track add plain_k\nclip move hand 1 to 2").wait();
    assert!(!ok); // no track hand: a song error, nothing to do with audio
    assert!(s.text().contains("plain_k"), "{out:?}");
    let (out, ok) = ss.batch(&s.song, USER, "measure 1-4").wait();
    assert!(!ok);
    assert_eq!(out[1], format!("  error: {why}"), "{out:?}");
    assert!(why.starts_with("sound commands can't run: there is no Python at "));
}

/// A simple hand edit on a big song, with the sessions warm, doesn't read and parse the song
/// again. The yardstick is measured in the same run: the first edit of a fresh sessions on the
/// same song, which has to read and parse all of it. A busy machine slows both alike, so the
/// comparison holds where a fixed number of milliseconds would not.
#[test]
fn a_hand_edit_on_riddim_01_is_quick() {
    let edit = |k: usize| if k % 2 == 0 { "clip move growlhold 36 to 37" } else { "clip move growlhold 37 to 36" };
    let s = Scratch::new("speed", "riddim_01", "sess_speed");
    // the yardstick: sessions that have not seen the song, so the edit loads it first (the
    // fastest of three, the same way the warm edits are judged by their fastest)
    let cold = (0..3)
        .map(|k| {
            let fresh = slow_sessions(&s, Duration::ZERO);
            let t = Instant::now();
            let (out, ok) = fresh.batch(&s.song, USER, edit(k)).wait();
            assert!(ok, "{out:?}");
            t.elapsed().as_secs_f64() * 1000.0
        })
        .fold(f64::MAX, f64::min);
    let ss = slow_sessions(&s, Duration::ZERO);
    ss.warm(&s.song);
    assert!(ss.batch(&s.song, USER, edit(1)).wait().1);
    let mut times = vec![];
    for k in 0..20 {
        let t = Instant::now();
        let (out, ok) = ss.batch(&s.song, USER, edit(k + 2)).wait();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        assert!(ok, "{out:?}");
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let (best, median, worst) = (times[0], times[times.len() / 2], times[times.len() - 1]);
    eprintln!(
        "hand edit on riddim_01 (7082 lines): fastest {best:.1} ms, median {median:.1} ms, slowest {worst:.1} ms of {}; first edit on fresh sessions (fastest of 3) {cold:.1} ms",
        times.len()
    );
    // The fastest run is the one other work on the machine slows least. It is compared with
    // the cold edit, and capped at a generous bound that only a hang or a rebuild per edit reaches.
    assert!(best < cold, "a warm edit ({best:.1} ms) is not quicker than one that loads the song ({cold:.1} ms)");
    assert!(best < 2000.0, "fastest {best:.1} ms, median {median:.1} ms");
}

// ---------------------------------------------------------------- sound options (docs/editor.md part 6)

const OFFER: &str = "offer kick \"Kick\" drop\noption 1 \"Quiet\" track set kick vol=-12\noption 2 \"Gone\" track set clap vol=-30\noption 3 \"As is\" current\noffer end";

fn kick_db(song: &Song) -> f64 {
    song.tracks.iter().find(|t| t.name == "kick").unwrap().volume_db.v
}

fn offer_state(s: &Scratch, name: &str) -> (String, i64) {
    let o = crate::options::offers(&s.song).unwrap().into_iter().find(|o| o.name == name).unwrap();
    (o.state, o.picked)
}

#[test]
fn an_option_song_is_made_on_a_copy_through_the_window_queue() {
    let s = Scratch::new("optsong", "daw_test_riddim", "sess_optsong");
    let ss = slow_sessions(&s, Duration::ZERO);
    let (out, ok) = ss.batch(&s.song, "agent:claude", OFFER).wait();
    assert!(ok, "{out:?}");
    let before = s.text();
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let o = rt.block_on(ss.option_song(&s.song, "kick", 1)).unwrap();
    assert_eq!(kick_db(&o.song), -12.0);
    assert_eq!((o.first, o.last), (9, 24), "the offer's section, as the song has it now");
    let o3 = rt.block_on(ss.option_song(&s.song, "kick", 3)).unwrap();
    assert_eq!(kick_db(&o3.song), -4.0, "current is the song as it is");
    assert_eq!(s.text(), before, "playing an option never writes the song");
    // the section moved: the option plays where the section is now
    assert!(ss.batch(&s.song, USER, "section drop 13-24").wait().1);
    assert_eq!(rt.block_on(ss.option_song(&s.song, "kick", 2)).map(|o| (o.first, o.last)), Ok((13, 24)));
    // a hand edit under the offer: the option is made on the new song
    assert!(ss.batch(&s.song, USER, "track set kick pan=0.5").wait().1);
    let o = rt.block_on(ss.option_song(&s.song, "kick", 1)).unwrap();
    let k = o.song.tracks.iter().find(|t| t.name == "kick").unwrap();
    assert_eq!((k.volume_db.v, k.pan.v), (-12.0, 0.5));
    // an option whose commands no longer work, a missing option and a missing offer
    assert!(ss.batch(&s.song, USER, "track remove clap clips").wait().1);
    let e = rt.block_on(ss.option_song(&s.song, "kick", 2)).err().unwrap();
    assert!(e.contains("option 2 no longer works on the song") && e.contains("clap"), "{e}");
    let e = rt.block_on(ss.option_song(&s.song, "kick", 5)).err().unwrap();
    assert!(e.contains("has options 1, 2, 3, not 5"), "{e}");
    let e = rt.block_on(ss.option_song(&s.song, "hats", 1)).err().unwrap();
    assert!(e.contains("no open offer 'hats'"), "{e}");
}

#[test]
fn the_options_to_prebuild_are_the_open_offers_each_made_on_a_copy() {
    let s = Scratch::new("optpre", "daw_test_riddim", "sess_optpre");
    let ss = slow_sessions(&s, Duration::ZERO);
    assert!(ss.batch(&s.song, "agent:claude", OFFER).wait().1);
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let before = s.text();
    let want = rt.block_on(crate::options::prebuild_want(&ss, &s.song));
    assert_eq!(want.len(), 1);
    assert_eq!(want[0].name, "kick");
    assert_eq!(want[0].options.iter().map(|o| o.n).collect::<Vec<_>>(), vec![1, 2, 3], "the file's order");
    assert_eq!(kick_db(want[0].options[0].song.as_ref().unwrap()), -12.0);
    assert_eq!(kick_db(want[0].options[2].song.as_ref().unwrap()), -4.0, "current is the song as it is");
    assert_eq!(s.text(), before, "making them never writes the song");
    // an option that no longer works is one failed entry; the others stay
    assert!(ss.batch(&s.song, USER, "track remove clap clips").wait().1);
    let want = rt.block_on(crate::options::prebuild_want(&ss, &s.song));
    let o = &want[0].options;
    assert!(o[0].song.is_ok() && o[2].song.is_ok());
    assert!(o[1].song.as_ref().err().unwrap().contains("option 2 no longer works on the song"));
    // a picked offer is left out, so handing the set to the engine stops its builds
    assert!(rt.block_on(ss.edit(&s.song, &["pick kick 1".to_string()])).ok);
    assert!(rt.block_on(crate::options::prebuild_want(&ss, &s.song)).is_empty());
}

#[test]
fn a_pick_and_its_undo_go_through_the_shared_queue() {
    let s = Scratch::new("optpick", "daw_test_riddim", "sess_optpick");
    let ss = slow_sessions(&s, Duration::ZERO);
    assert!(ss.batch(&s.song, "agent:claude", OFFER).wait().1);
    let original = s.text();
    let song = || Song::loads(&s.text(), Some(&s.song)).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let e = rt.block_on(ss.edit(&s.song, &["pick kick 1".to_string()]));
    assert!(e.ok, "{e:?}");
    assert_eq!((offer_state(&s, "kick"), kick_db(&song())), (("picked".into(), 1), -12.0));
    // the agent reads the pick at its next turn
    let (out, _) = ss.batch(&s.song, "agent:claude", "picks").wait();
    assert!(out.iter().any(|l| l.contains("kick (drop): picked 1 \"Quiet\"")), "{out:?}");
    // undo in the window: the song and the offer are as before the pick
    assert!(rt.block_on(ss.edit(&s.song, &["undo".to_string()])).ok);
    assert_eq!(s.text(), original);
    assert_eq!(offer_state(&s, "kick"), ("open".into(), 0));
    assert!(rt.block_on(ss.edit(&s.song, &["redo".to_string()])).ok);
    assert_eq!((offer_state(&s, "kick"), kick_db(&song())), (("picked".into(), 1), -12.0));
    assert!(rt.block_on(ss.edit(&s.song, &["undo".to_string()])).ok);
    // None is one undo step too
    assert!(rt.block_on(ss.edit(&s.song, &["pick kick none".to_string()])).ok);
    assert_eq!(offer_state(&s, "kick").0, "none");
    assert!(rt.block_on(ss.edit(&s.song, &["undo".to_string()])).ok);
    assert_eq!((offer_state(&s, "kick").0, s.text()), ("open".to_string(), original));
    let log = s.log("sess_optpick");
    let user: Vec<_> = log.iter().filter(|r| r[1] == "user").map(|r| r[3].clone()).collect();
    assert_eq!(user, ["pick kick 1", "undo", "redo", "undo", "pick kick none", "undo"]);
}

#[test]
fn a_pick_from_the_window_runs_between_two_lines_of_an_agent_batch() {
    let s = Scratch::new("optbatch", "daw_test_riddim", "sess_optbatch");
    let ss = slow_sessions(&s, Duration::from_millis(150));
    assert!(ss.batch(&s.song, "agent:claude", OFFER).wait().1);
    // the agent measures (slow lines), offers again and measures; the pick lands in between
    let agent = ss.batch(&s.song, "agent:claude", "measure 1-2\nmeasure 1-2\noffer hats \"Hats\" 1-2\noption 1 \"A\" track set hats vol=-6\noption 2 \"B\" current\noffer end\nmeasure 1-2");
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let e = rt.block_on(ss.edit(&s.song, &["pick kick 1".to_string()]));
    assert!(e.ok, "{e:?}");
    assert!(!agent.run.over(), "the pick did not wait for the agent's batch");
    let (out, ok) = agent.wait();
    assert!(ok, "{out:?}");
    let offers = crate::options::offers(&s.song).unwrap();
    let st: Vec<_> = offers.iter().map(|o| (o.name.as_str(), o.state.as_str())).collect();
    assert_eq!(st, [("kick", "picked"), ("hats", "open")], "the agent's new offer and the user's pick are both kept");
}

/// A click on an effect switch is the one `fx set` line the panel sends: it writes 0 or 1, takes one undo
/// step, and the same switch still takes an automation lane.
#[test]
fn a_switch_click_writes_one_or_zero_in_one_undo_step() {
    let s = Scratch::new("switch", "daw_test_riddim", "sess_switch");
    let ss = slow_sessions(&s, Duration::ZERO);
    let (out, ok) = ss.batch(&s.song, USER, "track add hand_s\nfx hand_s add multiband\nfx hand_s add pitchfix").wait();
    assert!(ok, "{out:?}");
    let base = s.text();
    for (line, want) in [("fx hand_s set 1 b2_solo=1", "b2_solo=1"), ("fx hand_s set 2 note_cs=0", "note_cs=0")] {
        let (out, ok) = ss.batch(&s.song, USER, line).wait();
        assert!(ok, "{out:?}");
        assert!(s.text().contains(want), "{want}");
        let (out, ok) = ss.batch(&s.song, USER, "undo").wait();
        assert!(ok, "{out:?}");
        assert_eq!(s.text(), base, "one undo takes back {line}");
    }
    // 1 then 0 writes 1 and then the default again
    assert!(ss.batch(&s.song, USER, "fx hand_s set 1 b3_bypass=1").wait().1);
    assert!(s.text().contains("b3_bypass=1"));
    assert!(ss.batch(&s.song, USER, "fx hand_s set 1 b3_bypass=0").wait().1);
    assert_eq!(s.text(), base);
    // a switch takes an automation lane
    let (out, ok) = ss.batch(&s.song, USER, "automate hand_s b2_solo 1:0 3:1 fx=1").wait();
    assert!(ok, "{out:?}");
    assert!(s.text().contains("b2_solo"));
}

#[test]
fn find_in_an_open_song_sees_a_new_index() {
    use std::sync::atomic::AtomicBool;
    let d = std::env::temp_dir().join(format!("music_index_file_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let libs = d.join("libs");
    std::fs::create_dir_all(libs.join("pack")).unwrap();
    let tone = |name: &str, step: f32| {
        let spec = hound::WavSpec { channels: 1, sample_rate: 44100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(libs.join("pack").join(name), spec).unwrap();
        for i in 0..4410 {
            w.write_sample((((i as f32) * step).sin() * 3000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
    };
    let index = d.join("cache").join("library_index.json");
    let cfg = music_library::index::BuildConfig { libs: libs.clone(), workers: 1, ..Default::default() };
    let cancel = AtomicBool::new(false);

    // no index yet: the library says so, and the song still opens
    let mut lib = IndexFile::open(index.clone());
    assert!(lib.ids().is_err());

    tone("a.wav", 0.05);
    music_library::index::build_index(&cfg, &index, &cancel, None).unwrap();
    assert_eq!(lib.ids().unwrap(), ["pack/a"]);

    tone("b.wav", 0.07);
    music_library::index::build_index(&cfg, &index, &cancel, None).unwrap();
    assert_eq!(lib.ids().unwrap(), ["pack/a", "pack/b"]);
    let _ = std::fs::remove_dir_all(&d);
}

/// Samples whose build panics, as a bug in the audio side does.
struct PanickingBuild;

impl SampleBuilder for PanickingBuild {
    fn build(&mut self, _: &Song, name: &str) -> SR<BuiltSample> {
        panic!("index out of bounds while building {name}")
    }
    fn root_midi(&mut self, _: &Song, _: &str) -> SR<Option<f64>> {
        Ok(None)
    }
    fn chroma_key(&mut self, _: &Song, _: &str) -> SR<KeyRead> {
        Ok(KeyRead { pc: None, mode: "minor".into(), corr: 0.0 })
    }
    fn write_wav(&mut self, _: &Song, _: &str, _: &Path) -> SR<()> {
        Ok(())
    }
    fn write_wav32(&mut self, _: &Song, _: &str, _: &Path) -> SR<()> {
        Ok(())
    }
}

/// The editor froze on 2026-11-11 when a command panicked: the panic ended the thread that runs
/// every song command, the agent's batch never ended, and the editor refused every command after
/// it until it restarted. A panic fails its own line; the batch ends and the next one runs.
#[test]
fn a_command_that_panics_fails_its_line_and_the_commands_go_on() {
    let s = Scratch::new("panic_line", "daw_test_riddim", "sess_panic_line");
    let make: MakeAudio = Box::new(|| {
        Audio::of(Backends {
            samples: Box::new(PanickingBuild),
            render: Box::new(SlowMeasure(Duration::ZERO)),
            library: Box::new(NoSound("no library in this test".into())),
        })
    });
    let ss = Sessions::start(s.settings.clone(), make, None).unwrap();
    let agent = "agent:claude";
    let t = ss.batch(&s.song, agent, "track add before_panic\nsample clap\ntrack add after_panic");
    let run = t.run.clone();
    let (out, ok) = t.wait();
    assert!(!ok, "{out:?}");
    assert_eq!(run.state().ok, Some(false), "the batch never ended: {out:?}");
    assert!(out.iter().any(|l| l == "line 2 failed: sample clap"), "{out:?}");
    assert!(out.iter().any(|l| l.contains("internal error") && l.contains("index out of bounds while building clap")), "{out:?}");
    let text = s.text();
    assert!(text.contains("before_panic") && !text.contains("after_panic"), "{text}");
    assert!(!PathBuf::from(format!("{}.lock", s.song.display())).exists(), "the song lock was left behind");
    // the next batch, and a window edit, still run
    let (out, ok) = ss.batch(&s.song, agent, "track add next_batch").wait();
    assert!(ok, "{out:?}");
    let (out, ok) = ss.batch(&s.song, USER, "track add window_edit").wait();
    assert!(ok, "{out:?}");
}

/// A panic in the check after an agent's batch ends the batch with the check's failure, and the
/// commands go on.
#[test]
fn a_check_that_panics_ends_the_batch_and_the_commands_go_on() {
    let s = Scratch::new("panic_check", "daw_test_riddim", "sess_panic_check");
    let ss = slow_sessions(&s, Duration::ZERO);
    ss.set_after_batch(Arc::new(|_, _| panic!("the check broke")));
    let agent = "agent:claude";
    let t = ss.batch(&s.song, agent, "song bpm=131");
    let run = t.run.clone();
    let (out, _) = t.wait();
    assert!(run.state().ok.is_some(), "the batch never ended: {out:?}");
    assert!(out.iter().any(|l| l.contains("the check after the batch failed") && l.contains("the check broke")), "{out:?}");
    assert!(s.text().contains("bpm = 131"));
    let (out, ok) = ss.batch(&s.song, USER, "track add window_edit").wait();
    assert!(ok, "{out:?}");
}
