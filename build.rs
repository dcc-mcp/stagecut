fn main() {
    // Match the 8 MiB default main-thread stack of Linux/macOS on Windows MSVC so
    // unoptimized debug builds with clap derive + FFmpeg/compositor never hit the
    // 1 MiB Windows default stack limit.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/STACK:8388608");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
