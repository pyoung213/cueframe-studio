use super::{Design, Response};
use crate::subnormal::{flush_state, flush_subnormal};

pub struct Biquad {
    numerator: [f64; 3],
    feedback: [f64; 2],
    state: [f64; 2],
}

impl Biquad {
    pub fn new(design: Design) -> Option<Self> {
        let (numerator, [a0, a1, a2]) = coefficients(design);
        let [a1, a2] = [a1 / a0, a2 / a0];
        if !(1.0 + a1 + a2 > 0.0 && 1.0 - a1 + a2 > 0.0 && a2.abs() < 1.0) {
            return None;
        }
        Some(Self {
            numerator: numerator.map(|b| b / a0),
            feedback: [a1, a2],
            state: [0.0; 2],
        })
    }

    pub fn set_design(&mut self, design: Design) -> bool {
        let Some(updated) = Self::new(design) else {
            return false;
        };
        self.numerator = updated.numerator;
        self.feedback = updated.feedback;
        true
    }

    pub fn reset(&mut self) {
        self.state = [0.0; 2];
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let x = f64::from(flush_subnormal(input));
        let [b0, b1, b2] = self.numerator;
        let [a1, a2] = self.feedback;
        let y = b0 * x + self.state[0];
        self.state = [
            flush_state(b1 * x - a1 * y + self.state[1]),
            flush_state(b2 * x - a2 * y),
        ];
        flush_subnormal(y as f32)
    }
}

fn coefficients(design: Design) -> ([f64; 3], [f64; 3]) {
    let (sin, cos) = design.omega.sin_cos();
    let alpha = sin * design.inverse_q * 0.5;
    let denominator = [1.0 + alpha, -2.0 * cos, 1.0 - alpha];
    let a = design.amplitude;
    let numerator = match design.response {
        Response::LowPass => {
            let b = (design.omega * 0.5).sin().powi(2);
            [b, 2.0 * b, b]
        }
        Response::HighPass => {
            let b = (design.omega * 0.5).cos().powi(2);
            [b, -2.0 * b, b]
        }
        Response::BandPass => [alpha, 0.0, -alpha],
        Response::Notch => [1.0, -2.0 * cos, 1.0],
        Response::AllPass => [1.0 - alpha, -2.0 * cos, 1.0 + alpha],
        Response::Peak { .. } => {
            return (
                [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
                [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
            );
        }
        Response::LowShelf { .. } => return low_shelf(a, cos, alpha),
        Response::HighShelf { .. } => {
            let (mut b, mut d) = low_shelf(a, -cos, alpha);
            b[1] = -b[1];
            d[1] = -d[1];
            return (b, d);
        }
    };
    (numerator, denominator)
}

fn low_shelf(amplitude: f64, cos: f64, alpha: f64) -> ([f64; 3], [f64; 3]) {
    let sum = amplitude + 1.0;
    let difference = amplitude - 1.0;
    let damping = 2.0 * amplitude.sqrt() * alpha;
    let numerator_sum = sum - difference * cos;
    let denominator_sum = sum + difference * cos;
    (
        [
            (numerator_sum + damping) * amplitude,
            2.0 * amplitude * (difference - sum * cos),
            (numerator_sum - damping) * amplitude,
        ],
        [
            denominator_sum + damping,
            -2.0 * (difference + sum * cos),
            denominator_sum - damping,
        ],
    )
}
