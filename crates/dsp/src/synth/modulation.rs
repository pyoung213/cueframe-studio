use super::Patch;
use crate::modulation::{AdsrTimes, LfoShape, Rate, Route};

pub const MOD_ENVELOPES: usize = 2;
pub const LFOS: usize = 2;
pub const MOD_SLOTS: usize = 4;
pub const ROUTES_PER_SOURCE: usize = 2;
pub const MOD_SMOOTHING_MS: f32 = 5.0;
pub const PITCH_RANGE_SEMITONES: f64 = 120.0;
pub const PHASE_RANGE_CYCLES: f64 = 1.0;
pub const CUTOFF_RANGE_OCTAVES: f64 = 10.0;
pub const LFO_RATE_RANGE_OCTAVES: f64 = 12.0;
pub const KEY_TRACK_CENTRE: f32 = 60.0;
pub const KEY_TRACK_SPAN: f32 = 60.0;
pub const DEFAULT_TEMPO_BPM: f64 = 120.0;

pub(super) const SOURCES: usize = 9;
pub(super) const DESTINATIONS: usize = 25;
pub(super) const ROUTES: usize = (MOD_ENVELOPES + LFOS + MOD_SLOTS) * ROUTES_PER_SOURCE;

pub(super) const MOD_ENVELOPE: usize = 0;
pub(super) const LFO: usize = 2;
pub(super) const VELOCITY: usize = 4;
pub(super) const MOD_WHEEL: usize = 5;
pub(super) const KEY_TRACK: usize = 6;
pub(super) const AMP_ENVELOPE: usize = 7;

pub(super) const VOLUME: usize = 0;
pub(super) const PITCH: usize = 3;
pub(super) const PHASE: usize = 6;
pub(super) const PAN: usize = 9;
pub(super) const CUTOFF: usize = 12;
pub(super) const RESONANCE: usize = 15;
pub(super) const MIX: usize = 18;
pub(super) const LFO_RATE: usize = 21;
pub(super) const LFO_GAIN: usize = 23;

pub(super) type Modulation = [f32; DESTINATIONS];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    A,
    B,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Volume(Target),
    Pitch(Target),
    Phase(Target),
    Pan(Target),
    Cutoff(Target),
    Resonance(Target),
    Mix(Target),
    LfoRate(usize),
    LfoGain(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModSource {
    Velocity,
    ModWheel,
    KeyTrack,
    AmpEnvelope(usize),
    ModEnvelope(usize),
    Lfo(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModRoute {
    pub destination: Option<Destination>,
    pub amount: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModEnvelopePatch {
    pub times: AdsrTimes,
    pub routes: [ModRoute; ROUTES_PER_SOURCE],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LfoPatch {
    pub shape: LfoShape,
    pub rate: Rate,
    pub gain: f32,
    pub offset: f32,
    pub free: bool,
    pub routes: [ModRoute; ROUTES_PER_SOURCE],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModSlotPatch {
    pub source: Option<ModSource>,
    pub routes: [ModRoute; ROUTES_PER_SOURCE],
}

impl ModRoute {
    pub const NONE: Self = Self {
        destination: None,
        amount: 0.0,
    };
}

impl ModEnvelopePatch {
    pub const DEFAULT: Self = Self {
        times: AdsrTimes {
            attack_ms: 0.0,
            decay_ms: 0.0,
            sustain: 1.0,
            release_ms: 0.0,
        },
        routes: [ModRoute::NONE; ROUTES_PER_SOURCE],
    };
}

impl LfoPatch {
    pub const DEFAULT: Self = Self {
        shape: LfoShape::Sine,
        rate: Rate::Hz(1.0),
        gain: 1.0,
        offset: 0.0,
        free: false,
        routes: [ModRoute::NONE; ROUTES_PER_SOURCE],
    };
}

impl ModSlotPatch {
    pub const DEFAULT: Self = Self {
        source: None,
        routes: [ModRoute::NONE; ROUTES_PER_SOURCE],
    };
}

impl Destination {
    fn index(self) -> Option<usize> {
        let (kind, target) = match self {
            Self::Volume(target) => (VOLUME, target),
            Self::Pitch(target) => (PITCH, target),
            Self::Phase(target) => (PHASE, target),
            Self::Pan(target) => (PAN, target),
            Self::Cutoff(target) => (CUTOFF, target),
            Self::Resonance(target) => (RESONANCE, target),
            Self::Mix(target) => (MIX, target),
            Self::LfoRate(lfo) => return (lfo < LFOS).then_some(LFO_RATE + lfo),
            Self::LfoGain(lfo) => return (lfo < LFOS).then_some(LFO_GAIN + lfo),
        };
        Some(kind + target as usize)
    }
}

impl ModSource {
    fn index(self) -> Option<usize> {
        match self {
            Self::ModEnvelope(envelope) if envelope < MOD_ENVELOPES => {
                Some(MOD_ENVELOPE + envelope)
            }
            Self::Lfo(lfo) if lfo < LFOS => Some(LFO + lfo),
            Self::Velocity => Some(VELOCITY),
            Self::ModWheel => Some(MOD_WHEEL),
            Self::KeyTrack => Some(KEY_TRACK),
            Self::AmpEnvelope(part) if part < 2 => Some(AMP_ENVELOPE + part),
            _ => None,
        }
    }
}

pub(super) fn bounded(amount: f32) -> f32 {
    amount.clamp(-1.0, 1.0)
}

pub(super) fn part_amount(modulation: &Modulation, kind: usize, part: usize) -> f32 {
    bounded(modulation[kind + part] + modulation[kind + Target::Both as usize])
}

pub(super) fn routes(patch: &Patch) -> [Option<Route>; ROUTES] {
    let [first, second] = &patch.mod_envelopes;
    let [first_lfo, second_lfo] = &patch.lfos;
    let [a, b, c, d] = &patch.mod_slots;
    let owners = [
        (Some(MOD_ENVELOPE), first.routes),
        (Some(MOD_ENVELOPE + 1), second.routes),
        (Some(LFO), first_lfo.routes),
        (Some(LFO + 1), second_lfo.routes),
        (a.source.and_then(ModSource::index), a.routes),
        (b.source.and_then(ModSource::index), b.routes),
        (c.source.and_then(ModSource::index), c.routes),
        (d.source.and_then(ModSource::index), d.routes),
    ];
    std::array::from_fn(|slot| {
        let (source, routes) = owners[slot / ROUTES_PER_SOURCE];
        let route = routes[slot % ROUTES_PER_SOURCE];
        Some(Route {
            source: source?,
            destination: route.destination?.index()?,
            amount: route.amount,
        })
    })
}

pub(super) fn scaled_rate(rate: Rate, octaves: f64) -> Rate {
    let scale = octaves.exp2();
    match rate {
        Rate::Hz(hz) => Rate::Hz((f64::from(hz) * scale) as f32),
        Rate::Beats(beats) => Rate::Beats(beats / scale),
    }
}
