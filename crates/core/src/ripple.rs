//! Ripple delete: removes a time range from chosen lanes and closes the gap, so everything after
//! it moves earlier by the range's length. Clips crossing an edge keep the parts outside the
//! range at the same source offsets, and scenes shrink or move with the time they describe.
use crate::{Clip, EditError, MIN_CLIP_US, Micros, Project, invalid};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Where a timeline position lands once `start..end` is removed.
fn close(at: Micros, start: Micros, end: Micros) -> Micros {
    if at <= start {
        at
    } else if at < end {
        start
    } else {
        at - (end - start)
    }
}

/// The parts of a clip outside `start..end`, already shifted into place. A piece shorter than
/// the minimum clip length is dropped with the range.
fn surviving(clip: &Clip, start: Micros, end: Micros) -> Vec<Clip> {
    let (s, e) = (clip.start_us, clip.end_us());
    if e <= start {
        return vec![clip.clone()];
    }
    if s >= end {
        let mut moved = clip.clone();
        moved.start_us = s - (end - start);
        return vec![moved];
    }
    let mut pieces = Vec::new();
    if s < start {
        let mut left = clip.clone();
        left.duration_us = start - s;
        left.fade_out_us = 0;
        left.fade_in_us = left.fade_in_us.min(left.duration_us);
        pieces.push(left);
    }
    if e > end {
        let mut right = clip.clone();
        if s < start {
            right.id = Uuid::new_v4();
            right.turn_id = None;
        }
        right.start_us = start;
        right.source_in_us = clip.source_in_us + clip.scaled(end - s);
        right.duration_us = e - end;
        right.fade_in_us = 0;
        right.fade_out_us = right.fade_out_us.min(right.duration_us);
        pieces.push(right);
    }
    pieces.retain(|piece| piece.duration_us >= MIN_CLIP_US);
    pieces
}

impl Project {
    /// Removes `start_us..end_us` from the given lanes, or every lane when none are named.
    pub(crate) fn ripple_delete(
        &mut self,
        start_us: Micros,
        end_us: Micros,
        tracks: Option<Vec<Uuid>>,
    ) -> Result<(), EditError> {
        if end_us < start_us + MIN_CLIP_US {
            return invalid("Choose a range of at least 10 ms to remove.");
        }
        let lanes: HashSet<Uuid> = match tracks {
            Some(ids) => {
                for id in &ids {
                    self.track(*id)?;
                }
                ids.into_iter().collect()
            }
            None => self.tracks.iter().map(|t| t.id).collect(),
        };
        self.check_links_ripple_together(&lanes, start_us)?;

        let mut draft = self.clone();
        // Right halves of split clips form their own link groups, one per original group.
        let mut relinked: HashMap<Uuid, Uuid> = HashMap::new();
        for track in draft.tracks.iter_mut().filter(|t| lanes.contains(&t.id)) {
            let clips = std::mem::take(&mut track.clips);
            for clip in &clips {
                for mut piece in surviving(clip, start_us, end_us) {
                    let split_right = piece.id != clip.id;
                    if split_right && let Some(link) = piece.link {
                        piece.link = Some(*relinked.entry(link).or_insert_with(Uuid::new_v4));
                    }
                    track.place(piece)?;
                }
            }
        }
        draft.scenes = std::mem::take(&mut draft.scenes)
            .into_iter()
            .filter_map(|mut scene| {
                scene.start_us = close(scene.start_us, start_us, end_us);
                scene.end_us = close(scene.end_us, start_us, end_us);
                (scene.end_us >= scene.start_us + MIN_CLIP_US).then_some(scene)
            })
            .collect();
        draft.validate()?;
        *self = draft;
        Ok(())
    }

    /// Removes `start_us..end_us` from every lane, leaving the time empty.
    pub(crate) fn lift(&mut self, start_us: Micros, end_us: Micros) -> Result<(), EditError> {
        let scenes = self.scenes.clone();
        let mut draft = self.clone();
        draft.ripple_delete(start_us, end_us, None)?;
        draft.insert_segment(
            start_us,
            Segment {
                len: end_us - start_us,
                lanes: Vec::new(),
            },
        )?;
        draft.scenes = scenes;
        draft.validate()?;
        *self = draft;
        Ok(())
    }

