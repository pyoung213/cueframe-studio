use crate::{
    Clip, ClipAt, EditError, GAIN_DB_RANGE, Media, Micros, Performance, Project, Speaker, Tone,
    TrackKind, invalid,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Only Studio can create media. The command can replay in a draft but never arrive via JSON.
    #[serde(skip_deserializing)]
    RenderSentence {
        selection: Box<crate::retake::Sentence>,
        asset: Box<crate::Asset>,
        script: Performance,
        direction: crate::Direction,
        voice: String,
        timing: crate::TurnTiming,
    },
    EditTurn {
        turn: Uuid,
        speaker_id: Uuid,
        performance: Performance,
    },
    SetTurnGap {
        turn: Uuid,
        gap_us: i64,
    },
    /// Replaces the project's pronunciation list. Takes already made keep their sound.
    SetPronunciations {
        pronunciations: Vec<crate::Pronunciation>,
    },
    /// Sets how lines are delivered unless they or their speaker say otherwise.
    SetDelivery {
        delivery: crate::Delivery,
    },
    ReorderTurn {
        turn: Uuid,
        index: usize,
    },
    SetCamera {
        track: Uuid,
        clip: Uuid,
        moves: Vec<crate::camera::Move>,
    },
    /// Replaces the areas hidden on a picture clip; an empty list shows everything.
    SetMasks {
        track: Uuid,
        clip: Uuid,
        masks: Vec<crate::redact::Mask>,
    },
    /// Hides `area` (fractions of the picture) on a picture clip from `start_us` to `end_us` on
    /// the timeline.
    Redact {
        track: Uuid,
        clip: Uuid,
        area: crate::camera::Focus,
        start_us: Micros,
        end_us: Micros,
    },
    /// Adds one smooth move to `focus` on a picture clip from `start_us` to `end_us` on the
    /// timeline: it eases in, holds and is back to full frame at `end_us`.
    CameraFocus {
        track: Uuid,
        clip: Uuid,
        focus: crate::camera::Focus,
        zoom: f64,
        #[serde(default)]
        dim: f64,
        start_us: Micros,
        end_us: Micros,
    },
    ClipGain {
        track: Uuid,
        clip: Uuid,
        gain_db: f32,
    },
    /// Makes the cut for another output shape: full-frame pictures fill it around their focus
    /// targets and camera moves follow. `sources` gives picture sizes in pixels by asset; Studio
    /// fills in any it knows, and a missing one is taken to be the shape of the old canvas.
    /// Makes this cut a dubbed version in `language` ("es", "pt-BR"): each script line keeps its
    /// original words, and takes stay until a translated take replaces them.
    Dub {
        language: String,
    },
    Reframe {
        aspect: crate::reframe::Aspect,
        #[serde(default)]
        sources: std::collections::BTreeMap<Uuid, [u32; 2]>,
    },
    /// Names and colours one clip; `None` clears either. Split halves and copies keep them.
    ClipLabel {
        track: Uuid,
        clip: Uuid,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        color: Option<crate::ClipColor>,
    },
    DeEss {
        track: Uuid,
        amount: f32,
    },
    /// Takes room noise and breaths out of a voice track's recordings.
    VoiceCleanup {
        track: Uuid,
        cleanup: crate::cleanup::VoiceCleanup,
    },
    Automation {
        #[serde(default)]
        parameter: crate::Parameter,
        track: Uuid,
        clip: Uuid,
        points: Vec<crate::GainPoint>,
    },
    Fades {
        track: Uuid,
        clip: Uuid,
        fade_in_us: Micros,
        fade_out_us: Micros,
    },
    TrackGain {
        track: Uuid,
        gain_db: f32,
    },
    Mute {
        track: Uuid,
        muted: bool,
    },
    Tone {
        track: Uuid,
        tone: Tone,
    },
    /// Plays a clip, and every clip linked to it, at `speed` (0.25–4).
    ClipSpeed {
        track: Uuid,
        clip: Uuid,
        speed: f64,
    },
    /// Places, scales and crops a picture clip on the canvas.
    ClipPicture {
        track: Uuid,
        clip: Uuid,
        picture: crate::Picture,
    },
    /// Picks a sound track's advanced preset and stage order; `None` returns to the tone knobs.
    TrackEffects {
        track: Uuid,
        #[serde(default)]
        effects: Option<crate::Effects>,
    },
    /// Fits a scene's footage to its narration (see [`crate::Project::plan_fit`]).
    FitScene {
        scene: Uuid,
    },
    /// Gives the project a saved style's look: captions, font, canvas colour, camera easing.
    ApplyBrand {
        style: crate::brand::BrandStyle,
    },
    /// Gives a sound track a saved chain's rack and voice knobs.
    ApplyChain {
        track: Uuid,
        chain: Box<crate::chains::SavedChain>,
    },
    /// Dips a music track under audible dialogue by `duck_db`; `None` turns it off.
    Ducking {
        track: Uuid,
        #[serde(default)]
        duck_db: Option<f32>,
    },
    ReplaceClip {
        track: Uuid,
        clip: Uuid,
        replacement: Box<Clip>,
    },
    AddTrack {
        kind: TrackKind,
        name: String,
        /// The new track's ID, so later steps of a batch can address it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Uuid>,
    },
    RenameTrack {
        track: Uuid,
        name: String,
    },
    ReorderTrack {
        track: Uuid,
        index: usize,
    },
    SetSpeaker {
        speaker: Speaker,
    },
    /// Places a rendered take of a script line: `asset` joins the library and the take goes on
    /// its speaker's lane, replacing the line's earlier take. A first take starts at `start_us`,
    /// or right after the latest earlier line's take.
    RenderTurn {
        turn: Uuid,
        asset: crate::Asset,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_us: Option<Micros>,
        #[serde(default)]
        timing: crate::TurnTiming,
    },
    AddTurn {
        speaker_id: Uuid,
        performance: Performance,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Uuid>,
    },
    Split {
        track: Uuid,
        clip: Uuid,
        at_us: Micros,
        /// The right half's ID, so later steps of a batch can address it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        right: Option<Uuid>,
    },
    Trim {
        track: Uuid,
        clip: Uuid,
        start_us: Micros,
        end_us: Micros,
    },
    Move {
        track: Uuid,
        clip: Uuid,
        to: Uuid,
        start_us: Micros,
    },
    Delete {
        track: Uuid,
        clip: Uuid,
    },
    /// Stops or resumes playing a clip's curve for one control, without deleting it.
    AutomationBypass {
        track: Uuid,
        clip: Uuid,
        parameter: crate::Parameter,
        bypassed: bool,
    },
    /// Crosses into a sound clip from the one it touches; `None` cuts straight again.
    Crossfade {
        track: Uuid,
        clip: Uuid,
        #[serde(default)]
        crossfade: Option<crate::join::Crossfade>,
    },
    /// Moves a sound clip partly over one neighbour and crosses them over the overlap.
    MoveOver {
        track: Uuid,
        clip: Uuid,
        to: Uuid,
        start_us: Micros,
        #[serde(default)]
        shape: crate::join::Shape,
    },
    /// Moves clips, and what is linked to them, by one amount of time, each to a lane of its
    /// kind. All of them land or none do.
    MoveClips {
        clips: Vec<crate::ClipMove>,
        by_us: i64,
    },
    /// The same, leaving the originals: copies get new IDs and links of their own.
    DuplicateClips {
        clips: Vec<crate::ClipMove>,
        by_us: i64,
        /// The copies' IDs, in the order they are returned.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        ids: Vec<Uuid>,
    },
    /// Deletes clips and what is linked to them.
    DeleteClips {
        clips: Vec<ClipAt>,
    },
    AddScene {
        name: String,
        start_us: Micros,
        end_us: Micros,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Uuid>,
    },
    /// How a scene is entered; `None` is a plain cut.
    SceneTransition {
        scene: Uuid,
        #[serde(default)]
        transition: Option<crate::transition::Transition>,
    },
    RenameScene {
        scene: Uuid,
        name: String,
    },
    ResizeScene {
        scene: Uuid,
        start_us: Micros,
        end_us: Micros,
    },
    SplitScene {
        scene: Uuid,
        at_us: Micros,
        /// The later half's ID, so later steps of a batch can address it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        right: Option<Uuid>,
    },
    /// Removes the scene marker only; clips and media stay where they are.
    RemoveScene {
        scene: Uuid,
    },
    /// Links clips so they move, split, trim and delete together. Returns the link ID.
    Link {
        clips: Vec<ClipAt>,
    },
    /// Unlinks a clip and everything linked to it.
    Unlink {
        track: Uuid,
        clip: Uuid,
    },
    /// Moves a scene and its clips on every lane to a position in scene order.
    MoveScene {
        scene: Uuid,
        index: usize,
    },
    /// Copies a scene and its clips right after it. Returns the copy's ID.
    DuplicateScene {
        scene: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Uuid>,
    },
    /// Removes a time range from the named lanes, or every lane, and closes the gap.
    RippleDelete {
        start_us: Micros,
        end_us: Micros,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracks: Option<Vec<Uuid>>,
    },
    /// Sets, or with no text clears, the wording of the caption covering `key`'s words.
    CaptionText {
        key: crate::captions::CueKey,
        #[serde(default)]
        text: Option<String>,
    },
    /// Sets how captions look and whether they are burned into the picture.
    CaptionStyle {
        style: crate::captions::Style,
    },
    /// Removes a time range from every lane and leaves the gap; nothing else moves.
    LiftRange {
        start_us: Micros,
        end_us: Micros,
    },
    /// Moves a time range on every lane to `to_us` (a time outside it, before the move), closing
    /// the hole it leaves. Scene edges inside the range travel with it.
    MoveRange {
        start_us: Micros,
        end_us: Micros,
        to_us: Micros,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    pub created: Vec<Uuid>,
}

impl Command {
    /// The same command naming what it created, so replaying it elsewhere creates the same IDs
    /// and later commands that refer to them still apply.
    #[must_use]
    pub fn pinned(mut self, result: &CommandResult) -> Self {
        if let Self::DuplicateClips { ids, .. } = &mut self
            && ids.is_empty()
        {
            ids.clone_from(&result.created);
        }
        if let Some(&made) = result.created.first() {
            match &mut self {
                Self::Split { right, .. } | Self::SplitScene { right, .. } => {
                    right.get_or_insert(made);
                }
                Self::AddScene { id, .. }
                | Self::DuplicateScene { id, .. }
                | Self::AddTrack { id, .. } => {
                    id.get_or_insert(made);
                }
                _ => {}
            }
        }
        self
    }
}

/// A batch that stopped: the zero-based step that failed and why. Nothing was applied.
#[derive(Clone, Debug, PartialEq)]
pub struct BatchError {
    pub index: usize,
    pub error: EditError,
}

impl std::fmt::Display for BatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Step {} failed: {}", self.index + 1, self.error)
    }
}

