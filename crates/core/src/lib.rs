//! Project rules and timeline arithmetic. No I/O: storage, audio and UI build on these values.

use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

pub mod align;
pub mod brand;
pub mod camera;
pub mod captions;
pub mod capture;
mod direct;
pub mod direction;
pub mod dub;
pub use direct::Suggested;
pub use direction::{Delivery, Direction, Pronunciation};
mod fit;
pub use fit::FitPlan;
mod cast;
pub mod chains;
pub mod changes;
pub mod cleanup;
mod command;
pub mod devices;
mod envelope;
pub mod fade;
mod highlight;
pub mod issues;
pub mod join;
mod link;
pub mod marks;
pub mod performance;
pub mod picture;
pub mod redact;
pub mod reframe;
pub mod retake;
mod ripple;
mod scene;
pub mod spoken;
pub mod suggest;
mod tone;
pub use envelope::{GainPoint, Parameter, gain_at, insert_on_curve};
pub mod transition;

pub use cast::{Speaker, Turn, TurnTiming};
pub use command::{BatchError, Command, CommandResult};
pub use link::{ClipAt, ClipMove, FOOTAGE_SOUND};
pub use performance::Performance;
pub use picture::{Crop, Picture};
pub use scene::Scene;
pub use tone::{Effects, Preset, Stage, Tone};

/// Newest project file format this build reads and writes.
pub const SCHEMA_VERSION: u32 = 32;
/// Timeline positions and lengths, in microseconds.
pub type Micros = u64;

pub const MAX_PROJECT_US: Micros = 4 * 60 * 60 * 1_000_000;
pub const MIN_CLIP_US: Micros = 10_000;
pub const GAIN_DB_RANGE: std::ops::RangeInclusive<f32> = -60.0..=24.0;
const MAX_TRACKS: usize = 64;
const MAX_CLIPS_PER_TRACK: usize = 2_000;
const MAX_ASSETS: usize = 10_000;

#[derive(Clone, Debug, PartialEq)]
pub enum EditError {
    TrackNotFound(Uuid),
    ClipNotFound(Uuid),
    SceneNotFound(Uuid),
    Overlap { track: Uuid },
    WrongTrackKind { expected: Media, found: TrackKind },
    Invalid(String),
    UnsupportedSchema(u32),
    Json(String),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TrackNotFound(id) => write!(f, "No track {id}."),
            Self::ClipNotFound(id) => write!(f, "No clip {id}."),
            Self::SceneNotFound(id) => write!(f, "No scene {id}."),
            Self::Overlap { .. } => write!(f, "Clips on one track cannot overlap."),
            Self::WrongTrackKind { expected, found } => {
                write!(f, "A {expected:?} clip cannot go on a {found:?} track.")
            }
            Self::Invalid(message) => f.write_str(message),
            Self::UnsupportedSchema(version) => write!(
                f,
                "This project uses format {version}; this build reads up to {SCHEMA_VERSION}."
            ),
            Self::Json(message) => write!(f, "The project file is not valid: {message}"),
        }
    }
}

impl std::error::Error for EditError {}

fn invalid<T>(message: &str) -> Result<T, EditError> {
    Err(EditError::Invalid(message.to_owned()))
}

/// What a clip carries, which decides the tracks it may sit on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Media {
    Video,
    Audio,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Video,
    /// Generated or imported narration.
    Narration,
    Music,
    /// The user's own recorded voice or sound.
    Recording,
}

