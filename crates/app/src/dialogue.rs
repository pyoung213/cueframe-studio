use crate::{
    engine::{self, GenerateError, Profile},
    style,
};
use cueframe_core::{Clip, Micros, Project, Turn, TurnTiming};
use iced::{
    Element, Task,
    widget::{button, row, text},
};
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Message {
    Generate,
    Retry(Uuid),
    Timing(Uuid, TurnTiming),
    Cancel(Uuid),
    Queued(Uuid, Uuid, Result<String, GenerateError>),
    Finished(Uuid, Uuid, Result<Arc<Vec<u8>>, String>),
    Cancelled(Result<(), String>),
}

enum State {
    Queued,
    Speaking(String, iced::task::Handle),
    Buffered(Arc<Vec<u8>>),
    Failed(String),
    Cancelled,
}

struct Job {
    request: Uuid,
    turn: Turn,
    voice: Option<String>,
    original: Option<(Uuid, Clip)>,
    state: State,
    timing: Option<TurnTiming>,
    decision: Option<String>,
}

impl Job {
    fn new(project: &Project, turn: &Turn) -> Self {
        Self {
            request: Uuid::new_v4(),
            turn: turn.clone(),
            voice: voice_for(project, turn),
            original: project
                .turn_clip(turn.id)
                .map(|(track, clip)| (track, clip.clone())),
            state: State::Queued,
            timing: None,
            decision: None,
        }
    }

    fn current(&self, project: &Project, turn: &Turn) -> bool {
        self.turn == *turn
            && self.voice == voice_for(project, turn)
            && self.original.as_ref().map(|(track, clip)| (*track, clip))
                == project.turn_clip(turn.id)
    }
}

fn voice_for(project: &Project, turn: &Turn) -> Option<String> {
    project
        .cast
        .iter()
        .find(|role| role.id == turn.speaker_id)?
        .voice_id
        .clone()
}

#[derive(Default)]
pub struct Queue {
    jobs: HashMap<Uuid, Job>,
    cursor: Micros,
}

impl Queue {
    fn start(&mut self, project: &Project, voices: &[Profile], turn: &Turn) -> Task<Message> {
        let mut job = Job::new(project, turn);
        let id = turn.id;
        let request = job.request;
        let task = if turn.is_untranslated() {
            job.state = State::Failed("Translate this line first; its original take stays.".into());
            Task::none()
        } else if let Some(voice) = voices
            .iter()
            .find(|voice| Some(&voice.id) == job.voice.as_ref())
        {
            Task::perform(
                engine::generate(voice.clone(), turn.performance.clone()),
                move |result| Message::Queued(id, request, result),
            )
        } else {
            job.state = State::Failed("Assign a saved voice first.".into());
            Task::none()
        };
        self.jobs.insert(id, job);
        task
    }

