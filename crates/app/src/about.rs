//! Which copy of Studio is running, whether another has been installed over it, and moving to
//! that one without losing work. `cargo x install` compiles the build in and writes the same
//! facts in the app's Info.plist; a build without them is a development build.

use crate::{EngineState, Message, SpeechModel, Studio, style};
use cueframe_core::SCHEMA_VERSION;
use iced::widget::{button, column, row, text};
use iced::{Alignment, Element, Length, Task};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    version: String,
    number: u32,
    revision: String,
    /// Seconds since 1970. Two builds of one commit differ only here.
    built: u64,
    /// The newest project format it reads.
    format: u32,
}

#[derive(Clone, Debug)]
pub enum Action {
    /// Looks at the copy on disk again.
    Look,
    Copy,
    Relaunch,
    Checked(Result<(), String>),
    Later,
}

/// How the copy on disk compares with the one running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installed {
    Ready(Build),
    /// Not one to move to, and what to do.
    Unusable(String),
}

#[derive(Default)]
pub struct About {
    installed: Option<Installed>,
    /// Put off until something else is installed.
    later: Option<Installed>,
    checking: bool,
}

/// The build compiled into this program, if it was made to be installed.
fn running() -> Option<Build> {
    Some(Build {
        version: env!("CARGO_PKG_VERSION").into(),
        number: option_env!("CUEFRAME_BUILD")?.parse().ok()?,
        revision: option_env!("CUEFRAME_REVISION")?.into(),
        built: option_env!("CUEFRAME_BUILT")?.parse().ok()?,
        format: SCHEMA_VERSION,
    })
}

/// What `--about` prints: enough for an installer to see that this copy starts.
pub fn describe() -> String {
    let build = running();
    let of = |f: fn(&Build) -> u64| build.as_ref().map(f);
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "build": of(|b| b.number.into()),
        "revision": build.as_ref().map(|b| &b.revision),
        "built": of(|b| b.built),
        "project_format": SCHEMA_VERSION,
    })
    .to_string()
}

/// The app bundle a program is inside.
fn bundle(program: &Path) -> Option<PathBuf> {
    let bundle = program.parent()?.parent()?.parent()?;
    let inside = program.parent()?.ends_with("Contents/MacOS");
    (inside && bundle.extension().is_some_and(|e| e == "app")).then(|| bundle.to_path_buf())
}

const INSTALL: &str = "Keep using this one and run cargo x install again.";

fn on_disk(bundle: &Path) -> Result<Build, String> {
    let info = std::fs::read_to_string(bundle.join("Contents/Info.plist"))
        .map_err(|_| format!("This copy of Studio was moved or deleted. {INSTALL}"))?;
    let value = |key: &str| {
        let (_, rest) = info.split_once(&format!("<key>{key}</key>"))?;
        let (_, rest) = rest.split_once("<string>")?;
        Some(rest.split_once("</string>")?.0.to_owned())
    };
    let program = bundle.join("Contents/MacOS/cueframe-studio");
    let read = || {
        Some(Build {
            version: value("CFBundleShortVersionString")?,
            number: value("CFBundleVersion")?.parse().ok()?,
            revision: value("CueframeRevision")?,
            built: value("CueframeBuilt")?.parse().ok()?,
            format: value("CueframeProjectFormat")?.parse().ok()?,
        })
    };
    read()
        .filter(|_| program.is_file())
        .ok_or_else(|| format!("The installed copy of Studio is not complete. {INSTALL}"))
}

/// Nothing when the copy on disk is the one running.
fn compare(running: &Build, disk: Result<Build, String>) -> Option<Installed> {
    match disk {
        Ok(build) if build == *running => None,
        Ok(build) if build.format < running.format => Some(Installed::Unusable(format!(
            "The installed copy, build {}, is too old to open your projects. {INSTALL}",
            build.number
        ))),
        Ok(build) => Some(Installed::Ready(build)),
        Err(problem) => Some(Installed::Unusable(problem)),
    }
}

/// Runs the installed copy just far enough to name itself.
fn starts(bundle: &Path, build: &Build) -> Result<(), String> {
    let refused = || format!("The installed copy of Studio does not start. {INSTALL}");
    let mut child = Command::new(bundle.join("Contents/MacOS/cueframe-studio"))
        .arg("--about")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| refused())?;
    for _ in 0..100 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let output = child.wait_with_output().map_err(|_| refused())?;
    let said: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|_| refused())?;
    (said["built"] == build.built)
        .then_some(())
        .ok_or_else(refused)
}

