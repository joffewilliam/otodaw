//! `daw-rs-rust`: `daw-rs` with the Rust renderer. Same commands, same output.
//!
//!     daw-rs-rust [--who <name>] [--engine rust|python] <song> <command ...>
//!     daw-rs-rust [--who <name>] [--engine rust|python] <song> -
//!
//! `render`, `measure` and the `show ... sound` / `show sections` views run in Rust
//! (editor/songrender). Building samples and the sample library still go through the Python
//! bridge until the Rust sample editor is wired in. `--engine python` runs the renderer in Python
//! too, which makes this binary the same as `daw-rs`. `daw-rs --engine rust` runs this program.

use music_model::cli::{run, Engine};

fn main() {
    // plugin effects and instruments in songs (fx add plugin, track set instrument=plugin:, plugins)
    music_model::seams::set_plugins(songrender::plugins::catalog);
    let code = run(std::env::args().skip(1).collect(), Engine::Rust, &|engine, env| Ok(songrender::seam::backends(env, engine)));
    std::process::exit(code);
}
