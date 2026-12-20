use crate::{
    engine::{self, GenerateError, Profile},
    style,
};
use cueframe_core::{Clip, Direction, Micros, Project, Turn, TurnTiming};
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
    CancelAll,
    Queued(Uuid, Uuid, Result<String, GenerateError>),
    Finished(Uuid, Uuid, Result<Arc<Vec<u8>>, String>),
    Cancelled(Result<(), String>),
}

enum State {
    Queued,
    /// Handed to the engine, which has not named the generation yet.
    Sending,
    Speaking(String, iced::task::Handle),
    Buffered(Arc<Vec<u8>>),
    Failed(String),
    Cancelled,
    /// Studio closed, or left the project, before this line was placed.
    Interrupted,
}

/// Said of a spoken line whose length moves the rest.
pub const CHOOSE: &str = "Choose timing";

/// How far a line has come, for the list of work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Queued,
    Running,
    /// Spoken; an earlier line or a timing choice holds it.
    Held,
    Failed,
    Cancelled,
    Interrupted,
}

struct Job {
    request: Uuid,
    turn: Turn,
    voice: Option<String>,
    direction: Direction,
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
            direction: direction_for(project, turn),
            original: project
                .turn_clip(turn.id)
                .map(|(track, clip)| (track, clip.clone())),
            state: State::Queued,
            timing: None,
            decision: None,
        }
    }

    /// Whether its result is still wanted and coming, or waiting to be placed.
    fn waiting(&self) -> bool {
        matches!(
            self.state,
            State::Queued | State::Sending | State::Speaking(..) | State::Buffered(_)
        )
    }

    /// Takes over edits made before the engine got the line.
    fn follow(&mut self, project: &Project, turn: &Turn) {
        if !self.current(project, turn) {
            *self = Self::new(project, turn);
        }
    }

    fn current(&self, project: &Project, turn: &Turn) -> bool {
        self.turn == *turn
            && self.voice == voice_for(project, turn)
            && self.direction == direction_for(project, turn)
            && self.original.as_ref().map(|(track, clip)| (*track, clip))
                == project.turn_clip(turn.id)
    }
}

fn direction_for(project: &Project, turn: &Turn) -> Direction {
    project.direction(&turn.performance, Some(turn.speaker_id))
}

fn voice_for(project: &Project, turn: &Turn) -> Option<String> {
    project
        .cast
        .iter()
        .find(|role| role.id == turn.speaker_id)?
        .voice_id
        .clone()
}

/// Whether the line on the timeline is this one, as written and cast now.
fn rendered(project: &Project, turn: &Turn) -> bool {
    project.turn_clip(turn.id).is_some_and(|(_, clip)| {
        clip.performance.as_ref() == Some(&turn.performance)
            && clip.speaker_id == Some(turn.speaker_id)
            && clip.voice_id == voice_for(project, turn)
            && !project.outdated(clip)
    })
}

/// The script's lines on their way through the engine, which speaks one at a time.
#[derive(Default)]
pub struct Queue {
    jobs: HashMap<Uuid, Job>,
    /// Where the next line goes at the earliest, once a run has begun.
    cursor: Option<Micros>,
    /// Lines placed in this run, first to last.
    done: Vec<Uuid>,
    /// Generations nobody waits for any more, to be canceled.
    stray: Vec<String>,
}

impl Queue {
    pub fn stage(&self, turn: Uuid) -> Option<Stage> {
        Some(match self.jobs.get(&turn)?.state {
            State::Queued => Stage::Queued,
            State::Sending | State::Speaking(..) => Stage::Running,
            State::Buffered(_) => Stage::Held,
            State::Failed(_) => Stage::Failed,
            State::Cancelled => Stage::Cancelled,
            State::Interrupted => Stage::Interrupted,
        })
    }

    /// The engine's answer for a line it has now, as if it had come.
    #[cfg(test)]
    pub fn spoken(&self, turn: Uuid, result: Result<Vec<u8>, String>) -> Message {
        Message::Finished(turn, self.jobs[&turn].request, result.map(Arc::new))
    }

    pub fn done(&self) -> &[Uuid] {
        &self.done
    }

    /// Whether lines are still to be spoken or placed, and leaving would interrupt them.
    pub fn waiting(&self) -> bool {
        self.jobs.values().any(Job::waiting)
    }

    /// Whether the engine still has lines to speak, or will get them.
    pub fn busy(&self) -> bool {
        self.jobs.values().any(|job| {
            matches!(
                job.state,
                State::Queued | State::Sending | State::Speaking(..)
            )
        })
    }

