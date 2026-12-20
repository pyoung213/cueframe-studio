//! Delivering a cut: the workspace that shows what will be made before it is, and the strip that
//! follows the file to its end. What is made comes from one [`Plan`].

use super::{
    Alignment, Element, Length, Media, Message, Project, Studio, Task, Uuid, activity, button,
    container, jobs, media, mixer, row, store, style, text, video,
};
use crate::activity::{Row, Status};
use crate::plan::{Captions, Choices, Format, Plan, Text};
use cueframe_core::issues::{Check, Finding, Severity};
use iced::widget::{column, progress_bar};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    Mix,
    Track(Uuid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    opened: u64,
    revision: u64,
    pub scope: Scope,
}

impl Scope {
    pub fn track(self) -> Option<Uuid> {
        match self {
            Self::Mix => None,
            Self::Track(id) => Some(id),
        }
    }

    pub fn validate(self, project: &Project) -> Result<(), String> {
        match self {
            Self::Track(id) => {
                let track = project
                    .track(id)
                    .map_err(|_| "The chosen track was removed. Choose another output.")?;
                if track.muted || track.clips.is_empty() || track.kind.media() != Media::Audio {
                    return Err(format!(
                        "{} is muted or has no audio. Choose another output.",
                        track.name
                    ));
                }
            }
            Self::Mix => {
                let mut lanes = project
                    .tracks
                    .iter()
                    .filter(|track| track.kind.media() == Media::Audio && !track.clips.is_empty())
                    .peekable();
                if lanes.peek().is_some() && lanes.all(|track| track.muted) {
                    return Err(
                        "All audio tracks are muted. Unmute a track before rendering audio.".into(),
                    );
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub enum Action {
    Close,
    Choose(Choices),
    Save,
    /// Where a delivery goes; `None` when the dialog was closed.
    Picked(Arc<Plan>, Option<PathBuf>),
    /// Answers whether files the dialog didn't ask about may be replaced.
    Replace(bool),
    AcceptFormat(bool),
    ProbeEncoder,
    Encoder(Result<(), String>, bool),
    Tick,
    Cancel,
    Finished(Result<(), (Trouble, String)>),
    Retry,
    Elsewhere,
    SoundOnly,
    Open,
    Reveal,
    Opened(Result<(), String>),
    Dismiss,
}

/// What stood in the way, and so what would help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    Encoder,
    Place,
    Full,
    Other,
}

#[derive(Debug)]
enum State {
    Running,
    Done,
    Canceled,
    Failed(Trouble, String),
}

struct Export {
    plan: Arc<Plan>,
    path: PathBuf,
    progress: Arc<jobs::Progress>,
    state: State,
}

#[derive(Default)]
pub struct Delivery {
    pub open: bool,
    /// Remembered while the project is open, so exporting again starts from the last choices.
    choices: Option<Choices>,
    folder: Option<PathBuf>,
    findings: Vec<Finding>,
    /// Whether video can be encoded here, once that is known.
    encoder: Option<Result<(), String>>,
    mp4: bool,
    alternative: Option<(Arc<Plan>, PathBuf)>,
    replacing: Option<(Arc<Plan>, PathBuf)>,
    /// Outlives a project switch: the file is still being made.
    export: Option<Export>,
}

impl Delivery {
    pub fn running(&self) -> bool {
        self.percent().is_some()
    }

    /// Whether a file is being made from this cut now.
    pub fn exports_from(&self, dir: &Path, cut: Uuid) -> bool {
        let export = self.export.as_ref().filter(|_| self.running());
        export.is_some_and(|export| export.plan.is_from(dir, cut))
    }

    /// The export for the list of work.
    pub fn activity(&self, dir: &Path, cut: Uuid) -> Option<Row> {
        let export = self.export.as_ref()?;
        let mut what = shown(&export.path);
        if !export.plan.is_from(dir, cut) {
            what = format!("{what} from {}", export.plan.title());
        }
        let send = Message::Delivery;
        Some(match &export.state {
            State::Running if export.progress.canceled() => {
                Row::new(Status::Running, what, "Canceling…")
            }
            State::Running => {
                let said = format!("Exporting, {}%", self.percent().unwrap_or_default());
                Row::new(Status::Running, what, said).offer("Cancel", send(Action::Cancel))
            }
            State::Done => {
                let mut row = Row::new(Status::Ready, what, "Exported");
                row.file = Some(export.path.clone());
                row
            }
            State::Canceled => Row::new(Status::Canceled, what, "Nothing was replaced")
                .offer("Retry", send(Action::Retry)),
            State::Failed(_, reason) => {
                Row::new(Status::Failed, what, reason).offer("Retry", send(Action::Retry))
            }
        })
    }

    pub fn percent(&self) -> Option<u32> {
        let export = self.export.as_ref()?;
        matches!(export.state, State::Running).then(|| (export.progress.fraction() * 100.0) as u32)
    }

    /// Everything looked over and found fine, for drawing.
    #[cfg(test)]
    pub fn pretend_ready(&mut self) {
        self.encoder = Some(Ok(()));
        self.mp4 = true;
        self.findings.retain(|f| f.check != Check::MissingMedia);
    }

    /// The export ended this way, for drawing.
    #[cfg(test)]
    pub fn pretend_ended(&mut self, trouble: Option<(Trouble, &str)>) {
        if let Some(export) = &mut self.export {
            export.state = trouble.map_or(State::Done, |(trouble, reason)| {
                State::Failed(trouble, reason.to_owned())
            });
        }
    }

    /// An export under way that nothing is making, for drawing.
    #[cfg(test)]
    pub fn pretend_running(&mut self, project: &Project) {
        let media = (&std::collections::HashMap::new(), &mixer::Audio::new());
        let plan = Plan::new(project, Path::new(""), media, Choices::usual(project), None);
        let progress = jobs::Progress::default();
        progress.set(0.42);
        self.export = Some(Export {
            path: PathBuf::from(plan.file_name()),
            plan: Arc::new(plan),
            progress: Arc::new(progress),
            state: State::Running,
        });
    }

    /// Forgets the closed project's choices, but not a file still being made from it.
    pub fn switch(&mut self) {
        *self = Self {
            encoder: self.encoder.take(),
            mp4: self.mp4,
            export: self.export.take(),
            ..Self::default()
        };
    }
}

/// What a person can do about a failure follows from why it happened.
fn trouble(plan: &Plan, reason: String) -> (Trouble, String) {
    let says = |words: &[&str]| words.iter().any(|word| reason.contains(word));
    if says(&["No space left", "os error 28)", "os error 112)"]) {
        let advice = "The disk is full. Free some space and try again, or choose another place.";
        return (Trouble::Full, advice.into());
    }
    if says(&[
        "Permission denied",
        "Read-only file system",
        "Access is denied",
        "No such file or directory",
        "Not a directory",
        "File exists",
    ]) {
        return (
            Trouble::Place,
            format!("Can't write there. Choose another place. ({reason})"),
        );
    }
    if plan.format() == Format::Video
        && let Err(missing) = video::can_export()
    {
        return (Trouble::Encoder, missing);
    }
    (Trouble::Other, reason)
}

fn probe_encoder() -> Task<Message> {
    Task::perform(
        async {
            tokio::task::spawn_blocking(|| (video::can_export(), video::mp4_available()))
                .await
                .unwrap_or_else(|error| (Err(error.to_string()), false))
        },
        |(webm, mp4)| Message::Delivery(Action::Encoder(webm, mp4)),
    )
}

fn ask_where(plan: Arc<Plan>, folder: PathBuf, name: String) -> Task<Message> {
    Task::perform(
        async move {
            let format = plan.format();
            let path = rfd::AsyncFileDialog::new()
                .set_title("Export")
                .add_filter(format.about(), &[format.extension()])
                .set_directory(folder)
                .set_file_name(name)
                .save_file()
                .await
                .map(|file| file.path().to_path_buf());
            (plan, path)
        },
        |(plan, path)| Message::Delivery(Action::Picked(plan, path)),
    )
}

/// Hands a file to the system: opened in its usual app, or shown in its folder.
pub fn hand_over(path: &Path, reveal: bool) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("{} is no longer there.", path.display()));
    }
    let mut command;
    if cfg!(target_os = "macos") {
        command = Command::new("open");
        if reveal {
            command.arg("-R");
        }
        command.arg(path);
        let opened = command.output().map_err(|e| e.to_string())?;
        return if opened.status.success() {
            Ok(())
        } else {
            Err(format!("No app here opens {}.", path.display()))
        };
    }
    if cfg!(windows) {
        command = Command::new("explorer");
        if reveal {
            command.arg("/select,");
        }
        command.arg(path);
    } else {
        command = Command::new("xdg-open");
        let folder = path.parent().filter(|_| reveal);
        command.arg(folder.unwrap_or(path));
    }
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

pub const REVEAL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in folder"
};

fn shown(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// The way from a missing file to mending it.
pub fn find_it() -> Element<'static, Message> {
    button(text("Find it").size(12))
        .style(style::ghost)
        .on_press(Message::Missing(crate::missing::Action::Find))
        .into()
}

/// A named set of choices.
fn group(
    name: &'static str,
    choices: impl IntoIterator<Item = (String, bool, Choices)>,
) -> Element<'static, Message> {
    let start = row![style::label(name)]
        .spacing(4)
        .align_y(Alignment::Center);
    let chips = choices.into_iter().fold(start, |row, (name, on, choice)| {
        row.push(
            button(text(name).size(12))
                .style(style::chip(on))
                .on_press(Message::Delivery(Action::Choose(choice))),
        )
    });
    chips.into()
}