impl std::error::Error for BatchError {}

impl Project {
    fn audio_clip_mut(&mut self, track: Uuid, clip: Uuid) -> Result<&mut Clip, EditError> {
        let lane = self.track_mut(track)?;
        if lane.kind.media() != Media::Audio {
            return invalid("Choose an audio clip.");
        }
        let index = lane.clip_index(clip)?;
        Ok(&mut lane.clips[index])
    }

    fn replace_clip(
        &mut self,
        track: Uuid,
        clip: Uuid,
        mut replacement: Clip,
    ) -> Result<(), EditError> {
        let asset = self
            .asset(replacement.asset_id)
            .ok_or_else(|| EditError::Invalid("Replacement media is missing.".into()))?;
        let lane = self.track(track)?;
        if asset.kind.media() != lane.kind.media() {
            return Err(EditError::WrongTrackKind {
                expected: asset.kind.media(),
                found: lane.kind,
            });
        }
        let end = replacement
            .source_in_us
            .checked_add(replacement.source_len())
            .ok_or_else(|| EditError::Invalid("The replacement source range overflows.".into()))?;
        if asset.duration_us.is_some_and(|length| end > length) {
            return invalid("The replacement extends beyond its source.");
        }
        let original = &lane.clips[lane.clip_index(clip)?];
        if original.performance.is_some() {
            self.place_narration(replacement, Some((track, clip)))?;
        } else {
            replacement.id = original.id;
            replacement.start_us = original.start_us;
            replacement.speaker_id = original.speaker_id;
            let lane = self.track_mut(track)?;
            let index = lane.clip_index(clip)?;
            let saved = lane.clips.remove(index);
            lane.place(replacement)
                .inspect_err(|_| lane.clips.insert(index, saved))?;
        }
        Ok(())
    }

