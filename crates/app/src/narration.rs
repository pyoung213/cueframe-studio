//! Narration: write the words, direct how they are performed, generate a take with a voice,
//! and put it on the Narration track. A narration clip on the timeline opens here again.

use crate::activity::{Row, Status};
use crate::direction;
use crate::engine::{self, GenerateError, MissingModel, Profile};
use crate::script::{self, Mark, Script};
use crate::style;
use crate::timeline::ClipRef;
use cueframe_core::performance::{Cue, Emotion, Part, Style};
use cueframe_core::{Command, Direction, Performance, Project, Speaker};
use iced::advanced::text::highlighter::Format;
use iced::widget::{
    Space, button, column, container, pick_list, row, slider, text, text_editor, text_input,
};
use iced::{Alignment, Element, Font, Length, Task, Theme, color};
use std::ops::Range;
use std::sync::Arc;
use uuid::Uuid;

pub const EMOTIONS: [Emotion; 9] = [
    Emotion::Neutral,
    Emotion::Happy,
    Emotion::Sad,
    Emotion::Angry,
    Emotion::Excited,
    Emotion::Calm,
    Emotion::Surprised,
    Emotion::Sarcastic,
    Emotion::Whisper,
];

const CUES: [Cue; 8] = [
    Cue::Breath,
    Cue::Pause { ms: 500 },
    Cue::Laugh,
    Cue::Chuckle,
    Cue::Sigh,
    Cue::Cough,
    Cue::Gasp,
    Cue::ClearThroat,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Write,
    Direct,
}

pub enum Take {
    Empty,
    Queuing,
    Canceled,
    Fetching,
    NeedsModel(MissingModel),
    Downloading(MissingModel),
    Generating(String),
    Ready(Arc<Vec<u8>>),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Writing {
    Line,
    Script,
}

#[allow(clippy::struct_excessive_bools)]
pub struct Narration {
    pub ready: bool,
    writing: Writing,
    pub playing: bool,
    started: std::time::Instant,
    stage: &'static str,
    previous: Option<Arc<Vec<u8>>>,
    polling: bool,
    duration: f32,
    /// The narration clip being edited, if it was opened from the timeline.
    pub target: Option<ClipRef>,
    pub fit_target: Option<u64>,
    pub sentence: Option<cueframe_core::retake::Sentence>,
    pub request: Uuid,
    voice: Option<Profile>,
    pub role: Option<Speaker>,
    pub role_name: String,
    turn: Option<Uuid>,
    linked_id: Option<String>,
    take_voice: Option<Profile>,
    mode: Mode,
    words: text_editor::Content,
    shown: text_editor::Content,
    performance: Performance,
    script: Script,
    marks: Vec<Vec<(Range<usize>, Mark)>>,
    selection: (usize, usize),
    cue: Option<usize>,
    style: Style,
    unsupported: Vec<String>,
    pub direction: direction::Panel,
    pub limits: Option<direction::Limits>,
    /// What the project added to the take being made or ready.
    take_direction: Direction,
    take: Take,
    notice: Option<String>,
    /// The take is on the timeline, so there is nothing left to do with it.
    settled: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Dialogue(crate::dialogue::Message),
    Directing(direction::Message),
    Limits(Result<direction::Limits, String>),
    BrowseVoices,
    ToggleScript,
    CancelEdit,
    PickVoice(Profile),
    Role(Speaker, Option<Profile>),
    RoleName(String),
    NewRole,
    SaveTurn,
    OpenTurn(Uuid),
    Reorder(Uuid, usize),
    Mode(Mode),
    Write(text_editor::Action),
    Direct(text_editor::Action),
    Emotion(Emotion),
    Pitch(f32),
    PitchDone,
    Emphasize,
    SentenceTake(bool, cueframe_core::TurnTiming, Option<u64>),
    InsertCue(Cue),
    RemoveCue,
    Unsupported(Result<Vec<String>, String>),
    Generate,
    Cancel,
    CancelResult(Result<(), String>),
    Restore,
    Stop,
    Queued(Result<String, GenerateError>),
    Download,
    DownloadStarted(Result<(), String>),
    Tick,
    Progress(Result<engine::Generation, String>),
    Downloaded(Result<bool, String>),
    Audio(Result<Vec<u8>, String>),
    Preview,
    Place,
}

/// What the narration page asks of the rest of the app.
pub enum Event {
    SentenceTake {
        audio: Arc<Vec<u8>>,
        script: (Performance, Direction),
        voice: String,
        timing: cueframe_core::TurnTiming,
        preview: bool,
    },
    /// A change to the project's delivery or pronunciations.
    Command(Command),
    SaveTurn,
    OpenTurn(Uuid),
    Reorder(Uuid, usize),
    Preview(Arc<Vec<u8>>),
    Place {
        audio: Arc<Vec<u8>>,
        performance: (Performance, Direction),
        voice: Profile,
    },
}

fn take_duration(bytes: &[u8]) -> Option<f32> {
    let reader = hound::WavReader::new(std::io::Cursor::new(bytes)).ok()?;
    let spec = reader.spec();
    let seconds = reader.duration() as f32 / spec.sample_rate as f32;
    let payload = u64::from(reader.len()) * u64::from(spec.bits_per_sample.div_ceil(8));
    (seconds.is_finite()
        && seconds > 0.
        && payload <= bytes.len() as u64 - reader.into_inner().position())
    .then_some(seconds)
}

impl Message {
    /// Whether this says the engine stopped answering.
    pub fn lost_engine(&self) -> bool {
        match self {
            Self::Queued(Err(GenerateError::Failed(error)))
            | Self::Progress(Err(error))
            | Self::Audio(Err(error)) => engine::gone(error),
            _ => false,
        }
    }
}

impl Narration {
    /// A whole script with speakers, or one line.
    pub fn write_script(&mut self, script: bool) {
        self.writing = if script {
            Writing::Script
        } else {
            Writing::Line
        };
    }

    pub fn new() -> Self {
        Self {
            ready: false,
            writing: Writing::Line,
            playing: false,
            started: std::time::Instant::now(),
            stage: "Queued",
            previous: None,
            polling: false,
            duration: 0.,
            target: None,
            sentence: None,
            fit_target: None,
            request: Uuid::new_v4(),
            voice: None,
            role: None,
            role_name: String::new(),
            turn: None,
            linked_id: None,
            take_voice: None,
            mode: Mode::Write,
            words: text_editor::Content::new(),
            shown: text_editor::Content::new(),
            performance: Performance::default(),
            script: Script::default(),
            marks: Vec::new(),
            selection: (0, 0),
            cue: None,
            style: Style::default(),
            unsupported: Vec::new(),
            direction: direction::Panel::default(),
            limits: None,
            take_direction: Direction::default(),
            take: Take::Empty,
            settled: false,
            notice: None,
        }
    }

