//! Crossfades between two sound clips that touch. The clips keep their places and never overlap
//! on the timeline: during the crossfade each plays on into the source it has beyond the cut.
//! Like a scene transition, a join stores the length asked for and plays the length that fits.

use crate::{Asset, Clip, ClipAt, EditError, GainPoint, Media, Micros, Project, Track, invalid};
use crate::{Parameter, fade::Edge};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MIN_US: Micros = 10_000;
pub const MAX_US: Micros = 4_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// Keeps unrelated sounds equally loud through the cut.
    #[default]
    EqualPower,
    /// Keeps two takes of the same sound equally loud.
    Linear,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crossfade {
    pub duration_us: Micros,
    #[serde(default)]
    pub shape: Shape,
    /// Above zero the next clip arrives sooner, below zero later.
    #[serde(default)]
    pub bend: f32,
}

impl Crossfade {
    fn validate(self) -> Result<(), EditError> {
        if !(MIN_US..=MAX_US).contains(&self.duration_us) {
            return invalid("Make a crossfade 0.01 to 4 seconds long.");
        }
        if !(-GainPoint::MAX_BEND..=GainPoint::MAX_BEND).contains(&self.bend) {
            return invalid("Crossfade shape is out of range.");
        }
        Ok(())
    }

    /// How much of the outgoing and incoming clip is heard, `part` of the way through.
    pub fn weights(self, part: f32) -> (f32, f32) {
        let end = |level| GainPoint {
            source_us: 0,
            level,
            bend: self.bend,
        };
        let part = end(0.0).interpolate(end(1.0), part.clamp(0.0, 1.0));
        match self.shape {
            Shape::Linear => (1.0 - part, part),
            Shape::EqualPower => {
                let angle = part * std::f32::consts::FRAC_PI_2;
                (angle.cos(), angle.sin())
            }
        }
    }
}

/// Stored on the incoming clip. It belongs to the clip it comes from: next to any other clip
/// there is no crossfade.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Join {
    pub from: Uuid,
    pub fade: Crossfade,
}

/// A crossfade as it plays: centred on `at_us`, `half_us` each side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Splice {
    pub left: Uuid,
    pub right: Uuid,
    pub at_us: Micros,
    pub half_us: Micros,
    pub fade: Crossfade,
}

/// Dropping a sound clip partly over a neighbour: where the cut falls and half the overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overlap {
    pub neighbour: Uuid,
    pub edge: Edge,
    pub at_us: Micros,
    pub half_us: Micros,
}

/// How far each side of the cut two clips can play: the source they have left, and at most half
/// of either so crossfades at both ends of a clip never meet.
fn longest_half(assets: &[Asset], left: &Clip, right: &Clip) -> Micros {
    let length = |clip: &Clip| {
        let asset = assets.iter().find(|asset| asset.id == clip.asset_id);
        asset.and_then(|asset| asset.duration_us).unwrap_or(0)
    };
    let after = length(left).saturating_sub(left.source_in_us + left.source_len());
    // One step inside the exact limit, so rounding at other speeds never asks for more.
    let room = |clip: &Clip, source| {
        let time = clip.unscaled(source);
        time.saturating_sub(u64::from(clip.scaled(time) > source))
    };
    room(left, after)
        .min(room(right, right.source_in_us))
        .min(left.duration_us / 2)
        .min(right.duration_us / 2)
        .min(MAX_US / 2)
}

impl Track {
    /// The sound clips that touch at a clip's start: the one before it, and itself.
    fn meeting(&self, clip: Uuid) -> Option<(&Clip, &Clip)> {
        let index = self.clips.iter().position(|other| other.id == clip)?;
        let (left, right) = (self.clips.get(index.checked_sub(1)?)?, &self.clips[index]);
        (self.kind.media() == Media::Audio && left.end_us() == right.start_us)
            .then_some((left, right))
    }
}

