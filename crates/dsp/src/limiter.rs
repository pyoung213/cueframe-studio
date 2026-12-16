use crate::dynamics::{Lookahead, TruePeak, coefficient};
use crate::subnormal::flush_subnormal;
use crate::taper::{db_to_gain, gain_to_db};

pub const LOOKAHEAD_MS: f32 = 5.0;
pub const DETECTOR_LATENCY: usize = TruePeak::LATENCY_SAMPLES;
pub const MAX_SAMPLE: f32 = 1e4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub input_db: f32,
    pub ceiling_db: f32,
    pub release_ms: f32,
}

impl Controls {
    pub const NEUTRAL: Self = Self {
        input_db: 0.0,
        ceiling_db: -1.0,
        release_ms: 100.0,
    };
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

struct MovingAverage {
    values: Vec<f64>,
    position: usize,
    sum: f64,
}

impl MovingAverage {
    fn new(length: usize) -> Self {
        Self {
            values: vec![1.0; length],
            position: 0,
            sum: length as f64,
        }
    }

    fn reset(&mut self) {
        self.values.fill(1.0);
        self.position = 0;
        self.sum = self.values.len() as f64;
    }

    fn process(&mut self, value: f64) -> f64 {
        self.sum += value - self.values[self.position];
        self.values[self.position] = value;
        self.position += 1;
        if self.position == self.values.len() {
            self.position = 0;
            self.sum = self.values.iter().sum();
        }
        self.sum / self.values.len() as f64
    }
}

struct Delay<T> {
    samples: Vec<T>,
    position: usize,
}

impl<T: Copy> Delay<T> {
    fn new(length: usize, value: T) -> Self {
        Self {
            samples: vec![value; length],
            position: 0,
        }
    }

    fn reset(&mut self, value: T) {
        self.samples.fill(value);
        self.position = 0;
    }

    fn process(&mut self, value: T) -> T {
        let delayed = self.samples[self.position];
        self.samples[self.position] = value;
        self.position = (self.position + 1) % self.samples.len();
        delayed
    }
}

fn ceiling_db(controls: Controls) -> f32 {
    finite_or_zero(controls.ceiling_db).clamp(-60.0, 0.0)
}

fn drive(sample: f32, gain: f32) -> f32 {
    let driven = sample * gain;
    if driven.is_finite() {
        flush_subnormal(driven.clamp(-MAX_SAMPLE, MAX_SAMPLE))
    } else {
        0.0
    }
}

pub struct Limiter {
    detectors: [TruePeak; 2],
    aligned: Delay<[f32; 2]>,
    hold: Lookahead,
    averages: [MovingAverage; 2],
    audio: Delay<[f32; 2]>,
    ceilings: Delay<f32>,
    reduction_db: f64,
    applied_gain: f64,
    release: f64,
    release_ms: f32,
    sample_rate_hz: f32,
}

impl Limiter {
    pub fn new(controls: Controls, sample_rate_hz: f32) -> Option<Self> {
        let lookahead = (f64::from(LOOKAHEAD_MS) * 1e-3 * f64::from(sample_rate_hz)).round();
        if !(lookahead.is_finite() && lookahead >= 1.0) {
            return None;
        }
        let lookahead = (lookahead as usize).max(2) / 2 * 2;
        let window = lookahead / 2 + 1;
        let latency = lookahead + DETECTOR_LATENCY;
        Some(Self {
            detectors: [TruePeak::new(), TruePeak::new()],
            aligned: Delay::new(DETECTOR_LATENCY, [0.0; 2]),
            hold: Lookahead::new(2 * window - 1)?,
            averages: [MovingAverage::new(window), MovingAverage::new(window)],
            audio: Delay::new(latency, [0.0; 2]),
            ceilings: Delay::new(lookahead, ceiling_db(controls)),
            reduction_db: 0.0,
            applied_gain: 1.0,
            release: coefficient(controls.release_ms, sample_rate_hz)?,
            release_ms: controls.release_ms,
            sample_rate_hz,
        })
    }

    pub fn latency_samples(&self) -> usize {
        self.audio.samples.len()
    }

    pub fn reset(&mut self) {
        self.detectors.iter_mut().for_each(TruePeak::reset);
        self.aligned.reset([0.0; 2]);
        self.hold.reset();
        self.averages.iter_mut().for_each(MovingAverage::reset);
        self.audio.reset([0.0; 2]);
        let newest = self.ceilings.samples[(self.ceilings.position + self.ceilings.samples.len()
            - 1)
            % self.ceilings.samples.len()];
        self.ceilings.reset(newest);
        self.reduction_db = 0.0;
        self.applied_gain = 1.0;
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.reduction_db as f32
    }

    pub fn applied_gain(&self) -> f32 {
        self.applied_gain as f32
    }

    pub fn process(&mut self, frame: [f32; 2], controls: Controls) -> [f32; 2] {
        if controls.release_ms != self.release_ms {
            self.release_ms = controls.release_ms;
            if let Some(release) = coefficient(controls.release_ms, self.sample_rate_hz) {
                self.release = release;
            }
        }
        let input_gain = db_to_gain(finite_or_zero(controls.input_db).clamp(-24.0, 36.0));
        let driven = frame.map(|sample| drive(sample, input_gain));
        let aligned = self.aligned.process(driven);
        let peak = self.detectors[0]
            .process(driven[0])
            .max(self.detectors[1].process(driven[1]))
            .max(aligned[0].abs())
            .max(aligned[1].abs());
        let ceiling_db = ceiling_db(controls);
        let detected_ceiling_db = self.ceilings.process(ceiling_db);
        let required_db = (f64::from(gain_to_db(peak)) - f64::from(ceiling_db)).max(0.0);
        let (_, held_db) = self.hold.process_sidechain(0.0, required_db as f32);
        let held_db = f64::from(held_db);
        self.reduction_db = if held_db >= self.reduction_db {
            held_db
        } else {
            held_db + self.release * (self.reduction_db - held_db)
        };
        let target = f64::from(db_to_gain(-self.reduction_db as f32));
        let [first, second] = &mut self.averages;
        let mut gain = second.process(first.process(target));
        if ceiling_db < detected_ceiling_db {
            gain *= f64::from(db_to_gain(ceiling_db - detected_ceiling_db));
        }
        self.applied_gain = gain;
        self.audio
            .process(driven)
            .map(|sample| (f64::from(sample) * gain) as f32)
    }
}

#[cfg(test)]
#[path = "limiter_tests.rs"]
mod tests;
