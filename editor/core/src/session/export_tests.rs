//! Audio export through the song commands' queue (`Sessions::export`), with a fake renderer
//! that records what it was asked and when.

use super::tests::Scratch;
use super::*;
use crate::export::Progress;
use music_model::export::ExportReport;
use music_model::seams::NO_AUDIO;
use std::sync::mpsc;

/// What the fake saw of each export.
#[derive(Clone, Debug, Default)]
struct Seen {
    thread: String,
    name: String,
    tracks: Vec<String>,
    first_last: (i64, i64),
}

/// A renderer whose `measure` waits, and whose `export` records the call, reports progress, and
/// (when `hold` is set) waits for a cancel.
struct Fake {
    seen: Arc<Mutex<Vec<Seen>>>,
    order: Arc<Mutex<Vec<String>>>,
    hold: bool,
    fail: Option<String>,
}

impl Renderer for Fake {
    fn render(&mut self, _: &Song, _: i64, _: i64, _: &Path, _: bool, _: bool) -> SR<RenderReport> {
        Err(SeamError::User("no render in this test".into()))
    }
    fn sounding(&mut self, _: &Song, _: i64, _: i64, _: f64) -> SR<IndexMap<String, Vec<bool>>> {
        Err(SeamError::User("no render in this test".into()))
    }
    fn measure(&mut self, _: &Song, first: i64, last: i64) -> SR<Vec<String>> {
        std::thread::sleep(Duration::from_millis(250));
        self.order.lock().unwrap().push(format!("measure {first}-{last}"));
        Ok(vec![format!("measured bars {first}-{last}")])
    }
    fn export(&mut self, song: &Song, spec: &ExportSpec, ctl: &mut dyn music_model::export::ExportCtl) -> Result<ExportReport, ExportError> {
        self.seen.lock().unwrap().push(Seen {
            thread: std::thread::current().name().unwrap_or("").to_string(),
            name: spec.name.clone(),
            tracks: song.tracks.iter().map(|t| t.name.clone()).collect(),
            first_last: (spec.first, spec.last),
        });
        self.order.lock().unwrap().push("export".into());
        ctl.progress("Rendering", 0.5);
        if let Some(m) = &self.fail {
            return Err(ExportError::Failed(m.clone()));
        }
        while self.hold {
            if ctl.cancelled() {
                return Err(ExportError::Cancelled);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(ExportReport { folder: spec.dir.clone(), files: vec![spec.dir.join("x.wav")], first: spec.first, last: spec.last, ..Default::default() })
    }
}

struct Rig {
    ss: Arc<Sessions>,
    seen: Arc<Mutex<Vec<Seen>>>,
    order: Arc<Mutex<Vec<String>>>,
}

fn rig(s: &Scratch, hold: bool, fail: Option<&str>) -> Rig {
    let (seen, order) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![])));
    let (a, b, fail) = (seen.clone(), order.clone(), fail.map(String::from));
    let make: MakeAudio = Box::new(move || {
        Audio::of(Backends {
            samples: Box::new(NoSound("no samples in this test".into())),
            render: Box::new(Fake { seen: a, order: b, hold, fail }),
            library: Box::new(NoSound("no library in this test".into())),
        })
    });
    Rig { ss: Arc::new(Sessions::start(s.settings.clone(), make, None).unwrap()), seen, order }
}

fn spec(dir: &Path) -> ExportSpec {
    ExportSpec { name: String::new(), format: music_model::export::Format::Wav24, first: 1, last: 4, stems: music_model::export::Stems::None, dir: dir.to_path_buf(), options: Default::default(), loop_tail_s: None }
}

/// Run `ss.export` on its own thread.
fn start(r: &Rig, song: &Path, dir: &Path, run: &Arc<ExportRun>) -> std::thread::JoinHandle<Result<ExportReport, ExportError>> {
    let (ss, song, spec, run) = (r.ss.clone(), song.to_path_buf(), spec(dir), run.clone());
    std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(ss.export(&song, spec, run)))
}

#[test]
fn a_midi_export_writes_the_song_name_dot_mid_and_never_calls_the_renderer() {
    let s = Scratch::new("exp_midi", "daw_test_riddim", "sess_mid");
    let r = rig(&s, false, None);
    let run = Arc::new(ExportRun::new());
    let mut sp = spec(&s.dir.join("out"));
    sp.format = music_model::export::Format::Midi;
    let (ss, song, run2) = (r.ss.clone(), s.song.clone(), run.clone());
    let report = std::thread::spawn(move || tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(ss.export(&song, sp, run2)))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(report.files, vec![s.dir.join("out").join("sess_mid.mid")]);
    let bytes = std::fs::read(&report.files[0]).unwrap();
    assert_eq!(&bytes[..4], b"MThd");
    assert!(r.seen.lock().unwrap().is_empty(), "the renderer is not asked for a MIDI file");
}

#[test]
fn an_export_runs_on_the_commands_thread_with_the_song_and_its_name() {
    let s = Scratch::new("exp_basic", "daw_test_riddim", "sess_exp");
    let r = rig(&s, false, None);
    // a hand edit through the same queue: the export sees it
    assert!(r.ss.batch(&s.song, USER, "track add hand_exp").wait().1);
    let run = Arc::new(ExportRun::new());
    let report = start(&r, &s.song, &s.dir.join("out"), &run).join().unwrap().unwrap();
    assert_eq!(report.files, vec![s.dir.join("out").join("x.wav")]);
    let seen = r.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].thread, "song-commands");
    assert_eq!(seen[0].name, "sess_exp");
    assert!(seen[0].tracks.contains(&"hand_exp".to_string()), "{:?}", seen[0].tracks);
    assert_eq!(seen[0].first_last, (1, 4));
    assert_eq!(run.progress(), Progress { stage: "Rendering".into(), done: 0.5 });
}

