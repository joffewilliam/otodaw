// Compiles the C wrapper around the vendored Signalsmith Stretch headers (MIT, see
// vendor/signalsmith/*/LICENSE.txt). The Rust side declares the few functions it uses by hand, so
// the build needs only a C++ compiler, not libclang.
fn main() {
    println!("cargo:rerun-if-changed=vendor/signalsmith/wrapper.cpp");
    println!("cargo:rerun-if-changed=vendor/signalsmith/signalsmith-stretch/signalsmith-stretch.h");
    let mut b = cc::Build::new();
    b.cpp(true).file("vendor/signalsmith/wrapper.cpp").include("vendor/signalsmith").include("vendor/signalsmith/signalsmith-stretch");
    if b.get_compiler().is_like_msvc() {
        b.flag("/std:c++17").flag("/EHsc").flag("/O2");
    } else {
        b.flag("-std=c++14").flag("-O2");
    }
    b.compile("signalsmith_stretch_wrapper");
}
