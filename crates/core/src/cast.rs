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

    pub fn add_turn(
        &mut self,
        speaker_id: Uuid,
        performance: Performance,
    ) -> Result<Uuid, EditError> {
        if !self.cast.iter().any(|role| role.id == speaker_id) {
            return invalid("Choose a project speaker.");
        }
        performance.validate()?;
        let id = Uuid::new_v4();
        self.turns.push(Turn {
            id,
            speaker_id,
            performance,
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
        for track in &self.tracks {
            for clip in &track.clips {
                if let Some(id) = clip.speaker_id
                    && (track.kind != TrackKind::Narration || !speakers.contains(&id))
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
