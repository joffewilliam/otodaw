//! `daw-rs`: the command line of the Rust song model, run like tools/music/daw/daw.py.
//!
//!     daw-rs [--who <name>] [--engine python|rust] <song> <command ...>     run one command
//!     daw-rs [--who <name>] [--engine python|rust] <song> -                 run commands from stdin, one per line
//!     daw-rs help [<command>]
//!
//! Audio and the sample library go through the Python tools (src/pybridge.rs). `--engine rust`
//! runs `daw-rs-rust` (editor/songrender) instead, which renders and measures in Rust. The
//! command line itself is `music_model::cli`.

fn main() {
    std::process::exit(music_model::cli::run_python(std::env::args().skip(1).collect()));
}
