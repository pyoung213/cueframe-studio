use super::{Settings, gate, one_shot, set_decay, velocity_gain};
use crate::filter::{Design, Response, StateVariable};
use crate::modulation::Envelope;
use crate::oscillator::WhiteNoise;

pub const CLAP_HZ: f64 = 1100.0;
pub const CLAP_Q: f32 = 1.4;
pub const BURSTS: usize = 3;
pub const CLAP_GAIN: f64 = 3.0;

pub struct Clap {
    sample_rate_hz: f32,
    noise: WhiteNoise,
    band: StateVariable,
    tail: Envelope,
    gate: Envelope,
    spacing: usize,
    burst_coefficient: f64,
    burst: f64,
    since: usize,
    bursting: bool,
    gain: f64,
    seed: u32,
}

impl Clap {
    pub fn new(sample_rate_hz: f32, seed: u32) -> Option<Self> {
        let mut clap = Self {
            sample_rate_hz,
            noise: WhiteNoise::new(seed),
            band: StateVariable::new(band(CLAP_HZ, sample_rate_hz)?),
            tail: one_shot(),
            gate: gate(sample_rate_hz),
            spacing: 1,
            burst_coefficient: 0.0,
            burst: 0.0,
            since: 0,
            bursting: false,
            gain: 0.0,
            seed,
        };
        clap.set(super::Drum::Clap.default_settings());
        Some(clap)
    }

    pub fn set(&mut self, settings: Settings) {
        if let Some(design) = band(CLAP_HZ * settings.tune_ratio(), self.sample_rate_hz) {
            self.band.set_design(design);
        }
        set_decay(&mut self.tail, settings.decay_ms(), self.sample_rate_hz);
        let spacing_ms = 4.0 + 12.0 * f64::from(settings.tone());
        let spacing = (spacing_ms * f64::from(self.sample_rate_hz) / 1000.0).round();
        self.spacing = (spacing as usize).max(1);
        self.burst_coefficient = (-1.0 / (0.3 * spacing.max(1.0))).exp();
    }

    pub fn trigger(&mut self, velocity: f32) {
        if !self.is_active() {
            self.band.reset();
        }
        self.gain = velocity_gain(velocity);
        self.since = 0;
        self.burst = 0.0;
        self.bursting = true;
        self.tail.reset();
        self.gate.note_on();
    }

    pub fn choke(&mut self) {
        self.gate.note_off();
    }

    pub fn reset(&mut self) {
        self.bursting = false;
        self.tail.reset();
        self.gate.reset();
        self.band.reset();
        self.noise = WhiteNoise::new(self.seed);
    }

    pub fn is_active(&self) -> bool {
        self.gate.is_active() && (self.bursting || self.tail.is_active())
    }

    pub fn process(&mut self) -> f32 {
        if !self.is_active() {
            return 0.0;
        }
        let filtered = f64::from(self.band.process(self.noise.process()));
        let envelope = if self.bursting {
            if self.since.is_multiple_of(self.spacing) {
                self.burst = 1.0;
            }
            let level = self.burst;
            self.burst *= self.burst_coefficient;
            self.since += 1;
            if self.since >= BURSTS * self.spacing {
                self.bursting = false;
                self.tail.note_on();
            }
            level
        } else {
            f64::from(self.tail.process())
        };
        (filtered * envelope * f64::from(self.gate.process()) * CLAP_GAIN * self.gain) as f32
    }
}

fn band(center_hz: f64, sample_rate_hz: f32) -> Option<Design> {
    let center = center_hz.min(0.45 * f64::from(sample_rate_hz)) as f32;
    Design::new(Response::BandPass, center, CLAP_Q, sample_rate_hz)
}
