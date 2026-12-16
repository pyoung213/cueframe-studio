use super::finite_clamp;
use crate::resonator::{Mode, ResonatorBank};

pub const MIN_BODY_SIZE: f32 = 0.5;
pub const MAX_BODY_SIZE: f32 = 2.0;

const fn mode(frequency_hz: f32, decay_s: f32, gain: f32) -> Mode {
    Mode {
        frequency_hz,
        decay_s,
        gain,
    }
}

pub const BODY_MODES: [Mode; 8] = [
    mode(100.0, 0.10, 1.0),
    mode(200.0, 0.08, 0.7),
    mode(280.0, 0.06, 0.6),
    mode(400.0, 0.05, 0.45),
    mode(550.0, 0.04, 0.35),
    mode(850.0, 0.03, 0.25),
    mode(1300.0, 0.02, 0.2),
    mode(2200.0, 0.012, 0.15),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodySettings {
    pub mix: f32,
    pub size: f32,
}

impl Default for BodySettings {
    fn default() -> Self {
        Self {
            mix: 0.5,
            size: 1.0,
        }
    }
}

pub struct Body {
    bank: ResonatorBank,
    mix: f64,
}

impl Body {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        let mut body = Self {
            bank: ResonatorBank::new(sample_rate_hz)?,
            mix: 0.0,
        };
        body.set(BodySettings::default());
        Some(body)
    }

    pub fn set(&mut self, settings: BodySettings) {
        self.mix = f64::from(finite_clamp(settings.mix, 0.0, 1.0));
        let size = finite_clamp(settings.size, MIN_BODY_SIZE, MAX_BODY_SIZE);
        let modes = BODY_MODES.map(|m| Mode {
            frequency_hz: m.frequency_hz / size,
            ..m
        });
        self.bank.set_modes(&modes);
    }

    pub fn reset(&mut self) {
        self.bank.reset();
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let wet = f64::from(self.bank.process(input));
        ((1.0 - self.mix) * f64::from(input) + self.mix * wet) as f32
    }
}
