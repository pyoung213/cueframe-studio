//! One list of the work going on behind the editor. Nothing is scheduled here: the script
//! queue, the narration take, word timing, imports, the export and agents' jobs each keep
//! their own state, and this reads them, so a row can never outlive or contradict its work.
//! What a closed Studio left unfinished is noted beside the project by line ID and file name
//! only, and offered again the next time it opens.

use crate::{ClipRef, EngineState, Message, Page, Studio, delivery, dialogue, jobs, narration};
use crate::{engine, style};
use cueframe_core::Project;
use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Element, Length, Task};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Action {
    Toggle,
    /// Goes to a script line: its clip if it has one, or its words.
    Line(Uuid),
    /// Goes to what uses a library sound.
    Sound(Uuid),
    StopJob(Uuid),
    Reveal(PathBuf),
    Revealed(Result<(), String>),
    Clear,
    CloseNews,
    StartEngine,
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Queued,
    Ready,
    Failed,
    Canceled,
    /// It needs an answer, or was cut short by closing Studio.
    Waiting,
}

impl Status {
    fn word(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Queued => "Queued",
            Self::Ready => "Ready",
            Self::Failed => "Failed",
            Self::Canceled => "Canceled",
            Self::Waiting => "Needs you",
        }
    }

    fn color(self) -> iced::Color {
        match self {
            Self::Running | Self::Ready => style::ACCENT,
            Self::Queued | Self::Canceled => style::MUTED,
            Self::Failed => style::DANGER,
            Self::Waiting => style::WARNING,
        }
    }
}

pub struct Row {
    pub status: Status,
    pub what: String,
    pub said: String,
    pub actions: Vec<(&'static str, Message)>,
    /// The file it made. The list says so when it is gone.
    pub file: Option<PathBuf>,
}

impl Row {
    pub fn new(status: Status, what: impl Into<String>, said: impl Into<String>) -> Self {
        Self {
            status,
            what: what.into(),
            said: said.into(),
            actions: Vec::new(),
            file: None,
        }
    }

    pub fn offer(mut self, name: &'static str, message: Message) -> Self {
        self.actions.push((name, message));
        self
    }
}

#[derive(Default)]
pub struct Activity {
    pub open: bool,
    /// What finished while the person was elsewhere, and the way back to it.
    news: Option<(String, Message)>,
    /// Agents' finished jobs already cleared from the list.
    cleared: Vec<Uuid>,
    /// An export that was still running when Studio closed.
    pub interrupted_export: Option<String>,
}

impl Activity {
    /// Another project is open: only whether the list is shown stays.
    pub fn switch(&mut self) {
        *self = Self {
            open: self.open,
            ..Self::default()
        };
    }

    pub fn read(&mut self) {
        self.news = None;
    }

    pub fn tell(&mut self, said: String, show: Message) {
        self.news = Some((said, show));
    }
}

/// What was going on in a cut, in case Studio ends first. IDs and a file name, never words.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unfinished {
    pub lines: Vec<Uuid>,
    pub export: Option<String>,
}

fn note_file(dir: &Path, cut: Uuid) -> PathBuf {
    dir.join(format!(".unfinished-{}.json", cut.simple()))
}