    fn rename_track(&mut self, track: Uuid, name: String) -> Result<(), EditError> {
        let target = self.track_mut(track)?;
        let original = std::mem::replace(&mut target.name, name);
        target.validate().inspect_err(|_| target.name = original)
    }

    fn reorder_track(&mut self, track: Uuid, index: usize) -> Result<(), EditError> {
        if index >= self.tracks.len() {
            return invalid("Choose a position in the track list.");
        }
        let from = self
            .tracks
            .iter()
            .position(|lane| lane.id == track)
            .ok_or(EditError::TrackNotFound(track))?;
        let lane = self.tracks.remove(from);
        self.tracks.insert(index, lane);
        Ok(())
    }

    /// Applies commands in order as one change. Later steps may address IDs that earlier steps
    /// created, including IDs the caller chose. Any failure leaves the project untouched.
    pub fn apply_batch(
        &mut self,
        commands: impl IntoIterator<Item = Command>,
    ) -> Result<Vec<CommandResult>, BatchError> {
        let mut draft = self.clone();
        let mut results = Vec::new();
        for (index, command) in commands.into_iter().enumerate() {
            let result = draft
                .apply(command)
                .map_err(|error| BatchError { index, error })?;
            results.push(result);
        }
        *self = draft;
        Ok(results)
    }