    /// Opens a narration clip's script for another take.
    pub fn open(
        &mut self,
        performance: Performance,
        target: ClipRef,
        linked_id: Option<String>,
        voices: &[Profile],
    ) -> Task<Message> {
        *self = Self {
            ready: self.ready,
            linked_id,
            target: Some(target),
            words: text_editor::Content::with_text(&performance.plain_text()),
            performance,
            mode: Mode::Direct,
            ..Self::new()
        };
        self.refresh();
        self.voices_changed(voices)
    }

    pub fn relink(&mut self, id: Option<String>, voices: &[Profile]) -> Task<Message> {
        self.linked_id = id;
        self.voice = None;
        self.voices_changed(voices)
    }

    pub fn voices_changed(&mut self, voices: &[Profile]) -> Task<Message> {
        let selected = self
            .linked_id
            .as_ref()
            .or_else(|| self.voice.as_ref().map(|voice| &voice.id));
        self.voice = match selected {
            Some(id) => voices.iter().find(|voice| &voice.id == id).cloned(),
            None if self.target.is_none() => voices.first().cloned(),
            None => None,
        };
        self.check()
    }

    /// The take for the list of work, while there is something to say about it.
    pub fn activity(&self) -> Option<Row> {
        let what = if self.target.is_some() {
            "Take for a clip"
        } else {
            "Narration take"
        };
        let cancel = crate::Message::Narration(Message::Cancel);
        let row = match &self.take {
            Take::Empty | Take::Canceled => return None,
            Take::Ready(_) if self.settled => return None,
            Take::Queuing | Take::Generating(_) | Take::Fetching => {
                Row::new(Status::Running, what, self.stage).offer("Cancel", cancel)
            }
            Take::Downloading(model) => Row::new(
                Status::Running,
                what,
                format!("Downloading {}", model.display_name),
            ),
            Take::NeedsModel(model) => Row::new(
                Status::Waiting,
                what,
                format!("Needs {} first", model.display_name),
            ),
            Take::Ready(_) => Row::new(Status::Ready, what, "Ready to hear and place"),
            Take::Failed(error) => Row::new(Status::Failed, what, error)
                .offer("Retry", crate::Message::Narration(Message::Generate)),
        };
        Some(row.offer("Show", crate::Message::Page(crate::Page::Narration)))
    }

    /// Cancels a generation nobody will wait for, when its project is left.
    pub fn abandon(&self) -> Task<Message> {
        match &self.take {
            Take::Generating(id) => {
                Task::perform(engine::cancel_generation(id.clone()), Message::CancelResult)
            }
            _ => Task::none(),
        }
    }

    pub fn waiting(&self) -> bool {
        matches!(
            self.take,
            Take::Queuing | Take::Fetching | Take::Generating(_) | Take::Downloading(_)
        )
    }

