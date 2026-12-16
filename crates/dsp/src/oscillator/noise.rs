#[derive(Clone)]
pub struct WhiteNoise {
    state: u32,
}

impl WhiteNoise {
    pub const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9 } else { seed },
        }
    }

    pub fn process(&mut self) -> f32 {
        self.sample() as f32
    }

    pub(crate) fn sample(&mut self) -> f64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 17;
        self.state ^= self.state << 5;
        f64::from(self.state) / f64::from(u32::MAX) * 2.0 - 1.0
    }
}

const PINK_POLES: [f64; 6] = [0.99886, 0.99332, 0.96900, 0.86650, 0.55000, -0.7616];
const PINK_GAINS: [f64; 6] = [
    0.0555179, 0.0750759, 0.1538520, 0.3104856, 0.5329522, -0.0168980,
];
const PINK_DIRECT: f64 = 0.5362;
const PINK_DELAYED: f64 = 0.115926;
pub const PINK_SCALE: f64 = 0.11;

pub struct PinkNoise {
    white: WhiteNoise,
    poles: [f64; 6],
    previous: f64,
}

impl PinkNoise {
    pub fn new(seed: u32) -> Self {
        Self {
            white: WhiteNoise::new(seed),
            poles: [0.0; 6],
            previous: 0.0,
        }
    }

    pub fn process(&mut self) -> f32 {
        let white = f64::from(self.white.process());
        let mut sum = 0.0;
        for ((state, pole), gain) in self.poles.iter_mut().zip(PINK_POLES).zip(PINK_GAINS) {
            *state = pole * *state + white * gain;
            sum += *state;
        }
        let output = sum + self.previous + white * PINK_DIRECT;
        self.previous = white * PINK_DELAYED;
        (output * PINK_SCALE) as f32
    }
}
