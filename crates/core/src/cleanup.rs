//! How much steady room noise and how much of the breaths a voice track takes out. What they are
//! is found in each recording by the audio crate; the project keeps only these strengths.

use crate::{EditError, Project, Track, TrackKind, invalid};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceCleanup {
    /// 0 none … 1 as much as can be taken.
    pub noise: f32,
    pub breaths: f32,
    /// Plays the recording as it is and keeps the strengths.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bypassed: bool,
}

impl VoiceCleanup {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether it changes the sound.
    pub fn active(&self) -> bool {
        !self.bypassed && (self.noise > 0.0 || self.breaths > 0.0)
    }
}

impl Track {
    /// Narration and recordings: the tracks with voice controls.
    pub fn voiced(&self) -> bool {
        matches!(self.kind, TrackKind::Narration | TrackKind::Recording)
    }

    pub(crate) fn check_cleanup(&self, cleanup: &VoiceCleanup) -> Result<(), EditError> {
        let strength = |value: f32| (0.0..=1.0).contains(&value);
        if !strength(cleanup.noise) || !strength(cleanup.breaths) {
            return invalid("Noise and breath reduction go from 0 to 1.");
        }
        if !cleanup.is_default() && !self.voiced() {
            return invalid("Noise and breath reduction are for voice tracks.");
        }
        Ok(())
    }
}

impl Project {
    pub(crate) fn set_cleanup(
        &mut self,
        track: Uuid,
        cleanup: VoiceCleanup,
    ) -> Result<(), EditError> {
        let lane = self.track_mut(track)?;
        lane.check_cleanup(&cleanup)?;
        lane.voice_cleanup = cleanup;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, SCHEMA_VERSION};

    #[test]
    fn strengths_are_kept_checked_and_absent_from_older_projects() {
        let mut project = Project::new("Interview");
        let (voice, music) = (project.tracks[3].id, project.tracks[2].id);
        let plain = serde_json::to_value(&project).unwrap();
        assert!(!plain.to_string().contains("voice_cleanup"));
        let mut old = plain;
        old["schema_version"] = 30.into();
        let opened = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(opened, project);
        assert_eq!(opened.schema_version, SCHEMA_VERSION);

        let cleanup = VoiceCleanup {
            noise: 0.6,
            breaths: 0.3,
            bypassed: true,
        };
        let set = |track, cleanup| Command::VoiceCleanup { track, cleanup };
        project.apply(set(voice, cleanup)).unwrap();
        assert!(!cleanup.active());
        let saved = Project::from_json(&project.to_json().unwrap()).unwrap();
        assert_eq!(saved.tracks[3].voice_cleanup, cleanup);
        let before = project.clone();
        let wild = VoiceCleanup {
            noise: f32::NAN,
            ..cleanup
        };
        assert!(project.apply(set(voice, wild)).is_err());
        assert!(project.apply(set(music, cleanup)).is_err());
        assert_eq!(project, before);
    }
}
