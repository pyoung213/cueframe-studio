//! Linked clips, such as a video clip and its own sound, move, split, trim and delete together.
//! Each linked edit runs on a copy of the project, so a collision on any lane refuses it whole.
use crate::{EditError, MIN_CLIP_US, Micros, Project, invalid};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A clip addressed by its track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipAt {
    pub track: Uuid,
    pub clip: Uuid,
}

/// A clip and the lane it goes to, for moving or copying several at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipMove {
    pub track: Uuid,
    pub clip: Uuid,
    pub to: Uuid,
}

fn shift(at: Micros, by: i128) -> Result<Micros, EditError> {
    Micros::try_from(i128::from(at) + by)
        .map_err(|_| EditError::Invalid("A clip would start before zero.".into()))
}

/// The lane footage sound goes on when it has none yet.
pub const FOOTAGE_SOUND: &str = "Footage sound";

impl Project {
    /// Puts a video on the first Video track at `start_us` and, when it has sound, that sound on
    /// the "Footage sound" music lane (created if missing) at the same time and source offset,
    /// linked to the picture. Silent footage gets no sound clip. Either both land or neither.
    pub fn place_footage(
        &mut self,
        asset: Uuid,
        start_us: Micros,
    ) -> Result<Vec<ClipAt>, EditError> {
        let video = self
            .asset(asset)
            .filter(|a| a.kind == crate::AssetKind::Video)
            .ok_or_else(|| EditError::Invalid("Choose a video from the library.".into()))?
            .clone();
        let length = video
            .duration_us
            .ok_or_else(|| EditError::Invalid("A video needs its length.".into()))?;
        let picture_track = self
            .tracks
            .iter()
            .find(|t| t.kind == crate::TrackKind::Video)
            .map(|t| t.id)
            .ok_or_else(|| EditError::Invalid("Add a Video track first.".into()))?;
        let mut draft = self.clone();
        let picture = draft.insert_clip(
            picture_track,
            crate::Media::Video,
            crate::Clip::new(asset, start_us, 0, length),
        )?;
        let mut placed = vec![ClipAt {
            track: picture_track,
            clip: picture,
        }];
        if let Some(sound) = video.sound.and_then(|id| draft.asset(id).cloned()) {
            let lane = match draft
                .tracks
                .iter()
                .find(|t| t.kind == crate::TrackKind::Music && t.name == FOOTAGE_SOUND)
            {
                Some(lane) => lane.id,
                None => draft.add_track(crate::TrackKind::Music, FOOTAGE_SOUND)?,
            };
            let heard = sound.duration_us.unwrap_or(length).min(length);
            let clip = draft.insert_clip(
                lane,
                crate::Media::Audio,
                crate::Clip::new(sound.id, start_us, 0, heard),
            )?;
            placed.push(ClipAt { track: lane, clip });
            draft.link_clips(&placed)?;
        }
        *self = draft;
        Ok(placed)
    }

    /// The clip and every clip linked to it, the given clip first.
    pub fn linked(&self, track: Uuid, clip: Uuid) -> Result<Vec<ClipAt>, EditError> {
        let lane = self.track(track)?;
        let link = lane.clips[lane.clip_index(clip)?].link;
        let mut members = vec![ClipAt { track, clip }];
        if let Some(link) = link {
            for lane in &self.tracks {
                for other in &lane.clips {
                    if other.link == Some(link) && other.id != clip {
                        members.push(ClipAt {
                            track: lane.id,
                            clip: other.id,
                        });
                    }
                }
            }
        }
        Ok(members)
    }

    fn clip_at(&self, at: ClipAt) -> Result<&crate::Clip, EditError> {
        let lane = self.track(at.track)?;
        Ok(&lane.clips[lane.clip_index(at.clip)?])
    }

    fn clip_at_mut(&mut self, at: ClipAt) -> Result<&mut crate::Clip, EditError> {
        let lane = self.track_mut(at.track)?;
        let index = lane.clip_index(at.clip)?;
        Ok(&mut lane.clips[index])
    }

