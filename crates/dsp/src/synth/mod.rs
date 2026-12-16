pub mod effects;
mod modulation;
mod source;
mod unit;

pub use crate::modulation::{LfoShape, Rate};
pub use modulation::{
    CUTOFF_RANGE_OCTAVES, DEFAULT_TEMPO_BPM, Destination, KEY_TRACK_CENTRE, KEY_TRACK_SPAN,
    LFO_RATE_RANGE_OCTAVES, LFOS, LfoPatch, MOD_ENVELOPES, MOD_SLOTS, MOD_SMOOTHING_MS,
    ModEnvelopePatch, ModRoute, ModSlotPatch, ModSource, PHASE_RANGE_CYCLES, PITCH_RANGE_SEMITONES,
    ROUTES_PER_SOURCE, Target,
};
pub use source::{Source, Waveform};

use crate::filter::ladder::{Ladder, Tap};
use crate::modulation::{AdsrTimes, Lfo};
use crate::oscillator::MinBlep;
use crate::oscillator::unison::{DEFAULT_DRIFT, Drift, Settings as UnisonSettings};
use crate::voice::{
    Controllers, Event, Glide, MOD_WHEEL_CONTROL, MonoAction, MonoVoice, Note, RESET_CONTROLLERS,
    SUSTAIN_CONTROL, Steal, VoiceAllocator, VoiceState,
};
use std::sync::Arc;
use unit::{Clock, NoteStart, Unit};

