use crate::subnormal::flush_state;

pub fn coefficient(time_ms: f32, sample_rate_hz: f32) -> Option<f64> {
    if !(time_ms.is_finite()
        && time_ms >= 0.0
        && sample_rate_hz.is_finite()
        && sample_rate_hz > 0.0)
    {
        return None;
    }
    let samples = f64::from(time_ms) * 1e-3 * f64::from(sample_rate_hz);
    Some(if samples == 0.0 {
        0.0
    } else {
        (-samples.recip()).exp()
    })
}

fn finite_or_zero(value: f32) -> f64 {
    if value.is_finite() {
        f64::from(value)
    } else {
        0.0
    }
}

pub struct Ballistics {
    attack: f64,
    release: f64,
    state: f64,
}

impl Ballistics {
    pub fn new(attack_ms: f32, release_ms: f32, sample_rate_hz: f32) -> Option<Self> {
        Some(Self {
            attack: coefficient(attack_ms, sample_rate_hz)?,
            release: coefficient(release_ms, sample_rate_hz)?,
            state: 0.0,
        })
    }

    pub fn set_times(&mut self, attack_ms: f32, release_ms: f32, sample_rate_hz: f32) -> bool {
        match (
            coefficient(attack_ms, sample_rate_hz),
            coefficient(release_ms, sample_rate_hz),
        ) {
            (Some(attack), Some(release)) => {
                self.attack = attack;
                self.release = release;
                true
            }
            _ => false,
        }
    }

    pub fn reset(&mut self, value: f32) {
        self.state = finite_or_zero(value);
    }

    pub fn process(&mut self, target: f32) -> f32 {
        let target = finite_or_zero(target);
        let c = if target > self.state {
            self.attack
        } else {
            self.release
        };
        self.state = flush_state(c * self.state + (1.0 - c) * target);
        self.state as f32
    }
}

pub struct PeakDetector(Ballistics);

impl PeakDetector {
    pub fn new(attack_ms: f32, release_ms: f32, sample_rate_hz: f32) -> Option<Self> {
        Ballistics::new(attack_ms, release_ms, sample_rate_hz).map(Self)
    }

    pub fn set_times(&mut self, attack_ms: f32, release_ms: f32, sample_rate_hz: f32) -> bool {
        self.0.set_times(attack_ms, release_ms, sample_rate_hz)
    }

    pub fn reset(&mut self) {
        self.0.reset(0.0);
    }

    pub fn process(&mut self, input: f32) -> f32 {
        self.0.process(input.abs())
    }
}

pub struct RmsDetector {
    coefficient: f64,
    mean_square: f64,
}

impl RmsDetector {
    pub fn new(time_constant_ms: f32, sample_rate_hz: f32) -> Option<Self> {
        Some(Self {
            coefficient: coefficient(time_constant_ms, sample_rate_hz)?,
            mean_square: 0.0,
        })
    }

    pub fn set_time_constant(&mut self, time_constant_ms: f32, sample_rate_hz: f32) -> bool {
        coefficient(time_constant_ms, sample_rate_hz)
            .map(|c| self.coefficient = c)
            .is_some()
    }

    pub fn reset(&mut self) {
        self.mean_square = 0.0;
    }

    pub fn process(&mut self, input: f32) -> f32 {
        let x = finite_or_zero(input);
        self.process_power(x * x)
    }

    pub(crate) fn process_power(&mut self, power: f64) -> f32 {
        let power = if power.is_finite() {
            power.max(0.0)
        } else {
            0.0
        };
        let c = self.coefficient;
        self.mean_square = flush_state(c * self.mean_square + (1.0 - c) * power);
        self.mean_square.sqrt() as f32
    }
}

#[cfg(test)]
#[path = "ballistics_tests.rs"]
mod tests;
