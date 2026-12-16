#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GainComputer {
    threshold_db: f32,
    inverse_ratio: f32,
    knee_db: f32,
}

impl GainComputer {
    pub fn new(threshold_db: f32, ratio: f32, knee_db: f32) -> Option<Self> {
        if !(threshold_db.is_finite() && ratio >= 1.0 && knee_db.is_finite() && knee_db >= 0.0) {
            return None;
        }
        Some(Self {
            threshold_db,
            inverse_ratio: ratio.recip(),
            knee_db,
        })
    }

    pub fn output_db(&self, input_db: f32) -> f32 {
        if input_db == f32::INFINITY && self.inverse_ratio == 0.0 {
            return self.threshold_db;
        }
        input_db + self.gain_db(input_db)
    }

    pub fn gain_db(&self, input_db: f32) -> f32 {
        if input_db.is_nan() || input_db == f32::NEG_INFINITY {
            return 0.0;
        }
        let over = input_db - self.threshold_db;
        let half_knee = 0.5 * self.knee_db;
        let slope = self.inverse_ratio - 1.0;
        if over <= -half_knee {
            0.0
        } else if over < half_knee {
            let into = over + half_knee;
            slope * into * into / (2.0 * self.knee_db)
        } else {
            slope * over
        }
    }
}

#[cfg(test)]
#[path = "gain_computer_tests.rs"]
mod tests;
