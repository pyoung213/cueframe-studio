//! Narration: write the words, direct how they are performed, generate a take with a voice,
//! and put it on the Narration track. A narration clip on the timeline opens here again.

use crate::engine::{self, GenerateError, MissingModel, Profile};
use crate::script::{self, Mark, Script};
use crate::style;
use crate::timeline::ClipRef;
use cueframe_core::performance::{Cue, Emotion, Part, Style};
use cueframe_core::{Command, Performance, Project, Speaker};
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
    NeedsModel(MissingModel),
    Downloading(MissingModel),
    Generating(String),
    Ready(Arc<Vec<u8>>),
    Failed(String),
}

pub struct Narration {
    pub ready: bool,
    /// The narration clip being edited, if it was opened from the timeline.
    pub target: Option<ClipRef>,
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
    take: Take,
    notice: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Dialogue(crate::dialogue::Message),
    BrowseVoices,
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
    SentenceTake(bool, cueframe_core::TurnTiming),
    InsertCue(Cue),
    RemoveCue,
    Unsupported(Result<Vec<String>, String>),
    Generate,
    Queued(Result<String, GenerateError>),
    Download,
    DownloadStarted(Result<(), String>),
    Tick,
    Progress(Result<engine::Generation, String>),
    Downloaded(Result<bool, String>),
    Audio(Result<Vec<u8>, String>),
    Preview,
    Place,
    New,
}

/// What the narration page asks of the rest of the app.
pub enum Event {
    SentenceTake {
        audio: Arc<Vec<u8>>,
        script: Performance,
        voice: String,
        timing: cueframe_core::TurnTiming,
        preview: bool,
    },
    SaveTurn,
    OpenTurn(Uuid),
    Reorder(Uuid, usize),
    Preview(Arc<Vec<u8>>),
    Place {
        audio: Arc<Vec<u8>>,
        performance: Performance,
        voice: Profile,
    },
}