impl Project {
    /// Every crossfade on a track as it plays.
    pub fn splices(&self, track: &Track) -> Vec<Splice> {
        track
            .clips
            .iter()
            .filter_map(|clip| {
                let join = clip.join?;
                let (left, right) = track.meeting(clip.id)?;
                let half = longest_half(&self.assets, left, right).min(join.fade.duration_us / 2);
                (left.id == join.from && half * 2 >= MIN_US).then_some(Splice {
                    left: left.id,
                    right: right.id,
                    at_us: right.start_us,
                    half_us: half,
                    fade: join.fade,
                })
            })
            .collect()
    }

    /// The longest crossfade into a clip from the one it touches, or nothing to join.
    pub fn longest_crossfade(&self, track: Uuid, clip: Uuid) -> Option<Micros> {
        let (left, right) = self.track(track).ok()?.meeting(clip)?;
        Some(longest_half(&self.assets, left, right) * 2)
    }

    /// Crosses into a clip from the one it touches, or with `None` cuts straight again. The two
    /// edges lose their own fades, so the sound is faded once.
    pub(crate) fn set_crossfade(
        &mut self,
        track: Uuid,
        clip: Uuid,
        fade: Option<Crossfade>,
    ) -> Result<(), EditError> {
        let lane = self.track(track)?;
        lane.clip_index(clip)?;
        let Some(fade) = fade else {
            let lane = self.track_mut(track)?;
            let index = lane.clip_index(clip)?;
            lane.clips[index].join = None;
            return Ok(());
        };
        fade.validate()?;
        if lane.kind.media() != Media::Audio {
            return invalid("Crossfades join sound. Pictures use a scene transition.");
        }
        let Some((left, _)) = lane.meeting(clip) else {
            return invalid("Put two sound clips against each other first.");
        };
        let left = left.id;
        let longest = self.longest_crossfade(track, clip).unwrap_or(0);
        if longest < MIN_US {
            return invalid(
                "These clips have no sound left past the cut. Trim one back, or drag one over the other.",
            );
        }
        if fade.duration_us > longest {
            return Err(EditError::Invalid(format!(
                "This crossfade can be at most {:.2} s with the sound past the cut.",
                (longest / 10_000) as f64 / 100.0
            )));
        }
        let lane = self.track_mut(track)?;
        for (id, edge) in [(left, Edge::Out), (clip, Edge::In)] {
            let index = lane.clip_index(id)?;
            lane.clips[index].drop_fade(edge)?;
        }
        let index = lane.clip_index(clip)?;
        lane.clips[index].join = Some(Join { from: left, fade });
        Ok(())
    }

    /// What dropping a sound clip at `start_us` would cross over: one neighbour, on one side,
    /// by little enough that both keep playing on their own.
    pub fn overlap(&self, at: ClipAt, to: Uuid, start_us: Micros) -> Option<Overlap> {
        let lane = self.track(to).ok()?;
        let from = self.track(at.track).ok()?;
        if lane.kind.media() != Media::Audio || from.kind.media() != Media::Audio {
            return None;
        }
        let clip = from.clips.iter().find(|clip| clip.id == at.clip)?;
        let end_us = start_us + clip.duration_us;
        let mut hits = lane.clips.iter().filter(|other| {
            other.id != clip.id && other.start_us < end_us && start_us < other.end_us()
        });
        let other = hits.next()?;
        if hits.next().is_some() || other.link.is_some() && other.link == clip.link {
            return None;
        }
        let (edge, from_us, to_us) = if other.start_us < start_us && other.end_us() < end_us {
            (Edge::In, start_us, other.end_us())
        } else if start_us < other.start_us && end_us < other.end_us() {
            (Edge::Out, other.start_us, end_us)
        } else {
            return None;
        };
        let half_us = (to_us - from_us) / 2;
        // Each clip gives up half the overlap and must keep twice that to play.
        let fits = |clip: &Clip| clip.duration_us >= 3 * half_us + 2;
        ((MIN_US..=MAX_US).contains(&(half_us * 2)) && fits(clip) && fits(other)).then_some(
            Overlap {
                neighbour: other.id,
                edge,
                at_us: from_us + half_us,
                half_us,
            },
        )
    }