    #[allow(clippy::too_many_lines)]
    pub fn update(
        &mut self,
        message: Message,
        project: &Project,
    ) -> (Task<Message>, Option<Event>) {
        if matches!(message, Message::Progress(_)) {
            self.polling = false;
        }
        let task = match message {
            Message::SentenceTake(preview, timing, fit) => {
                self.fit_target = fit;
                if let (Take::Ready(audio), Some(voice)) = (&self.take, &self.take_voice) {
                    return (
                        Task::none(),
                        Some(Event::SentenceTake {
                            audio: audio.clone(),
                            script: (self.performance.clone(), self.take_direction.clone()),
                            voice: voice.id.clone(),
                            timing,
                            preview,
                        }),
                    );
                }
                Task::none()
            }
            Message::Emphasize => {
                self.style.pitch_semitones = (self.style.pitch_semitones + 2.).min(6.);
                self.apply_style()
            }
            Message::ToggleScript => {
                self.writing = if self.writing == Writing::Script {
                    Writing::Line
                } else {
                    Writing::Script
                };
                Task::none()
            }

            Message::SaveTurn => return (Task::none(), Some(Event::SaveTurn)),
            Message::OpenTurn(id) => return (Task::none(), Some(Event::OpenTurn(id))),
            Message::Reorder(id, index) => return (Task::none(), Some(Event::Reorder(id, index))),
            Message::Role(role, voice) => {
                self.linked_id.clone_from(&role.voice_id);
                self.role = Some(role);
                self.voice = voice;
                self.request = Uuid::new_v4();
                self.take = Take::Empty;
                self.previous = None;
                self.check()
            }
            Message::RoleName(name) => {
                self.role_name = name;
                Task::none()
            }
            Message::NewRole => {
                self.role = None;
                self.role_name.clear();
                self.request = Uuid::new_v4();
                self.take = Take::Empty;
                self.previous = None;
                Task::none()
            }

            Message::PickVoice(voice) => {
                self.request = Uuid::new_v4();
                self.take = Take::Empty;
                self.previous = None;
                self.linked_id = Some(voice.id.clone());
                self.voice = Some(voice);
                self.check()
            }
            Message::Mode(mode) if self.mode == mode => {
                self.direction.open = false;
                Task::none()
            }
            Message::Mode(Mode::Write) => {
                self.mode = Mode::Write;
                self.direction.open = false;
                Task::none()
            }
            Message::Mode(Mode::Direct) => {
                self.sync_words();
                if self.performance.parts.is_empty() {
                    self.notice = Some("Write some narration first.".into());
                    Task::none()
                } else {
                    self.mode = Mode::Direct;
                    self.direction.open = false;
                    self.refresh();
                    self.check()
                }
            }
            Message::Write(action) => {
                if action.is_edit() {
                    self.request = Uuid::new_v4();
                    self.take = Take::Empty;
                    self.previous = None;
                }
                self.words.perform(action);
                Task::none()
            }
            Message::Direct(action) => {
                // The words are fixed here; only moving and selecting get through.
                if !action.is_edit() {
                    self.shown.perform(action);
                    self.read_selection();
                }
                Task::none()
            }
            Message::Emotion(emotion) => {
                self.style.emotion = emotion;
                self.apply_style()
            }
            Message::Pitch(pitch) => {
                self.style.pitch_semitones = pitch;
                Task::none()
            }
            Message::PitchDone => self.apply_style(),
            Message::InsertCue(cue) => {
                let at = self.selection.1;
                self.edit(|p| p.insert_cue(at, cue), at, at)
            }
            Message::RemoveCue => match self.cue {
                Some(index) => {
                    let (a, b) = self.selection;
                    self.edit(|p| p.remove_cue(index), a, b)
                }
                None => Task::none(),
            },
            Message::Unsupported(result) => {
                self.unsupported = result.unwrap_or_default();
                Task::none()
            }
            Message::Generate => self.generate(project),
            Message::Directing(message) => return self.directing(message, project),
            Message::Limits(result) => {
                self.limits = result.ok();
                Task::none()
            }

            Message::Restore => {
                if let Some(audio) = self.previous.take() {
                    self.take = Take::Ready(audio);
                }
                Task::none()
            }
            Message::Cancel => {
                self.request = Uuid::new_v4();
                match std::mem::replace(&mut self.take, Take::Canceled) {
                    Take::Generating(id) => {
                        Task::perform(engine::cancel_generation(id), Message::CancelResult)
                    }
                    _ => Task::none(),
                }
            }
            Message::CancelResult(result) => {
                if let Err(error) = result {
                    self.notice =
                        Some(format!("Take detached. Cancellation unconfirmed · {error}"));
                }
                Task::none()
            }
            Message::Queued(Ok(id)) => {
                self.take = Take::Generating(id);
                Task::none()
            }
            Message::Queued(Err(GenerateError::Missing(model))) => {
                self.take = Take::NeedsModel(model);
                Task::none()
            }
            Message::Queued(Err(GenerateError::Failed(error)))
            | Message::Progress(Err(error))
            | Message::Downloaded(Err(error))
            | Message::DownloadStarted(Err(error))
            | Message::Audio(Err(error)) => {
                self.take = Take::Failed(error);
                Task::none()
            }
            Message::Download => match &self.take {
                Take::NeedsModel(model) => {
                    let name = model.model_name.clone();
                    self.take = Take::Downloading(model.clone());
                    Task::perform(engine::download(name), Message::DownloadStarted)
                }
                _ => Task::none(),
            },
            Message::Tick if self.polling => Task::none(),
            Message::Tick => match &self.take {
                Take::Generating(id) => {
                    self.polling = true;
                    Task::perform(engine::generation(id.clone()), Message::Progress)
                }
                Take::Downloading(model) => Task::perform(
                    engine::downloaded(model.model_name.clone()),
                    Message::Downloaded,
                ),
                _ => Task::none(),
            },
            Message::Progress(Ok(generation)) => match (&self.take, generation.status.as_str()) {
                (Take::Generating(id), "completed") => {
                    let audio = engine::audio(id.clone());
                    self.take = Take::Fetching;
                    Task::perform(audio, Message::Audio)
                }
                (Take::Generating(_), "cancelled" | "canceled") => {
                    self.take = Take::Canceled;
                    Task::none()
                }
                (Take::Generating(_), "failed") => {
                    self.take = Take::Failed(
                        generation
                            .error
                            .unwrap_or_else(|| "The take failed.".into()),
                    );
                    Task::none()
                }
                (Take::Generating(_), status) => {
                    self.stage = match status {
                        "queued" | "pending" => "Queued",
                        "loading" | "loading_model" => "Loading voice engine",
                        _ => "Synthesizing",
                    };
                    Task::none()
                }
                _ => Task::none(),
            },
            Message::Downloaded(Ok(true)) => {
                self.request = Uuid::new_v4();
                self.take = Take::Empty;
                self.previous = None;
                self.generate(project)
            }
            Message::CancelEdit
            | Message::Stop
            | Message::BrowseVoices
            | Message::Dialogue(_)
            | Message::Downloaded(Ok(false))
            | Message::DownloadStarted(Ok(())) => Task::none(),
            Message::Audio(Ok(bytes)) => {
                let Some(duration) = take_duration(&bytes) else {
                    self.take = Take::Failed("The engine returned unreadable audio.".into());
                    return (Task::none(), None);
                };
                self.duration = duration;
                let audio = Arc::new(bytes);
                self.take = Take::Ready(audio.clone());
                return (Task::none(), Some(Event::Preview(audio)));
            }
            Message::Preview => {
                if let Take::Ready(audio) = &self.take {
                    return (Task::none(), Some(Event::Preview(audio.clone())));
                }
                Task::none()
            }
            Message::Place => {
                if let (Take::Ready(audio), Some(voice)) = (&self.take, &self.take_voice) {
                    let event = Event::Place {
                        audio: audio.clone(),
                        performance: (self.performance.clone(), self.take_direction.clone()),
                        voice: voice.clone(),
                    };
                    return (Task::none(), Some(event));
                }
                Task::none()
            }
        };
        (task, None)
    }

    pub fn generated(&self) -> Option<((Performance, Direction), Profile)> {
        let said = (self.performance.clone(), self.take_direction.clone());
        Some((said, self.take_voice.clone()?))
    }
    pub fn placed(&mut self, target: ClipRef) {
        self.target = Some(target);
        self.settled = true;
        self.notice = Some("On the timeline. Select the speaker lane to adjust its sound.".into());
    }

    fn sync_words(&mut self) {
        let words = self.words.text();
        let words = words.trim_end_matches('\n').replace("\r\n", "\n");
        if words != self.performance.plain_text() {
            let delivery = self.performance.delivery.take();
            self.performance = if words.trim().is_empty() {
                Performance::default()
            } else {
                Performance::from_text(&words)
            };
            self.performance.delivery = delivery;
            self.request = Uuid::new_v4();
            self.take = Take::Empty;
            self.previous = None;
        }
    }

    fn has_marks(&self) -> bool {
        self.performance.parts.iter().any(|part| match part {
            Part::Cue { .. } => true,
            Part::Text { style, .. } => *style != Style::default(),
        })
    }

    fn refresh(&mut self) {
        self.script = Script::new(&self.performance);
        self.marks = self.script.line_marks();
        self.shown = text_editor::Content::with_text(&self.script.text);
        self.select(0, 0);
    }

    fn select(&mut self, start: usize, end: usize) {
        let at = |words| {
            let (line, column) = script::position(&self.script.text, self.script.shown_at(words));
            text_editor::Position { line, column }
        };
        self.shown.move_to(text_editor::Cursor {
            position: at(end),
            selection: (start != end).then(|| at(start)),
        });
        self.read_selection();
    }

    fn read_selection(&mut self) {
        let cursor = self.shown.cursor();
        let offset =
            |p: text_editor::Position| script::shown_offset(&self.script.text, p.line, p.column);
        let a = offset(cursor.position);
        let b = cursor.selection.map_or(a, offset);
        let (low, high) = (a.min(b), a.max(b));
        self.cue = self.script.cue_at(low..high);
        self.selection = script::snap_to_words(
            &self.performance.plain_text(),
            self.script.words_offset(low),
            self.script.words_offset(high),
        );
        self.style = self.style_at(self.selection.0);
    }

    fn style_at(&self, at: usize) -> Style {
        let mut seen = 0;
        for part in &self.performance.parts {
            if let Part::Text { text, style } = part {
                seen += text.chars().count();
                if at < seen {
                    return *style;
                }
            }
        }
        Style::default()
    }

