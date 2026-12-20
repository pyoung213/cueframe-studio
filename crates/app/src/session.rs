//! The open project's one owner: every change goes through here, gets a new revision, joins the
//! undo history, saves once and tells every subscriber. Callers that saw an older revision are
//! refused instead of overwriting a change they never saw.

use cueframe_core::{BatchError, Command, CommandResult, EditError, Project};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

const HISTORY: usize = 200;

/// Sent to subscribers after every change that reached the project.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub revision: u64,
    /// Why the change could not be written to disk, if it could not.
    pub save_error: Option<String>,
}

/// What agents may do, set by the person in Studio. Each level includes the ones before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Access {
    /// Read the project only.
    Review,
    /// Read, and make or change drafts the person reviews.
    #[default]
    Suggest,
    /// Change live work, undo, restore, promote drafts and export.
    Edit,
}

impl Access {
    pub const ALL: [Self; 3] = [Self::Review, Self::Suggest, Self::Edit];
}

impl std::fmt::Display for Access {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Review => "Review",
            Self::Suggest => "Suggest",
            Self::Edit => "Edit",
        })
    }
}

/// Who asks for a change. The person at the keyboard may do anything; agents are held to the
/// access level the person chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    Person,
    Agent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionError {
    /// The agent's access level does not allow this.
    Denied {
        needed: Access,
        granted: Access,
    },
    /// The caller edited from an older revision; nothing changed.
    Stale {
        expected: u64,
        current: u64,
    },
    Edit(EditError),
    Batch(BatchError),
    NoDraft(uuid::Uuid),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stale { expected, current } => write!(
                f,
                "The project changed since revision {expected}; it is now at {current}. Read it again and retry."
            ),
            Self::Denied { needed, granted } => write!(
                f,
                "Agents have {granted} access in Cueframe Studio; this needs {needed}. Ask the person to change Agent access."
            ),
            Self::Edit(error) => error.fmt(f),
            Self::Batch(error) => error.fmt(f),
            Self::NoDraft(id) => write!(f, "No draft {id}; it was promoted or discarded."),
        }
    }
}

type Save = fn(&Path, &Project) -> Result<(), String>;

/// Proposed edits kept apart from live work. Drafts are never saved or played as the live
/// project; promoting one applies it as a single change, only if live work has not moved on.
#[derive(Clone, Debug)]
pub struct Draft {
    /// The live revision this draft was forked from.
    pub base: u64,
    /// Bumped by every change to the draft, for stale checks on draft edits.
    pub revision: u64,
    pub project: Project,
    /// The live project as it was when the draft was forked (or last reconciled), to say what
    /// the draft changes.
    pub from: Project,
    /// Each batch the agent applied, in order, to accept, reject or send back on its own.
    pub proposals: Vec<Proposal>,
}

/// One batch of commands an agent proposed in a draft.
#[derive(Clone, Debug)]
pub struct Proposal {
    pub id: uuid::Uuid,
    /// Pinned to the IDs they created, so they replay identically on live work.
    pub commands: Vec<Command>,
    pub status: Status,
    /// Earlier proposals this one builds on: accepting it accepts them, rejecting them rejects it.
    pub depends_on: Vec<uuid::Uuid>,
    /// What it changes, against the draft just before it.
    pub changes: cueframe_core::changes::Summary,
    /// Every ID its commands and changes touch or create, to find what builds on it.
    touched: std::collections::BTreeSet<uuid::Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Pending,
    Accepted,
    Rejected,
    /// The person asked the agent to redo it, saying why.
    Revise(String),
}

impl Status {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Revise(_) => "revise",
        }
    }
}

/// A person's or agent's decision on one proposal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Accept,
    Reject,
    Revise(String),
}

