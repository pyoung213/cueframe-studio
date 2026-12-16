use super::{Settings, one_shot, set_decay, velocity_gain};
use crate::modulation::Envelope;
use crate::oscillator::{Shape, WhiteNoise};

pub const KICK_HZ: f64 = 50.0;

pub struct Membrane {
    sample_rate_hz: f32,
    base_hz: f64,
    sweep_start: f64,
    sweep_coefficient: f64,
    click_scale: f64,
    increment: f64,
    sweep: f64,
    phase: f64,
    click_level: f64,
    gain: f64,
    amplitude: Envelope,
    click: Envelope,
    noise: WhiteNoise,
    seed: u32,
}

impl Membrane {
    pub fn kick(sample_rate_hz: f32, seed: u32) -> Self {
        Self::new(KICK_HZ, 3.5, 30.0, (5.0, 1.0), sample_rate_hz, seed)
    }

    pub fn tom(base_hz: f64, sample_rate_hz: f32, seed: u32) -> Self {
        Self::new(base_hz, 1.6, 60.0, (8.0, 0.25), sample_rate_hz, seed)
    }

    pub fn mode(base_hz: f64, sample_rate_hz: f32, seed: u32) -> Self {
        Self::new(base_hz, 1.0, 1.0, (1.0, 0.0), sample_rate_hz, seed)
    }

    fn new(
        base_hz: f64,
        sweep_ratio: f64,
        sweep_ms: f64,
        (click_ms, click_scale): (f32, f64),
        sample_rate_hz: f32,
        seed: u32,
    ) -> Self {
        let mut click = one_shot();
        set_decay(&mut click, click_ms, sample_rate_hz);
        let mut membrane = Self {
            sample_rate_hz,
            base_hz,
            sweep_start: sweep_ratio - 1.0,
            sweep_coefficient: (-1000.0 / (sweep_ms * f64::from(sample_rate_hz))).exp(),
            click_scale,
            increment: 0.0,
            sweep: 0.0,
            phase: 0.0,
            click_level: 0.0,
            gain: 0.0,
            amplitude: one_shot(),
            click,
            noise: WhiteNoise::new(seed),
            seed,
        };
        membrane.set(Settings {
            level: 1.0,
            tune_semitones: 0.0,
            decay_ms: 300.0,
            tone: 0.0,
        });
        membrane
    }

    pub fn set(&mut self, settings: Settings) {
        self.increment = self.base_hz * settings.tune_ratio() / f64::from(self.sample_rate_hz);
        set_decay(
            &mut self.amplitude,
            settings.decay_ms(),
            self.sample_rate_hz,
        );
        self.click_level = f64::from(settings.tone()) * self.click_scale;
    }

    pub fn trigger(&mut self, velocity: f32) {
        self.gain = velocity_gain(velocity);
        self.phase = 0.0;
        self.sweep = self.sweep_start;
        self.amplitude.note_on();
        self.click.note_on();
    }

    pub fn choke(&mut self) {
        self.amplitude.note_off();
        self.click.note_off();
    }

    pub fn reset(&mut self) {
        self.amplitude.reset();
        self.click.reset();
        self.noise = WhiteNoise::new(self.seed);
        self.phase = 0.0;
        self.sweep = 0.0;
    }

    pub fn is_active(&self) -> bool {
        self.amplitude.is_active() || self.click.is_active()
    }

    pub fn process(&mut self) -> f32 {
        if !self.is_active() {
            return 0.0;
        }
        let body = Shape::Sine.value(self.phase) * f64::from(self.amplitude.process());
        let click =
            self.click_level * f64::from(self.click.process()) * f64::from(self.noise.process());
        self.phase = (self.phase + self.increment * (1.0 + self.sweep)).fract();
        self.sweep *= self.sweep_coefficient;
        ((body + click) * self.gain) as f32
    }
}