    fn apply_style(&mut self) -> Task<Message> {
        let (start, end) = self.selection;
        if start == end {
            self.notice = Some("Select some words to give them a feeling or pitch.".into());
            return Task::none();
        }
        let style = self.style;
        self.edit(|p| p.style_range(start, end, style), start, end)
    }

    fn edit(
        &mut self,
        change: impl FnOnce(&mut Performance) -> Result<(), cueframe_core::EditError>,
        start: usize,
        end: usize,
    ) -> Task<Message> {
        match change(&mut self.performance) {
            Ok(()) => {
                self.notice = None;
                self.request = Uuid::new_v4();
                self.take = Take::Empty;
                self.previous = None;
                self.refresh();
                self.select(start, end);
                self.check()
            }
            Err(error) => {
                self.notice = Some(error.to_string());
                Task::none()
            }
        }
    }

    /// Asks the engine which marks the chosen voice cannot perform.
    fn check(&self) -> Task<Message> {
        match &self.voice {
            Some(voice) if self.ready => {
                let known = self.limits.as_ref().is_some_and(|(id, _)| *id == voice.id);
                let limits = (!known)
                    .then(|| Task::perform(direction::limits(voice.clone()), Message::Limits));
                // The delivery answers for itself in its own panel.
                let marks = Performance {
                    parts: self.performance.parts.clone(),
                    delivery: None,
                };
                let marks = (!marks.parts.is_empty()).then(|| {
                    Task::perform(
                        engine::unsupported(voice.clone(), marks),
                        Message::Unsupported,
                    )
                });
                Task::batch(limits.into_iter().chain(marks))
            }
            _ => Task::none(),
        }
    }

    /// Who the line being written is for, once they are in the project.
    fn speaker_id(&self, project: &Project) -> Option<Uuid> {
        if let Some(target) = self.target {
            let clips = &project.track(target.track).ok()?.clips;
            return clips.iter().find(|clip| clip.id == target.clip)?.speaker_id;
        }
        match &self.voice {
            Some(voice) => Some(self.speaker(project, voice).id),
            None => self.role.as_ref().map(|role| role.id),
        }
    }

    fn directing(
        &mut self,
        message: direction::Message,
        project: &Project,
    ) -> (Task<Message>, Option<Event>) {
        if self.mode == Mode::Write && matches!(message, direction::Message::Listen) {
            self.sync_words();
        }
        let line = (&self.performance, self.speaker_id(project));
        let (task, ask) = self
            .direction
            .update(message, project, line, self.voice.as_ref());
        let event = match ask {
            direction::Ask::Nothing => None,
            direction::Ask::Command(command) => Some(Event::Command(command)),
            direction::Ask::Play(audio) => Some(Event::Preview(audio)),
            direction::Ask::Own(delivery) => {
                self.direction.delivered();
                if self.performance.delivery != delivery {
                    self.performance.delivery = delivery;
                    self.request = Uuid::new_v4();
                    self.take = Take::Empty;
                    self.previous = None;
                }
                None
            }
        };
        (task.map(Message::Directing), event)
    }

    fn generate(&mut self, project: &Project) -> Task<Message> {
        if self.mode == Mode::Write {
            self.sync_words();
        }
        let Some(voice) = self.voice.clone() else {
            self.notice = Some("Add a voice first, under Voices.".into());
            return Task::none();
        };
        if let Err(error) = self.performance.validate() {
            self.notice = Some(error.to_string());
            return Task::none();
        }
        self.notice = None;
        self.settled = false;
        self.take_voice = Some(voice.clone());
        self.take_direction = project.direction(&self.performance, self.speaker_id(project));
        self.request = Uuid::new_v4();
        if let Take::Ready(audio) = &self.take {
            self.previous = Some(audio.clone());
        }
        self.polling = false;
        self.started = std::time::Instant::now();
        self.stage = "Queued";
        self.take = Take::Queuing;
        Task::perform(
            engine::generate(voice, self.take_direction.sent(&self.performance)),
            Message::Queued,
        )
    }

    fn modes(&self) -> Element<'_, Message> {
        row![
            button(text("Write").size(13).width(Length::Fill).center())
                .width(Length::Fill)
                .padding([6, 14])
                .style(style::chip(
                    !self.direction.open && self.mode == Mode::Write
                ))
                .on_press(Message::Mode(Mode::Write)),
            button(text("Direct").size(13).width(Length::Fill).center())
                .width(Length::Fill)
                .padding([6, 14])
                .style(style::chip(
                    !self.direction.open && self.mode == Mode::Direct
                ))
                .on_press(Message::Mode(Mode::Direct)),
        ]
        .spacing(4)
        .into()
    }

    pub fn speaker(&self, project: &Project, voice: &Profile) -> Speaker {
        if self.writing == Writing::Script {
            if let Some(role) = &self.role {
                return role.clone();
            }
            if !self.role_name.trim().is_empty() {
                return project.speaker_for_take(self.role_name.trim(), &voice.id);
            }
        }
        project.speaker_for_take(&voice.name, &voice.id)
    }

    fn destination(&self, project: &Project, playhead: u64) -> String {
        let Some(voice) = &self.voice else {
            return "Choose a voice in Browse".into();
        };
        let duration = (self.duration * 1e6) as u64;
        let (action, name, lane, start) = if let Some(target) = self.target {
            let Ok(track) = project.track(target.track) else {
                return "Original track missing".into();
            };
            let Some(clip) = track.clips.iter().find(|clip| clip.id == target.clip) else {
                return "Original clip missing".into();
            };
            ("Replace", track.name.clone(), Some(track), clip.start_us)
        } else {
            let role = self.speaker(project, voice);
            let lane = project
                .tracks
                .iter()
                .find(|track| track.speaker_id == Some(role.id));
            let name = lane.map_or(role.name, |track| track.name.clone());
            ("New", name, lane, playhead)
        };
        let mut placement = format!("{action} · {name} · {}", style::time(start));
        if let Some(lane) = lane
            && let Some(next) = lane
                .clips
                .iter()
                .filter(|clip| {
                    clip.end_us() > start && self.target.is_none_or(|target| target.clip != clip.id)
                })
                .min_by_key(|clip| clip.start_us)
        {
            let gap = next.start_us.saturating_sub(start);
            if self.target.is_none()
                && (gap == 0 || matches!(self.take, Take::Ready(_)) && duration > gap)
            {
                placement = format!("{name} occupied · append at {}", style::time(lane.end_us()));
            } else {
                use std::fmt::Write;
                let _ = write!(placement, " · {:.1} s free", gap as f32 / 1e6);
            }
        }
        placement
    }

