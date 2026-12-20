//! A track's sound under a name, to use again on other tracks and in other projects. It holds
//! settings only: no media, clip curves, speakers, level, mute or ducking.

use crate::{Command, EditError, Effects, Media, Project, Tone, Track, TrackKind, invalid};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The newest chain this build reads. Raise it with every device, or setting of one, that an
/// older build would not know.
/// Version 2 added the reverb and delay.
pub const VERSION: u32 = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedChain {
    pub version: u32,
    pub name: String,
    /// The rack: preset, devices, order and bypass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<Effects>,
    /// The voice knobs that run before the rack. A chain saved from music has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<VoiceKnobs>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceKnobs {
    pub tone: Tone,
    pub de_ess: f32,
}

fn voiced(track: &Track) -> bool {
    matches!(track.kind, TrackKind::Narration | TrackKind::Recording)
}

impl SavedChain {
    /// The sound of `track` as a chain named `name`.
    pub fn of(track: &Track, name: &str) -> Result<Self, EditError> {
        let chain = Self {
            version: VERSION,
            name: name.trim().to_owned(),
            effects: track.effects.clone(),
            voice: voiced(track).then(|| VoiceKnobs {
                tone: track.active_tone(),
                de_ess: track.de_ess,
            }),
        };
        chain.validate()?;
        Ok(chain)
    }

    /// Reads a saved chain. A newer one is refused by its version, before its devices are read.
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }
        let damaged = |error| format!("It is not a chain this app can read: {error}");
        let Header { version } = serde_json::from_slice(bytes).map_err(damaged)?;
        if version > VERSION {
            return Err("A newer version of Cueframe Studio saved it. Update to use it.".into());
        }
        let chain: Self = serde_json::from_slice(bytes).map_err(damaged)?;
        chain.validate().map_err(|error| error.to_string())?;
        Ok(chain)
    }

    pub fn validate(&self) -> Result<(), EditError> {
        if self.version == 0 || self.version > VERSION {
            return invalid("This chain is from another version of Cueframe Studio.");
        }
        if self.name.trim().is_empty() || self.name.chars().count() > 60 {
            return invalid("Name the chain in up to 60 characters.");
        }
        if self.effects.is_none() && self.voice.is_none() {
            return invalid("This track has no effects to save. Choose a preset first.");
        }
        if let Some(effects) = &self.effects {
            effects.validate()?;
        }
        if let Some(voice) = &self.voice {
            voice.tone.validate()?;
            if !(0.0..=1.0).contains(&voice.de_ess) {
                return invalid("De-essing goes from 0 to 1.");
            }
        }
        Ok(())
    }
}

impl Project {
    /// Gives `track` a saved chain's sound, all or nothing. Clips keep their curves, and a curve
    /// on a knob the chain sets still decides that knob's value where it is drawn.
    pub(crate) fn apply_chain(&mut self, track: Uuid, chain: SavedChain) -> Result<(), EditError> {
        chain.validate()?;
        let lane = self.track_mut(track)?;
        if lane.kind.media() != Media::Audio {
            return invalid("Effect chains are only for sound tracks.");
        }
        if chain.voice.is_some() && !voiced(lane) {
            return invalid("This chain has voice knobs, so it only fits a voice track.");
        }
        if let Some(VoiceKnobs { tone, de_ess }) = chain.voice {
            lane.de_ess = de_ess;
            if chain.effects.is_some() {
                lane.preset_tone = tone;
            } else {
                lane.tone = tone;
            }
        }
        lane.effects = chain.effects;
        Ok(())
    }

    /// The project as it would sound with `chain` on `track`, for hearing it first.
    pub fn with_chain(&self, track: Uuid, chain: &SavedChain) -> Result<Self, EditError> {
        let mut project = self.clone();
        project.apply(Command::ApplyChain {
            track,
            chain: Box::new(chain.clone()),
        })?;
        Ok(project)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Asset, AssetKind, Clip, Command, Parameter, Preset, Stage};

