//! Builds the Mac app and puts it at one place, so Finder, the Dock and `open` always start the
//! same copy. The new app is made whole and asked to name itself before it takes the old one's
//! place. A copy that is running keeps running and offers to relaunch. Signing for other people's
//! Macs is a separate piece of work; this signs for this Mac only.

use crate::{command, phase, root, run, voicebox};
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const APP: &str = "Cueframe Studio.app";
/// Tells a copy this command made from anything else of that name.
const IDENTIFIER: &str = "studio.cueframe.local";

/// What the build says about itself, compiled in and written beside it.
struct Build {
    number: String,
    revision: String,
    built: String,
}

fn output(mut command: Command) -> Result<String> {
    let output = command
        .output()
        .with_context(|| format!("starting {command:?}"))?;
    ensure!(output.status.success(), "{command:?} failed");
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

impl Build {
    fn here() -> Result<Self> {
        let git = |args: &[&str]| output(command("git", args));
        let mut revision = git(&["rev-parse", "--short=9", "HEAD"])?;
        if !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
            revision.push_str(" with local changes");
        }
        let built = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        Ok(Self {
            number: git(&["rev-list", "--count", "HEAD"])?,
            revision,
            built: built.to_string(),
        })
    }
}

pub fn install(to: Option<PathBuf>) -> Result<()> {
    ensure!(
        cfg!(target_os = "macos"),
        "cargo x install makes the Mac app; elsewhere use cargo x app"
    );
    let to = match to {
        Some(to) => to,
        None => {
            PathBuf::from(std::env::var_os("HOME").context("no home folder")?).join("Applications")
        }
    };
    std::fs::create_dir_all(&to).with_context(|| format!("creating {}", to.display()))?;
    let to = to.canonicalize()?;
    let place = to.join(APP);
    ours(&place)?;

    let build = Build::here()?;
    phase("build", || {
        let packages = ["-p", "cueframe-studio", "-p", "cueframe-cli"];
        let mut cargo = command("cargo", &["build", "--release", "--quiet"]);
        cargo
            .args(packages)
            .env("CUEFRAME_BUILD", &build.number)
            .env("CUEFRAME_REVISION", &build.revision)
            .env("CUEFRAME_BUILT", &build.built);
        run(cargo)
    })?;
    // Beside its destination, so moving it into place is one rename.
    let stage = to.join(format!(".cueframe-install-{}", std::process::id()));
    let installed = phase("install", || {
        let app = stage.join(APP);
        assemble(&app, &build)?;
        names_itself(&app, &build)?;
        swap(&app, &place, &stage.join("previous.app"))
    });
    if stage.join("previous.app").exists() && !place.exists() {
        bail!(
            "the app that was installed is in {}; move it back to {}",
            stage.join("previous.app").display(),
            place.display()
        );
    }
    let _ = std::fs::remove_dir_all(&stage);
    installed?;
    println!("\nBuild {} is at {}", build.number, place.display());
    println!(
        "Open it from Finder, or with:\n  open \"{}\"",
        place.display()
    );
    println!("A copy that is already open keeps running until you choose Relaunch in it.");
    Ok(())
}

/// Refuses to replace something this command did not make.
fn ours(place: &Path) -> Result<()> {
    if place.exists() {
        let info = std::fs::read_to_string(place.join("Contents/Info.plist")).unwrap_or_default();
        ensure!(
            info.contains(IDENTIFIER),
            "{} was not made by cargo x install; move it first",
            place.display()
        );
    }
    Ok(())
}

fn assemble(app: &Path, build: &Build) -> Result<()> {
    let programs = app.join("Contents/MacOS");
    let resources = app.join("Contents/Resources");
    std::fs::create_dir_all(&programs)?;
    std::fs::create_dir_all(&resources)?;
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| root().join("target"), PathBuf::from)
        .join("release");
    for name in ["cueframe-studio", "cueframe"] {
        std::fs::copy(target.join(name), programs.join(name))
            .with_context(|| format!("copying {name}"))?;
    }
    let mut swift = command("swiftc", &["-O", "crates/app/capture/macos.swift", "-o"]);
    swift.arg(programs.join("cueframe-capture"));
    run(swift)?;
    std::fs::copy(
        root().join("assets/brand/Cueframe.icns"),
        resources.join("Cueframe.icns"),
    )?;
    std::fs::write(app.join("Contents/Info.plist"), info(build)?)?;
    let mut sign = command("codesign", &["--force", "--deep", "--sign", "-"]);
    sign.arg(app);
    ensure!(sign.output()?.status.success(), "codesign failed");
    Ok(())
}

