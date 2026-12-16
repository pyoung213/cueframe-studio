use super::{PICK_CORNER_HARMONIC, Settings, corner_pole};
use crate::oscillator::WhiteNoise;
use crate::subnormal::flush_state;

pub(super) struct Excitation {
    noise: WhiteNoise,
    seed: u32,
    comb: Vec<f64>,
    write: usize,
    comb_delay_samples: usize,
    smoothed: f64,
    pole: f64,
    noise_mix: f64,
    pick_position: f64,
    velocity: f64,
    length_samples: usize,
    index: usize,
}

impl Excitation {
    pub(super) fn new(longest_period: usize, seed: u32) -> Option<Self> {
        let len = longest_period / 2 + 2;
        let mut comb = Vec::new();
        comb.try_reserve_exact(len).ok()?;
        comb.resize(len, 0.0);
        Some(Self {
            noise: WhiteNoise::new(seed),
            seed,
            comb,
            write: 0,
            comb_delay_samples: 1,
            smoothed: 0.0,
            pole: 0.0,
            noise_mix: 1.0,
            pick_position: 0.0,
            velocity: 0.0,
            length_samples: 0,
            index: 0,
        })
    }

    pub(super) fn configure(&mut self, settings: &Settings, omega: f64) {
        self.noise_mix = f64::from(settings.noise());
        self.pole = corner_pole(omega, PICK_CORNER_HARMONIC, settings.pick_direction());
        self.pick_position = f64::from(settings.pick_position());
    }

    pub(super) fn trigger(&mut self, period_samples: f64, velocity: f64) {
        let delay = (self.pick_position * period_samples).round() as usize;
        self.comb_delay_samples = delay.clamp(1, self.comb.len() - 1);
        self.length_samples = (period_samples.round() as usize).max(1);
        self.index = 0;
        self.velocity = velocity;
    }

    #[cfg(test)]
    pub(super) fn pole(&self) -> f64 {
        self.pole
    }

    pub(super) fn reset(&mut self) {
        self.noise = WhiteNoise::new(self.seed);
        self.comb.fill(0.0);
        self.write = 0;
        self.smoothed = 0.0;
        self.length_samples = 0;
        self.index = 0;
    }

    pub(super) fn process(&mut self) -> f64 {
        let raw = if self.index < self.length_samples {
            let phase =
                std::f64::consts::PI * (self.index as f64 + 0.5) / self.length_samples as f64;
            let shape = phase.sin() * phase.sin();
            let noise = f64::from(self.noise.process());
            self.index += 1;
            self.velocity * ((1.0 - self.noise_mix) * shape + self.noise_mix * noise)
        } else {
            0.0
        };
        self.smoothed = flush_state((1.0 - self.pole) * raw + self.pole * self.smoothed);
        let len = self.comb.len();
        let delayed = self.comb[(self.write + len - self.comb_delay_samples) % len];
        self.comb[self.write] = self.smoothed;
        self.write = (self.write + 1) % len;
        self.smoothed - delayed
    }
}
