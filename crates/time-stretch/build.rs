//! Compile the Signalsmith C++ wrapper.

fn main() {
    println!("cargo:rerun-if-changed=src/stretch.cpp");
    println!("cargo:rerun-if-changed=vendor");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .opt_level(3)
        .include("vendor")
        .file("src/stretch.cpp")
        .compile("stretch");
}