    /// Lines to bring back if Studio closes now, in no order.
    pub fn unfinished(&self) -> Vec<Uuid> {
        let wanted = |job: &&Job| !matches!(job.state, State::Cancelled);
        let mut ids: Vec<_> = self
            .jobs
            .values()
            .filter(wanted)
            .map(|job| job.turn.id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Lists lines an earlier session left unfinished, unless they did reach the timeline.
    pub fn interrupted(&mut self, project: &Project, lines: &[Uuid]) {
        for turn in &project.turns {
            if lines.contains(&turn.id) && !rendered(project, turn) {
                let mut job = Job::new(project, turn);
                job.state = State::Interrupted;
                self.jobs.insert(turn.id, job);
            }
        }
    }

    /// The engine is gone for good: what waits for it fails, and can be retried.
    pub fn engine_failed(&mut self, why: &str) {
        for job in self.jobs.values_mut() {
            if matches!(job.state, State::Queued) {
                job.state = State::Failed(why.to_owned());
            }
        }
    }

    /// Forgets what is over: placed, canceled and interrupted lines.
    pub fn clear(&mut self) {
        self.done.clear();
        self.jobs
            .retain(|_, job| !matches!(job.state, State::Cancelled | State::Interrupted));
    }

    /// Ends the queue, canceling what the engine is speaking for it.
    pub fn stop(&mut self) -> Task<Message> {
        for (_, job) in self.jobs.drain() {
            self.stray.extend(generation(job.state));
        }
        self.cancel_stray()
    }

    fn cancel_stray(&mut self) -> Task<Message> {
        Task::batch(
            self.stray
                .drain(..)
                .map(|id| Task::perform(engine::cancel_generation(id), Message::Cancelled)),
        )
    }

    /// Hands the engine the next line in script order when it has none of ours. `voices` is
    /// `None` until the engine and its voices are there.
    pub fn pump(&mut self, project: &Project, voices: Option<&[Profile]>) -> Task<Message> {
        self.forget_removed(project);
        let canceling = self.cancel_stray();
        let Some(voices) = voices else {
            return canceling;
        };
        let speaking = |job: &Job| matches!(job.state, State::Sending | State::Speaking(..));
        if self.jobs.values().any(speaking) {
            return canceling;
        }
        for turn in &project.turns {
            let Some(job) = self.jobs.get_mut(&turn.id) else {
                continue;
            };
            if !matches!(job.state, State::Queued) {
                continue;
            }
            job.follow(project, turn);
            let voice = voices.iter().find(|v| Some(&v.id) == job.voice.as_ref());
            let Some(voice) = voice else {
                job.state = State::Failed("Assign a saved voice first.".into());
                continue;
            };
            let (id, request) = (turn.id, job.request);
            job.state = State::Sending;
            let sending = Task::perform(
                engine::generate(voice.clone(), job.direction.sent(&turn.performance)),
                move |result| Message::Queued(id, request, result),
            );
            return Task::batch([canceling, sending]);
        }
        canceling
    }

    fn forget_removed(&mut self, project: &Project) {
        let kept = |id: &Uuid| project.turns.iter().any(|turn| turn.id == *id);
        let removed: Vec<_> = self.jobs.keys().filter(|id| !kept(id)).copied().collect();
        for id in removed {
            if let Some(job) = self.jobs.remove(&id) {
                self.stray.extend(generation(job.state));
            }
        }
    }

    fn enqueue(&mut self, project: &Project, turn: &Turn, playhead: Micros) {
        if !self.waiting() {
            self.done.clear();
        }
        self.cursor.get_or_insert(playhead);
        let mut job = Job::new(project, turn);
        if turn.is_untranslated() {
            job.state = State::Failed("Translate this line first; its original take stays.".into());
        }
        self.jobs.insert(turn.id, job);
    }

    pub fn update(
        &mut self,
        message: Message,
        project: &Project,
        playhead: Micros,
    ) -> Task<Message> {
        match message {
            Message::Generate => {
                self.begin();
                for turn in &project.turns {
                    let keep = |job: &Job| job.waiting() || matches!(job.state, State::Cancelled);
                    if self.jobs.get(&turn.id).is_some_and(keep)
                        || turn.is_untranslated()
                        || rendered(project, turn)
                    {
                        continue;
                    }
                    self.enqueue(project, turn, playhead);
                }
            }
            Message::Retry(id) => {
                self.begin();
                if let Some(turn) = project.turns.iter().find(|turn| turn.id == id) {
                    self.enqueue(project, turn, playhead);
                }
            }
            Message::CancelAll => {
                for job in self.jobs.values_mut().filter(|job| job.waiting()) {
                    job.decision = None;
                    job.request = Uuid::new_v4();
                    let was = std::mem::replace(&mut job.state, State::Cancelled);
                    self.stray.extend(generation(was));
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
                    let was = std::mem::replace(&mut job.state, State::Cancelled);
                    self.stray.extend(generation(was));
                }
            }
            Message::Queued(id, request, result) => {
                let Some(job) = self.jobs.get_mut(&id).filter(|job| job.request == request) else {
                    self.stray.extend(result);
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

    /// With nothing waiting and nothing to go after, a run starts from the playhead.
    fn begin(&mut self) {
        let over = |job: &Job| matches!(job.state, State::Cancelled | State::Interrupted);
        if self.jobs.values().all(over) {
            self.cursor = None;
        }
    }

    pub fn next(&mut self, project: &Project) -> Option<(Uuid, Micros, Arc<Vec<u8>>)> {
        self.forget_removed(project);
        for turn in &project.turns {
            let Some(job) = self.jobs.get_mut(&turn.id) else {
                past(&mut self.cursor, project, turn);
                continue;
            };
            if matches!(job.state, State::Cancelled | State::Interrupted) {
                past(&mut self.cursor, project, turn);
                continue;
            }
            if matches!(job.state, State::Queued) {
                job.follow(project, turn);
            } else if !job.current(project, turn) {
                job.decision = None;
                job.request = Uuid::new_v4();
                let failed =
                    State::Failed("Changed during generation. Retry to use current edits.".into());
                self.stray
                    .extend(generation(std::mem::replace(&mut job.state, failed)));
            }
            return match &job.state {
                State::Buffered(bytes) if job.decision.is_none() => {
                    Some((turn.id, self.cursor.unwrap_or_default(), bytes.clone()))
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
                self.done.retain(|done| *done != id);
                self.done.push(id);
                self.cursor = self.cursor.max(Some(end));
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
            return Some(CHOOSE);
        }
        Some(match &job.state {
            State::Queued => "Queued",
            State::Sending | State::Speaking(..) => "Generating…",
            State::Buffered(_) => "Waiting for earlier turn",
            State::Cancelled => "Cancelled",
            State::Interrupted => "Not finished last time",
            State::Failed(error) => error,
        })
    }

    /// `take` says whether the line has one on the timeline and, if so, whether it is outdated.
    pub fn controls(&self, turn: Uuid, take: Option<bool>) -> Element<'_, Message> {
        let state = self.jobs.get(&turn).map(|job| &job.state);
        let mut actions = row![
            text(self.label(turn).unwrap_or(match take {
                Some(true) => crate::direction::OUTDATED,
                Some(false) => "On timeline",
                None => "Pending",
            }))
            .size(12)
        ]
        .spacing(4);
        if matches!(
            state,
            Some(State::Failed(_) | State::Cancelled | State::Interrupted)
        ) {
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

/// The engine's name for what it is speaking. The wait for it stops.
fn generation(state: State) -> Option<String> {
    match state {
        State::Speaking(generation, wait) => {
            wait.abort();
            Some(generation)
        }
        _ => None,
    }
}

/// Moves the place for the next line past this one's clip.
fn past(cursor: &mut Option<Micros>, project: &Project, turn: &Turn) {
    if let (Some(cursor), Some((_, clip))) = (cursor, project.turn_clip(turn.id)) {
        *cursor = (*cursor).max(clip.end_us());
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
        drop(queue.update(Message::Retry(first), &project, 0));
        drop(queue.pump(&project, Some(&[profile])));
        let retry = queue.jobs[&first].request;
        finish(&mut queue, &project, first, old);
        assert!(queue.next(&project).is_none());
        finish(&mut queue, &project, first, retry);
        assert_eq!(queue.next(&project).unwrap().0, first);
        queue.placed(first, Ok(900_000));
        let (id, start, _) = queue.next(&project).unwrap();
        assert_eq!((id, start), (second, 900_000));
        drop(queue.update(Message::Cancel(second), &project, 0));
        finish(&mut queue, &project, second, request);
        assert!(queue.next(&project).is_none());
    }

    #[test]
    fn a_new_pronunciation_remakes_only_the_lines_it_changes_and_refuses_a_take_in_flight() {
        use cueframe_core::{Asset, AssetKind, Command, Pronunciation};
        let (mut project, _, first, second) = script();
        project.turns[0].performance = Performance::from_text("Hello, Siobhan.");
        for turn in [first, second] {
            let asset = Asset {
                id: Uuid::new_v4(),
                name: "Take".into(),
                kind: AssetKind::Audio,
                file: format!("{turn}.wav"),
                duration_us: Some(900_000),
                sound: None,
            };
            let start = project.turn_start(turn).unwrap();
            project
                .render_turn(turn, asset, start, TurnTiming::Keep)
                .unwrap();
        }
        let mut queue = Queue::default();
        drop(queue.update(Message::Generate, &project, 0));
        assert!(!queue.busy(), "every line is on the timeline as written");

        let rule = |say: &str| Command::SetPronunciations {
            pronunciations: vec![Pronunciation {
                word: "siobhan".into(),
                say: say.into(),
                match_case: false,
            }],
        };
        project.apply(rule("shi-VAWN")).unwrap();
        drop(queue.update(Message::Generate, &project, 0));
        assert_eq!(queue.unfinished(), [first]);
        let job = &queue.jobs[&first];
        let sent = job.direction.sent(&job.turn.performance);
        assert_eq!(sent.plain_text(), "Hello, shi-VAWN.");

        // Spoken one way, then the list changed: the old sound is not placed as the new.
        let request = job.request;
        finish(&mut queue, &project, first, request);
        project.apply(rule("SHIV-awn")).unwrap();
        assert!(queue.next(&project).is_none());
        assert_eq!(queue.stage(first), Some(Stage::Failed));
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
        drop(queue.update(Message::Cancel(first), &project, 0));
        assert_eq!(queue.next(&project).unwrap().0, second);
    }
}
