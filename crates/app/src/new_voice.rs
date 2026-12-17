//! Making a new voice, one screen at a time: record it here (or choose a file), check the words
//! the recording says, then hear the new voice say a few different lines before keeping it.

use crate::engine::{self, GenerateError, MissingModel, Profile};
use crate::record::{self, Recorder};
use crate::style;
use cueframe_core::Performance;
use cueframe_core::performance::{Emotion, Part, Style};
use iced::widget::{
    Space, button, column, container, progress_bar, row, text, text_editor, text_input,
};
use iced::{Alignment, Element, Length, Subscription, Task};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const SAMPLE_TYPES: [&str; 6] = ["wav", "mp3", "m4a", "flac", "ogg", "aac"];

/// Something to read aloud: varied sounds and a natural pace, about 20 seconds.
const PASSAGE: &str = "Hi there! I'm recording a short sample of my voice. I'll speak the way I \
    normally do, not too fast and not too slow. Some sentences are questions, aren't they? \
    Others are simple statements, and that's perfectly fine.";

/// What the new voice says on the last screen, to hear its range.
const LINES: [(&str, &str, Emotion, f32); 5] = [
    (
        "Introduction",
        "Hi, welcome back. Today I'll show you three quick ways to tidy up your timeline.",
        Emotion::Neutral,
        0.0,
    ),
    (
        "Excited",
        "Wait, did that really just work? That's amazing!",
        Emotion::Excited,
        0.0,
    ),
    (
        "Calm",
        "Take your time. There's no rush; we'll go through it one step at a time.",
        Emotion::Calm,
        0.0,
    ),
    (
        "Lower",
        "And that's everything you need to get started.",
        Emotion::Neutral,
        -2.0,
    ),
    (
        "Higher",
        "Ready? Let's make something great together.",
        Emotion::Neutral,
        2.0,
    ),
];

pub fn pick_file() -> Task<Option<PathBuf>> {
    Task::future(async {
        rfd::AsyncFileDialog::new()
            .set_title("Choose a recording of the voice")
            .add_filter("Audio", &SAMPLE_TYPES)
            .pick_file()
            .await
            .map(|f| f.path().to_path_buf())
    })
}

enum Step {
    Record {
        recorder: Option<Recorder>,
        problem: Option<String>,
    },
    Check,
    Listen {
        voice: Profile,
        lines: Vec<Take>,
        model: Option<(MissingModel, bool)>,
    },
}

enum Take {
    Waiting,
    Generating(String),
    Ready(Arc<Vec<u8>>),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Idle,
    Transcribing,
    Fixing,
    Creating,
    Discarding,
}

pub struct Flow {
    step: Step,
    sample: Option<PathBuf>,
    /// The sample is a recording made here, in a temporary file Cueframe removes.
    recorded: bool,
    transcript: text_editor::Content,
    name: String,
    busy: Busy,
    notice: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    StartRecording,
    StopRecording,
    Tick,
    Choose,
    Chosen(Option<PathBuf>),
    Back,
    ListenSample,
    Transcribed(Result<String, String>),
    Transcript(text_editor::Action),
    Fix,
    Fixed(Result<String, String>),
    Name(String),
    Create,
    Created(Result<Profile, String>),
    Queued(usize, Result<String, GenerateError>),
    Progress(usize, Result<engine::Generation, String>),
    Audio(usize, Result<Vec<u8>, String>),
    Download,
    DownloadStarted(Result<(), String>),
    Downloaded(Result<bool, String>),
    Play(usize),
    Keep,
    Discard,
    Discarded(Result<(), String>),
    Cancel,
}

pub enum Event {
    Listen(Arc<Vec<u8>>),
    /// The flow is over; the voice was kept if there is one.
    Done(Option<Profile>),
}

impl Flow {
    pub fn record() -> Self {
        Self {
            step: Step::Record {
                recorder: None,
                problem: None,
            },
            sample: None,
            recorded: false,
            transcript: text_editor::Content::new(),
            name: String::new(),
            busy: Busy::Idle,
            notice: None,
        }
    }

