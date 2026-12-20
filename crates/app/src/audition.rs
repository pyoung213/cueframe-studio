use crate::engine::{self, GenerateError, Profile};
use crate::{narration::EMOTIONS, style};
use cueframe_core::{
    Performance,
    performance::{Cue, Emotion, Part, Style},
};
use iced::widget::{button, column, row, slider, text, text_input};
use iced::{Alignment, Element, Task};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Edit {
    Supported(Uuid, Vec<Emotion>),
    Settings,
    Words(String),
    Feeling(Emotion),
    Pitch(f32),
    Pause(u32),
    Generate,
    Finished(Uuid, Result<(Vec<u8>, Vec<String>), GenerateError>),
    Play(bool),
}

pub struct Line {
    label: &'static str,
    words: String,
    style: Style,
    pause: u32,
    job: Option<(Uuid, iced::task::Handle)>,
    pub waiting: bool,
    pub current: Option<Arc<Vec<u8>>>,
    pub previous: Option<Arc<Vec<u8>>>,
    expanded: bool,
    supported: Vec<Emotion>,
    status: String,
}

impl Line {
    pub fn new(
        (label, words, emotion, pitch_semitones): (&'static str, &str, Emotion, f32),
    ) -> Self {
        Self {
            label,
            words: words.into(),
            style: Style {
                emotion,
                pitch_semitones,
            },
            pause: 350,
            current: None,
            previous: None,
            job: None,
            waiting: true,
            expanded: false,
            supported: vec![],
            status: String::new(),
        }
    }

    pub fn take(&self, previous: bool) -> Option<Arc<Vec<u8>>> {
        if previous {
            self.previous.clone()
        } else {
            self.current.clone()
        }
    }

    fn performance(&self) -> Performance {
        let mut parts = Vec::new();
        for phrase in self
            .words
            .split('|')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            if !parts.is_empty() {
                parts.push(Part::Cue {
                    cue: Cue::Pause { ms: self.pause },
                });
            }
            parts.push(Part::Text {
                text: phrase.into(),
                style: self.style,
            });
        }
        Performance {
            parts,
            delivery: None,
        }
    }

    pub fn generate(&mut self, voice: Profile) -> Task<Edit> {
        if self.job.is_some() {
            return Task::none();
        }
        self.waiting = false;
        let performance = self.performance();
        if let Err(error) = performance.validate() {
            self.status = error.to_string();
            return Task::none();
        }
        let request = Uuid::new_v4();
        let probe = if self.supported.is_empty() {
            Task::perform(supported_emotions(voice.clone()), move |items| {
                Edit::Supported(request, items)
            })
        } else {
            Task::none()
        };
        let (task, handle) = Task::batch([
            probe,
            Task::perform(render(voice, performance), move |result| {
                Edit::Finished(request, result)
            }),
        ])
        .abortable();
        self.job = Some((request, handle.abort_on_drop()));
        self.status = "Generating preview…".into();
        task
    }

    pub fn edit(
        &mut self,
        edit: Edit,
        voice: &Profile,
        model: &mut Option<(engine::MissingModel, bool)>,
    ) -> Task<Edit> {
        match edit {
            Edit::Supported(request, items) => {
                if self.job.as_ref().is_some_and(|job| job.0 == request) {
                    self.supported = items;
                }
                return Task::none();
            }
            Edit::Words(words) => self.words = words,
            Edit::Feeling(emotion) => self.style.emotion = emotion,
            Edit::Pitch(value) => self.style.pitch_semitones = value,
            Edit::Pause(ms) => self.pause = ms,
            Edit::Generate if model.is_some() => {
                self.waiting = true;
                self.status = "Queued until the voice model is ready".into();
                return Task::none();
            }
            Edit::Generate => return self.generate(voice.clone()),
            Edit::Settings => {
                self.expanded = !self.expanded;
                return Task::none();
            }
            Edit::Play(_) => return Task::none(),
            Edit::Finished(request, result) => {
                if self.job.as_ref().map(|job| job.0) != Some(request) {
                    return Task::none();
                }
                self.job = None;
                self.status = match result {
                    Ok((audio, unsupported)) => {
                        if let Some(old) = self.current.replace(Arc::new(audio)) {
                            self.previous = Some(old);
                        }
                        if unsupported.is_empty() {
                            "Ready".into()
                        } else {
                            format!("Unsupported: {}", unsupported.join(", "))
                        }
                    }
                    Err(GenerateError::Missing(missing)) => {
                        self.waiting = true;
                        let active = missing.downloading;
                        model.get_or_insert((missing, active));
                        "Waiting for model".into()
                    }
                    Err(GenerateError::Failed(error)) => error,
                };
                return Task::none();
            }
        }
        self.job = None;
        self.waiting = false;
        if let Some(old) = self.current.take() {
            self.previous = Some(old);
        }
        self.status = "Edited".into();
        Task::none()
    }

