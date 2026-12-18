//! Builds the macOS window capture helper (`capture/macos.swift`) with `swiftc`, which comes
//! with Xcode's command line tools. Without it Studio still builds and says capture is missing.

fn main() {
    println!("cargo:rerun-if-changed=capture/macos.swift");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"))
        .join("cueframe-capture");
    let built = std::process::Command::new("swiftc")
        .args(["-O", "capture/macos.swift", "-o"])
        .arg(&out)
        .status();
    match built {
        Ok(status) if status.success() => {
            println!("cargo:rustc-env=CUEFRAME_CAPTURE_HELPER={}", out.display());
        }
        _ => println!("cargo:warning=swiftc could not build the window capture helper"),
    }
}
