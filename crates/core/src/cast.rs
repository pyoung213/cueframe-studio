//! Project roles are independent of the reusable voice library.
use crate::{EditError, Performance, Project, TrackKind, invalid, performance::Style};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Speaker {
    pub id: Uuid,
    pub name: String,
    pub voice_id: Option<String>,
    pub delivery: Style,
}

impl Speaker {
    pub fn new(name: String, voice_id: Option<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name,
            voice_id,
            delivery: Style::default(),
        }
    }

    fn validate(&self) -> Result<(), EditError> {
        if self.name.trim().is_empty() || self.name.chars().count() > 100 {
            return invalid("A speaker needs a name of up to 100 characters.");
        }
        if self
            .voice_id
            .as_ref()
            .is_some_and(|id| id.trim().is_empty())
        {
            return invalid("Choose a voice or leave the speaker unassigned.");
        }
        if !crate::performance::PITCH_RANGE.contains(&self.delivery.pitch_semitones) {
            return invalid("Speaker pitch goes from −6 to +6 semitones.");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Turn {
    pub id: Uuid,
    pub speaker_id: Uuid,
    pub performance: Performance,
    /// In a dubbed cut, the line as it was in the original language. Schema 23.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<Performance>,
}

impl Project {
    pub fn set_speaker(&mut self, speaker: Speaker) -> Result<(), EditError> {
        speaker.validate()?;
        if let Some(existing) = self.cast.iter_mut().find(|role| role.id == speaker.id) {
            *existing = speaker;
        } else {
            self.cast.push(speaker);
        }
        Ok(())
    }

    pub fn reorder_turn(&mut self, turn: Uuid, index: usize) -> Result<(), EditError> {
        if index >= self.turns.len() {
            return invalid("Choose a position in the script.");
        }
        let Some(from) = self.turns.iter().position(|line| line.id == turn) else {
            return invalid("This turn is missing.");
        };
        let line = self.turns.remove(from);
        self.turns.insert(index, line);
        Ok(())
    }

    pub fn edit_turn(
        &mut self,
        turn: Uuid,
        speaker_id: Uuid,
        performance: Performance,
    ) -> Result<(), EditError> {
        self.validate_turn(speaker_id, &performance)?;
        let Some(line) = self.turns.iter_mut().find(|line| line.id == turn) else {
            return invalid("This turn is missing.");
        };
        line.speaker_id = speaker_id;
        line.performance = performance;
        Ok(())
    }

    fn validate_turn(&self, speaker_id: Uuid, performance: &Performance) -> Result<(), EditError> {
        if !self.cast.iter().any(|role| role.id == speaker_id) {
            return invalid("Choose a project speaker.");
        }
        performance.validate()
    }

    pub fn add_turn(
        &mut self,
        speaker_id: Uuid,
        performance: Performance,
    ) -> Result<Uuid, EditError> {
        self.validate_turn(speaker_id, &performance)?;
        let id = Uuid::new_v4();
        self.turns.push(Turn {
            id,
            speaker_id,
            performance,
            original: None,
        });
        Ok(id)
    }

    pub(crate) fn validate_cast(&self) -> Result<(), EditError> {
        let mut speakers = HashSet::new();
        for role in &self.cast {
            role.validate()?;
            if !speakers.insert(role.id) {
                return invalid("Speaker IDs must be unique.");
            }
        }
        let mut turns = HashSet::new();
        for turn in &self.turns {
            if !turns.insert(turn.id) || !speakers.contains(&turn.speaker_id) {
                return invalid("Each turn needs a unique ID and a project speaker.");
            }
            turn.performance.validate()?;
        }
        let mut lanes = HashSet::new();
        let mut linked = HashSet::new();
        for track in &self.tracks {
            if let Some(id) = track.speaker_id
                && (!speakers.contains(&id)
                    || track.kind != TrackKind::Narration
                    || !lanes.insert(id))
            {
                return invalid("A project speaker can own one narration lane.");
            }
            for clip in &track.clips {
                if let Some(turn) = clip.turn_id
                    && (!turns.contains(&turn)
                        || !linked.insert(turn)
                        || clip.performance.is_none())
                {
                    return invalid("A rendered turn needs a unique script link.");
                }
                if let Some(id) = clip.speaker_id
                    && (track.kind != TrackKind::Narration
                        || !speakers.contains(&id)
                        || track.speaker_id.is_some_and(|owner| owner != id))
                {
                    return invalid("A speaker must belong to the project and a narration lane.");
                }
            }
        }
        Ok(())
    }

    pub(crate) fn migrate_cast(&mut self) {
        for track in self
            .tracks
            .iter_mut()
            .filter(|track| track.kind == TrackKind::Narration)
        {
            let mut roles = HashMap::new();
            for clip in &mut track.clips {
                if clip.performance.is_none() {
                    continue;
                }
                let id = roles.entry(clip.voice_id.clone()).or_insert_with(|| {
                    let number = self.cast.len() + 1;
                    let role = Speaker::new(format!("Narrator {number}"), clip.voice_id.clone());
                    let id = role.id;
                    self.cast.push(role);
                    id
                });
                clip.speaker_id = Some(*id);
            }
        }
    }
}

impl std::fmt::Display for Speaker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.name)
    }
}

