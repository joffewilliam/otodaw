// Compiles the C wrapper around the engine's vendored Signalsmith Stretch headers (MIT, see
// ../engine/vendor/signalsmith/*/LICENSE.txt) for the real-time pitch shifter. The Rust side
// declares the few functions it uses by hand, so the build needs only a C++ compiler.
fn main() {
    println!("cargo:rerun-if-changed=src/pitch_wrapper.cpp");
    println!("cargo:rerun-if-changed=../engine/vendor/signalsmith/signalsmith-stretch/signalsmith-stretch.h");
    let mut b = cc::Build::new();
    b.cpp(true)
        .file("src/pitch_wrapper.cpp")
        .include("../engine/vendor/signalsmith")
        .include("../engine/vendor/signalsmith/signalsmith-stretch");
    if b.get_compiler().is_like_msvc() {
        b.flag("/std:c++17").flag("/EHsc").flag("/O2");
    } else {
        b.flag("-std=c++14").flag("-O2");
    }
    if std::env::var("CARGO_FEATURE_RT_CHECK").is_ok() {
        b.define("DSP_COUNT_ALLOCS", None);
    }
    b.compile("dsp_pitch_wrapper");
}
