//! Embeds `music-plughost.manifest` in the host exe: the process is per-monitor DPI aware (V2)
//! from before any window or plugin DLL exists, and a plugin can't set something else first.

fn main() {
    println!("cargo:rerun-if-changed=music-plughost.manifest");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if windows && msvc {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bin=music-plughost=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=music-plughost=/MANIFESTINPUT:{dir}\\music-plughost.manifest");
    }
}
