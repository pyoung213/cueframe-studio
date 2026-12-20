//! Mixes the project's sound: clip gain and fades, track gain and mute, and the hidden tone
//! chain behind each voice track's knobs. Feeds live playback block by block and renders
//! exports with the same code, so what you hear is what you export.

use crate::media::{Frame, Pcm, RATE};
use cueframe_audio::restore::Amounts;
use cueframe_audio::{
    Chain,
    tone::{preset_chain, voice_chain},
};
use cueframe_core::join::{Crossfade, Splice};
use cueframe_core::{Media, Micros, Parameter, Project, Tone, Track};
use std::collections::HashMap;
use std::num::NonZero;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

pub type Audio = HashMap<Uuid, Arc<Pcm>>;

const BLOCK: usize = 1024;

pub fn to_frames(us: Micros) -> u64 {
    us * u64::from(RATE) / 1_000_000
}

/// The playback clock: how many frames the output has pulled since playback started. The
/// editor reads the playhead from it, so picture follows sound and never drifts from it.
#[derive(Clone, Debug, Default)]
pub struct Clock(Arc<AtomicU64>);

impl Clock {
    /// The timeline time reached when playback started at `from_us`. Exact integer arithmetic
    /// from the start point, so long plays and many resumes cannot accumulate error.
    pub fn now(&self, from_us: Micros) -> Micros {
        let start = to_frames(from_us);
        let played = self.0.load(Ordering::Relaxed);
        from_us.max((start + played) * 1_000_000 / u64::from(RATE))
    }

    /// The same, when playback repeats a stretch. Counted in whole frames from the start point,
    /// so any number of passes lands exactly where the sound is.
    pub fn within(&self, from_us: Micros, looped: Option<(Micros, Micros)>) -> Micros {
        let Some((start, end)) = looped.map(|(a, b)| (to_frames(a), to_frames(b))) else {
            return self.now(from_us);
        };
        let at = to_frames(from_us) + self.0.load(Ordering::Relaxed);
        if at < end {
            return self.now(from_us);
        }
        let at = start + (at - end) % (end - start).max(1);
        // Rounded up, so the time is never before the frame being heard.
        (at * 1_000_000).div_ceil(u64::from(RATE))
    }
}

pub fn gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// A crossfade into or out of a clip: `half` frames each side of `cut`.
#[derive(Clone, Copy)]
struct Cross {
    cut: u64,
    half: u64,
    fade: Crossfade,
}

impl Cross {
    fn new(splice: &Splice) -> Self {
        Self {
            cut: to_frames(splice.at_us),
            half: to_frames(splice.half_us),
            fade: splice.fade,
        }
    }

    fn weights(self, at: u64) -> (f32, f32) {
        let into = (at + self.half).saturating_sub(self.cut) as f32;
        self.fade
            .weights((into + 0.5) / (2 * self.half).max(1) as f32)
    }
}

struct ClipMix {
    automation: Vec<cueframe_core::GainPoint>,
    curves: Vec<(Parameter, Vec<cueframe_core::GainPoint>)>,
    source_us: Micros,
    pcm: Arc<Pcm>,
    start: u64,
    source_in: u64,
    len: u64,
    gain: f32,
    fade_in: u64,
    fade_out: u64,
    /// Crossfades from the clip before and into the clip after.
    join_in: Option<Cross>,
    join_out: Option<Cross>,
    /// Source frames per timeline frame.
    speed: f64,
    /// Its recording was listened through, so noise and breaths can be taken out.
    cleanable: bool,
}

impl ClipMix {
    /// The timeline frames this clip sounds in: its own, and its part of any crossfade.
    fn frames(&self) -> std::ops::Range<u64> {
        self.join_in.map_or(self.start, |join| join.cut - join.half)
            ..self
                .join_out
                .map_or(self.start + self.len, |join| join.cut + join.half)
    }

    /// Source frames from the clip's in-point to what plays at a timeline frame.
    fn offset(&self, at: u64) -> f64 {
        (at as f64 - self.start as f64) * self.speed
    }

    /// The source sound at a timeline frame. At another speed the source is read faster or
    /// slower, interpolating between frames, so pitch follows speed.
    fn sample(&self, at: u64, clean: Amounts) -> Option<Frame> {
        let found = self.pcm.heard_through().filter(|_| self.cleanable);
        let frame = |index: usize| {
            let frame = *self.pcm.frames.get(index)?;
            Some(found.map_or(frame, |found| found.apply(index, frame, clean)))
        };
        if (self.speed - 1.0).abs() < f64::EPSILON {
            return frame((self.source_in + at).saturating_sub(self.start) as usize);
        }
        let at = (self.source_in as f64 + self.offset(at)).max(0.0);
        let (index, part) = (at.floor() as usize, (at.fract()) as f32);
        let [l, r] = frame(index)?;
        let [nl, nr] = frame(index + 1).unwrap_or([l, r]);
        Some([l + (nl - l) * part, r + (nr - r) * part])
    }

    fn source_time(&self, at: u64) -> Micros {
        (self.source_us as f64 + (self.offset(at) * 1e6 / f64::from(RATE)).round()).max(0.0) as u64
    }

    /// This clip's sound at a timeline frame with its gain, fades, crossfades and pan.
    fn heard(&self, at: u64, clean: Amounts) -> Option<Frame> {
        let level = self.envelope(at);
        let mut frame = self.sample(at, clean)?.map(|value| value * level);
        if let Some((_, points)) = self.curves.iter().find(|(p, _)| *p == Parameter::Pan) {
            let pan = 2.0 * cueframe_core::gain_at(points, self.source_time(at)) - 1.0;
            frame[0] *= 1.0 - pan.max(0.0);
            frame[1] *= 1.0 + pan.min(0.0);
        }
        Some(frame)
    }

    /// Sets the voice controls this clip draws. `voice` holds the outgoing clip's during a
    /// crossfade, which hands them over as it hands over the sound.
    fn automate(&self, at: u64, voice: &mut VoiceControls, defaults: VoiceControls) {
        let part = self
            .join_in
            .filter(|join| at < join.cut + join.half)
            .map_or(1.0, |join| join.weights(at).1);
        if self.curves.is_empty() && part >= 1.0 {
            return;
        }
        let source = self.source_time(at);
        let mut own = defaults;
        for (parameter, points) in &self.curves {
            let value = cueframe_core::gain_at(points, source);
            let bipolar = 2.0 * value - 1.0;
            match parameter {
                Parameter::Volume => unreachable!("volume is evaluated with fades"),
                Parameter::Pan => {}
                Parameter::DeEss => own.de_ess = value,
                Parameter::Warmth => own.tone.warmth = bipolar,
                Parameter::Clarity => own.tone.clarity = bipolar,
                Parameter::Air => own.tone.air = bipolar,
                Parameter::Evenness => own.tone.evenness = value,
            }
        }
        voice.toward(own, part);
    }

    fn envelope(&self, at: u64) -> f32 {
        let mut level = self.gain;
        let t = at.saturating_sub(self.start);
        if t < self.fade_in {
            level *= t as f32 / self.fade_in as f32;
        }
        let left = (self.start + self.len).saturating_sub(at);
        if left < self.fade_out {
            level *= left as f32 / self.fade_out as f32;
        }
        if let Some(join) = self.join_in.filter(|join| at < join.cut + join.half) {
            level *= join.weights(at).1;
        }
        if let Some(join) = self.join_out.filter(|join| at + join.half >= join.cut) {
            level *= join.weights(at).0;
        }
        if !self.automation.is_empty() {
            level *= cueframe_core::gain_at(&self.automation, self.source_time(at));
        }
        level
    }
}

#[derive(Clone, Copy, Default)]
pub struct VoiceControls {
    pub tone: Tone,
    pub de_ess: f32,
    /// Taken out of the recording itself, before everything else.
    pub clean: Amounts,
}

/// What a track takes out of its recordings now.
pub fn amounts(track: &Track) -> Amounts {
    let cleanup = track.voice_cleanup;
    if cleanup.active() {
        Amounts {
            noise: cleanup.noise,
            breaths: cleanup.breaths,
        }
    } else {
        Amounts::default()
    }
}

impl VoiceControls {
    fn toward(&mut self, other: Self, part: f32) {
        if part >= 1.0 {
            *self = other;
            return;
        }
        let mix = |from: &mut f32, to: f32| *from += (to - *from) * part;
        mix(&mut self.de_ess, other.de_ess);
        mix(&mut self.tone.warmth, other.tone.warmth);
        mix(&mut self.tone.clarity, other.tone.clarity);
        mix(&mut self.tone.air, other.tone.air);
        mix(&mut self.tone.evenness, other.tone.evenness);
    }
}

