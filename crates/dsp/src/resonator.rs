use crate::filter::{Biquad, Design, Response};

pub const MAX_MODES: usize = 32;
pub const LN_1000: f64 = 6.907_755_278_982_137;
pub const MIN_MODE_DECAY_S: f32 = 1e-3;
pub const MAX_MODE_DECAY_S: f32 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub frequency_hz: f32,
    pub decay_s: f32,
    pub gain: f32,
}

impl Mode {
    pub fn quality(self) -> f32 {
        let decay_s = if self.decay_s.is_nan() {
            MIN_MODE_DECAY_S
        } else {
            self.decay_s.clamp(MIN_MODE_DECAY_S, MAX_MODE_DECAY_S)
        };
        (std::f64::consts::PI * f64::from(self.frequency_hz) * f64::from(decay_s) / LN_1000) as f32
    }
}

pub struct ResonatorBank {
    sample_rate_hz: f32,
    filters: Vec<Biquad>,
    gains: [f64; MAX_MODES],
    count: usize,
}

impl ResonatorBank {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        let placeholder = Design::new(
            Response::BandPass,
            sample_rate_hz * 0.25,
            1.0,
            sample_rate_hz,
        )?;
        let mut filters = Vec::new();
        filters.try_reserve_exact(MAX_MODES).ok()?;
        for _ in 0..MAX_MODES {
            filters.push(Biquad::new(placeholder)?);
        }
        Some(Self {
            sample_rate_hz,
            filters,
            gains: [0.0; MAX_MODES],
            count: 0,
        })
    }

    pub fn set_modes(&mut self, modes: &[Mode]) {
        self.count = modes.len().min(MAX_MODES);
        for ((mode, filter), gain) in modes.iter().zip(&mut self.filters).zip(&mut self.gains) {
            let designed = Design::new(
                Response::BandPass,
                mode.frequency_hz,
                mode.quality(),
                self.sample_rate_hz,
            )
            .is_some_and(|design| filter.set_design(design));
            *gain = if designed && mode.gain.is_finite() {
                f64::from(mode.gain)
            } else {
                0.0
            };
        }
    }

    pub fn reset(&mut self) {
        self.filters.iter_mut().for_each(Biquad::reset);
    }

    pub fn process(&mut self, input: f32) -> f32 {
        self.filters[..self.count]
            .iter_mut()
            .zip(self.gains)
            .fold(0.0, |sum, (filter, gain)| {
                sum + gain * f64::from(filter.process(input))
            }) as f32
    }
}

#[cfg(test)]
#[path = "resonator_tests.rs"]
mod tests;
