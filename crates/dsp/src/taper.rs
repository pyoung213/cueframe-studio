#[derive(Clone, Copy)]
pub struct LogRange {
    min: f64,
    max: f64,
    log_span: f64,
}

impl LogRange {
    pub fn new(min: f32, max: f32) -> Option<Self> {
        if !(min > 0.0 && min < max && max.is_finite()) {
            return None;
        }
        let (min, max) = (f64::from(min), f64::from(max));
        Some(Self {
            min,
            max,
            log_span: (max / min).ln(),
        })
    }

    pub fn from_db(min_db: f32, max_db: f32) -> Option<Self> {
        Self::new(db_to_gain(min_db), db_to_gain(max_db))
    }

    pub fn value_at(&self, position: f32) -> f32 {
        (self.min * (self.log_span * f64::from(position.clamp(0.0, 1.0))).exp()) as f32
    }

    pub fn position_of(&self, value: f32) -> f32 {
        ((f64::from(value).clamp(self.min, self.max) / self.min).ln() / self.log_span) as f32
    }
}

pub fn db_to_gain(db: f32) -> f32 {
    10.0_f64.powf(f64::from(db) / 20.0) as f32
}

pub fn gain_to_db(gain: f32) -> f32 {
    (20.0 * f64::from(gain).log10()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decibels_map_doubling_and_silence_to_their_analytic_values() {
        assert!((gain_to_db(2.0) - 6.0206).abs() < 1e-5);
        assert_eq!(gain_to_db(0.0), f32::NEG_INFINITY);
        assert_eq!(db_to_gain(f32::NEG_INFINITY), 0.0);
        assert!((db_to_gain(-20.0) - 0.1).abs() < f32::EPSILON);
    }

    #[test]
    fn frequency_taper_midpoint_is_the_geometric_mean() {
        let range = LogRange::new(50.0, 5000.0).unwrap();
        assert!((range.value_at(0.5) - 500.0).abs() < 1e-4);
        assert_eq!(range.position_of(500.0), 0.5);
        assert_eq!(range.value_at(-1.0), 50.0);
        assert_eq!(range.position_of(f32::INFINITY), 1.0);
        assert!(LogRange::new(0.0, 2.0).is_none());
    }
}
