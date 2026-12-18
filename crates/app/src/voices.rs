//! The voice library: your voices, ready-made ones, and the way into making a new voice from a
//! recording (see `new_voice`).

use crate::engine::{self, Preset, Profile};
use crate::new_voice::{self, Flow};
use crate::style;
use iced::widget::{
    Space, button, column, container, pick_list, row, scrollable, text, text_input,
};
use iced::{Alignment, Element, Length, Subscription, Task};
use std::path::PathBuf;
use std::sync::Arc;

pub struct Voices {
    pub profiles: Vec<Profile>,
    presets: Vec<Preset>,
    rename: Option<(String, String)>,
    preview: Option<String>,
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
    Rename(String, String),
    SaveName(String, String),
    Preview(Profile),
    Previewed(Result<Vec<u8>, String>),
    Replace(String, String),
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
    Replace(String, String),
    /// Play this audio.
    Listen(Arc<Vec<u8>>),
    Exchange(Arc<Vec<u8>>, Arc<Vec<u8>>),
}

impl Voices {
    pub fn new() -> Self {
        Self {
            profiles: Vec::new(),
            presets: Vec::new(),
            rename: None,
            preview: None,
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
                self.rename = None;
                self.notice = Some(format!("{} is ready to narrate.", voice.name));
                Task::perform(engine::profiles(), Message::Profiles)
            }
            Message::Rename(id, name) => {
                self.rename = Some((id, name));
                Task::none()
            }
            Message::SaveName(id, name) => {
                Task::perform(engine::rename_voice(id, name), Message::Added)
            }
            Message::Replace(old, new) => return (Task::none(), Some(Event::Replace(old, new))),
            Message::Preview(voice) => {
                self.preview = Some(voice.id.clone());
                self.notice = None;
                Task::perform(preview(voice), Message::Previewed)
            }
            Message::Previewed(result) => {
                self.preview = None;
                match result {
                    Ok(audio) => return (Task::none(), Some(Event::Listen(Arc::new(audio)))),
                    Err(error) => self.notice = Some(error),
                }
                Task::none()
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
                    Some(new_voice::Event::Exchange(prompt, reply)) => {
                        return (task, Some(Event::Exchange(prompt, reply)));
                    }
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

    pub fn view<'a>(
        &'a self,
        ready: bool,
        project: &'a cueframe_core::Project,
    ) -> Element<'a, Message> {
        if let Some(flow) = &self.flow {
            return scrollable(
                container(flow.view(ready, &self.profiles).map(Message::NewVoice))
                    .padding(28)
                    .width(Length::Fill),
            )
            .height(Length::Fill)
            .into();
        }
        let library = self.library(ready, project);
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

        let page = column![
            column![
                text("Voices").size(22).font(style::BOLD),
                style::label("The voices your narration can use."),
            ]
            .spacing(2),
            style::heading("Your voices"),
            library,
            Self::new_voice(ready),
            style::heading("Ready-made voices"),
            style::label("Qwen CustomVoice speakers. Licensed for commercial use (Apache-2.0)."),
            presets,
        ]
        .spacing(16)
        .max_width(760);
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

async fn preview(voice: Profile) -> Result<Vec<u8>, String> {
    let performance =
        cueframe_core::Performance::from_text("Hello, this is a preview of my voice.");
    crate::audition::render(voice, performance)
        .await
        .map(|(audio, _)| audio)
        .map_err(|error| match error {
            engine::GenerateError::Failed(error) => error,
            engine::GenerateError::Missing(model) => format!(
                "Download {} in Narration to preview this voice.",
                model.display_name
            ),
        })
}

impl Voices {
    fn saved_voices(&self, ready: bool) -> Element<'_, Message> {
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
                                button(if self.preview.as_ref() == Some(&voice.id) {
                                    "Preparing…"
                                } else {
                                    "Preview"
                                })
                                .style(style::ghost)
                                .on_press_maybe(
                                    (ready && self.preview.is_none())
                                        .then(|| Message::Preview(voice.clone()))
                                ),
                                button("Rename")
                                    .style(style::ghost)
                                    .on_press(Message::Rename(
                                        voice.id.clone(),
                                        voice.name.clone()
                                    )),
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

        mine
    }
    fn library<'a>(
        &'a self,
        ready: bool,
        project: &'a cueframe_core::Project,
    ) -> Element<'a, Message> {
        let mine = self.saved_voices(ready);
        let mut library = column![mine].spacing(8);
        if let Some((id, name)) = &self.rename {
            library = library.push(
                row![
                    text_input("Voice name", name)
                        .on_input(|value| Message::Rename(id.clone(), value))
                        .padding(8),
                    button("Save name").style(style::primary).on_press_maybe(
                        (!name.trim().is_empty())
                            .then(|| Message::SaveName(id.clone(), name.clone()))
                    )
                ]
                .spacing(8),
            );
        }
        if let Some(notice) = &self.notice {
            library = library.push(text(notice).size(13).color(style::WARNING));
        }
        let used: std::collections::BTreeSet<_> = project
            .tracks
            .iter()
            .flat_map(|track| &track.clips)
            .filter_map(|clip| clip.voice_id.as_deref())
            .chain(
                project
                    .cast
                    .iter()
                    .filter_map(|role| role.voice_id.as_deref()),
            )
            .collect();
        if !used.is_empty() {
            library = library
                .push(style::heading("Voices in this project"))
                .push(style::label(
                    "Replace a voice for future takes. Existing audio stays unchanged.",
                ));
        }
        for id in used {
            let profile = self.profiles.iter().find(|profile| profile.id == id);
            let label = profile.map_or_else(
                || format!("Missing voice · {}", id.chars().take(8).collect::<String>()),
                |profile| profile.name.clone(),
            );
            let choices = self
                .profiles
                .iter()
                .filter(|profile| profile.id != id)
                .cloned()
                .collect::<Vec<_>>();
            library = library.push(
                row![
                    text(label).width(Length::Fill),
                    pick_list(choices, None::<Profile>, move |replacement: Profile| {
                        Message::Replace(id.to_owned(), replacement.id)
                    })
                    .placeholder(if profile.is_some() {
                        "Replace with…"
                    } else {
                        "Relink to…"
                    })
                    .width(240)
                ]
                .align_y(Alignment::Center),
            );
        }

        library.into()
    }
}