    fn uses_id(&self, id: Uuid) -> bool {
        self.id == id
            || self.assets.iter().any(|a| a.id == id)
            || self.cast.iter().any(|r| r.id == id)
            || self.turns.iter().any(|t| t.id == id)
            || self.scenes.iter().any(|s| s.id == id)
            || self
                .tracks
                .iter()
                .any(|t| t.id == id || t.clips.iter().any(|c| c.id == id))
    }

    /// Gives a just-created track, turn or clip the ID its caller chose, checked by `apply`.
    fn rename_created(&mut self, created: Uuid, chosen: Option<Uuid>) -> Uuid {
        let Some(id) = chosen else {
            return created;
        };
        let ids = self
            .tracks
            .iter_mut()
            .flat_map(|t| std::iter::once(&mut t.id).chain(t.clips.iter_mut().map(|c| &mut c.id)))
            .chain(self.turns.iter_mut().map(|t| &mut t.id))
            .chain(self.scenes.iter_mut().map(|s| &mut s.id));
        for slot in ids {
            if *slot == created {
                *slot = id;
            }
        }
        id
    }

    fn check_chosen_id(&self, command: &Command) -> Result<(), EditError> {
        if let Command::DuplicateClips { ids, .. } = command {
            let mut unique = ids.clone();
            unique.sort_unstable();
            unique.dedup();
            let taken = |id: &Uuid| id.is_nil() || self.uses_id(*id);
            if unique.len() != ids.len() || ids.iter().any(taken) {
                return invalid("Give each copy an unused ID of its own.");
            }
        }
        if let Command::Split {
            right: Some(id), ..
        }
        | Command::AddTrack { id: Some(id), .. }
        | Command::AddTurn { id: Some(id), .. }
        | Command::AddScene { id: Some(id), .. }
        | Command::DuplicateScene { id: Some(id), .. }
        | Command::SplitScene {
            right: Some(id), ..
        } = *command
            && (id.is_nil() || self.uses_id(id))
        {
            return invalid("That ID is already used in this project.");
        }
        Ok(())
    }

