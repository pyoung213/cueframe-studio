//! The voice library: your voices, ready-made ones, and the way into making a new voice from a
//! recording (see `new_voice`).

use crate::engine::{self, Preset, Profile};
use crate::new_voice::{self, Flow};
use crate::style;
use iced::widget::{button, column, container, pick_list, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length, Subscription, Task};

use std::sync::Arc;

#[derive(PartialEq)]
enum Section {
    Presets,
    Links,
}

pub struct Voices {
    pub profiles: Vec<Profile>,
    presets: Vec<Preset>,
    rename: Option<(String, String)>,
    preview: Option<(String, uuid::Uuid)>,
    pub playing: bool,
    pub position: std::time::Duration,
    pub duration: std::time::Duration,
    pub picking: bool,
    loaded: bool,
    section: Option<Section>,
    menu: Option<String>,
    removing: Option<String>,
    failed: Option<(String, String)>,
    adding: Option<String>,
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
    Browse,
    Links,
    Menu(String),
    Remove(String),
    Pick(Profile),
    Stop,
    Previewed(uuid::Uuid, Result<Vec<u8>, String>),
    Replace(String, String),
    Delete(String),
    Deleted(Result<(), String>),
    Record,

    NewVoice(new_voice::Message),
}

pub enum Event {
    /// The list of voices changed.
    Stop,
    Pick(Profile),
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
            playing: false,
            position: std::time::Duration::ZERO,
            duration: std::time::Duration::ZERO,
            picking: false,
            loaded: false,
            section: None,
            menu: None,
            removing: None,
            failed: None,
            adding: None,
            flow: None,
            notice: None,
        }
    }

    pub fn stop_loop(&mut self) {
        self.preview = None;
        self.playing = false;
        self.picking = false;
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
                self.loaded = true;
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
                self.adding = None;
                self.notice = Some(error);
                Task::none()
            }
            Message::AddPreset(preset) => {
                if self.adding.is_some() || self.has_preset(&preset) {
                    return (Task::none(), None);
                }
                self.adding = Some(preset.voice_id.clone());
                Task::perform(engine::add_preset(preset), Message::Added)
            }
            Message::Added(Ok(voice)) => {
                self.adding = None;
                self.menu = None;
                self.profiles.retain(|v| v.id != voice.id);
                self.profiles.push(voice.clone());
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
            Message::Browse => {
                self.section = (self.section != Some(Section::Presets)).then_some(Section::Presets);
                Task::none()
            }
            Message::Links => {
                self.section = (self.section != Some(Section::Links)).then_some(Section::Links);
                Task::none()
            }
            Message::Menu(id) => {
                self.removing = None;
                self.rename = None;
                self.menu = (self.menu.as_ref() != Some(&id)).then_some(id);
                Task::none()
            }
            Message::Remove(id) => {
                self.removing = Some(id);
                Task::none()
            }
            Message::Pick(voice) => return (Task::none(), Some(Event::Pick(voice))),
            Message::Stop => {
                self.preview = None;
                self.playing = false;
                return (Task::none(), Some(Event::Stop));
            }
            Message::Preview(voice) => {
                let request = uuid::Uuid::new_v4();
                self.preview = Some((voice.id.clone(), request));
                self.failed = None;
                self.playing = false;
                return (
                    Task::perform(preview(voice), move |result| {
                        Message::Previewed(request, result)
                    }),
                    Some(Event::Stop),
                );
            }
            Message::Previewed(request, result) => {
                return (Task::none(), self.previewed(request, result));
            }
            Message::Delete(id) => Task::perform(engine::delete_voice(id), Message::Deleted),
            Message::Deleted(Ok(())) => Task::perform(engine::profiles(), Message::Profiles),
            Message::Record => {
                self.preview = None;
                self.playing = false;
                self.notice = None;
                self.flow = Some(Flow::record());
                return (Task::none(), Some(Event::Stop));
            }
            Message::NewVoice(message) => return self.update_flow(message),
        };
        (task, None)
    }

    fn previewed(&mut self, request: uuid::Uuid, result: Result<Vec<u8>, String>) -> Option<Event> {
        let (id, current) = self.preview.as_ref()?;
        if request != *current {
            return None;
        }
        match result {
            Ok(audio) => {
                self.playing = true;
                return Some(Event::Listen(Arc::new(audio)));
            }
            Err(error) => {
                self.failed = Some((id.clone(), error));
                self.preview = None;
            }
        }
        None
    }
    fn update_flow(&mut self, message: new_voice::Message) -> (Task<Message>, Option<Event>) {
        let Some(flow) = &mut self.flow else {
            return (Task::none(), None);
        };
        let stop = matches!(
            &message,
            new_voice::Message::Line(
                crate::audition::Edit::Words(_)
                    | crate::audition::Edit::Pitch(_)
                    | crate::audition::Edit::Pause(_)
                    | crate::audition::Edit::Feeling(_)
            ) | new_voice::Message::Discard
                | new_voice::Message::Keep
                | new_voice::Message::Cancel
                | new_voice::Message::Loop
        );
        let (task, event) = flow.update(message);
        let task = task.map(Message::NewVoice);
        let task = match event {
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
        };
        if stop {
            self.playing = false;
            return (task, Some(Event::Stop));
        }
        (task, None)
    }
    pub fn view<'a>(
        &'a self,
        ready: bool,
        project: &'a cueframe_core::Project,
    ) -> Element<'a, Message> {
        if let Some(flow) = &self.flow {
            let mut content = column![].spacing(16);
            if self.playing {
                content = content.push(
                    row![
                        button("Stop").style(style::ghost).on_press(Message::Stop),
                        iced::widget::progress_bar(
                            0.0..=self.duration.as_secs_f32().max(0.01),
                            self.position.as_secs_f32()
                        ),
                        text(format!(
                            "{:.1} / {:.1} s",
                            self.position.as_secs_f32(),
                            self.duration.as_secs_f32()
                        ))
                    ]
                    .spacing(16)
                    .align_y(Alignment::Center),
                );
            }
            content = content.push(flow.view(ready, &self.profiles).map(Message::NewVoice));
            return scrollable(container(content).padding(28).width(Length::Fill))
                .height(Length::Fill)
                .into();
        }
        let mut page = column![
            row![
                text(if self.picking {
                    "Choose a voice"
                } else {
                    "Voices"
                })
                .size(25)
                .font(style::BOLD)
                .width(Length::Fill),
                button("+ New voice")
                    .style(style::primary)
                    .on_press_maybe(ready.then_some(Message::Record))
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(22);
        if !ready {
            page = page.push(style::label("Voice engine unavailable or starting…"));
        } else if !self.loaded && self.notice.is_none() {
            page = page.push(style::label("Loading voices…"));
        }
        page = page.push(self.library(ready, project)).push(
            button(if self.section == Some(Section::Presets) {
                "Hide ready-made voices"
            } else {
                "Browse ready-made voices"
            })
            .style(style::nav(self.section == Some(Section::Presets)))
            .on_press(Message::Browse),
        );
        if self.section == Some(Section::Presets) {
            for preset in &self.presets {
                let added = self.has_preset(preset);
                page = page.push(
                    row![
                        text(&preset.name).width(Length::Fill),
                        style::label(format!("{} · {}", preset.language, preset.gender)),
                        button(if added {
                            "Added"
                        } else if self.adding.as_ref() == Some(&preset.voice_id) {
                            "Adding…"
                        } else {
                            "Add"
                        })
                        .style(style::nav(false))
                        .on_press_maybe(
                            (ready && self.loaded && !added && self.adding.is_none())
                                .then(|| Message::AddPreset(preset.clone()))
                        )
                    ]
                    .align_y(Alignment::Center)
                    .spacing(16),
                );
            }
        }
        scrollable(container(page).padding(28).width(Length::Fill))
            .height(Length::Fill)
            .into()
    }

    fn has_preset(&self, preset: &Preset) -> bool {
        self.profiles
            .iter()
            .any(|voice| voice.preset_voice_id.as_ref() == Some(&preset.voice_id))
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
        let mut list = column![].spacing(8);
        if self.loaded && self.profiles.is_empty() {
            list = list.push(style::label("No saved voices"));
        }
        for voice in &self.profiles {
            let id = &voice.id;
            let active = self
                .preview
                .as_ref()
                .is_some_and(|(current, _)| current == id);
            let failure = self.failed.as_ref().filter(|(failed, _)| failed == id);
            let label = if active {
                if self.playing {
                    "Stop"
                } else {
                    "Cancel preview"
                }
            } else if failure.is_some() {
                "Retry"
            } else {
                "Play"
            };
            let mut entry = row![
                button(label)
                    .style(style::nav(active))
                    .on_press_maybe(ready.then(|| if active {
                        Message::Stop
                    } else {
                        Message::Preview(voice.clone())
                    })),
                text(&voice.name).size(17).width(Length::Fill)
            ]
            .align_y(Alignment::Center)
            .spacing(16);
            if self.picking {
                entry = entry.push(
                    button("Use voice")
                        .style(style::primary)
                        .on_press(Message::Pick(voice.clone())),
                );
            }
            entry = entry.push(
                button("…")
                    .style(style::nav(false))
                    .on_press(Message::Menu(id.clone())),
            );
            list = list.push(iced::widget::rule::horizontal(1)).push(entry);
            if let Some((_, error)) = failure {
                list = list.push(text(error).size(13).color(style::WARNING));
            }
            if self.menu.as_ref() == Some(id) {
                if self.removing.as_ref() == Some(id) {
                    list = list.push(
                        row![
                            style::label("Remove from your library?"),
                            button("Cancel")
                                .style(style::nav(false))
                                .on_press(Message::Menu(id.clone())),
                            button("Confirm removal")
                                .style(style::ghost)
                                .on_press(Message::Delete(id.clone()))
                        ]
                        .spacing(8),
                    );
                } else {
                    list = list.push(
                        row![
                            button("Rename")
                                .style(style::nav(false))
                                .on_press(Message::Rename(id.clone(), voice.name.clone())),
                            button("Remove")
                                .style(style::nav(false))
                                .on_press(Message::Remove(id.clone()))
                        ]
                        .spacing(10),
                    );
                }
            }
        }
        list.into()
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
            library = library.push(
                button("Project voice links")
                    .style(style::nav(self.section == Some(Section::Links)))
                    .on_press(Message::Links),
            );
            if self.section != Some(Section::Links) {
                return library.into();
            }
            library = library.push(style::label(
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

#[test]
fn stopped_preview_cannot_start_later() {
    let mut library = Voices::new();
    let id = uuid::Uuid::new_v4();
    library.preview = Some(("first".into(), id));
    let _ = library.update(Message::Stop);
    assert!(
        library
            .update(Message::Previewed(id, Ok(vec![1])))
            .1
            .is_none()
    );
}