    pub fn update(
        &mut self,
        message: Message,
        project: &Project,
        voices: &[Profile],
        playhead: Micros,
    ) -> Task<Message> {
        match message {
            Message::Generate => {
                if self.jobs.is_empty() {
                    self.cursor = playhead;
                }
                let mut tasks = Vec::new();
                for turn in &project.turns {
                    if self.jobs.contains_key(&turn.id) || turn.is_untranslated() {
                        continue;
                    }
                    if let Some((_, clip)) = project.turn_clip(turn.id)
                        && clip.performance.as_ref() == Some(&turn.performance)
                        && clip.speaker_id == Some(turn.speaker_id)
                        && clip.voice_id == voice_for(project, turn)
                    {
                        continue;
                    }
                    tasks.push(self.start(project, voices, turn));
                }
                return Task::batch(tasks);
            }
            Message::Retry(id) => {
                if let Some(turn) = project.turns.iter().find(|turn| turn.id == id) {
                    if self.jobs.is_empty() {
                        self.cursor = playhead;
                    }
                    return self.start(project, voices, turn);
                }
            }
            Message::Timing(id, timing) => {
                if let Some(job) = self.jobs.get_mut(&id) {
                    job.timing = Some(timing);
                    job.decision = None;
                }
            }
            Message::Cancel(id) => {
                if let Some(job) = self.jobs.get_mut(&id) {
                    job.decision = None;
                    job.request = Uuid::new_v4();
                    if let State::Speaking(generation, handle) =
                        std::mem::replace(&mut job.state, State::Cancelled)
                    {
                        handle.abort();
                        return Task::perform(
                            engine::cancel_generation(generation),
                            Message::Cancelled,
                        );
                    }
                }
            }
            Message::Queued(id, request, result) => {
                let Some(job) = self.jobs.get_mut(&id).filter(|job| job.request == request) else {
                    if let Ok(generation) = result {
                        return Task::perform(
                            engine::cancel_generation(generation),
                            Message::Cancelled,
                        );
                    }
                    return Task::none();
                };
                job.state = match result {
                    Ok(generation) => {
                        let (task, handle) =
                            Task::perform(engine::wait_audio(generation.clone()), move |result| {
                                Message::Finished(id, request, result.map(Arc::new))
                            })
                            .abortable();
                        job.state = State::Speaking(generation, handle.abort_on_drop());
                        return task;
                    }
                    Err(GenerateError::Failed(error)) => State::Failed(error),
                    Err(GenerateError::Missing(model)) => {
                        State::Failed(format!("Download {} in Narration.", model.display_name))
                    }
                };
            }
            Message::Finished(id, request, result) => {
                if let Some(job) = self.jobs.get_mut(&id).filter(|job| job.request == request) {
                    job.state = match result {
                        Ok(bytes) => State::Buffered(bytes),
                        Err(error) => State::Failed(error),
                    };
                }
            }
            Message::Cancelled(_) => {}
        }
        Task::none()
    }

    pub fn next(&mut self, project: &Project) -> Option<(Uuid, Micros, Arc<Vec<u8>>)> {
        self.jobs
            .retain(|id, _| project.turns.iter().any(|turn| turn.id == *id));
        for turn in &project.turns {
            let Some(job) = self.jobs.get_mut(&turn.id) else {
                if let Some((_, clip)) = project.turn_clip(turn.id) {
                    self.cursor = self.cursor.max(clip.end_us());
                }
                continue;
            };
            if matches!(job.state, State::Cancelled) {
                if let Some((_, clip)) = project.turn_clip(turn.id) {
                    self.cursor = self.cursor.max(clip.end_us());
                }
                continue;
            }
            if !job.current(project, turn) {
                job.decision = None;
                job.request = Uuid::new_v4();
                job.state =
                    State::Failed("Changed during generation. Retry to use current edits.".into());
            }
            return match &job.state {
                State::Buffered(bytes) if job.decision.is_none() => {
                    Some((turn.id, self.cursor, bytes.clone()))
                }
                _ => None,
            };
        }
        None
    }

    pub fn follow_ripple(&mut self, before: &Project, after: &Project) {
        for (id, job) in &mut self.jobs {
            if let Some((_, original)) = &mut job.original
                && let Some((_, prior)) = before.turn_clip(*id)
                && original == prior
                && let Some((_, shifted)) = after.turn_clip(*id)
            {
                original.start_us = shifted.start_us;
            }
        }
    }

    pub fn timing(&self, id: Uuid) -> Option<TurnTiming> {
        self.jobs.get(&id)?.timing
    }

    pub fn choose(&mut self, id: Uuid, note: String) {
        if let Some(job) = self.jobs.get_mut(&id) {
            job.decision = Some(note);
        }
    }

    pub fn placed(&mut self, id: Uuid, result: Result<Micros, String>) {
        match result {
            Ok(end) => {
                self.jobs.remove(&id);
                self.cursor = self.cursor.max(end);
            }
            Err(error) => {
                if let Some(job) = self.jobs.get_mut(&id) {
                    job.state = State::Failed(error);
                }
            }
        }
    }

    pub fn label(&self, id: Uuid) -> Option<&str> {
        let job = self.jobs.get(&id)?;
        if job.decision.is_some() {
            return Some("Choose timing");
        }
        Some(match &job.state {
            State::Queued => "Queued",
            State::Speaking(..) => "Generating…",
            State::Buffered(_) => "Waiting for earlier turn",
            State::Cancelled => "Cancelled",
            State::Failed(error) => error,
        })
    }

