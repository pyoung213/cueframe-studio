//! The voice library: your voices, ready-made ones, and the way into making a new voice from a
//! recording (see `new_voice`).

use crate::engine::{self, Preset, Profile};
use crate::new_voice::{self, Flow};
use crate::style;
use iced::widget::{Space, button, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length, Subscription, Task};
use std::path::PathBuf;
use std::sync::Arc;

pub struct Voices {
    pub profiles: Vec<Profile>,
    presets: Vec<Preset>,
    /// Making a new voice takes over the page until it is kept or cancelled.
    flow: Option<Flow>,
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
    Record,
    Choose,
    Chosen(Option<PathBuf>),
    NewVoice(new_voice::Message),
}

pub enum Event {
    /// The list of voices changed.
    Changed,
    /// Play this audio.
    Listen(Arc<Vec<u8>>),
}

impl Voices {
    pub fn new() -> Self {
        Self {
            profiles: Vec::new(),
            presets: Vec::new(),
            flow: None,
            notice: None,
        }
    }

    pub fn stop_loop(&mut self) {
        if let Some(flow) = &mut self.flow {
            flow.stop_loop();
        }
    }

    pub fn load() -> Task<Message> {
        Task::batch([
            Task::perform(engine::profiles(), Message::Profiles),
            Task::perform(engine::presets(), Message::Presets),
        ])
    }

    pub fn subscription(&self) -> Subscription<Message> {
        self.flow.as_ref().map_or_else(Subscription::none, |flow| {
            flow.subscription().map(Message::NewVoice)
        })
    }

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
            | Message::Deleted(Err(error)) => {
                self.notice = Some(error);
                Task::none()
            }
            Message::AddPreset(preset) => Task::perform(engine::add_preset(preset), Message::Added),
            Message::Added(Ok(voice)) => {
                self.notice = Some(format!("{} is ready to narrate.", voice.name));
                Task::perform(engine::profiles(), Message::Profiles)
            }
            Message::Delete(id) => Task::perform(engine::delete_voice(id), Message::Deleted),
            Message::Deleted(Ok(())) => Task::perform(engine::profiles(), Message::Profiles),
            Message::Record => {
                self.notice = None;
                self.flow = Some(Flow::record());
                Task::none()
            }
            Message::Choose => new_voice::pick_file().map(Message::Chosen),
            Message::Chosen(None) => Task::none(),
            Message::Chosen(Some(path)) => {
                self.notice = None;
                let (flow, task) = Flow::from_file(path);
                self.flow = Some(flow);
                task.map(Message::NewVoice)
            }
            Message::NewVoice(message) => {
                let Some(flow) = &mut self.flow else {
                    return (Task::none(), None);
                };
                let (task, event) = flow.update(message);
                let task = task.map(Message::NewVoice);
                match event {
                    Some(new_voice::Event::Listen(audio)) => {
                        return (task, Some(Event::Listen(audio)));
                    }
                    Some(new_voice::Event::Done(kept)) => {
                        self.flow = None;
                        if let Some(voice) = kept {
                            self.notice = Some(format!("{} is ready to narrate.", voice.name));
                        }
                        Task::batch([task, Task::perform(engine::profiles(), Message::Profiles)])
                    }
                    None => task,
                }
            }
        };
        (task, None)
    }

    pub fn view(&self, ready: bool) -> Element<'_, Message> {
        if let Some(flow) = &self.flow {
            return scrollable(
                container(flow.view(ready).map(Message::NewVoice))
                    .padding(28)
                    .width(Length::Fill),
            )
            .height(Length::Fill)
            .into();
        }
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
            Self::new_voice(ready),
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

    fn new_voice<'a>(ready: bool) -> Element<'a, Message> {
        let body = column![
            style::label(
                "Use 5 to 30 seconds of one person speaking clearly. Cueframe writes down what they say; you check it, then hear the new voice before keeping it."
            ),
            row![
                button(text("Record my voice").size(13))
                    .style(style::primary)
                    .on_press_maybe(ready.then_some(Message::Record)),
                button(text("Choose a recording…").size(13))
                    .style(style::ghost)
                    .on_press_maybe(ready.then_some(Message::Choose)),
            ]
            .spacing(8),
        ]
        .spacing(10);
        container(column![style::heading("New voice"), body].spacing(10))
            .padding(16)
            .width(Length::Fill)
            .style(style::card)
            .into()
    }
}
