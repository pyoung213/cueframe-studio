//! The headless voice engine's Python environment.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::{build_cli, command, phase, run, voicebox};

/// Voicebox's dependencies set the ceiling (see requires-python in `voicebox/backend/pyproject.toml`).
const PYTHON: &str = "3.12";
/// Installed without their own dependencies; their pins conflict with the rest of the stack.
const MLX_NO_DEPS: [&str; 3] = ["mlx-lm==0.31.1", "mlx-audio==0.4.1", "parakeet-mlx==0.8.1"];
const QWEN_TTS: &str = "git+https://github.com/QwenLM/Qwen3-TTS.git";
const DEV_TOOLS: [&str; 3] = ["pytest", "pytest-asyncio", "openai"];

pub fn all() -> Result<()> {
    if !installed("uv") {
        bail!("uv is missing: run scripts/bootstrap.sh, which installs it with mise");
    }
    phase("voice engine environment", python)?;
    phase("cueframe tool", build_cli)?;
    println!("Ready. Run 'cargo x app' to open Cueframe Studio.");
    Ok(())
}

fn installed(program: &str) -> bool {
    std::process::Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
}

fn venv() -> PathBuf {
    voicebox().join("backend").join("venv")
}

pub fn venv_python() -> PathBuf {
    if cfg!(windows) {
        venv().join("Scripts").join("python.exe")
    } else {
        venv().join("bin").join("python")
    }
}

pub fn require_venv() -> Result<()> {
    if !venv_python().is_file() {
        bail!("the voice engine's Python environment is missing: run cargo x setup");
    }
    Ok(())
}

fn on_python(python: &Path, version: &str) -> bool {
    let check = format!(
        "import sys; sys.exit(sys.version_info[:2] != tuple(map(int, '{version}'.split('.'))))"
    );
    std::process::Command::new(python)
        .args(["-c", &check])
        .status()
        .is_ok_and(|status| status.success())
}

fn python() -> Result<()> {
    let venv = venv();
    if venv.exists() && !on_python(&venv_python(), PYTHON) {
        println!("    the environment is not Python {PYTHON}; recreating it");
        std::fs::remove_dir_all(&venv)?;
    }
    if !venv.exists() {
        run(command(
            "uv",
            &[
                "venv",
                "--seed",
                "--python",
                PYTHON,
                &venv.to_string_lossy(),
            ],
        ))?;
    }
    let python = venv_python();
    let python = python.to_string_lossy();
    let pip = |args: &[&str]| {
        let mut install = command(
            "uv",
            &[&["pip", "install", "--python", &python], args].concat(),
        );
        install.current_dir(voicebox().join("backend"));
        run(install)
    };
    if let Some(index) = linux_torch_index() {
        pip(&["torch>=2.10.0", "torchaudio>=2.10.0", "--index-url", &index])?;
    }
    pip(&["-r", "requirements.txt"])?;
    pip(&["--no-deps", "-r", "requirements-nodeps.txt"])?;
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        pip(&["-r", "requirements-mlx.txt"])?;
        pip(&[&["--no-deps"], &MLX_NO_DEPS[..]].concat())?;
    }
    pip(&[QWEN_TTS])?;
    pip(&DEV_TOOLS)
}

/// The `PyTorch` wheel index for a Linux machine with an NVIDIA or AMD GPU; elsewhere the default wheels.
fn linux_torch_index() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    if Path::new("/proc/driver/nvidia/version").exists() || Path::new("/sys/module/nvidia").exists()
    {
        println!("    NVIDIA GPU: installing CUDA PyTorch");
        return Some("https://download.pytorch.org/whl/cu128".to_owned());
    }
    if Path::new("/dev/kfd").exists() {
        let rocm = std::env::var("VOICEBOX_ROCM_VERSION").unwrap_or_else(|_| "7.2".to_owned());
        println!("    AMD GPU: installing ROCm {rocm} PyTorch");
        return Some(format!("https://download.pytorch.org/whl/rocm{rocm}"));
    }
    None
}
