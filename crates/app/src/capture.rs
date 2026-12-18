//! Window capture. On macOS a small `ScreenCaptureKit` helper, `cueframe-capture`
//! (`crates/app/capture/macos.swift`, built by `build.rs`), records one window to a .mov as a
//! separate process, like ffmpeg; Studio picks the window, counts down, stops it and imports the
//! file. Linux uses a private portal session in a separate Studio process.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

use serde::Deserialize;
#[cfg(target_os = "linux")]
pub mod linux;

/// A window that can be recorded.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Window {
    pub id: u32,
    #[serde(default)]
    pub process: Option<u32>,
    pub app: String,
    #[serde(default)]
    pub title: String,
    pub width: u32,
    pub height: u32,
}

impl Window {
    pub fn label(&self) -> String {
        if self.title.is_empty() {
            format!("{} · {}×{}", self.app, self.width, self.height)
        } else {
            format!(
                "{} — {} · {}×{}",
                self.app, self.title, self.width, self.height
            )
        }
    }
}

/// What the helper reports, one JSON object a line.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "event", rename_all = "lowercase")]
enum Event {
    Started,
    Finished {
        seconds: f64,
        reason: Option<String>,
    },
    Failed {
        reason: String,
    },
}

/// A finished recording: the file, its length and, when it stopped early, why.
#[derive(Clone, Debug, PartialEq)]
pub struct Recorded {
    pub file: PathBuf,
    pub seconds: f64,
    pub early: Option<String>,
    /// Cursor and click events the helper wrote beside the recording.
    pub events: Option<PathBuf>,
}

/// The events file the helper writes beside `file`.
fn events_beside(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".events.json");
    PathBuf::from(name)
}

/// Recordings shorter than this are not imported.
const SHORTEST_S: f64 = 0.5;

/// The helper beside Studio's executable (a packaged app), else the one `build.rs` built.
fn helper() -> Result<PathBuf, String> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.parent()
                .map(|dir| dir.join(format!("cueframe-capture{}", std::env::consts::EXE_SUFFIX)))
        })
        .filter(|path| path.is_file());
    beside
        .or_else(|| option_env!("CUEFRAME_CAPTURE_HELPER").map(PathBuf::from))
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            if cfg!(target_os = "macos") {
                "The window capture helper is missing; rebuild Studio with Xcode's command line tools installed.".to_owned()
            } else if cfg!(windows) {
                "Rebuild Studio from a Visual Studio developer prompt with C++ and the Windows SDK installed.".to_owned()
            } else {
                "Window capture is not available on this system yet.".to_owned()
            }
        })
}

/// The reason in a helper's `failed` line, or `fallback`.
fn failure(stdout: &str, fallback: &str) -> String {
    stdout
        .lines()
        .find_map(|line| match serde_json::from_str(line) {
            Ok(Event::Failed { reason }) => Some(reason),
            _ => None,
        })
        .unwrap_or_else(|| fallback.to_owned())
}

/// Windows that can be recorded, Studio's own left out. Asks for Screen Recording permission
/// the first time.
pub fn windows() -> Result<Vec<Window>, String> {
    let output = Command::new(helper()?)
        .args(["windows", "--exclude-pid", &std::process::id().to_string()])
        .output()
        .map_err(|e| format!("Could not run the capture helper: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        return Err(failure(&stdout, "Could not list windows."));
    }
    serde_json::from_str(&stdout).map_err(|e| format!("The capture helper answered oddly: {e}"))
}

/// A recording in progress.
pub struct Recording {
    child: Child,
    stdin: Option<ChildStdin>,
    file: PathBuf,
}

impl std::fmt::Debug for Recording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Recording({})", self.file.display())
    }
}

/// Starts recording `window` to `file`.
pub fn start(window: Option<&Window>, file: &Path) -> Result<Recording, String> {
    let mut command = if let Some(selected) = window {
        let mut command = Command::new(helper()?);
        command.args(["record", &selected.id.to_string()]);
        if cfg!(windows) {
            command.arg(
                selected
                    .process
                    .ok_or("Refresh the window list.")?
                    .to_string(),
            );
        }
        command
    } else if cfg!(target_os = "linux") {
        let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        command.arg("--portal-record");
        command
    } else {
        return Err("Choose a window first.".into());
    };
    let mut child = command
        .arg(file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not run the capture helper: {e}"))?;
    let stdin = child.stdin.take();
    Ok(Recording {
        child,
        stdin,
        file: file.to_path_buf(),
    })
}

impl Recording {
    /// Takes the handle that stops it; dropping or writing "stop" to it ends the recording.
    pub fn stopper(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    /// Waits for the helper to finish and says what was recorded. A recording that failed or
    /// holds almost nothing is removed and reported as an error.
    pub fn wait(mut self) -> Result<Recorded, String> {
        let mut lines = String::new();
        if let Some(stdout) = self.child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                lines.push_str(&line);
                lines.push('\n');
            }
        }
        let _ = self.child.wait();
        let result = outcome(&lines, &self.file);
        if result.is_err() {
            let _ = std::fs::remove_file(&self.file);
            let _ = std::fs::remove_file(events_beside(&self.file));
        }
        result
    }
}