    /// Commands about how a clip looks: its label, speed, placement, camera and hidden areas.
    fn apply_picture(&mut self, command: Command) -> Result<(), EditError> {
        let (track, clip, picture) = match command {
            Command::ClipSpeed { track, clip, speed } => {
                return self.speed_linked(track, clip, speed);
            }
            Command::SetCamera { track, clip, moves } => {
                return self.set_camera(track, clip, moves);
            }
            command @ Command::CameraFocus { .. } => return self.camera_focus(command),
            Command::ClipLabel {
                track,
                clip,
                label,
                color,
            } => return self.label_clip(track, clip, label, color),
            command @ (Command::SetMasks { .. } | Command::Redact { .. }) => {
                return self.set_masks(command);
            }
            Command::ClipPicture {
                track,
                clip,
                picture,
            } => (track, clip, picture),
            _ => return invalid("Not a picture command."),
        };
        picture.validate()?;
        let lane = self.track_mut(track)?;
        if lane.kind != TrackKind::Video {
            return invalid("Only picture clips can be placed on the canvas.");
        }
        let index = lane.clip_index(clip)?;
        lane.clips[index].picture = picture;
        Ok(())
    }

    fn set_effects(
        &mut self,
        track: Uuid,
        effects: Option<crate::Effects>,
    ) -> Result<(), EditError> {
        let lane = self.track_mut(track)?;
        if lane.kind.media() != Media::Audio {
            return invalid("Effects are only available on sound tracks.");
        }
        if let Some(effects) = &effects {
            effects.validate()?;
        }
        if lane.effects.is_some() != effects.is_some() {
            for clip in &mut lane.clips {
                clip.swap_tone_curves();
            }
        }
        lane.effects = effects;
        Ok(())
    }

    /// Settings that change how the cut sounds and plays, not what is in it: track gain, mute,
    /// tone, effects, ducking and scene transitions.
    fn set_presentation(&mut self, command: Command) -> Result<(), EditError> {
        match command {
            Command::TrackGain { track, gain_db } => {
                check_gain(gain_db)?;
                self.track_mut(track)?.gain_db = gain_db;
                Ok(())
            }
            Command::Mute { track, muted } => {
                self.track_mut(track)?.muted = muted;
                Ok(())
            }
            Command::Tone { track, tone } => self.set_tone(track, tone),
            Command::TrackEffects { track, effects } => self.set_effects(track, effects),
            Command::Ducking { track, duck_db } => self.set_ducking(track, duck_db),
            Command::SceneTransition { scene, transition } => {
                self.set_transition(scene, transition)
            }
            Command::ApplyBrand { style } => self.apply_brand(&style),
            Command::VoiceCleanup { track, cleanup } => self.set_cleanup(track, cleanup),
            Command::ApplyChain { track, chain } => self.apply_chain(track, *chain),
            _ => unreachable!("only presentation settings reach here"),
        }
    }

    fn set_ducking(&mut self, track: Uuid, duck_db: Option<f32>) -> Result<(), EditError> {
        let lane = self.track_mut(track)?;
        if lane.kind != TrackKind::Music {
            return invalid("Only music tracks duck under dialogue.");
        }
        if duck_db.is_some_and(|db| !crate::DUCK_RANGE_DB.contains(&db)) {
            return invalid("Duck music by 3 to 30 dB.");
        }
        lane.duck_db = duck_db;
        Ok(())
    }

    pub fn apply(&mut self, command: Command) -> Result<CommandResult, EditError> {
        let before = self.clone();
        let result = self.run(command)?;
        self.settle_joins(&before);
        Ok(result)
    }

