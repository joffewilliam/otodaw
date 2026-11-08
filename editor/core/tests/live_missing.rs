//! The live player on a song with one sample whose source file is missing: the sample pass
//! finishes (every sample counted, none stuck), names the missing sample, and the others build.
//!
//! Run: cargo test -p music-editor-core --test live_missing

mod common;
use common::live::*;

#[test]
fn a_missing_source_does_not_stop_the_pass_and_is_named() {
    // the lead sample is the last of the pass: before the fix the count stopped at 2 of 3
    let text = song_text(7, "", 0.0).replace("from = \"lead.wav\"", "from = \"gone.wav\"");
    let mut rig = Rig::new("missing", &text);
    rig.wait("the pass to finish", |p| {
        let s = p.status();
        s.samples_total > 0 && s.samples_done == s.samples_total
    });
    let st = rig.player.status();
    assert_eq!((st.samples_done, st.samples_total), (3, 3), "{st:?}");
    assert_eq!(st.missing, vec!["l".to_string()], "{st:?}");
}

#[test]
fn nothing_is_missing_when_every_source_is_there() {
    let mut rig = Rig::new("not_missing", &song_text(7, "", 0.0));
    rig.ready(1);
    assert!(rig.player.status().missing.is_empty());
}