    pub(crate) fn link_clips(&mut self, clips: &[ClipAt]) -> Result<Uuid, EditError> {
        let mut unique: Vec<Uuid> = clips.iter().map(|at| at.clip).collect();
        unique.sort_unstable();
        unique.dedup();
        if unique.len() < 2 || unique.len() != clips.len() {
            return invalid("Choose at least two different clips to link.");
        }
        for at in clips {
            self.clip_at(*at)?;
        }
        let link = Uuid::new_v4();
        for at in clips {
            self.clip_at_mut(*at)?.link = Some(link);
        }
        Ok(link)
    }

    pub(crate) fn unlink(&mut self, track: Uuid, clip: Uuid) -> Result<(), EditError> {
        for at in self.linked(track, clip)? {
            self.clip_at_mut(at)?.link = None;
        }
        Ok(())
    }

    /// Moves a clip and shifts every linked clip by the same amount on its own lane.
    pub(crate) fn move_linked(
        &mut self,
        from: Uuid,
        clip: Uuid,
        to: Uuid,
        start_us: Micros,
    ) -> Result<(), EditError> {
        let members = self.linked(from, clip)?;
        let by = i128::from(start_us) - i128::from(self.clip_at(members[0])?.start_us);
        let mut draft = self.clone();
        let mut others = Vec::new();
        for at in &members[1..] {
            others.push((at.track, draft.remove_clip(at.track, at.clip)?));
        }
        draft.move_clip(from, clip, to, start_us)?;
        for (track, mut other) in others {
            other.start_us = shift(other.start_us, by)?;
            draft.track_mut(track)?.place(other)?;
        }
        *self = draft;
        Ok(())
    }

    /// Trims a clip and moves the matching edges of every linked clip by the same amounts.
    pub(crate) fn trim_linked(
        &mut self,
        track: Uuid,
        clip: Uuid,
        start_us: Micros,
        end_us: Micros,
    ) -> Result<(), EditError> {
        let members = self.linked(track, clip)?;
        let target = self.clip_at(members[0])?;
        let by_start = i128::from(start_us) - i128::from(target.start_us);
        let by_end = i128::from(end_us) - i128::from(target.end_us());
        let mut draft = self.clone();
        for at in members {
            let member = draft.clip_at(at)?;
            let (start, end) = (
                shift(member.start_us, by_start)?,
                shift(member.end_us(), by_end)?,
            );
            draft.trim_clip(at.track, at.clip, start, end)?;
        }
        *self = draft;
        Ok(())
    }

    /// Plays a clip and every linked clip at `speed`. Each keeps the source it plays, so its
    /// length changes, and linked clips keep their distance from the addressed clip scaled the
    /// same way, so picture and sound stay in sync. Refused whole if any clip would collide or
    /// run past its source.
    pub(crate) fn speed_linked(
        &mut self,
        track: Uuid,
        clip: Uuid,
        speed: f64,
    ) -> Result<(), EditError> {
        crate::picture::check_speed(speed)?;
        let members = self.linked(track, clip)?;
        let anchor = self.clip_at(members[0])?;
        let (origin, ratio) = (anchor.start_us, anchor.speed / speed);
        let mut draft = self.clone();
        let mut changed = Vec::new();
        for at in &members {
            let mut member = draft.remove_clip(at.track, at.clip)?;
            let span = member.source_len();
            let distance = (i128::from(member.start_us) - i128::from(origin)) as f64 * ratio;
            member.start_us = shift(origin, distance.round() as i128)?;
            member.speed = speed;
            member.duration_us = member.unscaled(span).max(crate::MIN_CLIP_US);
            let length = draft
                .asset(member.asset_id)
                .and_then(|asset| asset.duration_us);
            if length.is_some_and(|length| member.source_in_us + member.source_len() > length) {
                member.duration_us -= 1;
            }
            if length.is_some_and(|length| member.source_in_us + member.source_len() > length) {
                return invalid("That speed would run past the end of the source.");
            }
            member.fade_in_us = member.fade_in_us.min(member.duration_us);
            member.fade_out_us = member
                .fade_out_us
                .min(member.duration_us - member.fade_in_us);
            changed.push((at.track, member));
        }
        for (track, member) in changed {
            draft.track_mut(track)?.place(member)?;
        }
        *self = draft;
        Ok(())
    }