    #[allow(clippy::too_many_lines)] // One arm per command.
    fn run(&mut self, command: Command) -> Result<CommandResult, EditError> {
        self.check_chosen_id(&command)?;
        let mut result = CommandResult::default();
        match command {
            Command::ClipGain {
                track,
                clip,
                gain_db,
            } => {
                check_gain(gain_db)?;
                self.audio_clip_mut(track, clip)?.gain_db = gain_db;
            }
            command @ (Command::SetCamera { .. }
            | Command::CameraFocus { .. }
            | Command::SetMasks { .. }
            | Command::Redact { .. }
            | Command::ClipSpeed { .. }
            | Command::ClipPicture { .. }
            | Command::ClipLabel { .. }) => {
                self.apply_picture(command.clone())?;
                self.framing_adjusted(&command);
            }
            Command::Reframe { aspect, sources } => self.reframe(aspect, &sources)?,
            Command::Dub { language } => self.make_dub(&language)?,
            Command::DeEss { track, amount } => {
                let lane = self.track_mut(track)?;
                lane.check_de_ess(amount)?;
                lane.de_ess = amount;
            }
            Command::Automation {
                parameter,
                track,
                clip,
                points,
            } => {
                crate::envelope::validate_points(&points)?;
                if !points.is_empty() && !self.track(track)?.parameters().contains(&parameter) {
                    return invalid("This control is unavailable on the selected track.");
                }
                let target = self.audio_clip_mut(track, clip)?;
                // Drawing a curve, or deleting it, is meant to be heard.
                target.bypassed.remove(&parameter);
                if parameter == crate::Parameter::Volume {
                    target.automation = points;
                    target.fade_in_us = 0;
                    target.fade_out_us = 0;
                } else if points.is_empty() {
                    target.curves.remove(&parameter);
                } else {
                    target.curves.insert(parameter, points);
                }
            }
            Command::AutomationBypass {
                track,
                clip,
                parameter,
                bypassed,
            } => self
                .audio_clip_mut(track, clip)?
                .bypass(parameter, bypassed)?,
            Command::Fades {
                track,
                clip,
                fade_in_us,
                fade_out_us,
            } => {
                let target = self.audio_clip_mut(track, clip)?;
                target.check_fades(fade_in_us, fade_out_us)?;
                target.automation.clear();
                target.bypassed.remove(&crate::Parameter::Volume);
                target.fade_in_us = fade_in_us;
                target.fade_out_us = fade_out_us;
            }
            command @ (Command::TrackGain { .. }
            | Command::Mute { .. }
            | Command::Tone { .. }
            | Command::TrackEffects { .. }
            | Command::Ducking { .. }
            | Command::SceneTransition { .. }
            | Command::ApplyBrand { .. }
            | Command::ApplyChain { .. }
            | Command::VoiceCleanup { .. }) => self.set_presentation(command)?,
            Command::ReplaceClip {
                track,
                clip,
                replacement,
            } => self.replace_clip(track, clip, *replacement)?,
            Command::AddTrack { kind, name, id } => {
                let created = self.add_track(kind, &name)?;
                result.created.push(self.rename_created(created, id));
            }
            Command::RenameTrack { track, name } => self.rename_track(track, name)?,
            Command::ReorderTrack { track, index } => self.reorder_track(track, index)?,
            Command::EditTurn {
                turn,
                speaker_id,
                performance,
            } => self.edit_turn(turn, speaker_id, performance)?,
            Command::SetTurnGap { turn, gap_us } => self.set_turn_gap(turn, gap_us)?,
            Command::SetPronunciations { pronunciations } => {
                self.set_pronunciations(pronunciations)?;
            }
            Command::SetDelivery { delivery } => self.set_delivery(delivery)?,
            Command::RenderTurn {
                turn,
                asset,
                start_us,
                timing,
            } => {
                let start = start_us.map_or_else(|| self.turn_start(turn), Ok)?;
                self.render_turn(turn, asset, start, timing)?;
            }
            Command::ReorderTurn { turn, index } => self.reorder_turn(turn, index)?,
            Command::SetSpeaker { speaker } => {
                let id = speaker.id;
                let creating = !self.cast.iter().any(|role| role.id == id);
                self.set_speaker(speaker)?;
                if creating {
                    result.created.push(id);
                }
            }
            Command::AddTurn {
                speaker_id,
                performance,
                id,
            } => {
                let created = self.add_turn(speaker_id, performance)?;
                result.created.push(self.rename_created(created, id));
            }
            Command::Split {
                track,
                clip,
                at_us,
                right,
            } => {
                let mut rights = self.split_linked(track, clip, at_us)?;
                rights[0] = self.rename_created(rights[0], right);
                result.created = rights;
            }
            Command::Trim {
                track,
                clip,
                start_us,
                end_us,
            } => self.trim_linked(track, clip, start_us, end_us)?,
            Command::Move {
                track,
                clip,
                to,
                start_us,
            } => self.move_linked(track, clip, to, start_us)?,
            Command::Delete { track, clip } => self.delete_linked(track, clip)?,
            Command::Crossfade {
                track,
                clip,
                crossfade,
            } => self.set_crossfade(track, clip, crossfade)?,
            Command::MoveOver {
                track,
                clip,
                to,
                start_us,
                shape,
            } => self.move_over(ClipAt { track, clip }, to, start_us, shape)?,
            Command::MoveClips { clips, by_us } => {
                self.shift_together(&clips, by_us, false)?;
            }
            Command::DuplicateClips { clips, by_us, ids } => {
                let made = self.shift_together(&clips, by_us, true)?;
                if !ids.is_empty() && ids.len() != made.len() {
                    return invalid("Give one ID for each copy, linked clips included.");
                }
                let mut chosen = ids.into_iter();
                for id in made {
                    result.created.push(self.rename_created(id, chosen.next()));
                }
            }
            Command::DeleteClips { clips } => self.delete_together(&clips)?,
            scene => return self.apply_scene(scene),
        }
        Ok(result)
    }