impl TrackKind {
    pub fn media(self) -> Media {
        match self {
            Self::Video => Media::Video,
            Self::Narration | Self::Music | Self::Recording => Media::Audio,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Audio,
    /// A still picture, such as a screenshot. It can be shown for any length.
    Image,
    /// Moving picture with a known length. Schema 7 added it.
    Video,
}

impl AssetKind {
    pub fn media(self) -> Media {
        match self {
            Self::Audio => Media::Audio,
            Self::Image | Self::Video => Media::Video,
        }
    }
}

/// A file in the project's media library. Files are copied in and never changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub id: Uuid,
    pub name: String,
    pub kind: AssetKind,
    /// Path inside the project's media folder.
    pub file: String,
    /// Length of the source. Images have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_us: Option<Micros>,
    /// A video's own sound, extracted to an audio asset at import. Schema 8 added it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<Uuid>,
}

impl Asset {
    fn validate(&self) -> Result<(), EditError> {
        if self.name.trim().is_empty() || self.name.chars().count() > 200 {
            return invalid("Media needs a name of up to 200 characters.");
        }
        let path = std::path::Path::new(&self.file);
        let inside = !self.file.is_empty()
            && path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
        if !inside {
            return invalid("Media files must stay inside the project's media folder.");
        }
        if self.duration_us.is_some_and(|d| d < MIN_CLIP_US) {
            return invalid("Media must last at least 10 ms.");
        }
        if self.kind == AssetKind::Video && self.duration_us.is_none() {
            return invalid("A video needs its length.");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Uuid,
    pub asset_id: Uuid,
    /// Where the clip starts on the timeline.
    pub start_us: Micros,
    /// Where in the source asset playback begins.
    pub source_in_us: Micros,
    pub duration_us: Micros,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub fade_in_us: Micros,
    #[serde(default)]
    pub fade_out_us: Micros,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automation: Vec<GainPoint>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub curves: std::collections::BTreeMap<Parameter, Vec<GainPoint>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    inactive_tone_curves: std::collections::BTreeMap<Parameter, Vec<GainPoint>>,
    /// Curves kept but not played; the track's own setting is heard. Schema 28.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub bypassed: std::collections::BTreeSet<Parameter>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    inactive_tone_bypassed: std::collections::BTreeSet<Parameter>,
    /// How a narration clip is performed. Only narration clips carry one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performance: Option<Performance>,
    /// What the project added when this take was spoken. Schema 32.
    #[serde(default, skip_serializing_if = "Direction::is_empty")]
    pub direction: Direction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<Uuid>,
    /// Clips sharing a link move, split, trim and delete together. Schema 6 added it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Uuid>,
    /// A name people give the clip; without one the clip shows its media's name. Schema 12.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// A colour people give the clip; without one it keeps its track's colour. Schema 12.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ClipColor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub camera: Vec<camera::Move>,
    /// How fast the source plays, 0.25 to 4; 1 is normal. Schema 15.
    #[serde(
        default = "picture::normal_speed",
        skip_serializing_if = "picture::is_normal_speed"
    )]
    pub speed: f64,
    /// Where a picture clip sits on the canvas, its size and crop. Schema 15.
    #[serde(default, skip_serializing_if = "Picture::is_default")]
    pub picture: Picture,
    /// Areas of the picture hidden behind opaque boxes. Schema 18.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<redact::Mask>,
    /// A focus target no longer fitted when the cut was reframed; cleared once the clip's
    /// placement or camera is adjusted. Schema 21.
    #[serde(default, skip_serializing_if = "reframe::is_false")]
    pub check_framing: bool,
    /// The crossfade into this clip from the one before it. Schema 27.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<join::Join>,
}

/// The colours a clip can be marked with, chosen to stay readable with white text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipColor {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
}

impl ClipColor {
    pub const ALL: [Self; 8] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Purple,
        Self::Pink,
    ];
}

/// The longest clip label, in characters.
pub const MAX_LABEL_CHARS: usize = 60;