struct TrackMix {
    id: Uuid,
    meter: Option<Arc<crate::meters::Peak>>,
    reduced: Option<Arc<crate::meters::Peak>>,
    takes: crate::live::Takes,
    defaults: VoiceControls,
    automate_tone: bool,
    deesser: Option<cueframe_audio::deesser::DeEsser>,
    gain: f32,
    /// The level it is moving to.
    gain_to: f32,
    tone_chain: Option<Chain>,
    preset: Option<Chain>,
    /// Its room or echo would still sound when the mix ends.
    rings: bool,
    clips: Vec<ClipMix>,
    /// Audible dialogue in this mix: it decides when music ducks.
    keys: bool,
    duck_db: Option<f32>,
    /// One gain per `DUCK_HOP` frames from the project's start, when this track ducks.
    duck: Vec<f32>,
}

/// A room or echo still ringing where the mix ends fades over its last 20 ms, without a click.
const TAIL_FADE: u64 = RATE as u64 / 50;

/// Ducking reads dialogue levels and sets music gain every 10 ms.
const DUCK_HOP: u64 = RATE as u64 / 100;

/// Mean square level of the dialogue tracks in each hop, from the project's start; a hop is
/// audible when any one track is, so overlapping speakers count once.
fn speaking(tracks: &[TrackMix], end: u64) -> Vec<bool> {
    let hops = end.div_ceil(DUCK_HOP) as usize;
    let mut speaking = vec![false; hops];
    let mut energy = vec![0.0f32; hops];
    for track in tracks.iter().filter(|t| t.keys) {
        energy.fill(0.0);
        for clip in &track.clips {
            for at in clip.frames() {
                let Some([l, r]) = clip.sample(at, Amounts::default()) else {
                    break;
                };
                let level = clip.envelope(at) * track.gain;
                let hop = (at / DUCK_HOP) as usize;
                if let Some(e) = energy.get_mut(hop) {
                    *e += f32::midpoint(l * l, r * r) * level * level;
                }
            }
        }
        for (now, e) in speaking.iter_mut().zip(&energy) {
            *now |= cueframe_audio::duck::audible(e / DUCK_HOP as f32);
        }
    }
    speaking
}

impl TrackMix {
    /// Crosses the end of a repeated stretch into what comes before its start.
    fn cross(&self, seam: Seam, from: u64, scratch: &mut [Frame]) {
        let first = (seam.end - seam.fade).saturating_sub(from) as usize;
        for (i, slot) in scratch.iter_mut().enumerate().skip(first) {
            let Some((at, part)) = seam.crossing(from + i as u64) else {
                continue;
            };
            let mut other = [0.0; 2];
            for clip in &self.clips {
                if let Some([l, r]) = clip
                    .frames()
                    .contains(&at)
                    .then(|| clip.heard(at, self.defaults.clean))
                    .flatten()
                {
                    other[0] += l;
                    other[1] += r;
                }
            }
            for (now, next) in slot.iter_mut().zip(other) {
                *now += (next - *now) * part;
            }
        }
    }

    /// Moves the level towards where it was set, over about 10 ms.
    fn glide(&mut self) {
        let gap = self.gain_to - self.gain;
        if gap.abs() < 1e-5 {
            self.gain = self.gain_to;
        } else {
            self.gain += gap * 0.005;
        }
    }

    /// Turns the track down under dialogue.
    fn dip(&self, looped: Option<Seam>, from: u64, scratch: &mut [Frame]) {
        if self.duck.is_empty() {
            return;
        }
        for (at, frame) in (from..).zip(scratch) {
            let mut g = self.duck_at(at);
            if let Some((other, part)) = looped.and_then(|seam| seam.crossing(at)) {
                g += (self.duck_at(other) - g) * part;
            }
            *frame = frame.map(|v| v * g);
        }
    }

    /// Fades a room or echo that would still sound at `end`, where the mix stops.
    fn fade_tail(&self, from: u64, end: u64, scratch: &mut [Frame]) {
        if !self.rings || from + scratch.len() as u64 + TAIL_FADE <= end {
            return;
        }
        for (at, frame) in (from..end).zip(scratch) {
            let left = (end - at).min(TAIL_FADE) as f32 / TAIL_FADE as f32;
            *frame = frame.map(|v| v * left);
        }
    }

    /// This track's duck gain at an absolute frame, between the hop values.
    fn duck_at(&self, at: u64) -> f32 {
        let (hop, into) = (
            (at / DUCK_HOP) as usize,
            (at % DUCK_HOP) as f32 / DUCK_HOP as f32,
        );
        match (self.duck.get(hop), self.duck.get(hop + 1)) {
            (Some(a), Some(b)) => a + (b - a) * into,
            (Some(a), None) => *a,
            _ => 1.0,
        }
    }
}

fn tone_chain(track: &Track, automated: bool) -> Option<Chain> {
    if !track.parameters().contains(&Parameter::Warmth) {
        return None;
    }
    if track.effects.is_some() {
        if !automated && track.preset_tone == Tone::default() {
            return None;
        }
        Chain::preset_adjustments(&track.preset_tone, RATE as f32).ok()
    } else {
        Chain::new(&voice_chain(&track.tone).ok()?, RATE as f32).ok()
    }
}

/// A sound clip that starts or ends on a scene boundary whose transition fades sound fades over
/// that transition's half, never longer than the clip.
fn transition_fade(
    windows: &[cueframe_core::transition::Window],
    edge: Micros,
    clip: &cueframe_core::Clip,
) -> Micros {
    windows
        .iter()
        .find(|w| w.at_us == edge)
        .map_or(0, |w| w.half_us.min(clip.duration_us))
}

fn clip_mix(
    track: &Track,
    clip: &cueframe_core::Clip,
    audio: &Audio,
    splices: &[Splice],
    windows: &[cueframe_core::transition::Window],
) -> Option<ClipMix> {
    let volume = !clip.bypassed.contains(&Parameter::Volume);
    let join_in = splices.iter().find(|s| s.right == clip.id);
    let join_out = splices.iter().find(|s| s.left == clip.id);
    // A crossfade is the only fade at its cut, also on a scene boundary.
    let own = |length| if volume { length } else { 0 };
    let fade = |joined: bool, edge, own: Micros| {
        if joined {
            0
        } else {
            to_frames(transition_fade(windows, edge, clip).max(own))
        }
    };
    Some(ClipMix {
        automation: if volume {
            clip.automation.clone()
        } else {
            Vec::new()
        },
        curves: clip
            .curves
            .iter()
            .filter(|(parameter, _)| {
                track.parameters().contains(parameter) && !clip.bypassed.contains(parameter)
            })
            .map(|(parameter, points)| (*parameter, points.clone()))
            .collect(),
        source_us: clip.source_in_us,
        pcm: audio.get(&clip.asset_id)?.clone(),
        start: to_frames(clip.start_us),
        source_in: to_frames(clip.source_in_us),
        len: to_frames(clip.duration_us),
        gain: gain(clip.gain_db),
        fade_in: fade(join_in.is_some(), clip.start_us, own(clip.fade_in_us)),
        fade_out: fade(join_out.is_some(), clip.end_us(), own(clip.fade_out_us)),
        join_in: join_in.map(Cross::new),
        join_out: join_out.map(Cross::new),
        speed: clip.speed,
        cleanable: track.voiced(),
    })
}

/// A stretch that repeats. The sound just before its end crosses over to the sound just before
/// its start, so the jump back continues a signal instead of cutting one. The processing chains
/// keep running across it and never need preparing again.
#[derive(Clone, Copy)]
struct Seam {
    start: u64,
    end: u64,
    fade: u64,
}

impl Seam {
    /// The frame crossing in at `at`, and how much of it is heard.
    fn crossing(self, at: u64) -> Option<(u64, f32)> {
        let into = (at + self.fade).checked_sub(self.end)?;
        let part = into as f32 / self.fade as f32;
        // Before the project's start there is only silence.
        Some((
            (self.start + into)
                .checked_sub(self.fade)
                .unwrap_or(u64::MAX),
            part,
        ))
    }
}

pub struct Mix {
    master: Option<Arc<crate::meters::Peak>>,
    tracks: Vec<TrackMix>,
    pos: u64,
    end: u64,
    looped: Option<Seam>,
    changes: Option<std::sync::mpsc::Receiver<crate::live::Change>>,
    scratch: Vec<Frame>,
    controls: Vec<VoiceControls>,
}

impl Mix {
    /// A mix of `project` from `from_us` on. Clips whose sound is not loaded are silent.
    pub fn new(project: &Project, audio: &Audio, from_us: Micros, solo: Option<Uuid>) -> Self {
        // A render never goes without: it listens through what nothing has asked for yet.
        for track in project.tracks.iter().filter(|t| t.voice_cleanup.active()) {
            for pcm in track.clips.iter().filter_map(|c| audio.get(&c.asset_id)) {
                pcm.restoration();
            }
        }
        Self::monitor(project, audio, from_us, solo, None)
    }