    fn set_tone(&mut self, track: Uuid, tone: Tone) -> Result<(), EditError> {
        tone.validate()?;
        let lane = self.track_mut(track)?;
        if !matches!(lane.kind, TrackKind::Narration | TrackKind::Recording) {
            return invalid("Tone is only available on voice tracks.");
        }
        if lane.effects.is_some() {
            lane.preset_tone = tone;
        } else {
            lane.tone = tone;
        }
        Ok(())
    }

    fn set_masks(&mut self, command: Command) -> Result<(), EditError> {
        let (track, clip) = match &command {
            Command::SetMasks { track, clip, .. } | Command::Redact { track, clip, .. } => {
                (*track, *clip)
            }
            _ => return invalid("Not a hidden area."),
        };
        let lane = self.track(track)?;
        if lane.kind != TrackKind::Video {
            return invalid("Only picture clips can hide areas.");
        }
        let index = lane.clip_index(clip)?;
        let target = &lane.clips[index];
        let masks = match command {
            Command::SetMasks { masks, .. } => masks,
            Command::Redact {
                area,
                start_us,
                end_us,
                ..
            } => {
                if start_us < target.start_us || end_us > target.end_us() || end_us <= start_us {
                    return invalid("Hide an area for a time inside its clip.");
                }
                let start = target.source_at(start_us);
                let mut masks = target.masks.clone();
                masks.push(crate::redact::Mask {
                    start_us: start,
                    end_us: target.source_at(end_us),
                    keys: vec![crate::redact::Key { at_us: start, area }],
                });
                masks
            }
            _ => return invalid("Not a hidden area."),
        };
        crate::redact::validate(&masks)?;
        self.track_mut(track)?.clips[index].masks = masks;
        Ok(())
    }

    fn camera_focus(&mut self, command: Command) -> Result<(), EditError> {
        let Command::CameraFocus {
            track,
            clip,
            focus,
            zoom,
            dim,
            start_us,
            end_us,
        } = command
        else {
            return invalid("Not a camera focus.");
        };
        let lane = self.track(track)?;
        let target = &lane.clips[lane.clip_index(clip)?];
        if start_us < target.start_us || end_us > target.end_us() || end_us < start_us + 300_000 {
            return invalid("A focus needs at least 0.3 s inside its clip.");
        }
        let item = crate::camera::Move {
            motion: self.brand.motion,
            ..crate::camera::Move::around(
                focus,
                zoom,
                dim,
                target.source_at(start_us),
                target.source_at(end_us),
            )
        };
        let moves = crate::camera::with(&target.camera, item);
        self.set_camera(track, clip, moves)
    }

