//! Audit (temporary, untracked): clicks when a song is edited while it plays. The song text is
//! mapped with the real mapping (`map_song`, the same `Ids` from edit to edit, as the live player
//! does) and played through the engine's real-time path in 256-frame blocks.
//!
//!     cargo run -p music-songrender --example audit_song_edits

#[path = "../../engine/examples/audit_common/mod.rs"]
mod common;
use common::*;

use engine::clip::AudioData;
use engine::{AudioSide, Engine, EngineConfig};
use music_model::song::Song;
use songrender::mapping::{map_song, Ids, MapOptions};
use songrender::samples::{Built, SampleSource};
use std::sync::Arc;

const BLOCK: usize = 256;

struct Mem(Arc<Built>);
impl SampleSource for Mem {
    fn get(&mut self, _: &Song, _: &str) -> Result<Arc<Built>, String> {
        Ok(self.0.clone())
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(60.0))
    }
}

fn song(track: &str, extra: &str) -> Song {
    let text = format!(
        "[song]\nname = \"t\"\ngenre = \"riddim\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 8\n\n[samples.k]\nfrom = \"k.wav\"\n\n[[tracks]]\nname = \"t\"\n{track}\n\n[[clips]]\ntrack = \"t\"\nbars = [1, 8]\nsample = \"k\"\n{extra}\n"
    );
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn run(eng: &mut Engine, audio: &mut AudioSide, frames: usize, mut at: impl FnMut(usize, &mut Engine)) -> Vec<f32> {
    let mut l = vec![0f32; frames];
    let mut r = vec![0f32; frames];
    let mut done = 0;
    while done < frames {
        at(done, eng);
        let n = BLOCK.min(frames - done);
        audio.process(&mut l[done..done + n], &mut r[done..done + n]);
        done += n;
        eng.poll();
    }
    l
}

/// Play `a`, edit to `b` at frame 48128 (the switch lands on bar 2, frame 96000); the left channel.
fn edit(src: &Arc<Built>, a: &Song, b: &Song) -> Vec<f32> {
    let opts = MapOptions { sample_rate: SR, max_block: BLOCK, origin: 0, solo: vec![], offline: false };
    let mut ids = Ids::new();
    let mut mem = Mem(src.clone());
    let (mut eng, mut audio) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let m = map_song(a, &mut ids, &mut mem, &opts, &|_| false).unwrap();
    eng.submit(m.spec).unwrap();
    eng.play();
    let mut pending = Some(b);
    run(&mut eng, &mut audio, 3 * 48000, |f, e| {
        if f >= 48128 {
            if let Some(b) = pending.take() {
                let m = {
                    let keep = |id| e.has_device(id);
                    map_song(b, &mut ids, &mut mem, &opts, &keep).unwrap()
                };
                e.submit(m.spec).unwrap();
                for (d, id, v) in m.params {
                    e.set_param(d, id, v);
                }
            }
        }
    })
}

fn main() {
    let n = 20 * 48000;
    let one = Arc::new(Built { data: Arc::new(AudioData::stereo(vec![1.0; n], vec![1.0; n])), slices: vec![] });
    let cosv: Vec<f32> = (0..n).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / SR).cos()) as f32).collect();
    let tone = Arc::new(Built { data: Arc::new(AudioData::stereo(cosv.clone(), cosv.clone())), slices: vec![] });
    let natural = max_step(&cosv, 1, 48000).0;
    println!("the switch lands on bar 2 (frame 96000); DC clip of 1.0 and a 100 Hz cosine at 0.5 (natural step {natural:.5})");
    let cases: Vec<(&str, Song, Song)> = vec![
        ("effect setting edited: gain -12dB -> gain -6dB", song("fx = [\"gain -12dB\"]", ""), song("fx = [\"gain -6dB\"]", "")),
        ("effect bypassed: gain -12dB -> gain -12dB bypass", song("fx = [\"gain -12dB\"]", ""), song("fx = [\"gain -12dB bypass\"]", "")),
        ("effect bypass off", song("fx = [\"gain -12dB bypass\"]", ""), song("fx = [\"gain -12dB\"]", "")),
        ("effect removed: gain -12dB -> none", song("fx = [\"gain -12dB\"]", ""), song("", "")),
        ("effect added: none -> gain -12dB", song("", ""), song("fx = [\"gain -12dB\"]", "")),
        ("filter cutoff edited: lp 8000Hz -> lp 300Hz", song("fx = [\"filter lp cutoff=8000Hz\"]", ""), song("fx = [\"filter lp cutoff=300Hz\"]", "")),
        ("track volume_db 0 -> -12", song("", ""), song("volume_db = -12.0", "")),
        ("track pan 0 -> 1 (left ch)", song("", ""), song("pan = 1.0", "")),
        ("track mute", song("", ""), song("mute = true", "")),
        (
            "volume automation edited: flat 0 dB -> flat -12 dB",
            song("", "\n[[automation]]\ntrack = \"t\"\nparam = \"volume_db\"\npoints = [[1.0, 0.0], [8.0, 0.0]]"),
            song("", "\n[[automation]]\ntrack = \"t\"\nparam = \"volume_db\"\npoints = [[1.0, -12.0], [8.0, -12.0]]"),
        ),
        (
            "volume automation added: fader 0 dB -> lane -12 dB",
            song("", ""),
            song("", "\n[[automation]]\ntrack = \"t\"\nparam = \"volume_db\"\npoints = [[1.0, -12.0], [8.0, -12.0]]"),
        ),
        (
            "effect automation edited: gain db lane 0 -> -12",
            song("fx = [\"gain 0dB\"]", "\n[[automation]]\ntrack = \"t\"\nfx = 1\nparam = \"db\"\npoints = [[1.0, 0.0], [8.0, 0.0]]"),
            song("fx = [\"gain 0dB\"]", "\n[[automation]]\ntrack = \"t\"\nfx = 1\nparam = \"db\"\npoints = [[1.0, -12.0], [8.0, -12.0]]"),
        ),
        ("clip gain_db 0 -> -12 (clips cross-fade)", song("", ""), song("", "gain_db = -12.0")),
    ];
    for (name, a, b) in &cases {
        let d = edit(&one, a, b);
        let t = edit(&tone, a, b);
        let (s1, at1) = max_step(&d, 90000, 3 * 48000);
        let (s2, at2) = max_step(&t, 90000, 3 * 48000);
        println!("{name:<52} DC: step {s1:.5} at {at1} ({:.4} -> {:.4}) | 100 Hz: step {s2:.5} at {at2} ({:.1}x natural)", d[at1 - 1], d[at1], s2 / natural);
    }
    // a reverb whose setting is edited: its tail
    let burst: Vec<f32> = cosv.iter().enumerate().map(|(i, v)| if i < 95_000 { *v } else { 0.0 }).collect();
    let b = Arc::new(Built { data: Arc::new(AudioData::stereo(burst.clone(), burst)), slices: vec![] });
    let o = edit(&b, &song("fx = [\"reverb size=80% wet=50%\"]", "fade_in_ms = 0.0"), &song("fx = [\"reverb size=80% wet=45%\"]", "fade_in_ms = 0.0"));
    let (s, at) = max_step(&o, 95_500, 3 * 48000);
    println!(
        "reverb wet edited 50% -> 45% while its tail rings: step {s:.5} at {at}; tail level 10 ms before the switch {:.1} dB, 10 ms after {:.1} dB",
        rms_db(&o[95_520..96_000]),
        rms_db(&o[96_000..96_480])
    );
}
