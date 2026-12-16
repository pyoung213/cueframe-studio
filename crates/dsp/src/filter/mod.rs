mod biquad;
pub mod ladder;
pub mod moog;
mod state_variable;

pub use biquad::Biquad;
pub use state_variable::StateVariable;

#[derive(Clone, Copy)]
pub enum Response {
    LowPass,
    HighPass,
    BandPass,
    Notch,
    AllPass,
    LowShelf { gain_db: f32 },
    HighShelf { gain_db: f32 },
    Peak { gain_db: f32 },
}

#[derive(Clone, Copy)]
pub struct Design {
    response: Response,
    omega: f64,
    inverse_q: f64,
    amplitude: f64,
}

impl Design {
    pub fn new(response: Response, cutoff_hz: f32, q: f32, sample_rate_hz: f32) -> Option<Self> {
        if !(sample_rate_hz.is_finite()
            && cutoff_hz > 0.0
            && cutoff_hz < sample_rate_hz * 0.5
            && q.is_finite()
            && q > 0.0)
        {
            return None;
        }
        let gain_db = match response {
            Response::LowShelf { gain_db }
            | Response::HighShelf { gain_db }
            | Response::Peak { gain_db } => gain_db,
            _ => 0.0,
        };
        let amplitude = 10.0_f64.powf(f64::from(gain_db) / 40.0);
        if !((amplitude * amplitude) as f32).is_normal() {
            return None;
        }
        Some(Self {
            response,
            amplitude,
            omega: std::f64::consts::TAU * f64::from(cutoff_hz) / f64::from(sample_rate_hz),
            inverse_q: 1.0 / f64::from(q),
        })
    }
}

impl Design {
    pub fn magnitude_at(&self, frequency_hz: f32, sample_rate_hz: f32) -> f64 {
        let warped = (std::f64::consts::PI * f64::from(frequency_hz) / f64::from(sample_rate_hz))
            .tan()
            / (self.omega * 0.5).tan();
        let (numerator, denominator) = self.prototype();
        let at = |[s2, s1, s0]: [f64; 3]| (s0 - s2 * warped * warped).hypot(s1 * warped);
        at(numerator) / at(denominator)
    }

    fn prototype(&self) -> ([f64; 3], [f64; 3]) {
        let k = self.inverse_q;
        let a = self.amplitude;
        let unity = [1.0, k, 1.0];
        match self.response {
            Response::LowPass => ([0.0, 0.0, 1.0], unity),
            Response::HighPass => ([1.0, 0.0, 0.0], unity),
            Response::BandPass => ([0.0, k, 0.0], unity),
            Response::Notch => ([1.0, 0.0, 1.0], unity),
            Response::AllPass => ([1.0, -k, 1.0], unity),
            Response::Peak { .. } => ([1.0, k * a, 1.0], [1.0, k / a, 1.0]),
            Response::LowShelf { .. } => ([a, k * a * a.sqrt(), a * a], [a, k * a.sqrt(), 1.0]),
            Response::HighShelf { .. } => ([a * a, k * a * a.sqrt(), a], [1.0, k * a.sqrt(), a]),
        }
    }
}
