fn main() {
    println!("cargo:rerun-if-env-changed=STAGECUT_BUILD_ID");
    let mut version = std::env::var("CARGO_PKG_VERSION").unwrap();
    if let Ok(id) = std::env::var("STAGECUT_BUILD_ID") {
        assert!(
            id.split('.').all(|part| !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')),
            "STAGECUT_BUILD_ID must contain valid SemVer metadata"
        );
        version.push('+');
        version.push_str(&id);
    }
    println!("cargo:rustc-env=STAGECUT_BUILD_VERSION={version}");
    // Match the 8 MiB default main-thread stack of Linux/macOS on Windows MSVC so
    // unoptimized debug builds with clap derive + FFmpeg/compositor never hit the
    // 1 MiB Windows default stack limit.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg=/STACK:8388608");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