    /// The same for the editor's own playback, which starts at once. A recording still being
    /// listened through plays as it is, and playback picks up when that is done.
    pub fn monitor(
        project: &Project,
        audio: &Audio,
        from_us: Micros,
        solo: Option<Uuid>,
        dry: Option<Uuid>,
    ) -> Self {
        let windows: Vec<_> = project
            .transitions()
            .into_iter()
            .filter(|w| w.audio)
            .collect();
        let mut tracks: Vec<TrackMix> = project
            .tracks
            .iter()
            .filter(|t| {
                t.kind.media() == Media::Audio && !t.muted && solo.is_none_or(|id| id == t.id)
            })
            .map(|track| {
                let preset = track
                    .effects
                    .as_ref()
                    .and_then(|effects| preset_chain(effects).ok())
                    .and_then(|spec| Chain::new(&spec, RATE as f32).ok());
                let automate_tone = track
                    .clips
                    .iter()
                    .any(|clip| clip.curves.keys().any(|key| Parameter::TONE.contains(key)));
                let splices = project.splices(track);
                let clips = track
                    .clips
                    .iter()
                    .filter_map(|clip| clip_mix(track, clip, audio, &splices, &windows))
                    .collect();
                let wet = dry != Some(track.id);
                TrackMix {
                    id: track.id,
                    meter: None,
                    reduced: None,
                    takes: crate::live::Takes::new(track),
                    defaults: VoiceControls {
                        tone: track.active_tone(),
                        de_ess: track.de_ess,
                        clean: if wet {
                            amounts(track)
                        } else {
                            Amounts::default()
                        },
                    },
                    automate_tone,
                    deesser: (wet
                        && (track.de_ess > 0.0
                            || (track.parameters().contains(&Parameter::DeEss)
                                && track
                                    .clips
                                    .iter()
                                    .any(|clip| clip.curves.contains_key(&Parameter::DeEss)))))
                    .then(|| cueframe_audio::deesser::DeEsser::new(RATE as f32, track.de_ess)),
                    gain: gain(track.gain_db),
                    gain_to: gain(track.gain_db),
                    tone_chain: if wet {
                        tone_chain(track, automate_tone)
                    } else {
                        None
                    },
                    preset: if wet { preset } else { None },
                    rings: wet
                        && track
                            .effects
                            .as_ref()
                            .is_some_and(cueframe_core::Effects::rings),
                    clips,
                    keys: track.keys_ducking(),
                    duck_db: track.duck_db,
                    duck: Vec::new(),
                }
            })
            .collect();
        let end = to_frames(project.duration_us());
        // Built over the whole project, whatever the start, so playback matches export.
        if tracks.iter().any(|t| t.duck_db.is_some()) {
            let speaking = speaking(&tracks, end);
            let hop_s = DUCK_HOP as f32 / RATE as f32;
            for track in &mut tracks {
                if let Some(depth) = track.duck_db {
                    track.duck = cueframe_audio::duck::gains(&speaking, depth, hop_s);
                }
            }
        }
        Self {
            master: None,
            tracks,
            pos: to_frames(from_us),
            end,
            looped: None,
            changes: None,
            scratch: vec![[0.0; 2]; BLOCK],
            controls: vec![VoiceControls::default(); BLOCK],
        }
    }

    /// Repeats a stretch of the timeline from the first time it reaches the end of it.
    pub fn repeat(&mut self, (start_us, end_us): (Micros, Micros)) {
        let (start, end) = (to_frames(start_us), to_frames(end_us).min(self.end));
        let fade = u64::from(RATE / 200).min(end.saturating_sub(start) / 2);
        self.looped = (fade > 0).then_some(Seam { start, end, fade });
    }

    pub fn meters(&mut self) -> crate::meters::Levels {
        let mut levels = crate::meters::Levels::default();
        self.master = Some(levels.master.peak.clone());
        for lane in &mut self.tracks {
            let meter = crate::meters::Meter::default();
            lane.meter = Some(meter.peak.clone());
            lane.reduced = Some(meter.reduced.clone());
            levels.tracks.push((lane.id, meter));
        }
        levels
    }

    /// Lets settings change while it plays.
    pub fn live(&mut self) -> crate::live::Live {
        let ducks = self.tracks.iter().any(|track| !track.duck.is_empty());
        let takes = self.tracks.iter().map(|track| {
            let mut takes = track.takes.clone();
            takes.gain = !(ducks && track.keys);
            takes.tone = track.tone_chain.is_some();
            takes.de_ess = track.deesser.is_some();
            let heard = |clip: &ClipMix| clip.pcm.heard_through().is_some();
            takes.clean = track.clips.iter().all(heard);
            takes
        });
        let (live, changes) = crate::live::Live::new(takes.collect());
        self.changes = Some(changes);
        live
    }

    fn take_changes(&mut self) {
        let Some(changes) = &self.changes else {
            return;
        };
        while let Ok(change) = changes.try_recv() {
            let Some(track) = self.tracks.iter_mut().find(|t| t.id == change.track) else {
                continue;
            };
            track.gain_to = change.gain;
            track.defaults = change.voice;
            if let Some(chain) = &mut track.tone_chain {
                chain.set_voice_tone(&change.voice.tone);
            }
            if let (Some(chain), Some(devices)) = (&mut track.preset, change.devices) {
                chain.tune(devices);
            }
        }
    }

    /// Fills the start of `out` with the next frames and says how many; 0 at the end.
    #[allow(clippy::many_single_char_names)]
    pub fn next_block(&mut self, out: &mut [Frame]) -> usize {
        self.take_changes();
        if let Some(seam) = self.looped.filter(|seam| self.pos >= seam.end) {
            self.pos = seam.start;
        }
        let end = self.looped.map_or(self.end, |seam| seam.end);
        let n = (end.saturating_sub(self.pos) as usize)
            .min(out.len())
            .min(BLOCK);
        if n == 0 {
            return 0;
        }
        let (from, to) = (self.pos, self.pos + n as u64);
        out[..n].fill([0.0; 2]);
        for track in &mut self.tracks {
            let scratch = &mut self.scratch[..n];
            scratch.fill([0.0; 2]);
            let controls = &mut self.controls[..n];
            controls.fill(track.defaults);
            for clip in &track.clips {
                let heard = clip.frames();
                for at in heard.start.max(from)..heard.end.min(to) {
                    let Some([l, r]) = clip.heard(at, track.defaults.clean) else {
                        break;
                    };
                    let i = (at - from) as usize;
                    scratch[i][0] += l;
                    scratch[i][1] += r;
                    clip.automate(at, &mut controls[i], track.defaults);
                }
            }
            if let Some(seam) = self.looped {
                track.cross(seam, from, scratch);
            }
            // The chain runs on silence too, so effects ring out and stay in step.
            if let Some(deesser) = &mut track.deesser {
                for (frame, value) in scratch.iter_mut().zip(controls.iter()) {
                    deesser.set_amount(value.de_ess);
                    deesser.process(std::slice::from_mut(frame));
                }
            }
            if let Some(chain) = &mut track.tone_chain {
                if track.automate_tone {
                    for (frame, value) in scratch.iter_mut().zip(controls.iter()) {
                        chain.set_voice_tone(&value.tone);
                        chain.process(std::slice::from_mut(frame));
                    }
                } else {
                    chain.process(scratch);
                }
            }
            if let Some(preset) = &mut track.preset {
                preset.process(scratch);
                if let Some(reduced) = &track.reduced {
                    reduced.post(preset.reduction_db());
                }
            }
            track.dip(self.looped, from, scratch);
            if self.looped.is_none() {
                track.fade_tail(from, self.end, scratch);
            }
            let mut peak = [0_f32; 2];
            for (o, s) in out.iter_mut().zip(scratch.iter()) {
                track.glide();
                for channel in 0..2 {
                    let value = s[channel] * track.gain;
                    o[channel] += value;
                    if track.meter.is_some() {
                        peak[channel] = peak[channel].max(value.abs());
                    }
                }
            }
            if let Some(meter) = &track.meter {
                meter.post(peak);
            }
        }
        let mut peak = [0_f32; 2];
        for frame in &mut out[..n] {
            if self.master.is_some() {
                peak[0] = peak[0].max(frame[0].abs());
                peak[1] = peak[1].max(frame[1].abs());
            }
            frame[0] = frame[0].clamp(-1.0, 1.0);
            frame[1] = frame[1].clamp(-1.0, 1.0);
        }
        if let Some(master) = &self.master {
            master.post(peak);
        }
        self.pos = to;
        n
    }
}

/// A mix as a sound the speakers can play.
pub struct Playback {
    mix: Mix,
    block: Vec<Frame>,
    len: usize,
    at: usize,
    clock: Clock,
}