impl Project {
    pub(crate) fn migrate_lanes(&mut self) {
        let mut assigned = HashSet::new();
        for track in &mut self.tracks {
            let mut speakers = track.clips.iter().filter_map(|clip| clip.speaker_id);
            if let Some(id) = speakers.next()
                && speakers.all(|other| other == id)
                && assigned.insert(id)
            {
                track.speaker_id = Some(id);
            }
        }
    }

    pub fn speaker_for_take(&self, name: &str, voice_id: &str) -> Speaker {
        self.cast
            .iter()
            .find(|role| role.name == name && role.voice_id.as_deref() == Some(voice_id))
            .cloned()
            .unwrap_or_else(|| Speaker::new(name.into(), Some(voice_id.into())))
    }

    fn speaker_lane(&mut self, id: Uuid) -> Result<Uuid, EditError> {
        let role = self
            .cast
            .iter()
            .find(|role| role.id == id)
            .ok_or_else(|| EditError::Invalid("Choose a project speaker.".into()))?;
        if let Some(lane) = self.tracks.iter().find(|lane| lane.speaker_id == Some(id)) {
            return Ok(lane.id);
        }
        let name = role.name.clone();
        if let Some(lane) = self.tracks.iter_mut().find(|track| {
            track.kind == TrackKind::Narration
                && track.speaker_id.is_none()
                && track.clips.is_empty()
        }) {
            lane.name = name;
            lane.speaker_id = Some(id);
            return Ok(lane.id);
        }
        let lane = self.add_track(TrackKind::Narration, &name)?;
        self.track_mut(lane)?.speaker_id = Some(id);
        Ok(lane)
    }

