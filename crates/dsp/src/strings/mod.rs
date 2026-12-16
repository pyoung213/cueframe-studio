mod allpass;
mod body;
mod chain;
mod excitation;

pub use allpass::Allpass;
pub use body::{BODY_MODES, Body, BodySettings, MAX_BODY_SIZE, MIN_BODY_SIZE};

use crate::resonator::LN_1000;
use crate::subnormal::flush_state;
use chain::{Chain, Tail};
use excitation::Excitation;
use std::f64::consts::TAU;

pub const MIN_RATE_HZ: f32 = 8000.0;
pub const MAX_RATE_HZ: f32 = 768_000.0;
pub const MIN_FREQUENCY_HZ: f32 = 20.0;
pub const MIN_PERIOD_SAMPLES: f32 = 12.0;
pub const MIN_DECAY_S: f32 = 0.02;
pub const MAX_DECAY_S: f32 = 30.0;
pub const MIN_PICK_POSITION: f32 = 0.02;
pub const MAX_PICK_POSITION: f32 = 0.5;
pub const DISPERSION_STAGES: usize = 4;
pub const DISPERSION_CORNER_HARMONIC: f64 = 4.0;
pub const DAMPING_CORNER_HARMONIC: f64 = 8.0;
pub const PICK_CORNER_HARMONIC: f64 = 4.0;
pub const MAX_LOOP_GAIN: f64 = 0.999_999;
pub const SILENCE: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub decay_s: f32,
    pub release_s: f32,
    pub damping: f32,
    pub dispersion: f32,
    pub pick_position: f32,
    pub pick_direction: f32,
    pub noise: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            decay_s: 3.0,
            release_s: 0.2,
            damping: 0.3,
            dispersion: 0.0,
            pick_position: 0.2,
            pick_direction: 0.3,
            noise: 1.0,
        }
    }
}

impl Settings {
    fn decay_s(&self) -> f32 {
        finite_clamp(self.decay_s, MIN_DECAY_S, MAX_DECAY_S)
    }

    fn release_s(&self) -> f32 {
        finite_clamp(self.release_s, MIN_DECAY_S, MAX_DECAY_S).min(self.decay_s())
    }

    fn damping(&self) -> f32 {
        finite_clamp(self.damping, 0.0, 1.0)
    }

    fn dispersion(&self) -> f32 {
        finite_clamp(self.dispersion, 0.0, 1.0)
    }

    fn pick_position(&self) -> f32 {
        finite_clamp(self.pick_position, MIN_PICK_POSITION, MAX_PICK_POSITION)
    }

    fn pick_direction(&self) -> f32 {
        finite_clamp(self.pick_direction, 0.0, 1.0)
    }

    fn noise(&self) -> f32 {
        finite_clamp(self.noise, 0.0, 1.0)
    }
}

