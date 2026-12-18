//! Fitting a scene's footage to its narration: the picture (and sound linked to it) plays a
//! little faster or slower so the scene ends just after the last word, and when even the fastest
//! allowed speed leaves too much, the end of the footage is trimmed. Narration never moves or
//! changes, and the order of shots is kept.
use crate::{AssetKind, EditError, Micros, Project, TrackKind, invalid};
use serde::Serialize;
use uuid::Uuid;

/// Left after the last word, so the scene does not cut off on it.
pub const TAIL_US: Micros = 500_000;
/// The most footage is sped up before its end is trimmed instead.
pub const MAX_FASTER: f64 = 1.5;
/// The most footage is slowed down; shorter footage cannot be fitted.
pub const MAX_SLOWER: f64 = 0.75;

/// What fitting a scene would do, to show before doing it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FitPlan {
    pub scene: Uuid,
    /// From the scene's start to the end of its last word.
    pub narration_us: Micros,
    pub before_us: Micros,
    pub after_us: Micros,
    /// How much faster the footage plays: above 1 sped up, below 1 slowed.
    pub speed: f64,
    /// Footage cut from the end after speeding up as far as allowed.
    pub trim_us: Micros,
}

impl FitPlan {
    pub fn describe(&self) -> String {
        let s = |us: Micros| us as f64 / 1e6;
        let trim = if self.trim_us > 0 {
            format!(", last {:.1} s trimmed", s(self.trim_us))
        } else {
            String::new()
        };
        format!(
            "{:.1} s → {:.1} s, footage at {:.2}×{trim}",
            s(self.before_us),
            s(self.after_us),
            self.speed
        )
    }
}

impl Project {
    /// The clips that move when the scene is fitted: its picture and whatever is linked to it.
    fn fit_members(&self, start: Micros, end: Micros) -> Result<Vec<(Uuid, Uuid)>, EditError> {
        let overlaps = |c: &crate::Clip| c.start_us < end && c.end_us() > start;
        let inside = |c: &crate::Clip| c.start_us >= start && c.end_us() <= end;
        let mut links = Vec::new();
        let mut members = Vec::new();
        for track in self.tracks.iter().filter(|t| t.kind == TrackKind::Video) {
            for clip in track.clips.iter().filter(|c| overlaps(c)) {
                if !inside(clip) {
                    return invalid("A shot crosses this scene's edge; split it there first.");
                }
                members.push((track.id, clip.id));
                links.extend(clip.link);
            }
        }
        for track in self.tracks.iter().filter(|t| t.kind != TrackKind::Video) {
            for clip in &track.clips {
                if clip.link.is_some_and(|l| links.contains(&l)) {
                    if !inside(clip) {
                        return invalid("Sound linked to a shot crosses this scene's edge.");
                    }
                    members.push((track.id, clip.id));
                }
            }
        }
        if members.is_empty() {
            return invalid("This scene has no footage to fit.");
        }
        Ok(members)
    }