fn small(
    name: &'static str,
    look: fn(&iced::Theme, button::Status) -> button::Style,
    action: Action,
) -> Element<'static, Message> {
    button(text(name).size(12))
        .style(look)
        .on_press(Message::Delivery(action))
        .into()
}

impl Studio {
    fn choices(&self) -> Choices {
        self.delivery.choices.unwrap_or_else(|| {
            let mut choices = Choices::usual(self.session.project());
            if self.delivery.mp4 && choices.format == Format::Video {
                choices.format = Format::Mp4;
            }
            choices
        })
    }

    pub fn delivery_request(&self) -> Request {
        Request {
            opened: self.session.opened(),
            revision: self.session.revision(),
            scope: if self.delivery.open {
                self.choices().scope
            } else {
                Scope::Mix
            },
        }
    }

    /// Opens the workspace, looking the edit over and finding out what can be encoded.
    pub fn open_delivery(&mut self) -> Task<Message> {
        self.delivery.open = true;
        self.check_delivery();
        if matches!(self.delivery.encoder, Some(Ok(())))
            && (self.delivery.mp4 || !cfg!(target_os = "macos"))
        {
            Task::none()
        } else {
            probe_encoder()
        }
    }

    pub fn check_delivery(&mut self) {
        if self.delivery.open {
            self.delivery.findings = store::check_edit(self.session.dir(), self.session.project());
        }
    }

