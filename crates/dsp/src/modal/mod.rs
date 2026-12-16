mod tables;
mod voice;

pub use tables::{
    BEAM_ROOTS, CANTILEVER_ROOTS, MAX_MODES, Model, Ratio, Shape, TableMode, beam_shape,
};
pub use voice::{Mallet, ModalVoice, ModeDesign, ModeResonator};

use crate::strings::finite_clamp;
use crate::voice::{Note, Steal, VoiceAllocator, VoiceState};
use std::f64::consts::TAU;

pub const MIN_RATE_HZ: f32 = 8000.0;
pub const MAX_RATE_HZ: f32 = 768_000.0;
pub const MIN_MODE_HZ: f64 = 20.0;
pub const MAX_MODE_FRACTION: f64 = 0.45;
pub const MIN_DECAY_S: f32 = 0.05;
pub const MAX_DECAY_S: f32 = 30.0;
pub const MIN_RELEASE_S: f32 = 0.01;
pub const MIN_MODE_DECAY_S: f64 = 0.005;
pub const MAX_MODE_DECAY_S: f64 = 60.0;
pub const MIN_CONTACT_S: f64 = 0.000_2;
pub const MAX_CONTACT_S: f64 = 0.003;
pub const MAX_POSITION: f32 = 0.5;
pub const TUBE_DECAY_S: f32 = 0.2;
pub const MAX_TREMOLO_HZ: f32 = 12.0;
pub const SILENCE: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub model: Model,
    pub hardness: f32,
    pub position: f32,
    pub decay_s: f32,
    pub damping: f32,
    pub release_s: f32,
    pub tube: f32,
    pub tremolo_rate_hz: f32,
    pub tremolo_depth: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: Model::Marimba,
            hardness: 0.5,
            position: 0.4,
            decay_s: 2.0,
            damping: 0.3,
            release_s: 0.3,
            tube: 0.0,
            tremolo_rate_hz: 5.0,
            tremolo_depth: 0.0,
        }
    }
}

impl Settings {
    pub fn hardness(&self) -> f64 {
        f64::from(finite_clamp(self.hardness, 0.0, 1.0))
    }

    pub fn position(&self) -> f64 {
        f64::from(finite_clamp(self.position, 0.0, MAX_POSITION))
    }

    pub fn decay_s(&self) -> f64 {
        f64::from(finite_clamp(self.decay_s, MIN_DECAY_S, MAX_DECAY_S))
    }

    pub fn damping(&self) -> f64 {
        f64::from(finite_clamp(self.damping, 0.0, 1.0))
    }

    pub fn release_s(&self) -> f64 {
        f64::from(finite_clamp(self.release_s, MIN_RELEASE_S, MAX_DECAY_S))
    }

    pub fn tube(&self) -> f64 {
        f64::from(finite_clamp(self.tube, 0.0, 1.0))
    }

    pub fn tremolo_rate_hz(&self) -> f64 {
        f64::from(finite_clamp(self.tremolo_rate_hz, 0.0, MAX_TREMOLO_HZ))
    }

    pub fn tremolo_depth(&self) -> f64 {
        f64::from(finite_clamp(self.tremolo_depth, 0.0, 1.0))
    }

    pub fn contact_s(&self) -> f64 {
        MAX_CONTACT_S * (MIN_CONTACT_S / MAX_CONTACT_S).powf(self.hardness())
    }
}

pub fn note_hz(key: u8) -> f64 {
    440.0 * 2.0_f64.powf((f64::from(key) - 69.0) / 12.0)
}

pub fn tremolo_gain(phase: f64, depth: f64) -> f64 {
    1.0 - depth * 0.5 * (1.0 - (TAU * phase).cos())
}

pub struct Synth<const VOICES: usize> {
    sample_rate_hz: f64,
    settings: Settings,
    allocator: VoiceAllocator<VOICES>,
    voices: [ModalVoice; VOICES],
    tremolo_phase: f64,
}

impl<const VOICES: usize> Synth<VOICES> {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        if !(MIN_RATE_HZ..=MAX_RATE_HZ).contains(&sample_rate_hz) {
            return None;
        }
        let voices: [Option<ModalVoice>; VOICES] =
            std::array::from_fn(|_| ModalVoice::new(sample_rate_hz));
        if voices.iter().any(Option::is_none) {
            return None;
        }
        Some(Self {
            sample_rate_hz: f64::from(sample_rate_hz),
            settings: Settings::default(),
            allocator: VoiceAllocator::new(Steal::Oldest),
            voices: voices.map(Option::unwrap),
            tremolo_phase: 0.0,
        })
    }

    pub fn set(&mut self, settings: Settings) {
        self.settings = settings;
        for voice in &mut self.voices {
            voice.update(&self.settings);
        }
    }

    pub fn note_on(&mut self, note: Note, velocity: f32) {
        if !velocity.is_finite() || velocity <= 0.0 {
            self.note_off(note);
            return;
        }
        let Some(allocation) = self.allocator.note_on(note, velocity, |_| 0.0) else {
            return;
        };
        let velocity = self.allocator.velocity(allocation.voice);
        self.voices[allocation.voice].strike(note.key, velocity, &self.settings);
    }

    pub fn note_off(&mut self, note: Note) {
        if let Some(voice) = self.allocator.note_off(note) {
            self.voices[voice].release(&self.settings);
        }
    }

    pub fn set_sustain(&mut self, down: bool) {
        let (voices, settings) = (&mut self.voices, &self.settings);
        self.allocator
            .set_sustain(down, |voice| voices[voice].release(settings));
    }

    pub fn choke(&mut self, note: Note) {
        if let Some(voice) = self.allocator.choke(note) {
            self.voices[voice].reset();
        }
    }

    pub fn release_all(&mut self) {
        let (voices, settings) = (&mut self.voices, &self.settings);
        self.allocator
            .release_all(|voice| voices[voice].release(settings));
    }

    pub fn tremolo_phase(&self) -> f64 {
        self.tremolo_phase
    }

    pub fn reset(&mut self) {
        self.allocator.release_all(|_| {});
        for (index, voice) in self.voices.iter_mut().enumerate() {
            voice.reset();
            self.allocator.finished(index);
        }
        self.tremolo_phase = 0.0;
    }

    pub fn is_active(&self) -> bool {
        self.voices.iter().any(ModalVoice::is_active)
    }

    pub fn voice(&self, index: usize) -> Option<&ModalVoice> {
        self.voices.get(index)
    }

    fn tremolo(&mut self) -> f64 {
        let gain = tremolo_gain(self.tremolo_phase, self.settings.tremolo_depth());
        self.tremolo_phase += self.settings.tremolo_rate_hz() / self.sample_rate_hz;
        if self.tremolo_phase >= 1.0 {
            self.tremolo_phase -= 1.0;
        }
        gain
    }

    pub fn process(&mut self) -> f32 {
        let mut sum = 0.0;
        for (index, voice) in self.voices.iter_mut().enumerate() {
            if voice.is_active() {
                sum += voice.process();
            } else if self.allocator.state(index) == VoiceState::Released {
                self.allocator.finished(index);
            }
        }
        (sum * self.tremolo()) as f32
    }
}

#[cfg(test)]
#[path = "modal_tests.rs"]
mod tests;