    /// Moves a sound clip partly over a neighbour and crosses them over the overlap: both are
    /// trimmed to its middle, and what was trimmed is what the crossfade plays.
    pub(crate) fn move_over(
        &mut self,
        at: ClipAt,
        to: Uuid,
        start_us: Micros,
        shape: Shape,
    ) -> Result<(), EditError> {
        let Some(over) = self.overlap(at, to, start_us) else {
            return invalid(
                "Drop a sound clip over the end or start of one other, by at most half of either.",
            );
        };
        let mut draft = self.clone();
        let lane = draft.track(to)?;
        let other = lane.clips[lane.clip_index(over.neighbour)?].clone();
        let from = draft.track(at.track)?;
        let clip = from.clips[from.clip_index(at.clip)?].clone();
        let (kept, start, incoming) = match over.edge {
            Edge::In => {
                draft.trim_clip(to, other.id, other.start_us, over.at_us)?;
                let lost = over.at_us - start_us;
                let kept = (clip.start_us + lost, clip.end_us());
                (kept, over.at_us, clip.id)
            }
            Edge::Out => {
                draft.trim_clip(to, other.id, over.at_us, other.end_us())?;
                let length = over.at_us - start_us;
                let kept = (clip.start_us, clip.start_us + length);
                (kept, start_us, other.id)
            }
        };
        draft.trim_clip(at.track, clip.id, kept.0, kept.1)?;
        draft.move_linked(at.track, clip.id, to, start)?;
        let fade = Crossfade {
            duration_us: over.half_us * 2,
            shape,
            bend: 0.0,
        };
        let longest = draft.longest_crossfade(to, incoming).unwrap_or(0);
        let duration_us = fade.duration_us.min(longest);
        draft.set_crossfade(
            to,
            incoming,
            Some(Crossfade {
                duration_us,
                ..fade
            }),
        )?;
        *self = draft;
        Ok(())
    }

    /// Keeps each crossfade with its cut after a change. When the outgoing clip was split, its
    /// later part takes over; when the two clips no longer touch, the crossfade is gone.
    pub fn settle_joins(&mut self, before: &Self) {
        if self
            .tracks
            .iter()
            .flat_map(|track| &track.clips)
            .all(|clip| clip.join.is_none())
        {
            return;
        }
        let old: Vec<&Clip> = before.tracks.iter().flat_map(|t| &t.clips).collect();
        for track in &mut self.tracks {
            for index in 0..track.clips.len() {
                let Some(join) = track.clips[index].join else {
                    continue;
                };
                let id = track.clips[index].id;
                let kept = track.meeting(id).and_then(|(left, _)| {
                    if left.id == join.from {
                        return Some(left.id);
                    }
                    let was = old.iter().find(|clip| clip.id == join.from)?;
                    let same_end = left.asset_id == was.asset_id
                        && left.source_in_us + left.source_len()
                            == was.source_in_us + was.source_len();
                    let new = old.iter().all(|clip| clip.id != left.id);
                    (same_end && new).then_some(left.id)
                });
                track.clips[index].join = kept.map(|from| Join { from, ..join });
            }
        }
    }
}

impl Clip {
    fn drop_fade(&mut self, edge: Edge) -> Result<(), EditError> {
        if self.fade(edge).is_none() {
            return Ok(());
        }
        let none = crate::fade::Fade {
            length_us: 0,
            bend: 0.0,
        };
        self.automation = self.with_fade(edge, none)?;
        (self.fade_in_us, self.fade_out_us) = (0, 0);
        debug_assert!(self.curve(Parameter::Volume).len() != 1);
        Ok(())
    }

