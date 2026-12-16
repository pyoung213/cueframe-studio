use super::{Allpass, DISPERSION_STAGES, LoopDesign};
use crate::subnormal::flush_state;
use std::f64::consts::PI;

#[derive(Clone, Copy, Default)]
pub(super) struct Chain {
    loss_gain: f64,
    loss_pole: f64,
    loss_state: f64,
    dispersion: [Allpass; DISPERSION_STAGES],
    tuning: Allpass,
    delay_samples: usize,
}

impl Chain {
    pub(super) fn set(&mut self, design: &LoopDesign) {
        self.loss_gain = design.loss_gain;
        self.loss_pole = design.loss_pole;
        for stage in &mut self.dispersion {
            stage.set_coefficient(design.dispersion_coefficient);
        }
        self.tuning.set_coefficient(design.tuning_coefficient);
        self.delay_samples = design.integer_delay_samples;
    }

    pub(super) fn reset(&mut self) {
        self.loss_state = 0.0;
        self.dispersion.iter_mut().for_each(Allpass::reset);
        self.tuning.reset();
    }

    pub(super) fn read(&self, line: &[f64], write: usize) -> f64 {
        line[(write + line.len() - self.delay_samples) % line.len()]
    }

    pub(super) fn process(&mut self, delayed: f64) -> f64 {
        self.loss_state = flush_state(self.loss_gain * delayed + self.loss_pole * self.loss_state);
        let dispersed = self
            .dispersion
            .iter_mut()
            .fold(self.loss_state, |sample, stage| stage.process(sample));
        self.tuning.process(dispersed)
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Tail {
    chain: Chain,
    window: usize,
    left: usize,
}

impl Tail {
    pub(super) fn start(&mut self, chain: Chain) {
        self.chain = chain;
        self.window = chain.delay_samples;
        self.left = chain.delay_samples;
    }

    pub(super) fn left(&self) -> usize {
        self.left
    }

    pub(super) fn stop(&mut self) {
        self.left = 0;
    }

    pub(super) fn process(&mut self, line: &[f64], write: usize) -> f64 {
        if self.left == 0 {
            return 0.0;
        }
        let position = (self.window - self.left) as f64 / self.window as f64;
        self.left -= 1;
        let fade = 0.5 + 0.5 * (PI * position).cos();
        fade * self.chain.process(self.chain.read(line, write))
    }
}
