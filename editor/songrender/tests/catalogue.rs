use music_model::song::Song;
use songrender::edits::{catalogue, pyrandom::PyRandom, EditConfig, Editor};
use songrender::samples::SampleSource;
use std::path::Path;

fn repo() -> std::path::PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../..") }

#[test]
fn choices_match_python_drum_specs() {
    for (piece, name, note) in [("kick","surge_kick_909",36), ("snare","surge_snare_tight",38), ("hat_closed","gogodze2_kit",42), ("hat_open","drumkit",46), ("perc","gogodze2_kit",37)] {
        let s = catalogue::select(&repo(), "riddim", &format!("drums.{piece}"), &mut PyRandom::new(1)).unwrap();
        assert_eq!((s.name.as_str(), s.drum_note), (name, Some(note)));
    }
    assert_eq!(catalogue::select(&repo(), "riddim", "piano", &mut PyRandom::new(5)).unwrap().name,"grand_piano");
    assert!(catalogue::select(&repo(), "riddim", "drums.nope", &mut PyRandom::new(1)).unwrap_err().contains("unknown drum piece"));
}

#[test]
fn sfz_wrapper_applies_inherited_ranges_trims_and_overrides() {
    let dir = std::env::temp_dir().join(format!("sfz-wrap-test-{}",std::process::id())); std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("child.sfz"), "<group> lokey=36 hikey=38 volume=-2 lovel=32 hivel=63\n<region> sample=a.wav\n").unwrap();
    let src=dir.join("source.sfz"); std::fs::write(&src,"#include \"child.sfz\"\n").unwrap();
    let spec=serde_json::json!({"keep_keys":[36,38],"trim_db":{"38":3},"sfz_overrides":[{"keys":[38,38],"vel":[32,63],"opcodes":{"amp_velcurve_32":0.5}}]});
    let path=songrender::edits::sfz::build(&src,&spec,&dir).unwrap(); let text=std::fs::read_to_string(path).unwrap();
    assert!(text.contains("lokey=36\nhikey=36")); assert!(text.contains("lokey=38\nhikey=38\nvolume=1\namp_velcurve_32=0.5")); assert!(!text.contains("lokey=37\nhikey=37"));
}

#[cfg(windows)]
#[test]
#[ignore = "requires local sfizz, Surge and VCSL/VSCO libraries"]
fn real_catalogue_cold_and_warm_builds() {
    let tools=Path::new(r"D:\New folder\tools\music");
    let cache=std::env::temp_dir().join(format!("music-catalogue-real-{}",std::process::id()));
    let mut cfg=EditConfig::with_tools(&repo(),tools,&[]).cache_root(&cache);
    cfg.recipe.surge.host_exe=std::env::var_os("MUSIC_PLUGHOST_EXE").expect("set MUSIC_PLUGHOST_EXE").into();
    let mut text = "[song]\nname=\"t\"\ngenre=\"riddim\"\nbpm=120.0\nkey=\"C minor\"\nbars=1\n".to_string();
    for (name, part) in [("a", "drums.kick"), ("b", "piano note=C4"), ("c", "drums.snare"), ("d", "drums.hat_closed"), ("e", "drums.hat_open"), ("f", "drums.perc")] { text.push_str(&format!("\n[samples.{name}]\nfrom=\"resample\"\nedits=[\"resample synth {part} beats=1 seed=1\"]\n")); }
    let song=Song::loads(&text,None).unwrap();
    let mut ed=Editor::new(cfg.clone());
    for name in ["a","b","c","d","e","f"] { let a=ed.get(&song,name).unwrap(); assert_eq!(a.data.frames(),72000); let peak=a.data.left().iter().chain(a.data.right()).map(|x|x.abs()).fold(0f32,f32::max); assert!(peak>0.0001,"{name} silent"); println!("{name}: peak={peak}"); }
    assert_eq!(ed.take_built().len(),6);
    let mut warm=Editor::new(cfg); for name in ["a","b","c","d","e","f"] { warm.get(&song,name).unwrap(); } assert!(warm.take_built().is_empty());
}

#[cfg(windows)]
#[test]
#[ignore = "requires local sfizz, Surge and VCSL/VSCO libraries"]
fn real_catalogue_invalidates_when_a_source_changes() {
    fn copy(from: &Path, to: &Path) { std::fs::create_dir_all(to).unwrap(); for e in std::fs::read_dir(from).unwrap() { let e = e.unwrap(); let t = to.join(e.file_name()); if e.path().is_dir() { copy(&e.path(), &t) } else { std::fs::copy(e.path(), t).unwrap(); } } }
    let tools = Path::new(r"D:\New folder\tools\music");
    let root = std::env::temp_dir().join(format!("music-catalogue-invalidate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (src, repo) = (repo().join("tools/music"), root.join("repo"));
    for d in ["instruments.d", "sfz", "framework/recipes"] { copy(&src.join(d), &repo.join("tools/music").join(d)); }
    std::fs::copy(src.join("instruments.json"), { std::fs::create_dir_all(repo.join("tools/music")).unwrap(); repo.join("tools/music/instruments.json") }).unwrap();
    copy(&repo_genres(), &repo.join("docs/music_research/genres"));
    let mut cfg = EditConfig::with_tools(&repo, tools, &[]).cache_root(&root.join("cache"));
    cfg.recipe.surge.host_exe = std::env::var_os("MUSIC_PLUGHOST_EXE").expect("set MUSIC_PLUGHOST_EXE").into();
    // seed 5 picks grand_piano (vcsl_grand_piano.sfz)
    let song = Song::loads("[song]\nname=\"t\"\ngenre=\"riddim\"\nbpm=120.0\nkey=\"C minor\"\nbars=1\n\n[samples.p]\nfrom=\"resample\"\nedits=[\"resample synth piano note=C4 beats=1 seed=5\"]\n", None).unwrap();
    let first = { let mut ed = Editor::new(cfg.clone()); let a = ed.get(&song, "p").unwrap(); assert_eq!(ed.take_built(), ["p"]); a.data.left().to_vec() };
    let mut warm = Editor::new(cfg.clone()); warm.get(&song, "p").unwrap(); assert!(warm.take_built().is_empty(), "warm build must read the cache");
    let tmpl = repo.join("tools/music/sfz/vcsl_grand_piano.sfz");
    std::fs::write(&tmpl, std::fs::read_to_string(&tmpl).unwrap() + "\n// edited\n").unwrap();
    let mut ed = Editor::new(cfg.clone()); let again = ed.get(&song, "p").unwrap();
    assert_eq!(ed.take_built(), ["p"], "a changed SFZ template builds the sample again");
    assert_eq!(first, again.data.left(), "a comment does not change the sound");
    let _ = std::fs::remove_dir_all(&root);
}

fn repo_genres() -> std::path::PathBuf { repo().join("docs/music_research/genres") }
