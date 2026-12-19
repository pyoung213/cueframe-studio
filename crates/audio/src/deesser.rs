//! Stereo-linked dynamic high shelf for voice tracks.
use crate::Frame;

pub struct DeEsser {
    low_state: Frame,
    crossover: f32,
    amount: f32,
    attack: f32,
    release: f32,
    high_power: f32,
    total_power: f32,
    reduction: f32,
}

impl DeEsser {
    pub fn new(rate: f32, amount: f32) -> Self {
        let frequency = (std::f32::consts::PI * 5200.0 / rate).tan();
        let smoothing = |seconds: f32| 1.0 - (-1.0 / (rate * seconds)).exp();
        Self {
            low_state: [0.0; 2],
            crossover: frequency / (1.0 + frequency),
            amount,
            attack: smoothing(0.001),
            release: smoothing(0.055),
            high_power: 0.0,
            total_power: 0.0,
            reduction: 0.0,
        }
    }

    pub fn set_amount(&mut self, amount: f32) {
        self.amount = amount;
    }

    pub fn process(&mut self, frames: &mut [Frame]) {
        for frame in frames {
            let mut high = *frame;
            for (sample, state) in high.iter_mut().zip(&mut self.low_state) {
                let delta = (*sample - *state) * self.crossover;
                *sample -= *state + delta;
                *state += 2.0 * delta;
            }
            let power = |[left, right]: Frame| left * left + right * right;
            self.high_power += self.attack * (power(high) - self.high_power);
            self.total_power += self.attack * (power(*frame) - self.total_power);
            // Require high-frequency dominance and ignore the noise floor.
            let share = self.high_power / (self.total_power + 0.0001);
            let target = ((share - 0.28) * 2.0).clamp(0.0, 0.85) * self.amount;
            let coefficient = if target > self.reduction {
                self.attack
            } else {
                self.release
            };
            self.reduction += coefficient * (target - self.reduction);
            for (sample, treble) in frame.iter_mut().zip(high) {
                *sample -= self.reduction * treble;
            }
        }
    }
}

#[test]
fn sibilance_is_reduced_without_turning_down_vowels() {
    let ratio = |frequency: f32, amount| {
        let mut frames: Vec<_> = (0..4800)
            .map(|index| {
                let sample =
                    0.3 * (index as f32 * frequency * std::f32::consts::TAU / 48000.0).sin();
                [sample, -sample]
            })
            .collect();
        let energy = |frames: &[Frame]| {
            frames[2400..]
                .iter()
                .map(|frame| frame[0].powi(2))
                .sum::<f32>()
        };
        let original = energy(&frames);
        let mut processor = DeEsser::new(48000.0, amount);
        for block in frames.chunks_mut(128) {
            processor.process(block);
        }
        energy(&frames) / original
    };
    assert!((ratio(8000.0, 0.0) - 1.0).abs() < f32::EPSILON);
    assert!(ratio(8000.0, 1.0) < 0.4);
    assert!(ratio(500.0, 1.0) > 0.99);
}
