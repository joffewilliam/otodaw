//! `music-plughost.exe`: loads VST3 and CLAP plugins for the music editor in their own process.
//!
//! Usage (started by the client library, not by hand):
//!   music-plughost --serve <pipe base> [--parent <pid>] [--test-hooks]
//!   music-plughost --scan <plugin path> --format vst3|clap|internal --out <json file>
//!   music-plughost --version

#![windows_subsystem = "console"]

mod host;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let get = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    if args.iter().any(|a| a == "--version") {
        println!("music-plughost {} protocol {}", env!("CARGO_PKG_VERSION"), plughost::protocol::PROTOCOL_VERSION);
        return;
    }
    if let Some(base) = get("--serve") {
        let parent = get("--parent").and_then(|p| p.parse().ok());
        let code = host::serve(&base, parent, args.iter().any(|a| a == "--test-hooks"));
        std::process::exit(code);
    }
    if let (Some(path), Some(fmt), Some(out)) = (get("--scan"), get("--format"), get("--out")) {
        std::process::exit(host::scan::run(&path, &fmt, &out));
    }
    eprintln!("music-plughost: started by the music editor, not by hand (see docs/plughost.md)");
    std::process::exit(2);
}
