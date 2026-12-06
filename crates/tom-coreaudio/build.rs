use std::{env, path::PathBuf, process::Command};

fn main() {
    if std::env::var("TARGET").ok().as_deref() != Some("aarch64-apple-darwin") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let build = Command::new("xcrun")
        .args([
            "clang++",
            "-std=c++20",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-O3",
            "-c",
            "native/device.cpp",
            "-o",
        ])
        .arg(out.join("device.o"))
        .status()
        .unwrap();
    assert!(build.success());
    assert!(
        Command::new("xcrun")
            .args(["ar", "rcs"])
            .arg(out.join("libtom_coreaudio_hal.a"))
            .arg(out.join("device.o"))
            .status()
            .unwrap()
            .success()
    );
    println!("cargo:rerun-if-changed=native/device.cpp");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=tom_coreaudio_hal");
    println!("cargo:rustc-link-lib=c++");
    println!("cargo:rustc-link-lib=framework=CoreAudio");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
}
