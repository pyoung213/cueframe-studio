//! Keep whole scenes in story order. Never bisect a spoken line to hit a duration.
use crate::{Command, EditError, MIN_CLIP_US, Micros, Project, TrackKind, invalid};
use std::collections::HashSet;
use uuid::Uuid;

impl Project {
    pub fn highlight_edits(
        &self,
        target: Micros,
        ranked: &[Uuid],
        priority_turns: &[Uuid],
    ) -> Result<Vec<Command>, EditError> {
        let duration = self.duration_us();
        if target < MIN_CLIP_US || target >= duration {
            return invalid("Choose a positive target shorter than the source cut.");
        }
        let mut keep = HashSet::new();
        let mut used = 0;
        for &turn in priority_turns {
            let Some((_, clip)) = self.turn_clip(turn) else {
                return invalid("Generate the priority lines before building the highlight.");
            };
            let Some(scene) = self.scene_at(clip.start_us) else {
                return invalid("Put each priority line in a selected scene.");
            };
            if !ranked.contains(&scene.id) || clip.end_us() > scene.end_us {
                return invalid(
                    "A priority line extends outside its selected scene. Adjust the scene boundaries.",
                );
            }
            if keep.insert(scene.id) {
                used += scene.end_us - scene.start_us;
            }
        }
        if used > target {
            return invalid(&format!(
                "Scenes containing priority narration need {used} µs. Shorten them or increase the target."
            ));
        }
        for &id in ranked {
            let scene = self.scene(id)?;
            let length = scene.end_us - scene.start_us;
            if scene.end_us > duration {
                return invalid("A selected scene extends past the last clip.");
            }
            if used + length <= target && keep.insert(id) {
                used += length;
            }
        }
        if keep.is_empty() {
            return invalid("No selected scene fits. Shorten a scene or increase the target.");
        }
        if !self
            .tracks
            .iter()
            .flat_map(|track| &track.clips)
            .any(|clip| {
                self.scenes.iter().any(|scene| {
                    keep.contains(&scene.id)
                        && clip.start_us < scene.end_us
                        && clip.end_us() > scene.start_us
                })
            })
        {
            return invalid("Select a scene containing media.");
        }
        let mut end = duration;
        let mut edits = Vec::new();
        let mut exclude = |start, end| {
            if start >= end {
                return Ok(());
            }
            if end - start < MIN_CLIP_US {
                return invalid(
                    "The gap between selected scenes is too short to cut. Adjust the scene boundaries.",
                );
            }
            for line in self
                .tracks
                .iter()
                .filter(|t| matches!(t.kind, TrackKind::Narration | TrackKind::Recording))
                .flat_map(|t| &t.clips)
            {
                if [start, end]
                    .iter()
                    .any(|&at| line.start_us < at && at < line.end_us())
                {
                    return invalid(
                        "A scene boundary cuts through speech. Adjust the scene or shorten the line.",
                    );
                }
            }
            edits.push(Command::RippleDelete {
                start_us: start,
                end_us: end,
                tracks: None,
            });
            Ok(())
        };
        for scene in self.scenes.iter().rev().filter(|s| keep.contains(&s.id)) {
            exclude(scene.end_us, end)?;
            end = scene.start_us;
        }
        exclude(0, end)?;
        Ok(edits)
    }
}
