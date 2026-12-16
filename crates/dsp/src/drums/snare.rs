use super::{Membrane, Settings, one_shot, set_decay, velocity_gain};
use crate::filter::{Design, Response, StateVariable};
use crate::modulation::Envelope;
use crate::oscillator::WhiteNoise;

pub const SNARE_MODES_HZ: [f64; 2] = [185.0, 330.0];
pub const SNARE_NOISE_HZ: f64 = 1800.0;

pub struct Snare {
    sample_rate_hz: f32,
    modes: [Membrane; 2],
    noise: WhiteNoise,
    high_pass: StateVariable,
    envelope: Envelope,
    body_gain: f64,
    noise_gain: f64,
    gain: f64,
    seed: u32,
}

impl Snare {
    pub fn new(sample_rate_hz: f32, seed: u32) -> Option<Self> {
        let mut snare = Self {
            sample_rate_hz,
            modes: SNARE_MODES_HZ.map(|hz| Membrane::mode(hz, sample_rate_hz, seed)),
            noise: WhiteNoise::new(seed),
            high_pass: StateVariable::new(high_pass(SNARE_NOISE_HZ, sample_rate_hz)?),
            envelope: one_shot(),
            body_gain: 0.0,
            noise_gain: 0.0,
            gain: 0.0,
            seed,
        };
        snare.set(super::Drum::Snare.default_settings());
        Some(snare)
    }

    pub fn set(&mut self, settings: Settings) {
        let decay_ms = settings.decay_ms();
        for (mode, share) in self.modes.iter_mut().zip([0.6, 0.4]) {
            mode.set(Settings {
                decay_ms: decay_ms * share,
                ..settings
            });
        }
        set_decay(&mut self.envelope, decay_ms, self.sample_rate_hz);
        if let Some(design) = high_pass(SNARE_NOISE_HZ * settings.tune_ratio(), self.sample_rate_hz)
        {
            self.high_pass.set_design(design);
        }
        let tone = f64::from(settings.tone());
        self.body_gain = 1.0 - 0.5 * tone;
        self.noise_gain = 0.1 + 0.6 * tone;
    }

    pub fn trigger(&mut self, velocity: f32) {
        if !self.is_active() {
            self.high_pass.reset();
        }
        self.gain = velocity_gain(velocity);
        for mode in &mut self.modes {
            mode.trigger(1.0);
        }
        self.envelope.note_on();
    }

    pub fn choke(&mut self) {
        for mode in &mut self.modes {
            mode.choke();
        }
        self.envelope.note_off();
    }

    pub fn reset(&mut self) {
        for mode in &mut self.modes {
            mode.reset();
        }
        self.envelope.reset();
        self.high_pass.reset();
        self.noise = WhiteNoise::new(self.seed);
    }

    pub fn is_active(&self) -> bool {
        self.envelope.is_active() || self.modes.iter().any(Membrane::is_active)
    }

    pub fn process(&mut self) -> f32 {
        if !self.is_active() {
            return 0.0;
        }
        let [low, high] = &mut self.modes;
        let body = 0.6 * f64::from(low.process()) + 0.36 * f64::from(high.process());
        let rattle = f64::from(self.high_pass.process(self.noise.process()))
            * f64::from(self.envelope.process());
        ((self.body_gain * body + self.noise_gain * rattle) * self.gain) as f32
    }
}

fn high_pass(cutoff_hz: f64, sample_rate_hz: f32) -> Option<Design> {
    let cutoff = cutoff_hz.min(0.45 * f64::from(sample_rate_hz)) as f32;
    Design::new(
        Response::HighPass,
        cutoff,
        std::f32::consts::FRAC_1_SQRT_2,
        sample_rate_hz,
    )
}