    /// What fitting `scene` to its narration would do, or why it cannot be done.
    pub fn plan_fit(&self, scene: Uuid) -> Result<FitPlan, EditError> {
        let found = self.scene(scene)?;
        let (start, end) = (found.start_us, found.end_us);
        let narration: Vec<_> = self
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Narration && !t.muted)
            .flat_map(|t| &t.clips)
            .filter(|c| c.start_us < end && c.end_us() > start)
            .collect();
        if narration.is_empty() {
            return invalid("This scene has no narration to fit.");
        }
        if narration
            .iter()
            .any(|c| c.start_us < start || c.end_us() > end)
        {
            return invalid(
                "Narration runs past this scene's edge; move the edge so no speech is cut.",
            );
        }
        let members = self.fit_members(start, end)?;
        let spoken = narration.iter().map(|c| c.end_us()).max().unwrap_or(start) - start;
        let (before, after) = (end - start, spoken + TAIL_US);
        if before.abs_diff(after) < 50_000 {
            return invalid("The footage already fits the narration.");
        }
        let moving = members.iter().any(|&(track, clip)| {
            self.track(track)
                .ok()
                .and_then(|t| t.clips.iter().find(|c| c.id == clip))
                .and_then(|c| self.asset(c.asset_id))
                .is_some_and(|a| a.kind != AssetKind::Image)
        });
        let mut speed = before as f64 / after as f64;
        let mut trim = 0;
        if moving && speed > MAX_FASTER {
            speed = MAX_FASTER;
            trim = (before as f64 / speed).round() as Micros - after;
        }
        if moving && speed < MAX_SLOWER {
            let short = after as f64 - before as f64 / MAX_SLOWER;
            return Err(EditError::Invalid(format!(
                "The footage is {:.1} s short even at {MAX_SLOWER}× speed; add footage or a still to hold.",
                short / 1e6
            )));
        }
        Ok(FitPlan {
            scene,
            narration_us: spoken,
            before_us: before,
            after_us: after,
            speed,
            trim_us: trim,
        })
    }

    /// Fits `scene` as [`Project::plan_fit`] describes, or changes nothing.
    pub(crate) fn fit_scene(&mut self, scene: Uuid) -> Result<(), EditError> {
        let plan = self.plan_fit(scene)?;
        let found = self.scene(scene)?.clone();
        let (start, end) = (found.start_us, found.end_us);
        let members = self.fit_members(start, end)?;
        let mut draft = self.clone();
        if plan.after_us > plan.before_us {
            // Room for the slower footage, opened after the scene and added to it.
            let extra = plan.after_us - plan.before_us;
            draft.insert_time(end, extra)?;
            for s in draft.scenes.iter_mut().filter(|s| s.id == scene) {
                s.end_us += extra;
            }
        }
        let k = 1.0 / plan.speed;
        let at = |t: Micros| start + ((t - start) as f64 * k).round() as Micros;
        let mut moved = Vec::new();
        for &(track, clip) in &members {
            let mut piece = draft.remove_clip(track, clip)?;
            let (new_start, new_end) = (at(piece.start_us), at(piece.end_us()));
            let image = draft
                .asset(piece.asset_id)
                .is_some_and(|a| a.kind == AssetKind::Image);
            let source = piece.source_len();
            piece.start_us = new_start;
            piece.duration_us = (new_end - new_start).max(crate::MIN_CLIP_US);
            if !image {
                piece.speed = source as f64 / piece.duration_us as f64;
                crate::picture::check_speed(piece.speed)?;
            }
            piece.fade_in_us = piece.fade_in_us.min(piece.duration_us);
            piece.fade_out_us = piece.fade_out_us.min(piece.duration_us - piece.fade_in_us);
            moved.push((track, piece));
        }
        for (track, piece) in moved {
            draft.track_mut(track)?.place(piece)?;
        }
        if plan.after_us < plan.before_us {
            draft.ripple_delete(start + plan.after_us, end, None)?;
        }
        draft.validate()?;
        *self = draft;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Asset, Clip, Command, Media};

    const S: Micros = 1_000_000;

    fn project(footage_us: Micros, narration_us: Micros) -> (Project, Uuid) {
        let mut project = Project::new("Fit");
        let (picture, voice) = (project.tracks[0].id, project.tracks[1].id);
        let (shot, read) = (Uuid::new_v4(), Uuid::new_v4());
        for (id, kind) in [(shot, AssetKind::Video), (read, AssetKind::Audio)] {
            project
                .add_asset(Asset {
                    id,
                    name: "a".into(),
                    kind,
                    file: format!("{id}"),
                    duration_us: Some(60 * S),
                    sound: None,
                })
                .unwrap();
        }
        // Two shots, A then B, filling the scene; narration from 1 s.
        project
            .insert_clip(picture, Media::Video, Clip::new(shot, 0, 0, footage_us / 2))
            .unwrap();
        project
            .insert_clip(
                picture,
                Media::Video,
                Clip::new(shot, footage_us / 2, 20 * S, footage_us / 2),
            )
            .unwrap();
        project
            .insert_clip(voice, Media::Audio, Clip::new(read, S, 0, narration_us))
            .unwrap();
        let scene = project
            .apply(Command::AddScene {
                name: "Demo".into(),
                start_us: 0,
                end_us: footage_us,
                id: None,
            })
            .unwrap()
            .created[0];
        // Something after the scene, to see it follow.
        project
            .insert_clip(
                picture,
                Media::Video,
                Clip::new(shot, footage_us, 40 * S, S),
            )
            .unwrap();
        (project, scene)
    }

    #[test]
    fn footage_speeds_or_slows_to_end_after_the_narration_and_speech_never_moves() {
        // 12 s of footage under 7 s of narration from 1 s: the scene should end at 8.5 s.
        let (mut long, scene) = project(12 * S, 7 * S);
        let narration = long.tracks[1].clips.clone();
        let plan = long.plan_fit(scene).unwrap();
        assert_eq!(
            (plan.before_us, plan.after_us, plan.trim_us),
            (12 * S, 8 * S + S / 2, 0)
        );
        assert!((plan.speed - 12.0 / 8.5).abs() < 1e-9);
        long.apply(Command::FitScene { scene }).unwrap();
        assert_eq!(long.scene(scene).unwrap().end_us, 8 * S + S / 2);
        assert_eq!(long.tracks[1].clips, narration, "narration untouched");
        let shots = &long.tracks[0].clips;
        // A then B, back to back, then the shot after the scene, which moved up with it.
        assert_eq!(shots[0].source_in_us, 0);
        assert_eq!(shots[1].source_in_us, 20 * S);
        assert_eq!(shots[0].end_us(), shots[1].start_us);
        assert_eq!(shots[1].end_us(), 8 * S + S / 2);
        assert_eq!(
            (shots[2].source_in_us, shots[2].start_us),
            (40 * S, 8 * S + S / 2)
        );

        // 20 s of footage would need 2.35×: sped up 1.5× and the rest trimmed from the end.
        let (mut longer, scene) = project(20 * S, 7 * S);
        let plan = longer.plan_fit(scene).unwrap();
        assert!((plan.speed - MAX_FASTER).abs() < 1e-9);
        assert_eq!(plan.trim_us, 13_333_333 - 8_500_000);
        assert!(plan.describe().contains("trimmed"));
        longer.apply(Command::FitScene { scene }).unwrap();
        assert_eq!(longer.scene(scene).unwrap().end_us, 8 * S + S / 2);
        assert_eq!(
            longer.tracks[0].clips[0].source_in_us, 0,
            "the opening shot stays first"
        );

        // 7 s of footage under 6 s of narration: slowed to fill 7.5 s, later work moves on.
        let (mut short, scene) = project(7 * S, 6 * S);
        short.apply(Command::FitScene { scene }).unwrap();
        assert_eq!(short.scene(scene).unwrap().end_us, 7 * S + S / 2);
        assert_eq!(short.tracks[0].clips[2].start_us, 7 * S + S / 2);
        assert!(short.tracks[0].clips[0].speed < 1.0);

        // Speech past the edge, no narration, or footage too short even slowed: refused, and
        // nothing changes.
        let (past, scene_past) = project(3 * S, 7 * S);
        let (mut silent, scene_silent) = project(12 * S, 7 * S);
        silent.tracks[1].clips.clear();
        let (stub, scene_stub) = project(6 * S / 5, S / 5);
        assert!(
            stub.plan_fit(scene_stub)
                .unwrap_err()
                .to_string()
                .contains("short")
        );
        for (broken, scene) in [
            (past, scene_past),
            (silent, scene_silent),
            (stub, scene_stub),
        ] {
            let mut attempt = broken.clone();
            assert!(attempt.apply(Command::FitScene { scene }).is_err());
            assert_eq!(attempt, broken);
        }
    }
}