    pub(crate) fn check_join(&self, media: Media) -> Result<(), EditError> {
        match self.join {
            Some(_) if media != Media::Audio => {
                invalid("Crossfades join sound. Pictures use a scene transition.")
            }
            Some(join) => join.fade.validate(),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetKind, Command, SCHEMA_VERSION};

    const S: Micros = 1_000_000;

    fn asset(project: &mut Project, length: Micros) -> Uuid {
        let id = Uuid::new_v4();
        project
            .add_asset(Asset {
                id,
                name: "Take".into(),
                kind: AssetKind::Audio,
                file: format!("{id}.wav"),
                duration_us: Some(length),
                sound: None,
            })
            .unwrap();
        id
    }

    /// Two takes on the music lane that touch at 5 s, each with a second spare past the cut.
    fn touching() -> (Project, Uuid, Uuid, Uuid) {
        let mut project = Project::new("Joins");
        let lane = project.tracks[2].id;
        let (a, b) = (asset(&mut project, 5 * S), asset(&mut project, 6 * S));
        let left = Clip::new(a, S, 0, 4 * S);
        let right = Clip::new(b, 5 * S, S, 4 * S);
        let left = project.insert_clip(lane, Media::Audio, left).unwrap();
        let right = project.insert_clip(lane, Media::Audio, right).unwrap();
        (project, lane, left, right)
    }

    fn crossfade(lane: Uuid, clip: Uuid, duration_us: Micros) -> Command {
        Command::Crossfade {
            track: lane,
            clip,
            crossfade: Some(Crossfade {
                duration_us,
                shape: Shape::default(),
                bend: 0.0,
            }),
        }
    }

    fn played(project: &Project, lane: Uuid) -> Vec<(Uuid, Uuid, Micros, Micros)> {
        let splices = project.splices(project.track(lane).unwrap());
        let each = splices.iter();
        each.map(|s| (s.left, s.right, s.at_us, s.half_us))
            .collect()
    }

    #[test]
    fn a_crossfade_needs_spare_sound_and_replaces_the_fades_at_the_cut() {
        let (mut project, lane, left, right) = touching();
        let track = project.track_mut(lane).unwrap();
        track.clips[0].fade_out_us = S;
        track.clips[0].fade_in_us = S / 2;
        let refused = project.apply(crossfade(lane, right, 3 * S)).unwrap_err();
        assert!(refused.to_string().contains("at most 2.00 s"), "{refused}");
        project.apply(crossfade(lane, right, S)).unwrap();
        assert_eq!(played(&project, lane), [(left, right, 5 * S, S / 2)]);
        let clips = &project.track(lane).unwrap().clips;
        assert!(clips[0].fade(Edge::Out).is_none());
        assert_eq!(clips[0].fade(Edge::In).unwrap().length_us, S / 2);

        // No spare sound, no neighbour, or a picture lane: refused and unchanged.
        let before = project.clone();
        assert!(project.apply(crossfade(lane, left, S)).is_err());
        let mut tight = project.clone();
        let full = &mut tight.track_mut(lane).unwrap().clips[0];
        (full.source_in_us, full.join) = (S, None);
        let refused = tight.apply(crossfade(lane, right, S)).unwrap_err();
        assert!(refused.to_string().contains("no sound left"), "{refused}");
        assert_eq!(project, before);
        project
            .apply(Command::Crossfade {
                track: lane,
                clip: right,
                crossfade: None,
            })
            .unwrap();
        assert_eq!(played(&project, lane), []);
    }

    #[test]
    fn dropping_a_clip_over_a_neighbour_crosses_exactly_the_overlap() {
        let (mut project, lane, left, right) = touching();
        let over = |start_us| Command::MoveOver {
            track: lane,
            clip: right,
            to: lane,
            start_us,
            shape: Shape::default(),
        };
        project.apply(over(4 * S + S / 5)).unwrap();
        let clips = &project.track(lane).unwrap().clips;
        assert_eq!(clips[0].end_us(), 4_600_000, "cut in the middle");
        assert_eq!(clips[1].start_us, 4_600_000);
        assert_eq!(clips[1].end_us(), 8 * S + S / 5);
        // The same source plays at the same time as it was dropped.
        assert_eq!(clips[1].source_at(4_600_000), S + 400_000);
        assert_eq!(played(&project, lane), [(left, right, 4_600_000, 400_000)]);
        assert_eq!(clips[1].join.unwrap().from, left);

        // Over most of it is a collision, as before.
        let kept = project.clone();
        assert!(project.apply(over(2 * S)).is_err());
        assert_eq!(project, kept);
        // From the other side.
        let (mut project, lane, left, right) = touching();
        project
            .apply(Command::MoveOver {
                track: lane,
                clip: left,
                to: lane,
                start_us: S + S / 2,
                shape: Shape::Linear,
            })
            .unwrap();
        assert_eq!(played(&project, lane), [(left, right, 5_250_000, 250_000)]);
    }

    #[test]
    fn a_crossfade_stays_with_its_cut_and_goes_when_the_clips_part() {
        let (mut project, lane, left, right) = touching();
        project.apply(crossfade(lane, right, S)).unwrap();
        let joined = project.clone();
        let split = |project: &mut Project, clip, at_us| {
            let command = Command::Split {
                track: lane,
                clip,
                at_us,
                right: None,
            };
            project.apply(command).unwrap().created[0]
        };
        // Splitting either side leaves one crossfade at the same cut, shorter if it must be.
        let later = split(&mut project, left, 3 * S);
        assert_eq!(played(&project, lane), [(later, right, 5 * S, S / 2)]);
        split(&mut project, right, 5 * S + S / 5);
        assert_eq!(played(&project, lane), [(later, right, 5 * S, S / 10)]);

        for part in [
            Command::Delete {
                track: lane,
                clip: left,
            },
            Command::Move {
                track: lane,
                clip: right,
                to: lane,
                start_us: 5 * S + 1000,
            },
            Command::Trim {
                track: lane,
                clip: left,
                start_us: S,
                end_us: 4 * S,
            },
        ] {
            let mut project = joined.clone();
            project.apply(part).unwrap();
            let clips = &project.track(lane).unwrap().clips;
            assert!(clips.iter().all(|clip| clip.join.is_none()));
        }
        // Moved together they stay joined.
        let mut project = joined.clone();
        let item = |clip| crate::ClipMove {
            track: lane,
            clip,
            to: lane,
        };
        project
            .apply(Command::MoveClips {
                clips: vec![item(left), item(right)],
                by_us: 20 * S as i64,
            })
            .unwrap();
        assert_eq!(played(&project, lane), [(left, right, 25 * S, S / 2)]);
        // And copies of both cross between themselves.
        let mut project = joined;
        let copies = project
            .apply(Command::DuplicateClips {
                clips: vec![item(left), item(right)],
                by_us: 20 * S as i64,
                ids: Vec::new(),
            })
            .unwrap()
            .created;
        assert_eq!(
            played(&project, lane),
            [
                (left, right, 5 * S, S / 2),
                (copies[0], copies[1], 25 * S, S / 2)
            ]
        );
    }

    #[test]
    fn crossfades_are_saved_and_older_projects_open_without_any() {
        let (mut project, lane, _, right) = touching();
        let mut old = serde_json::to_value(&project).unwrap();
        old["schema_version"] = 26.into();
        let old = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(old.schema_version, SCHEMA_VERSION);
        assert_eq!(played(&old, lane), []);
        project.apply(crossfade(lane, right, S)).unwrap();
        let saved = project.to_json().unwrap();
        assert_eq!(Project::from_json(&saved).unwrap(), project);
    }

    #[test]
    fn weights_hold_level_and_meet_at_the_ends() {
        for shape in [Shape::EqualPower, Shape::Linear] {
            for bend in [-0.6, 0.0, 0.6] {
                let fade = Crossfade {
                    duration_us: S,
                    shape,
                    bend,
                };
                for step in 0..=10 {
                    let (out, into) = fade.weights(step as f32 / 10.0);
                    let level = match shape {
                        Shape::EqualPower => out * out + into * into,
                        Shape::Linear => out + into,
                    };
                    assert!((level - 1.0).abs() < 1e-5);
                }
                assert!((fade.weights(0.0).0 - 1.0).abs() < 1e-6);
                assert!((fade.weights(1.0).1 - 1.0).abs() < 1e-6);
            }
        }
    }
}
