//! `cargo x check`: fast enough to run before every push.

use anyhow::Result;
use clap::Args;

use crate::{command, licenses, phase, run, voicebox};

/// Our crates. `dsp` is vendored from audio-platform with a slow parity suite; `--all` runs it.
const CUEFRAME_CRATES: [&str; 7] = [
    "cueframe-core",
    "cueframe-mobile",
    "cueframe-stt",
    "cueframe-audio",
    "cueframe-cli",
    "cueframe-studio",
    "xtask",
];
/// Prefix of the voice engine tests that cover Cueframe's own endpoints.
const CUEFRAME_PYTHON_TESTS: &str = "test_cueframe_";

#[derive(Args)]
pub struct CheckArgs {
    #[arg(long, help = "Also run the vendored dsp crate's parity tests")]
    all: bool,
}

pub fn check(args: &CheckArgs) -> Result<()> {
    phase("format", || {
        run(command("cargo", &["fmt", "--all", "--check"]))
    })?;
    phase("clippy", || {
        run(command(
            "cargo",
            &[
                "clippy",
                "--workspace",
                "--all-targets",
                "--quiet",
                "--",
                "-D",
                "warnings",
            ],
        ))
    })?;
    phase("licences", licenses::licenses)?;
    phase("tests", || {
        let mut test = command("cargo", &["test", "--quiet"]);
        if args.all {
            test.arg("--workspace");
        } else {
            for name in CUEFRAME_CRATES {
                test.args(["--package", name]);
            }
        }
        run(test)
    })
}

pub fn cueframe_python_tests() -> Result<Vec<String>> {
    let mut tests: Vec<String> = std::fs::read_dir(voicebox().join("backend").join("tests"))?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.starts_with(CUEFRAME_PYTHON_TESTS)
                && std::path::Path::new(name)
                    .extension()
                    .is_some_and(|ext| ext == "py")
        })
        .map(|name| format!("backend/tests/{name}"))
        .collect();
    tests.sort();
    Ok(tests)
}