    fn plan(&self) -> Plan {
        Plan::new(
            self.session.project(),
            self.session.dir(),
            (&self.videos, &self.audio),
            self.choices(),
            self.marked_range(),
        )
    }

    /// What the edit check found in the part being exported.
    fn findings_in(&self, plan: &Plan) -> impl Iterator<Item = &Finding> {
        let (from, to) = plan.range();
        let text = matches!(plan.format(), Format::Captions(_));
        self.delivery.findings.iter().filter(move |finding| {
            let inside = finding.start_us < to && finding.end_us.max(finding.start_us + 1) > from;
            inside && !(text && finding.check == Check::MissingMedia)
        })
    }

    /// Why the delivery can't start, if it can't.
    fn blocker(&self, plan: &Plan) -> Option<String> {
        if let Some(reason) = plan.blocker() {
            return Some(reason);
        }
        let errors = self
            .findings_in(plan)
            .filter(|finding| finding.severity == Severity::Error);
        match errors.count() {
            0 => {}
            1 => return Some("One problem below would stop this export.".into()),
            count => return Some(format!("{count} problems below would stop this export.")),
        }
        if let Some((asset, name)) = plan.unread() {
            return Some(if self.loading.contains(&asset) {
                format!("Still reading {name}. It will be ready in a moment.")
            } else {
                format!("{name} could not be read. Import it again or remove it.")
            });
        }
        if plan.format() == Format::Mp4 && !self.delivery.mp4 {
            return Some("MP4 needs working H.264 and AAC encoders. Choose WebM.".into());
        }
        if plan.format() == Format::Video
            && let Some(Err(missing)) = &self.delivery.encoder
        {
            return Some(missing.clone());
        }
        None
    }