    fn title(&self, project: &Project, playhead: u64) -> Element<'_, Message> {
        let control = if self.target.is_some() {
            button(text("Cancel edit").size(12))
                .style(style::ghost)
                .on_press(Message::CancelEdit)
        } else {
            button(text("Script").size(12))
                .style(style::chip(self.writing == Writing::Script))
                .on_press(Message::ToggleScript)
        };
        let direction = button(text("How it's said").size(12))
            .style(style::chip(self.direction.open))
            .on_press(Message::Directing(direction::Message::Toggle));
        row![
            container(style::label(self.destination(project, playhead))).width(Length::Fill),
            direction,
            control
        ]
        .align_y(Alignment::Center)
        .spacing(6)
        .into()
    }

    fn unavailable(&self) -> Option<&'static str> {
        if !self.ready {
            Some("Voice engine unavailable. Check Settings.")
        } else if self.voice.is_none() {
            Some("Browse to choose a voice.")
        } else if self.words.text().trim().is_empty() {
            Some("Write a line to generate audio.")
        } else {
            None
        }
    }

    pub fn view<'a>(
        &'a self,
        voices: &'a [Profile],
        project: &'a Project,
        queue: &'a crate::dialogue::Queue,
        stacked: bool,
        playhead: u64,
    ) -> Element<'a, Message> {
        let cast = &project.cast;
        let voice = row![
            text("Voice").size(13).color(style::MUTED),
            pick_list(voices, self.voice.clone(), Message::PickVoice)
                .placeholder(if self.target.is_some() {
                    "Choose a voice to relink"
                } else {
                    "Add a voice under Voices"
                })
                .width(Length::Fill),
            button("Browse")
                .style(style::nav(false))
                .on_press(Message::BrowseVoices),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let editor: Element<'_, Message> = match self.mode {
            Mode::Write => text_editor(&self.words)
                .placeholder("Write what the narrator says…")
                .on_action(Message::Write)
                .key_binding(turn_shortcut)
                .height(Length::Fill)
                .padding(18)
                .size(17)
                .style(style::editor)
                .into(),
            Mode::Direct => text_editor(&self.shown)
                .on_action(Message::Direct)
                .key_binding(turn_shortcut)
                .height(Length::Fill)
                .padding(18)
                .size(17)
                .style(style::editor)
                .highlight_with::<script::Marks>(self.marks.clone(), mark_format)
                .into(),
        };
        let hint = match self.mode {
            Mode::Write if self.has_marks() => {
                "Changing the words clears the cues and feelings set in Direct."
            }
            Mode::Write => "Write the words, then Direct to add cues, feelings and pitch.",
            Mode::Direct => {
                "Select words to give them a feeling or pitch. Click between words to add a cue."
            }
        };
        // While open, “How it's said” takes the editor's place.
        let directing = self.direction.open;
        let mut main = column![self.modes(), voice, self.title(project, playhead)].spacing(10);
        if self.writing == Writing::Script && self.target.is_none() {
            main = main.push(self.speaker_picker(voices, cast));
        }
        if directing {
            let line = (self.performance.delivery.as_ref(), self.speaker_id(project));
            let voice = (self.limits.as_ref(), self.voice.as_ref(), self.ready);
            let panel = self.direction.view(project, line, voice);
            main = main.push(panel.map(Message::Directing));
        } else {
            main = main.push(editor).push(style::label(hint));
            if self.mode == Mode::Direct {
                main = main.push(self.direction());
            }
        }
        if let Some(notice) = &self.notice {
            main = main.push(text(notice).size(13).color(style::WARNING));
        }
        let script = container(main).padding(18).width(Length::Fill);
        if self.sentence.is_some() {
            let script = script.height(if directing {
                Length::Shrink
            } else {
                580.into()
            });
            return iced::widget::scrollable(column![script, self.take_panel(project, queue)])
                .into();
        }
        let script = script.height(if directing {
            Length::Shrink
        } else if self.mode == Mode::Direct {
            560.into()
        } else if self.writing == Writing::Script {
            410.into()
        } else {
            330.into()
        });
        let script = iced::widget::scrollable(script).height(Length::Fill);
        let body: Element<'_, Message> = if self.writing == Writing::Script {
            let turns = container(self.script_panel(project, queue)).padding(12);
            if stacked {
                iced::widget::scrollable(column![container(script).height(410), turns.height(320)])
                    .height(Length::Fill)
                    .into()
            } else {
                row![script, turns.width(320)].into()
            }
        } else {
            script.into()
        };
        column![body, self.compact_actions(project)].into()
    }

    fn compact_actions(&self, project: &Project) -> Element<'_, Message> {
        let ready = matches!(self.take, Take::Ready(_));
        let generate = if matches!(self.take, Take::Failed(_) | Take::Canceled) {
            "Retry"
        } else {
            "Generate"
        };
        let preview = if self.playing {
            ("Stop", Message::Stop)
        } else {
            ("Listen", Message::Preview)
        };
        let place = if self.target.is_some() {
            "Replace"
        } else {
            "Place"
        };
        container(
            column![
                self.take_status(),
                row![
                    button(text(generate).size(13))
                        .style(if ready { style::ghost } else { style::primary })
                        .on_press_maybe(
                            (self.unavailable().is_none() && !self.waiting())
                                .then_some(Message::Generate)
                        ),
                    button(text(preview.0).size(13))
                        .style(style::ghost)
                        .on_press_maybe(ready.then_some(preview.1)),
                    button(text(place).size(13))
                        .style(if ready { style::primary } else { style::ghost })
                        .on_press_maybe(ready.then_some(Message::Place)),
                ]
                .push(
                    (self.writing == Writing::Script && self.target.is_none()).then(|| {
                        let start = crate::dialogue::Message::Generate;
                        button(text("Generate script").size(13))
                            .style(style::ghost)
                            .on_press_maybe(
                                (self.ready && !project.turns.is_empty())
                                    .then_some(Message::Dialogue(start)),
                            )
                    })
                )
                .spacing(8)
            ]
            .spacing(6),
        )
        .width(Length::Fill)
        .padding([8, 16])
        .style(style::panel)
        .into()
    }

    pub fn save_turn(&mut self, project: &mut Project) -> Result<(), cueframe_core::EditError> {
        if self.target.is_some() {
            return Err(cueframe_core::EditError::Invalid(
                "Start a new narration to add a turn.".into(),
            ));
        }
        if self.mode == Mode::Write {
            self.sync_words();
        }
        self.performance.validate()?;
        let role = if let Some(role) = &self.role {
            let mut role = role.clone();
            if let Some(voice) = &self.voice {
                role.voice_id = Some(voice.id.clone());
            }
            role
        } else {
            let name = self.role_name.trim();
            if let Some(voice) = &self.voice {
                project
                    .speaker_for_take(if name.is_empty() { &voice.name } else { name }, &voice.id)
            } else {
                project
                    .cast
                    .iter()
                    .find(|role| role.name == name && role.voice_id.is_none())
                    .cloned()
                    .unwrap_or_else(|| Speaker::new(name.into(), None))
            }
        };
        let speaker_id = role.id;
        project.set_speaker(role)?;
        let performance = self.performance.clone();
        let command = match self.turn {
            Some(turn) => Command::EditTurn {
                turn,
                speaker_id,
                performance,
            },
            None => Command::AddTurn {
                speaker_id,
                performance,
                id: None,
            },
        };
        project.apply(command)?;
        *self = Self {
            ready: self.ready,
            writing: Writing::Script,
            voice: self.voice.take(),
            ..Self::new()
        };
        Ok(())
    }

    pub fn open_turn(&mut self, id: Uuid, project: &Project, voices: &[Profile]) -> Task<Message> {
        let Some(line) = project.turns.iter().find(|line| line.id == id) else {
            return Task::none();
        };
        let Some(role) = project.cast.iter().find(|role| role.id == line.speaker_id) else {
            return Task::none();
        };
        if self.mode == Mode::Write {
            self.sync_words();
        }
        if !self.performance.parts.is_empty() {
            self.notice = Some("Save the current turn before opening another.".into());
            return Task::none();
        }
        *self = Self {
            ready: self.ready,
            writing: Writing::Script,
            turn: Some(id),
            role: Some(role.clone()),
            linked_id: role.voice_id.clone(),
            words: text_editor::Content::with_text(&line.performance.plain_text()),
            performance: line.performance.clone(),
            ..Self::new()
        };
        self.refresh();
        self.voices_changed(voices)
    }

    fn script_panel<'a>(
        &'a self,
        project: &'a Project,
        queue: &'a crate::dialogue::Queue,
    ) -> Element<'a, Message> {
        if self.target.is_some() {
            return style::label("Choose New narration to write dialogue.");
        }
        let mut lines = column![].spacing(6);
        for (index, line) in project.turns.iter().enumerate() {
            let Some(role) = project.cast.iter().find(|role| role.id == line.speaker_id) else {
                continue;
            };
            let id = line.id;
            let move_to = move |index| Message::Reorder(id, index);
            lines = lines.push(
                container(
                    column![
                        row![
                            button(text(&role.name).size(13))
                                .style(style::chip(self.turn == Some(id)))
                                .on_press(Message::OpenTurn(id)),
                            Space::new().width(Length::Fill),
                            button("↑")
                                .style(style::ghost)
                                .on_press_maybe(index.checked_sub(1).map(move_to)),
                            button("↓").style(style::ghost).on_press_maybe(
                                (index + 1 < project.turns.len()).then(|| move_to(index + 1))
                            )
                        ]
                        .align_y(Alignment::Center),
                        text(Script::new(&line.performance).text).size(14),
                    ]
                    .push(line.original.as_ref().map(|original| {
                        style::label(if line.is_untranslated() {
                            "Not translated yet · the original take plays".to_owned()
                        } else {
                            format!("Original: {}", original.plain_text())
                        })
                    }))
                    .push(
                        queue
                            .controls(
                                id,
                                project
                                    .turn_clip(id)
                                    .map(|(_, clip)| project.outdated(clip)),
                            )
                            .map(Message::Dialogue),
                    )
                    .spacing(6),
                )
                .padding(8)
                .style(style::card),
            );
        }
        column![
            row![
                style::heading("Script"),
                Space::new().width(Length::Fill),
                button(if self.turn.is_some() {
                    "Save turn"
                } else {
                    "Add turn"
                })
                .style(style::primary)
                .on_press(Message::SaveTurn)
            ],
            style::label("⌘/Ctrl + Enter to save · Select a name to edit"),
            iced::widget::scrollable(lines).height(Length::Fill)
        ]
        .spacing(8)
        .height(Length::Fill)
        .into()
    }

    fn speaker_picker<'a>(
        &'a self,
        voices: &'a [Profile],
        cast: &'a [Speaker],
    ) -> Element<'a, Message> {
        let mut roles = row![style::label("Speaker")]
            .spacing(8)
            .align_y(Alignment::Center);
        if !cast.is_empty() {
            roles = roles.push(
                pick_list(cast, self.role.clone(), move |role: Speaker| {
                    let profile = voices
                        .iter()
                        .find(|profile| Some(&profile.id) == role.voice_id.as_ref())
                        .cloned();
                    Message::Role(role, profile)
                })
                .placeholder("Choose speaker")
                .width(Length::Fill),
            );
        }
        roles = if self.role.is_some() {
            roles.push(
                button("New speaker")
                    .style(style::ghost)
                    .on_press(Message::NewRole),
            )
        } else {
            roles.push(
                text_input("New speaker", &self.role_name)
                    .padding(8)
                    .on_input(Message::RoleName),
            )
        };
        roles.into()
    }

    fn direction(&self) -> Element<'_, Message> {
        let picked = self.selection.0 < self.selection.1;
        let feelings = EMOTIONS.iter().fold(row![].spacing(6), |r, &emotion| {
            r.push(
                button(text(format!("{emotion:?}")).size(12))
                    .padding([4, 10])
                    .style(style::chip(picked && self.style.emotion == emotion))
                    .on_press_maybe(picked.then_some(Message::Emotion(emotion))),
            )
        });
        let pitch = row![
            button(text("Emphasize").size(12))
                .style(style::ghost)
                .on_press_maybe(picked.then_some(Message::Emphasize)),
            slider(-6.0..=6.0, self.style.pitch_semitones, Message::Pitch)
                .step(0.5_f32)
                .on_release(Message::PitchDone)
                .width(Length::Fill),
            text(format!("{:+.1} semitones", self.style.pitch_semitones)).size(12),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let mut cues = CUES.iter().fold(row![].spacing(6), |r, &cue| {
            r.push(
                button(text(script::cue_name(cue)).size(12))
                    .padding([4, 10])
                    .style(style::chip(false))
                    .on_press(Message::InsertCue(cue)),
            )
        });
        if self.cue.is_some() {
            cues = cues.push(
                button(text("Remove cue").size(12))
                    .padding([4, 10])
                    .style(button::danger)
                    .on_press(Message::RemoveCue),
            );
        }
        let line = |name, content: Element<'static, Message>| {
            row![text(name).size(12).color(style::MUTED).width(64), content]
                .align_y(Alignment::Center)
        };
        let mut rows = column![
            line("Feeling", feelings.wrap().into()),
            line("Pitch", pitch.into()),
            line("Cue", cues.wrap().into()),
        ]
        .spacing(12);
        if !self.unsupported.is_empty() {
            rows = rows.push(
                text(format!(
                    "This voice can't perform: {}. Those marks are skipped or become pauses.",
                    self.unsupported.join(", ")
                ))
                .size(12)
                .color(style::WARNING),
            );
        }
        container(rows)
            .padding(14)
            .width(Length::Fill)
            .style(style::card)
            .into()
    }

    fn take_status(&self) -> Element<'_, Message> {
        match &self.take {
            Take::Empty => style::label(self.unavailable().unwrap_or("Ready to generate")),
            Take::Queuing | Take::Generating(_) | Take::Fetching => {
                let stage = if matches!(self.take, Take::Fetching) {
                    "Receiving audio"
                } else {
                    self.stage
                };
                row![
                    style::label(format!("{stage} · {} s", self.started.elapsed().as_secs())),
                    Space::new().width(Length::Fill),
                    button(
                        text(if matches!(self.take, Take::Generating(_)) {
                            "Cancel"
                        } else {
                            "Detach"
                        })
                        .size(12)
                    )
                    .style(style::ghost)
                    .on_press(Message::Cancel)
                ]
                .align_y(Alignment::Center)
                .into()
            }
            Take::Ready(_) => text(format!(
                "{} · {:.2} s",
                if self.playing {
                    "Playing"
                } else {
                    "Take ready"
                },
                self.duration
            ))
            .size(12)
            .color(style::ACCENT)
            .into(),
            Take::Failed(_) | Take::Canceled => {
                let mut status = column![match &self.take {
                    Take::Failed(error) => text(error).size(12).color(style::DANGER),
                    _ => text("Stopped waiting for this take.").size(12),
                }]
                .spacing(4);
                if self.previous.is_some() {
                    status = status.push(
                        button("Restore last take")
                            .style(style::ghost)
                            .on_press(Message::Restore),
                    );
                }
                status.into()
            }
            Take::Downloading(model) => style::label(format!(
                "Downloading {}. This happens once.",
                model.display_name
            )),
            Take::NeedsModel(model) => column![
                text(format!(
                    "This voice needs {} on this computer first.",
                    model.display_name
                ))
                .size(12),
                button(
                    text(match model.size_mb {
                        Some(mb) => format!("Download ({:.1} GB)", mb / 1024.0),
                        None => "Download".into(),
                    })
                    .size(13)
                )
                .style(style::ghost)
                .on_press(Message::Download),
            ]
            .spacing(8)
            .into(),
        }
    }

    fn take_panel<'a>(
        &'a self,
        project: &'a Project,
        queue: &'a crate::dialogue::Queue,
    ) -> Element<'a, Message> {
        let ready = matches!(self.take, Take::Ready(_));
        let busy = self.waiting();
        let generate = if matches!(self.take, Take::Failed(_) | Take::Canceled) {
            "Retry"
        } else {
            "Generate"
        };
        let status = self.take_status();
        if let Some(sentence) = &self.sentence {
            use cueframe_core::TurnTiming;
            let target = sentence.end_us - sentence.start_us;
            let fit = |label, preview, duration| {
                button(text(label).size(12))
                    .style(style::ghost)
                    .on_press_maybe(ready.then_some(Message::SentenceTake(
                        preview,
                        TurnTiming::Keep,
                        Some(duration),
                    )))
            };
            let action = |label, preview, timing| {
                button(text(label).size(12))
                    .style(style::ghost)
                    .on_press_maybe(ready.then_some(Message::SentenceTake(preview, timing, None)))
            };
            return container(
                column![
                    style::heading("Retake"),
                    style::label(format!(
                        "{} – {}",
                        style::time(sentence.start_us),
                        style::time(sentence.end_us)
                    )),
                    button(generate)
                        .style(style::primary)
                        .on_press_maybe((!busy && self.ready).then_some(Message::Generate)),
                    status,
                    style::label(format!(
                        "Target {:.2} s · Fit 0.90–1.10×",
                        target as f64 / 1e6
                    )),
                    row![
                        fit("Preview fit", true, target),
                        fit("Fit selection", false, target)
                    ]
                    .spacing(4),
                    project.scene_at(sentence.start_us).map(|scene| {
                        let remaining = scene.end_us - sentence.start_us;
                        row![
                            fit("Preview scene", true, remaining),
                            fit("Fit scene", false, remaining)
                        ]
                        .spacing(4)
                    }),
                    style::label("Keep later clips in place. Longer takes need enough room."),
                    row![
                        action("Listen in context", true, TurnTiming::Keep),
                        action("Keep timing", false, TurnTiming::Keep)
                    ],
                    style::label("Move later clips on this lane by the length change."),
                    row![
                        action("Listen in context", true, TurnTiming::Ripple),
                        action("Ripple lane", false, TurnTiming::Ripple)
                    ]
                ]
                .spacing(10),
            )
            .width(320)
            .padding(16)
            .style(style::panel)
            .into();
        }
        self.script_panel(project, queue)
    }
}