impl Clip {
    pub fn split_blocker(&self, at: Micros) -> Option<&'static str> {
        if at < self.start_us || at > self.end_us() {
            Some("Move the playhead inside the selected clip.")
        } else if at - self.start_us < MIN_CLIP_US || self.end_us() - at < MIN_CLIP_US {
            Some("Split at least 10 ms inside the clip.")
        } else {
            None
        }
    }

    pub fn new(
        asset_id: Uuid,
        start_us: Micros,
        source_in_us: Micros,
        duration_us: Micros,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            asset_id,
            start_us,
            source_in_us,
            duration_us,
            gain_db: 0.0,
            automation: Vec::new(),
            curves: std::collections::BTreeMap::new(),
            inactive_tone_curves: std::collections::BTreeMap::new(),
            bypassed: std::collections::BTreeSet::new(),
            inactive_tone_bypassed: std::collections::BTreeSet::new(),
            fade_in_us: 0,
            fade_out_us: 0,
            performance: None,
            direction: Direction::default(),
            voice_id: None,
            speaker_id: None,
            turn_id: None,
            link: None,
            label: None,
            color: None,
            camera: Vec::new(),
            speed: 1.,
            picture: Picture::default(),
            masks: Vec::new(),
            check_framing: false,
            join: None,
        }
    }

    fn check_fades(&self, fade_in: Micros, fade_out: Micros) -> Result<(), EditError> {
        if fade_in.saturating_add(fade_out) > self.duration_us {
            return invalid("Fades cannot be longer than the clip.");
        }
        Ok(())
    }

    pub fn end_us(&self) -> Micros {
        self.start_us + self.duration_us
    }

    fn validate(&self) -> Result<(), EditError> {
        let end = self.start_us.checked_add(self.duration_us);
        if self.duration_us < MIN_CLIP_US || end.is_none_or(|end| end > MAX_PROJECT_US) {
            return invalid("A clip must last at least 10 ms and end within four hours.");
        }
        picture::check_speed(self.speed)?;
        self.picture.validate()?;
        if self.source_in_us.checked_add(self.source_len()).is_none() {
            return invalid("The clip extends beyond the supported source range.");
        }
        camera::validate(&self.camera)?;
        redact::validate(&self.masks)?;
        if let Some(label) = &self.label
            && (label.trim().is_empty() || label.chars().count() > MAX_LABEL_CHARS)
        {
            return invalid("A clip label needs 1 to 60 characters.");
        }
        command::check_gain(self.gain_db)?;
        envelope::validate_points(&self.automation)?;
        if self
            .inactive_tone_curves
            .keys()
            .any(|key| !Parameter::TONE.contains(key))
        {
            return invalid("Only tone automation can be stored with a different mix.");
        }
        for (parameter, points) in self.curves.iter().chain(&self.inactive_tone_curves) {
            if *parameter == Parameter::Volume || points.is_empty() {
                return invalid("Invalid automation curve.");
            }
            envelope::validate_points(points)?;
        }
        self.check_fades(self.fade_in_us, self.fade_out_us)?;
        self.performance
            .as_ref()
            .map_or(Ok(()), Performance::validate)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: Uuid,
    pub name: String,
    pub kind: TrackKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_id: Option<Uuid>,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub gain_db: f32,
    /// The track's sound, as a few simple knobs.
    #[serde(default)]
    pub tone: Tone,
    #[serde(default)]
    pub preset_tone: Tone,
    #[serde(default)]
    pub de_ess: f32,
    /// Voice tracks only: noise and breaths taken out of the recordings, first of all (schema 31).
    #[serde(default, skip_serializing_if = "cleanup::VoiceCleanup::is_default")]
    pub voice_cleanup: cleanup::VoiceCleanup,
    /// An advanced preset and stage order with independent tone adjustments (schema 14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<Effects>,
    /// Music only: how far the track dips while dialogue is audible, in dB (schema 16).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duck_db: Option<f32>,
    /// Sorted by start, never overlapping.
    #[serde(default)]
    pub clips: Vec<Clip>,
}

/// Ducking depths music may take, in dB.
pub const DUCK_RANGE_DB: std::ops::RangeInclusive<f32> = -30.0..=-3.0;

impl Track {
    fn check_de_ess(&self, amount: f32) -> Result<(), EditError> {
        if !(0.0..=1.0).contains(&amount)
            || (amount != 0.0 && !matches!(self.kind, TrackKind::Narration | TrackKind::Recording))
        {
            return invalid("De-essing requires a voice track and an amount from 0 to 1.");
        }
        Ok(())
    }

