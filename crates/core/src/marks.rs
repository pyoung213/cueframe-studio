//! Places to jump to and edges to trim to without a mouse.

use uuid::Uuid;

use crate::{Command, EditError, MIN_CLIP_US, Micros, Project, invalid};

/// Which edge of a clip to trim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

impl Project {
    /// Every place worth jumping to, sorted and without repeats: the start, scene edges, clip
    /// edges and the end. Read from the project as it is, so undo moves them back with it.
    pub fn marks(&self) -> Vec<Micros> {
        let mut marks = vec![0, self.duration_us()];
        for scene in &self.scenes {
            marks.extend([scene.start_us, scene.end_us]);
        }
        for clip in self.tracks.iter().flat_map(|t| &t.clips) {
            marks.extend([clip.start_us, clip.end_us()]);
        }
        marks.sort_unstable();
        marks.dedup();
        marks
    }

    /// The nearest mark strictly after (or before) `at`, counting `extra` marks too.
    pub fn next_mark(&self, at: Micros, forward: bool, extra: &[Micros]) -> Option<Micros> {
        let marks = self.marks().into_iter().chain(extra.iter().copied());
        if forward {
            marks.filter(|&m| m > at).min()
        } else {
            marks.filter(|&m| m < at).max()
        }
    }

    /// The trim that moves one edge of a clip to `at`, refused when it would leave the clip
    /// shorter than the minimum. Linked clips follow when the command is applied.
    pub fn trim_to(
        &self,
        track: Uuid,
        clip: Uuid,
        edge: Edge,
        at: Micros,
    ) -> Result<Command, EditError> {
        let lane = self.track(track)?;
        let found = &lane.clips[lane.clip_index(clip)?];
        let (start_us, end_us) = match edge {
            Edge::Start => (at, found.end_us()),
            Edge::End => (found.start_us, at),
        };
        if end_us < start_us.saturating_add(MIN_CLIP_US) {
            return invalid("The playhead is too close to the clip's other edge to trim there.");
        }
        Ok(Command::Trim {
            track,
            clip,
            start_us,
            end_us,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, Media};

    const S: Micros = 1_000_000;

    #[test]
    fn marks_follow_the_project_through_undo_and_trims_respect_the_minimum() {
        let mut project = Project::new("Marks");
        let track = project.tracks[1].id;
        let clip = project
            .insert_clip(track, Media::Audio, Clip::new(Uuid::new_v4(), S, 0, 4 * S))
            .unwrap();
        project
            .apply(Command::AddScene {
                name: "Intro".into(),
                start_us: 0,
                end_us: 2 * S,
                id: None,
            })
            .unwrap();
        assert_eq!(project.marks(), vec![0, S, 2 * S, 5 * S]);
        assert_eq!(project.next_mark(S, true, &[]), Some(2 * S));
        assert_eq!(project.next_mark(S, false, &[]), Some(0));
        assert_eq!(project.next_mark(5 * S, true, &[]), None);
        assert_eq!(
            project.next_mark(2 * S, true, &[3 * S]),
            Some(3 * S),
            "range marks count"
        );

        // Trim the end to the playhead; undo (the earlier project) puts the edge's mark back.
        let before = project.clone();
        let trim = project.trim_to(track, clip, Edge::End, 3 * S).unwrap();
        project.apply(trim).unwrap();
        assert_eq!(project.next_mark(2 * S, true, &[]), Some(3 * S));
        let project = before;
        assert_eq!(project.next_mark(2 * S, true, &[]), Some(5 * S));

        // Too close to the other edge is refused rather than making a sliver.
        assert!(
            project
                .trim_to(track, clip, Edge::Start, 5 * S - 1)
                .is_err()
        );
        assert!(
            project
                .trim_to(track, clip, Edge::End, S + MIN_CLIP_US - 1)
                .is_err()
        );
        assert!(
            project
                .trim_to(track, Uuid::new_v4(), Edge::End, 3 * S)
                .is_err()
        );
        let mut project = project;
        let start = project.trim_to(track, clip, Edge::Start, 2 * S).unwrap();
        project.apply(start).unwrap();
        assert_eq!(project.marks(), vec![0, 2 * S, 5 * S]);
    }
}
