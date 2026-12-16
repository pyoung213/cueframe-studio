#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Tanh,
    SoftClip,
    HardClip,
    BiasedTanh { bias: f64 },
}

pub const ILL_CONDITIONED_STEP: f64 = 1e-5;

impl Curve {
    pub fn shape(self, x: f64) -> f64 {
        match self {
            Self::Tanh => x.tanh(),
            Self::SoftClip if x.abs() <= 1.0 => 1.5 * x - 0.5 * x * x * x,
            Self::SoftClip => x.signum(),
            Self::HardClip => x.clamp(-1.0, 1.0),
            Self::BiasedTanh { bias } => (x + bias).tanh() - bias.tanh(),
        }
    }

    pub fn antiderivative(self, x: f64) -> f64 {
        match self {
            Self::Tanh => log_cosh(x),
            Self::SoftClip if x.abs() <= 1.0 => 0.75 * x * x - 0.125 * x.powi(4),
            Self::SoftClip => x.abs() - 0.375,
            Self::HardClip if x.abs() <= 1.0 => 0.5 * x * x,
            Self::HardClip => x.abs() - 0.5,
            Self::BiasedTanh { bias } => log_cosh(x + bias) - log_cosh(bias) - x * bias.tanh(),
        }
    }
}

fn log_cosh(x: f64) -> f64 {
    let magnitude = x.abs();
    magnitude + (-2.0 * magnitude).exp().ln_1p() - std::f64::consts::LN_2
}

pub struct AntialiasedShaper {
    curve: Curve,
    previous: f64,
    previous_antiderivative: f64,
}

impl AntialiasedShaper {
    pub fn new(curve: Curve) -> Self {
        Self {
            curve,
            previous: 0.0,
            previous_antiderivative: curve.antiderivative(0.0),
        }
    }

    pub fn reset(&mut self) {
        self.previous = 0.0;
        self.previous_antiderivative = self.curve.antiderivative(0.0);
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let x = f64::from(input);
        let antiderivative = self.curve.antiderivative(x);
        let step = x - self.previous;
        let output = if step.abs() < ILL_CONDITIONED_STEP {
            self.curve.shape(0.5 * (x + self.previous))
        } else {
            (antiderivative - self.previous_antiderivative) / step
        };
        self.previous = x;
        self.previous_antiderivative = antiderivative;
        output as f32
    }
}

#[cfg(test)]
#[path = "shaper_tests.rs"]
mod tests;
