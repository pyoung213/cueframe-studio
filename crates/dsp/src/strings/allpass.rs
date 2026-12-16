use crate::subnormal::flush_state;

#[derive(Clone, Copy, Debug, Default)]
pub struct Allpass {
    coefficient: f64,
    input: f64,
    output: f64,
}

impl Allpass {
    pub fn phase_delay(coefficient: f64, omega: f64) -> f64 {
        1.0 - 2.0 * (coefficient * omega.sin()).atan2(1.0 + coefficient * omega.cos()) / omega
    }

    pub fn coefficient_for_delay(delay_samples: f64, omega: f64) -> f64 {
        (omega * (1.0 - delay_samples) * 0.5).sin() / (omega * (1.0 + delay_samples) * 0.5).sin()
    }

    pub fn coefficient(&self) -> f64 {
        self.coefficient
    }

    pub fn set_coefficient(&mut self, coefficient: f64) {
        self.coefficient = coefficient;
    }

    pub fn reset(&mut self) {
        self.input = 0.0;
        self.output = 0.0;
    }

    pub fn process(&mut self, input: f64) -> f64 {
        let output = self.coefficient * (input - self.output) + self.input;
        self.input = input;
        self.output = flush_state(output);
        self.output
    }
}
