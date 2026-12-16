pub struct LinearRamp {
    current: f64,
    target: f64,
    increment: f64,
    remaining: u32,
}

impl LinearRamp {
    pub fn new(initial: f32) -> Self {
        Self {
            current: f64::from(initial),
            target: f64::from(initial),
            increment: 0.0,
            remaining: 0,
        }
    }

    pub fn set_target(&mut self, target: f32, samples: u32) {
        self.remaining = samples;
        self.target = f64::from(target);
        if samples == 0 {
            self.current = self.target;
        } else {
            self.increment = (self.target - self.current) / f64::from(samples);
        }
    }

    pub fn is_settled(&self) -> bool {
        self.remaining == 0
    }

    pub fn finish(&mut self) {
        self.remaining = 0;
        self.current = self.target;
    }

    pub fn next_value(&mut self) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            self.current = if self.remaining == 0 {
                self.target
            } else {
                self.current + self.increment
            };
        }
        self.current as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retargeted_ramp_starts_from_the_last_value_and_lands_exactly() {
        let mut ramp = LinearRamp::new(0.0);
        ramp.set_target(1.0, 4);
        assert_eq!(ramp.next_value(), 0.25);
        ramp.set_target(-0.75, 2);
        assert_eq!(
            [ramp.next_value(), ramp.next_value(), ramp.next_value()],
            [-0.25, -0.75, -0.75]
        );
        ramp.set_target(0.0, 0);
        assert_eq!(ramp.next_value(), 0.0);
    }
}