    /// Moves `start_us..end_us` on every lane so it begins where `to_us` was, closing the hole.
    pub(crate) fn move_range(
        &mut self,
        start_us: Micros,
        end_us: Micros,
        to_us: Micros,
    ) -> Result<(), EditError> {
        if end_us < start_us + MIN_CLIP_US || (start_us < to_us && to_us < end_us) {
            return invalid("Move a range of at least 10 ms to a time outside it.");
        }
        // A range may carry whole scenes or lie inside one; crossing a scene edge tears it.
        let tears = self.scenes.iter().any(|scene| {
            let overlaps = scene.start_us < end_us && scene.end_us > start_us;
            let carried = scene.start_us >= start_us && scene.end_us <= end_us;
            let holds = scene.start_us <= start_us && scene.end_us >= end_us;
            overlaps && !carried && !holds
        });
        if tears {
            return invalid("That move would tear a scene apart; move whole scenes instead.");
        }
        let len = end_us - start_us;
        let at = if to_us >= end_us { to_us - len } else { to_us };
        // Where a time ends up: inside the range it travels with it, between the range and the
        // destination it shifts by the range's length, elsewhere it stays.
        let map = |t: Micros| -> Micros {
            if (start_us..end_us).contains(&t) {
                t - start_us + at
            } else if to_us <= start_us && (to_us..start_us).contains(&t) {
                t + len
            } else if to_us >= end_us && (end_us..to_us).contains(&t) {
                t - len
            } else {
                t
            }
        };
        let mut draft = self.clone();
        let segment = draft.extract(start_us, end_us, false);
        draft.ripple_delete(start_us, end_us, None)?;
        draft.insert_segment(at, segment)?;
        draft.scenes = self
            .scenes
            .iter()
            .map(|scene| {
                let mut moved = scene.clone();
                // A scene holding both the range and where it goes keeps its place.
                let keeps =
                    scene.start_us <= start_us.min(to_us) && scene.end_us >= end_us.max(to_us);
                if !keeps {
                    moved.start_us = map(scene.start_us);
                    moved.end_us = map(scene.end_us - 1) + 1;
                }
                moved
            })
            .collect();
        draft.scenes.sort_by_key(|s| s.start_us);
        draft.validate()?;
        *self = draft;
        Ok(())
    }

    /// A ripple that moves one linked clip must move all of them, or picture and sound drift.
    fn check_links_ripple_together(
        &self,
        lanes: &HashSet<Uuid>,
        start_us: Micros,
    ) -> Result<(), EditError> {
        let moving: HashSet<Uuid> = self
            .tracks
            .iter()
            .filter(|t| lanes.contains(&t.id))
            .flat_map(|t| &t.clips)
            .filter(|c| c.end_us() > start_us)
            .filter_map(|c| c.link)
            .collect();
        let left_behind = self
            .tracks
            .iter()
            .filter(|t| !lanes.contains(&t.id))
            .flat_map(|t| &t.clips)
            .any(|c| c.link.is_some_and(|link| moving.contains(&link)));
        if left_behind {
            return invalid("Include every lane with clips linked to the ones this range moves.");
        }
        Ok(())
    }
}

/// Clips cut out of a time range, positioned relative to its start, per lane.
struct Segment {
    len: Micros,
    lanes: Vec<(Uuid, Vec<Clip>)>,
}

/// The part of a clip inside `start..end`, positioned relative to `start`.
fn inside(clip: &Clip, start: Micros, end: Micros) -> Option<Clip> {
    let (s, e) = (clip.start_us.max(start), clip.end_us().min(end));
    if e < s.saturating_add(MIN_CLIP_US) {
        return None;
    }
    let mut piece = clip.clone();
    piece.source_in_us = clip.source_at(s);
    piece.start_us = s - start;
    piece.duration_us = e - s;
    piece.fade_in_us = if s == clip.start_us {
        clip.fade_in_us.min(piece.duration_us)
    } else {
        0
    };
    piece.fade_out_us = if e == clip.end_us() {
        clip.fade_out_us.min(piece.duration_us - piece.fade_in_us)
    } else {
        0
    };
    Some(piece)
}

/// A fresh link ID per original link, so new pieces never join the group they came from.
fn relink(piece: &mut Clip, links: &mut HashMap<Uuid, Uuid>) {
    if let Some(link) = piece.link {
        piece.link = Some(*links.entry(link).or_insert_with(Uuid::new_v4));
    }
}

