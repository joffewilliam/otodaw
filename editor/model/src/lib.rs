//! The song model and command layer of the music editor, ported from tools/music/daw.
//!
//! - `song`: the song file types, their checks and the TOML read and write (same format as
//!   song.py writes).
//! - `commands`: the command language (`daw.py` syntax, output and errors), undo and redo,
//!   offers and picks, the song lock and commands.log.
//! - `roll`: note clips as notes, for the piano roll and the `roll` command.
//! - `seams`: the traits the audio engine and the sample library implement.
//! - `cli`: the `daw-rs` command line as a function, for binaries with different audio.
//!
//! See docs/model.md.

pub mod autoclip;
pub mod batch_bars;
pub mod builtin;
pub mod changes;
pub mod cli;
pub mod commands;
pub mod difflib;
pub mod durable;
pub mod edit;
pub mod export;
pub mod fx;
pub mod genres;
pub mod harmony;
pub mod instfile;
pub mod named;
pub mod git;
pub mod layer;
pub mod layout;
pub mod lock;
pub mod midifile;
pub mod paths;
pub mod pattern;
pub mod performance;
pub mod pybridge;
pub mod quality;
pub mod render_check;
pub mod repeat;
pub mod py;
pub mod roll;
pub mod seams;
pub mod settings;
pub mod sfz;
pub mod sidefiles;
pub mod song;
pub mod song_cache;
pub mod spread;
pub mod synth_sounds;
pub mod theory;
pub mod timing;
pub mod userlib;
pub mod warp;
