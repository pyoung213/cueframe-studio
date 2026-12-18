//! Build the platform capture helper when the native toolchain is available.
use std::{path::PathBuf, process::Command};

fn main() {
    let directory = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    let (output, built) = match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => {
            println!("cargo:rerun-if-changed=capture/macos.swift");
            let output = directory.join("cueframe-capture");
            let built = Command::new("swiftc")
                .args(["-O", "capture/macos.swift", "-o"])
                .arg(&output)
                .status();
            (output, built)
        }
        Ok("windows") => {
            println!("cargo:rerun-if-changed=capture/windows.cpp");
            println!("cargo:rerun-if-changed=capture/fit.h");
            let output = directory.join("cueframe-capture.exe");
            let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("capture/windows.cpp");
            let built = Command::new("cl.exe")
                .current_dir(directory)
                .args([
                    "/nologo",
                    "/std:c++17",
                    "/EHsc",
                    "/O2",
                    "/Fe:cueframe-capture.exe",
                ])
                .arg(source)
                .args([
                    "/link",
                    "windowsapp.lib",
                    "user32.lib",
                    "d3d11.lib",
                    "mfplat.lib",
                    "mfreadwrite.lib",
                    "mfuuid.lib",
                ])
                .status();
            (output, built)
        }
        _ => return,
    };
    if built.is_ok_and(|status| status.success()) {
        println!(
            "cargo:rustc-env=CUEFRAME_CAPTURE_HELPER={}",
            output.display()
        );
    } else {
        println!("cargo:warning=Could not build the native window capture helper");
    }
}