// The highlighter API hands the mark by reference.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn mark_format(mark: &Mark, _theme: &Theme) -> Format<Font> {
    let color = match mark {
        Mark::Cue => style::ACCENT,
        Mark::Pitch => color!(0xb4_9c_f4),
        Mark::Emotion(emotion) => match emotion {
            Emotion::Happy | Emotion::Excited => color!(0xf2_c3_4e),
            Emotion::Sad | Emotion::Calm => color!(0x6f_a8_f2),
            Emotion::Angry => color!(0xef_6b_5f),
            Emotion::Surprised => color!(0xf0_8f_c4),
            Emotion::Sarcastic => color!(0xd3_9a_6a),
            Emotion::Whisper => color!(0xa9_b4_ba),
            Emotion::Neutral => {
                return Format {
                    color: None,
                    font: None,
                };
            }
        },
    };
    Format {
        color: Some(color),
        font: matches!(mark, Mark::Cue).then_some(style::BOLD),
    }
}

fn turn_shortcut(press: text_editor::KeyPress) -> Option<text_editor::Binding<Message>> {
    if press.modifiers.command()
        && let iced::keyboard::Key::Character(key) = &press.key
    {
        match key.as_str() {
            "1" => return Some(text_editor::Binding::Custom(Message::Mode(Mode::Write))),
            "2" => return Some(text_editor::Binding::Custom(Message::Mode(Mode::Direct))),
            _ => {}
        }
    }
    if matches!(press.status, text_editor::Status::Focused { .. })
        && press.modifiers.command()
        && press.key == iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter)
    {
        Some(text_editor::Binding::Custom(Message::SaveTurn))
    } else {
        text_editor::Binding::from_key_press(press)
    }
}

