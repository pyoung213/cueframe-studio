use std::f64::consts::PI;

pub const STOPBAND_DB: f64 = 100.0;
const LANES: usize = 4;
const STAGE_TAPS: [(usize, usize); 3] = [(95, 0), (35, 1), (31, 1)];

pub fn kaiser_beta(attenuation_db: f64) -> f64 {
    if attenuation_db > 50.0 {
        0.1102 * (attenuation_db - 8.7)
    } else if attenuation_db >= 21.0 {
        0.5842 * (attenuation_db - 21.0).powf(0.4) + 0.07886 * (attenuation_db - 21.0)
    } else {
        0.0
    }
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-17 * sum {
        term *= (0.5 * x / k).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

pub fn half_band(taps: usize, padding: usize) -> Vec<f64> {
    let beta = kaiser_beta(STOPBAND_DB);
    let middle = (taps - 1) as f64 / 2.0;
    let mut design: Vec<f64> = (0..taps)
        .map(|n| {
            let offset = n as f64 - middle;
            let sinc = if offset == 0.0 {
                1.0
            } else if offset.rem_euclid(2.0) == 0.0 {
                0.0
            } else {
                (0.5 * PI * offset).sin() / (0.5 * PI * offset)
            };
            let ratio = offset / middle;
            0.5 * sinc * bessel_i0(beta * (1.0 - ratio * ratio).max(0.0).sqrt()) / bessel_i0(beta)
        })
        .collect();
    let sum: f64 = design.iter().sum();
    design.iter_mut().for_each(|tap| *tap /= sum);
    let mut padded = vec![0.0; padding];
    padded.extend(design);
    padded.extend(std::iter::repeat_n(0.0, padding));
    padded
}

struct History {
    samples: Vec<f64>,
    position: usize,
}

impl History {
    fn new(length: usize) -> Self {
        Self {
            samples: vec![0.0; 2 * length],
            position: 0,
        }
    }

    fn push(&mut self, value: f64) {
        let length = self.samples.len() / 2;
        self.position = (self.position + length - 1) % length;
        self.samples[self.position] = value;
        self.samples[self.position + length] = value;
    }

    fn dot(&self, phase: &Phase) -> f64 {
        match phase {
            Phase::Taps(taps) => {
                let recent = &self.samples[self.position..self.position + taps.len()];
                let mut lanes = [0.0; LANES];
                let (head, tail) = taps.as_chunks::<LANES>();
                let (samples, rest) = recent.as_chunks::<LANES>();
                for (taps, samples) in head.iter().zip(samples) {
                    for lane in 0..LANES {
                        lanes[lane] += taps[lane] * samples[lane];
                    }
                }
                let ends = tail.iter().zip(rest).map(|(tap, x)| tap * x).sum::<f64>();
                (lanes[0] + lanes[1]) + (lanes[2] + lanes[3]) + ends
            }
            Phase::Delay { samples, gain } => gain * self.samples[self.position + samples],
        }
    }

    fn clear(&mut self) {
        self.samples.fill(0.0);
    }
}

enum Phase {
    Taps(Vec<f64>),
    Delay { samples: usize, gain: f64 },
}

impl Phase {
    fn new(taps: Vec<f64>) -> Self {
        let mut nonzero = taps.iter().enumerate().filter(|(_, tap)| **tap != 0.0);
        match (nonzero.next(), nonzero.next()) {
            (Some((samples, &gain)), None) => Self::Delay { samples, gain },
            _ => Self::Taps(taps),
        }
    }
}

struct Stage {
    even: Phase,
    odd: Phase,
    length: usize,
    up: History,
    down_even: History,
    down_odd: History,
}

impl Stage {
    fn new(taps: usize, padding: usize) -> Self {
        let design = half_band(taps, padding);
        let even: Vec<f64> = design.iter().step_by(2).copied().collect();
        let odd: Vec<f64> = design.iter().skip(1).step_by(2).copied().collect();
        Self {
            up: History::new(even.len()),
            down_even: History::new(even.len()),
            down_odd: History::new(odd.len().max(1)),
            length: design.len(),
            even: Phase::new(even),
            odd: Phase::new(odd),
        }
    }

    fn round_trip_delay(&self) -> usize {
        (self.length - 1) / 2
    }

    fn upsample(&mut self, x: f64) -> [f64; 2] {
        self.up.push(x);
        [2.0 * self.up.dot(&self.even), 2.0 * self.up.dot(&self.odd)]
    }

    fn downsample(&mut self, [first, second]: [f64; 2]) -> f64 {
        self.down_even.push(first);
        let output = self.down_even.dot(&self.even) + self.down_odd.dot(&self.odd);
        self.down_odd.push(second);
        output
    }

    fn reset(&mut self) {
        self.up.clear();
        self.down_even.clear();
        self.down_odd.clear();
    }
}

pub struct Oversampler {
    stages: Vec<Stage>,
    scratch: [f64; 8],
}

impl Oversampler {
    pub fn new(factor: usize) -> Option<Self> {
        let count = match factor {
            1 => 0,
            2 => 1,
            4 => 2,
            8 => 3,
            _ => return None,
        };
        Some(Self {
            stages: STAGE_TAPS[..count]
                .iter()
                .map(|&(taps, padding)| Stage::new(taps, padding))
                .collect(),
            scratch: [0.0; 8],
        })
    }

    pub fn factor(&self) -> usize {
        1 << self.stages.len()
    }

    pub fn latency(&self) -> usize {
        self.stages
            .iter()
            .enumerate()
            .map(|(index, stage)| stage.round_trip_delay() >> index)
            .sum()
    }

    pub fn upsample(&mut self, input: f32, output: &mut [f32]) {
        let factor = self.factor();
        self.scratch[0] = f64::from(input);
        for (index, stage) in self.stages.iter_mut().enumerate() {
            let previous = self.scratch;
            for (n, x) in previous[..1 << index].iter().enumerate() {
                let [first, second] = stage.upsample(*x);
                self.scratch[2 * n] = first;
                self.scratch[2 * n + 1] = second;
            }
        }
        for (out, value) in output[..factor].iter_mut().zip(&self.scratch) {
            *out = *value as f32;
        }
    }

    pub fn downsample(&mut self, input: &[f32]) -> f32 {
        let factor = self.factor();
        for (value, sample) in self.scratch.iter_mut().zip(&input[..factor]) {
            *value = f64::from(*sample);
        }
        for (index, stage) in self.stages.iter_mut().enumerate().rev() {
            let width = 1 << index;
            for n in 0..width {
                self.scratch[n] = stage.downsample([self.scratch[2 * n], self.scratch[2 * n + 1]]);
            }
        }
        self.scratch[0] as f32
    }

    pub fn reset(&mut self) {
        self.stages.iter_mut().for_each(Stage::reset);
    }
}

#[cfg(test)]
#[path = "oversample_tests.rs"]
mod tests;