    pub fn place_narration(
        &mut self,
        mut take: crate::Clip,
        target: Option<(Uuid, Uuid)>,
    ) -> Result<(Uuid, Uuid), EditError> {
        let mut next = self.clone();
        let lane = if let Some((track, clip)) = target {
            let original = next.remove_clip(track, clip)?;
            if original.performance.is_none() {
                return invalid("The target is not a narration take.");
            }
            take.id = original.id;
            take.start_us = original.start_us;
            take.speaker_id = original.speaker_id;
            take.turn_id = original.turn_id;
            take.gain_db = original.gain_db;
            take.fade_in_us = original.fade_in_us.min(take.duration_us);
            take.fade_out_us = original.fade_out_us.min(take.duration_us - take.fade_in_us);
            track
        } else {
            let Some(speaker) = take.speaker_id else {
                return invalid("Choose a speaker first.");
            };
            let lane = next.speaker_lane(speaker)?;
            take.validate()?;
            let track = next.track(lane)?;
            if track
                .clips
                .iter()
                .any(|clip| clip.start_us < take.end_us() && take.start_us < clip.end_us())
            {
                take.start_us = track.end_us();
            }
            lane
        };
        if take.performance.is_none() || next.track(lane)?.kind != TrackKind::Narration {
            return invalid("Only a performed take can go on a narration lane.");
        }
        let clip = next.insert_clip(lane, crate::Media::Audio, take)?;
        *self = next;
        Ok((lane, clip))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnTiming {
    /// Later lines stay where they are; a longer take that would collide is refused.
    #[default]
    Keep,
    /// Later lines move by the change in length.
    Ripple,
}

impl Project {
    fn turn_index(&self, turn: Uuid) -> Result<usize, EditError> {
        self.turns
            .iter()
            .position(|line| line.id == turn)
            .ok_or_else(|| EditError::Invalid("Missing script turn.".into()))
    }

    /// Where a first take of `turn` goes: right after the latest-ending take of an earlier line
    /// in the script, or the start when none has one.
    pub fn turn_start(&self, turn: Uuid) -> Result<crate::Micros, EditError> {
        let index = self.turn_index(turn)?;
        Ok(self.turns[..index]
            .iter()
            .filter_map(|line| self.turn_clip(line.id))
            .map(|(_, clip)| clip.end_us())
            .max()
            .unwrap_or(0))
    }

    pub fn turn_gap(&self, turn: Uuid) -> Option<i64> {
        let index = self.turn_index(turn).ok()?;
        let previous = self.turns.get(index.checked_sub(1)?)?;
        let (_, before) = self.turn_clip(previous.id)?;
        let (_, current) = self.turn_clip(turn)?;
        Some(current.start_us as i64 - before.end_us() as i64)
    }

    pub(crate) fn set_turn_gap(&mut self, turn: Uuid, gap_us: i64) -> Result<(), EditError> {
        let index = self.turn_index(turn)?;
        let Some(current) = self.turn_gap(turn) else {
            return invalid("Generate this line and the preceding line first.");
        };
        let previous = self
            .turn_clip(self.turns[index - 1].id)
            .ok_or_else(|| EditError::Invalid("Missing earlier line.".into()))?
            .1;
        if i128::from(gap_us) < -i128::from(previous.duration_us) {
            return invalid("An interruption cannot start before the previous line.");
        }
        let mut next = self.clone();
        next.shift_turns(index, i128::from(gap_us) - i128::from(current))?;
        next.validate()?;
        *self = next;
        Ok(())
    }

    fn shift_turns(&mut self, index: usize, delta: i128) -> Result<(), EditError> {
        let turns: HashSet<_> = self.turns[index..].iter().map(|turn| turn.id).collect();
        for lane in &mut self.tracks {
            for clip in &mut lane.clips {
                if clip.turn_id.is_some_and(|id| turns.contains(&id)) {
                    if clip.link.is_some() {
                        return invalid("Unlink the dialogue clip before shifting it.");
                    }
                    clip.start_us =
                        u64::try_from(i128::from(clip.start_us) + delta).map_err(|_| {
                            EditError::Invalid(
                                "The pause would move dialogue outside the timeline.".into(),
                            )
                        })?;
                    clip.validate()?;
                }
            }
            lane.clips.sort_by_key(|clip| clip.start_us);
        }
        Ok(())
    }

    pub fn turn_clip(&self, turn: Uuid) -> Option<(Uuid, &crate::Clip)> {
        self.tracks.iter().find_map(|lane| {
            lane.clips
                .iter()
                .find(|clip| clip.turn_id == Some(turn))
                .map(|clip| (lane.id, clip))
        })
    }

    pub fn render_turn(
        &mut self,
        turn_id: Uuid,
        asset: crate::Asset,
        start: crate::Micros,
        timing: TurnTiming,
    ) -> Result<crate::Micros, EditError> {
        let Some(turn) = self.turns.iter().find(|turn| turn.id == turn_id) else {
            return invalid("This turn is missing.");
        };
        let Some(voice_id) = self
            .cast
            .iter()
            .find(|role| role.id == turn.speaker_id)
            .and_then(|role| role.voice_id.clone())
        else {
            return invalid("Assign a voice to this speaker.");
        };
        if asset.kind != crate::AssetKind::Audio {
            return invalid("Dialogue needs audio.");
        }
        if turn.is_untranslated() {
            return invalid(
                "Translate this line before speaking it; its original take stays until then.",
            );
        }
        let mut next = self.clone();
        let mut take = crate::Clip::new(asset.id, start, 0, asset.duration_us.unwrap_or_default());
        take.turn_id = Some(turn_id);
        take.speaker_id = Some(turn.speaker_id);
        take.direction = self.direction(&turn.performance, take.speaker_id);
        take.performance = Some(turn.performance.clone());
        take.voice_id = Some(voice_id);
        next.add_asset(asset)?;
        let target = if let Some((track, old)) = self.turn_clip(turn_id) {
            if timing == TurnTiming::Ripple {
                let index = self.turn_index(turn_id)?;
                next.shift_turns(
                    index + 1,
                    i128::from(take.duration_us) - i128::from(old.duration_us),
                )?;
            }
            if old.speaker_id == take.speaker_id {
                Some((track, old.id))
            } else {
                next.remove_clip(track, old.id)?;
                take.start_us = old.start_us;
                take.id = old.id;
                None
            }
        } else {
            None
        };
        let at = target
            .and_then(|_| self.turn_clip(turn_id))
            .map_or(take.start_us, |(_, clip)| clip.start_us);
        next.place_narration(take, target)?;
        let (_, placed) = next
            .turn_clip(turn_id)
            .ok_or_else(|| EditError::Invalid("Missing rendered turn.".into()))?;
        if placed.start_us != at {
            return invalid("This turn overlaps a clip on the speaker lane.");
        }
        let end = placed.end_us();
        next.validate()?;
        *self = next;
        Ok(end)
    }
}