#[cfg(test)]
mod dialogue_tests {
    use super::*;

    #[test]
    fn offline_script_keeps_cues_and_unfinished_words_when_speakers_change() {
        let mut project = Project::new("Dialogue");
        let mut editor = Narration::new();
        for (role, words) in [("A", "Hello"), ("B", "Hi"), ("A", "Welcome")] {
            editor.role_name = role.into();
            editor.words = text_editor::Content::with_text(words);
            editor.save_turn(&mut project).unwrap();
        }
        assert_eq!(project.cast.len(), 2);
        let first = project.turns[0].id;
        let last = project.turns[2].clone();
        let _ = editor.open_turn(first, &project, &[]);
        editor.words = text_editor::Content::with_text("Hello again");
        let _ = editor.update(Message::Mode(Mode::Direct), &project);
        let _ = editor.update(Message::InsertCue(Cue::Breath), &project);
        let _ = editor.update(Message::Role(project.cast[1].clone(), None), &project);
        editor.save_turn(&mut project).unwrap();
        project
            .apply(Command::ReorderTurn {
                turn: first,
                index: 1,
            })
            .unwrap();
        let reopened = Project::from_json(&project.to_json().unwrap()).unwrap();
        assert_eq!(reopened.turns[1].speaker_id, project.cast[1].id);
        assert_eq!(reopened.turns[1].performance.plain_text(), "Hello again");
        assert!(
            reopened.turns[1]
                .performance
                .parts
                .iter()
                .any(|part| matches!(part, Part::Cue { cue: Cue::Breath }))
        );
        assert_eq!(last, reopened.turns[2]);
        assert_eq!(reopened.assets.len(), 0);
    }
}