    pub fn view(&self, idle: bool) -> Element<'_, Edit> {
        let mut actions = row![].align_y(Alignment::Center).spacing(12);
        if self.current.is_some() {
            actions = actions.push(
                button("Play preview")
                    .style(style::primary)
                    .on_press(Edit::Play(false)),
            );
        }
        if self.previous.is_some() {
            actions = actions.push(
                button("Play previous take")
                    .style(style::nav(false))
                    .on_press(Edit::Play(true)),
            );
        }
        if self.job.is_none() && !self.waiting {
            actions = actions.push(
                button(if self.current.is_some() {
                    "Regenerate"
                } else {
                    "Generate preview"
                })
                .style(if self.current.is_some() {
                    style::ghost
                } else {
                    style::primary
                })
                .on_press_maybe((idle && !self.words.trim().is_empty()).then_some(Edit::Generate)),
            );
        }
        let mut body = column![
            text(self.label).font(style::BOLD).size(14),
            text_input("Type a line", &self.words)
                .on_input_maybe(idle.then_some(Edit::Words))
                .size(18)
                .padding(12),
            actions,
            style::label(&self.status),
            button(if self.expanded {
                "Hide voice settings"
            } else {
                "Voice settings"
            })
            .style(style::nav(self.expanded))
            .on_press(Edit::Settings)
        ]
        .spacing(12);
        if self.expanded && idle {
            if !self.supported.is_empty() {
                body = body.push(
                    self.supported
                        .iter()
                        .fold(row![].spacing(4), |choices, &emotion| {
                            choices.push(
                                button(text(format!("{emotion:?}")).size(12))
                                    .style(style::nav(self.style.emotion == emotion))
                                    .on_press(Edit::Feeling(emotion)),
                            )
                        })
                        .wrap(),
                );
            }
            body = body.push(
                row![
                    style::label(format!(
                        "Pitch {:+.0} semitones",
                        self.style.pitch_semitones
                    )),
                    slider(
                        cueframe_core::performance::PITCH_RANGE,
                        self.style.pitch_semitones,
                        Edit::Pitch
                    )
                    .step(1.0_f32),
                    button("Reset")
                        .style(style::nav(false))
                        .on_press(Edit::Pitch(0.0))
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
            if self.words.contains('|') {
                body = body.push(
                    row![
                        style::label(format!("Pause {} ms", self.pause)),
                        slider(
                            cueframe_core::performance::PAUSE_MS,
                            self.pause,
                            Edit::Pause
                        )
                        .step(50_u32)
                    ]
                    .spacing(12),
                );
            } else {
                body = body.push(style::label("Use | for a pause."));
            }
        }
        body.into()
    }
}

async fn supported_emotions(voice: Profile) -> Vec<Emotion> {
    let parts = EMOTIONS
        .iter()
        .map(|&emotion| Part::Text {
            text: "Test.".into(),
            style: Style {
                emotion,
                pitch_semitones: 0.0,
            },
        })
        .collect();
    let line = Performance {
        parts,
        delivery: None,
    };
    let Ok(unsupported) = engine::unsupported(voice, line).await else {
        return vec![];
    };
    available_emotions(&unsupported)
}

fn available_emotions(unsupported: &[String]) -> Vec<Emotion> {
    let mut supported: Vec<_> = EMOTIONS
        .into_iter()
        .filter(|emotion| !unsupported.contains(&format!("{emotion:?}").to_lowercase()))
        .collect();
    if supported.len() < 2 {
        supported.clear();
    }
    supported
}

#[test]
fn hides_unsupported_delivery() {
    assert!(!available_emotions(&["calm".into()]).contains(&Emotion::Calm));
    let all = EMOTIONS
        .iter()
        .map(|emotion| format!("{emotion:?}").to_lowercase())
        .collect::<Vec<_>>();
    assert_eq!(available_emotions(&all), Vec::<Emotion>::new());
}

pub async fn render(
    voice: Profile,
    performance: Performance,
) -> Result<(Vec<u8>, Vec<String>), GenerateError> {
    let unsupported = engine::unsupported(voice.clone(), performance.clone())
        .await
        .map_err(GenerateError::Failed)?;
    let id = engine::generate(voice, performance).await?;
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let generation = engine::generation(id.clone())
            .await
            .map_err(GenerateError::Failed)?;
        match generation.status.as_str() {
            "completed" => {
                let bytes = engine::audio(id).await.map_err(GenerateError::Failed)?;
                let mut decoder = rodio::Decoder::new(std::io::Cursor::new(bytes.clone()))
                    .map_err(|_| {
                        GenerateError::Failed("Could not read preview audio. Retry.".into())
                    })?;
                if decoder.next().is_none() {
                    return Err(GenerateError::Failed("Empty preview. Retry.".into()));
                }
                drop(decoder);
                return Ok((bytes, unsupported));
            }
            "failed" | "cancelled" | "canceled" => {
                return Err(GenerateError::Failed(
                    generation
                        .error
                        .unwrap_or_else(|| "Generation stopped. Try again.".into()),
                ));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_line_compiles_delivered_phrases_and_pause() {
        let mut line = Line::new(("Example", "Hello | there", Emotion::Calm, -2.0));
        line.pause = 650;
        let performance = line.performance();
        performance.validate().unwrap();
        assert!(matches!(
            performance.parts.as_slice(),
            [
                Part::Text {
                    style: Style {
                        emotion: Emotion::Calm,
                        ..
                    },
                    ..
                },
                Part::Cue {
                    cue: Cue::Pause { ms: 650 }
                },
                Part::Text {
                    style: Style {
                        pitch_semitones: -2.0,
                        ..
                    },
                    ..
                }
            ]
        ));
    }

    #[test]
    fn only_matching_successes_rotate_the_two_playable_takes() {
        let voice = Profile {
            id: "one".into(),
            name: "Trial".into(),
            language: "en".into(),
            preset_voice_id: None,
            voice_type: "cloned".into(),
        };
        let mut line = Line::new(("Test", "Hello", Emotion::Neutral, 0.0));
        let mut model = None;
        let _ = line.generate(voice.clone());
        let stale = line.job.as_ref().unwrap().0;
        let _ = line.edit(Edit::Words("Different".into()), &voice, &mut model);
        for value in [1, 2, 3] {
            let _ = line.generate(voice.clone());
            let request = line.job.as_ref().unwrap().0;
            let _ = line.generate(voice.clone());
            assert_eq!(line.job.as_ref().unwrap().0, request);
            let _ = line.edit(
                Edit::Finished(stale, Ok((vec![0], vec![]))),
                &voice,
                &mut model,
            );
            let result = if value == 3 {
                Err(GenerateError::Failed("offline".into()))
            } else {
                Ok((vec![value], vec!["emotion".into()]))
            };
            let _ = line.edit(Edit::Finished(request, result), &voice, &mut model);
            if value < 3 {
                assert!(line.status.contains("emotion"));
            }
        }
        assert_eq!(line.status, "offline");
        assert_eq!(line.previous.as_deref().unwrap().as_slice(), &[1]);
        assert_eq!(line.current.as_deref().unwrap().as_slice(), &[2]);
        let _ = line.edit(Edit::Pitch(2.0), &voice, &mut model);
        assert!(line.take(false).is_none());
        assert_eq!(line.take(true).unwrap().as_slice(), &[2]);
    }
}
