//! The voice library: your voices, ready-made ones, and new voices made from a recording of
//! someone speaking, its transcript checked by you and, if you like, fixed by AI.

use crate::engine::{self, Preset, Profile};
use crate::style;
use iced::widget::{
    Space, button, column, container, row, scrollable, text, text_editor, text_input,
};
use iced::{Alignment, Element, Length, Task};
use std::path::PathBuf;

const SAMPLE_TYPES: [&str; 6] = ["wav", "mp3", "m4a", "flac", "ogg", "aac"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Idle,
    Transcribing,
    Fixing,
    Creating,
}

pub struct Voices {
    pub profiles: Vec<Profile>,
    presets: Vec<Preset>,
    sample: Option<PathBuf>,
    transcript: text_editor::Content,
    name: String,
    busy: Busy,
    notice: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Profiles(Result<Vec<Profile>, String>),
    Presets(Result<Vec<Preset>, String>),
    AddPreset(Preset),
    Added(Result<Profile, String>),
    Delete(String),
    Deleted(Result<(), String>),
    Choose,
    Chosen(Option<PathBuf>),
    Transcribed(Result<String, String>),
    Transcript(text_editor::Action),
    Fix,
    Fixed(Result<String, String>),
    Name(String),
    Create,
    ListenSample,
    Cancel,
}

pub enum Event {
    /// The list of voices changed.
    Changed,
    /// Play this file.
    Listen(PathBuf),
}

impl Voices {
    pub fn new() -> Self {
        Self {
            profiles: Vec::new(),
            presets: Vec::new(),
            sample: None,
            transcript: text_editor::Content::new(),
            name: String::new(),
            busy: Busy::Idle,
            notice: None,
        }
    }

    pub fn load() -> Task<Message> {
        Task::batch([
            Task::perform(engine::profiles(), Message::Profiles),
            Task::perform(engine::presets(), Message::Presets),
        ])
    }

