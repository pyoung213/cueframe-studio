use super::{Design, Response};
use crate::subnormal::{flush_state, flush_subnormal};

#[derive(Clone)]
pub struct StateVariable {
    solve_coefficients: [f64; 3],
    mix: [f64; 3],
    state: [f64; 2],
}

impl StateVariable {
    pub fn new(design: Design) -> Self {
        let mut g = (design.omega * 0.5).tan();
        let mut k = design.inverse_q;
        let a = design.amplitude;
        let mix = match design.response {
            Response::LowPass => [0.0, 0.0, 1.0],
            Response::HighPass => [1.0, -k, -1.0],
            Response::BandPass => [0.0, k, 0.0],
            Response::Notch => [1.0, -k, 0.0],
            Response::AllPass => [1.0, -2.0 * k, 0.0],
            Response::Peak { .. } => {
                k /= a;
                [1.0, k * (a * a - 1.0), 0.0]
            }
            Response::LowShelf { .. } => {
                g /= a.sqrt();
                [1.0, k * (a - 1.0), a * a - 1.0]
            }
            Response::HighShelf { .. } => {
                g *= a.sqrt();
                [a * a, k * a * (1.0 - a), 1.0 - a * a]
            }
        };
        let a1 = (1.0 + g * (g + k)).recip();
        Self {
            solve_coefficients: [a1, g * a1, g * g * a1],
            mix,
            state: [0.0; 2],
        }
    }

    pub fn set_design(&mut self, design: Design) {
        let updated = Self::new(design);
        self.solve_coefficients = updated.solve_coefficients;
        self.mix = updated.mix;
    }

    pub fn reset(&mut self) {
        self.state = [0.0; 2];
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let x = f64::from(flush_subnormal(input));
        let [s1, s2] = self.state;
        let [a1, a2, a3] = self.solve_coefficients;
        let band = a1 * s1 + a2 * (x - s2);
        let low = s2 + a2 * s1 + a3 * (x - s2);
        self.state = [flush_state(2.0 * band - s1), flush_state(2.0 * low - s2)];
        let [direct, band_gain, low_gain] = self.mix;
        flush_subnormal((direct * x + band_gain * band + low_gain * low) as f32)
    }
}
