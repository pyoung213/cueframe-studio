use super::Settings;
use crate::modal::{MAX_MODE_FRACTION, MIN_MODE_HZ};
use std::f64::consts::PI;

pub const INFLECTION: f64 = 0.577_350_269_189_625_8;
pub const PEAK_SLOPE: f64 = 0.649_519_052_838_329;

pub fn flux(u: f64) -> f64 {
    1.0 / (1.0 + u * u)
}

#[derive(Clone, Copy, Debug)]
pub struct Pickup {
    rest: f64,
    reach: f64,
    norm: f64,
    previous_displacement: f64,
    previous_flux: f64,
}

impl Default for Pickup {
    fn default() -> Self {
        Self {
            rest: INFLECTION,
            reach: super::MIN_REACH,
            norm: 0.0,
            previous_displacement: 0.0,
            previous_flux: flux(INFLECTION),
        }
    }
}

impl Pickup {
    pub fn set(&mut self, settings: &Settings, frequency_hz: f64, sample_rate_hz: f64) {
        self.rest = settings.rest();
        self.reach = settings.reach();
        self.norm = if (MIN_MODE_HZ..=MAX_MODE_FRACTION * sample_rate_hz).contains(&frequency_hz) {
            let step = 2.0 * (PI * frequency_hz / sample_rate_hz).sin();
            1.0 / (PEAK_SLOPE * self.reach * step)
        } else {
            0.0
        };
        self.previous_flux = flux(self.rest + self.reach * self.previous_displacement);
    }

    pub fn rest(&self) -> f64 {
        self.rest
    }

    pub fn reset(&mut self) {
        self.previous_displacement = 0.0;
        self.previous_flux = flux(self.rest);
    }

    pub fn process(&mut self, displacement: f64) -> f64 {
        let current = flux(self.rest + self.reach * displacement);
        let voltage = (self.previous_flux - current) * self.norm;
        self.previous_flux = current;
        self.previous_displacement = displacement;
        voltage
    }
}