    /// Audible dialogue: narration and recordings that are not muted. Only these duck music.
    pub fn keys_ducking(&self) -> bool {
        matches!(self.kind, TrackKind::Narration | TrackKind::Recording) && !self.muted
    }

    pub fn new(kind: TrackKind, name: &str) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            kind,
            speaker_id: None,
            muted: false,
            gain_db: 0.0,
            de_ess: 0.0,
            voice_cleanup: cleanup::VoiceCleanup::default(),
            tone: match kind {
                TrackKind::Narration | TrackKind::Recording => Tone::VOICE,
                TrackKind::Video | TrackKind::Music => Tone::default(),
            },
            preset_tone: Tone::default(),
            effects: None,
            duck_db: None,
            clips: Vec::new(),
        }
    }

    pub fn end_us(&self) -> Micros {
        self.clips.last().map_or(0, Clip::end_us)
    }

    fn clip_index(&self, clip: Uuid) -> Result<usize, EditError> {
        self.clips
            .iter()
            .position(|c| c.id == clip)
            .ok_or(EditError::ClipNotFound(clip))
    }

    /// Inserts in start order, refusing any overlap.
    fn place(&mut self, clip: Clip) -> Result<(), EditError> {
        clip.validate()?;
        clip.check_join(self.kind.media())?;
        if self.kind != TrackKind::Video && !clip.camera.is_empty() {
            return invalid("Camera moves require a picture track.");
        }
        if self.speaker_id.is_some()
            && clip.speaker_id.is_some()
            && clip.speaker_id != self.speaker_id
        {
            return invalid("This lane belongs to a different speaker.");
        }
        if (clip.performance.is_some() || clip.speaker_id.is_some())
            && self.kind != TrackKind::Narration
        {
            return invalid("Only narration clips have a performance.");
        }
        if self.clips.len() >= MAX_CLIPS_PER_TRACK {
            return invalid("A track holds up to 2,000 clips.");
        }
        let index = self.clips.partition_point(|c| c.start_us < clip.start_us);
        let hits_previous = index > 0 && self.clips[index - 1].end_us() > clip.start_us;
        let hits_next = self
            .clips
            .get(index)
            .is_some_and(|next| clip.end_us() > next.start_us);
        if hits_previous || hits_next {
            return Err(EditError::Overlap { track: self.id });
        }
        self.clips.insert(index, clip);
        Ok(())
    }

    fn validate(&self) -> Result<(), EditError> {
        if self.name.trim().is_empty() || self.name.chars().count() > 100 {
            return invalid("A track needs a name of up to 100 characters.");
        }
        command::check_gain(self.gain_db)?;
        self.tone.validate()?;
        self.preset_tone.validate()?;
        self.check_de_ess(self.de_ess)?;
        self.check_cleanup(&self.voice_cleanup)?;
        if let Some(effects) = &self.effects {
            if self.kind.media() != Media::Audio {
                return invalid("Effects are only available on sound tracks.");
            }
            effects.validate()?;
        }
        if self.kind != TrackKind::Narration && self.clips.iter().any(|c| c.performance.is_some()) {
            return invalid("Only narration clips have a performance.");
        }
        if self.clips.len() > MAX_CLIPS_PER_TRACK {
            return invalid("A track holds up to 2,000 clips.");
        }
        for clip in &self.clips {
            clip.validate()?;
            clip.check_join(self.kind.media())?;
            if self.kind != TrackKind::Video && !clip.camera.is_empty() {
                return invalid("Camera moves require a picture track.");
            }
        }
        if self
            .clips
            .windows(2)
            .any(|pair| pair[0].end_us() > pair[1].start_us)
        {
            return Err(EditError::Overlap { track: self.id });
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub schema_version: u32,
    pub id: Uuid,
    pub title: String,
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub cast: Vec<Speaker>,
    #[serde(default)]
    pub turns: Vec<Turn>,
    /// The media library. Older files have none.
    #[serde(default)]
    pub assets: Vec<Asset>,
    /// Named story ranges in start order. Files before schema 5 have none.
    #[serde(default)]
    pub scenes: Vec<Scene>,
    /// Word timings by audio asset. Schema 9 added them.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub alignments: std::collections::BTreeMap<Uuid, align::Alignment>,
    /// Caption wording people corrected, by the words each covers. Schema 10 added them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub caption_corrections: Vec<captions::Correction>,
    /// Burned-in caption look. Schema 11 added it.
    #[serde(default, skip_serializing_if = "captions::Style::is_default")]
    pub caption_style: captions::Style,
    /// Caption font, canvas colour and camera easing. Schema 20 added it.
    #[serde(default, skip_serializing_if = "brand::Brand::is_default")]
    pub brand: brand::Brand,
    /// The shape the cut is made for. Schema 21; older cuts are landscape.
    #[serde(default, skip_serializing_if = "reframe::Aspect::is_landscape")]
    pub aspect: reframe::Aspect,
    /// The language of a dubbed cut, such as "es" or "pt-BR". Schema 23.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dub: Option<String>,
    /// How names and terms are said, wherever they are written. Schema 32.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pronunciations: Vec<Pronunciation>,
    /// How lines are delivered unless they or their speaker say otherwise. Schema 32.
    #[serde(default, skip_serializing_if = "Delivery::is_plain")]
    pub delivery: Delivery,
}

impl Project {
    /// A new project with one video, one narration and one music track.
    pub fn new(title: &str) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            id: Uuid::new_v4(),
            title: title.to_owned(),
            cast: Vec::new(),
            turns: Vec::new(),
            tracks: vec![
                Track::new(TrackKind::Video, "Video"),
                Track::new(TrackKind::Narration, "Narration"),
                Track::new(TrackKind::Music, "Music"),
                Track::new(TrackKind::Recording, "My Voice"),
            ],
            assets: Vec::new(),
            scenes: Vec::new(),
            alignments: std::collections::BTreeMap::new(),
            caption_corrections: Vec::new(),
            caption_style: captions::Style::default(),
            brand: brand::Brand::default(),
            aspect: reframe::Aspect::Landscape,
            dub: None,
            pronunciations: Vec::new(),
            delivery: Delivery::default(),
        }
    }

    pub fn duration_us(&self) -> Micros {
        self.tracks.iter().map(Track::end_us).max().unwrap_or(0)
    }

    pub fn track(&self, id: Uuid) -> Result<&Track, EditError> {
        self.tracks
            .iter()
            .find(|t| t.id == id)
            .ok_or(EditError::TrackNotFound(id))
    }

    fn track_mut(&mut self, id: Uuid) -> Result<&mut Track, EditError> {
        self.tracks
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or(EditError::TrackNotFound(id))
    }

    pub fn asset(&self, id: Uuid) -> Option<&Asset> {
        self.assets.iter().find(|a| a.id == id)
    }

    pub fn add_asset(&mut self, asset: Asset) -> Result<(), EditError> {
        asset.validate()?;
        if self.assets.len() >= MAX_ASSETS {
            return invalid("A project holds up to 10,000 media files.");
        }
        if self.asset(asset.id).is_some() {
            return invalid("That media is already in the project.");
        }
        self.assets.push(asset);
        Ok(())
    }

    pub fn add_track(&mut self, kind: TrackKind, name: &str) -> Result<Uuid, EditError> {
        if self.tracks.len() >= MAX_TRACKS {
            return invalid("A project holds up to 64 tracks.");
        }
        let track = Track::new(kind, name);
        track.validate()?;
        let id = track.id;
        self.tracks.push(track);
        Ok(id)
    }

    pub fn insert_clip(
        &mut self,
        track: Uuid,
        media: Media,
        clip: Clip,
    ) -> Result<Uuid, EditError> {
        if let Some(id) = clip.speaker_id
            && !self.cast.iter().any(|role| role.id == id)
        {
            return invalid("Choose a project speaker.");
        }
        let track = self.track_mut(track)?;
        if track.kind.media() != media {
            return Err(EditError::WrongTrackKind {
                expected: media,
                found: track.kind,
            });
        }
        let id = clip.id;
        track.place(clip)?;
        Ok(id)
    }

    pub fn remove_clip(&mut self, track: Uuid, clip: Uuid) -> Result<Clip, EditError> {
        let track = self.track_mut(track)?;
        let index = track.clip_index(clip)?;
        Ok(track.clips.remove(index))
    }

    /// Cuts a clip in two at a timeline position strictly inside it. Returns the new right half's id.
    pub fn split_clip(
        &mut self,
        track: Uuid,
        clip: Uuid,
        at_us: Micros,
    ) -> Result<Uuid, EditError> {
        let track = self.track_mut(track)?;
        let index = track.clip_index(clip)?;
        let left = &track.clips[index];
        if let Some(reason) = left.split_blocker(at_us) {
            return invalid(reason);
        }
        let left_duration = at_us - left.start_us;
        let mut right = left.clone();
        right.id = Uuid::new_v4();
        right.turn_id = None;
        right.start_us = at_us;
        right.source_in_us = left.source_in_us + left.scaled(left_duration);
        right.duration_us = left.duration_us - left_duration;
        right.fade_in_us = 0;
        right.fade_out_us = left.fade_out_us.min(right.duration_us);

        let left = &mut track.clips[index];
        left.duration_us = left_duration;
        left.fade_in_us = left.fade_in_us.min(left_duration);
        left.fade_out_us = 0;
        let id = right.id;
        track.clips.insert(index + 1, right);
        Ok(id)
    }

    /// Moves a clip's edges on the timeline, keeping its content anchored to the timeline:
    /// moving the start later skips into the source.
    pub fn trim_clip(
        &mut self,
        track: Uuid,
        clip: Uuid,
        start_us: Micros,
        end_us: Micros,
    ) -> Result<(), EditError> {
        let lane = self.track(track)?;
        let asset_id = lane.clips[lane.clip_index(clip)?].asset_id;
        let length = self.asset(asset_id).and_then(|asset| asset.duration_us);
        let track = self.track_mut(track)?;
        let index = track.clip_index(clip)?;
        let mut trimmed = track.clips[index].clone();
        let offset = trimmed.scaled(start_us.abs_diff(trimmed.start_us));
        let source_in = if start_us >= trimmed.start_us {
            trimmed.source_in_us.checked_add(offset)
        } else {
            trimmed.source_in_us.checked_sub(offset)
        };
        let Some(source_in) = source_in else {
            return invalid("A clip cannot start before its source does.");
        };
        if end_us <= start_us {
            return invalid("A clip must end after it starts.");
        }
        trimmed.source_in_us = source_in;
        trimmed.start_us = start_us;
        trimmed.duration_us = end_us - start_us;
        if length.is_some_and(|length| source_in.saturating_add(trimmed.source_len()) > length) {
            return invalid("A clip cannot run past the end of its source.");
        }
        trimmed.fade_in_us = trimmed.fade_in_us.min(trimmed.duration_us);
        trimmed.fade_out_us = trimmed
            .fade_out_us
            .min(trimmed.duration_us - trimmed.fade_in_us);
        let original = track.clips.remove(index);
        track
            .place(trimmed)
            .inspect_err(|_| track.clips.insert(index, original))
    }

    /// Moves a clip to a new start, on the same track or another track of the same media.
    pub fn move_clip(
        &mut self,
        from: Uuid,
        clip: Uuid,
        to: Uuid,
        start_us: Micros,
    ) -> Result<(), EditError> {
        let media = self.track(from)?.kind.media();
        let to_kind = self.track(to)?.kind;
        if to_kind.media() != media {
            return Err(EditError::WrongTrackKind {
                expected: media,
                found: to_kind,
            });
        }
        let source = self.track_mut(from)?;
        let index = source.clip_index(clip)?;
        let original = source.clips.remove(index);
        let mut moved = original.clone();
        moved.start_us = start_us;
        let placed = self.track_mut(to)?.place(moved);
        if placed.is_err() {
            self.track_mut(from)?.clips.insert(index, original);
        }
        placed
    }

    pub fn validate(&self) -> Result<(), EditError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(EditError::UnsupportedSchema(self.schema_version));
        }
        if self.title.trim().is_empty() || self.title.chars().count() > 200 {
            return invalid("A project needs a title of up to 200 characters.");
        }
        if self.tracks.len() > MAX_TRACKS {
            return invalid("A project holds up to 64 tracks.");
        }
        self.validate_cast()?;
        self.validate_direction()?;
        self.validate_scenes()?;
        self.validate_alignments()?;
        self.validate_captions()?;
        let mut ids = std::collections::HashSet::new();
        if self.assets.len() > MAX_ASSETS {
            return invalid("A project holds up to 10,000 media files.");
        }
        for asset in &self.assets {
            asset.validate()?;
            if !ids.insert(asset.id) {
                return invalid("Media ids must be unique.");
            }
            let sound_ok = asset.sound.is_none_or(|sound| {
                asset.kind == AssetKind::Video
                    && self
                        .asset(sound)
                        .is_some_and(|s| s.kind == AssetKind::Audio)
            });
            if !sound_ok {
                return invalid(
                    "Only a video can have sound, and it must be audio in the library.",
                );
            }
        }
        for track in &self.tracks {
            track.validate()?;
            let unique = ids.insert(track.id) && track.clips.iter().all(|c| ids.insert(c.id));
            if !unique {
                return invalid("Track and clip ids must be unique.");
            }
        }
        if !self.scenes.iter().all(|scene| ids.insert(scene.id)) {
            return invalid("Scene ids must be unique.");
        }
        Ok(())
    }

    pub fn replace_voice(&mut self, previous: &str, replacement: &str) -> Result<(), EditError> {
        if replacement.trim().is_empty() {
            return invalid("Choose a replacement voice.");
        }
        for role in &mut self.cast {
            if role.voice_id.as_deref() == Some(previous) {
                role.voice_id = Some(replacement.to_owned());
            }
        }
        for clip in self.tracks.iter_mut().flat_map(|track| &mut track.clips) {
            if clip.voice_id.as_deref() == Some(previous) {
                clip.voice_id = Some(replacement.to_owned());
            }
        }
        Ok(())
    }

    /// Reads a project file. Newer formats are refused before decoding so they are never rewritten.
    pub fn from_json(bytes: &[u8]) -> Result<Self, EditError> {
        #[derive(Deserialize)]
        struct Header {
            schema_version: u32,
        }
        let header: Header =
            serde_json::from_slice(bytes).map_err(|e| EditError::Json(e.to_string()))?;
        if !(1..=SCHEMA_VERSION).contains(&header.schema_version) {
            return Err(EditError::UnsupportedSchema(header.schema_version));
        }
        let mut project: Self =
            serde_json::from_slice(bytes).map_err(|e| EditError::Json(e.to_string()))?;
        if header.schema_version < 3 {
            project.migrate_cast();
        }
        if header.schema_version < 4 {
            project.migrate_lanes();
        }
        // Schema 5 added scenes, 6 clip links, 7 video assets, 8 their sound, 9 word timings,
        // 10 caption corrections, 11 the caption style, 12 clip labels and colours, 13 camera
        // moves, 14 track effect presets, 15 clip speed and picture placement, 16 music ducking,
        // 17 dimming around a camera focus, 18 scene transitions, 19 hidden areas, 20 brand
        // styles, 21 output shapes, 22 script links, 27 crossfades, 28 bypassed curves, 29 device settings,
        // 30 reverb and delay, 31 noise and breath reduction and 32 pronunciations and deliveries;
        // older projects have none of them.
        if header.schema_version == 25 {
            for track in &mut project.tracks {
                if track.effects.is_some() {
                    for clip in &mut track.clips {
                        clip.swap_tone_curves();
                    }
                }
            }
        }
        project.schema_version = SCHEMA_VERSION;
        project.validate()?;
        Ok(project)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, EditError> {
        self.validate()?;
        serde_json::to_vec_pretty(self).map_err(|e| EditError::Json(e.to_string()))
    }
}

#[cfg(test)]
mod tests;