    fn folder(&self) -> PathBuf {
        self.delivery
            .folder
            .clone()
            .unwrap_or_else(|| store::exports_dir(self.session.dir()))
    }

    pub fn delivery_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Close => {
                self.delivery.open = false;
                self.delivery.alternative = None;
                self.delivery.replacing = None;
                self.sound_check = None;
            }
            Action::Choose(choices) => {
                if choices.scope != self.choices().scope {
                    self.sound_check = None;
                }
                self.delivery.choices = Some(choices);
                self.delivery.alternative = None;
                self.delivery.replacing = None;
            }
            Action::Save => {
                self.check_delivery();
                let plan = self.plan();
                if self.delivery.running() || self.blocker(&plan).is_some() {
                    return Task::none();
                }
                let folder = self.folder();
                let _ = std::fs::create_dir_all(&folder);
                let name = plan.file_name();
                return ask_where(Arc::new(plan), folder, name);
            }
            Action::Picked(_, None) | Action::Tick | Action::Opened(Ok(())) => {}
            Action::Picked(plan, Some(path)) => return self.picked(plan, path),
            Action::AcceptFormat(yes) => {
                if let Some((plan, path)) = self.delivery.alternative.take().filter(|_| yes) {
                    return self.confirm_destination(plan, path, false);
                }
            }
            Action::Replace(yes) => {
                if let Some((plan, path)) = self.delivery.replacing.take().filter(|_| yes) {
                    return self.export(plan, path);
                }
            }
            Action::ProbeEncoder => return probe_encoder(),
            Action::Encoder(found, mp4) => {
                self.delivery.encoder = Some(found);
                self.delivery.mp4 = mp4;
                if !mp4 && self.choices().format == Format::Mp4 {
                    self.delivery.choices = Some(Choices {
                        format: Format::Video,
                        ..self.choices()
                    });
                }
            }
            Action::Opened(Err(problem)) => self.notice = Some(problem),
            Action::Dismiss => {
                if !self.delivery.running() {
                    self.delivery.export = None;
                }
            }
            Action::Cancel
            | Action::Finished(_)
            | Action::Retry
            | Action::Elsewhere
            | Action::SoundOnly
            | Action::Open
            | Action::Reveal => return self.export_action(action),
        }
        Task::none()
    }

    /// What is asked of the export in progress or just ended.
    fn export_action(&mut self, action: Action) -> Task<Message> {
        let Some(export) = &mut self.delivery.export else {
            return Task::none();
        };
        match action {
            Action::Cancel => export.progress.cancel(),
            Action::Finished(result) => {
                export.state = match result {
                    Ok(()) => State::Done,
                    Err(_) if export.progress.canceled() => State::Canceled,
                    Err((trouble, reason)) => State::Failed(trouble, reason),
                };
                let (dir, cut) = export.plan.home();
                activity::note(dir, cut, |left| left.export = None);
            }
            _ if matches!(export.state, State::Running) => {}
            Action::Retry => {
                let (plan, path) = (export.plan.clone(), export.path.clone());
                return self.export(plan, path);
            }
            Action::Elsewhere => {
                let folder = export.path.parent().unwrap_or(&export.path).to_path_buf();
                return ask_where(export.plan.clone(), folder, shown(&export.path));
            }
            Action::SoundOnly => {
                let plan = export.plan.sound_only();
                let folder = export.path.parent().unwrap_or(&export.path).to_path_buf();
                let name = plan.file_name();
                return ask_where(Arc::new(plan), folder, name);
            }
            Action::Open | Action::Reveal => {
                let path = export.path.clone();
                let reveal = matches!(action, Action::Reveal);
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || hand_over(&path, reveal))
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    |result| Message::Delivery(Action::Opened(result)),
                );
            }
            _ => {}
        }
        Task::none()
    }

    fn picked(&mut self, plan: Arc<Plan>, path: PathBuf) -> Task<Message> {
        if plan.format() != Format::Mp4
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
        {
            self.delivery.open = true;
            self.delivery.replacing = None;
            let alternative = path.with_extension(plan.format().extension());
            self.delivery.alternative = Some((plan, alternative));
            return Task::none();
        }
        // A name that doesn't say what the file is gets the right ending.
        let named = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(plan.format().extension()));
        let mut asked = true;
        let path = if named {
            path
        } else {
            asked = false;
            let mut full = path.into_os_string();
            full.push(".");
            full.push(plan.format().extension());
            PathBuf::from(full)
        };
        self.confirm_destination(plan, path, asked)
    }

    fn confirm_destination(
        &mut self,
        plan: Arc<Plan>,
        path: PathBuf,
        asked: bool,
    ) -> Task<Message> {
        if plan.is_from(self.session.dir(), self.session.project().id) {
            self.delivery.folder = path.parent().map(Path::to_path_buf);
        }
        let beside = plan.beside(&path).is_some_and(|file| file.exists());
        if beside || (!asked && path.exists()) {
            self.delivery.replacing = Some((plan, path));
            return Task::none();
        }
        self.export(plan, path)
    }

    fn export(&mut self, plan: Arc<Plan>, path: PathBuf) -> Task<Message> {
        if self.delivery.running() {
            return Task::none();
        }
        if self.delivery.open {
            self.delivery.open = false;
            self.sound_check = None;
        }
        self.delivery.alternative = None;
        self.delivery.replacing = None;
        let (dir, cut) = plan.home();
        let name = shown(&path);
        activity::note(dir, cut, |left| left.export = Some(name));
        if plan.is_from(self.session.dir(), self.session.project().id) {
            self.activity.interrupted_export = None;
        }
        let progress = Arc::new(jobs::Progress::default());
        self.delivery.export = Some(Export {
            plan: plan.clone(),
            path: path.clone(),
            progress: progress.clone(),
            state: State::Running,
        });
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    plan.write(&path, &progress)
                        .map_err(|reason| trouble(&plan, reason))
                })
                .await
                .unwrap_or_else(|e| Err((Trouble::Other, e.to_string())))
            },
            |result| Message::Delivery(Action::Finished(result)),
        )
    }

    fn delivery_choices(&self) -> Element<'_, Message> {
        let project = self.session.project();
        let now = self.choices();
        let marks = self.marked_range();
        let marked = now.marked && marks.is_some();
        let formats = Format::ALL
            .into_iter()
            .filter(|format| *format != Format::Mp4 || self.delivery.mp4)
            .map(|format| {
                let on = now.format == format;
                (format.name().to_owned(), on, Choices { format, ..now })
            });
        let whole = (
            format!("Whole cut, {}", style::time(project.duration_us())),
            !marked,
            Choices {
                marked: false,
                ..now
            },
        );
        let stretch = marks.map(|(from, to)| {
            let name = format!("Marked, {} to {}", style::time(from), style::time(to));
            (
                name,
                marked,
                Choices {
                    marked: true,
                    ..now
                },
            )
        });
        let mut groups = row![
            group("Format", formats),
            group("Part", std::iter::once(whole).chain(stretch)),
        ]
        .spacing(20);
        if now.format.video() {
            let sizes = [false, true].map(|half| {
                let choice = Choices { half, ..now };
                let (width, height) = choice.size(project);
                (format!("{width}×{height}"), now.half == half, choice)
            });
            let rates =
                [24, 30, 60].map(|fps| (fps.to_string(), now.fps == fps, Choices { fps, ..now }));
            groups = groups
                .push(group("Size", sizes))
                .push(group("Frames a second", rates));
        }
        if matches!(now.format, Format::Captions(_)) {
            return groups.wrap().vertical_spacing(8).into();
        }
        let lanes = project
            .tracks
            .iter()
            .filter(|track| track.kind.media() == Media::Audio && !track.clips.is_empty())
            .map(|track| (format!("{} only", track.name), Scope::Track(track.id)));
        let scopes = std::iter::once(("Full mix".to_owned(), Scope::Mix))
            .chain(lanes)
            .map(|(name, scope)| (name, now.scope == scope, Choices { scope, ..now }));
        let burned = (now.format.video()).then_some(("In the picture", Captions::Burned));
        let sound = now.format == Format::Sound;
        let captions = [
            ("Off", Captions::Off),
            ("SRT beside it", Captions::Beside(Text::Srt)),
            ("WebVTT beside it", Captions::Beside(Text::Vtt)),
        ]
        .into_iter()
        .chain(burned)
        .map(|(name, captions)| {
            let on = now.captions == captions
                || sound && captions == Captions::Off && now.captions == Captions::Burned;
            (name.to_owned(), on, Choices { captions, ..now })
        });
        groups
            .push(group("Sound", scopes))
            .push(group("Captions", captions))
            .wrap()
            .vertical_spacing(8)
            .into()
    }

    /// What isn't heard, and whether only one track is being played, since neither is obvious
    /// from the choices.
    fn mix_note(&self) -> Option<String> {
        let project = self.session.project();
        let monitor = self.solo.and_then(|id| project.track(id).ok());
        let muted = project
            .tracks
            .iter()
            .filter(|track| track.muted && track.kind.media() == Media::Audio)
            .map(|track| track.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let solo = monitor.map(|track| {
            format!(
                "You are hearing only {}; that doesn't change the export.",
                track.name
            )
        });
        let muted = (!muted.is_empty()).then(|| format!("Muted: {muted}."));
        let notes: Vec<_> = solo.into_iter().chain(muted).collect();
        (!notes.is_empty()).then(|| notes.join(" "))
    }

    /// Everything about an export before choosing where it goes.
    pub fn delivery_view(&self) -> Element<'_, Message> {
        let plan = self.plan();
        let blocker = self.blocker(&plan);
        let mut content = column![
            text(plan.summary()).size(13).font(style::BOLD),
            self.delivery_choices(),
        ]
        .spacing(10);
        if cfg!(target_os = "macos")
            && !self.delivery.mp4
            && plan.format() == Format::Video
            && matches!(self.delivery.encoder, Some(Ok(())))
        {
            content = content.push(style::label("MP4 encoders unavailable · WebM selected"));
        }
        if plan.format() != Format::Video || !matches!(self.delivery.encoder, Some(Err(_))) {
            if let Some(reason) = &blocker {
                content = content.push(text(reason.clone()).color(style::WARNING).size(13));
            }
        } else if let Some(reason) = &blocker {
            let sound = Choices {
                format: Format::Sound,
                ..self.choices()
            };
            content = content.push(
                row![
                    text(reason.clone()).color(style::WARNING).size(13),
                    small("Export sound only", style::ghost, Action::Choose(sound)),
                    small("Look again", style::ghost, Action::ProbeEncoder),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        content = content.push(self.findings_view(&plan));
        if let Some((_, path)) = &self.delivery.alternative {
            content = content.push(
                row![
                    text(format!(
                        "The selected format isn’t MP4. Use {} instead?",
                        shown(path)
                    ))
                    .size(13),
                    small("Use this name", style::primary, Action::AcceptFormat(true)),
                    small("Go back", style::ghost, Action::AcceptFormat(false))
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        let replacing = self.delivery.replacing.as_ref();
        content = content
            .push(replacing.map(|(plan, path)| replace_view(plan, path)))
            .push(self.mix_note().map(style::label));
        let ready = blocker.is_none()
            && !self.delivery.running()
            && replacing.is_none()
            && self.delivery.alternative.is_none();
        let actions = row![
            small("Cancel", style::ghost, Action::Close),
            button(text("Save as…").size(13))
                .style(style::primary)
                .on_press_maybe(ready.then_some(Message::Delivery(Action::Save)))
        ]
        .spacing(6);
        let side = column![
            actions,
            style::label(format!("To {}", near(&self.folder()))),
            self.sound_check_view()
        ]
        .spacing(10)
        .width(290);
        container(row![content.width(Length::Fill), side].spacing(16))
            .padding(12)
            .style(style::panel)
            .into()
    }

    fn findings_view(&self, plan: &Plan) -> Element<'_, Message> {
        let mut found: Vec<_> = self.findings_in(plan).collect();
        found.sort_by_key(|finding| finding.severity != Severity::Error);
        let mut list = column![].spacing(4);
        for finding in found.iter().take(3) {
            let (word, color) = if finding.severity == Severity::Error {
                ("Stops export", style::DANGER)
            } else {
                ("Worth a look", style::MUTED)
            };
            list = list.push(
                row![
                    button(text(style::time(finding.start_us)).size(12))
                        .padding([2, 6])
                        .style(style::ghost)
                        .on_press(Message::Seek(finding.start_us)),
                    text(format!("{word}: {}", finding.message))
                        .size(12)
                        .color(color),
                ]
                .extend((finding.check == Check::MissingMedia).then(find_it))
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        if found.len() > 3 {
            let more = format!("{} more in Edit check.", found.len() - 3);
            list = list.push(style::label(more));
        }
        let stale = self.session.project().captions().1.len();
        if stale > 0 {
            list = list.push(style::label(format!(
                "{stale} corrected captions no longer match their words and use the words instead."
            )));
        }
        list.into()
    }

    /// The export being made or just ended, with what can be done about it.
    pub fn export_strip(&self) -> Option<Element<'_, Message>> {
        let export = self.delivery.export.as_ref()?;
        let name = shown(&export.path);
        let from = if export
            .plan
            .is_from(self.session.dir(), self.session.project().id)
        {
            String::new()
        } else {
            format!("From {}: ", export.plan.title())
        };
        let mut actions = row![].spacing(6).align_y(Alignment::Center);
        let said = match &export.state {
            State::Running => {
                let fraction = export.progress.fraction() as f32;
                actions =
                    actions.push(container(progress_bar(0.0..=1.0, fraction).girth(6)).width(160));
                if export.progress.canceled() {
                    "Canceling…".to_owned()
                } else {
                    actions = actions.push(small("Cancel export", style::ghost, Action::Cancel));
                    format!("Exporting {name}, {:.0}%", (fraction * 100.0).floor())
                }
            }
            State::Done => {
                let open = if matches!(export.plan.format(), Format::Captions(_)) {
                    "Open"
                } else {
                    "Play file"
                };
                actions = actions
                    .push(small(open, style::ghost, Action::Open))
                    .push(small(REVEAL, style::ghost, Action::Reveal));
                format!("Exported {name}. {}", export.plan.summary())
            }
            State::Canceled => {
                actions = actions.push(small("Export again", style::ghost, Action::Retry));
                format!("Canceled {name}. Nothing was replaced.")
            }
            State::Failed(trouble, reason) => {
                if *trouble == Trouble::Encoder {
                    actions =
                        actions.push(small("Export sound only", style::ghost, Action::SoundOnly));
                }
                if matches!(trouble, Trouble::Place | Trouble::Full) {
                    let elsewhere = small("Choose another place", style::ghost, Action::Elsewhere);
                    actions = actions.push(elsewhere);
                }
                actions = actions.push(small("Try again", style::ghost, Action::Retry));
                format!("Couldn't finish {name}. {reason}")
            }
        };
        if !matches!(export.state, State::Running) {
            actions = actions.push(small("Dismiss", style::ghost, Action::Dismiss));
        }
        let said = text(format!("{from}{said}")).size(13).width(Length::Fill);
        let strip = row![said, actions].spacing(12).align_y(Alignment::Center);
        Some(container(strip).padding([8, 16]).style(style::panel).into())
    }
}

/// A folder as people know it, with the home folder as `~`.
fn near(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(
            || path.display().to_string(),
            |rest| format!("~/{}", rest.display()),
        )
}

fn replace_view<'a>(plan: &Plan, path: &Path) -> Element<'a, Message> {
    let files: Vec<_> = std::iter::once(path.to_path_buf())
        .chain(plan.beside(path))
        .filter(|file| file.exists())
        .map(|file| shown(&file))
        .collect();
    row![
        text(format!("Replace {}?", files.join(" and "))).size(13),
        small("Replace", style::ghost, Action::Replace(true)),
        small("Keep", style::ghost, Action::Replace(false)),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

pub fn analyze(
    project: &Project,
    audio: &mixer::Audio,
    scope: Scope,
) -> Result<cueframe_audio::analysis::Report, String> {
    scope.validate(project)?;
    let frames = mixer::mix_frames(
        project,
        audio,
        scope.track(),
        (0, project.duration_us()),
        &jobs::Progress::default(),
    )?;
    Ok(cueframe_audio::analysis::analyze(&frames, media::RATE))
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod delivery_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arc, Clip, HashMap, session};
    #[test]
    fn solo_does_not_follow_the_delivery_request() {
        let mut project = Project::new("North");
        let voice = project.tracks[1].id;
        let music = project.tracks[2].id;
        let source = Uuid::new_v4();
        project
            .insert_clip(voice, Media::Audio, Clip::new(source, 0, 0, 200_000))
            .unwrap();
        project
            .insert_clip(
                music,
                Media::Audio,
                Clip::new(source, 5_000_000, 0, 1_000_000),
            )
            .unwrap();
        let audio = HashMap::from([(
            source,
            Arc::new(media::Pcm::new(vec![[0.2, 0.2]; media::RATE as usize])),
        )]);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let mut studio = Studio::with_session(session::Session::in_memory(project.clone()));
        studio.solo = Some(voice);
        let _ = studio.update(Message::Export);
        let full = studio.delivery_request();
        assert_eq!(full.scope, Scope::Mix);
        assert_eq!(studio.solo, Some(voice));
        let only = Choices {
            scope: Scope::Track(voice),
            ..studio.choices()
        };
        let _ = studio.update(Message::Delivery(Action::Choose(only)));
        let isolated = studio.delivery_request();
        studio.solo = Some(music);
        assert_eq!(studio.delivery_request(), isolated);
        for scope in [full.scope, isolated.scope] {
            let frames = mixer::mix_frames(
                &project,
                &audio,
                scope.track(),
                (0, 6_000_000),
                &jobs::Progress::default(),
            )
            .unwrap();
            assert_eq!(
                frames[media::RATE as usize * 5 + 500][0].abs() > 0.01,
                scope == Scope::Mix
            );
            let report = analyze(&project, &audio, scope).unwrap();
            assert_eq!(
                report.pauses,
                cueframe_audio::analysis::analyze(&frames, media::RATE).pauses
            );
        }
        project.tracks[1].muted = true;
        project.tracks[2].muted = true;
        assert!(full.scope.validate(&project).is_err());
        project.tracks.remove(1);
        assert!(isolated.scope.validate(&project).is_err());
    }
}