    pub fn from_file(path: PathBuf) -> (Self, Task<Message>) {
        let mut flow = Self::record();
        let task = flow.use_sample(path, false);
        (flow, task)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let every = match &self.step {
            Step::Record {
                recorder: Some(_), ..
            } => Duration::from_millis(100),
            Step::Listen { lines, model, .. }
                if matches!(model, Some((_, true)))
                    || lines.iter().any(|t| matches!(t, Take::Generating(_))) =>
            {
                Duration::from_secs(1)
            }
            _ => return Subscription::none(),
        };
        iced::time::every(every).map(|_| Message::Tick)
    }

    fn use_sample(&mut self, path: PathBuf, recorded: bool) -> Task<Message> {
        self.remove_recording();
        if self.name.is_empty() && !recorded {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .clone_into(&mut self.name);
        }
        self.sample = Some(path.clone());
        self.recorded = recorded;
        self.step = Step::Check;
        self.transcript = text_editor::Content::new();
        self.busy = Busy::Transcribing;
        self.notice = None;
        Task::perform(engine::transcribe(path), Message::Transcribed)
    }

    fn remove_recording(&mut self) {
        if self.recorded
            && let Some(path) = self.sample.take()
        {
            let _ = std::fs::remove_file(path);
        }
        self.recorded = false;
    }

    fn transcript_text(&self) -> String {
        self.transcript.text().trim().to_owned()
    }

