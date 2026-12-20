//! “How it's said” in Narration: the delivery lines start from and the project's list of
//! pronunciations, with what the chosen voice can follow shown before anything is generated.

use crate::engine::{self, GenerateError, Profile};
use crate::{narration::EMOTIONS, style};
use cueframe_core::performance::{Emotion, INSTRUCTION, PITCH_RANGE, Part, Style};
use cueframe_core::{Command, Delivery, Performance, Project, Pronunciation};
use iced::widget::{
    Space, button, checkbox, column, container, pick_list, row, slider, text, text_input,
};
use iced::{Alignment, Element, Length, Task};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Message {
    Toggle,
    /// Whether the line being written gets a delivery of its own.
    Own(bool),
    Preset(Delivery),
    Instruction(String),
    Emotion(Feeling),
    Pitch(f32),
    /// Keeps the instruction or pitch being changed.
    Keep,
    Word(String),
    Say(String),
    MatchCase(bool),
    Save,
    Edit(Pronunciation),
    Remove(Pronunciation),
    Clear,
    Listen,
    Heard(Uuid, Result<(Vec<u8>, Vec<String>), GenerateError>),
}

/// What the panel asks of the narration page.
pub enum Ask {
    Nothing,
    /// Change the project, as one undo step.
    Command(Command),
    /// Give the line being written this delivery, or the project's again.
    Own(Option<Delivery>),
    Play(Arc<Vec<u8>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feeling(pub Emotion);

impl std::fmt::Display for Feeling {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

fn spoken_name(emotion: Emotion) -> String {
    format!("{emotion:?}").to_lowercase()
}

/// What a voice can't do: its ID and the engine's names for it.
pub type Limits = (String, Vec<String>);

/// Asks the engine, once per voice, whether it follows written direction and which feelings.
pub async fn limits(voice: Profile) -> Result<Limits, String> {
    let part = |emotion| Part::Text {
        text: "Test.".into(),
        style: Style {
            emotion,
            pitch_semitones: 0.0,
        },
    };
    let probe = Performance {
        parts: EMOTIONS.into_iter().map(part).collect(),
        delivery: Some(Delivery {
            instruction: "Speak clearly.".into(),
            ..Delivery::default()
        }),
    };
    let id = voice.id.clone();
    Ok((id, engine::unsupported(voice, probe).await?))
}

/// What the next take gets from `delivery`, and what this voice leaves out.
pub fn applied(delivery: &Delivery, limits: &[String]) -> (Vec<String>, Vec<String>) {
    let mut asked = Vec::new();
    if !delivery.instruction.trim().is_empty() {
        asked.push(INSTRUCTION.to_owned());
    }
    if delivery.emotion != Emotion::Neutral {
        asked.push(spoken_name(delivery.emotion));
    }
    let (mut does, left_out): (Vec<_>, Vec<_>) =
        asked.into_iter().partition(|name| !limits.contains(name));
    if delivery.pitch_semitones != 0.0 {
        does.push(format!("{:+.1} semitones", delivery.pitch_semitones));
    }
    (does, left_out)
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    /// A delivery being changed, until it is kept.
    draft: Option<Delivery>,
    rule: Pronunciation,
    /// The entry on the list being edited.
    editing: Option<Pronunciation>,
    problem: Option<String>,
    job: Option<(Uuid, iced::task::Handle)>,
}

impl Panel {
    /// The delivery the line being written would get.
    fn shown(&self, own: Option<&Delivery>, project: &Project, speaker: Option<Uuid>) -> Delivery {
        self.draft.clone().unwrap_or_else(|| {
            own.cloned().unwrap_or_else(|| {
                let line = Performance::default();
                project
                    .direction(&line, speaker)
                    .delivery
                    .unwrap_or_default()
            })
        })
    }

    /// The delivery being changed was kept.
    pub fn delivered(&mut self) {
        self.draft = None;
    }

    /// The project's list changed: what was typed is done with once it is on there.
    pub fn listed(&mut self, project: &Project) {
        let typed = self.typed();
        if project.pronunciations.contains(&typed) {
            self.clear();
        } else if self
            .editing
            .as_ref()
            .is_some_and(|rule| !project.pronunciations.contains(rule))
        {
            self.editing = None;
        }
    }

    fn clear(&mut self) {
        self.rule = Pronunciation::default();
        self.editing = None;
        self.problem = None;
        self.job = None;
    }

    fn typed(&self) -> Pronunciation {
        Pronunciation {
            word: self.rule.word.trim().into(),
            say: self.rule.say.trim().into(),
            ..self.rule
        }
    }

    /// The list with the entry being written in it.
    fn list(&self, project: &Project) -> Vec<Pronunciation> {
        let mut list = project.pronunciations.clone();
        let rule = self.typed();
        match list
            .iter_mut()
            .find(|r| Some(&**r) == self.editing.as_ref())
        {
            Some(old) => *old = rule,
            None => list.push(rule),
        }
        list
    }

    /// `project` with the entry being written on its list, if it can be.
    fn tried(&self, project: &Project) -> Result<Project, String> {
        let mut tried = project.clone();
        tried
            .apply(Command::SetPronunciations {
                pronunciations: self.list(project),
            })
            .map_err(|error| error.to_string())?;
        Ok(tried)
    }

    pub fn update(
        &mut self,
        message: Message,
        project: &Project,
        (written, speaker): (&Performance, Option<Uuid>),
        voice: Option<&Profile>,
    ) -> (Task<Message>, Ask) {
        let own = written.delivery.as_ref();
        let mut delivery = self.shown(own, project, speaker);
        let keep = |delivery: Delivery| {
            if own.is_some() {
                Ask::Own(Some(delivery))
            } else {
                Ask::Command(Command::SetDelivery { delivery })
            }
        };
        let ask = match message {
            Message::Toggle => {
                self.open = !self.open;
                Ask::Nothing
            }
            Message::Own(own) => Ask::Own(own.then_some(delivery)),
            Message::Preset(preset) => keep(preset),
            Message::Emotion(Feeling(emotion)) => {
                delivery.emotion = emotion;
                keep(delivery)
            }
            Message::Instruction(instruction) => {
                delivery.instruction = instruction;
                self.draft = Some(delivery);
                Ask::Nothing
            }
            Message::Pitch(pitch) => {
                delivery.pitch_semitones = pitch;
                self.draft = Some(delivery);
                Ask::Nothing
            }
            Message::Keep => {
                let instruction = delivery.instruction.trim().to_owned();
                keep(Delivery {
                    instruction,
                    ..delivery
                })
            }
            Message::Word(word) => {
                self.rule.word = word;
                self.problem = None;
                self.job = None;
                Ask::Nothing
            }
            Message::Say(say) => {
                self.rule.say = say;
                self.problem = None;
                self.job = None;
                Ask::Nothing
            }
            Message::MatchCase(on) => {
                self.rule.match_case = on;
                self.job = None;
                Ask::Nothing
            }
            Message::Edit(rule) => {
                self.rule = rule.clone();
                self.editing = Some(rule);
                self.problem = None;
                Ask::Nothing
            }
            Message::Clear => {
                self.clear();
                Ask::Nothing
            }
            Message::Save => match self.tried(project) {
                Ok(tried) => Ask::Command(Command::SetPronunciations {
                    pronunciations: tried.pronunciations,
                }),
                Err(error) => {
                    self.problem = Some(error);
                    Ask::Nothing
                }
            },
            Message::Remove(rule) => {
                let mut pronunciations = project.pronunciations.clone();
                pronunciations.retain(|other| *other != rule);
                Ask::Command(Command::SetPronunciations { pronunciations })
            }
            Message::Listen => {
                return (self.listen(project, written, speaker, voice), Ask::Nothing);
            }
            Message::Heard(request, result) => {
                if self.job.as_ref().map(|job| job.0) != Some(request) {
                    return (Task::none(), Ask::Nothing);
                }
                self.job = None;
                match result {
                    Ok((audio, _)) => Ask::Play(Arc::new(audio)),
                    Err(error) => {
                        self.problem = Some(why(error));
                        Ask::Nothing
                    }
                }
            }
        };
        (Task::none(), ask)
    }

    /// Speaks the word in two sentences, just as lines holding it will be.
    fn listen(
        &mut self,
        project: &Project,
        written: &Performance,
        speaker: Option<Uuid>,
        voice: Option<&Profile>,
    ) -> Task<Message> {
        let tried = match self.tried(project) {
            Ok(tried) => tried,
            Err(error) => {
                self.problem = Some(error);
                return Task::none();
            }
        };
        let Some(voice) = voice.cloned() else {
            self.problem = Some("Choose a voice first.".into());
            return Task::none();
        };
        self.problem = None;
        let mut line = Performance::from_text(&self.sentences(project, written));
        line.delivery.clone_from(&written.delivery);
        let sent = tried.direction(&line, speaker).sent(&line);
        let request = Uuid::new_v4();
        let (task, handle) = Task::perform(crate::audition::render(voice, sent), move |result| {
            Message::Heard(request, result)
        })
        .abortable();
        self.job = Some((request, handle.abort_on_drop()));
        task
    }

    /// Two sentences with the word: the script's own where it has them.
    fn sentences(&self, project: &Project, written: &Performance) -> String {
        let only = Project {
            pronunciations: vec![self.typed()],
            ..Project::new("Preview")
        };
        let lines = project.turns.iter().map(|turn| &turn.performance);
        let takes = project.tracks.iter().flat_map(|track| &track.clips);
        let lines = std::iter::once(written)
            .chain(lines)
            .chain(takes.filter_map(|clip| clip.performance.as_ref()));
        let mut found: Vec<String> = Vec::new();
        for line in lines {
            for sentence in line.plain_text().split_inclusive(['.', '!', '?', '\n']) {
                let sentence = sentence.trim().to_owned();
                let held = only.direction(&Performance::from_text(&sentence), None);
                if !held.pronunciations.is_empty() && !found.contains(&sentence) {
                    found.push(sentence);
                }
                if found.len() == 2 {
                    return found.join(" ");
                }
            }
        }
        let word = self.rule.word.trim();
        let made = [format!("This is {word}."), format!("Say {word} once more.")];
        found.extend(made);
        found.truncate(2);
        found.join(" ")
    }

    pub fn view<'a>(
        &'a self,
        project: &'a Project,
        (own, speaker): (Option<&Delivery>, Option<Uuid>),
        (limits, voice, ready): (Option<&Limits>, Option<&Profile>, bool),
    ) -> Element<'a, Message> {
        let limits = limits
            .filter(|(id, _)| voice.is_some_and(|voice| voice.id == *id))
            .map(|(_, names)| names.as_slice());
        let delivery = self.shown(own, project, speaker);
        let body = column![
            self.delivery(project, &delivery, own.is_some(), speaker, limits),
            self.pronunciations(project, voice.is_some() && ready),
        ]
        .push(outdated(project.outdated_takes()).map(style::label))
        .spacing(18);
        container(body)
            .padding(14)
            .width(Length::Fill)
            .style(style::card)
            .into()
    }

    fn delivery<'a>(
        &'a self,
        project: &'a Project,
        delivery: &Delivery,
        own: bool,
        speaker: Option<Uuid>,
        limits: Option<&[String]>,
    ) -> Element<'a, Message> {
        let choice = |label: &'static str, on, message| {
            button(text(label).size(12))
                .padding([4, 10])
                .style(style::chip(on))
                .on_press(message)
        };
        let presets = std::iter::once(("None", Delivery::default()))
            .chain(Delivery::presets())
            .fold(row![].spacing(6), |row, (name, preset)| {
                row.push(choice(
                    name,
                    delivery.name() == name,
                    Message::Preset(preset),
                ))
            });
        let follows = limits.is_none_or(|names| !names.iter().any(|name| name == INSTRUCTION));
        let instruction = text_input(
            if follows {
                "Describe the delivery"
            } else {
                "This voice can't follow written direction"
            },
            &delivery.instruction,
        )
        .on_input_maybe(follows.then_some(Message::Instruction))
        .on_submit(Message::Keep)
        .size(13)
        .padding(8);
        let feelings: Vec<Feeling> = EMOTIONS
            .into_iter()
            .filter(|&emotion| {
                emotion == delivery.emotion
                    || limits.is_none_or(|names| !names.contains(&spoken_name(emotion)))
            })
            .map(Feeling)
            .collect();
        let values = row![
            pick_list(feelings, Some(Feeling(delivery.emotion)), Message::Emotion).text_size(13),
            slider(PITCH_RANGE, delivery.pitch_semitones, Message::Pitch)
                .step(0.5_f32)
                .on_release(Message::Keep),
            text(format!("{:+.1} semitones", delivery.pitch_semitones)).size(12),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let role = speaker
            .filter(|_| !own)
            .and_then(|id| project.cast.iter().find(|role| role.id == id))
            .filter(|role| role.delivery != Style::default());
        let (does, left_out) = applied(delivery, limits.unwrap_or_default());
        let next = if does.is_empty() {
            "Next take: as written".to_owned()
        } else {
            format!("Next take: {}", does.join(" · "))
        };
        column![
            row![
                style::heading("Delivery"),
                Space::new().width(Length::Fill),
                choice("Whole project", !own, Message::Own(false)),
                choice("This line", own, Message::Own(true)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            presets.wrap(),
            instruction,
            values,
        ]
        .push(role.map(|role| {
            style::label(format!(
                "{} has a delivery of their own, used in place of the project's.",
                role.name
            ))
        }))
        .push((self.draft.is_some()).then(|| {
            button(text("Use this direction").size(12))
                .style(style::primary)
                .on_press(Message::Keep)
        }))
        .push(if limits.is_some() {
            style::label(next)
        } else {
            style::label("What this voice can follow shows once the voice engine is ready.")
        })
        .push((!left_out.is_empty()).then(|| {
            text(format!(
                "This voice can't follow: {}. The take is made without it.",
                left_out.join(", ")
            ))
            .size(12)
            .color(style::WARNING)
        }))
        .spacing(10)
        .into()
    }

    fn pronunciations<'a>(&'a self, project: &'a Project, can_speak: bool) -> Element<'a, Message> {
        let small = |label: &'static str, message| {
            button(text(label).size(12))
                .style(style::ghost)
                .on_press_maybe(message)
        };
        let list = project
            .pronunciations
            .iter()
            .fold(column![].spacing(4), |list, rule| {
                let cased = if rule.match_case {
                    " · match case"
                } else {
                    ""
                };
                list.push(
                    row![
                        text(format!("{} → {}{cased}", rule.word, rule.say))
                            .size(14)
                            .width(Length::Fill),
                        small("Edit", Some(Message::Edit(rule.clone()))),
                        small("Remove", Some(Message::Remove(rule.clone()))),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
            });
        let field = |hint, value| text_input(hint, value).size(13).padding(8);
        let filled = !self.rule.word.trim().is_empty() && !self.rule.say.trim().is_empty();
        let waiting = self.job.is_some();
        let busy = self.editing.is_some() || filled;
        column![
            style::heading("Pronunciation"),
            style::label("The script and captions keep their spelling."),
            list,
            row![
                field("Word as written", &self.rule.word).on_input(Message::Word),
                field("Say it like", &self.rule.say)
                    .on_input(Message::Say)
                    .on_submit_maybe(filled.then_some(Message::Save)),
            ]
            .spacing(8),
            row![
                checkbox(self.rule.match_case)
                    .label("Match case")
                    .text_size(12)
                    .size(16)
                    .on_toggle(Message::MatchCase),
                Space::new().width(Length::Fill),
                small(
                    if waiting { "Speaking…" } else { "Listen" },
                    (filled && can_speak && !waiting).then_some(Message::Listen)
                ),
                button(
                    text(if self.editing.is_some() {
                        "Save"
                    } else {
                        "Add"
                    })
                    .size(12)
                )
                .style(style::primary)
                .on_press_maybe(filled.then_some(Message::Save)),
            ]
            .push(busy.then(|| small("Clear", Some(Message::Clear))))
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .push(
            self.problem
                .as_ref()
                .map(|problem| text(problem).size(12).color(style::WARNING)),
        )
        .spacing(10)
        .into()
    }
}

fn why(error: GenerateError) -> String {
    match error {
        GenerateError::Failed(error) => error,
        GenerateError::Missing(model) => {
            format!("Generate a line first to download {}.", model.display_name)
        }
    }
}

/// Said of takes a change left behind.
pub const OUTDATED: &str = "Made before a delivery or pronunciation change";

fn outdated(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some(
            "1 take was made before these settings. It stays until you generate it again.".into(),
        ),
        _ => Some(format!(
            "{count} takes were made before these settings. They stay until you generate them again."
        )),
    }
}

#[cfg(test)]
#[path = "direction_tests.rs"]
pub mod tests;