impl Narration {
    pub fn new() -> Self {
        Self {
            ready: false,
            target: None,
            sentence: None,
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
            take: Take::Empty,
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

    pub fn waiting(&self) -> bool {
        matches!(self.take, Take::Generating(_) | Take::Downloading(_))
    }

    #[allow(clippy::too_many_lines)]
    pub fn update(&mut self, message: Message) -> (Task<Message>, Option<Event>) {
        let task = match message {
            Message::SentenceTake(preview, timing) => {
                if let (Take::Ready(audio), Some(voice)) = (&self.take, &self.take_voice) {
                    return (
                        Task::none(),
                        Some(Event::SentenceTake {
                            audio: audio.clone(),
                            script: self.performance.clone(),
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
            Message::SaveTurn => return (Task::none(), Some(Event::SaveTurn)),
            Message::OpenTurn(id) => return (Task::none(), Some(Event::OpenTurn(id))),
            Message::Reorder(id, index) => return (Task::none(), Some(Event::Reorder(id, index))),
            Message::Role(role, voice) => {
                self.linked_id.clone_from(&role.voice_id);
                self.role = Some(role);
                self.voice = voice;
                self.request = Uuid::new_v4();
                self.take = Take::Empty;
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
                Task::none()
            }

            Message::PickVoice(voice) => {
                self.request = Uuid::new_v4();
                self.take = Take::Empty;
                self.linked_id = Some(voice.id.clone());
                self.voice = Some(voice);
                self.check()
            }
            Message::Mode(mode) if self.mode == mode => Task::none(),
            Message::Mode(Mode::Write) => {
                self.mode = Mode::Write;
                Task::none()
            }
            Message::Mode(Mode::Direct) => {
                self.sync_words();
                if self.performance.parts.is_empty() {
                    self.notice = Some("Write some narration first.".into());
                    Task::none()
                } else {
                    self.mode = Mode::Direct;
                    self.refresh();
                    self.check()
                }
            }
            Message::Write(action) => {
                if action.is_edit() {
                    self.request = Uuid::new_v4();
                    self.take = Take::Empty;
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
            Message::Generate => self.generate(),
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
            Message::Tick => match &self.take {
                Take::Generating(id) => {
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
                    Task::perform(engine::audio(id.clone()), Message::Audio)
                }
                (Take::Generating(_), "failed") => {
                    self.take = Take::Failed(
                        generation
                            .error
                            .unwrap_or_else(|| "The take failed.".into()),
                    );
                    Task::none()
                }
                _ => Task::none(),
            },
            Message::Downloaded(Ok(true)) => {
                self.request = Uuid::new_v4();
                self.take = Take::Empty;
                self.generate()
            }
            Message::BrowseVoices
            | Message::Dialogue(_)
            | Message::Downloaded(Ok(false))
            | Message::DownloadStarted(Ok(())) => Task::none(),
            Message::Audio(Ok(bytes)) => {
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
                        performance: self.performance.clone(),
                        voice: voice.clone(),
                    };
                    return (Task::none(), Some(event));
                }
                Task::none()
            }
            Message::New => {
                *self = Self {
                    ready: self.ready,
                    voice: self.voice.take(),
                    ..Self::new()
                };
                Task::none()
            }
        };
        (task, None)
    }

    /// Says the take is on the timeline now, as this clip.
    pub fn placed(&mut self, target: ClipRef) {
        self.target = Some(target);
        self.notice = Some("On the timeline. Select the speaker lane to adjust its sound.".into());
    }

    fn sync_words(&mut self) {
        let words = self.words.text();
        let words = words.trim_end_matches('\n').replace("\r\n", "\n");
        if words != self.performance.plain_text() {
            self.performance = if words.trim().is_empty() {
                Performance::default()
            } else {
                Performance::from_text(&words)
            };
            self.request = Uuid::new_v4();
            self.take = Take::Empty;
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
            Some(voice) if self.ready && !self.performance.parts.is_empty() => Task::perform(
                engine::unsupported(voice.clone(), self.performance.clone()),
                Message::Unsupported,
            ),
            _ => Task::none(),
        }
    }

    fn generate(&mut self) -> Task<Message> {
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
        self.take_voice = Some(voice.clone());
        self.request = Uuid::new_v4();
        self.take = Take::Queuing;
        Task::perform(
            engine::generate(voice, self.performance.clone()),
            Message::Queued,
        )
    }

    fn modes(&self) -> Element<'_, Message> {
        row![
            button(text("Write").size(13).width(Length::Fill).center())
                .width(Length::Fill)
                .padding([6, 14])
                .style(style::chip(self.mode == Mode::Write))
                .on_press(Message::Mode(Mode::Write)),
            button(text("Direct").size(13).width(Length::Fill).center())
                .width(Length::Fill)
                .padding([6, 14])
                .style(style::chip(self.mode == Mode::Direct))
                .on_press(Message::Mode(Mode::Direct)),
        ]
        .spacing(4)
        .into()
    }

    pub fn view<'a>(
        &'a self,
        voices: &'a [Profile],
        project: &'a Project,
        queue: &'a crate::dialogue::Queue,
        stacked: bool,
    ) -> Element<'a, Message> {
        let cast = &project.cast;
        let subtitle = if self.sentence.is_some() {
            "Retaking one sentence"
        } else if self.target.is_some() {
            "Editing a narration clip on the timeline"
        } else {
            "A new narration for the timeline"
        };
        let mut title = row![
            column![
                text("Narration").size(22).font(style::BOLD),
                style::label(subtitle)
            ]
            .spacing(2),
            Space::new().width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if self.target.is_some() {
            title = title.push(
                button(text("New narration").size(13))
                    .style(style::ghost)
                    .on_press(Message::New),
            );
        }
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
        let mut main = column![title].spacing(14);
        if self.target.is_none() {
            main = main.push(self.speaker_picker(voices, cast));
        }
        main = main
            .push(voice)
            .push(self.modes())
            .push(editor)
            .push(style::label(hint));
        if self.mode == Mode::Direct {
            main = main.push(self.direction());
        }
        if let Some(notice) = &self.notice {
            main = main.push(text(notice).size(13).color(style::WARNING));
        }
        let script = container(main).padding(18).width(Length::Fill);
        let take = self.take_panel(project, queue);
        if stacked {
            iced::widget::scrollable(column![script.height(650), container(take).height(460)])
                .into()
        } else {
            row![iced::widget::scrollable(script.height(660)), take].into()
        }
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
                            .controls(id, project.turn_clip(id).is_some())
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
            button("Generate script")
                .style(style::ghost)
                .on_press_maybe(
                    (self.ready && !project.turns.is_empty())
                        .then_some(Message::Dialogue(crate::dialogue::Message::Generate))
                ),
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
                text_input("New speaker · defaults to voice name", &self.role_name)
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
            Take::Empty if !self.ready => {
                style::label("Voice engine unavailable. Check Settings to generate audio.")
            }
            Take::Empty => style::label("No take yet."),
            Take::Queuing | Take::Generating(_) => style::label("Generating…"),
            Take::Ready(_) => text("Take ready.").size(12).color(style::ACCENT).into(),
            Take::Failed(error) => text(error).size(12).color(style::DANGER).into(),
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
        let busy = matches!(
            self.take,
            Take::Queuing | Take::Generating(_) | Take::Downloading(_)
        );
        let status = self.take_status();
        if let Some(sentence) = &self.sentence {
            use cueframe_core::TurnTiming;
            let action = |label, preview, timing| {
                button(text(label).size(12))
                    .style(style::ghost)
                    .on_press_maybe(ready.then_some(Message::SentenceTake(preview, timing)))
            };
            return container(
                column![
                    style::heading("Sentence"),
                    style::label(format!(
                        "{} – {}",
                        style::time(sentence.start_us),
                        style::time(sentence.end_us)
                    )),
                    button("Generate")
                        .style(style::primary)
                        .on_press_maybe((!busy && self.ready).then_some(Message::Generate)),
                    status,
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
        let place = if self.target.is_some() {
            "Replace the clip's take"
        } else {
            "Place on timeline"
        };
        container(
            column![
                style::heading("Take"),
                button(text("Generate").size(14).width(Length::Fill).center())
                    .padding([10, 18])
                    .width(Length::Fill)
                    .style(style::primary)
                    .on_press_maybe((!busy && self.ready).then_some(Message::Generate)),
                status,
                row![
                    button(text("Listen").size(13))
                        .style(style::ghost)
                        .on_press_maybe(ready.then_some(Message::Preview)),
                    button(text(place).size(13))
                        .style(style::ghost)
                        .on_press_maybe(ready.then_some(Message::Place)),
                ]
                .spacing(8),
                Space::new().height(8),
                self.script_panel(project, queue),
            ]
            .spacing(12),
        )
        .width(320)
        .height(Length::Fill)
        .padding(20)
        .style(style::panel)
        .into()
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
        let _ = editor.update(Message::Mode(Mode::Direct));
        let _ = editor.update(Message::InsertCue(Cue::Breath));
        let _ = editor.update(Message::Role(project.cast[1].clone(), None));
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