impl Project {
    /// Copies what every lane holds in `start..end`. A moved clip that lies wholly inside keeps
    /// its ID and link; copies and pieces of crossing clips get new IDs and links.
    fn extract(&self, start: Micros, end: Micros, copy: bool) -> Segment {
        let mut links = HashMap::new();
        let lanes = self
            .tracks
            .iter()
            .map(|track| {
                let pieces = track
                    .clips
                    .iter()
                    .filter_map(|clip| {
                        let mut piece = inside(clip, start, end)?;
                        let whole = piece.duration_us == clip.duration_us;
                        if copy || !whole {
                            piece.id = Uuid::new_v4();
                            piece.turn_id = None;
                            relink(&mut piece, &mut links);
                        }
                        Some(piece)
                    })
                    .collect();
                (track.id, pieces)
            })
            .collect();
        Segment {
            len: end - start,
            lanes,
        }
    }

    /// Opens `len` of empty time at `at` on every lane; scenes starting there or later move.
    pub(crate) fn insert_time(&mut self, at: Micros, len: Micros) -> Result<(), EditError> {
        self.insert_segment(
            at,
            Segment {
                len,
                lanes: Vec::new(),
            },
        )
    }

    /// Opens a gap at `at` on every lane and puts the segment in it. A clip crossing `at` is
    /// split there; its right part moves with everything after it.
    fn insert_segment(&mut self, at: Micros, segment: Segment) -> Result<(), EditError> {
        let mut links = HashMap::new();
        for track in &mut self.tracks {
            let clips = std::mem::take(&mut track.clips);
            for clip in clips {
                let mut pieces = Vec::new();
                if clip.start_us < at && at < clip.end_us() {
                    pieces.extend(inside(&clip, clip.start_us, at).map(|mut left| {
                        left.id = clip.id;
                        left.start_us = clip.start_us;
                        left
                    }));
                    pieces.extend(inside(&clip, at, clip.end_us()).map(|mut right| {
                        right.id = Uuid::new_v4();
                        right.turn_id = None;
                        relink(&mut right, &mut links);
                        right.start_us = at + segment.len;
                        right
                    }));
                } else {
                    let mut kept = clip;
                    if kept.start_us >= at {
                        kept.start_us += segment.len;
                    }
                    pieces.push(kept);
                }
                for piece in pieces {
                    track.place(piece)?;
                }
            }
        }
        for (track, pieces) in segment.lanes {
            let lane = self.track_mut(track)?;
            for mut piece in pieces {
                piece.start_us += at;
                lane.place(piece)?;
            }
        }
        for scene in &mut self.scenes {
            if scene.start_us >= at {
                scene.start_us += segment.len;
                scene.end_us += segment.len;
            }
        }
        Ok(())
    }

    /// Moves a scene and everything inside it to a new place in scene order. Scenes after both
    /// places are untouched; clips crossing a scene edge are split there.
    pub(crate) fn move_scene(&mut self, id: Uuid, index: usize) -> Result<(), EditError> {
        let scene = self.scene(id)?.clone();
        if index >= self.scenes.len() {
            return invalid("Choose a position in the scene list.");
        }
        let mut draft = self.clone();
        let segment = draft.extract(scene.start_us, scene.end_us, false);
        let len = segment.len;
        draft.ripple_delete(scene.start_us, scene.end_us, None)?;
        draft.scenes.retain(|s| s.id != id);
        let at = match draft.scenes.get(index) {
            Some(next) => next.start_us,
            None => draft.scenes.last().map_or(scene.start_us, |s| s.end_us),
        };
        draft.insert_segment(at, segment)?;
        draft.place_scene(crate::Scene {
            start_us: at,
            end_us: at + len,
            ..scene
        })?;
        draft.validate()?;
        *self = draft;
        Ok(())
    }

    /// Copies a scene and its clips right after it, pushing later work back. Returns the copy.
    pub(crate) fn duplicate_scene(&mut self, id: Uuid) -> Result<Uuid, EditError> {
        let scene = self.scene(id)?.clone();
        let mut draft = self.clone();
        let segment = draft.extract(scene.start_us, scene.end_us, true);
        draft.insert_segment(scene.end_us, segment)?;
        let copy = crate::Scene {
            id: Uuid::new_v4(),
            name: format!("{} copy", scene.name).chars().take(100).collect(),
            start_us: scene.end_us,
            end_us: scene.end_us + (scene.end_us - scene.start_us),
            transition: scene.transition,
        };
        let created = copy.id;
        draft.place_scene(copy)?;
        draft.validate()?;
        *self = draft;
        Ok(created)
    }
}