impl Playback {
    pub fn new(mix: Mix, clock: Clock) -> Self {
        Self {
            mix,
            block: vec![[0.0; 2]; BLOCK],
            len: 0,
            at: 0,
            clock,
        }
    }
}

impl Iterator for Playback {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.at >= self.len * 2 {
            self.len = self.mix.next_block(&mut self.block);
            self.at = 0;
            if self.len == 0 {
                return None;
            }
        }
        let sample = self.block[self.at / 2][self.at % 2];
        if self.at % 2 == 1 {
            self.clock.0.fetch_add(1, Ordering::Relaxed);
        }
        self.at += 1;
        Some(sample)
    }
}

impl rodio::Source for Playback {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(2).expect("two channels")
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(RATE).expect("non-zero rate")
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

/// Renders the whole mix to a 32-bit float stereo WAV. It writes `<path>.part` and renames it
/// only once complete, so a failure or cancel never leaves a partial file at `path`.
pub fn export(
    project: &Project,
    audio: &Audio,
    path: &Path,
    solo: Option<Uuid>,
    progress: &crate::jobs::Progress,
) -> Result<(), String> {
    let file = mix_wav(project, audio, solo, (0, project.duration_us()), progress)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    std::fs::write(&part, file)
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("Could not write the export: {e}")
        })
}

/// The mix of `from_us` to `to_us` as a float WAV, as exported. Reports progress and stops when
/// canceled.
pub fn mix_wav(
    project: &Project,
    audio: &Audio,
    solo: Option<Uuid>,
    range: (Micros, Micros),
    progress: &crate::jobs::Progress,
) -> Result<Vec<u8>, String> {
    let frames = mix_frames(project, audio, solo, range, progress)?;
    if frames.is_empty() {
        return Err("There is no sound on the timeline to export.".into());
    }
    let mut file = wav_header((frames.len() * 8) as u32);
    for [l, r] in &frames {
        file.extend_from_slice(&l.to_le_bytes());
        file.extend_from_slice(&r.to_le_bytes());
    }
    Ok(file)
}

/// The mix of `from_us` to `to_us` as frames. Reports progress and stops when canceled.
pub fn mix_frames(
    project: &Project,
    audio: &Audio,
    solo: Option<Uuid>,
    (from_us, to_us): (Micros, Micros),
    progress: &crate::jobs::Progress,
) -> Result<Vec<Frame>, String> {
    let mut mix = Mix::new(project, audio, from_us, solo);
    mix.end = mix.end.min(to_frames(to_us));
    let mut block = vec![[0.0; 2]; BLOCK];
    let total = mix.end.saturating_sub(mix.pos);
    let mut frames = Vec::with_capacity(total as usize);
    loop {
        if progress.canceled() {
            return Err("Canceled.".into());
        }
        let n = mix.next_block(&mut block);
        if n == 0 {
            return Ok(frames);
        }
        frames.extend_from_slice(&block[..n]);
        progress.set(frames.len() as f64 / total.max(1) as f64);
    }
}