/// Ends a recording through its stopper.
pub fn stop(mut stopper: ChildStdin) {
    let _ = stopper.write_all(b"stop\n");
}

/// What the helper's lines say happened to `file`.
fn outcome(lines: &str, file: &Path) -> Result<Recorded, String> {
    let mut started = false;
    for line in lines.lines() {
        match serde_json::from_str::<Event>(line) {
            Ok(Event::Started) => started = true,
            Ok(Event::Failed { reason }) => return Err(reason),
            Ok(Event::Finished { seconds, reason }) => {
                if !started || seconds < SHORTEST_S || !file.is_file() {
                    return Err(reason.map_or_else(
                        || "Nothing was recorded.".to_owned(),
                        |why| format!("{why} Nothing was recorded."),
                    ));
                }
                let events = Some(events_beside(file)).filter(|e| e.is_file());
                return Ok(Recorded {
                    file: file.to_path_buf(),
                    seconds,
                    early: reason,
                    events,
                });
            }
            Err(_) => {}
        }
    }
    Err("The capture helper stopped without finishing the recording.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_finished_recording_with_a_file_counts() {
        let dir = std::env::temp_dir().join(format!("cueframe-capture-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("window.mov");
        std::fs::write(&file, b"mov").unwrap();
        let started = "{\"event\":\"started\"}\n";

        let done = outcome(
            &format!("{started}{{\"event\":\"finished\",\"seconds\":4.2}}\n"),
            &file,
        );
        assert_eq!(done.unwrap().early, None);
        let closed = outcome(
            &format!(
                "{started}{{\"event\":\"finished\",\"reason\":\"The window closed.\",\"seconds\":2.9}}\n"
            ),
            &file,
        );
        assert_eq!(closed.unwrap().early.as_deref(), Some("The window closed."));

        // Denied permission, a crash, a recording that never started or is too short, or a
        // missing file: never a success.
        let denied = outcome(
            "{\"event\":\"failed\",\"reason\":\"Screen Recording is off.\"}\n",
            &file,
        );
        assert_eq!(denied.unwrap_err(), "Screen Recording is off.");
        assert!(outcome(started, &file).is_err());
        assert!(outcome("{\"event\":\"finished\",\"seconds\":3.0}\n", &file).is_err());
        assert!(
            outcome(
                &format!("{started}{{\"event\":\"finished\",\"seconds\":0.1}}\n"),
                &file
            )
            .is_err()
        );
        let gone = dir.join("missing.mov");
        assert!(
            outcome(
                &format!("{started}{{\"event\":\"finished\",\"seconds\":3.0}}\n"),
                &gone
            )
            .is_err()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Needs macOS, Screen Recording permission and a window to record; run by hand:
    /// `cargo test -p cueframe-studio capture -- --ignored`.
    #[test]
    #[ignore = "records the screen"]
    #[cfg(target_os = "macos")]
    fn lists_windows_and_records_one() {
        // CUEFRAME_CAPTURE_TEST_WINDOW picks the window; otherwise the first listed.
        let windows = windows().unwrap();
        let wanted = std::env::var("CUEFRAME_CAPTURE_TEST_WINDOW")
            .ok()
            .and_then(|id| id.parse::<u32>().ok());
        let window = windows
            .iter()
            .find(|w| wanted.is_none_or(|id| w.id == id))
            .expect("a window to record");
        let file =
            std::env::temp_dir().join(format!("cueframe-capture-{}.mov", uuid::Uuid::new_v4()));
        let mut recording = start(Some(window), &file).unwrap();
        let stopper = recording.stopper().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        stop(stopper);
        let recorded = recording.wait().unwrap();
        assert!(recorded.seconds > 1.0);
        let events = std::fs::read(recorded.events.as_ref().expect("events beside it")).unwrap();
        let events = cueframe_core::capture::CaptureEvents::from_json(&events).unwrap();
        assert_eq!(events.unavailable, ["keys"]);
        std::fs::remove_file(recorded.events.unwrap()).unwrap();
        let info = crate::video::probe(&recorded.file).unwrap();
        assert!(info.duration_us > 1_000_000);
        std::fs::remove_file(recorded.file).unwrap();
    }
}