    /// Splits a clip and every linked clip that spans the same position. The right halves are
    /// linked to each other. Returns the right halves' IDs, the given clip's first.
    pub(crate) fn split_linked(
        &mut self,
        track: Uuid,
        clip: Uuid,
        at_us: Micros,
    ) -> Result<Vec<Uuid>, EditError> {
        let members = self.linked(track, clip)?;
        let mut draft = self.clone();
        let mut rights = vec![draft.split_clip(track, clip, at_us)?];
        for at in &members[1..] {
            let member = draft.clip_at(*at)?;
            if at_us >= member.start_us + MIN_CLIP_US && at_us + MIN_CLIP_US <= member.end_us() {
                rights.push(draft.split_clip(at.track, at.clip, at_us)?);
            }
        }
        let link = (rights.len() > 1).then(Uuid::new_v4);
        for lane in &mut draft.tracks {
            for c in &mut lane.clips {
                if rights.contains(&c.id) {
                    c.link = link;
                }
            }
        }
        *self = draft;
        Ok(rights)
    }

    /// The named clips, then everything linked to them, each once. Linked clips stay on their lane.
    fn together(&self, clips: &[ClipMove]) -> Result<Vec<ClipMove>, EditError> {
        let mut all: Vec<ClipMove> = Vec::new();
        for item in clips {
            if all.iter().any(|seen| seen.clip == item.clip) {
                return invalid("Name each clip once.");
            }
            all.push(*item);
        }
        for item in clips {
            for at in self.linked(item.track, item.clip)? {
                if all.iter().all(|seen| seen.clip != at.clip) {
                    all.push(ClipMove {
                        track: at.track,
                        clip: at.clip,
                        to: at.track,
                    });
                }
            }
        }
        if all.is_empty() {
            return invalid("Choose at least one clip.");
        }
        Ok(all)
    }

    /// Moves clips, and what is linked to them, by one amount of time. Every destination is worked
    /// out before anything is placed, so one clip may take another's old place. With `copy` the
    /// originals stay and the copies get new IDs and links of their own, returned in order, the
    /// named clips' first.
    pub(crate) fn shift_together(
        &mut self,
        clips: &[ClipMove],
        by_us: i64,
        copy: bool,
    ) -> Result<Vec<Uuid>, EditError> {
        let mut draft = self.clone();
        let mut links = std::collections::BTreeMap::new();
        let mut placed = Vec::new();
        for item in self.together(clips)? {
            let at = ClipAt {
                track: item.track,
                clip: item.clip,
            };
            let (from, to) = (self.track(item.track)?.kind, self.track(item.to)?.kind);
            if from.media() != to.media() {
                return Err(EditError::WrongTrackKind {
                    expected: from.media(),
                    found: to,
                });
            }
            let mut clip = self.clip_at(at)?.clone();
            clip.start_us = shift(clip.start_us, i128::from(by_us))?;
            if copy {
                clip.id = Uuid::new_v4();
                // A script line has one take; the copy is sound that can be used freely.
                clip.turn_id = None;
                clip.link = clip
                    .link
                    .map(|link| *links.entry(link).or_insert_with(Uuid::new_v4));
            } else {
                draft.remove_clip(at.track, at.clip)?;
            }
            placed.push((item.to, clip));
        }
        let ids = placed.iter().map(|(_, clip)| clip.id).collect();
        for (to, clip) in placed {
            draft.track_mut(to)?.place(clip)?;
        }
        *self = draft;
        Ok(if copy { ids } else { Vec::new() })
    }

    pub(crate) fn delete_together(&mut self, clips: &[ClipAt]) -> Result<(), EditError> {
        let moves: Vec<ClipMove> = clips
            .iter()
            .map(|at| ClipMove {
                track: at.track,
                clip: at.clip,
                to: at.track,
            })
            .collect();
        let all = self.together(&moves)?;
        for at in &all {
            self.clip_at(ClipAt {
                track: at.track,
                clip: at.clip,
            })?;
        }
        for at in all {
            self.remove_clip(at.track, at.clip)?;
        }
        Ok(())
    }

    pub(crate) fn delete_linked(&mut self, track: Uuid, clip: Uuid) -> Result<(), EditError> {
        for at in self.linked(track, clip)? {
            self.remove_clip(at.track, at.clip)?;
        }
        Ok(())
    }
}