fn wav_header(data_len: u32) -> Vec<u8> {
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + data_len).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&RATE.to_le_bytes());
    h.extend_from_slice(&(RATE * 8).to_le_bytes());
    h.extend_from_slice(&8u16.to_le_bytes());
    h.extend_from_slice(&32u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data_len.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::{Clip, TrackKind};

    const S: Micros = 1_000_000;

    fn project_with_music(gain_db: f32, fade_in_us: Micros) -> (Project, Audio) {
        let mut project = Project::new("Mix");
        let music = project.tracks[2].id;
        let asset = Uuid::new_v4();
        let mut clip = Clip::new(asset, S / 2, 0, S);
        clip.gain_db = gain_db;
        clip.fade_in_us = fade_in_us;
        project.insert_clip(music, Media::Audio, clip).unwrap();
        let audio = HashMap::from([(asset, Arc::new(Pcm::new(vec![[0.5, 0.5]; RATE as usize])))]);
        (project, audio)
    }

    fn render(project: &Project, audio: &Audio, from: Micros) -> Vec<Frame> {
        let mut mix = Mix::new(project, audio, from, None);
        let mut out = Vec::new();
        let mut block = vec![[0.0; 2]; BLOCK];
        loop {
            let n = mix.next_block(&mut block);
            if n == 0 {
                return out;
            }
            out.extend_from_slice(&block[..n]);
        }
    }

    #[test]
    fn the_clock_follows_frames_played_from_any_start() {
        let (project, audio) = project_with_music(0.0, 0);
        let clock = Clock::default();
        let from = 234_567;
        let mut playback = Playback::new(Mix::new(&project, &audio, from, None), clock.clone());
        assert_eq!(clock.now(from), from);
        let rate = u64::from(RATE);
        // Half a second of stereo samples.
        for _ in 0..rate {
            playback.next().unwrap();
        }
        let expected = (to_frames(from) + rate / 2) * 1_000_000 / rate;
        assert_eq!(clock.now(from), expected);
        // Within one output frame of the ideal time, set only by where the start frame falls.
        assert!(expected.abs_diff(from + 500_000) <= 1_000_000 / rate);
    }

    #[test]
    fn a_loop_repeats_every_frame_without_drift_or_a_click() {
        // Each frame holds its own place in the source, so a wrong or missing one shows.
        let count = RATE as usize * 2;
        let sound = (0..count).map(|i| [i as f32 / count as f32; 2]).collect();
        let mut project = Project::new("Loop");
        let asset = Uuid::new_v4();
        let music = project.tracks[2].id;
        let clip = Clip::new(asset, 0, 0, 2 * S);
        project.insert_clip(music, Media::Audio, clip).unwrap();
        let audio = HashMap::from([(asset, Arc::new(Pcm::new(sound)))]);
        // Not a whole number of blocks, so every seam falls inside one.
        let range = (333_000, 1_201_000);
        let (start, end) = (to_frames(range.0), to_frames(range.1));
        let length = end - start;
        assert_ne!(length % BLOCK as u64, 0);

        let from = 600_000;
        let mut mix = Mix::new(&project, &audio, from, None);
        mix.repeat(range);
        let clock = Clock::default();
        let mut playback = Playback::new(mix, clock.clone());
        let (mut at, mut last) = (to_frames(from), None::<f32>);
        let fade = u64::from(RATE / 200);
        for _ in 0..(end - at) + length * 10 {
            let heard = clock.within(from, Some(range));
            assert!((range.0..range.1).contains(&heard));
            assert!(to_frames(heard).abs_diff(at) <= 1, "{heard} at {at}");
            let sample = playback.next().unwrap();
            playback.next().unwrap();
            if at < end - fade {
                assert!((sample - at as f32 / count as f32).abs() < 1e-6, "{at}");
            }
            if let Some(last) = last {
                assert!((sample - last).abs() < 0.005, "a click at {at}");
            }
            last = Some(sample);
            at = if at + 1 == end { start } else { at + 1 };
        }
        assert_eq!(render(&project, &audio, 0).len(), count, "exports play on");
    }

    #[test]
    fn a_loop_to_the_end_of_processed_speech_stays_smooth() {
        use cueframe_core::{Effects, Preset};
        let mut project = Project::new("Loop");
        let asset = Uuid::new_v4();
        let voice = project.tracks[1].id;
        project
            .insert_clip(voice, Media::Audio, Clip::new(asset, 0, 0, S))
            .unwrap();
        project.tracks[1].effects = Some(Effects::new(Preset::Podcast));
        project.tracks[1].de_ess = 0.5;
        let step = std::f32::consts::TAU * 110.3 / RATE as f32;
        let tone = (0..RATE).map(|i| [0.3 * (i as f32 * step).sin(); 2]);
        let audio = HashMap::from([(asset, Arc::new(Pcm::new(tone.collect())))]);
        let mut mix = Mix::new(&project, &audio, 0, None);
        mix.repeat((201_000, S));
        let mut block = vec![[0.0; 2]; BLOCK];
        let mut heard = Vec::new();
        while heard.len() < RATE as usize * 4 {
            let n = mix.next_block(&mut block);
            assert!(n > 0);
            heard.extend(block[..n].iter().map(|frame| frame[0]));
        }
        let steps = |heard: &[f32]| {
            heard
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .fold(0.0, f32::max)
        };
        // After the chain settles, a seam moves no faster than the tone itself.
        let once = steps(&heard[RATE as usize / 2..RATE as usize - 300]);
        let seams = steps(&heard[RATE as usize / 2..]);
        assert!(seams < once * 1.5, "{seams} against {once}");
    }

    #[test]
    fn clips_sound_where_they_sit_with_their_gain() {
        let (project, audio) = project_with_music(-6.0, 0);
        let out = render(&project, &audio, 0);
        assert_eq!(out.len(), RATE as usize * 3 / 2);
        assert_eq!(out[RATE as usize / 2 - 1], [0.0, 0.0]);
        let level = out[RATE as usize][0];
        assert!((level - 0.5 * gain(-6.0)).abs() < 1e-4, "{level}");
    }

    #[test]
    fn playback_from_the_middle_starts_there() {
        let (project, audio) = project_with_music(0.0, 0);
        let out = render(&project, &audio, S);
        assert_eq!(out.len(), RATE as usize / 2);
        assert!((out[0][0] - 0.5).abs() < 1e-6);
    }

    /// Two takes of `sounds` that touch at 1 s, crossed over the 0.4 s around it.
    fn crossed(
        sounds: [Vec<Frame>; 2],
        shape: cueframe_core::join::Shape,
        speed: f64,
    ) -> (Project, Audio, Uuid) {
        let mut project = Project::new("Crossfade");
        let lane = project.tracks[2].id;
        let mut audio = Audio::new();
        let mut clips = Vec::new();
        for (i, sound) in sounds.into_iter().enumerate() {
            let id = Uuid::new_v4();
            project
                .add_asset(cueframe_core::Asset {
                    id,
                    name: "Take".into(),
                    kind: cueframe_core::AssetKind::Audio,
                    file: format!("{id}.wav"),
                    duration_us: Some(sound.len() as u64 * S / u64::from(RATE)),
                    sound: None,
                })
                .unwrap();
            audio.insert(id, Arc::new(Pcm::new(sound)));
            let source = if i == 0 { 0 } else { S / 2 };
            let mut clip = Clip::new(id, i as u64 * S, source, S);
            clip.speed = speed;
            clips.push(project.insert_clip(lane, Media::Audio, clip).unwrap());
        }
        project
            .apply(cueframe_core::Command::Crossfade {
                track: lane,
                clip: clips[1],
                crossfade: Some(Crossfade {
                    duration_us: 400_000,
                    shape,
                    bend: 0.0,
                }),
            })
            .unwrap();
        (project, audio, lane)
    }

    #[test]
    fn a_crossfade_plays_each_clip_past_the_cut_at_the_expected_weights() {
        use cueframe_core::join::Shape;
        // Each frame holds its place in its source, left and right apart by take.
        let count = RATE as usize * 2;
        let ramp = |i: usize| i as f32 / count as f32;
        for shape in [Shape::Linear, Shape::EqualPower] {
            let sounds = [
                (0..count).map(|i| [ramp(i), 0.0]).collect(),
                (0..count).map(|i| [0.0, ramp(i)]).collect(),
            ];
            let (project, audio, lane) = crossed(sounds, shape, 1.0);
            let out = render(&project, &audio, 0);
            assert_eq!(out.len(), count, "the picture's length is unchanged");
            let (cut, half) = (RATE as usize, RATE as usize / 5);
            assert!((cut - half..cut + half).any(|at| at % BLOCK == 0));
            for (at, [left, right]) in out.iter().enumerate() {
                let part = (at as f32 + 0.5 - (cut - half) as f32) / (2 * half) as f32;
                let part = part.clamp(0.0, 1.0);
                let (a, b) = match shape {
                    Shape::Linear => (1.0 - part, part),
                    Shape::EqualPower => {
                        let turn = part * std::f32::consts::FRAC_PI_2;
                        (turn.cos(), turn.sin())
                    }
                };
                assert!((left - a * ramp(at)).abs() < 1e-5, "{at}");
                let source = (at + RATE as usize / 2).saturating_sub(cut);
                assert!((right - b * ramp(source)).abs() < 1e-5, "{at}");
            }
            // Starting inside the crossfade, and an export, give the same samples.
            assert_eq!(
                render(&project, &audio, 950_000),
                out[to_frames(950_000) as usize..]
            );
            let progress = crate::jobs::Progress::default();
            let wav = mix_wav(&project, &audio, None, (0, 2 * S), &progress).unwrap();
            let saved: Vec<f32> = wav[44..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| f32::from_le_bytes(*bytes))
                .collect();
            assert_eq!(saved, out.as_flattened());
            assert_eq!(project.splices(project.track(lane).unwrap()).len(), 1);
        }
    }

    #[test]
    fn a_crossfade_on_a_scene_boundary_fades_once_at_any_speed() {
        use cueframe_core::join::Shape;
        for speed in [1.0, 1.25, 0.8] {
            let steady = vec![[0.25; 2]; RATE as usize * 2];
            let (mut project, audio, _) = crossed([steady.clone(), steady], Shape::Linear, speed);
            for (start_us, end_us) in [(0, S), (S, 2 * S)] {
                let scene = cueframe_core::Command::AddScene {
                    name: "Scene".into(),
                    start_us,
                    end_us,
                    id: None,
                };
                let scene = project.apply(scene).unwrap().created[0];
                if start_us > 0 {
                    let transition = cueframe_core::transition::Transition {
                        kind: cueframe_core::transition::Kind::Dissolve,
                        duration_us: 400_000,
                        audio: true,
                    };
                    project
                        .apply(cueframe_core::Command::SceneTransition {
                            scene,
                            transition: Some(transition),
                        })
                        .unwrap();
                }
            }
            assert!(project.transitions()[0].audio);
            for [l, r] in render(&project, &audio, 0) {
                assert!(
                    (l - 0.25).abs() < 1e-4 && (r - 0.25).abs() < 1e-4,
                    "{l} {speed}"
                );
            }
        }
    }

    #[test]
    fn pan_follows_the_source_when_seeking() {
        use cueframe_core::GainPoint;
        let (mut project, audio) = project_with_music(0.0, 0);
        project.tracks[2].clips[0].curves.insert(
            Parameter::Pan,
            vec![
                GainPoint {
                    bend: 0.0,
                    source_us: 0,
                    level: 0.0,
                },
                GainPoint {
                    bend: 0.0,
                    source_us: S,
                    level: 1.0,
                },
            ],
        );
        assert_eq!(render(&project, &audio, 3 * S / 4)[0], [0.5, 0.25]);
        assert_eq!(render(&project, &audio, 5 * S / 4)[0], [0.25, 0.5]);
    }

    #[test]
    fn settings_changed_while_playing_settle_to_the_exported_sound() {
        use cueframe_core::{Effects, Preset, devices::Utility};
        let mut project = Project::new("Live");
        let voice = project.tracks[1].id;
        let asset = Uuid::new_v4();
        project
            .insert_clip(voice, Media::Audio, Clip::new(asset, 0, 0, 4 * S))
            .unwrap();
        project.tracks[1].effects = Some(Effects::new(Preset::Podcast));
        let step = std::f32::consts::TAU * 330.0 / RATE as f32;
        let sound = (0..RATE * 4).map(|i| [0.2 * (i as f32 * step).sin(); 2]);
        let audio = HashMap::from([(asset, Arc::new(Pcm::new(sound.collect())))]);
        let mut mix = Mix::new(&project, &audio, 0, None);
        let live = mix.live();
        let mut block = vec![[0.0; 2]; BLOCK];
        let mut heard = Vec::new();
        let mut play = |mix: &mut Mix, until: usize| {
            while heard.len() < until {
                let n = mix.next_block(&mut block);
                assert!(n > 0);
                heard.extend_from_slice(&block[..n]);
            }
        };
        play(&mut mix, RATE as usize);
        let lane = &mut project.tracks[1];
        lane.gain_db = -6.0;
        let effects = lane.effects.as_mut().unwrap();
        let mut equalizer = effects.equalizer();
        equalizer.bands[2].gain_db = 9.0;
        effects.devices.equalizer = Some(equalizer);
        assert!(live.send(lane));
        play(&mut mix, RATE as usize * 3);
        // A device the running mix does not have needs a new one, as does a neutral tone chain.
        let effects = project.tracks[1].effects.as_mut().unwrap();
        effects.toggle(cueframe_core::Stage::Utility);
        effects.devices.utility = Some(Utility {
            width: 0.0,
            ..Utility::NEUTRAL
        });
        assert!(!live.send(&project.tracks[1]));
        project.tracks[1].effects.as_mut().unwrap().devices.utility = None;

        let jump = heard.windows(2).map(|pair| (pair[1][0] - pair[0][0]).abs());
        assert!(jump.fold(0.0, f32::max) < 0.05, "no click");
        let exported = render(&project, &audio, 0);
        let end = heard.len();
        let power = |frames: &[Frame]| frames.iter().map(|f| f[0] * f[0]).sum::<f32>();
        let (live, export) = (
            power(&heard[end - RATE as usize..]),
            power(&exported[end - RATE as usize..end]),
        );
        assert!((live / export - 1.0).abs() < 0.01, "{live} {export}");
    }

    #[test]
    fn bypassed_curves_sound_as_if_they_were_never_drawn() {
        let (mut project, audio) = project_with_music(0.0, 0);
        let plain = render(&project, &audio, 0);
        let (track, clip) = (project.tracks[2].id, project.tracks[2].clips[0].id);
        for parameter in [Parameter::Volume, Parameter::Pan] {
            let points = vec![cueframe_core::GainPoint {
                source_us: 0,
                level: 0.2,
                bend: 0.0,
            }];
            project
                .apply(cueframe_core::Command::Automation {
                    track,
                    clip,
                    parameter,
                    points,
                })
                .unwrap();
        }
        assert_ne!(render(&project, &audio, 0), plain);
        for parameter in [Parameter::Volume, Parameter::Pan] {
            project
                .apply(cueframe_core::Command::AutomationBypass {
                    track,
                    clip,
                    parameter,
                    bypassed: true,
                })
                .unwrap();
        }
        assert_eq!(render(&project, &audio, 0), plain);
    }

    #[test]
    fn preset_knobs_and_bends_change_the_render_without_replacing_the_preset() {
        use cueframe_core::{Effects, GainPoint, Preset};
        let mut project = Project::new("Preset mix");
        let asset = Uuid::new_v4();
        let track = project.tracks[1].id;
        project
            .insert_clip(track, Media::Audio, Clip::new(asset, 0, 0, S))
            .unwrap();
        let samples = (0..RATE)
            .map(|index| [0.2 * (index as f32 * std::f32::consts::TAU / 6.0).sin(); 2])
            .collect();
        let audio = HashMap::from([(asset, Arc::new(Pcm::new(samples)))]);
        let effects = Effects::new(Preset::Podcast);
        project.tracks[1].effects = Some(effects.clone());
        let plain = render(&project, &audio, 0);
        project
            .apply(cueframe_core::Command::Tone {
                track,
                tone: Tone {
                    air: 1.0,
                    ..Tone::default()
                },
            })
            .unwrap();
        let bright = render(&project, &audio, 0);
        assert_ne!(plain, bright);
        project.tracks[1].clips[0].curves.insert(
            Parameter::Air,
            vec![
                GainPoint {
                    source_us: 0,
                    level: 0.0,
                    bend: 0.0,
                },
                GainPoint {
                    source_us: S,
                    level: 1.0,
                    bend: 0.0,
                },
            ],
        );
        let linear = render(&project, &audio, 0);
        project.tracks[1].clips[0]
            .curves
            .get_mut(&Parameter::Air)
            .unwrap()[0]
            .bend = 0.8;
        let curved = render(&project, &audio, 0);
        assert_ne!(linear, curved);
        assert_eq!(project.tracks[1].effects, Some(effects));
        assert_eq!(
            curved,
            mix_frames(
                &project,
                &audio,
                None,
                (0, S),
                &crate::jobs::Progress::default()
            )
            .unwrap()
        );
    }

    #[test]
    fn drawn_voice_controls_match_static_settings_and_export() {
        use cueframe_core::GainPoint;
        let mut project = Project::new("Voice");
        let asset = Uuid::new_v4();
        project
            .insert_clip(
                project.tracks[1].id,
                Media::Audio,
                Clip::new(asset, 0, 0, S),
            )
            .unwrap();
        let samples = (0..RATE)
            .map(|index| [0.2 * (index as f32 * std::f32::consts::TAU / 6.0).sin(); 2])
            .collect();
        let audio = HashMap::from([(asset, Arc::new(Pcm::new(samples)))]);
        let mut reference = project.clone();
        reference.tracks[1].tone = Tone {
            warmth: 0.5,
            clarity: 0.5,
            air: 0.5,
            evenness: 0.75,
        };
        reference.tracks[1].de_ess = 0.75;
        for parameter in [
            Parameter::Warmth,
            Parameter::Clarity,
            Parameter::Air,
            Parameter::Evenness,
            Parameter::DeEss,
        ] {
            project.tracks[1].clips[0].curves.insert(
                parameter,
                vec![
                    GainPoint {
                        bend: 0.0,
                        source_us: 0,
                        level: 0.75,
                    },
                    GainPoint {
                        bend: 0.0,
                        source_us: S,
                        level: 0.75,
                    },
                ],
            );
        }
        let steady = render(&project, &audio, 0);
        assert_eq!(steady, render(&reference, &audio, 0));
        for points in project.tracks[1].clips[0].curves.values_mut() {
            points[1].level = 0.0;
        }
        let drawn = render(&project, &audio, 0);
        assert_ne!(steady, drawn);
        let exported = mix_frames(
            &project,
            &audio,
            None,
            (0, S),
            &crate::jobs::Progress::default(),
        )
        .unwrap();
        assert_eq!(drawn, exported);
    }

    #[test]
    fn cutting_moving_and_seeking_inside_drawn_fades_preserves_the_sound() {
        use cueframe_core::GainPoint;
        let (mut project, audio) = project_with_music(0.0, 0);
        let lane = &project.tracks[2];
        let (track, clip) = (lane.id, lane.clips[0].id);
        project
            .apply(cueframe_core::Command::Automation {
                parameter: cueframe_core::Parameter::Volume,
                track,
                clip,
                points: vec![
                    GainPoint {
                        bend: 0.0,
                        source_us: 0,
                        level: 0.0,
                    },
                    GainPoint {
                        bend: 0.0,
                        source_us: S / 2,
                        level: 1.0,
                    },
                    GainPoint {
                        bend: 0.0,
                        source_us: S,
                        level: 0.0,
                    },
                ],
            })
            .unwrap();
        let before = render(&project, &audio, 0);
        let cut = 3 * S / 4;
        let right = project.split_clip(track, clip, cut).unwrap();
        assert_eq!(before, render(&project, &audio, 0));
        project.move_clip(track, right, track, 2 * S).unwrap();
        let moved = render(&project, &audio, 2 * S);
        assert!((moved[0][0] - 0.25).abs() < 1e-5);
        assert_eq!(moved, &before[to_frames(cut) as usize..]);
    }

    #[test]
    fn a_bent_fade_out_changes_only_the_end_of_the_exported_sound() {
        use cueframe_core::fade::{Edge, Fade};
        let (mut project, audio) = project_with_music(0.0, 0);
        let lane = &project.tracks[2];
        let (track, clip) = (lane.id, lane.clips[0].id);
        let plain = render(&project, &audio, 0);
        let fade = Fade {
            length_us: S / 4,
            bend: 0.5,
        };
        let points = lane.clips[0].with_fade(Edge::Out, fade).unwrap();
        project
            .apply(cueframe_core::Command::Automation {
                parameter: cueframe_core::Parameter::Volume,
                track,
                clip,
                points,
            })
            .unwrap();
        let faded = render(&project, &audio, 0);
        // The clip plays from 0.5 to 1.5 s.
        let start = to_frames(5 * S / 4) as usize;
        assert_eq!(faded[..start], plain[..start]);
        let middle = to_frames(11 * S / 8) as usize;
        let level = faded[middle][0] / plain[middle][0];
        assert!((level - 0.25).abs() < 2e-3, "{level}");
        assert!(faded[to_frames(3 * S / 2) as usize - 1][0].abs() < 1e-3);
    }

    #[test]
    fn fades_ramp_and_muted_tracks_are_silent() {
        let (mut project, audio) = project_with_music(0.0, S / 2);
        let out = render(&project, &audio, 0);
        let quarter = out[RATE as usize / 2 + RATE as usize / 4][0];
        assert!((quarter - 0.25).abs() < 1e-3, "{quarter}");
        project.tracks[2].muted = true;
        assert!(render(&project, &audio, 0).iter().all(|f| *f == [0.0, 0.0]));
    }

    #[test]
    fn solo_playback_matches_export_and_leaves_other_mutes_intact() {
        let (mut project, audio) = project_with_music(0.0, 0);
        let source = project.tracks[2].clips[0].asset_id;
        let voice = project.tracks[1].id;
        project.tracks[1].gain_db = -6.0;
        project.tracks[1].tone.warmth = 0.6;
        project.tracks[3].muted = true;
        project
            .insert_clip(voice, Media::Audio, Clip::new(source, 0, 0, S))
            .unwrap();
        let original = project.clone();
        let samples: Vec<_> =
            Playback::new(Mix::new(&project, &audio, 0, Some(voice)), Clock::default()).collect();
        assert!(samples.iter().any(|sample| sample.abs() > 0.001));
        let mut isolated = project.clone();
        isolated.tracks[2].muted = true;
        let expected: Vec<_> = render(&isolated, &audio, 0).into_iter().flatten().collect();
        assert_eq!(samples, expected);
        let path = std::env::temp_dir().join(format!("solo-{}.wav", Uuid::new_v4()));
        export(
            &project,
            &audio,
            &path,
            Some(voice),
            &crate::jobs::Progress::default(),
        )
        .unwrap();
        let output: Vec<_> = hound::WavReader::open(&path)
            .unwrap()
            .into_samples::<f32>()
            .map(Result::unwrap)
            .collect();
        std::fs::remove_file(path).unwrap();
        assert_eq!(samples, output);
        let full = render(&project, &audio, 0);
        assert!((full.last().unwrap()[0] - 0.5).abs() < 0.001);
        assert_eq!(project, original);
    }

    #[test]
    fn live_meter_taps_are_transparent_and_respect_monitoring() {
        let (mut project, audio) = project_with_music(0., 0);
        let mut monitored = Mix::new(&project, &audio, S / 2, None);
        let mut levels = monitored.meters();
        let mut samples = vec![[0.; 2]; BLOCK];
        let count = nice_assert_no_alloc::assert_no_alloc(|| monitored.next_block(&mut samples));
        levels.refresh();
        assert_eq!(&samples[..count], &render(&project, &audio, S / 2)[..count]);
        assert_eq!(levels.master.current, [0.5, 0.5]);
        let music = project.tracks[2].id;
        let mut solo = Mix::new(&project, &audio, S / 2, Some(music));
        assert_eq!(solo.meters().tracks.len(), 1);
        project.tracks[2].muted = true;
        let mut muted = Mix::new(&project, &audio, S / 2, Some(music));
        let mut levels = muted.meters();
        muted.next_block(&mut samples);
        levels.refresh();
        assert_eq!(levels.master.current, [0., 0.]);
        assert!(levels.tracks.is_empty());
    }

    #[test]
    fn persisted_bypass_and_monitor_comparison_are_independent() {
        use cueframe_core::{Effects, Preset, Stage};
        let (mut project, audio) = project_with_music(6., 0);
        let music = project.tracks[2].id;
        let dry = render(&project, &audio, 0);
        let mut settings = Effects::new(Preset::MusicBed);
        project.tracks[2].effects = Some(settings.clone());
        let wet = render(&project, &audio, 0);
        assert_ne!(wet, dry);
        let mut monitor = Mix::monitor(&project, &audio, 0, None, Some(music));
        let mut samples = vec![[0.; 2]; BLOCK];
        let n = monitor.next_block(&mut samples);
        assert_eq!(&samples[..n], &dry[..n]);
        assert_eq!(render(&project, &audio, 0), wet);
        for stage in Stage::ALL.into_iter().filter(|stage| !stage.added()) {
            settings.toggle(stage);
        }
        project.tracks[2].effects = Some(settings);
        assert_eq!(render(&project, &audio, 0), dry);
    }

    #[test]
    fn a_tail_crosses_clips_stops_with_the_cut_and_never_leaks() {
        use cueframe_core::devices::Delay;
        use cueframe_core::{Effects, Preset, Stage};
        // Half a second of sound, a second of nothing, then a silent clip that ends the cut.
        let mut project = Project::new("Space");
        let music = project.tracks[2].id;
        let (loud, quiet) = (Uuid::new_v4(), Uuid::new_v4());
        let pcm = |level: f32| {
            let wave = |i| level * (i as f32 * 0.06).sin();
            Arc::new(Pcm::new((0..RATE).map(|i| [wave(i); 2]).collect()))
        };
        let audio = HashMap::from([(loud, pcm(0.4)), (quiet, pcm(0.0))]);
        for clip in [
            Clip::new(loud, 0, 0, S / 2),
            Clip::new(quiet, 3 * S / 2, 0, S / 2),
        ] {
            project.insert_clip(music, Media::Audio, clip).unwrap();
        }
        let mut effects = Effects::new(Preset::MusicBed);
        for stage in Stage::ALL {
            effects.toggle(stage);
        }
        effects.remove(Stage::Utility);
        effects.remove(Stage::Reverb);
        project.tracks[2].effects = Some(effects.clone());
        let time_ms = 700.0;
        effects.devices.delay = Some(Delay {
            time_ms,
            feedback: 0.8,
            damping_hz: 20_000.0,
            mix: 0.5,
            ping_pong: false,
        });
        project.tracks[2].effects = Some(effects.clone());
        let out = render(&project, &audio, 0);
        assert_eq!(
            out.len() as u64,
            to_frames(project.duration_us()),
            "no longer"
        );
        let loudest = |from: f32, to: f32| {
            let range = (from * RATE as f32) as usize..(to * RATE as f32) as usize;
            out[range].iter().fold(0.0_f32, |m, f| m.max(f[0].abs()))
        };
        assert!(loudest(0.55, 0.65) < 1e-3, "between the sound and its echo");
        assert!(loudest(0.71, 1.15) > 0.05, "over the gap");
        assert!(loudest(1.55, 1.9) > 0.03, "into the next clip");
        assert!(out.last().unwrap()[0].abs() < 1e-3, "ends without a click");
        let progress = crate::jobs::Progress::default();
        let whole = (0, project.duration_us());
        assert_eq!(
            mix_frames(&project, &audio, None, whole, &progress).unwrap(),
            out
        );
        // Starting anywhere, any number of times, starts with nothing ringing.
        let from = render(&project, &audio, S);
        assert_eq!(from[0], [0.0; 2]);
        assert_eq!(render(&project, &audio, S), from);
        effects.toggle(Stage::Delay);
        project.tracks[2].effects = Some(effects);
        let bypassed = render(&project, &audio, 0);
        let silent = vec![[0.0; 2]; RATE as usize];
        assert_eq!(bypassed[RATE as usize..], silent);
    }

    #[test]
    fn presets_and_their_order_sound_the_same_live_and_exported() {
        use cueframe_core::{Command, Effects, Preset, Stage};
        let (mut project, audio) = project_with_music(6.0, 0);
        let music = project.tracks[2].id;
        let plain = render(&project, &audio, 0);
        let mut effects = Effects::new(Preset::MusicBed);
        project
            .apply(Command::TrackEffects {
                track: music,
                effects: Some(effects.clone()),
            })
            .unwrap();
        let shaped = render(&project, &audio, 0);
        assert_ne!(plain, shaped, "the preset changes the sound");
        let peak = shaped.iter().flatten().fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak < 0.95, "the limiter holds a hot clip down: {peak}");
        let progress = crate::jobs::Progress::default();
        let exported = mix_frames(
            &project,
            &audio,
            None,
            (0, project.duration_us()),
            &progress,
        );
        assert_eq!(exported.unwrap(), shaped);

        effects.order = vec![Stage::Limiter, Stage::Compressor];
        project
            .apply(Command::TrackEffects {
                track: music,
                effects: Some(effects.clone()),
            })
            .unwrap();
        let reordered = render(&project, &audio, 0);
        assert_ne!(reordered, shaped, "the order is heard");

        let before = project.clone();
        effects.order = vec![Stage::Limiter, Stage::Limiter];
        assert!(
            project
                .apply(Command::TrackEffects {
                    track: music,
                    effects: Some(effects),
                })
                .is_err()
        );
        assert_eq!(project, before, "a bad chain keeps the prior sound");
        assert_eq!(render(&project, &audio, 0), reordered);
        let video = project.tracks[0].id;
        assert!(
            project
                .apply(Command::TrackEffects {
                    track: video,
                    effects: Some(Effects::new(Preset::Clean)),
                })
                .is_err()
        );
    }

    #[test]
    fn faster_clips_read_their_source_faster_and_end_sooner() {
        let mut project = Project::new("Speed");
        let music = project.tracks[2].id;
        let asset = Uuid::new_v4();
        let ramp: Vec<Frame> = (0..RATE).map(|i| [i as f32 / RATE as f32; 2]).collect();
        let audio = HashMap::from([(asset, Arc::new(Pcm::new(ramp)))]);
        let clip = project
            .insert_clip(music, Media::Audio, Clip::new(asset, 0, 0, S))
            .unwrap();
        project
            .apply(cueframe_core::Command::ClipSpeed {
                track: music,
                clip,
                speed: 2.0,
            })
            .unwrap();
        let out = render(&project, &audio, 0);
        assert_eq!(out.len(), RATE as usize / 2);
        let at = RATE as usize / 4;
        assert!((out[at][0] - 0.5).abs() < 1e-4, "{}", out[at][0]);
        project
            .apply(cueframe_core::Command::ClipSpeed {
                track: music,
                clip,
                speed: 0.5,
            })
            .unwrap();
        let slow = render(&project, &audio, 0);
        assert_eq!(slow.len(), RATE as usize * 2);
        // Halfway between source frames is the average of the two.
        let between = slow[2 * 1001 + 1][0];
        assert!((between - 1001.5 / RATE as f32).abs() < 1e-5, "{between}");
    }

    #[test]
    fn a_canceled_export_leaves_no_file() {
        let (project, audio) = project_with_music(0.0, 0);
        let path = std::env::temp_dir().join(format!("canceled-{}.wav", Uuid::new_v4()));
        let progress = crate::jobs::Progress::default();
        progress.cancel();
        assert!(export(&project, &audio, &path, None, &progress).is_err());
        assert!(!path.exists());
        assert!(!path.with_extension("wav.part").exists());
    }

    #[test]
    fn retake_with_music_matches_the_preview_sample_for_sample() {
        let mut project = crate::desk::finished_cut();
        let track = &project.tracks[1];
        let original = track.clips[0].clone();
        let mut selection = cueframe_core::retake::Sentence::whole(
            cueframe_core::ClipAt {
                track: track.id,
                clip: original.id,
            },
            original,
        );
        selection.start_us = 2 * S;
        selection.end_us = 3 * S;
        let mut asset = project
            .asset(project.tracks[1].clips[0].asset_id)
            .unwrap()
            .clone();
        asset.id = Uuid::new_v4();
        asset.file = "alternate.wav".into();
        asset.duration_us = Some(1_050_000);
        let audio = HashMap::from([
            (
                asset.id,
                Arc::new(Pcm::new(vec![[0.25, -0.25]; RATE as usize * 2])),
            ),
            (
                project.tracks[2].clips[0].asset_id,
                Arc::new(Pcm::new(vec![[0.05, 0.05]; RATE as usize * 6])),
            ),
        ]);
        project
            .replace_sentence(
                &selection.fit(S),
                asset,
                cueframe_core::Performance::from_text("Look north."),
                "Ryan".into(),
                cueframe_core::TurnTiming::Keep,
            )
            .unwrap();
        let preview: Vec<_> = Playback::new(Mix::new(&project, &audio, S, None), Clock::default())
            .take(6 * RATE as usize)
            .collect();
        let exported = mix_frames(
            &project,
            &audio,
            None,
            (S, 4 * S),
            &crate::jobs::Progress::default(),
        )
        .unwrap();
        assert!(preview.iter().any(|&sample| sample > 0.1));
        assert_eq!(preview, exported.into_iter().flatten().collect::<Vec<_>>());
    }

    #[test]
    fn exports_are_float_wavs() {
        let header = wav_header(800);
        assert_eq!(&header[..4], b"RIFF");
        assert_eq!(header.len(), 44);
        assert_eq!(u32::from_le_bytes(header[24..28].try_into().unwrap()), RATE);
    }

    #[test]
    fn music_ducks_once_under_overlapping_voices_recovers_and_matches_export() {
        let mut project = Project::new("Ducking");
        let (voice, music, recording) = (
            project.tracks[1].id,
            project.tracks[2].id,
            project.tracks[3].id,
        );
        assert_eq!(project.tracks[3].kind, TrackKind::Recording);
        let (bed, speech) = (Uuid::new_v4(), Uuid::new_v4());
        let audio = HashMap::from([
            (bed, Arc::new(Pcm::new(vec![[0.1, 0.1]; RATE as usize * 6]))),
            (
                speech,
                Arc::new(Pcm::new(vec![[0.3, -0.3]; RATE as usize * 2])),
            ),
        ]);
        project
            .insert_clip(music, Media::Audio, Clip::new(bed, 0, 0, 6 * S))
            .unwrap();
        // Narration 0.5–2 s, the recording overlapping 1–2.5 s, a pause, narration 4–5 s.
        for (track, start, len) in [
            (voice, S / 2, 3 * S / 2),
            (recording, S, 3 * S / 2),
            (voice, 4 * S, S),
        ] {
            project
                .insert_clip(track, Media::Audio, Clip::new(speech, start, 0, len))
                .unwrap();
        }
        project
            .apply(cueframe_core::Command::Ducking {
                track: music,
                duck_db: Some(-12.0),
            })
            .unwrap();
        let music_gain = |project: &Project, at: Micros| {
            let mix = Mix::new(project, &audio, 0, None);
            let track = mix.tracks.iter().find(|t| t.duck_db.is_some()).unwrap();
            track.duck_at(to_frames(at))
        };
        let low = gain(-12.0);
        for at in [3 * S / 2, 9 * S / 5, 22 * S / 10] {
            let g = music_gain(&project, at);
            assert!(
                (g - low).abs() < 1e-3,
                "one voice or two, the same dip at {at}: {g}"
            );
        }
        assert!(
            music_gain(&project, 39 * S / 10) > 0.95,
            "recovers in the pause"
        );
        assert!(
            (music_gain(&project, S / 4) - 1.0).abs() < 1e-6,
            "full before anyone speaks"
        );

        // A muted voice never ducks: mute the recording and music is back up soon after 2 s.
        let mut muted = project.clone();
        muted.tracks[3].muted = true;
        let (after, without) = (
            music_gain(&project, 32 * S / 10),
            music_gain(&muted, 32 * S / 10),
        );
        assert!(
            without > 0.95 && after < without - 0.05,
            "{after} vs {without}"
        );

        // The music as heard is the mix less the voices alone (their tone chains start fresh at
        // each playback start, so compare the music, which is what ducking changes).
        let music_from = |from: Micros| -> Vec<f32> {
            let mut voices = project.clone();
            voices.tracks[2].muted = true;
            let (all, voices) = (
                render(&project, &audio, from),
                render(&voices, &audio, from),
            );
            all.iter().zip(&voices).map(|(a, v)| a[0] - v[0]).collect()
        };
        let all = music_from(0);
        // Playback from any point hears the same ducked music export writes there.
        let from = 1_700_000;
        let tail = music_from(from);
        let offset = to_frames(from) as usize;
        let worst = tail
            .iter()
            .zip(&all[offset..])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1e-6, "{worst}");
        let sample = |at: Micros| all[to_frames(at) as usize];
        let (under, pause) = (sample(3 * S / 2), sample(39 * S / 10));
        assert!(under < pause * 0.4, "{under} vs {pause}");
    }

    #[test]
    fn scene_transitions_fade_only_the_sound_that_meets_the_boundary() {
        use cueframe_core::Command;
        use cueframe_core::transition::{Kind, Transition};
        let (mut project, mut audio) = project_with_music(0.0, 0);
        let music = project.tracks[2].id;
        let source = project.tracks[2].clips[0].asset_id;
        // Music 0.5–1.5 s, then another clip 1.5–2.5 s; a bed on the recording track throughout.
        project
            .insert_clip(music, Media::Audio, Clip::new(source, 3 * S / 2, 0, S))
            .unwrap();
        let bed = project
            .apply(Command::AddTrack {
                kind: TrackKind::Music,
                name: "Bed".into(),
                id: None,
            })
            .unwrap()
            .created[0];
        let long = Uuid::new_v4();
        audio.insert(
            long,
            Arc::new(Pcm::new(vec![[0.5, 0.5]; RATE as usize * 3])),
        );
        project
            .insert_clip(bed, Media::Audio, Clip::new(long, 0, 0, 5 * S / 2))
            .unwrap();
        let bed = project.tracks.iter().position(|t| t.id == bed).unwrap();
        let scene = |project: &mut Project, start, end| {
            project
                .apply(Command::AddScene {
                    name: "S".into(),
                    start_us: start,
                    end_us: end,
                    id: None,
                })
                .unwrap()
                .created[0]
        };
        scene(&mut project, 0, 3 * S / 2);
        let second = scene(&mut project, 3 * S / 2, 5 * S / 2);
        let fade = |audio| Command::SceneTransition {
            scene: second,
            transition: Some(Transition {
                kind: Kind::Dissolve,
                duration_us: 4 * S / 10,
                audio,
            }),
        };
        let music_at = |project: &Project, at: Micros| {
            let mut solo = project.clone();
            solo.tracks[bed].muted = true;
            render(&solo, &audio, 0)[to_frames(at) as usize][0]
        };
        project.apply(fade(false)).unwrap();
        assert!(
            (music_at(&project, 14 * S / 10) - 0.5).abs() < 1e-4,
            "no sound fade asked"
        );
        project.apply(fade(true)).unwrap();
        // Half way through the 0.2 s fade out, and just past the boundary as the next fades in.
        assert!((music_at(&project, 14 * S / 10) - 0.25).abs() < 1e-3);
        assert!(music_at(&project, 3 * S / 2) < 1e-3);
        assert!(
            (music_at(&project, S) - 0.5).abs() < 1e-4,
            "outside the window"
        );
        // The bed runs through the boundary, so it never dips.
        let mut bed_only = project.clone();
        bed_only.tracks[2].muted = true;
        let bed_mix = render(&bed_only, &audio, 0);
        assert!((bed_mix[to_frames(3 * S / 2) as usize][0] - 0.5).abs() < 1e-4);
        // Playback from inside the fade hears what export writes.
        let from = 7 * S / 5;
        let mut voices_off = project.clone();
        voices_off.tracks[3].muted = true;
        let all = render(&voices_off, &audio, 0);
        assert_eq!(
            render(&voices_off, &audio, from)[..],
            all[to_frames(from) as usize..]
        );
    }
}
