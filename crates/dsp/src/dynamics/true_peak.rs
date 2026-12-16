const FIRST: [f64; 12] = [
    0.0017089843750,
    0.0109863281250,
    -0.0196533203125,
    0.0332031250000,
    -0.0594482421875,
    0.1373291015625,
    0.9721679687500,
    -0.1022949218750,
    0.0476074218750,
    -0.0266113281250,
    0.0148925781250,
    -0.0083007812500,
];
const SECOND: [f64; 12] = [
    -0.0291748046875,
    0.0292968750000,
    -0.0517578125000,
    0.0891113281250,
    -0.1665039062500,
    0.4650878906250,
    0.7797851562500,
    -0.2003173828125,
    0.1015625000000,
    -0.0582275390625,
    0.0330810546875,
    -0.0189208984375,
];
const TAPS: usize = FIRST.len();

pub struct TruePeak {
    history: [f64; 2 * TAPS],
    position: usize,
}

impl Default for TruePeak {
    fn default() -> Self {
        Self::new()
    }
}

impl TruePeak {
    pub const OVERSAMPLING: usize = 4;
    pub const LATENCY_SAMPLES: usize = 6;

    pub fn new() -> Self {
        Self {
            history: [0.0; 2 * TAPS],
            position: 0,
        }
    }

    pub fn reset(&mut self) {
        self.history = [0.0; 2 * TAPS];
        self.position = 0;
    }

    fn phase(&self, coefficients: &[f64; TAPS], reversed: bool) -> f64 {
        let recent = &self.history[self.position..self.position + TAPS];
        let mut sum = 0.0;
        for (k, x) in recent.iter().enumerate() {
            let tap = if reversed { TAPS - 1 - k } else { k };
            sum += coefficients[tap] * x;
        }
        sum
    }

    pub fn interpolate(&mut self, input: f32) -> [f32; 4] {
        let x = if input.is_finite() {
            f64::from(input)
        } else {
            0.0
        };
        self.position = (self.position + TAPS - 1) % TAPS;
        self.history[self.position] = x;
        self.history[self.position + TAPS] = x;
        [
            self.phase(&FIRST, false),
            self.phase(&SECOND, false),
            self.phase(&SECOND, true),
            self.phase(&FIRST, true),
        ]
        .map(|value| value as f32)
    }

    pub fn process(&mut self, input: f32) -> f32 {
        self.interpolate(input)
            .iter()
            .fold(0.0, |peak, value| peak.max(value.abs()))
    }
}

#[cfg(test)]
#[path = "true_peak_tests.rs"]
mod tests;