    pub fn controls(&self, turn: Uuid, rendered: bool) -> Element<'_, Message> {
        let state = self.jobs.get(&turn).map(|job| &job.state);
        let mut actions = row![
            text(
                self.label(turn)
                    .unwrap_or(if rendered { "On timeline" } else { "Pending" })
            )
            .size(12)
        ]
        .spacing(4);
        if matches!(state, Some(State::Failed(_) | State::Cancelled)) {
            actions = actions.push(
                button("Retry")
                    .style(style::ghost)
                    .on_press(Message::Retry(turn)),
            );
        }
        if state.is_some() && !matches!(state, Some(State::Cancelled)) {
            actions = actions.push(
                button("Cancel")
                    .style(style::ghost)
                    .on_press(Message::Cancel(turn)),
            );
        }
        if let Some(note) = self.jobs.get(&turn).and_then(|job| job.decision.as_ref()) {
            let choose = |label, timing| {
                button(text(label).size(12))
                    .style(style::ghost)
                    .on_press(Message::Timing(turn, timing))
            };
            return iced::widget::column![
                text(note).size(12),
                row![
                    choose("Keep timing", TurnTiming::Keep),
                    choose("Ripple", TurnTiming::Ripple)
                ],
                actions
            ]
            .into();
        }
        actions.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::{Performance, Speaker};

    fn script() -> (Project, Queue, Uuid, Uuid) {
        let mut project = Project::new("Exchange");
        for name in ["Host", "Guest"] {
            let speaker = Speaker::new(name.into(), Some(name.into()));
            let id = speaker.id;
            project.set_speaker(speaker).unwrap();
            project
                .add_turn(id, Performance::from_text("Hello"))
                .unwrap();
        }
        let mut queue = Queue::default();
        for turn in &project.turns {
            queue.jobs.insert(turn.id, Job::new(&project, turn));
        }
        let (first, second) = (project.turns[0].id, project.turns[1].id);
        (project, queue, first, second)
    }

    fn finish(queue: &mut Queue, project: &Project, turn: Uuid, request: Uuid) {
        drop(queue.update(
            Message::Finished(turn, request, Ok(Arc::new(vec![1]))),
            project,
            &[],
            0,
        ));
    }

    #[test]
    fn later_audio_waits_for_retry_and_cancel_ignores_late_results() {
        let (project, mut queue, first, second) = script();
        let request = queue.jobs[&second].request;
        finish(&mut queue, &project, second, request);
        assert!(queue.next(&project).is_none());
        let old = queue.jobs[&first].request;
        drop(queue.update(
            Message::Finished(first, old, Err("offline".into())),
            &project,
            &[],
            0,
        ));
        assert!(queue.next(&project).is_none());
        let profile = Profile {
            id: "Host".into(),
            name: "Host".into(),
            language: "en".into(),
            preset_voice_id: None,
            voice_type: "cloned".into(),
        };
        drop(queue.update(Message::Retry(first), &project, &[profile], 0));
        let retry = queue.jobs[&first].request;
        finish(&mut queue, &project, first, old);
        assert!(queue.next(&project).is_none());
        finish(&mut queue, &project, first, retry);
        assert_eq!(queue.next(&project).unwrap().0, first);
        queue.placed(first, Ok(900_000));
        let (id, start, _) = queue.next(&project).unwrap();
        assert_eq!((id, start), (second, 900_000));
        drop(queue.update(Message::Cancel(second), &project, &[], 0));
        finish(&mut queue, &project, second, request);
        assert!(queue.next(&project).is_none());
    }

    #[test]
    fn edited_line_rejects_stale_audio_without_blocking_after_cancel() {
        let (mut project, mut queue, first, second) = script();
        project.turns[0].performance = Performance::from_text("Corrected");
        for turn in [first, second] {
            let request = queue.jobs[&turn].request;
            finish(&mut queue, &project, turn, request);
        }
        assert!(queue.next(&project).is_none());
        drop(queue.update(Message::Cancel(first), &project, &[], 0));
        assert_eq!(queue.next(&project).unwrap().0, second);
    }
}
