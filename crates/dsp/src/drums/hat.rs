use super::{Settings, one_shot, set_decay, velocity_gain};
use crate::filter::{Design, Response, StateVariable};
use crate::modulation::Envelope;
use crate::oscillator::{Oscillator, Shape};

pub const METAL_RATIOS_HZ: [f64; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];
pub const START_PHASES: [f64; 6] = [0.0, 0.38, 0.76, 0.15, 0.53, 0.91];
pub const LOWEST_CENTER_HZ: f64 = 4000.0;
pub const CENTER_SPAN: f64 = 3.0;
pub const BAND_Q: f32 = 1.2;
pub const HIGH_PASS_RATIO: f64 = 0.6;
pub const HAT_GAIN: f64 = 5.0;

pub struct Hat {
    sample_rate_hz: f32,
    oscillators: [Oscillator; 6],
    band: StateVariable,
    high_pass: StateVariable,
    envelope: Envelope,
    gain: f64,
}

impl Hat {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        let [band, high_pass] = designs(0.5, sample_rate_hz)?;
        let mut hat = Self {
            sample_rate_hz,
            oscillators: std::array::from_fn(|_| Oscillator::new(Shape::Pulse { width: 0.5 })),
            band: StateVariable::new(band),
            high_pass: StateVariable::new(high_pass),
            envelope: one_shot(),
            gain: 0.0,
        };
        hat.set(super::Drum::ClosedHat.default_settings());
        Some(hat)
    }

    pub fn set(&mut self, settings: Settings) {
        let ratio = settings.tune_ratio();
        for (oscillator, hz) in self.oscillators.iter_mut().zip(METAL_RATIOS_HZ) {
            oscillator.set_frequency((hz * ratio) as f32, self.sample_rate_hz);
        }
        if let Some([band, high_pass]) = designs(settings.tone(), self.sample_rate_hz) {
            self.band.set_design(band);
            self.high_pass.set_design(high_pass);
        }
        set_decay(&mut self.envelope, settings.decay_ms(), self.sample_rate_hz);
    }

    pub fn trigger(&mut self, velocity: f32) {
        if !self.is_active() {
            for (oscillator, phase) in self.oscillators.iter_mut().zip(START_PHASES) {
                oscillator.reset(phase);
            }
            self.band.reset();
            self.high_pass.reset();
        }
        self.gain = velocity_gain(velocity);
        self.envelope.note_on();
    }

    pub fn choke(&mut self) {
        self.envelope.note_off();
    }

    pub fn reset(&mut self) {
        self.envelope.reset();
        self.band.reset();
        self.high_pass.reset();
    }

    pub fn is_active(&self) -> bool {
        self.envelope.is_active()
    }

    pub fn process(&mut self) -> f32 {
        if !self.envelope.is_active() {
            return 0.0;
        }
        let metal = self
            .oscillators
            .iter_mut()
            .fold(0.0, |sum, oscillator| sum + f64::from(oscillator.process()))
            / 6.0;
        let shaped = self.high_pass.process(self.band.process(metal as f32));
        (f64::from(shaped) * f64::from(self.envelope.process()) * HAT_GAIN * self.gain) as f32
    }
}

fn designs(tone: f32, sample_rate_hz: f32) -> Option<[Design; 2]> {
    let highest = 0.4 * f64::from(sample_rate_hz);
    let center = (LOWEST_CENTER_HZ * CENTER_SPAN.powf(f64::from(tone))).min(highest);
    Some([
        Design::new(Response::BandPass, center as f32, BAND_Q, sample_rate_hz)?,
        Design::new(
            Response::HighPass,
            (center * HIGH_PASS_RATIO) as f32,
            std::f32::consts::FRAC_1_SQRT_2,
            sample_rate_hz,
        )?,
    ])
}