/// What was left unfinished; a note that can't be read counts as nothing.
fn unfinished(dir: &Path, cut: Uuid) -> Unfinished {
    std::fs::read(note_file(dir, cut))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Changes the note. Losing it costs only the offer to retry, so a failed write is let go.
pub fn note(dir: &Path, cut: Uuid, change: impl FnOnce(&mut Unfinished)) {
    if !dir.is_dir() {
        return;
    }
    let before = unfinished(dir, cut);
    let mut after = before.clone();
    change(&mut after);
    let file = note_file(dir, cut);
    if after == Unfinished::default() {
        let _ = std::fs::remove_file(file);
    } else if after != before
        && let Ok(bytes) = serde_json::to_vec(&after)
    {
        let _ = std::fs::write(file, bytes);
    }
}

impl Studio {
    pub fn activity_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Toggle => self.activity.open = !self.activity.open,
            Action::Line(turn) => return self.show_line(turn),
            Action::Sound(asset) => self.show_sound(asset),
            Action::StopJob(job) => {
                self.agents.jobs_mut().cancel(job);
            }
            Action::Reveal(path) => {
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || delivery::hand_over(&path, true))
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    |result| Message::Activity(Action::Revealed(result)),
                );
            }
            Action::Revealed(result) => self.notice = result.err().or(self.notice.take()),
            Action::Clear => {
                self.dialogue.clear();
                self.note_lines();
                self.activity.interrupted_export = None;
                let (dir, cut) = (self.session.dir(), self.session.project().id);
                if !self.delivery.exports_from(dir, cut) {
                    note(dir, cut, |left| left.export = None);
                }
                let project = self.session.project().id;
                let ended = self.agents.jobs().of(project);
                let ended = ended.filter(|job| job.state != jobs::State::Running);
                self.activity.cleared = ended.map(|job| job.id).collect();
                return self.delivery_action(delivery::Action::Dismiss);
            }
            Action::CloseNews => self.activity.news = None,
            Action::StartEngine => return self.restart_engine(),
            Action::Tick => {}
        }
        Task::none()
    }

    /// Starts the engine again after it stopped answering. Lines not yet sent wait for it.
    pub fn restart_engine(&mut self) -> Task<Message> {
        if matches!(self.engine, EngineState::Starting) {
            return Task::none();
        }
        self.engine = EngineState::Starting;
        self.narration.ready = false;
        Task::perform(engine::start(), Message::EngineStarted)
    }

    /// Gives the engine its next line whenever it can take one.
    pub fn pump_lines(&mut self) -> Task<Message> {
        let ready = matches!(self.engine, EngineState::Ready) && self.voices.loaded;
        let voices = ready.then_some(self.voices.profiles.as_slice());
        self.dialogue
            .pump(self.session.project(), voices)
            .map(|message| Message::Narration(narration::Message::Dialogue(message)))
    }

    pub fn note_lines(&self) {
        let lines = self.dialogue.unfinished();
        let cut = self.session.project().id;
        note(self.session.dir(), cut, |left| left.lines = lines);
    }

    /// Brings back, as interrupted, what an earlier run of this cut left behind.
    pub fn recall_unfinished(&mut self) {
        let (dir, project) = (self.session.dir(), self.session.project());
        let left = unfinished(dir, project.id);
        self.dialogue.interrupted(project, &left.lines);
        // Left from here a moment ago and still being made, it is not interrupted.
        let going = self.delivery.exports_from(dir, project.id);
        self.activity.interrupted_export = left.export.filter(|_| !going);
        self.note_lines();
    }

    /// Says how the script came out, once the engine has nothing more to speak.
    pub fn tell_lines(&mut self) {
        let project = self.session.project();
        let done = self.dialogue.done();
        let stuck = |stage| matches!(stage, dialogue::Stage::Failed | dialogue::Stage::Held);
        let turns = project.turns.iter().map(|turn| turn.id);
        let stuck: Vec<_> = turns
            .filter(|id| self.dialogue.stage(*id).is_some_and(stuck))
            .collect();
        let lines = |n: usize| match n {
            1 => "1 line is".to_owned(),
            n => format!("{n} lines are"),
        };
        let needs = match stuck.len() {
            1 => "1 needs you".to_owned(),
            n => format!("{n} need you"),
        };
        let (said, at) = match (done.first(), stuck.first()) {
            (Some(first), None) => (format!("{} on the timeline.", lines(done.len())), *first),
            (Some(_), Some(at)) => (
                format!("{} on the timeline; {needs}.", lines(done.len())),
                *at,
            ),
            (None, Some(at)) => (format!("No new lines were placed; {needs}."), *at),
            (None, None) => return,
        };
        self.activity
            .tell(said, Message::Activity(Action::Line(at)));
    }

    /// Says how a take came out when nobody is looking at it.
    pub fn tell_take(&mut self) {
        if self.page == Page::Narration {
            return;
        }
        let said = match self.narration.activity().map(|row| row.status) {
            Some(Status::Ready) => "Your take is ready to hear and place.",
            Some(Status::Failed) => "Your take could not be made.",
            _ => return,
        };
        self.activity
            .tell(said.into(), Message::Page(Page::Narration));
    }

    fn show_line(&mut self, turn: Uuid) -> Task<Message> {
        self.activity.news = None;
        let placed = self.session.project().turn_clip(turn);
        let settled = self.dialogue.stage(turn).is_none();
        if let Some((track, clip)) = placed.filter(|_| settled) {
            let (at, start) = (
                ClipRef {
                    track,
                    clip: clip.id,
                },
                clip.start_us,
            );
            self.show_clip(at, start);
            return Task::none();
        }
        self.navigate(Page::Narration);
        self.narration_update(narration::Message::OpenTurn(turn))
    }

    fn show_sound(&mut self, asset: Uuid) {
        let tracks = self.session.project().tracks.iter();
        let mut clips = tracks.flat_map(|t| t.clips.iter().map(move |c| (t.id, c)));
        let found = clips.find(|(_, clip)| clip.asset_id == asset);
        if let Some((track, clip)) = found {
            let (clip, start) = (clip.id, clip.start_us);
            self.show_clip(ClipRef { track, clip }, start);
        }
    }

    fn show_clip(&mut self, at: ClipRef, start: u64) {
        self.navigate(Page::Editor);
        self.seek(start);
        self.selected = Some(at);
    }

    fn line_rows(&self, rows: &mut Vec<Row>) {
        use dialogue::{Message as Line, Stage};
        let project = self.session.project();
        let send = |message| Message::Narration(narration::Message::Dialogue(message));
        for (index, turn) in project.turns.iter().enumerate() {
            let id = turn.id;
            let what = line_name(project, index);
            let go = Message::Activity(Action::Line(id));
            let Some(stage) = self.dialogue.stage(id) else {
                let clip = project.turn_clip(id).map(|(_, clip)| clip);
                let there = clip.is_some_and(|c| !self.missing.ids.contains(&c.asset_id));
                if there && self.dialogue.done().contains(&id) {
                    rows.push(Row::new(Status::Ready, what, "On the timeline").offer("Show", go));
                }
                continue;
            };
            let said = match stage {
                Stage::Queued => "Waiting its turn",
                _ => self.dialogue.label(id).unwrap_or_default(),
            };
            let status = match stage {
                Stage::Running => Status::Running,
                Stage::Held if said == dialogue::CHOOSE => Status::Waiting,
                Stage::Queued | Stage::Held => Status::Queued,
                Stage::Failed => Status::Failed,
                Stage::Cancelled => Status::Canceled,
                Stage::Interrupted => Status::Waiting,
            };
            let row = Row::new(status, what, said).offer("Show", go);
            rows.push(match stage {
                Stage::Queued | Stage::Running | Stage::Held => {
                    row.offer("Cancel", send(Line::Cancel(id)))
                }
                Stage::Failed | Stage::Cancelled | Stage::Interrupted => {
                    row.offer("Retry", send(Line::Retry(id)))
                }
            });
        }
    }

    fn word_row(&self) -> Option<Row> {
        let project = self.session.project();
        let name = |id: Uuid| project.asset(id).map(|a| format!("Words in {}", a.name));
        if let Some(asset) = self.timing_words {
            let row = Row::new(Status::Running, name(asset)?, "Listening for words");
            return Some(
                row.offer("Show", Message::Activity(Action::Sound(asset)))
                    .offer("Stop", Message::StopWords),
            );
        }
        let (asset, problem) = self.words_problem.as_ref()?;
        let row = Row::new(Status::Failed, name(*asset)?, problem);
        Some(
            row.offer("Show", Message::Activity(Action::Sound(*asset)))
                .offer("Retry", Message::TimeWords(*asset)),
        )
    }

    fn agent_rows(&self, rows: &mut Vec<Row>) {
        for job in self.agents.jobs().of(self.session.project().id) {
            if self.activity.cleared.contains(&job.id) {
                continue;
            }
            let what = match job.kind {
                "generate_turns" => "Agent: speaking lines",
                "retake_sentence" => "Agent: retaking a sentence",
                "render_preview" => "Agent: preview",
                "export_video" => "Agent: video export",
                "export_audio" => "Agent: sound export",
                _ => "Agent: looking over the cut",
            };
            rows.push(match &job.state {
                jobs::State::Running if job.progress.canceled() => {
                    Row::new(Status::Running, what, "Stopping…")
                }
                jobs::State::Running => {
                    let percent = (job.progress.fraction() * 100.0).floor();
                    Row::new(Status::Running, what, format!("{percent:.0}%"))
                        .offer("Stop", Message::Activity(Action::StopJob(job.id)))
                }
                jobs::State::Done(result) => {
                    let mut row = Row::new(Status::Ready, what, "Done");
                    row.file = result["file"].as_str().map(|f| self.session.dir().join(f));
                    row
                }
                jobs::State::Failed(reason) => Row::new(Status::Failed, what, reason),
                jobs::State::Canceled => Row::new(Status::Canceled, what, "Nothing was kept"),
            });
        }
    }

    /// Everything going on or just over in this project, and an export from any.
    pub fn activity_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        self.line_rows(&mut rows);
        rows.extend(self.narration.activity());
        rows.extend(self.word_row());
        if self.library.imports > 0 {
            let said = format!("{} to copy in", self.library.imports);
            let show = Message::Page(Page::Media);
            rows.push(Row::new(Status::Running, "Importing media", said).offer("Show", show));
        }
        let (dir, cut) = (self.session.dir(), self.session.project().id);
        rows.extend(self.delivery.activity(dir, cut));
        if let Some(name) = &self.activity.interrupted_export {
            let said = "Studio closed before it was finished";
            rows.push(Row::new(Status::Waiting, name, said).offer("Export…", Message::Export));
        }
        self.agent_rows(&mut rows);
        rows
    }

    /// How much is going on, in a word or two; nothing when nothing is.
    pub fn activity_button(&self) -> Option<Element<'_, Message>> {
        let rows = self.activity_rows();
        let count = |wanted: &[Status]| rows.iter().filter(|r| wanted.contains(&r.status)).count();
        let going = count(&[Status::Running, Status::Queued]);
        let stuck = count(&[Status::Failed, Status::Waiting]);
        let (said, color) = match (going, stuck) {
            _ if rows.is_empty() => return None,
            (0, 0) => ("Done".to_owned(), style::MUTED),
            (0, n) => (format!("{n} unfinished"), style::WARNING),
            (n, _) => (format!("{n} in progress"), style::ACCENT),
        };
        Some(
            container(
                button(
                    text(said)
                        .size(style::SMALL)
                        .color(color)
                        .wrapping(text::Wrapping::None),
                )
                .padding([4, 8])
                .style(style::nav(self.activity.open))
                .on_press(Message::Activity(Action::Toggle)),
            )
            .id("Activity")
            .into(),
        )
    }

    pub fn activity_view(&self) -> Option<Element<'_, Message>> {
        if !self.activity.open {
            return None;
        }
        let rows = self.activity_rows();
        let small = |name, message| {
            button(text(name).size(style::SMALL))
                .padding([3, 8])
                .style(style::ghost)
                .on_press(message)
        };
        let over = rows.iter().any(|row| {
            !matches!(
                row.status,
                Status::Running | Status::Queued | Status::Failed
            )
        });
        let mut head = row![container(style::heading("Activity")).width(Length::Fill)]
            .spacing(4)
            .align_y(Alignment::Center);
        if self.dialogue.waiting() {
            let stop = narration::Message::Dialogue(dialogue::Message::CancelAll);
            head = head.push(small("Cancel all lines", Message::Narration(stop)));
        }
        if over {
            head = head.push(small("Clear finished", Message::Activity(Action::Clear)));
        }
        head = head.push(small("Close", Message::Activity(Action::Toggle)));
        let mut list = column![].spacing(8).padding(iced::Padding::ZERO.right(12));
        if rows.is_empty() {
            list = list.push(style::label("Nothing is running."));
        }
        for one in rows {
            let mut said = one.said;
            let mut actions = row![].spacing(2);
            if let Some(file) = one.file {
                if file.exists() {
                    let show = Message::Activity(Action::Reveal(file));
                    actions = actions.push(small(delivery::REVEAL, show));
                } else {
                    "Its file is no longer there".clone_into(&mut said);
                }
            }
            for (name, message) in one.actions {
                actions = actions.push(small(name, message));
            }
            list = list.push(
                row![
                    container(
                        text(one.status.word())
                            .size(style::SMALL)
                            .color(one.status.color())
                    )
                    .width(68),
                    column![text(one.what).size(13), style::label(said)]
                        .spacing(1)
                        .width(Length::Fill),
                    actions
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        let list = container(iced::widget::scrollable(list)).max_height(340);
        let card = container(column![head, list].spacing(8))
            .padding(12)
            .width(460)
            .style(style::card);
        Some(
            container(iced::widget::opaque(card))
                .padding([4, 16])
                .into(),
        )
    }

    /// News of work that ended, with the way back to it.
    pub fn activity_news(&self) -> Option<Element<'_, Message>> {
        let (said, show) = self.activity.news.as_ref()?;
        let small = |name, message| {
            button(text(name).size(style::SMALL))
                .style(style::ghost)
                .on_press(message)
        };
        Some(
            container(
                row![
                    text(said).size(13).width(Length::Fill),
                    small("Go to it", show.clone()),
                    small("Dismiss news", Message::Activity(Action::CloseNews)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 16])
            .style(style::panel)
            .into(),
        )
    }

    /// How many jobs stand where, for diagnostics: no names and no words.
    pub fn activity_counts(&self) -> String {
        let rows = self.activity_rows();
        let count = |status| rows.iter().filter(|row| row.status == status).count();
        format!(
            "{} running, {} queued, {} failed",
            count(Status::Running),
            count(Status::Queued),
            count(Status::Failed)
        )
    }
}

fn line_name(project: &Project, index: usize) -> String {
    let speaker = project.turns[index].speaker_id;
    let role = project.cast.iter().find(|role| role.id == speaker);
    let name = role.map_or("Line", |role| role.name.as_str());
    format!("{name} · line {}", index + 1)
}