    fn set_camera(
        &mut self,
        track: Uuid,
        clip: Uuid,
        moves: Vec<crate::camera::Move>,
    ) -> Result<(), EditError> {
        let lane = self.track(track)?;
        if lane.kind != TrackKind::Video {
            return invalid("Camera moves require a picture track.");
        }
        let index = lane.clip_index(clip)?;
        let target = &lane.clips[index];
        crate::camera::validate(&moves)?;
        if moves.iter().any(|item| {
            item.end_us <= target.source_in_us
                || item.start_us >= target.source_in_us + target.source_len()
        }) {
            return invalid("Each camera move must intersect the clip source range.");
        }
        self.track_mut(track)?.clips[index].camera = moves;
        Ok(())
    }

    fn label_clip(
        &mut self,
        track: Uuid,
        clip: Uuid,
        label: Option<String>,
        color: Option<crate::ClipColor>,
    ) -> Result<(), EditError> {
        let lane = self.track(track)?;
        let index = lane.clip_index(clip)?;
        let mut labelled = lane.clips[index].clone();
        labelled.label = label.map(|l| l.trim().to_owned()).filter(|l| !l.is_empty());
        labelled.color = color;
        labelled.validate()?;
        self.track_mut(track)?.clips[index] = labelled;
        Ok(())
    }

    fn apply_scene(&mut self, command: Command) -> Result<CommandResult, EditError> {
        let mut result = CommandResult::default();
        match command {
            Command::RenderSentence {
                selection,
                asset,
                script,
                direction,
                voice,
                timing,
            } => {
                let script = (script, direction);
                let at = self.replace_sentence(&selection, *asset, script, voice, timing)?;
                result.created.push(at.clip);
            }
            Command::AddScene {
                name,
                start_us,
                end_us,
                id,
            } => {
                let created = self.add_scene(name, start_us, end_us)?;
                result.created.push(self.rename_created(created, id));
            }
            Command::RenameScene { scene, name } => self.rename_scene(scene, name)?,
            Command::FitScene { scene } => self.fit_scene(scene)?,
            Command::ResizeScene {
                scene,
                start_us,
                end_us,
            } => self.resize_scene(scene, start_us, end_us)?,
            Command::SplitScene {
                scene,
                at_us,
                right,
            } => {
                let created = self.split_scene(scene, at_us)?;
                result.created.push(self.rename_created(created, right));
            }
            Command::RemoveScene { scene } => self.remove_scene(scene)?,
            Command::Link { clips } => result.created.push(self.link_clips(&clips)?),
            Command::Unlink { track, clip } => self.unlink(track, clip)?,
            Command::MoveScene { scene, index } => self.move_scene(scene, index)?,
            Command::DuplicateScene { scene, id } => {
                let created = self.duplicate_scene(scene)?;
                result.created.push(self.rename_created(created, id));
            }
            Command::RippleDelete {
                start_us,
                end_us,
                tracks,
            } => self.ripple_delete(start_us, end_us, tracks)?,
            Command::LiftRange { start_us, end_us } => self.lift(start_us, end_us)?,
            Command::CaptionText { key, text } => self.correct_caption(key, text)?,
            Command::CaptionStyle { style } => self.caption_style = style,
            Command::MoveRange {
                start_us,
                end_us,
                to_us,
            } => self.move_range(start_us, end_us, to_us)?,
            _ => unreachable!("clip and track commands are handled by apply"),
        }
        Ok(result)
    }
}

pub(crate) fn check_gain(gain_db: f32) -> Result<(), EditError> {
    if !GAIN_DB_RANGE.contains(&gain_db) {
        return invalid("Gain must be between −60 and +24 dB.");
    }
    Ok(())
}
