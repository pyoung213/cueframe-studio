//! Making a new voice, one screen at a time: record it here (or choose a file), check the words
//! the recording says, then hear the new voice say a few different lines before keeping it.

use crate::audition::{Edit, Line};
use crate::engine::{self, MissingModel, Profile};
use crate::record::{self, Recorder};
use crate::sample_trim::{Edge, Trim};
use crate::style;
use cueframe_core::performance::Emotion;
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
    Trim,
    Loading,
    Check,
    Listen {
        voice: Profile,
        lines: Vec<Line>,
        model: Option<(MissingModel, bool)>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Busy {
    Idle,
    Transcribing,
    Fixing,
    Creating,
    Discarding,
    Keeping,
    Cancelling,
}

pub struct Flow {
    step: Step,
    active_line: usize,
    partner: Option<(Profile, Line)>,
    sample: Option<PathBuf>,
    trim: Option<Trim>,
    source_name: String,
    transcript: text_editor::Content,
    sample_range: Option<std::ops::Range<usize>>,
    request: Option<uuid::Uuid>,
    suggestion: Option<String>,
    previous: Option<String>,
    name: String,
    busy: Busy,
    downloading_speech: bool,
    confirm_cancel: bool,
    notice: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    StartRecording,
    StopRecording,
    Tick,
    Choose,
    Chosen(Option<PathBuf>),
    Loaded(Result<Arc<record::Recording>, String>),
    Trim(Option<(Edge, usize)>),
    Loop,
    Confirm,
    Back,

    ListenSample,
    SpeechDownload(uuid::Uuid, bool),
    Retry,
    Words(uuid::Uuid, Result<String, String>),
    Apply,
    Dismiss,
    Transcript(text_editor::Action),
    Fix,
    Name(String),
    Create,
    Created(Result<Profile, String>),
    Partner(Profile),
    Prompt(Edit),
    Exchange(bool),
    Line(usize, Edit),
    Download,
    Setup(String, Result<engine::VoiceSetup, String>),
    Keep,
    Kept(Result<Profile, String>),
    Discard,
    Discarded(Result<(), String>),
    AskCancel(bool),
    Cancel,
}

pub enum Event {
    Listen(Arc<Vec<u8>>),
    Exchange(Arc<Vec<u8>>, Arc<Vec<u8>>),
    /// The flow is over; the voice was kept if there is one.
    Done(Option<Profile>),
}

impl Flow {
    pub fn record() -> Self {
        Self {
            active_line: 0,
            partner: None,
            step: Step::Record {
                recorder: None,
                problem: None,
            },
            sample: None,
            trim: None,
            source_name: "Your recording".into(),
            transcript: text_editor::Content::new(),
            sample_range: None,
            request: None,
            suggestion: None,
            previous: None,
            name: String::new(),
            busy: Busy::Idle,
            downloading_speech: false,
            confirm_cancel: false,
            notice: None,
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let every = match &self.step {
            Step::Record {
                recorder: Some(_), ..
            } => Duration::from_millis(100),
            Step::Listen {
                model: Some((_, true)),
                ..
            } => Duration::from_secs(1),
            _ => return Subscription::none(),
        };
        iced::time::every(every).map(|_| Message::Tick)
    }

    fn load_file(&mut self, path: PathBuf) -> Task<Message> {
        self.step = Step::Loading;
        self.notice = None;
        self.source_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if self.name.is_empty() {
            self.name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
        }
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || crate::media::voice_sample(&path).map(Arc::new))
                    .await
                    .map_err(|error| error.to_string())?
            },
            Message::Loaded,
        )
    }

    pub fn stop_loop(&mut self) {
        if let Some(trim) = &mut self.trim {
            trim.playback = None;
        }
    }

    fn use_sample(&mut self) -> Task<Message> {
        self.stop_loop();
        let Some(trim) = &self.trim else {
            return Task::none();
        };
        if trim.problem.is_some() {
            return Task::none();
        }
        if self.sample_range.as_ref() == Some(&trim.range) {
            self.step = Step::Check;
            return Task::none();
        }
        let range = trim.range.clone();
        let path =
            std::env::temp_dir().join(format!("cueframe-sample-{}.wav", uuid::Uuid::new_v4()));
        if let Err(error) = trim.selected().write_wav(&path) {
            let _ = std::fs::remove_file(path);
            self.notice = Some(error);
            return Task::none();
        }
        self.remove_recording();
        self.sample_range = Some(range);
        self.sample = Some(path);
        self.step = Step::Check;
        let words = self.transcript_text();
        if !words.is_empty() {
            self.previous = Some(words);
        }
        self.transcript = text_editor::Content::new();
        self.request_words(Busy::Transcribing)
    }

    fn request_words(&mut self, operation: Busy) -> Task<Message> {
        let Some(path) = self.sample.clone() else {
            return Task::none();
        };
        let request = uuid::Uuid::new_v4();
        self.downloading_speech = false;
        self.request = Some(request);
        self.busy = operation;
        self.suggestion = None;
        self.notice = None;
        let reply = move |result| Message::Words(request, result);
        if operation == Busy::Fixing {
            Task::perform(engine::correct(self.transcript_text()), reply)
        } else {
            Task::run(
                iced::stream::channel::<Message>(4, async move |mut output| {
                    let result = crate::speech::text(path, |active| {
                        let _ = output.try_send(Message::SpeechDownload(request, active));
                    })
                    .await;
                    let _ = output.try_send(reply(result));
                }),
                std::convert::identity,
            )
        }
    }

    fn receive_words(&mut self, request: uuid::Uuid, result: Result<String, String>) {
        if self.request != Some(request) {
            return;
        }
        let review = self.busy == Busy::Fixing || !self.transcript_text().is_empty();
        self.request = None;
        self.busy = Busy::Idle;
        match result {
            Ok(text) if text.trim().is_empty() => {
                self.notice = Some("No words returned. Retry or type the transcript.".into());
            }
            Ok(text) if review => self.suggestion = Some(text),
            Ok(text) => self.transcript = text_editor::Content::with_text(&text),
            Err(error) => self.notice = Some(error),
        }
    }

    fn edit_words(&mut self, action: text_editor::Action) {
        if action.is_edit() {
            if self.request.take().is_some() {
                self.busy = Busy::Idle;
            }
            self.suggestion = None;
            self.notice = None;
        }
        self.transcript.perform(action);
    }

    fn remove_recording(&mut self) {
        self.sample_range = None;
        self.request = None;
        self.suggestion = None;
        if let Some(path) = self.sample.take() {
            let _ = std::fs::remove_file(path);
        }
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
            Message::Tick => match &mut self.step {
                Step::Record {
                    recorder: Some(recorder),
                    ..
                } if recorder.stopped() => self.stop_recording(),
                Step::Listen {
                    model: Some((model, true)),
                    ..
                } if model.downloading => {
                    model.downloading = false;
                    let name = model.model_name.clone();
                    Task::perform(engine::voice_setup(name.clone()), move |result| {
                        Message::Setup(name.clone(), result)
                    })
                }
                _ => Task::none(),
            },
            Message::Choose => pick_file().map(Message::Chosen),
            Message::Chosen(Some(path)) => self.load_file(path),
            Message::Loaded(result) => {
                match result {
                    Ok(source) => {
                        self.trim = Some(Trim::new(source));
                        self.step = Step::Trim;
                    }
                    Err(error) => {
                        self.step = Step::Record {
                            recorder: None,
                            problem: Some(error),
                        }
                    }
                }
                Task::none()
            }
            Message::Trim(edit) => {
                if self.busy == Busy::Creating {
                    return (Task::none(), None);
                }
                if let Some(trim) = &mut self.trim {
                    trim.change(edit);
                    if self.sample_range.as_ref() != Some(&trim.range) {
                        self.request = None;
                        self.busy = Busy::Idle;
                        self.step = Step::Trim;
                    }
                    self.notice = None;
                }
                Task::none()
            }
            Message::Loop => {
                if let Some(trim) = &mut self.trim {
                    self.notice = trim.toggle_loop().err();
                }
                Task::none()
            }
            Message::Confirm => self.use_sample(),
            Message::Back => {
                self.remove_recording();
                self.trim = None;
                self.notice = None;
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
            Message::Words(request, result) => {
                self.receive_words(request, result);
                Task::none()
            }
            Message::Transcript(action) => {
                self.edit_words(action);
                Task::none()
            }
            Message::SpeechDownload(request, active) => {
                if self.request == Some(request) {
                    self.downloading_speech = active;
                }
                Task::none()
            }
            Message::Retry if self.request.is_some() => Task::none(),
            Message::Retry => self.request_words(Busy::Transcribing),
            Message::Fix => self.request_words(Busy::Fixing),
            Message::Apply => {
                if let Some(text) = self.suggestion.take() {
                    self.transcript = text_editor::Content::with_text(&text);
                }
                Task::none()
            }
            Message::Dismiss => {
                self.suggestion = None;
                Task::none()
            }
            Message::Name(name) => {
                self.name = name;
                Task::none()
            }
            Message::Create if self.busy != Busy::Idle || !matches!(self.step, Step::Check) => {
                Task::none()
            }
            Message::Create => match &self.sample {
                Some(sample)
                    if !self.name.trim().is_empty() && !self.transcript_text().is_empty() =>
                {
                    if let Some(trim) = &mut self.trim {
                        trim.playback = None;
                    }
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
                    lines: vec![Line::new(LINES[0])],
                    model: None,
                };
                self.generate_waiting()
            }
            Message::Partner(profile) => {
                let mut prompt = Line::new((
                    "Opening line",
                    "What should we try first?",
                    Emotion::Neutral,
                    0.,
                ));
                let task = prompt.generate(profile.clone());
                self.partner = Some((profile, prompt));
                task.map(Message::Prompt)
            }
            Message::Prompt(edit) => {
                let (Some((partner, line)), Step::Listen { model, .. }) =
                    (&mut self.partner, &mut self.step)
                else {
                    return (Task::none(), None);
                };
                if let Edit::Play(previous) = edit {
                    return (Task::none(), line.take(previous).map(Event::Listen));
                }
                line.edit(edit, partner, model).map(Message::Prompt)
            }
            Message::Exchange(previous) => return (Task::none(), self.exchange(previous)),
            Message::Line(index, Edit::Select) => {
                self.active_line = index;
                Task::none()
            }
            Message::Line(index, edit) => {
                let Step::Listen {
                    lines,
                    voice,
                    model,
                } = &mut self.step
                else {
                    return (Task::none(), None);
                };
                let Some(line) = lines.get_mut(index) else {
                    return (Task::none(), None);
                };
                if let Edit::Play(previous) = edit {
                    return (Task::none(), line.take(previous).map(Event::Listen));
                }
                line.edit(edit, voice, model)
                    .map(move |edit| Message::Line(index, edit))
            }
            Message::Download => {
                if let Step::Listen {
                    model: Some((model, downloading)),
                    ..
                } = &mut self.step
                {
                    if *downloading {
                        return (Task::none(), None);
                    }
                    *downloading = true;
                    self.notice = None;
                    let name = model.model_name.clone();
                    Task::perform(engine::download(name.clone()), move |result| {
                        Message::Setup(
                            name.clone(),
                            result.map(|()| engine::VoiceSetup::Waiting(None)),
                        )
                    })
                } else {
                    Task::none()
                }
            }
            Message::Chosen(None) => Task::none(),
            Message::Setup(name, result) => {
                let Step::Listen { model: slot, .. } = &mut self.step else {
                    return (Task::none(), None);
                };
                let Some((model, active)) = slot else {
                    return (Task::none(), None);
                };
                if !*active || model.model_name != name {
                    return (Task::none(), None);
                }
                match result {
                    Ok(engine::VoiceSetup::Waiting(progress)) => {
                        model.downloading = true;
                        model.progress = progress;
                        Task::none()
                    }
                    Ok(engine::VoiceSetup::Ready) => {
                        *slot = None;
                        self.generate_waiting()
                    }
                    Err(error) => {
                        model.downloading = false;
                        model.progress = None;
                        *active = false;
                        self.notice = Some(error);
                        Task::none()
                    }
                }
            }
            Message::Keep => self.finish_audition(Busy::Keeping),
            Message::Kept(Ok(voice)) => return (Task::none(), Some(Event::Done(Some(voice)))),
            Message::Discard => self.finish_audition(Busy::Discarding),
            Message::Discarded(Ok(())) if self.busy == Busy::Cancelling => {
                return (Task::none(), Some(Event::Done(None)));
            }
            Message::Discarded(Ok(())) => {
                self.busy = Busy::Idle;
                self.partner = None;
                self.step = Step::Check;
                Task::none()
            }
            Message::Created(Err(error))
            | Message::Discarded(Err(error))
            | Message::Kept(Err(error)) => {
                self.busy = Busy::Idle;
                self.notice = Some(error);
                Task::none()
            }
            Message::AskCancel(confirm) => {
                self.confirm_cancel = confirm;
                Task::none()
            }
            Message::Cancel if matches!(self.step, Step::Listen { .. }) => {
                self.finish_audition(Busy::Cancelling)
            }
            Message::Cancel => return (Task::none(), Some(Event::Done(None))),
        };
        (task, None)
    }

    fn finish_audition(&mut self, operation: Busy) -> Task<Message> {
        let Step::Listen { voice, lines, .. } = &self.step else {
            return Task::none();
        };
        if self.busy != Busy::Idle {
            return Task::none();
        }
        self.notice = None;
        if operation == Busy::Keeping {
            if !lines.iter().any(|line| line.current.is_some()) {
                self.notice = Some("Wait for a playable line before keeping this voice.".into());
                return Task::none();
            }
            self.busy = operation;
            Task::perform(engine::keep_audition(voice.id.clone()), Message::Kept)
        } else {
            self.busy = operation;
            Task::perform(
                engine::discard_audition(voice.id.clone()),
                Message::Discarded,
            )
        }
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
        if take.samples.is_empty() {
            *problem = Some("No sound captured. Try recording again.".into());
            return Task::none();
        }
        self.source_name = "Your recording".into();
        self.trim = Some(Trim::new(Arc::new(take)));
        self.step = Step::Trim;
        Task::none()
    }

    /// Asks for every line that has no take yet.
    fn generate_waiting(&mut self) -> Task<Message> {
        let Step::Listen { voice, lines, .. } = &mut self.step else {
            return Task::none();
        };
        let partner = self
            .partner
            .as_mut()
            .filter(|(_, line)| line.waiting)
            .map(|(profile, line)| line.generate(profile.clone()).map(Message::Prompt));
        Task::batch(
            lines
                .iter_mut()
                .enumerate()
                .filter(|(_, line)| line.waiting)
                .map(|(index, line)| {
                    line.generate(voice.clone())
                        .map(move |edit| Message::Line(index, edit))
                })
                .chain(partner),
        )
    }

    fn exchange(&self, previous: bool) -> Option<Event> {
        let Step::Listen { lines, .. } = &self.step else {
            return None;
        };
        let (_, prompt) = self.partner.as_ref()?;
        Some(Event::Exchange(
            prompt.take(false)?,
            lines.get(self.active_line)?.take(previous)?,
        ))
    }

    pub fn view<'a>(&'a self, ready: bool, profiles: &'a [Profile]) -> Element<'a, Message> {
        if self.confirm_cancel {
            return column![
                style::heading("Discard this voice draft?"),
                row![
                    button("Continue editing")
                        .style(style::primary)
                        .on_press(Message::AskCancel(false)),
                    button("Discard draft")
                        .style(style::ghost)
                        .on_press(Message::Cancel)
                ]
                .spacing(12)
            ]
            .spacing(20)
            .into();
        }
        let (title, body) = match &self.step {
            Step::Record { recorder, problem } => (
                "Record a sample",
                Self::record_view(recorder.as_ref(), problem.as_ref()),
            ),
            Step::Loading => ("Import", style::label("Reading audio…")),
            Step::Trim => ("Check recording", self.trim_view(ready)),
            Step::Check => (
                "Check recording",
                column![self.trim_view(ready), self.check_view(ready)]
                    .spacing(16)
                    .into(),
            ),
            Step::Listen {
                voice,
                lines,
                model,
            } => (
                "Preview voice",
                self.listen_view(voice, lines, model.as_ref(), profiles),
            ),
        };
        let mut page = column![
            row![
                text(title).size(24).font(style::BOLD),
                Space::new().width(Length::Fill),
                button("Cancel")
                    .style(style::nav(false))
                    .on_press_maybe((self.busy == Busy::Idle).then_some(Message::AskCancel(true))),
            ]
            .align_y(Alignment::Center),
            body,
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
            style::label(recorder.map_or_else(
                || "Default microphone".to_owned(),
                |input| input.device.clone()
            )),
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
            style::label("5–30 seconds · One speaker"),
        ]
        .spacing(12);
        if let Some(problem) = problem {
            body = body.push(text(problem).size(13).color(style::WARNING));
        }
        body = body.push(
            row![
                button(text("Import recording…").size(12))
                    .style(style::ghost)
                    .on_press_maybe(recorder.is_none().then_some(Message::Choose)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
        body.into()
    }

    fn trim_view(&self, ready: bool) -> Element<'_, Message> {
        let Some(trim) = &self.trim else {
            return style::label("No audio loaded");
        };
        let range = &trim.range;
        let looping = trim.playback.is_some();
        let review = matches!(self.step, Step::Check);
        column![
            style::label(format!(
                "{}   ·   Drag either edge to select 5–30 seconds.",
                self.source_name
            )),
            iced::widget::canvas(trim).width(Length::Fill).height(120),
            row![
                text(format!(
                    "{:.2} – {:.2} s",
                    trim.seconds(range.start),
                    trim.seconds(range.end)
                )),
                Space::new().width(Length::Fill),
                text(format!("{:.2} s selected", trim.seconds(range.len()))).color(style::ACCENT)
            ],
            text(trim.problem.as_deref().unwrap_or_default())
                .size(14)
                .color(style::WARNING),
            row![
                button(if looping {
                    "Stop loop"
                } else {
                    "Loop selection"
                })
                .style(style::ghost)
                .on_press(Message::Loop),
                button("Reset")
                    .style(style::ghost)
                    .on_press(Message::Trim(None)),
                button("Start over")
                    .style(style::nav(false))
                    .on_press_maybe((self.busy == Busy::Idle).then_some(Message::Back)),
                Space::new().width(Length::Fill),
                if review {
                    Element::from(Space::new())
                } else {
                    Element::from(
                        button(if self.sample_range.as_ref() == Some(range) {
                            "Review transcript"
                        } else {
                            "Transcribe selection"
                        })
                        .style(style::primary)
                        .on_press_maybe(
                            (ready && trim.problem.is_none()).then_some(Message::Confirm),
                        ),
                    )
                }
            ]
            .spacing(8)
        ]
        .spacing(12)
        .into()
    }

    fn check_view(&self, ready: bool) -> Element<'_, Message> {
        let idle = self.busy == Busy::Idle && ready;
        let status = match self.busy {
            Busy::Transcribing if self.downloading_speech => "Downloading speech model…",
            Busy::Transcribing => "Transcribing…",
            Busy::Fixing => "Fixing the transcript…",
            Busy::Creating => "Making the voice…",
            Busy::Idle | Busy::Discarding | Busy::Keeping | Busy::Cancelling => "Transcript",
        };
        let has_words = !self.transcript_text().is_empty();
        let mut body = column![
            row![
                style::label(status),
                Space::new().width(Length::Fill),
                button("Retry transcript")
                    .style(style::ghost)
                    .on_press_maybe(idle.then_some(Message::Retry))
            ]
            .align_y(Alignment::Center),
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
                    .on_press_maybe((idle && has_words).then_some(Message::Fix)),
                Space::new().width(Length::Fill),
                button(text("Generate preview").size(13))
                    .style(style::primary)
                    .on_press_maybe(
                        (idle
                            && !self.name.trim().is_empty()
                            && has_words
                            && self.suggestion.is_none())
                        .then_some(Message::Create)
                    ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(12);
        if let Some(words) = &self.suggestion {
            body = body.push(
                container(
                    column![
                        style::heading("Suggested words"),
                        text(words),
                        style::label(
                            "Compare with the recording. Keep every filler and repeated word."
                        ),
                        row![
                            button("Keep my words")
                                .style(style::ghost)
                                .on_press(Message::Dismiss),
                            button("Use suggestion")
                                .style(style::primary)
                                .on_press(Message::Apply)
                        ]
                        .spacing(8)
                    ]
                    .spacing(8),
                )
                .padding(12)
                .style(style::panel),
            );
        }
        if let Some(previous) = &self.previous {
            body = body.push(style::label(format!(
                "Previous selection · reference only\n{previous}"
            )));
        }
        body.into()
    }

    fn conversation<'a>(&'a self, profiles: &'a [Profile], idle: bool) -> Element<'a, Message> {
        let mut body = column![].spacing(8);
        if !profiles.is_empty() {
            body = body.push(
                row![
                    style::label("Try a conversation"),
                    iced::widget::pick_list(
                        profiles,
                        self.partner.as_ref().map(|(profile, _)| profile.clone()),
                        Message::Partner
                    )
                    .placeholder("Choose a saved voice")
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        if let Some((_, prompt)) = &self.partner {
            body = body.push(
                container(prompt.view(idle).map(Message::Prompt))
                    .padding(12)
                    .style(style::panel),
            );
        }
        body.into()
    }

    fn listen_view<'a>(
        &'a self,
        voice: &'a Profile,
        lines: &'a [Line],
        model: Option<&'a (MissingModel, bool)>,
        profiles: &'a [Profile],
    ) -> Element<'a, Message> {
        let idle = self.busy == Busy::Idle;
        let mut body = column![style::heading(format!("Preview {}", voice.name))].spacing(12);
        if let Some((model, downloading)) = model {
            let size = model
                .size_mb
                .map_or_else(String::new, |mb| format!(" ({:.1} GB)", mb / 1024.0));
            body = body.push(if *downloading {
                let progress = model
                    .progress
                    .map_or_else(String::new, |value| format!(" · {value:.0}%"));
                style::label(format!(
                    "Downloading {}{size}{progress}",
                    model.display_name
                ))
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
        body = body.push(
            row![
                button("Play original")
                    .style(style::ghost)
                    .on_press(Message::ListenSample),
                style::label("Use | for a pause.")
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        body = body.push(self.conversation(profiles, idle));
        for (index, line) in lines.iter().enumerate() {
            body = body.push(
                container(
                    line.view(idle && self.active_line == index)
                        .map(move |edit| Message::Line(index, edit)),
                )
                .padding(12)
                .style(style::panel),
            );
            if self.partner.is_some() && index == self.active_line {
                let play = |label, previous| {
                    button(text(label).size(13))
                        .style(style::ghost)
                        .on_press_maybe(
                            (idle && self.exchange(previous).is_some())
                                .then_some(Message::Exchange(previous)),
                        )
                };
                body = body.push(
                    row![
                        play("Play exchange", false),
                        play("With previous reply", true)
                    ]
                    .spacing(8),
                );
            }
        }
        body.push(
            row![
                Space::new().width(Length::Fill),
                button(text("Back").size(13))
                    .style(style::ghost)
                    .on_press_maybe(idle.then_some(Message::Discard)),
                button(text("Save voice").size(13))
                    .style(style::primary)
                    .on_press_maybe(
                        (idle && lines.iter().any(|line| line.current.is_some()))
                            .then_some(Message::Keep)
                    ),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_flow() -> Flow {
        let mut flow = Flow::record();
        flow.trim = Some(Trim::new(Arc::new(record::Recording {
            samples: vec![0.3; 6000],
            rate: 1000,
        })));
        let _ = flow.use_sample();
        flow
    }

    #[test]
    fn changing_range_rejects_old_transcript_and_preserves_corrections() {
        let mut flow = sample_flow();
        let stale = flow.request.unwrap();
        flow.transcript = text_editor::Content::with_text("Corrected");
        let _ = flow.update(Message::Trim(Some((Edge::End, 5500))));
        flow.receive_words(stale, Ok("Stale".into()));
        assert_eq!(flow.transcript_text(), "Corrected");
        let _ = flow.use_sample();
        assert_eq!(flow.previous.as_deref(), Some("Corrected"));
    }

    #[test]
    fn cancelling_discard_keeps_the_sample() {
        let mut flow = sample_flow();
        let range = flow.sample_range.clone();
        for confirm in [true, false] {
            assert!(flow.update(Message::AskCancel(confirm)).1.is_none());
        }
        assert_eq!(flow.sample_range, range);
        assert!(matches!(flow.step, Step::Check));
    }

    #[test]
    fn preview_waits_for_its_model_and_recovers_after_a_stopped_download() {
        let mut flow = sample_flow();
        let name = "trial".to_string();
        let voice = Profile {
            id: name.clone(),
            name: name.clone(),
            language: "en".into(),
            preset_voice_id: None,
            voice_type: "cloned".into(),
        };
        let missing = MissingModel {
            model_name: name.clone(),
            display_name: name.clone(),
            size_mb: None,
            downloading: true,
            progress: None,
        };
        flow.step = Step::Listen {
            voice,
            lines: vec![Line::new(LINES[0])],
            model: Some((missing, true)),
        };
        let _ = flow.update(Message::Line(0, Edit::Generate));
        let _ = flow.update(Message::Setup(
            "other".into(),
            Ok(engine::VoiceSetup::Ready),
        ));
        let _ = flow.update(Message::Setup(name.clone(), Err("Offline".into())));
        assert!(
            matches!(&flow.step,Step::Listen{model:Some((_,false)),lines,..} if lines[0].waiting)
        );
        let _ = flow.update(Message::Download);
        let _ = flow.update(Message::Setup(name, Ok(engine::VoiceSetup::Ready)));
        assert!(matches!(&flow.step,Step::Listen{model:None,lines,..} if !lines[0].waiting));
    }

    #[test]
    fn exchange_keeps_the_opening_line_for_both_replies_and_discards_privately() {
        let mut flow = sample_flow();
        let range = flow.sample_range.clone();
        let profile = |name: &str| Profile {
            id: name.into(),
            name: name.into(),
            language: "en".into(),
            preset_voice_id: None,
            voice_type: "cloned".into(),
        };
        let mut prompt = Line::new(LINES[0]);
        prompt.current = Some(Arc::new(vec![1]));
        let mut reply = Line::new(LINES[1]);
        reply.current = Some(Arc::new(vec![2]));
        reply.previous = Some(Arc::new(vec![3]));
        flow.step = Step::Listen {
            voice: profile("Private"),
            lines: vec![reply],
            model: None,
        };
        flow.partner = Some((profile("Saved"), prompt));
        flow.busy = Busy::Idle;
        for (previous, expected) in [(false, 2), (true, 3)] {
            let (_, Some(Event::Exchange(first, second))) =
                flow.update(Message::Exchange(previous))
            else {
                panic!("missing exchange")
            };
            assert_eq!((first[0], second[0]), (1, expected));
        }
        let _ = flow.update(Message::Discarded(Ok(())));
        assert!(flow.partner.is_none());
        assert_eq!(flow.sample_range, range);
        assert!(flow.exchange(false).is_none());
    }

    #[test]
    fn new_selection_invalidates_old_words_and_removes_old_wav() {
        let mut flow = sample_flow();
        let old_request = flow.request.unwrap();
        let old_path = flow.sample.clone().unwrap();
        flow.transcript = text_editor::Content::with_text("um, hello");
        let _ = flow.use_sample();
        assert_eq!(flow.transcript_text(), "um, hello");
        flow.trim.as_mut().unwrap().change(Some((Edge::Start, 500)));
        let _ = flow.use_sample();
        let _ = flow.update(Message::Words(old_request, Ok("stale".into())));
        assert!(!old_path.exists());
        assert_eq!(flow.transcript_text(), "");
        assert_eq!(flow.previous.as_deref(), Some("um, hello"));
        assert!(flow.request.is_some());
        let path = flow.sample.clone().unwrap();
        drop(flow);
        assert!(!path.exists());
    }

    #[test]
    fn manual_edits_win_and_correction_requires_review() {
        let mut flow = sample_flow();
        let request = flow.request.unwrap();
        let _ = flow.update(Message::Transcript(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new("um hello".into())),
        )));
        let _ = flow.update(Message::Words(request, Ok("late".into())));
        let _ = flow.update(Message::Fix);
        let _ = flow.update(Message::Words(flow.request.unwrap(), Err("offline".into())));
        assert_eq!(flow.transcript_text(), "um hello");
        let _ = flow.update(Message::Retry);
        let _ = flow.update(Message::Words(flow.request.unwrap(), Ok("hello".into())));
        let _ = flow.update(Message::Dismiss);
        let _ = flow.update(Message::Fix);
        let _ = flow.update(Message::Words(
            flow.request.unwrap(),
            Ok("Um, hello.".into()),
        ));
        assert_eq!(flow.transcript_text(), "um hello");
        assert_eq!(flow.suggestion.as_deref(), Some("Um, hello."));
        let _ = flow.update(Message::Apply);
        assert_eq!(flow.transcript_text(), "Um, hello.");
    }
}
