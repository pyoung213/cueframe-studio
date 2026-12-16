mod pickup;
mod voice;

pub use pickup::{INFLECTION, PEAK_SLOPE, Pickup, flux};
pub use voice::{EpianoVoice, MODES, TINE};

use crate::modal::{MAX_RATE_HZ, MIN_RATE_HZ, note_hz};
use crate::strings::finite_clamp;
use crate::voice::{Note, Steal, VoiceAllocator, VoiceState};
use std::f64::consts::TAU;

pub const MIN_DECAY_S: f32 = 0.2;
pub const MAX_DECAY_S: f32 = 30.0;
pub const MIN_DAMPER_S: f32 = 0.01;
pub const MAX_TREMOLO_HZ: f32 = 12.0;
pub const REFERENCE_KEY: u8 = 60;
pub const DECAY_SLOPE: f64 = 0.5;
pub const FELT_EXPONENT: f64 = 2.5;
pub const CONTACT_EXPONENT: f64 = (FELT_EXPONENT - 1.0) / (FELT_EXPONENT + 1.0);
pub const SOFT_CONTACT_PERIODS: f64 = 0.6;
pub const HARD_CONTACT_PERIODS: f64 = 0.15;
pub const MIN_CONTACT_PERIODS: f64 = 0.05;
pub const MAX_CONTACT_PERIODS: f64 = 1.0;
pub const MAX_CONTACT_S: f64 = 0.008;
pub const DAMPER_CONTACT_PERIODS: f64 = 1.0;
pub const THUMP_LEVEL: f64 = 0.5;
pub const OFFSET_TRAVEL: f64 = 0.8;
pub const MIN_REACH: f64 = 0.05;
pub const MAX_REACH: f64 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub hardness: f32,
    pub decay_s: f32,
    pub tone_bar: f32,
    pub offset: f32,
    pub drive: f32,
    pub damper_s: f32,
    pub thump: f32,
    pub tremolo_rate_hz: f32,
    pub tremolo_depth: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hardness: 0.5,
            decay_s: 6.0,
            tone_bar: 0.6,
            offset: 0.3,
            drive: 0.4,
            damper_s: 0.12,
            thump: 0.3,
            tremolo_rate_hz: 4.0,
            tremolo_depth: 0.0,
        }
    }
}

impl Settings {
    pub fn hardness(&self) -> f64 {
        f64::from(finite_clamp(self.hardness, 0.0, 1.0))
    }

    pub fn decay_s(&self) -> f64 {
        f64::from(finite_clamp(self.decay_s, MIN_DECAY_S, MAX_DECAY_S))
    }

    pub fn tone_bar(&self) -> f64 {
        f64::from(finite_clamp(self.tone_bar, 0.0, 1.0))
    }

    pub fn offset(&self) -> f64 {
        f64::from(finite_clamp(self.offset, 0.0, 1.0))
    }

    pub fn drive(&self) -> f64 {
        f64::from(finite_clamp(self.drive, 0.0, 1.0))
    }

    pub fn damper_s(&self) -> f64 {
        f64::from(finite_clamp(self.damper_s, MIN_DAMPER_S, MAX_DECAY_S))
    }

    pub fn thump(&self) -> f64 {
        f64::from(finite_clamp(self.thump, 0.0, 1.0))
    }

    pub fn tremolo_rate_hz(&self) -> f64 {
        f64::from(finite_clamp(self.tremolo_rate_hz, 0.0, MAX_TREMOLO_HZ))
    }

    pub fn tremolo_depth(&self) -> f64 {
        f64::from(finite_clamp(self.tremolo_depth, 0.0, 1.0))
    }

    pub fn bar_decay_s(&self, frequency_hz: f64) -> f64 {
        self.decay_s() * (frequency_hz / note_hz(REFERENCE_KEY)).powf(-DECAY_SLOPE)
    }

    pub fn contact_periods(&self, velocity: f64) -> f64 {
        let soft = SOFT_CONTACT_PERIODS
            * (HARD_CONTACT_PERIODS / SOFT_CONTACT_PERIODS).powf(self.hardness());
        let periods = soft * velocity.max(1e-3).powf(-CONTACT_EXPONENT);
        periods.clamp(MIN_CONTACT_PERIODS, MAX_CONTACT_PERIODS)
    }

    pub fn rest(&self) -> f64 {
        INFLECTION * (1.0 - OFFSET_TRAVEL * self.offset())
    }

    pub fn reach(&self) -> f64 {
        MIN_REACH + (MAX_REACH - MIN_REACH) * self.drive()
    }
}

pub fn tremolo_gains(phase: f64, depth: f64) -> (f64, f64) {
    let swing = (TAU * phase).cos();
    (
        1.0 - depth * 0.5 * (1.0 - swing),
        1.0 - depth * 0.5 * (1.0 + swing),
    )
}

pub struct Synth<const VOICES: usize> {
    sample_rate_hz: f64,
    settings: Settings,
    allocator: VoiceAllocator<VOICES>,
    voices: [EpianoVoice; VOICES],
    tremolo_phase: f64,
}

impl<const VOICES: usize> Synth<VOICES> {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        if !(MIN_RATE_HZ..=MAX_RATE_HZ).contains(&sample_rate_hz) {
            return None;
        }
        Some(Self {
            sample_rate_hz: f64::from(sample_rate_hz),
            settings: Settings::default(),
            allocator: VoiceAllocator::new(Steal::Oldest),
            voices: std::array::from_fn(|_| EpianoVoice::new(sample_rate_hz)),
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
        self.voices.iter().any(EpianoVoice::is_active)
    }

    pub fn voice(&self, index: usize) -> Option<&EpianoVoice> {
        self.voices.get(index)
    }

    fn tremolo(&mut self) -> (f64, f64) {
        let gains = tremolo_gains(self.tremolo_phase, self.settings.tremolo_depth());
        self.tremolo_phase += self.settings.tremolo_rate_hz() / self.sample_rate_hz;
        if self.tremolo_phase >= 1.0 {
            self.tremolo_phase -= 1.0;
        }
        gains
    }

    pub fn process(&mut self) -> [f32; 2] {
        let mut sum = 0.0;
        for (index, voice) in self.voices.iter_mut().enumerate() {
            if voice.is_active() {
                sum += voice.process();
            } else if self.allocator.state(index) == VoiceState::Released {
                self.allocator.finished(index);
            }
        }
        let (left, right) = self.tremolo();
        [(sum * left) as f32, (sum * right) as f32]
    }
}

#[cfg(test)]
#[path = "epiano_tests.rs"]
mod tests;