pub const VOICES: usize = 16;
pub const UNITS: usize = 2 * VOICES;
pub const PARTS: usize = 2;
pub const OSCILLATORS: usize = 2;
pub const CONTROL_SAMPLES: u32 = 32;
pub const STEAL_FADE_MS: f32 = 20.0;
pub const FILTER_SWITCH_MS: f32 = 10.0;
pub const OSCILLATOR_LEVEL: f64 = 0.46875;
pub const NOISE_LEVEL: f32 = 3.3385;
pub const MAX_GLIDE_MS: f32 = 3000.0;
pub const DEFAULT_TUNING_HZ: f32 = 440.0;
pub const TUNING_RANGE_HZ: (f32, f32) = (110.0, 1760.0);
pub const DRIFT_SEED: u32 = 1;
pub const FREE_LFO_SEED: u32 = (UNITS * LFOS) as u32 + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterInput {
    Own,
    Both,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlideMode {
    Normal,
    Slide,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OscillatorPatch {
    pub waveform: Waveform,
    pub unison: UnisonSettings,
    pub transpose_semitones: f32,
    pub volume: f32,
    pub pan: f32,
    pub phase: f32,
    pub retrigger: bool,
    pub invert: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterPatch {
    pub input: FilterInput,
    pub cutoff_hz: f32,
    pub resonance: f32,
    pub drive: f32,
    pub warm: bool,
    pub analog: bool,
    pub tap: Option<Tap>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterControl {
    pub cutoff_octaves: f32,
    pub resonance: f32,
    pub keytrack: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartPatch {
    pub oscillators: [OscillatorPatch; OSCILLATORS],
    pub filter: FilterPatch,
    pub amp: AdsrTimes,
    pub mix: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    pub parts: [PartPatch; PARTS],
    pub filter_control: FilterControl,
    pub polyphony: usize,
    pub legato: bool,
    pub glide_mode: GlideMode,
    pub glide_ms: f32,
    pub bend_range_semitones: f32,
    pub drift: f32,
    pub tuning_hz: f32,
    pub mod_envelopes: [ModEnvelopePatch; MOD_ENVELOPES],
    pub lfos: [LfoPatch; LFOS],
    pub mod_slots: [ModSlotPatch; MOD_SLOTS],
}

impl OscillatorPatch {
    pub const SILENT: Self = Self {
        waveform: Waveform::Saw,
        unison: UnisonSettings::SINGLE,
        transpose_semitones: 0.0,
        volume: 0.0,
        pan: 0.5,
        phase: 0.0,
        retrigger: true,
        invert: false,
    };
}

impl PartPatch {
    pub const DEFAULT: Self = Self {
        oscillators: [OscillatorPatch::SILENT; OSCILLATORS],
        filter: FilterPatch {
            input: FilterInput::Own,
            cutoff_hz: 14_400.0,
            resonance: 0.0,
            drive: 0.0,
            warm: false,
            analog: false,
            tap: Some(Tap::LowPass24),
        },
        amp: AdsrTimes {
            attack_ms: 0.0,
            decay_ms: 0.0,
            sustain: 1.0,
            release_ms: 0.0,
        },
        mix: 1.0,
    };
}

impl Patch {
    pub const DEFAULT: Self = Self {
        parts: [PartPatch::DEFAULT; PARTS],
        filter_control: FilterControl {
            cutoff_octaves: 0.0,
            resonance: 0.0,
            keytrack: 0.0,
        },
        polyphony: VOICES,
        legato: false,
        glide_mode: GlideMode::Normal,
        glide_ms: 0.0,
        bend_range_semitones: 2.0,
        drift: DEFAULT_DRIFT,
        tuning_hz: DEFAULT_TUNING_HZ,
        mod_envelopes: [ModEnvelopePatch::DEFAULT; MOD_ENVELOPES],
        lfos: [LfoPatch::DEFAULT; LFOS],
        mod_slots: [ModSlotPatch::DEFAULT; MOD_SLOTS],
    };

    fn is_mono(&self) -> bool {
        self.polyphony <= 1
    }
}

pub fn glide_ms(knob: f32) -> f32 {
    if knob.is_finite() {
        MAX_GLIDE_MS * knob.clamp(0.0, 1.0).powi(5)
    } else {
        0.0
    }
}

fn samples(time_ms: f32, sample_rate_hz: f32) -> u32 {
    let samples = f64::from(time_ms) * f64::from(sample_rate_hz) / 1000.0;
    if samples.is_finite() && samples > 0.0 {
        samples.round().min(f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

pub struct Synth {
    sample_rate_hz: f32,
    patch: Patch,
    units: Box<[Unit]>,
    allocator: VoiceAllocator<VOICES>,
    mono: MonoVoice,
    controllers: Controllers,
    drift: Drift,
    tempo_bpm: f64,
    lfos: [Lfo; LFOS],
    voice_units: [usize; VOICES],
    mono_unit: Option<usize>,
    latest: Option<usize>,
    played: bool,
}

impl Synth {
    pub fn new(sample_rate_hz: f32, table: &Arc<MinBlep>) -> Option<Self> {
        Ladder::new(sample_rate_hz)?;
        let units = (0..UNITS)
            .map(|index| Unit::new(table, sample_rate_hz, index as u32))
            .collect::<Option<Box<[Unit]>>>()?;
        let mut synth = Self {
            sample_rate_hz,
            patch: Patch::DEFAULT,
            units,
            allocator: VoiceAllocator::new(Steal::Oldest),
            mono: MonoVoice::new(false, Glide::Off),
            controllers: Controllers::new(Patch::DEFAULT.bend_range_semitones),
            drift: Drift::new(DRIFT_SEED),
            tempo_bpm: DEFAULT_TEMPO_BPM,
            lfos: std::array::from_fn(|lfo| free_lfo(Patch::DEFAULT.lfos[lfo].shape, lfo)),
            voice_units: std::array::from_fn(|voice| voice),
            mono_unit: None,
            latest: None,
            played: false,
        };
        synth.set_patch(&Patch::DEFAULT);
        Some(synth)
    }

    pub fn reset(&mut self) {
        for unit in self.units.iter_mut() {
            unit.set_mod_wheel(0.0);
            unit.reset();
        }
        self.allocator = VoiceAllocator::new(Steal::Oldest);
        self.allocator.set_polyphony(self.patch.polyphony);
        self.mono = MonoVoice::new(self.patch.legato, Glide::Off);
        self.controllers = Controllers::new(self.patch.bend_range_semitones);
        self.drift = Drift::new(DRIFT_SEED);
        self.lfos = std::array::from_fn(|lfo| free_lfo(self.patch.lfos[lfo].shape, lfo));
        self.tune_free_lfos();
        self.voice_units = std::array::from_fn(|voice| voice);
        self.mono_unit = None;
        self.latest = None;
        self.played = false;
    }

    pub fn patch(&self) -> &Patch {
        &self.patch
    }

    pub fn set_patch(&mut self, patch: &Patch) {
        if patch.is_mono() != self.patch.is_mono() {
            self.release_all();
            self.mono_unit = None;
        }
        self.patch = *patch;
        self.allocator.set_polyphony(patch.polyphony);
        self.mono.set_legato(patch.legato);
        self.controllers.set_bend_range(patch.bend_range_semitones);
        let routes = modulation::routes(patch);
        for unit in self.units.iter_mut() {
            unit.set_routes(&routes);
        }
        self.tune_free_lfos();
    }

    pub fn tempo_bpm(&self) -> f64 {
        self.tempo_bpm
    }

    pub fn set_tempo(&mut self, tempo_bpm: f64) {
        if tempo_bpm.is_finite() && tempo_bpm > 0.0 {
            self.tempo_bpm = tempo_bpm;
            self.tune_free_lfos();
        }
    }

    fn tune_free_lfos(&mut self) {
        for (lfo, settings) in self.lfos.iter_mut().zip(&self.patch.lfos) {
            lfo.set_shape(settings.shape);
            lfo.set_rate(settings.rate, self.tempo_bpm, self.sample_rate_hz);
        }
    }

    pub fn active_units(&self) -> usize {
        self.units.iter().filter(|unit| unit.is_audible()).count()
    }

    pub fn handle(&mut self, event: Event) {
        match event {
            Event::NoteOn { note, velocity } if velocity.is_finite() && velocity > 0.0 => {
                if self.patch.is_mono() {
                    let overlapping = self.mono.current_key().is_some();
                    let action = self.mono.note_on(note.key, velocity);
                    self.mono_action(action, overlapping);
                } else {
                    self.poly_note_on(note, velocity);
                }
            }
            Event::NoteOn { note, .. } | Event::NoteOff { note } => self.note_off(note),
            Event::Choke { note } => self.choke(note),
            Event::AllNotesOff => self.release_all(),
            Event::PitchBend { .. } | Event::Control { .. } => {
                self.controllers.apply(event);
                if matches!(event, Event::Control { number, .. } if number == SUSTAIN_CONTROL || number == RESET_CONTROLLERS)
                {
                    self.sustain(self.controllers.sustain());
                }
                if matches!(event, Event::Control { number, .. } if number == MOD_WHEEL_CONTROL || number == RESET_CONTROLLERS)
                {
                    let wheel = self.controllers.control(MOD_WHEEL_CONTROL);
                    for unit in self.units.iter_mut() {
                        unit.set_mod_wheel(wheel);
                    }
                }
            }
        }
    }

    pub fn process(&mut self) -> [f32; 2] {
        let clock = Clock {
            bend_semitones: f64::from(self.controllers.bend_semitones()),
            tempo_bpm: self.tempo_bpm,
            sample_rate_hz: self.sample_rate_hz,
            free_lfos: [self.lfos[0].process(), self.lfos[1].process()],
        };
        let mut output = [0.0f32; 2];
        for unit in self.units.iter_mut() {
            if !unit.is_audible() {
                continue;
            }
            let [left, right] = unit.process(&self.patch, &clock);
            output[0] += left;
            output[1] += right;
            if !unit.is_audible()
                && let Some(voice) = unit.owner.take()
                && !self.allocator.finished(voice)
                && let Some(note) = self.allocator.note(voice)
            {
                self.allocator.choke(note);
            }
        }
        output
    }

    fn poly_note_on(&mut self, note: Note, velocity: f32) {
        let overlapping = (0..VOICES).any(|voice| self.allocator.state(voice) == VoiceState::Held);
        let Some(allocation) = self.allocator.note_on(note, velocity, |_| 0.0) else {
            return;
        };
        let previous = self.voice_units[allocation.voice];
        if self.units[previous].owner == Some(allocation.voice) {
            self.fade(previous);
        }
        let unit = self.free_unit();
        self.voice_units[allocation.voice] = unit;
        self.start(unit, note.key, velocity, overlapping);
        self.units[unit].owner = Some(allocation.voice);
    }

    fn note_off(&mut self, note: Note) {
        if self.patch.is_mono() {
            let action = self.mono.note_off(note.key);
            self.mono_action(action, true);
        } else if let Some(voice) = self.allocator.note_off(note) {
            self.units[self.voice_units[voice]].release();
        }
    }

    fn choke(&mut self, note: Note) {
        if self.patch.is_mono() {
            if self.mono.current_key() == Some(note.key) {
                self.mono.release_all();
                if let Some(unit) = self.mono_unit {
                    self.fade(unit);
                }
            } else {
                self.mono.note_off(note.key);
            }
        } else if let Some(voice) = self.allocator.choke(note) {
            let unit = self.voice_units[voice];
            if self.units[unit].owner == Some(voice) {
                self.fade(unit);
            }
        }
    }

    fn sustain(&mut self, down: bool) {
        let action = self.mono.set_sustain(down);
        self.mono_action(action, false);
        let (units, voice_units) = (&mut self.units, &self.voice_units);
        self.allocator
            .set_sustain(down, |voice| units[voice_units[voice]].release());
    }

    fn release_all(&mut self) {
        let action = self.mono.release_all();
        self.mono_action(action, false);
        let (units, voice_units) = (&mut self.units, &self.voice_units);
        self.allocator
            .release_all(|voice| units[voice_units[voice]].release());
    }

    fn mono_action(&mut self, action: MonoAction, overlapping: bool) {
        match action {
            MonoAction::Trigger { key, velocity } => {
                if let Some(unit) = self.mono_unit {
                    self.fade(unit);
                }
                let unit = self.free_unit();
                self.mono_unit = Some(unit);
                self.start(unit, key, velocity, overlapping);
            }
            MonoAction::Legato { key } => {
                if let Some(unit) = self.mono_unit {
                    let glide = self.glides(overlapping);
                    let from = glide.then(|| self.units[unit].pitch());
                    let length = samples(self.patch.glide_ms, self.sample_rate_hz);
                    self.units[unit].legato(key, from, length);
                    self.latest = Some(unit);
                }
            }
            MonoAction::Release => {
                if let Some(unit) = self.mono_unit {
                    self.units[unit].release();
                }
            }
            MonoAction::None => {}
        }
    }

    fn glides(&self, overlapping: bool) -> bool {
        match self.patch.glide_mode {
            GlideMode::Slide => self.played,
            GlideMode::Normal => overlapping,
        }
    }

    fn start(&mut self, unit: usize, key: u8, velocity: f32, overlapping: bool) {
        let from = self
            .latest
            .filter(|_| self.glides(overlapping))
            .map(|latest| self.units[latest].pitch());
        let note = NoteStart {
            key,
            from,
            glide_samples: samples(self.patch.glide_ms, self.sample_rate_hz),
            drift_semitones: self.drift.next_cents(self.patch.drift) / 100.0,
            velocity,
        };
        self.units[unit].start(note, &self.patch, self.sample_rate_hz, self.tempo_bpm);
        self.latest = Some(unit);
        self.played = true;
    }

    fn fade(&mut self, unit: usize) {
        let length = samples(STEAL_FADE_MS, self.sample_rate_hz);
        self.units[unit].fade(length);
    }

    fn free_unit(&mut self) -> usize {
        let unit = self
            .units
            .iter()
            .position(|unit| !unit.is_audible())
            .unwrap_or_else(|| {
                (0..UNITS)
                    .min_by_key(|&index| self.units[index].fade_left())
                    .unwrap_or(0)
            });
        self.units[unit].silence();
        unit
    }
}

fn free_lfo(shape: LfoShape, index: usize) -> Lfo {
    let mut lfo = Lfo::new(shape, FREE_LFO_SEED + index as u32);
    lfo.run_chaos_always();
    lfo
}

#[cfg(test)]
#[path = "synth_tests.rs"]
mod tests;