    #[allow(clippy::too_many_lines)]
    pub fn update(&mut self, message: Message) -> (Task<Message>, Option<Event>) {
        let task = match message {
            Message::Profiles(Ok(profiles)) => {
                self.profiles = profiles;
                return (Task::none(), Some(Event::Changed));
            }
            Message::Presets(Ok(presets)) => {
                self.presets = presets;
                Task::none()
            }
            Message::Profiles(Err(error))
            | Message::Presets(Err(error))
            | Message::Added(Err(error))
            | Message::Deleted(Err(error))
            | Message::Transcribed(Err(error))
            | Message::Fixed(Err(error)) => {
                self.busy = Busy::Idle;
                self.notice = Some(error);
                Task::none()
            }
            Message::AddPreset(preset) => Task::perform(engine::add_preset(preset), Message::Added),
            Message::Added(Ok(voice)) => {
                self.notice = Some(format!("{} is ready to narrate.", voice.name));
                if self.busy == Busy::Creating {
                    *self = Self {
                        profiles: std::mem::take(&mut self.profiles),
                        presets: std::mem::take(&mut self.presets),
                        notice: self.notice.take(),
                        ..Self::new()
                    };
                }
                Task::perform(engine::profiles(), Message::Profiles)
            }
            Message::Delete(id) => Task::perform(engine::delete_voice(id), Message::Deleted),
            Message::Deleted(Ok(())) => Task::perform(engine::profiles(), Message::Profiles),
            Message::Choose => Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Choose a recording of the voice")
                        .add_filter("Audio", &SAMPLE_TYPES)
                        .pick_file()
                        .await
                        .map(|f| f.path().to_path_buf())
                },
                Message::Chosen,
            ),
            Message::Chosen(None) => Task::none(),
            Message::Chosen(Some(path)) => {
                if self.name.is_empty() {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .clone_into(&mut self.name);
                }
                self.sample = Some(path.clone());
                self.transcript = text_editor::Content::new();
                self.busy = Busy::Transcribing;
                self.notice = None;
                Task::perform(engine::transcribe(path), Message::Transcribed)
            }
            Message::Transcribed(Ok(text)) | Message::Fixed(Ok(text)) => {
                self.busy = Busy::Idle;
                self.transcript = text_editor::Content::with_text(&text);
                Task::none()
            }
            Message::Transcript(action) => {
                self.transcript.perform(action);
                Task::none()
            }
            Message::Fix => {
                self.busy = Busy::Fixing;
                Task::perform(engine::correct(self.transcript_text()), Message::Fixed)
            }
            Message::Name(name) => {
                self.name = name;
                Task::none()
            }
            Message::Create => match &self.sample {
                Some(sample)
                    if !self.name.trim().is_empty() && !self.transcript_text().is_empty() =>
                {
                    self.busy = Busy::Creating;
                    Task::perform(
                        engine::create_voice(
                            self.name.trim().to_owned(),
                            sample.clone(),
                            self.transcript_text(),
                        ),
                        Message::Added,
                    )
                }
                _ => {
                    self.notice =
                        Some("Give the voice a name and check what the recording says.".into());
                    Task::none()
                }
            },
            Message::ListenSample => {
                return (Task::none(), self.sample.clone().map(Event::Listen));
            }
            Message::Cancel => {
                self.sample = None;
                self.name.clear();
                self.busy = Busy::Idle;
                Task::none()
            }
        };
        (task, None)
    }

    fn transcript_text(&self) -> String {
        self.transcript.text().trim().to_owned()
    }

    pub fn view(&self, ready: bool) -> Element<'_, Message> {
        let mine: Element<'_, Message> = if self.profiles.is_empty() {
            style::label("No voices yet. Make one from a recording, or add a ready-made one.")
        } else {
            self.profiles
                .iter()
                .fold(column![].spacing(8), |c, voice| {
                    c.push(
                        container(
                            row![
                                column![
                                    text(&voice.name).size(14).font(style::BOLD),
                                    style::label(match voice.voice_type.as_str() {
                                        "cloned" => "Made from a recording",
                                        "preset" => "Ready-made",
                                        other => other,
                                    }),
                                ]
                                .spacing(2)
                                .width(Length::Fill),
                                button(text("Remove").size(12))
                                    .style(style::ghost)
                                    .on_press(Message::Delete(voice.id.clone())),
                            ]
                            .align_y(Alignment::Center),
                        )
                        .padding([10, 14])
                        .style(style::card),
                    )
                })
                .into()
        };

        let presets = self.presets.iter().fold(column![].spacing(4), |c, preset| {
            c.push(
                row![
                    text(&preset.name).size(13).width(140),
                    style::label(format!("{} · {}", preset.gender, preset.language)),
                    Space::new().width(Length::Fill),
                    button(text("Add").size(12))
                        .style(style::ghost)
                        .on_press(Message::AddPreset(preset.clone())),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
        });

        let mut page = column![
            column![
                text("Voices").size(22).font(style::BOLD),
                style::label("The voices your narration can use."),
            ]
            .spacing(2),
            style::heading("Your voices"),
            mine,
            self.new_voice(ready),
            style::heading("Ready-made voices"),
            style::label("Qwen CustomVoice speakers. Licensed for commercial use (Apache-2.0)."),
            presets,
        ]
        .spacing(16)
        .max_width(760);
        if let Some(notice) = &self.notice {
            page = page.push(text(notice).size(13).color(style::WARNING));
        }
        scrollable(container(page).padding(28).width(Length::Fill))
            .height(Length::Fill)
            .into()
    }

    fn new_voice(&self, ready: bool) -> Element<'_, Message> {
        let idle = self.busy == Busy::Idle && ready;
        let body: Element<'_, Message> = match &self.sample {
            None => column![
                style::label(
                    "Use 5 to 30 seconds of one person speaking clearly. Cueframe writes down what they say; you check it."
                ),
                button(text("Choose a recording…").size(13))
                    .style(style::primary)
                    .on_press_maybe(idle.then_some(Message::Choose)),
            ]
            .spacing(10)
            .into(),
            Some(sample) => {
                let file = sample
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_owned();
                let status = match self.busy {
                    Busy::Transcribing => "Listening to the recording…",
                    Busy::Fixing => "Fixing the transcript…",
                    Busy::Creating => "Making the voice…",
                    Busy::Idle => "Check the words match the recording exactly.",
                };
                column![
                    row![
                        text(file).size(13).width(Length::Fill),
                        button(text("Listen").size(12))
                            .style(style::ghost)
                            .on_press(Message::ListenSample),
                        button(text("Choose another").size(12))
                            .style(style::ghost)
                            .on_press_maybe(idle.then_some(Message::Choose)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    style::label(status),
                    text_editor(&self.transcript)
                        .placeholder("What the recording says")
                        .on_action(Message::Transcript)
                        .height(110)
                        .padding(12)
                        .style(style::editor),
                    row![
                        text_input("Voice name", &self.name)
                            .on_input(Message::Name)
                            .padding(8)
                            .width(220),
                        button(text("Fix with AI").size(13))
                            .style(style::ghost)
                            .on_press_maybe(idle.then_some(Message::Fix)),
                        Space::new().width(Length::Fill),
                        button(text("Cancel").size(13))
                            .style(style::ghost)
                            .on_press(Message::Cancel),
                        button(text("Create voice").size(13))
                            .style(style::primary)
                            .on_press_maybe(idle.then_some(Message::Create)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(10)
                .into()
            }
        };
        container(column![style::heading("New voice from a recording"), body].spacing(10))
            .padding(16)
            .width(Length::Fill)
            .style(style::card)
            .into()
    }
}