    fn cut() -> (Project, Uuid, Uuid) {
        let mut project = Project::new("Sounds");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "Ryan".into(),
                kind: AssetKind::Audio,
                file: "ryan.wav".into(),
                duration_us: Some(4_000_000),
                sound: None,
            })
            .unwrap();
        let of = |project: &Project, kind| {
            let mut tracks = project.tracks.iter();
            tracks.find(|track| track.kind == kind).unwrap().id
        };
        let (from, to) = (
            of(&project, TrackKind::Narration),
            of(&project, TrackKind::Recording),
        );
        for track in [from, to] {
            project
                .insert_clip(track, Media::Audio, Clip::new(asset, 0, 0, 4_000_000))
                .unwrap();
        }
        (project, from, to)
    }

    #[test]
    fn a_chain_carries_the_sound_and_leaves_everything_else() {
        let (mut project, from, to) = cut();
        let mut effects = Effects::new(Preset::Podcast);
        effects.toggle(Stage::Utility);
        effects.move_stage(Stage::Compressor, 0);
        effects.toggle(Stage::Equalizer);
        project
            .apply(Command::TrackEffects {
                track: from,
                effects: Some(effects.clone()),
            })
            .unwrap();
        project
            .apply(Command::DeEss {
                track: from,
                amount: 0.4,
            })
            .unwrap();
        // The other track has a curve drawn on one of the knobs the chain sets.
        let clip = project.track(to).unwrap().clips[0].id;
        let lane = project.track_mut(to).unwrap();
        lane.gain_db = -3.0;
        lane.clips[0].curves.insert(
            Parameter::Warmth,
            vec![crate::GainPoint {
                source_us: 0,
                level: 0.75,
                bend: 0.0,
            }],
        );
        let before = project.track(to).unwrap().clone();

        let chain = SavedChain::of(project.track(from).unwrap(), " Ryan ").unwrap();
        let read = SavedChain::from_json(&serde_json::to_vec(&chain).unwrap()).unwrap();
        assert_eq!(read, chain);
        let tried = project.with_chain(to, &read).unwrap();
        assert_eq!(
            project.track(to).unwrap(),
            &before,
            "trying changes nothing"
        );
        project
            .apply(Command::ApplyChain {
                track: to,
                chain: Box::new(read),
            })
            .unwrap();
        assert_eq!(project, tried);
        let after = project.track(to).unwrap();
        assert_eq!(after.effects, Some(effects));
        assert_eq!(
            after.active_tone(),
            project.track(from).unwrap().active_tone()
        );
        assert!((after.de_ess - 0.4).abs() < 1e-6);
        assert_eq!(after.clips, before.clips, "clips and curves stay");
        assert_eq!(after.clips[0].id, clip);
        assert!(
            (after.gain_db + 3.0).abs() < 1e-6,
            "level is the track's own"
        );
        assert!((after.heard_at(Parameter::Warmth, 0).0 - 0.75).abs() < 1e-6);
    }

    #[test]
    fn a_chain_that_does_not_fit_or_read_changes_nothing() {
        let (mut project, from, _) = cut();
        let chain = SavedChain::of(project.track(from).unwrap(), "Ryan").unwrap();
        let before = project.clone();
        let of = |kind| project.tracks.iter().find(|t| t.kind == kind).unwrap().id;
        let (music, video) = (of(TrackKind::Music), of(TrackKind::Video));
        assert!(
            SavedChain::of(project.track(music).unwrap(), "Bed").is_err(),
            "nothing to save"
        );
        let newer = SavedChain {
            version: VERSION + 1,
            ..chain.clone()
        };
        for (track, chain) in [(music, &chain), (video, &chain), (from, &newer)] {
            assert!(project.with_chain(track, chain).is_err());
            let chain = Box::new(chain.clone());
            assert!(project.apply(Command::ApplyChain { track, chain }).is_err());
            assert_eq!(project, before);
        }
        for (saved, says) in [
            (r#"{"version":9,"name":"N","spring":{}}"#, "newer version"),
            (r#"{"version":1,"name":"N","spring":{}}"#, "spring"),
            (r#"{"version":1,"name":"","effects":null}"#, "Name"),
            (
                r#"{"version":1,"name":"N","effects":{"preset":"clean","order":["flanger"]}}"#,
                "flanger",
            ),
            ("not json", "not a chain"),
        ] {
            let error = SavedChain::from_json(saved.as_bytes()).unwrap_err();
            assert!(error.contains(says), "{error}");
        }
    }
}
