//! `daw-rs-rust`: `daw-rs` with the Rust renderer. Same commands, same output.
//!
//!     daw-rs-rust [--who <name>] [--engine rust|python] <song> <command ...>
//!     daw-rs-rust [--who <name>] [--engine rust|python] <song> -
//!
//! Samples are built by the Rust sample editor, and `render`, `measure` and the `show ... sound` /
//! `show sections` views run in Rust (editor/songrender). Only the sample library (`find`,
//! `audition <library id>`, `sample <name> <library id>`) goes through the Python bridge, which
//! starts on the first library call. `--engine python` runs everything in Python, which makes this
//! binary the same as `daw-rs`. `daw-rs --engine rust` runs this program.

use music_model::cli::{run, Engine};

fn main() {
    if songrender::words::worker_main(&std::env::args().collect::<Vec<_>>()) {
        return;
    }
    music_model::seams::set_plugins(songrender::plugins::catalog);
    music_model::seams::set_word_bank(songrender::words::catalog);
    let code = run(std::env::args().skip(1).collect(), Engine::Rust, &|engine, env| songrender::seam::backends(env, engine));
    std::process::exit(code);
}