pub(crate) fn finite_clamp(value: f32, low: f32, high: f32) -> f32 {
    if value.is_nan() {
        low
    } else {
        value.clamp(low, high)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopDesign {
    pub loss_gain: f64,
    pub loss_pole: f64,
    pub dispersion_coefficient: f64,
    pub tuning_coefficient: f64,
    pub integer_delay_samples: usize,
}

pub fn corner_pole(omega: f64, corner_harmonic: f64, amount: f32) -> f64 {
    (-omega * corner_harmonic / f64::from(amount)).exp()
}

fn stable_pole(gain: f64, omega: f64) -> f64 {
    let squared = gain * gain;
    let a = gain - squared;
    let b = gain - squared * omega.cos();
    a / (b + (b * b - a * a).sqrt())
}

impl LoopDesign {
    pub fn new(frequency_hz: f64, sample_rate_hz: f64, decay_s: f64, settings: &Settings) -> Self {
        let period = sample_rate_hz / frequency_hz;
        let omega = TAU / period;
        let (sin, cos) = (omega.sin(), omega.cos());
        let gain = (-LN_1000 / (frequency_hz * decay_s))
            .exp()
            .min(MAX_LOOP_GAIN);
        let pole = corner_pole(omega, DAMPING_CORNER_HARMONIC, settings.damping())
            .min(stable_pole(gain, omega));
        let real = 1.0 - pole * cos;
        let imaginary = pole * sin;
        let loss_delay = imaginary.atan2(real) / omega;
        let ratio = period / (4.0 * DISPERSION_STAGES as f64);
        let floor = (1.0 - ratio) / (1.0 + ratio);
        let corner = DISPERSION_CORNER_HARMONIC * omega / f64::from(settings.dispersion());
        let root = 2.0 / (corner + (corner * corner + 4.0).sqrt());
        let dispersion = (-(root * root)).max(floor).min(0.0);
        let dispersion_delay = DISPERSION_STAGES as f64 * Allpass::phase_delay(dispersion, omega);
        let rest = period - 1.0 - loss_delay - dispersion_delay;
        let whole = (rest - 0.5).floor();
        Self {
            loss_gain: gain * (real * real + imaginary * imaginary).sqrt(),
            loss_pole: pole,
            dispersion_coefficient: dispersion,
            tuning_coefficient: Allpass::coefficient_for_delay(rest - whole, omega),
            integer_delay_samples: whole as usize + 1,
        }
    }
}

pub struct PluckedString {
    sample_rate_hz: f64,
    line: Vec<f64>,
    write: usize,
    chain: Chain,
    tails: [Tail; 2],
    fresh_samples: usize,
    excitation: Excitation,
    settings: Settings,
    frequency_hz: f64,
    design: LoopDesign,
    released: bool,
    quiet_samples: usize,
}

impl PluckedString {
    pub fn new(sample_rate_hz: f32, seed: u32) -> Option<Self> {
        if !(MIN_RATE_HZ..=MAX_RATE_HZ).contains(&sample_rate_hz) {
            return None;
        }
        let longest = (sample_rate_hz / MIN_FREQUENCY_HZ).ceil() as usize + 2;
        let mut line = Vec::new();
        line.try_reserve_exact(longest).ok()?;
        line.resize(longest, 0.0);
        let mut string = Self {
            sample_rate_hz: f64::from(sample_rate_hz),
            line,
            write: 0,
            chain: Chain::default(),
            tails: [Tail::default(); 2],
            fresh_samples: usize::MAX,
            excitation: Excitation::new(longest, seed)?,
            settings: Settings::default(),
            frequency_hz: 0.0,
            design: LoopDesign::new(110.0, 48_000.0, 1.0, &Settings::default()),
            released: false,
            quiet_samples: usize::MAX,
        };
        string.frequency_hz = string.clamp_frequency(220.0);
        string.redesign();
        Some(string)
    }

    fn clamp_frequency(&self, frequency_hz: f32) -> f64 {
        let highest = (self.sample_rate_hz / f64::from(MIN_PERIOD_SAMPLES)) as f32;
        f64::from(finite_clamp(frequency_hz, MIN_FREQUENCY_HZ, highest))
    }

    fn period_samples(&self) -> f64 {
        self.sample_rate_hz / self.frequency_hz
    }

    fn redesign(&mut self) {
        let decay_s = if self.released {
            self.settings.release_s()
        } else {
            self.settings.decay_s()
        };
        self.design = LoopDesign::new(
            self.frequency_hz,
            self.sample_rate_hz,
            f64::from(decay_s),
            &self.settings,
        );
        self.chain.set(&self.design);
        self.excitation
            .configure(&self.settings, TAU / self.period_samples());
    }

    pub fn design(&self) -> LoopDesign {
        self.design
    }

    pub fn frequency_hz(&self) -> f64 {
        self.frequency_hz
    }

    pub fn set(&mut self, settings: Settings) {
        self.settings = settings;
        self.redesign();
    }

    pub fn pluck(&mut self, frequency_hz: f32, velocity: f32) {
        self.frequency_hz = self.clamp_frequency(frequency_hz);
        self.released = false;
        self.redesign();
        let velocity = f64::from(finite_clamp(velocity, 0.0, 1.0));
        self.excitation.trigger(self.period_samples(), velocity);
        self.quiet_samples = 0;
    }

    pub fn restrike(&mut self, frequency_hz: f32, velocity: f32) {
        let ringing = self.is_active();
        if ringing && !self.muted() {
            if let Some(tail) = self.tails.iter_mut().min_by_key(|tail| tail.left()) {
                tail.start(self.chain);
            }
            self.chain.reset();
        }
        self.pluck(frequency_hz, velocity);
        if ringing {
            self.fresh_samples = 0;
        }
    }

    fn muted(&self) -> bool {
        self.fresh_samples < self.design.integer_delay_samples
    }

    pub fn release(&mut self) {
        self.released = true;
        self.redesign();
    }

    pub fn reset(&mut self) {
        self.line.fill(0.0);
        self.write = 0;
        self.chain.reset();
        self.tails.iter_mut().for_each(Tail::stop);
        self.fresh_samples = usize::MAX;
        self.excitation.reset();
        self.released = false;
        self.quiet_samples = usize::MAX;
        self.redesign();
    }

    pub fn is_active(&self) -> bool {
        self.quiet_samples <= 2 * self.design.integer_delay_samples + DISPERSION_STAGES * 32
    }

    pub fn process(&mut self) -> f32 {
        if !self.is_active() {
            return 0.0;
        }
        let delayed = if self.muted() {
            0.0
        } else {
            self.chain.read(&self.line, self.write)
        };
        let output = flush_state(self.excitation.process() + self.chain.process(delayed));
        let (line, write) = (&self.line, self.write);
        let heard = output
            + self
                .tails
                .iter_mut()
                .map(|tail| tail.process(line, write))
                .sum::<f64>();
        self.fresh_samples = self.fresh_samples.saturating_add(1);
        self.line[self.write] = output;
        self.write = (self.write + 1) % self.line.len();
        self.quiet_samples = if heard.abs() < SILENCE {
            self.quiet_samples.saturating_add(1)
        } else {
            0
        };
        heard as f32
    }
}

#[cfg(test)]
#[path = "strings_tests.rs"]
mod tests;