#[test]
fn the_export_sees_a_song_file_changed_outside_the_commands() {
    let s = Scratch::new("exp_disk", "daw_test_riddim", "sess_disk");
    let r = rig(&s, false, None);
    assert!(r.ss.batch(&s.song, USER, "track add before").wait().1);
    let text = s.text().replace("name = \"before\"", "name = \"changed_on_disk\"");
    std::fs::write(&s.song, text).unwrap();
    start(&r, &s.song, &s.dir.join("out"), &Arc::new(ExportRun::new())).join().unwrap().unwrap();
    let tracks = r.seen.lock().unwrap()[0].tracks.clone();
    assert!(tracks.contains(&"changed_on_disk".to_string()) && !tracks.contains(&"before".to_string()), "{tracks:?}");
}

#[test]
fn an_export_goes_through_the_queue_between_two_lines_of_an_agent_batch() {
    let s = Scratch::new("exp_queue", "daw_test_riddim", "sess_queue");
    let r = rig(&s, false, None);
    let agent = r.ss.batch(&s.song, "agent:claude", "measure 1-4\nmeasure 5-8\nmeasure 9-12\ntrack add agent_exp");
    let t0 = Instant::now();
    while agent.run.state().running.as_ref().map(|x| x.0) != Some(1) && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(50));
    start(&r, &s.song, &s.dir.join("out"), &Arc::new(ExportRun::new())).join().unwrap().unwrap();
    let (out, ok) = agent.wait();
    assert!(ok, "{out:?}");
    // the first line was running when the export came; the export ran before the rest (the order
    // proves the export didn't wait for the whole batch, without a wall-clock limit that fails
    // under load)
    let order = r.order.lock().unwrap().clone();
    assert_eq!(order[0], "measure 1-4");
    assert_eq!(order[1], "export", "{order:?}");
    assert_eq!(order.len(), 4);
}

#[test]
fn an_export_while_another_command_runs_waits_and_cancels_before_it_starts() {
    let s = Scratch::new("exp_queued_cancel", "daw_test_riddim", "sess_qc");
    let r = rig(&s, false, None);
    // a hand batch holds the thread for a quarter of a second
    let busy = r.ss.batch(&s.song, USER, "measure 1-4");
    let run = Arc::new(ExportRun::new());
    assert_eq!(run.progress().stage, "Waiting");
    let h = start(&r, &s.song, &s.dir.join("out"), &run);
    run.cancel();
    assert_eq!(h.join().unwrap().unwrap_err(), ExportError::Cancelled);
    assert!(busy.wait().1);
    assert!(r.seen.lock().unwrap().is_empty(), "a cancelled export never reached the renderer");
    assert!(!s.dir.join("out").exists());
}

#[test]
fn a_running_export_reports_progress_and_stops_on_cancel() {
    let s = Scratch::new("exp_cancel", "daw_test_riddim", "sess_cancel");
    let r = rig(&s, true, None);
    let run = Arc::new(ExportRun::new());
    let h = start(&r, &s.song, &s.dir.join("out"), &run);
    let t0 = Instant::now();
    while run.progress().stage != "Rendering" && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(run.progress(), Progress { stage: "Rendering".into(), done: 0.5 });
    assert!(!h.is_finished());
    run.cancel();
    assert_eq!(h.join().unwrap().unwrap_err(), ExportError::Cancelled);
    // the commands thread is free again
    assert!(r.ss.batch(&s.song, USER, "track add after_cancel").wait().1);
}

#[test]
fn errors_come_back_as_the_renderers_sentence() {
    let s = Scratch::new("exp_fail", "daw_test_riddim", "sess_fail");
    let r = rig(&s, false, Some("Can't write to D:/locked: Access is denied. (os error 5)"));
    let e = start(&r, &s.song, &s.dir.join("out"), &Arc::new(ExportRun::new())).join().unwrap().unwrap_err();
    assert_eq!(e, ExportError::Failed("Can't write to D:/locked: Access is denied. (os error 5)".into()));
}

#[test]
fn a_missing_song_and_a_renderer_without_export_are_errors() {
    let s = Scratch::new("exp_none", "daw_test_riddim", "sess_none");
    let r = rig(&s, false, None);
    let e = start(&r, &s.dir.join("songs/nope.song.toml"), &s.dir.join("out"), &Arc::new(ExportRun::new())).join().unwrap().unwrap_err();
    assert!(matches!(&e, ExportError::Failed(m) if m.contains("no song file nope.song.toml yet")), "{e:?}");
    // the default `Renderer::export` says there is no audio
    let ss = Arc::new(Sessions::start(s.settings.clone(), Box::new(|| Audio::no_python("no sound here")), None).unwrap());
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let e = rt.block_on(ss.export(&s.song, spec(&s.dir.join("out")), Arc::new(ExportRun::new()))).unwrap_err();
    assert_eq!(e, ExportError::Failed(NO_AUDIO.into()));
}
