use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=macos/recorder.m");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => panic!("Unsupported macOS recorder architecture"),
    };
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("hoi4-window-recorder");
    // A macOS target checked from another host (cargo check / clippy --target aarch64-apple-darwin on Linux or
    // Windows) has no xcrun: the macOS code paths are type-checked against an empty recorder. Such a build cannot
    // link for macOS anyway, so no binary carries the placeholder.
    let host = env::var("HOST").unwrap_or_default();
    if !host.contains("apple-darwin") {
        println!("cargo:warning=macOS recorder not built on a non-macOS host (type-check only)");
        std::fs::write(&output, b"").expect("write the recorder placeholder");
        return;
    }
    let status = Command::new("xcrun")
        .args([
            "clang",
            "-arch",
            arch,
            "-mmacosx-version-min=12.3",
            "-fobjc-arc",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-Wno-unused-parameter",
            "-framework",
            "Foundation",
            "-framework",
            "ScreenCaptureKit",
            "-framework",
            "AVFoundation",
            "-framework",
            "ApplicationServices",
            "-framework",
            "CoreMedia",
            "macos/recorder.m",
            "-o",
        ])
        .arg(output)
        .status()
        .expect("macOS recording bridge requires Xcode command line tools");
    assert!(
        status.success(),
        "macOS recording bridge compilation failed"
    );
}
