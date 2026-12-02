//! Which tracks play drums: the instrument a track loads decides when it can (a drum kit, the drum
//! sampler, a percussion instrument, a synth drum preset), and the track's name when it can't.

use music_model::render_check::{loads_drums, plays_pitches};
use music_model::song::Song;

/// A kit and a pitched instrument file, in a folder of their own.
fn instruments() {
    let dir = std::env::temp_dir().join(format!("daw_rs_drum_tracks_{}_instruments", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let head = |name: &str, family: &str, kind: &str| format!("name = \"{name}\"\nfamily = \"{family}\"\nkind = \"{kind}\"\nrange = [36, 84]\nlicence = \"CC0-1.0\"\n\n[[zones]]\nfile = \"a.wav\"\nroot = 60\nkeys = [36, 84]\n");
    for (id, text) in [("machine_kit", head("Machine kit", "drums", "kit")), ("timpani", head("Timpani", "drums", "pitched")), ("piano", head("Piano", "piano", "pitched"))] {
        std::fs::create_dir_all(dir.join(id)).unwrap();
        std::fs::write(dir.join(id).join("instrument.toml"), text).unwrap();
    }
    music_model::instfile::set_folders(Some(vec![dir]));
}

fn song() -> Song {
    let plugin = |key: &str, id: &str, preset: &str| format!("[plugins.{key}]\nname = \"{key}\"\nid = \"{id}\"\nformat = \"builtin\"\npreset = \"{preset}\"\n\n");
    let vst3 = |key: &str, preset: &str| format!("[plugins.{key}]\nname = \"BBC Symphony Orchestra\"\nid = \"vst3:535453566E61627462632073796D7068\"\nformat = \"vst3\"\nstate = \"{key}.state\"\npreset = \"{preset}\"\n\n");
    let track = |name: &str, inst: &str| if inst.is_empty() { format!("[[tracks]]\nname = \"{name}\"\n\n") } else { format!("[[tracks]]\nname = \"{name}\"\ninstrument = \"{inst}\"\n\n") };
    let mut text = "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 8\n\n".to_string();
    for p in [
        plugin("kit", "builtin:inst:machine_kit", ""),
        plugin("timp", "builtin:inst:timpani", ""),
        plugin("piano", "builtin:inst:piano", ""),
        plugin("bell", "builtin:gen:cowbell", ""),
        plugin("organ", "builtin:gen:drawbar_organ", ""),
        plugin("synkick", "builtin:synth", "Synth kick"),
        plugin("pad", "builtin:synth", "Warm pad"),
        plugin("pad2", "builtin:synth", "Warm pad"),
        plugin("sampler", "builtin:drums", ""),
        vst3("bbc_timp", "Discover Percussion/Timpani - Short Hits"),
        vst3("bbc_celli", "Discover Strings/Celli - Long"),
        vst3("bbc_celeste", "Discover Percussion/Celeste - Short Sustained Discover"),
    ] {
        text.push_str(&p);
    }
    for (name, inst) in [
        // a name that says nothing about drums: the instrument decides
        ("kit", "kit"),
        ("low", "synkick"),
        ("bell", "bell"),
        ("pads16", "sampler"),
        // a drum name on an instrument that plays pitches: the instrument decides
        ("drums", "piano"),
        ("perc", "timp"),
        ("organ", "organ"),
        // a plugin preset named as a drum plays drums; a pitched one in a percussion folder and one
        // with another name say nothing
        ("rumble", "bbc_timp"),
        ("low_celli", "bbc_celli"),
        ("glints", "bbc_celeste"),
        // the synth with another preset, and no instrument: the name decides
        ("hats", "pad"),
        ("lead", "pad2"),
        ("snare", ""),
    ] {
        text.push_str(&track(name, inst));
    }
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e:?}"))
}

#[test]
fn the_instrument_says_whether_a_track_plays_drums_and_the_name_is_the_fallback() {
    instruments();
    let s = song();
    for (track, drums) in [("kit", true), ("low", true), ("bell", true), ("pads16", true), ("drums", false), ("perc", false), ("organ", false), ("rumble", true), ("low_celli", false), ("glints", false), ("hats", true), ("lead", false), ("snare", true)] {
        assert_eq!(plays_pitches(&s, track), !drums, "{track}");
    }
    assert_eq!(loads_drums(&s, "kit"), Some(true));
    assert_eq!(loads_drums(&s, "drums"), Some(false));
    assert_eq!(loads_drums(&s, "hats"), None);
    assert_eq!(loads_drums(&s, "snare"), None);
    assert_eq!(loads_drums(&s, "rumble"), Some(true));
    assert_eq!(loads_drums(&s, "low_celli"), None);
    assert_eq!(loads_drums(&s, "glints"), None);
}
