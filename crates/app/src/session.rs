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
    /// The live project as it was when the draft was forked, to say what the draft changes.
    pub from: Project,
}

impl Draft {
    /// What the draft changes, by scene, against the work it was forked from.
    pub fn changes(&self) -> cueframe_core::changes::Summary {
        cueframe_core::changes::summarize(&self.from, &self.project)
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
        let results = draft
            .project
            .apply_batch(commands)
            .map_err(SessionError::Batch)?;
        draft.revision += 1;
        Ok(results)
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
}
