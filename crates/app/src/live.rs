//! Turning a knob while it plays. The new numbers are handed to the running mix by value, so its
//! filters, envelopes and tails carry on and nothing is rebuilt on the audio thread. A change the
//! running mix has no device for says so, and playback starts again with it on release.

use crate::mixer::{VoiceControls, gain};
use cueframe_audio::Tuning;
use cueframe_audio::restore::Amounts;
use cueframe_core::{Stage, Tone, Track};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use uuid::Uuid;

/// Settings waiting between two blocks of sound. A pointer sends far fewer.
const WAITING: usize = 256;

#[derive(Clone, Copy)]
pub struct Change {
    pub track: Uuid,
    pub gain: f32,
    pub voice: VoiceControls,
    pub devices: Option<Tuning>,
}

/// What one track of a running mix can change without starting again.
#[derive(Clone)]
#[allow(clippy::struct_excessive_bools)] // One for each thing it can take; they are independent.
pub struct Takes {
    pub track: Uuid,
    /// The level only when no music ducks under this track: ducking is worked out beforehand.
    pub gain: bool,
    pub tone: bool,
    pub de_ess: bool,
    /// Every recording was listened through.
    pub clean: bool,
    was: (f32, Tone, f32),
    order: Vec<Stage>,
}

impl Takes {
    pub fn new(track: &Track) -> Self {
        Self {
            track: track.id,
            gain: true,
            tone: true,
            de_ess: true,
            clean: true,
            was: settings(track),
            order: running(track),
        }
    }
}

fn settings(track: &Track) -> (f32, Tone, f32) {
    (track.gain_db, track.active_tone(), track.de_ess)
}

/// The devices that play, in order.
fn running(track: &Track) -> Vec<Stage> {
    track.effects.as_ref().map_or_else(Vec::new, |effects| {
        let order = effects.order.iter().copied();
        order.filter(|stage| effects.enabled(*stage)).collect()
    })
}

pub struct Live {
    changes: SyncSender<Change>,
    tracks: Vec<Takes>,
}

impl Live {
    pub fn new(tracks: Vec<Takes>) -> (Self, Receiver<Change>) {
        let (changes, waiting) = sync_channel(WAITING);
        (Self { changes, tracks }, waiting)
    }

    /// Plays a track's settings from here on. False when only a new mix can.
    pub fn send(&self, track: &Track) -> bool {
        let Some(takes) = self.tracks.iter().find(|takes| takes.track == track.id) else {
            return false;
        };
        let (gain_db, tone, de_ess) = settings(track);
        let (was_gain, was_tone, was_de_ess) = takes.was;
        let clean = crate::mixer::amounts(track);
        let devices = track.effects.as_ref().map(Tuning::new).transpose();
        let same = |now: f32, was: f32| (now - was).abs() <= f32::EPSILON;
        let (Ok(devices), true) = (
            devices,
            (takes.gain || same(gain_db, was_gain))
                && (takes.tone || tone == was_tone)
                && (takes.clean || clean == Amounts::default())
                && (takes.de_ess || same(de_ess, was_de_ess))
                && takes.order == running(track),
        ) else {
            return false;
        };
        let change = Change {
            track: track.id,
            gain: gain(gain_db),
            voice: VoiceControls {
                tone,
                de_ess,
                clean,
            },
            devices,
        };
        self.changes.try_send(change).is_ok()
    }
}
