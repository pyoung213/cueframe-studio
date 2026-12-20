use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

mod check;
mod install;
mod licenses;
mod setup;
mod stt;

#[derive(Parser)]
#[command(name = "cargo x", about = "Everything you run day to day")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    #[command(about = "Run Cueframe Studio; it starts the voice engine itself")]
    App,
    #[command(
        about = "Build the Mac app and put it in your Applications folder, the one copy to open"
    )]
    Install {
        #[arg(long, help = "Another folder to put it in")]
        to: Option<PathBuf>,
    },
    #[command(about = "Create the voice engine's Python environment and build the cueframe tool")]
    Setup,
    #[command(
        about = "Run the headless voice engine on http://localhost:17493, reloading on changes"
    )]
    Voice,
    #[command(
        about = "Rust format check, clippy, and the Cueframe crates' tests; --all adds the dsp parity suite"
    )]
    Check(check::CheckArgs),
    #[command(
        about = "Draw the editor without a window and compare it with the saved pictures (macOS)"
    )]
    Screens {
        #[arg(
            long,
            help = "Save what is drawn now as the pictures to compare with, after reviewing it"
        )]
        accept: bool,
    },
    #[command(about = "Every Rust test and the voice engine's Cueframe tests")]
    Test,
    #[command(
        about = "List the licences of every crate in the shipped binaries; fail on a release blocker"
    )]
    Licenses,
    #[command(
        about = "Transcribe the reference speech on-device and check words and timing (macOS; downloads whisper-base)"
    )]
    SttCheck {
        #[arg(
            long,
            help = "A Whisper model folder instead of downloading whisper-base"
        )]
        model: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    match Cli::parse().task {
        Task::App => {
            setup::require_venv()?;
            build_cli()?;
            run(command(
                "cargo",
                &["run", "--quiet", "--package", "cueframe-studio"],
            ))
        }
        Task::Install { to } => install::install(to),
        Task::Setup => setup::all(),
        Task::Voice => {
            setup::require_venv()?;
            build_cli()?;
            let mut uvicorn = Command::new(setup::venv_python());
            uvicorn
                .args([
                    "-m",
                    "uvicorn",
                    "backend.main:app",
                    "--reload",
                    "--port",
                    "17493",
                ])
                .current_dir(voicebox());
            run(uvicorn)
        }
        Task::Check(args) => check::check(&args),
        Task::Screens { accept } => screens(accept),
        Task::Test => test(),
        Task::Licenses => licenses::licenses(),
        Task::SttCheck { model } => stt::check(model),
    }
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace")
        .to_path_buf()
}

pub fn voicebox() -> PathBuf {
    root().join("voicebox")
}

pub fn command(program: &str, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.args(args).current_dir(root());
    command
}

pub fn run(mut command: Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("starting {command:?}"))?;
    if !status.success() {
        bail!("{command:?} failed with {status}");
    }
    Ok(())
}

pub fn phase(label: &str, step: impl FnOnce() -> Result<()>) -> Result<()> {
    println!("==> {label}");
    let started = Instant::now();
    let result = step();
    let verdict = if result.is_ok() { "done" } else { "failed" };
    println!(
        "    {label} {verdict} in {:.1}s",
        started.elapsed().as_secs_f64()
    );
    result
}

/// The `cueframe` tool the voice engine calls for performance rules and rendering.
pub fn build_cli() -> Result<()> {
    run(command(
        "cargo",
        &["build", "--quiet", "--package", "cueframe-cli"],
    ))
}

fn screens(accept: bool) -> Result<()> {
    let mut draw = command(
        "cargo",
        &[
            "test",
            "--quiet",
            "--package",
            "cueframe-studio",
            "desktop_screens",
            "--",
            "--ignored",
            "--nocapture",
        ],
    );
    if accept {
        draw.env("CUEFRAME_SCREENS", "accept");
    }
    run(draw)
}

fn test() -> Result<()> {
    phase("rust tests", || {
        run(command("cargo", &["test", "--workspace", "--quiet"]))
    })?;
    setup::require_venv()?;
    build_cli()?;
    phase("voice engine tests", || {
        let mut pytest = Command::new(setup::venv_python());
        pytest
            .args(["-m", "pytest", "-q", "--disable-warnings"])
            .args(check::cueframe_python_tests()?)
            .current_dir(voicebox());
        run(pytest)
    })
}