/// Opens the app once this process has ended, so two copies never share a project or the voice
/// engine. Gives up after a minute.
fn open_after(opener: &str, bundle: &Path, process: u32) -> std::io::Result<()> {
    const WAIT: &str = "n=0; while kill -0 \"$1\" 2>/dev/null; do n=$((n+1)); [ $n -gt 300 ] && exit 1; sleep 0.2; done; exec \"$2\" \"$3\"";
    Command::new("/bin/sh")
        .args(["-c", WAIT, "cueframe", &process.to_string(), opener])
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}

fn here() -> Option<PathBuf> {
    bundle(&std::env::current_exe().ok()?)
}

impl Studio {
    pub fn about_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Look => {
                self.about.installed = running()
                    .zip(here())
                    .and_then(|(running, bundle)| compare(&running, on_disk(&bundle)));
            }
            Action::Copy => {
                self.notice = Some("Diagnostics copied.".into());
                return iced::clipboard::write(self.diagnostics());
            }
            Action::Later => self.about.later = self.about.installed.clone(),
            Action::Relaunch => {
                let (Some(Installed::Ready(build)), Some(bundle)) =
                    (self.about.installed.clone(), here())
                else {
                    return Task::none();
                };
                self.about.checking = true;
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || starts(&bundle, &build))
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    |checked| Message::About(Action::Checked(checked)),
                );
            }
            Action::Checked(Ok(())) => {
                self.about.checking = false;
                // Asks first about a take or a change that isn't saved.
                return self.update(Message::Relaunch);
            }
            Action::Checked(Err(problem)) => {
                self.about.checking = false;
                self.about.installed = Some(Installed::Unusable(problem));
            }
        }
        Task::none()
    }

    /// Hands over to the installed copy and quits. Stays open if that can't be arranged.
    pub fn relaunch(&mut self) -> Task<Message> {
        let arranged = here()
            .ok_or_else(|| "This copy of Studio was moved or deleted.".to_owned())
            .and_then(|bundle| {
                open_after("/usr/bin/open", &bundle, std::process::id())
                    .map_err(|e| format!("Could not relaunch: {e}"))
            });
        match arranged {
            Ok(()) => self.handle(Message::Close),
            Err(problem) => {
                self.notice = Some(problem);
                Task::none()
            }
        }
    }

    /// What a bug report needs and nothing private: no paths, names, words or file names.
    fn diagnostics(&self) -> String {
        let build = running().map_or_else(
            || "development build".into(),
            |b| format!("build {} ({})", b.number, b.revision),
        );
        let project = self.session.project();
        let clips: usize = project.tracks.iter().map(|t| t.clips.len()).sum();
        let engine = match &self.engine {
            EngineState::Starting => "starting",
            EngineState::Ready => "ready",
            EngineState::Failed(_) => "failed",
        };
        let speech = match &self.speech {
            SpeechModel::Installed => "installed",
            SpeechModel::Installing => "installing",
            SpeechModel::Missing => "not installed",
            SpeechModel::Failed(_) => "failed",
        };
        let installed = match &self.about.installed {
            None => "same as running".to_owned(),
            Some(Installed::Ready(b)) => format!("build {} ({})", b.number, b.revision),
            Some(Installed::Unusable(_)) => "not usable".into(),
        };
        format!(
            "Cueframe Studio {} · {build}\n{} {}\nOn disk: {installed}\nProject format {SCHEMA_VERSION} · {} tracks · {clips} clips · {} media files · {} missing\nSaved: {}\nVoice engine {engine} · speech recognition {speech}\nWork: {}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            project.tracks.len(),
            project.assets.len(),
            self.missing.needs.len(),
            if self.session.saved().is_ok() {
                "yes"
            } else {
                "no"
            },
            self.activity_counts(),
        )
    }

    pub fn about_view(&self) -> Element<'_, Message> {
        let build = running();
        let kind = match &build {
            Some(_) if here().is_some() => "Installed app",
            _ => "Development build",
        };
        let place = here().or_else(|| std::env::current_exe().ok());
        let mut facts = vec![
            ("Version", env!("CARGO_PKG_VERSION").to_owned()),
            ("Copy", kind.into()),
        ];
        if let Some(build) = &build {
            let when = UNIX_EPOCH + Duration::from_secs(build.built);
            facts.push((
                "Build",
                format!("{}, made {}", build.number, style::ago(when)),
            ));
            facts.push(("Revision", build.revision.clone()));
        }
        // Differs on every machine, so pictures leave it out.
        if !cfg!(test) {
            facts.extend(place.map(|place| ("Running from", place.display().to_string())));
        }
        let facts = facts
            .into_iter()
            .fold(column![].spacing(8), |list, (name, value)| {
                list.push(
                    row![
                        text(name).size(13).color(style::MUTED).width(120),
                        text(value).size(13).width(Length::Fill)
                    ]
                    .spacing(8),
                )
            });
        column![style::heading("Cueframe Studio"), facts]
            .extend(self.installed_row(false))
            .push(
                row![
                    button(text("Copy diagnostics").size(13))
                        .style(style::ghost)
                        .on_press(Message::About(Action::Copy)),
                    button(text("Check the installed copy").size(13))
                        .style(style::ghost)
                        .on_press(Message::About(Action::Look)),
                ]
                .spacing(8),
            )
            .push(style::label(
                "Diagnostics leave out your files, folders, names and words.",
            ))
            .spacing(16)
            .into()
    }

    /// Shown under the top bar until answered.
    pub fn update_view(&self) -> Option<Element<'_, Message>> {
        // About says it already.
        let about = self.page == crate::Page::Settings(crate::Section::About);
        (!about && self.about.installed != self.about.later)
            .then(|| self.installed_row(true))
            .flatten()
    }

    fn installed_row(&self, later: bool) -> Option<Element<'_, Message>> {
        let installed = self.about.installed.as_ref()?;
        let small = |name, look: fn(&iced::Theme, button::Status) -> button::Style, action| {
            button(text(name).size(12))
                .style(look)
                .on_press_maybe((!self.about.checking).then_some(Message::About(action)))
        };
        let (said, relaunch) = match installed {
            Installed::Ready(build) => (
                format!(
                    "Build {} is installed. This window is still running {}.",
                    build.number,
                    running().map_or("an earlier one".into(), |b| format!("build {}", b.number))
                ),
                Some(small("Relaunch", style::primary, Action::Relaunch).into()),
            ),
            Installed::Unusable(problem) => (problem.clone(), None),
        };
        let later = later.then(|| small("Later", style::ghost, Action::Later).into());
        Some(
            row![text(said).size(12).width(Length::Fill)]
                .extend(relaunch)
                .extend(later)
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
        )
    }

    /// A newer build on disk, for drawing.
    #[cfg(test)]
    pub fn pretend_installed(&mut self) {
        self.about.installed = Some(Installed::Ready(Build {
            version: "0.1.0".into(),
            number: 812,
            revision: "abc123456".into(),
            built: 0,
            format: SCHEMA_VERSION,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::{Desk, finished_cut};

    fn build(number: u32, format: u32) -> Build {
        Build {
            version: "0.1.0".into(),
            number,
            revision: "abc".into(),
            built: u64::from(number),
            format,
        }
    }

    /// An installed app, in a folder with a space, whose program is a script.
    fn install(dir: &Path, build: &Build, program: Option<&str>) -> PathBuf {
        let bundle = dir.join("Cueframe Studio.app");
        let programs = bundle.join("Contents/MacOS");
        let _ = std::fs::remove_dir_all(&bundle);
        std::fs::create_dir_all(&programs).unwrap();
        let mut info = String::new();
        for (key, value) in [
            ("CFBundleShortVersionString", build.version.clone()),
            ("CFBundleVersion", build.number.to_string()),
            ("CueframeRevision", build.revision.clone()),
            ("CueframeBuilt", build.built.to_string()),
            ("CueframeProjectFormat", build.format.to_string()),
        ] {
            use std::fmt::Write;
            let _ = write!(info, "<key>{key}</key>\n  <string>{value}</string>\n");
        }
        std::fs::write(bundle.join("Contents/Info.plist"), info).unwrap();
        if let Some(program) = program {
            let file = programs.join("cueframe-studio");
            std::fs::write(&file, program).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let run = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&file, run).unwrap();
            }
        }
        bundle
    }

    fn folder() -> PathBuf {
        let name = format!("cueframe about {}", uuid::Uuid::new_v4());
        std::env::temp_dir().join(name)
    }

    #[test]
    fn a_running_copy_knows_what_was_installed_over_it() {
        let dir = folder();
        let running = build(790, 31);
        let said = "#!/bin/sh\necho '{\"built\": 790}'";
        let bundle = install(&dir, &running, Some(said));
        let program = bundle.join("Contents/MacOS/cueframe-studio");
        assert_eq!(super::bundle(&program), Some(bundle.clone()));
        assert_eq!(super::bundle(Path::new("/repo/target/debug/studio")), None);
        assert_eq!(compare(&running, on_disk(&bundle)), None);

        install(&dir, &build(812, 32), Some(said));
        let newer = compare(&running, on_disk(&bundle));
        assert_eq!(newer, Some(Installed::Ready(build(812, 32))));
        #[cfg(unix)]
        {
            // It says it is another build than the one its Info.plist names.
            assert!(starts(&bundle, &build(812, 32)).is_err());
            assert_eq!(starts(&bundle, &running), Ok(()));
        }

        for broken in [
            install(&dir, &build(700, 30), Some(said)),
            install(&dir, &build(812, 32), None),
            dir.join("Gone.app"),
        ] {
            let found = compare(&running, on_disk(&broken));
            let Some(Installed::Unusable(problem)) = found else {
                panic!("{found:?}");
            };
            assert!(problem.ends_with(INSTALL), "{problem}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_installed_copy_opens_only_after_this_one_ends() {
        let dir = folder();
        let bundle = install(&dir, &build(812, 32), None);
        let opener = dir.join("opener");
        std::fs::write(&opener, "#!/bin/sh\ntouch \"$1/opened\"").unwrap();
        Command::new("chmod")
            .arg("+x")
            .arg(&opener)
            .status()
            .unwrap();
        let mut running = Command::new("sleep").arg("30").spawn().unwrap();
        open_after(opener.to_str().unwrap(), &bundle, running.id()).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        assert!(!bundle.join("opened").exists());
        running.kill().unwrap();
        running.wait().unwrap();
        for _ in 0..50 {
            if bundle.join("opened").exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("never opened");
    }

    #[test]
    fn diagnostics_hold_nothing_private_and_a_failed_save_holds_a_relaunch() {
        let mut desk = Desk::new(finished_cut(), iced::Size::new(1280.0, 800.0));
        let said = desk.studio.diagnostics();
        let project = desk.studio.session.project();
        let mut private = vec![project.title.clone(), "/".into(), "Ryan".into()];
        private.extend(project.assets.iter().map(|a| a.name.clone()));
        for private in private {
            assert!(!said.contains(&private), "{private}: {said}");
        }

        desk.studio.pretend_installed();
        desk.at("Relaunch");
        desk.studio.session.fail_saves(true);
        let track = desk.studio.session.project().tracks[2].id;
        desk.studio
            .command(cueframe_core::Command::Mute { track, muted: true });
        desk.apply(vec![Message::About(Action::Checked(Ok(())))]);
        desk.at("Quit without saving");
        desk.click("Stay");
        assert!(desk.find("Quit without saving").is_err());
        let refused = "The installed copy of Studio does not start.";
        let refused = Action::Checked(Err(refused.into()));
        desk.apply(vec![Message::About(refused)]);
        assert!(desk.find("Relaunch").is_err());
        desk.click("Later");
        assert!(desk.studio.update_view().is_none());
    }

    #[test]
    fn a_take_not_yet_placed_holds_quitting() {
        let mut desk = Desk::new(finished_cut(), iced::Size::new(1280.0, 800.0));
        let recording = std::sync::Arc::new(crate::record::Recording {
            samples: vec![0.2; 48_000],
            rate: 48_000,
        });
        desk.studio.take = Some(crate::take::Take::Review {
            cleaned: recording.clone(),
            raw: recording,
            cleanup: true,
            track: desk.studio.session.project().tracks[3].id,
            start_us: 0,
            note: None,
            problem: false,
        });
        desk.apply(vec![Message::Relaunch]);
        desk.at("Quit anyway");
        desk.click("Stay");
        assert!(desk.studio.take.is_some());
        // Placing or discarding it leaves nothing to ask about.
        desk.apply(vec![Message::Close]);
        desk.at("Quit anyway");
        desk.click("Discard");
        assert!(desk.find("Quit anyway").is_err());
    }
}
