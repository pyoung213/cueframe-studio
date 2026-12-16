use super::NOISE_LEVEL;
use crate::oscillator::unison::Stackable;
use crate::oscillator::{MinBlep, MinPhaseOscillator, MinPhaseShape, WhiteNoise};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waveform {
    Sine,
    Saw,
    Triangle,
    Pulse,
    QuarterPulse,
    EighthPulse,
    FallingRamp,
    Noise,
}

impl Waveform {
    pub fn preview(self, phase: f64) -> Option<f64> {
        self.shape().map(|shape| shape.value(phase))
    }

    fn shape(self) -> Option<MinPhaseShape> {
        match self {
            Self::Sine => Some(MinPhaseShape::Sine),
            Self::Saw => Some(MinPhaseShape::Saw),
            Self::Triangle => Some(MinPhaseShape::Triangle),
            Self::Pulse => Some(MinPhaseShape::Pulse),
            Self::QuarterPulse => Some(MinPhaseShape::QuarterPulse),
            Self::EighthPulse => Some(MinPhaseShape::EighthPulse),
            Self::FallingRamp => Some(MinPhaseShape::FallingRamp),
            Self::Noise => None,
        }
    }
}

pub struct Source {
    oscillator: MinPhaseOscillator,
    noise: WhiteNoise,
    noisy: bool,
    pitch: (f32, f32),
}

impl Source {
    pub fn new(table: Arc<MinBlep>, waveform: Waveform, seed: u32) -> Self {
        let mut source = Self {
            oscillator: MinPhaseOscillator::new(table, MinPhaseShape::Saw),
            noise: WhiteNoise::new(seed),
            noisy: false,
            pitch: (0.0, 0.0),
        };
        source.set_shape(waveform);
        source
    }
}

impl Stackable for Source {
    type Shape = Waveform;

    fn set_shape(&mut self, waveform: Waveform) {
        match waveform.shape() {
            Some(shape) if self.noisy => {
                self.noisy = false;
                self.oscillator.set_shape(shape);
                self.oscillator.set_frequency(self.pitch.0, self.pitch.1);
                self.oscillator.reset(0.0);
            }
            Some(shape) => self.oscillator.set_shape(shape),
            None => self.noisy = true,
        }
    }

    fn set_frequency(&mut self, frequency_hz: f32, sample_rate_hz: f32) {
        self.pitch = (frequency_hz, sample_rate_hz);
        if !self.noisy {
            self.oscillator.set_frequency(frequency_hz, sample_rate_hz);
        }
    }

    fn reset(&mut self, phase_cycles: f64) {
        self.oscillator.reset(phase_cycles);
    }

    fn retrigger(&mut self, phase_cycles: f64) {
        self.oscillator.retrigger(phase_cycles);
    }

    fn process(&mut self) -> f32 {
        if self.noisy {
            self.noise.process() * NOISE_LEVEL
        } else {
            self.oscillator.process()
        }
    }
}