/// Every ID mentioned anywhere in a command, read from its serialized form.
fn ids_in(value: &serde_json::Value, out: &mut std::collections::BTreeSet<uuid::Uuid>) {
    match value {
        serde_json::Value::String(text) => {
            if let Ok(id) = text.parse::<uuid::Uuid>()
                && !id.is_nil()
            {
                out.insert(id);
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| ids_in(v, out)),
        serde_json::Value::Object(fields) => fields.values().for_each(|v| ids_in(v, out)),
        _ => {}
    }
}

impl Draft {
    /// What the draft changes, by scene, against the work it was forked from.
    pub fn changes(&self) -> cueframe_core::changes::Summary {
        cueframe_core::changes::summarize(&self.from, &self.project)
    }

    pub fn proposal(&self, id: uuid::Uuid) -> Option<&Proposal> {
        self.proposals.iter().find(|p| p.id == id)
    }

    /// Records a batch already applied to the draft, with what it changed and builds on.
    fn propose(&mut self, before: &Project, commands: Vec<Command>, results: &[CommandResult]) {
        let commands: Vec<Command> = commands
            .into_iter()
            .zip(results)
            .map(|(command, result)| command.pinned(result))
            .collect();
        let changes = cueframe_core::changes::summarize(before, &self.project);
        let mut touched = std::collections::BTreeSet::new();
        ids_in(
            &serde_json::to_value(&commands).unwrap_or_default(),
            &mut touched,
        );
        // A track only says where a clip is; edits on one lane do not depend on each other
        // unless they change the track itself, which the summary lists.
        for track in &before.tracks {
            touched.remove(&track.id);
        }
        for change in changes.scenes.iter().flat_map(|s| &s.changes) {
            touched.extend(change.ids.iter().copied().filter(|id| !id.is_nil()));
        }
        for result in results {
            touched.extend(result.created.iter().copied());
        }
        let depends_on = self
            .proposals
            .iter()
            .filter(|p| p.status != Status::Rejected && !p.touched.is_disjoint(&touched))
            .map(|p| p.id)
            .collect();
        self.proposals.push(Proposal {
            id: uuid::Uuid::new_v4(),
            commands,
            status: Status::Pending,
            depends_on,
            changes,
            touched,
        });
    }

    /// The proposal and every still-open proposal it builds on, oldest first.
    fn with_dependencies(&self, id: uuid::Uuid) -> Vec<uuid::Uuid> {
        let mut wanted = vec![id];
        let mut index = 0;
        while let Some(&next) = wanted.get(index) {
            if let Some(proposal) = self.proposal(next) {
                for dep in &proposal.depends_on {
                    let open = self
                        .proposal(*dep)
                        .is_some_and(|p| p.status != Status::Accepted);
                    if open && !wanted.contains(dep) {
                        wanted.push(*dep);
                    }
                }
            }
            index += 1;
        }
        self.proposals
            .iter()
            .map(|p| p.id)
            .filter(|id| wanted.contains(id))
            .collect()
    }

    /// Rebuilds the draft as `from` plus every open proposal, in order. A proposal that no
    /// longer applies, or builds on one that was dropped, is sent back for revision.
    fn rebuild(&mut self) {
        let mut project = self.from.clone();
        let mut dropped: Vec<uuid::Uuid> = Vec::new();
        for proposal in &mut self.proposals {
            if matches!(proposal.status, Status::Accepted | Status::Rejected) {
                if proposal.status == Status::Rejected {
                    dropped.push(proposal.id);
                }
                continue;
            }
            if let Some(dep) = proposal.depends_on.iter().find(|d| dropped.contains(d)) {
                if proposal.status == Status::Pending {
                    proposal.status =
                        Status::Revise(format!("It builds on proposal {dep}, which was not kept."));
                }
                dropped.push(proposal.id);
                continue;
            }
            let mut next = project.clone();
            match next.apply_batch(proposal.commands.clone()) {
                Ok(_) => project = next,
                Err(error) => {
                    proposal.status = Status::Revise(format!(
                        "It no longer applies to the current work: {error}"
                    ));
                    dropped.push(proposal.id);
                }
            }
        }
        self.project = project;
        self.revision += 1;
    }
}

pub struct Session {
    dir: PathBuf,
    project: Project,
    revision: u64,
    /// Counts projects opened in this session, so handles to an earlier one can be refused.
    opened: u64,
    history: Vec<Project>,
    future: Vec<Project>,
    /// The project before a slider or knob drag began.
    gesture: Option<Project>,
    saved: Result<(), String>,
    /// The last revision that reached the disk.
    durable: u64,
    subscribers: Vec<mpsc::Sender<Change>>,
    save: Save,
    drafts: std::collections::HashMap<uuid::Uuid, Draft>,
    access: Access,
}

impl Session {
    pub fn new(dir: PathBuf, project: Project) -> Self {
        Self::with_save(dir, project, crate::store::save)
    }

    /// A session that never touches the disk, for tests elsewhere in the app.
    #[cfg(test)]
    pub fn in_memory(project: Project) -> Self {
        Self::with_save(PathBuf::new(), project, |_, _| Ok(()))
    }

    /// Makes every later save fail, or work again.
    #[cfg(test)]
    pub fn fail_saves(&mut self, fail: bool) {
        self.save = if fail {
            |_, _| Err("Could not save: the disk is full".into())
        } else {
            |_, _| Ok(())
        };
    }

    fn with_save(dir: PathBuf, project: Project, save: Save) -> Self {
        Self {
            dir,
            project,
            revision: 1,
            opened: 1,
            history: Vec::new(),
            future: Vec::new(),
            gesture: None,
            saved: Ok(()),
            durable: 1,
            subscribers: Vec::new(),
            save,
            drafts: std::collections::HashMap::new(),
            access: Access::default(),
        }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn opened(&self) -> u64 {
        self.opened
    }

    pub fn saved(&self) -> &Result<(), String> {
        &self.saved
    }

    pub fn durable(&self) -> u64 {
        self.durable
    }

    /// Whether a slider or knob is held, its change not yet saved.
    pub fn adjusting(&self) -> bool {
        self.gesture.is_some()
    }

    /// Tries a failed save again, without making a new revision.
    pub fn retry_save(&mut self) {
        self.saved = (self.save)(&self.dir, &self.project);
        if self.saved.is_ok() {
            self.durable = self.revision;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
    #[allow(
        dead_code,
        reason = "for listeners off the UI thread; the editor reads the session directly"
    )]
    pub fn subscribe(&mut self) -> mpsc::Receiver<Change> {
        let (sender, receiver) = mpsc::channel();
        self.subscribers.push(sender);
        receiver
    }

    /// Opens another project in place of this one, keeping subscribers.
    pub fn open(&mut self, dir: PathBuf, project: Project) {
        self.dir = dir;
        self.project = project;
        self.opened += 1;
        self.access = Access::default();
        self.history.clear();
        self.future.clear();
        self.gesture = None;
        self.saved = Ok(());
        self.drafts.clear();
        self.announce();
    }

    pub fn access(&self) -> Access {
        self.access
    }

    /// Changes what agents may do. Takes effect for every connection and pending job at once.
    pub fn set_access(&mut self, access: Access) {
        self.access = access;
    }

    /// Checks that `actor` may do something that needs `needed`.
    pub fn allow(&self, actor: Actor, needed: Access) -> Result<(), SessionError> {
        if actor == Actor::Agent && self.access < needed {
            return Err(SessionError::Denied {
                needed,
                granted: self.access,
            });
        }
        Ok(())
    }

    fn check(&self, expected: Option<u64>) -> Result<(), SessionError> {
        match expected {
            Some(expected) if expected != self.revision => Err(SessionError::Stale {
                expected,
                current: self.revision,
            }),
            _ => Ok(()),
        }
    }

    /// Applies a change as one undo step. `expected` is the revision the caller last saw;
    /// `None` means the caller is the live editor and always current.
    pub fn edit<T>(
        &mut self,
        expected: Option<u64>,
        change: impl FnOnce(&mut Project) -> Result<T, EditError>,
    ) -> Result<T, SessionError> {
        self.check(expected)?;
        self.finish_gesture();
        let mut draft = self.project.clone();
        let value = change(&mut draft).map_err(SessionError::Edit)?;
        draft.settle_joins(&self.project);
        let before = std::mem::replace(&mut self.project, draft);
        self.commit(before);
        Ok(value)
    }

    pub fn apply(
        &mut self,
        expected: Option<u64>,
        command: Command,
    ) -> Result<CommandResult, SessionError> {
        self.edit(expected, |project| project.apply(command))
    }

    /// Applies commands in order as one change and one undo step, or none of them.
    pub fn apply_batch(
        &mut self,
        actor: Actor,
        expected: Option<u64>,
        commands: Vec<Command>,
    ) -> Result<Vec<CommandResult>, SessionError> {
        self.allow(actor, Access::Edit)?;
        self.check(expected)?;
        self.finish_gesture();
        let mut draft = self.project.clone();
        let results = draft.apply_batch(commands).map_err(SessionError::Batch)?;
        let before = std::mem::replace(&mut self.project, draft);
        self.commit(before);
        Ok(results)
    }

    /// Starts a draft from the live project as it is now.
    pub fn fork_draft(&mut self, actor: Actor) -> Result<uuid::Uuid, SessionError> {
        self.allow(actor, Access::Suggest)?;
        self.finish_gesture();
        let id = uuid::Uuid::new_v4();
        self.drafts.insert(
            id,
            Draft {
                base: self.revision,
                revision: 1,
                project: self.project.clone(),
                from: self.project.clone(),
                proposals: Vec::new(),
            },
        );
        Ok(id)
    }

    /// Every pending draft, oldest live revision first.
    pub fn drafts(&self) -> Vec<(uuid::Uuid, &Draft)> {
        let mut drafts: Vec<_> = self.drafts.iter().map(|(id, d)| (*id, d)).collect();
        drafts.sort_by_key(|(id, d)| (d.base, *id));
        drafts
    }

    pub fn draft(&self, id: uuid::Uuid) -> Option<&Draft> {
        self.drafts.get(&id)
    }

    /// Applies commands to a draft as one change, or none of them. Live work, its history,
    /// revision and file are untouched.
    pub fn edit_draft(
        &mut self,
        actor: Actor,
        id: uuid::Uuid,
        expected: Option<u64>,
        commands: Vec<Command>,
    ) -> Result<Vec<CommandResult>, SessionError> {
        self.allow(actor, Access::Suggest)?;
        let draft = self.drafts.get_mut(&id).ok_or(SessionError::NoDraft(id))?;
        if let Some(expected) = expected
            && expected != draft.revision
        {
            return Err(SessionError::Stale {
                expected,
                current: draft.revision,
            });
        }
        let before = draft.project.clone();
        let results = draft
            .project
            .apply_batch(commands.clone())
            .map_err(SessionError::Batch)?;
        draft.revision += 1;
        if before != draft.project {
            draft.propose(&before, commands, &results);
        }
        Ok(results)
    }

    /// Accepts, rejects or sends back one proposal. Accepting applies it, and any open
    /// proposal it builds on, to live work as one undo step; it needs Edit and a draft whose
    /// base is current. Rejecting or asking for a revision changes only the draft.
    pub fn decide(
        &mut self,
        actor: Actor,
        id: uuid::Uuid,
        proposal: uuid::Uuid,
        decision: Decision,
    ) -> Result<(), SessionError> {
        self.allow(
            actor,
            if decision == Decision::Accept {
                Access::Edit
            } else {
                Access::Suggest
            },
        )?;
        self.finish_gesture();
        let revision = self.revision;
        let draft = self.drafts.get_mut(&id).ok_or(SessionError::NoDraft(id))?;
        let Some(index) = draft.proposals.iter().position(|p| p.id == proposal) else {
            return Err(SessionError::Edit(EditError::Invalid(format!(
                "No proposal {proposal} in this draft."
            ))));
        };
        match decision {
            Decision::Reject => draft.proposals[index].status = Status::Rejected,
            Decision::Revise(note) => draft.proposals[index].status = Status::Revise(note),
            Decision::Accept => {
                if draft.base != revision {
                    return Err(SessionError::Stale {
                        expected: draft.base,
                        current: revision,
                    });
                }
                let group = draft.with_dependencies(proposal);
                let commands: Vec<Command> = group
                    .iter()
                    .filter_map(|id| draft.proposal(*id))
                    .flat_map(|p| p.commands.clone())
                    .collect();
                let mut live = self.project.clone();
                live.apply_batch(commands).map_err(SessionError::Batch)?;
                for proposal in &mut draft.proposals {
                    if group.contains(&proposal.id) {
                        proposal.status = Status::Accepted;
                    }
                }
                draft.from = live.clone();
                let before = std::mem::replace(&mut self.project, live);
                self.commit(before);
                let draft = self.drafts.get_mut(&id).ok_or(SessionError::NoDraft(id))?;
                draft.base = self.revision;
            }
        }
        let draft = self.drafts.get_mut(&id).ok_or(SessionError::NoDraft(id))?;
        draft.rebuild();
        Ok(())
    }

    /// Brings a draft whose live work moved on up to date: its open proposals are replayed on
    /// the current work, and any that no longer apply are sent back for revision.
    pub fn reconcile(&mut self, actor: Actor, id: uuid::Uuid) -> Result<(), SessionError> {
        self.allow(actor, Access::Suggest)?;
        self.finish_gesture();
        let (live, revision) = (self.project.clone(), self.revision);
        let draft = self.drafts.get_mut(&id).ok_or(SessionError::NoDraft(id))?;
        draft.from = live;
        draft.base = revision;
        draft.rebuild();
        Ok(())
    }

    pub fn discard_draft(&mut self, actor: Actor, id: uuid::Uuid) -> Result<bool, SessionError> {
        self.allow(actor, Access::Suggest)?;
        Ok(self.drafts.remove(&id).is_some())
    }

    /// Makes a draft live as one undoable change. If live work changed since the draft was
    /// forked, nothing happens and the draft is kept so it can be reviewed or redone.
    pub fn promote_draft(&mut self, actor: Actor, id: uuid::Uuid) -> Result<(), SessionError> {
        self.allow(actor, Access::Edit)?;
        self.finish_gesture();
        let draft = self.drafts.get(&id).ok_or(SessionError::NoDraft(id))?;
        if draft.base != self.revision {
            return Err(SessionError::Stale {
                expected: draft.base,
                current: self.revision,
            });
        }
        let draft = self.drafts.remove(&id).ok_or(SessionError::NoDraft(id))?;
        let before = std::mem::replace(&mut self.project, draft.project);
        self.commit(before);
        Ok(())
    }

    /// Replaces the project with a checkpoint of it, as one undoable change.
    pub fn restore(&mut self, actor: Actor, checkpoint: Project) -> Result<(), SessionError> {
        self.allow(actor, Access::Edit)?;
        if checkpoint.id != self.project.id {
            return Err(SessionError::Edit(EditError::Invalid(
                "That checkpoint belongs to another project.".into(),
            )));
        }
        self.edit(None, |project| {
            *project = checkpoint;
            Ok(())
        })
    }

    /// A live slider or knob change: shown at once, saved and added to history on release.
    pub fn adjust(
        &mut self,
        change: impl FnOnce(&mut Project) -> Result<(), EditError>,
    ) -> Result<(), EditError> {
        let mut draft = self.project.clone();
        change(&mut draft)?;
        let before = std::mem::replace(&mut self.project, draft);
        self.gesture.get_or_insert(before);
        Ok(())
    }

    pub fn finish_gesture(&mut self) {
        if let Some(before) = self.gesture.take() {
            self.commit(before);
        }
    }

    /// Steps back one change. Returns whether there was one.
    pub fn undo(&mut self, actor: Actor) -> Result<bool, SessionError> {
        self.allow(actor, Access::Edit)?;
        self.finish_gesture();
        let Some(previous) = self.history.pop() else {
            return Ok(false);
        };
        self.future
            .push(std::mem::replace(&mut self.project, previous));
        self.persist();
        Ok(true)
    }

    pub fn redo(&mut self, actor: Actor) -> Result<bool, SessionError> {
        self.allow(actor, Access::Edit)?;
        self.finish_gesture();
        let Some(next) = self.future.pop() else {
            return Ok(false);
        };
        self.history
            .push(std::mem::replace(&mut self.project, next));
        self.persist();
        Ok(true)
    }

    fn commit(&mut self, before: Project) {
        if before == self.project {
            return;
        }
        self.history.push(before);
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
        self.future.clear();
        self.persist();
    }

    fn persist(&mut self) {
        self.saved = (self.save)(&self.dir, &self.project);
        self.announce();
    }

    fn announce(&mut self) {
        self.revision += 1;
        if self.saved.is_ok() {
            self.durable = self.revision;
        }
        let change = Change {
            revision: self.revision,
            save_error: self.saved.clone().err(),
        };
        self.subscribers
            .retain(|subscriber| subscriber.send(change.clone()).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::{Clip, Media, Micros};
    use std::cell::Cell;
    use uuid::Uuid;

    const S: Micros = 1_000_000;

    thread_local! {
        static SAVES: Cell<usize> = const { Cell::new(0) };
    }

    #[allow(clippy::unnecessary_wraps, reason = "matches the save signature")]
    fn counted(_: &Path, _: &Project) -> Result<(), String> {
        SAVES.set(SAVES.get() + 1);
        Ok(())
    }

    fn failing(_: &Path, _: &Project) -> Result<(), String> {
        Err("Could not save: disk full".into())
    }

    fn session(save: Save) -> (Session, Uuid, Uuid) {
        let mut project = Project::new("Session");
        let track = project.tracks[1].id;
        let clip = project
            .insert_clip(track, Media::Audio, Clip::new(Uuid::new_v4(), 0, 0, 10 * S))
            .unwrap();
        (
            Session::with_save(PathBuf::new(), project, save),
            track,
            clip,
        )
    }

    #[test]
    fn a_batch_saves_once_and_every_subscriber_sees_the_new_revision() {
        SAVES.set(0);
        let (mut session, track, clip) = session(counted);
        let (first, second) = (session.subscribe(), session.subscribe());
        let right = Uuid::new_v4();
        let start = session.revision();
        session
            .apply_batch(
                Actor::Person,
                Some(start),
                vec![
                    Command::Split {
                        track,
                        clip,
                        at_us: 4 * S,
                        right: Some(right),
                    },
                    Command::Delete { track, clip: right },
                ],
            )
            .unwrap();
        assert_eq!(SAVES.get(), 1);
        let expected = Change {
            revision: start + 1,
            save_error: None,
        };
        assert_eq!(first.try_iter().collect::<Vec<_>>(), vec![expected.clone()]);
        assert_eq!(second.try_iter().collect::<Vec<_>>(), vec![expected]);
        assert!(session.undo(Actor::Person).unwrap());
        assert_eq!(session.project().tracks[1].clips.len(), 1);
    }

    #[test]
    fn a_drawn_focus_holds_resets_and_undoes_to_the_framing_before() {
        use cueframe_core::camera::{self, Focus, Framing, Move};
        let mut project = Project::new("Focus");
        let track = project.tracks[0].id;
        let clip = project
            .insert_clip(track, Media::Video, Clip::new(Uuid::new_v4(), 0, 0, 10 * S))
            .unwrap();
        let mut session = Session::with_save(PathBuf::new(), project, counted);
        let focus = Focus {
            x: 0.6,
            y: 0.1,
            width: 0.3,
            height: 0.2,
        };
        let framing = |session: &Session, t| session.project().tracks[0].clips[0].framing(t);
        let set = |moves| Command::SetCamera { track, clip, moves };
        // What the editor sends for a focus drawn at 2 s, then its return dragged to 8 s.
        let drawn = Move::around(focus, 2., 0.3, 2 * S, 5 * S);
        session.apply(None, set(camera::with(&[], drawn))).unwrap();
        let held = framing(&session, 4 * S);
        assert_ne!(held, Framing::default());
        assert_eq!(
            framing(&session, 6 * S),
            Framing::default(),
            "back to full frame"
        );
        session
            .apply(None, set(vec![drawn.spanning(2 * S, 8 * S)]))
            .unwrap();
        assert_eq!(
            framing(&session, 6 * S),
            held,
            "held longer at the same target"
        );
        session.apply(None, set(Vec::new())).unwrap();
        assert_eq!(framing(&session, 4 * S), Framing::default(), "reset");
        session.undo(Actor::Person).unwrap();
        assert_eq!(framing(&session, 6 * S), held);
        session.undo(Actor::Person).unwrap();
        assert_eq!(framing(&session, 6 * S), Framing::default());
        assert_eq!(framing(&session, 4 * S), held);
        // A second focus overlapping the first is refused and changes nothing.
        let before = session.project().clone();
        let overlapping = Move::around(focus, 2., 0., 4 * S, 6 * S);
        let moves = camera::with(&before.tracks[0].clips[0].camera, overlapping);
        assert!(session.apply(None, set(moves)).is_err());
        assert_eq!(session.project(), &before);
    }

    #[test]
    fn dialogue_interruption_moves_later_lines_and_undo_restores_them() {
        use cueframe_core::{Asset, AssetKind, Performance, Speaker, TurnTiming};
        let mut project = Project::new("Interview");
        let host = Speaker::new("Host".into(), Some("a".into()));
        let guest = Speaker::new("Guest".into(), Some("b".into()));
        project.set_speaker(host.clone()).unwrap();
        project.set_speaker(guest.clone()).unwrap();
        for (speaker, start) in [(host.id, 0), (guest.id, 2 * S), (host.id, 4 * S)] {
            let id = project
                .add_turn(speaker, Performance::from_text("Line"))
                .unwrap();
            let asset = Asset {
                id: Uuid::new_v4(),
                name: "Line".into(),
                file: "take.wav".into(),
                kind: AssetKind::Audio,
                duration_us: Some(S),
                sound: None,
            };
            project
                .render_turn(id, asset, start, TurnTiming::Keep)
                .unwrap();
        }
        let turn = project.turns[1].id;
        let last = project.turns[2].id;
        let mut session = Session::in_memory(project.clone());
        session
            .apply(
                None,
                Command::SetTurnGap {
                    turn,
                    gap_us: -200_000,
                },
            )
            .unwrap();
        assert_eq!(session.project().turn_gap(turn), Some(-200_000));
        assert_eq!(session.project().turn_gap(last), Some(1_000_000));
        assert_eq!(
            session.project().turn_clip(last).unwrap().1.start_us,
            2_800_000
        );
        session.undo(Actor::Person).unwrap();
        assert_eq!(session.project(), &project);
    }

    #[test]
    fn an_edit_from_before_an_undo_is_refused() {
        let (mut session, track, _) = session(counted);
        let seen = session.revision();
        session
            .apply(Some(seen), Command::Mute { track, muted: true })
            .unwrap();
        session.undo(Actor::Person).unwrap();
        let before = session.project().clone();
        let stale = session.apply(Some(seen + 1), Command::Mute { track, muted: true });
        assert!(matches!(stale, Err(SessionError::Stale { .. })));
        assert_eq!(session.project(), &before);
    }

    #[test]
    fn a_drag_is_saved_once_let_go_and_a_failed_save_stays_behind() {
        let (mut session, track, _) = session(counted);
        let before = session.durable();
        for step in 1..=5 {
            let gain = -f32::from(u8::try_from(step).unwrap());
            session
                .adjust(|p| {
                    p.apply(Command::TrackGain {
                        track,
                        gain_db: gain,
                    })
                    .map(|_| ())
                })
                .unwrap();
            assert!(session.adjusting() && session.durable() == before);
        }
        session.finish_gesture();
        assert!(!session.adjusting());
        assert_eq!(session.durable(), session.revision());
        session.save = failing;
        session
            .apply(None, Command::Mute { track, muted: true })
            .unwrap();
        assert_eq!(session.durable(), session.revision() - 1);
        session.retry_save();
        assert!(session.saved().is_err() && session.durable() < session.revision());
        let revision = session.revision();
        session.save = counted;
        session.retry_save();
        assert!(session.saved().is_ok());
        assert_eq!(
            (session.durable(), session.revision()),
            (revision, revision)
        );
    }

    #[test]
    fn a_failed_save_is_reported_to_subscribers() {
        let (mut session, track, _) = session(failing);
        let changes = session.subscribe();
        session
            .apply(None, Command::Mute { track, muted: true })
            .unwrap();
        assert!(session.saved().is_err());
        let change = changes.try_recv().unwrap();
        assert_eq!(
            change.save_error.as_deref(),
            Some("Could not save: disk full")
        );
    }

    #[test]
    fn a_draft_changes_nothing_live_until_promoted() {
        SAVES.set(0);
        let (mut session, track, clip) = session(counted);
        let live = session.project().clone();
        let revision = session.revision();
        let draft = session.fork_draft(Actor::Person).unwrap();
        session
            .edit_draft(
                Actor::Person,
                draft,
                Some(1),
                vec![Command::Delete { track, clip }],
            )
            .unwrap();
        assert_eq!(session.project(), &live);
        assert_eq!((session.revision(), SAVES.get()), (revision, 0));
        assert_eq!(
            session.draft(draft).unwrap().project.tracks[1].clips.len(),
            0
        );

        session.promote_draft(Actor::Person, draft).unwrap();
        assert_eq!(session.project().tracks[1].clips.len(), 0);
        assert_eq!(SAVES.get(), 1);
        assert!(session.draft(draft).is_none());
        assert!(session.undo(Actor::Person).unwrap());
        assert_eq!(session.project(), &live);
    }

    #[test]
    fn a_live_edit_blocks_promotion_and_keeps_the_draft() {
        let (mut session, track, clip) = session(counted);
        let draft = session.fork_draft(Actor::Person).unwrap();
        session
            .edit_draft(
                Actor::Person,
                draft,
                None,
                vec![Command::Delete { track, clip }],
            )
            .unwrap();
        session
            .apply(None, Command::Mute { track, muted: true })
            .unwrap();
        let live = session.project().clone();
        assert!(matches!(
            session.promote_draft(Actor::Person, draft),
            Err(SessionError::Stale { .. })
        ));
        assert_eq!(session.project(), &live);
        assert_eq!(
            session.draft(draft).unwrap().project.tracks[1].clips.len(),
            0
        );
        let stale = session.edit_draft(Actor::Person, draft, Some(1), vec![]);
        assert!(matches!(stale, Err(SessionError::Stale { .. })));
    }

    fn denied<T>(result: Result<T, SessionError>) -> bool {
        matches!(result, Err(SessionError::Denied { .. }))
    }

    #[test]
    fn opening_another_project_resets_agent_access() {
        let (mut session, _, _) = session(counted);
        session.set_access(Access::Edit);
        session.open("other".into(), session.project().clone());
        assert_eq!(session.access(), Access::Suggest);
        assert!(denied(session.undo(Actor::Agent)));
    }

    #[test]
    fn agents_are_held_to_the_access_the_person_chose() {
        let (mut session, track, _) = session(counted);
        let mute = || vec![Command::Mute { track, muted: true }];
        assert_eq!(session.access(), Access::Suggest);
        let draft = session.fork_draft(Actor::Agent).unwrap();
        session
            .edit_draft(Actor::Agent, draft, None, mute())
            .unwrap();
        assert!(denied(session.apply_batch(Actor::Agent, None, mute())));
        assert!(denied(session.promote_draft(Actor::Agent, draft)));
        assert!(denied(session.undo(Actor::Agent)));

        session.set_access(Access::Review);
        assert!(denied(session.edit_draft(
            Actor::Agent,
            draft,
            None,
            mute()
        )));
        assert!(denied(session.fork_draft(Actor::Agent)));
        assert!(denied(session.allow(Actor::Agent, Access::Edit)));

        session.set_access(Access::Edit);
        session.apply_batch(Actor::Agent, None, mute()).unwrap();
        session.set_access(Access::Review);
        assert!(denied(session.redo(Actor::Agent)));
        // The person is never limited.
        assert!(session.undo(Actor::Person).unwrap());
    }

    #[test]
    fn a_drag_is_one_undo_step() {
        let (mut session, track, _) = session(counted);
        for gain_db in [-3.0, -6.0, -9.0] {
            session
                .adjust(|p| p.apply(Command::TrackGain { track, gain_db }).map(drop))
                .unwrap();
        }
        session.finish_gesture();
        assert!(session.undo(Actor::Person).unwrap());
        assert_eq!(session.project().tracks[1].gain_db, 0.0);
        assert!(!session.can_undo());
    }

    #[test]
    fn undoing_a_split_gives_back_one_clip_saying_the_whole_take() {
        use cueframe_core::align::{Alignment, Heard, align};
        use cueframe_core::{Asset, AssetKind, Command};
        let mut project = Project::new("Words");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "Take".into(),
                kind: AssetKind::Audio,
                file: "take.wav".into(),
                duration_us: Some(2 * S),
                sound: None,
            })
            .unwrap();
        let heard = |word: &str, from: Micros| Heard {
            word: word.into(),
            start_us: from,
            end_us: from + S / 4,
        };
        let text = "left right".to_owned();
        let words = align(&text, &[heard("left", 0), heard("right", S)]);
        let alignment = Alignment {
            text,
            fingerprint: "f".into(),
            words,
        };
        project.set_alignment(asset, alignment).unwrap();
        let track = project.tracks[2].id;
        let clip = project
            .insert_clip(track, Media::Audio, Clip::new(asset, 0, 0, 2 * S))
            .unwrap();
        let mut session = Session::in_memory(project);
        let said = |session: &Session| -> Vec<String> {
            session
                .project()
                .spoken_by_asset(asset)
                .into_iter()
                .map(|(_, s)| s.transcript())
                .collect()
        };
        session
            .apply(
                None,
                Command::Split {
                    track,
                    clip,
                    at_us: S / 2,
                    right: None,
                },
            )
            .unwrap();
        assert_eq!(said(&session), ["left", "right"]);
        session.undo(Actor::Person).unwrap();
        assert_eq!(said(&session), ["left right"]);
        session.redo(Actor::Person).unwrap();
        assert_eq!(said(&session), ["left", "right"]);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn proposals_are_decided_one_by_one_and_stale_drafts_reconcile() {
        let (mut session, track, clip) = session(counted);
        session.set_access(Access::Edit);
        let draft = session.fork_draft(Actor::Agent).unwrap();
        let gain = |gain_db| {
            vec![Command::ClipGain {
                track,
                clip,
                gain_db,
            }]
        };
        // Three batches: a split, a gain change on the left half (builds on nothing new), and a
        // trim of the split's right half (builds on the split).
        let right = Uuid::new_v4();
        let split = vec![Command::Split {
            track,
            clip,
            at_us: 5 * S,
            right: Some(right),
        }];
        session
            .edit_draft(Actor::Agent, draft, None, split)
            .unwrap();
        session
            .edit_draft(Actor::Agent, draft, None, gain(-6.0))
            .unwrap();
        let trim = vec![Command::Trim {
            track,
            clip: right,
            start_us: 5 * S,
            end_us: 8 * S,
        }];
        session.edit_draft(Actor::Agent, draft, None, trim).unwrap();
        let ids: Vec<Uuid> = session
            .draft(draft)
            .unwrap()
            .proposals
            .iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids.len(), 3);
        let proposal = |s: &Session, i: usize| s.draft(draft).unwrap().proposals[i].clone();
        assert!(
            proposal(&session, 2).depends_on.contains(&ids[0]),
            "trim builds on the split"
        );

        // Revising is only a note; accepting the trim takes the split with it as one undo step.
        session
            .decide(
                Actor::Agent,
                draft,
                ids[1],
                Decision::Revise("Too quiet".into()),
            )
            .unwrap();
        assert_eq!(
            proposal(&session, 1).status,
            Status::Revise("Too quiet".into())
        );
        let live_before = session.project().clone();
        session
            .decide(Actor::Agent, draft, ids[2], Decision::Accept)
            .unwrap();
        assert_eq!(proposal(&session, 0).status, Status::Accepted);
        assert_eq!(proposal(&session, 2).status, Status::Accepted);
        let lane = &session.project().tracks[1];
        assert_eq!(lane.clips.len(), 2);
        assert_eq!(lane.clips[1].end_us(), 8 * S);
        assert!(
            (lane.clips[0].gain_db).abs() < f32::EPSILON,
            "the revised gain stays out"
        );
        // The draft still holds the open gain proposal on top of what was accepted.
        assert!(
            (session.draft(draft).unwrap().project.tracks[1].clips[0].gain_db + 6.0).abs() < 1e-6
        );

        // Undo restores the whole previous live state in one step.
        session.undo(Actor::Person).unwrap();
        assert_eq!(session.project(), &live_before);
        session.redo(Actor::Person).unwrap();

        // Live work moved on: accepting needs reconciliation first, which replays what's open.
        session
            .apply(None, Command::Mute { track, muted: true })
            .unwrap();
        assert!(matches!(
            session.decide(Actor::Person, draft, ids[1], Decision::Accept),
            Err(SessionError::Stale { .. })
        ));
        session.reconcile(Actor::Agent, draft).unwrap();
        let reconciled = &session.draft(draft).unwrap().project;
        assert!(reconciled.tracks[1].muted, "built on current work");
        assert!((reconciled.tracks[1].clips[0].gain_db + 6.0).abs() < 1e-6);
        session
            .decide(Actor::Person, draft, ids[1], Decision::Accept)
            .unwrap();
        assert!((session.project().tracks[1].clips[0].gain_db + 6.0).abs() < 1e-6);

        // Rejecting drops a proposal and what builds on it from the draft, not from live work.
        let other = session.fork_draft(Actor::Agent).unwrap();
        let right2 = Uuid::new_v4();
        let split2 = vec![Command::Split {
            track,
            clip,
            at_us: 2 * S,
            right: Some(right2),
        }];
        session
            .edit_draft(Actor::Agent, other, None, split2)
            .unwrap();
        session
            .edit_draft(
                Actor::Agent,
                other,
                None,
                vec![Command::Delete {
                    track,
                    clip: right2,
                }],
            )
            .unwrap();
        let first = session.draft(other).unwrap().proposals[0].id;
        session
            .decide(Actor::Agent, other, first, Decision::Reject)
            .unwrap();
        let rejected = session.draft(other).unwrap();
        assert_eq!(
            rejected.project,
            *session.project(),
            "nothing left in the draft"
        );
        assert!(matches!(rejected.proposals[1].status, Status::Revise(_)));
        session.set_access(Access::Suggest);
        let second = session.draft(other).unwrap().proposals[1].id;
        assert!(denied(session.decide(
            Actor::Agent,
            other,
            second,
            Decision::Accept
        )));
    }
}