fn info(build: &Build) -> Result<String> {
    // Apps opened from Finder don't see the shell's PATH.
    let ffmpeg = output(command("which", &["ffmpeg"]))
        .context("FFmpeg was not found; run scripts/bootstrap.sh")?;
    let ffmpeg = Path::new(&ffmpeg).canonicalize()?;
    let ffmpeg = ffmpeg.parent().context("FFmpeg has no folder")?;
    Ok(plist(build, &schema()?, ffmpeg, &voicebox()))
}

/// The project format this source writes.
fn schema() -> Result<String> {
    let core = std::fs::read_to_string(root().join("crates/core/src/lib.rs"))?;
    let line = core
        .lines()
        .find_map(|line| line.strip_prefix("pub const SCHEMA_VERSION: u32 = "))
        .context("cueframe-core has no SCHEMA_VERSION")?;
    Ok(line.trim_end_matches(';').to_owned())
}

fn plist(build: &Build, schema: &str, ffmpeg: &Path, voicebox: &Path) -> String {
    let safe = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let entry = |key: &str, value: &str| {
        format!("  <key>{key}</key>\n  <string>{}</string>\n", safe(value))
    };
    let mut entries = String::new();
    for (key, value) in [
        ("CFBundleIdentifier", IDENTIFIER),
        ("CFBundleName", "Cueframe Studio"),
        ("CFBundleDisplayName", "Cueframe Studio"),
        ("CFBundleExecutable", "cueframe-studio"),
        ("CFBundleIconFile", "Cueframe.icns"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleShortVersionString", env!("CARGO_PKG_VERSION")),
        ("CFBundleVersion", &build.number),
        ("CueframeRevision", &build.revision),
        ("CueframeBuilt", &build.built),
        ("CueframeProjectFormat", schema),
        (
            "NSMicrophoneUsageDescription",
            "Record voice takes and voice samples in Cueframe Studio.",
        ),
    ] {
        entries.push_str(&entry(key, value));
    }
    entries.push_str("  <key>NSHighResolutionCapable</key>\n  <true/>\n");
    // Until the voice engine ships inside the app, it runs from this checkout.
    entries.push_str("  <key>LSEnvironment</key>\n  <dict>\n");
    entries.push_str(&entry("CUEFRAME_FFMPEG_DIR", &ffmpeg.to_string_lossy()));
    entries.push_str(&entry("CUEFRAME_VOICEBOX", &voicebox.to_string_lossy()));
    entries.push_str(&entry("PYTHONDONTWRITEBYTECODE", "1"));
    entries.push_str("  </dict>\n");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n{entries}</dict>\n</plist>\n"
    )
}

/// Runs the new app just far enough to say which build it is.
fn names_itself(app: &Path, build: &Build) -> Result<()> {
    let mut about = Command::new(app.join("Contents/MacOS/cueframe-studio"));
    about.arg("--about");
    let said: serde_json::Value = serde_json::from_str(&output(about)?)?;
    ensure!(
        said["built"].as_u64() == build.built.parse().ok(),
        "the new app does not start as build {}",
        build.number
    );
    Ok(())
}

/// Puts `new` at `place`. If that fails the old app goes back.
fn swap(new: &Path, place: &Path, previous: &Path) -> Result<()> {
    let replacing = place.exists();
    if replacing {
        std::fs::rename(place, previous).context("moving the old app aside")?;
    }
    if let Err(error) = std::fs::rename(new, place) {
        if replacing {
            std::fs::rename(previous, place).context("putting the old app back")?;
        }
        return Err(error).context("moving the new app into place");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_swap_keeps_the_old_app_and_others_are_never_replaced() {
        let dir = std::env::temp_dir().join(format!("cueframe install {}", std::process::id()));
        let place = dir.join(APP);
        let contents = place.join("Contents");
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(contents.join("Info.plist"), "com.someone.else").unwrap();
        assert!(ours(&place).is_err());
        std::fs::write(contents.join("Info.plist"), IDENTIFIER).unwrap();
        ours(&place).unwrap();

        let previous = dir.join("previous.app");
        assert!(swap(&dir.join("absent.app"), &place, &previous).is_err());
        ours(&place).unwrap();
        assert!(place.exists() && !previous.exists());

        let new = dir.join("new.app");
        std::fs::create_dir_all(&new).unwrap();
        swap(&new, &place, &previous).unwrap();
        assert!(!place.join("Contents").exists() && previous.join("Contents").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_app_names_its_build_and_paths_with_odd_characters_stay_readable() {
        let build = Build {
            number: "812".into(),
            revision: "abc123456".into(),
            built: "1766000000".into(),
        };
        let made = plist(
            &build,
            &schema().unwrap(),
            Path::new("/a & b/bin"),
            Path::new("/v"),
        );
        assert!(made.contains("<key>CFBundleVersion</key>\n  <string>812</string>"));
        assert!(made.contains("/a &amp; b/bin"));
        schema().unwrap().parse::<u32>().unwrap();
    }
}