    #[allow(clippy::too_many_lines)]
    pub fn update(&mut self, message: Message) -> (Task<Message>, Option<Event>) {
        let task = match message {
            Message::StartRecording => {
                if let Step::Record { recorder, problem } = &mut self.step {
                    match Recorder::start() {
                        Ok(started) => {
                            *recorder = Some(started);
                            *problem = None;
                        }
                        Err(error) => *problem = Some(error),
                    }
                }
                Task::none()
            }
            Message::StopRecording => self.stop_recording(),
            Message::Tick => match &self.step {
                Step::Record {
                    recorder: Some(recorder),
                    ..
                } if recorder.stopped() => self.stop_recording(),
                Step::Listen { lines, model, .. } => match model {
                    Some((model, true)) => Task::perform(
                        engine::downloaded(model.model_name.clone()),
                        Message::Downloaded,
                    ),
                    _ => Task::batch(lines.iter().enumerate().filter_map(|(i, take)| match take {
                        Take::Generating(id) => {
                            Some(Task::perform(engine::generation(id.clone()), move |r| {
                                Message::Progress(i, r)
                            }))
                        }
                        _ => None,
                    })),
                },
                _ => Task::none(),
            },
            Message::Choose => pick_file().map(Message::Chosen),
            Message::Chosen(Some(path)) => self.use_sample(path, false),
            Message::Back => {
                self.remove_recording();
                self.sample = None;
                self.busy = Busy::Idle;
                self.step = Step::Record {
                    recorder: None,
                    problem: None,
                };
                Task::none()
            }
            Message::ListenSample => {
                return match self.sample.as_ref().map(std::fs::read) {
                    Some(Ok(bytes)) => (Task::none(), Some(Event::Listen(Arc::new(bytes)))),
                    Some(Err(error)) => {
                        self.notice = Some(error.to_string());
                        (Task::none(), None)
                    }
                    None => (Task::none(), None),
                };
            }
            Message::Transcribed(result) | Message::Fixed(result) => {
                self.busy = Busy::Idle;
                match result {
                    Ok(text) => self.transcript = text_editor::Content::with_text(&text),
                    Err(error) => self.notice = Some(error),
                }
                Task::none()
            }
            Message::Transcript(action) => {
                self.transcript.perform(action);
                Task::none()
            }
            Message::Fix => {
                self.busy = Busy::Fixing;
                self.notice = None;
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
                    self.notice = None;
                    Task::perform(
                        engine::create_voice(
                            self.name.trim().to_owned(),
                            sample.clone(),
                            self.transcript_text(),
                        ),
                        Message::Created,
                    )
                }
                _ => {
                    self.notice =
                        Some("Give the voice a name and check what the recording says.".into());
                    Task::none()
                }
            },
            Message::Created(Ok(voice)) => {
                self.busy = Busy::Idle;
                self.step = Step::Listen {
                    voice: voice.clone(),
                    lines: LINES.iter().map(|_| Take::Waiting).collect(),
                    model: None,
                };
                self.generate_waiting()
            }
            Message::Queued(i, result) => {
                if let Step::Listen { lines, model, .. } = &mut self.step {
                    match result {
                        Ok(id) => lines[i] = Take::Generating(id),
                        Err(GenerateError::Missing(missing)) => {
                            lines[i] = Take::Waiting;
                            if model.is_none() {
                                *model = Some((missing, false));
                            }
                        }
                        Err(GenerateError::Failed(error)) => lines[i] = Take::Failed(error),
                    }
                }
                Task::none()
            }
            Message::Progress(i, Ok(generation)) => {
                let Step::Listen { lines, .. } = &mut self.step else {
                    return (Task::none(), None);
                };
                match (&lines[i], generation.status.as_str()) {
                    (Take::Generating(id), "completed") => {
                        Task::perform(engine::audio(id.clone()), move |r| Message::Audio(i, r))
                    }
                    (Take::Generating(_), "failed") => {
                        lines[i] = Take::Failed(
                            generation
                                .error
                                .unwrap_or_else(|| "This line failed.".into()),
                        );
                        Task::none()
                    }
                    _ => Task::none(),
                }
            }
            Message::Progress(i, Err(error)) | Message::Audio(i, Err(error)) => {
                if let Step::Listen { lines, .. } = &mut self.step {
                    lines[i] = Take::Failed(error);
                }
                Task::none()
            }
            Message::Audio(i, Ok(bytes)) => {
                if let Step::Listen { lines, .. } = &mut self.step {
                    lines[i] = Take::Ready(Arc::new(bytes));
                }
                Task::none()
            }
            Message::Download => {
                if let Step::Listen {
                    model: Some((model, downloading)),
                    ..
                } = &mut self.step
                {
                    *downloading = true;
                    Task::perform(
                        engine::download(model.model_name.clone()),
                        Message::DownloadStarted,
                    )
                } else {
                    Task::none()
                }
            }
            Message::Chosen(None)
            | Message::DownloadStarted(Ok(()))
            | Message::Downloaded(Ok(false)) => Task::none(),
            Message::DownloadStarted(Err(error)) | Message::Downloaded(Err(error)) => {
                if let Step::Listen { model, .. } = &mut self.step {
                    *model = None;
                }
                self.notice = Some(error);
                Task::none()
            }
            Message::Downloaded(Ok(true)) => {
                if let Step::Listen { model, .. } = &mut self.step {
                    *model = None;
                }
                self.generate_waiting()
            }
            Message::Play(i) => {
                if let Step::Listen { lines, .. } = &self.step
                    && let Some(Take::Ready(audio)) = lines.get(i)
                {
                    return (Task::none(), Some(Event::Listen(audio.clone())));
                }
                Task::none()
            }
            Message::Keep => {
                if let Step::Listen { voice, .. } = &self.step {
                    let voice = voice.clone();
                    self.remove_recording();
                    return (Task::none(), Some(Event::Done(Some(voice))));
                }
                Task::none()
            }
            Message::Discard => {
                if let Step::Listen { voice, .. } = &self.step {
                    self.busy = Busy::Discarding;
                    Task::perform(engine::delete_voice(voice.id.clone()), Message::Discarded)
                } else {
                    Task::none()
                }
            }
            Message::Discarded(Ok(())) => {
                // Back to the words, to adjust them or the recording and try again.
                self.busy = Busy::Idle;
                self.step = Step::Check;
                Task::none()
            }
            Message::Created(Err(error)) | Message::Discarded(Err(error)) => {
                self.busy = Busy::Idle;
                self.notice = Some(error);
                Task::none()
            }
            Message::Cancel => {
                if let Step::Listen { voice, .. } = &self.step {
                    // A voice still on trial is not kept.
                    let id = voice.id.clone();
                    self.remove_recording();
                    return (
                        Task::future(engine::delete_voice(id)).discard(),
                        Some(Event::Done(None)),
                    );
                }
                self.remove_recording();
                return (Task::none(), Some(Event::Done(None)));
            }
        };
        (task, None)
    }

    fn stop_recording(&mut self) -> Task<Message> {
        let Step::Record { recorder, problem } = &mut self.step else {
            return Task::none();
        };
        let Some(recorder) = recorder.take() else {
            return Task::none();
        };
        let take = match recorder.finish() {
            Ok(take) => take,
            Err(error) => {
                *problem = Some(error);
                return Task::none();
            }
        };
        if let Some(why) = take.problem() {
            *problem = Some(why);
            return Task::none();
        }
        let path =
            std::env::temp_dir().join(format!("cueframe-recording-{}.wav", uuid::Uuid::new_v4()));
        if let Err(error) = take.write_wav(&path) {
            *problem = Some(error);
            return Task::none();
        }
        self.use_sample(path, true)
    }

    /// Asks for every line that has no take yet.
    fn generate_waiting(&mut self) -> Task<Message> {
        let Step::Listen { voice, lines, .. } = &mut self.step else {
            return Task::none();
        };
        Task::batch(
            lines
                .iter()
                .enumerate()
                .filter(|(_, take)| matches!(take, Take::Waiting))
                .map(|(i, _)| {
                    let (_, words, emotion, pitch_semitones) = LINES[i];
                    let performance = Performance {
                        parts: vec![Part::Text {
                            text: words.to_owned(),
                            style: Style {
                                emotion,
                                pitch_semitones,
                            },
                        }],
                    };
                    Task::perform(engine::generate(voice.clone(), performance), move |r| {
                        Message::Queued(i, r)
                    })
                }),
        )
    }

    pub fn view(&self, ready: bool) -> Element<'_, Message> {
        let (index, body) = match &self.step {
            Step::Record { recorder, problem } => {
                (0, Self::record_view(recorder.as_ref(), problem.as_ref()))
            }
            Step::Check => (1, self.check_view(ready)),
            Step::Listen {
                voice,
                lines,
                model,
            } => (2, self.listen_view(voice, lines, model.as_ref())),
        };
        let steps = ["Record", "Check the words", "Try it out"]
            .iter()
            .enumerate()
            .fold(row![].spacing(18), |r, (i, name)| {
                let label = text(format!("{}  {name}", i + 1)).size(13);
                r.push(if i == index {
                    label.font(style::BOLD).color(style::ACCENT)
                } else {
                    label.color(style::MUTED)
                })
            });
        let mut page = column![
            row![
                text("New voice").size(22).font(style::BOLD),
                Space::new().width(Length::Fill),
                button(text("Cancel").size(13))
                    .style(style::ghost)
                    .on_press_maybe((self.busy == Busy::Idle).then_some(Message::Cancel)),
            ]
            .align_y(Alignment::Center),
            steps,
            container(body)
                .padding(20)
                .width(Length::Fill)
                .style(style::card),
        ]
        .spacing(16)
        .max_width(760);
        if let Some(notice) = &self.notice {
            page = page.push(text(notice).size(13).color(style::WARNING));
        }
        page.into()
    }

    fn record_view<'a>(
        recorder: Option<&Recorder>,
        problem: Option<&'a String>,
    ) -> Element<'a, Message> {
        let (elapsed, level) = recorder.map_or((Duration::ZERO, 0.0), |r| (r.elapsed(), r.level()));
        let action = match recorder {
            None => button(text("Start recording").size(14))
                .padding([8, 18])
                .style(style::primary)
                .on_press(Message::StartRecording),
            Some(_) => button(text("Stop").size(14))
                .padding([8, 18])
                .style(style::primary)
                .on_press(Message::StopRecording),
        };
        let mut body = column![
            style::heading("Read this aloud"),
            style::label(
                "Or say anything you like. Speak as you normally would, close to the microphone, in a quiet room."
            ),
            container(text(PASSAGE).size(17))
                .padding(16)
                .width(Length::Fill)
                .style(style::panel),
            row![
                action,
                text(format!(
                    "{}:{:02} / 0:{}",
                    elapsed.as_secs() / 60,
                    elapsed.as_secs() % 60,
                    record::LIMIT.as_secs()
                ))
                .size(14)
                .font(style::BOLD),
                progress_bar(0.0..=1.0, (level * 2.0).min(1.0))
                    .girth(8)
                    .length(Length::Fill),
            ]
            .spacing(14)
            .align_y(Alignment::Center),
            style::label(format!(
                "Record {} to {} seconds of one person speaking. It stops by itself at {} seconds.",
                record::SHORTEST.as_secs(),
                record::LIMIT.as_secs(),
                record::LIMIT.as_secs()
            )),
        ]
        .spacing(12);
        if let Some(problem) = problem {
            body = body.push(text(problem).size(13).color(style::WARNING));
        }
        body = body.push(
            row![
                style::label("Already have a recording?"),
                button(text("Choose a file…").size(12))
                    .style(style::ghost)
                    .on_press_maybe(recorder.is_none().then_some(Message::Choose)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
        body.into()
    }

    fn check_view(&self, ready: bool) -> Element<'_, Message> {
        let idle = self.busy == Busy::Idle && ready;
        let status = match self.busy {
            Busy::Transcribing => "Writing down what the recording says…",
            Busy::Fixing => "Fixing the transcript…",
            Busy::Creating => "Making the voice…",
            Busy::Idle | Busy::Discarding => {
                "Listen, then make the words match the recording exactly, every um and uh included."
            }
        };
        let file = self
            .sample
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let source = if self.recorded {
            "Your recording".to_owned()
        } else {
            file.to_owned()
        };
        column![
            row![
                text(source).size(14).font(style::BOLD).width(Length::Fill),
                button(text("Listen").size(12))
                    .style(style::ghost)
                    .on_press(Message::ListenSample),
                button(
                    text(if self.recorded {
                        "Record again"
                    } else {
                        "Use another"
                    })
                    .size(12)
                )
                .style(style::ghost)
                .on_press_maybe(idle.then_some(Message::Back)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            style::label(status),
            text_editor(&self.transcript)
                .placeholder("What the recording says")
                .on_action(Message::Transcript)
                .height(130)
                .padding(12)
                .style(style::editor),
            row![
                text_input("Voice name", &self.name)
                    .on_input(Message::Name)
                    .padding(8)
                    .width(240),
                button(text("Fix with AI").size(13))
                    .style(style::ghost)
                    .on_press_maybe(idle.then_some(Message::Fix)),
                Space::new().width(Length::Fill),
                button(text("Create voice").size(13))
                    .style(style::primary)
                    .on_press_maybe(idle.then_some(Message::Create)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(12)
        .into()
    }

    fn listen_view<'a>(
        &'a self,
        voice: &'a Profile,
        lines: &'a [Take],
        model: Option<&'a (MissingModel, bool)>,
    ) -> Element<'a, Message> {
        let idle = self.busy == Busy::Idle;
        let mut body = column![
            style::heading(format!("Hear {}", voice.name)),
            style::label(
                "The new voice says a few different lines. Keep it if it sounds right; discard it to adjust the words or the recording."
            ),
        ]
        .spacing(12);
        if let Some((model, downloading)) = model {
            let size = model
                .size_mb
                .map_or_else(String::new, |mb| format!(" ({:.1} GB)", mb / 1024.0));
            body = body.push(if *downloading {
                style::label(format!("Downloading {}{size}…", model.display_name))
            } else {
                row![
                    style::label(format!(
                        "This voice needs {}{size} before it can speak.",
                        model.display_name
                    )),
                    button(text("Download").size(12))
                        .style(style::primary)
                        .on_press(Message::Download),
                ]
                .spacing(10)
                .align_y(Alignment::Center)
                .into()
            });
        }
        for (i, take) in lines.iter().enumerate() {
            let (label, words, ..) = LINES[i];
            let (state, play): (String, _) = match take {
                Take::Waiting if model.is_some() => ("Waiting for the model".into(), None),
                Take::Waiting | Take::Generating(_) => ("Speaking…".into(), None),
                Take::Ready(_) => (String::new(), Some(Message::Play(i))),
                Take::Failed(error) => (error.clone(), None),
            };
            body = body.push(
                container(
                    row![
                        column![
                            text(label).size(13).font(style::BOLD),
                            text(words).size(13).color(style::MUTED),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        style::label(state),
                        button(text("Play").size(12))
                            .style(style::ghost)
                            .on_press_maybe(play),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([10, 14])
                .style(style::panel),
            );
        }
        body.push(
            row![
                Space::new().width(Length::Fill),
                button(text("Discard").size(13))
                    .style(style::ghost)
                    .on_press_maybe(idle.then_some(Message::Discard)),
                button(text("Keep voice").size(13))
                    .style(style::primary)
                    .on_press_maybe(idle.then_some(Message::Keep)),
            ]
            .spacing(8),
        )
        .into()
    }
}

impl Drop for Flow {
    fn drop(&mut self) {
        self.remove_recording();
    }
}