#[cfg(test)]
mod generation_tests {
    use super::*;
    #[test]
    fn delayed_engine_results_cannot_replace_a_retry_or_a_new_project() {
        let mut studio =
            crate::Studio::with_session(crate::session::Session::in_memory(Project::new("Cold")));
        let project = studio.session.project().clone();
        let editor = &mut studio.narration;
        editor.ready = true;
        editor.voice = Some(Profile {
            id: "voice".into(),
            name: "Ryan".into(),
            language: "en".into(),
            voice_type: "preset".into(),
            preset_voice_id: None,
        });
        editor.words = text_editor::Content::with_text("Look north.");
        let _ = editor.update(Message::Generate, &project);
        let first = editor.request;
        let _ = editor.update(Message::Queued(Ok("one".into())), &project);
        for status in ["loading", "generating"] {
            let _ = editor.update(
                Message::Progress(Ok(engine::Generation {
                    status: status.into(),
                    error: None,
                })),
                &project,
            );
            assert!(editor.waiting());
        }
        let _ = editor.update(Message::Cancel, &project);
        assert!(!editor.waiting());
        let _ = editor.update(Message::Generate, &project);
        assert_ne!(first, editor.request);
        let audio = crate::record::Recording {
            samples: vec![0.1; 8000],
            rate: 8000,
        }
        .wav_bytes()
        .unwrap();
        let _ = studio.handle(crate::Message::NarrationResult(
            first,
            Message::Audio(Ok(audio.clone())),
        ));
        assert!(studio.narration.waiting());
        let second = studio.narration.request;
        studio.page = crate::Page::Media;
        let _ = studio.handle(crate::Message::NarrationResult(
            second,
            Message::Audio(Ok(audio.clone())),
        ));
        assert!(!studio.narration.playing);
        assert_eq!(studio.narration.duration, 1.);
        let _ = studio
            .narration
            .update(Message::Generate, studio.session.project());
        let _ = studio
            .narration
            .update(Message::Audio(Ok(vec![])), studio.session.project());
        assert!(matches!(studio.narration.take, Take::Failed(_)));
        let _ = studio
            .narration
            .update(Message::Restore, studio.session.project());
        assert!(matches!(studio.narration.take, Take::Ready(_)));
        assert_eq!(studio.narration.performance.plain_text(), "Look north.");
        let _ = studio
            .narration
            .update(Message::Generate, studio.session.project());
        let old = studio.narration.request;
        let _ = studio.switch(std::env::temp_dir(), Project::new("Another"));
        let _ = studio.handle(crate::Message::NarrationResult(
            old,
            Message::Audio(Ok(audio)),
        ));
        assert!(matches!(studio.narration.take, Take::Empty));
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    use crate::{Page, Studio, session};
    #[test]
    fn first_take_then_cancel_and_replace_use_the_same_lane() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let mut session = session::Session::in_memory(Project::new("Empty"));
        session.open(dir.clone(), Project::new("North"));
        let mut studio = Studio::with_session(session);
        let voice = Profile {
            id: "one".into(),
            name: "Ryan".into(),
            language: "en".into(),
            voice_type: "preset".into(),
            preset_voice_id: None,
        };
        studio.voices.profiles.push(voice.clone());
        studio.engine = crate::EngineState::Ready;
        studio.narration.ready = true;
        assert!(studio.narration.unavailable().is_some());
        let _ = studio
            .narration
            .update(Message::PickVoice(voice), studio.session.project());
        assert!(studio.narration.unavailable().is_some());
        studio.narration.words = text_editor::Content::with_text("Look north.");
        for _ in 0..2 {
            let _ = studio
                .narration
                .update(Message::ToggleScript, studio.session.project());
        }
        assert!(studio.narration.unavailable().is_none());
        let bytes = crate::record::Recording {
            samples: vec![0.1; 8000],
            rate: 8000,
        }
        .wav_bytes()
        .unwrap();
        let _ = studio
            .narration
            .update(Message::Generate, studio.session.project());
        let _ = studio
            .narration
            .update(Message::Audio(Ok(bytes.clone())), studio.session.project());
        assert!(matches!(
            studio
                .narration
                .update(Message::Preview, studio.session.project())
                .1,
            Some(Event::Preview(_))
        ));
        let _ = studio.narration_update(Message::Stop);
        let _ = studio.narration_update(Message::Place);
        let original = studio.session.project().clone();
        assert_eq!(original.tracks[1].clips.len(), 1);
        assert_eq!(original.tracks[1].name, "Ryan");
        let selected = studio.selected.unwrap();
        let _ = studio.handle(crate::Message::EditNarration);
        let _ = studio.narration_update(Message::CancelEdit);
        assert_eq!(studio.selected, Some(selected));
        assert_eq!(studio.page, Page::Editor);
        assert_eq!(studio.session.project(), &original);
        let _ = studio.handle(crate::Message::EditNarration);
        let _ = studio
            .narration
            .update(Message::Generate, studio.session.project());
        studio.page = Page::Editor;
        let _ = studio.narration_update(Message::Audio(Ok(bytes)));
        assert!(studio.bank.available());
        let _ = studio.narration_update(Message::Place);
        assert_eq!(studio.session.project().tracks.len(), original.tracks.len());
        assert_eq!(studio.session.project().tracks[1].clips.len(), 1);
        assert_eq!(studio.selected, Some(selected));
        assert_ne!(
            studio.clip(selected).unwrap().1.asset_id,
            original.tracks[1].clips[0].asset_id
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
