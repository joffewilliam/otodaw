//! Catalogue samples on a small repo and tools folder of the test's own: the cache key follows the
//! files the sound is made from, and a missing SFZ, library, plugin or host gives an error that says
//! what to do. No plugin is started. The real plugins are in `tests/catalogue.rs` (ignored).

use music_model::song::Song;
use songrender::edits::{catalogue, pyrandom::PyRandom, EditConfig, Editor};
use std::path::{Path, PathBuf};

struct Env {
    repo: PathBuf,
    tools: PathBuf,
    plug: PathBuf,
}

fn put(path: impl AsRef<Path>, text: &str) {
    let p = path.as_ref();
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn env(tag: &str) -> Env {
    let root = std::env::temp_dir().join(format!("catalogue_env_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (repo, tools, plug) = (root.join("repo"), root.join("tools"), root.join("plug"));
    let music = repo.join("tools/music");
    let entry = |engine: &str, source: &str| format!(r#"{{"engine":"{engine}","source":"{source}","gain_db":0.0,"transpose":0}}"#);
    put(
        music.join("instruments.json"),
        &format!(
            r#"{{"instruments":{{"kit_sfz":{},"lib_sfz":{},"pad":{},"gone_sfz":{},"gone_lib":{},"odd":{}}}}}"#,
            entry("sfizz", "tmpl"),
            entry("sfizz", "libs:lib/Programs/k.sfz"),
            entry("surge", "Pads/X"),
            entry("sfizz", "nosuch"),
            entry("sfizz", "libs:nolib/Programs/k.sfz"),
            entry("sampler", "x"),
        ),
    );
    put(
        music.join("framework/recipes/t.toml"),
        "[catalogue]\na=[\"kit_sfz\"]\nb=[\"lib_sfz\"]\nc=[\"pad\"]\nd=[\"gone_sfz\"]\ne=[\"gone_lib\"]\nf=[\"odd\"]\n[drums.kick]\nchoices=[{instrument=\"kit_sfz\",note=36}]\n",
    );
    put(music.join("sfz/tmpl.sfz"), "<region> sample=$VCSL/x.wav key=60\n");
    put(repo.join("docs/music_research/genres/t.toml"), "[meta]\nid=\"t\"\n");
    put(tools.join("VCSL/x.wav"), "x");
    put(tools.join("VSCO-2-CE/y.wav"), "y");
    put(tools.join("libs/lib/Programs/k.sfz"), "<control> default_path=../Samples/\n<region> sample=s1.wav key=60\n");
    put(tools.join("libs/lib/Samples/s1.wav"), "s1");
    put(tools.join("libs/lib/Samples/other.wav"), "other");
    put(plug.join("sfizz.vst3/Contents/x86_64-win/sfizz.vst3"), "sfizz");
    put(plug.join("Surge XT.vst3/Contents/x86_64-win/Surge XT.vst3"), "surge");
    put(plug.join("SurgeXTData/patches_factory/Pads/X.fxp"), "fxp");
    Env { repo, tools, plug }
}

impl Env {
    fn cfg(&self) -> EditConfig {
        EditConfig::with_tools(&self.repo, &self.tools, &[self.plug.clone()])
    }
    fn key(&self, part: &str) -> Result<String, String> {
        catalogue::dependency_key(&self.cfg().recipe, "t", part, 1)
    }
}

#[test]
fn key_follows_exactly_the_files_the_sound_is_made_from() {
    let e = env("key");
    let base: Vec<String> = ["a", "b", "c"].iter().map(|p| e.key(p).unwrap()).collect();
    assert_eq!(base[0], e.key("a").unwrap(), "same files, same key");
    assert_ne!(base[0], base[1]);
    // a file in a library that no region names does not change the key; one a region names does
    put(e.tools.join("libs/lib/Samples/other.wav"), "other, changed");
    put(e.tools.join("VSCO-2-CE/y.wav"), "y, changed");
    assert_eq!(e.key("b").unwrap(), base[1]);
    assert_eq!(e.key("a").unwrap(), base[0]);
    put(e.tools.join("libs/lib/Samples/s1.wav"), "s1, changed");
    assert_ne!(e.key("b").unwrap(), base[1]);
    assert_eq!(e.key("a").unwrap(), base[0]);
    put(e.tools.join("VCSL/x.wav"), "x, changed");
    assert_ne!(e.key("a").unwrap(), base[0]);
    // the template, the library SFZ, the plugin, the Surge patch, the recipe
    let a1 = e.key("a").unwrap();
    put(e.repo.join("tools/music/sfz/tmpl.sfz"), "<region> sample=$VCSL/x.wav key=61\n");
    assert_ne!(e.key("a").unwrap(), a1);
    let b1 = e.key("b").unwrap();
    put(e.tools.join("libs/lib/Programs/k.sfz"), "<control> default_path=../Samples/\n<region> sample=s1.wav key=61\n");
    assert_ne!(e.key("b").unwrap(), b1);
    let a2 = e.key("a").unwrap();
    put(e.plug.join("sfizz.vst3/Contents/x86_64-win/sfizz.vst3"), "sfizz, new version");
    assert_ne!(e.key("a").unwrap(), a2);
    assert_eq!(e.key("c").unwrap(), base[2], "a Surge instrument does not depend on sfizz");
    let c1 = e.key("c").unwrap();
    put(e.plug.join("SurgeXTData/patches_factory/Pads/X.fxp"), "fxp, edited");
    assert_ne!(e.key("c").unwrap(), c1);
    let c2 = e.key("c").unwrap();
    let r = e.repo.join("tools/music/framework/recipes/t.toml");
    std::fs::write(&r, std::fs::read_to_string(&r).unwrap() + "# edited\n").unwrap();
    assert_ne!(e.key("c").unwrap(), c2);
}

#[test]
fn missing_files_give_actionable_errors() {
    let e = env("errors");
    let err = e.key("d").unwrap_err();
    assert!(err.contains("SFZ template") && err.contains("nosuch") && err.contains("instruments.json"), "{err}");
    let err = e.key("e").unwrap_err();
    assert!(err.contains("nolib") && err.contains("setup.py --libs"), "{err}");
    assert!(e.key("f").unwrap_err().contains("unsupported catalogue engine 'sampler'"));
    assert!(e.key("zzz").unwrap_err().contains("no recipe or catalogue entry for part 'zzz'"));
    std::fs::remove_dir_all(e.tools.join("VCSL")).unwrap();
    let err = e.key("a").unwrap_err();
    assert!(err.contains("sample library") && err.contains("VCSL") && err.contains("setup.py"), "{err}");
    std::fs::remove_dir_all(e.plug.join("sfizz.vst3")).unwrap();
    let err = e.key("b").unwrap_err();
    assert!(err.contains("sfizz plugin not found") && err.contains("plugin_folders"), "{err}");
    std::fs::remove_file(e.plug.join("SurgeXTData/patches_factory/Pads/X.fxp")).unwrap();
    let err = e.key("c").unwrap_err();
    assert!(err.contains("Surge patch") && err.contains("X.fxp") && err.contains("missing"), "{err}");
    std::fs::remove_dir_all(e.plug.join("Surge XT.vst3")).unwrap();
    let err = e.key("c").unwrap_err();
    assert!(err.contains("Surge XT plugin not found"), "{err}");
}

#[cfg(windows)]
#[test]
fn render_reports_missing_sfz_library_plugin_and_host_before_starting_anything() {
    let e = env("render");
    let mut cfg = e.cfg();
    cfg.recipe.surge.host_exe = e.tools.join("no-such-host.exe");
    let pick = |part: &str| catalogue::select(&e.repo, "t", part, &mut PyRandom::new(1)).unwrap();
    let err = catalogue::render(&cfg.recipe, &pick("d"), 60, 0.5).unwrap_err();
    assert!(err.contains("SFZ template") && err.contains("nosuch"), "{err}");
    let err = catalogue::render(&cfg.recipe, &pick("e"), 60, 0.5).unwrap_err();
    assert!(err.contains("nolib") && err.contains("setup.py --libs"), "{err}");
    let err = catalogue::render(&cfg.recipe, &pick("a"), 60, 0.5).unwrap_err();
    assert!(err.contains("plugin host not found") && err.contains("MUSIC_PLUGHOST_EXE"), "{err}");
    let err = catalogue::render(&cfg.recipe, &pick("a"), 200, 0.5).unwrap_err();
    assert!(err.contains("outside 0-127"), "{err}");
    let err = catalogue::render(&cfg.recipe, &pick("a"), 60, 0.0).unwrap_err();
    assert!(err.contains("beats must be positive"), "{err}");
    std::fs::remove_dir_all(e.plug.join("sfizz.vst3")).unwrap();
    let err = catalogue::render(&cfg.recipe, &pick("a"), 60, 0.5).unwrap_err();
    assert!(err.contains("sfizz plugin not found"), "{err}");
}

fn song_with(edit: &str) -> Song {
    Song::loads(&format!("[song]\nname=\"t\"\ngenre=\"t\"\nbpm=120.0\nkey=\"C minor\"\nbars=1\n\n[samples.s]\nfrom=\"resample\"\nedits=[\"{edit}\"]\n"), None).unwrap()
}

#[test]
fn editor_reports_command_errors() {
    let e = env("editor");
    let err = |edit: &str| {
        let mut ed = Editor::new(e.cfg());
        ed.sample(&song_with(edit), "s").err().map(|x| x.text().to_string()).unwrap_or_default()
    };
    assert!(err("resample synth a seed=x").contains("invalid literal for int() with base 10: 'x'"), "{}", err("resample synth a seed=x"));
    assert!(err("resample synth a beats=abc").contains("could not convert string to float: 'abc'"));
    assert!(err("resample synth a recipe=r").contains("recipe= applies to Surge recipes"));
    assert!(err("resample synth drums").contains("use drums.kick"));
    assert!(err("resample synth drums.nope").contains("unknown drum piece 'nope'"));
    assert!(err("resample synth d note=C4").contains("SFZ template"));
    assert!(err("resample synth e note=C4").contains("setup.py --libs"));
}

#[test]
fn editor_key_changes_when_a_source_file_changes() {
    let e = env("editorkey");
    let song = song_with("resample synth a note=C4 seed=1");
    let k1 = Editor::new(e.cfg()).chain_key(&song, "s").unwrap();
    assert_eq!(k1, Editor::new(e.cfg()).chain_key(&song, "s").unwrap());
    put(e.tools.join("VCSL/x.wav"), "x, changed again");
    assert_ne!(k1, Editor::new(e.cfg()).chain_key(&song, "s").unwrap());
    let other = song_with("resample synth a note=D4 seed=1");
    assert_ne!(Editor::new(e.cfg()).chain_key(&other, "s").unwrap(), Editor::new(e.cfg()).chain_key(&song, "s").unwrap());
}
