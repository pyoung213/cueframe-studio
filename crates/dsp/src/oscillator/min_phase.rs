use super::{increment, wrap};
use crate::fft;
use std::f64::consts::{PI, TAU};
use std::sync::Arc;

const MIN_BLEP_TAPS: usize = 128;
const MIN_BLEP_PHASES: usize = 128;
const MIN_BLEP_CUTOFF_CYCLES_PER_SAMPLE: f64 = 0.52;
const MIN_BLEP_KAISER_BETA: f64 = 9.0;
const TABLE_POINTS: usize = MIN_BLEP_TAPS * MIN_BLEP_PHASES;
const CEPSTRUM_SIZE: usize = 1 << 18;
const MAGNITUDE_FLOOR: f64 = 1e-12;
const RING_SIZE: usize = 256;

pub struct MinBlep {
    residuals: Box<[[f64; 2]]>,
    delay_samples: f64,
}

impl Default for MinBlep {
    fn default() -> Self {
        Self::new()
    }
}

impl MinBlep {
    pub fn new() -> Self {
        let impulse = minimum_phase(&windowed_sinc());
        let mut step = integrate(&impulse);
        let end = step[TABLE_POINTS];
        step.iter_mut().for_each(|value| *value /= end);
        let integral = integrate(&step);
        let delay_samples = MIN_BLEP_TAPS as f64 - integral[TABLE_POINTS];
        let phases = MIN_BLEP_PHASES as f64;
        let residuals = step
            .iter()
            .zip(&integral)
            .enumerate()
            .map(|(index, (step, value))| {
                [step - 1.0, value - index as f64 / phases + delay_samples]
            })
            .collect();
        Self {
            residuals,
            delay_samples,
        }
    }

    pub fn delay_samples(&self) -> f64 {
        self.delay_samples
    }

    fn residual(&self, time_samples: f64) -> (f64, f64) {
        let position = time_samples.clamp(0.0, MIN_BLEP_TAPS as f64) * MIN_BLEP_PHASES as f64;
        let index = (position as usize).min(TABLE_POINTS - 1);
        let fraction = position - index as f64;
        let [step, ramp] = self.residuals[index];
        let [next_step, next_ramp] = self.residuals[index + 1];
        (
            step + fraction * (next_step - step),
            ramp + fraction * (next_ramp - ramp),
        )
    }
}

fn wrap_below_one(phase_cycles: f64) -> f64 {
    let phase = wrap(phase_cycles);
    if phase < 1.0 { phase } else { 0.0 }
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-17 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

fn windowed_sinc() -> Vec<f64> {
    let phases = MIN_BLEP_PHASES as f64;
    let span = TABLE_POINTS as f64;
    let mut taps: Vec<f64> = (0..=TABLE_POINTS)
        .map(|index| {
            let time_samples = (index as f64 - span / 2.0) / phases;
            let x = 2.0 * MIN_BLEP_CUTOFF_CYCLES_PER_SAMPLE * time_samples;
            let sinc = if x == 0.0 {
                1.0
            } else {
                (PI * x).sin() / (PI * x)
            };
            let edge = 2.0 * index as f64 / span - 1.0;
            let window = bessel_i0(MIN_BLEP_KAISER_BETA * (1.0 - edge * edge).max(0.0).sqrt())
                / bessel_i0(MIN_BLEP_KAISER_BETA);
            2.0 * MIN_BLEP_CUTOFF_CYCLES_PER_SAMPLE * sinc * window
        })
        .collect();
    let scale = phases / taps.iter().sum::<f64>();
    taps.iter_mut().for_each(|tap| *tap *= scale);
    taps
}

fn minimum_phase(taps: &[f64]) -> Vec<f64> {
    let mut re = vec![0.0; CEPSTRUM_SIZE];
    let mut im = vec![0.0; CEPSTRUM_SIZE];
    re[..taps.len()].copy_from_slice(taps);
    fft::transform(&mut re, &mut im, false);
    for (real, imaginary) in re.iter_mut().zip(im.iter_mut()) {
        *real = real.hypot(*imaginary).max(MAGNITUDE_FLOOR).ln();
        *imaginary = 0.0;
    }
    fft::transform(&mut re, &mut im, true);
    let half = CEPSTRUM_SIZE / 2;
    re[1..half].iter_mut().for_each(|value| *value *= 2.0);
    re[half + 1..].fill(0.0);
    im.fill(0.0);
    fft::transform(&mut re, &mut im, false);
    for (real, imaginary) in re.iter_mut().zip(im.iter_mut()) {
        let magnitude = real.exp();
        (*real, *imaginary) = (magnitude * imaginary.cos(), magnitude * imaginary.sin());
    }
    fft::transform(&mut re, &mut im, true);
    re.truncate(taps.len());
    re
}

fn integrate(samples: &[f64]) -> Vec<f64> {
    let phases = MIN_BLEP_PHASES as f64;
    let mut total = 0.0;
    let mut integral = Vec::with_capacity(samples.len());
    integral.push(0.0);
    for pair in samples.windows(2) {
        total += (pair[0] + pair[1]) / 2.0;
        integral.push(total / phases);
    }
    integral
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinPhaseShape {
    Sine,
    Saw,
    Pulse,
    QuarterPulse,
    EighthPulse,
    FallingRamp,
    Triangle,
}

impl MinPhaseShape {
    pub fn origin(self) -> f64 {
        match self {
            Self::Sine | Self::FallingRamp => 0.0,
            Self::Saw | Self::Pulse => 0.5,
            Self::Triangle => 0.25,
            Self::QuarterPulse => 0.75,
            Self::EighthPulse => 0.875,
        }
    }

    pub fn value(self, phase: f64) -> f64 {
        self.cycle_value(wrap(phase + self.origin()))
    }

    fn slope_per_cycle(self, phase: f64) -> f64 {
        self.cycle_slope(wrap(phase + self.origin()))
    }

    fn shifted(self, phase: f64) -> f64 {
        let shifted = phase + self.origin();
        if shifted < 1.0 {
            shifted
        } else {
            shifted - 1.0
        }
    }

    fn breakpoints(self) -> [(f64, f64, f64); 2] {
        self.cycle_breakpoints()
            .map(|(position, step, slope)| (wrap(position - self.origin()), step, slope))
    }

    fn cycle_value(self, phase: f64) -> f64 {
        match self {
            Self::Sine => (TAU * phase).sin(),
            Self::Saw => 2.0 * phase - 1.0,
            Self::Pulse | Self::QuarterPulse | Self::EighthPulse => {
                let (high_until, high, low) = self.pulse_levels();
                if phase < high_until { high } else { low }
            }
            Self::FallingRamp if phase < 0.5 => 1.0 - 2.0 * phase,
            Self::FallingRamp => 2.0 * phase - 2.0,
            Self::Triangle if phase < 0.5 => 4.0 * phase - 1.0,
            Self::Triangle => 3.0 - 4.0 * phase,
        }
    }

    fn pulse_levels(self) -> (f64, f64, f64) {
        match self {
            Self::QuarterPulse => (0.75, 0.5, -1.5),
            Self::EighthPulse => (0.875, 0.25, -1.75),
            _ => (0.5, 1.0, -1.0),
        }
    }

    fn cycle_slope(self, phase: f64) -> f64 {
        match self {
            Self::Sine => TAU * (TAU * phase).cos(),
            Self::Saw => 2.0,
            Self::Pulse | Self::QuarterPulse | Self::EighthPulse => 0.0,
            Self::FallingRamp if phase < 0.5 => -2.0,
            Self::FallingRamp => 2.0,
            Self::Triangle if phase < 0.5 => 4.0,
            Self::Triangle => -4.0,
        }
    }

    fn cycle_breakpoints(self) -> [(f64, f64, f64); 2] {
        match self {
            Self::Sine => [(0.0, 0.0, 0.0); 2],
            Self::Saw => [(0.0, -2.0, 0.0), (0.0, 0.0, 0.0)],
            Self::Pulse | Self::QuarterPulse | Self::EighthPulse => {
                [(0.0, 2.0, 0.0), (self.pulse_levels().0, -2.0, 0.0)]
            }
            Self::FallingRamp => [(0.0, 1.0, -4.0), (0.5, -1.0, 4.0)],
            Self::Triangle => [(0.0, 0.0, 8.0), (0.5, 0.0, -8.0)],
        }
    }
}

pub struct MinPhaseOscillator {
    table: Arc<MinBlep>,
    shape: MinPhaseShape,
    breakpoints: [(f64, f64, f64); 2],
    phase: f64,
    increment: f64,
    sign: f64,
    ring: [f64; RING_SIZE],
    position: usize,
}

impl MinPhaseOscillator {
    pub fn new(table: Arc<MinBlep>, shape: MinPhaseShape) -> Self {
        let mut oscillator = Self {
            table,
            shape,
            breakpoints: shape.breakpoints(),
            phase: 0.0,
            increment: 0.0,
            sign: 1.0,
            ring: [0.0; RING_SIZE],
            position: 0,
        };
        oscillator.reset(0.0);
        oscillator
    }

    pub fn set_frequency(&mut self, frequency_hz: f32, sample_rate_hz: f32) {
        let next = increment(frequency_hz, sample_rate_hz);
        let slope_change = self.shape.slope_per_cycle(self.phase) * (next - self.increment);
        self.increment = next;
        self.add_residual(0.0, 0.0, slope_change);
    }

    pub fn set_shape(&mut self, shape: MinPhaseShape) {
        let from = self.level();
        self.shape = shape;
        self.breakpoints = shape.breakpoints();
        self.jump_from(from);
    }

    pub fn set_invert(&mut self, invert: bool) {
        self.sign = if invert { -1.0 } else { 1.0 };
    }

    pub fn reset(&mut self, phase_cycles: f64) {
        self.ring = [0.0; RING_SIZE];
        self.phase = self.lead(phase_cycles);
    }

    pub fn retrigger(&mut self, phase_cycles: f64) {
        let from = self.level();
        self.phase = self.lead(phase_cycles);
        self.jump_from(from);
    }

    fn lead(&self, phase_cycles: f64) -> f64 {
        let lead_samples = match self.shape {
            MinPhaseShape::FallingRamp => 0.0,
            _ => self.table.delay_samples,
        };
        wrap_below_one(wrap_below_one(phase_cycles) + lead_samples * self.increment)
    }

    fn level(&self) -> (f64, f64) {
        (
            self.shape.value(self.phase),
            self.shape.slope_per_cycle(self.phase) * self.increment,
        )
    }

    fn jump_from(&mut self, (value, slope): (f64, f64)) {
        let (to_value, to_slope) = self.level();
        self.add_residual(0.0, to_value - value, to_slope - slope);
    }

    pub fn process(&mut self) -> f32 {
        let delay = self.table.delay_samples;
        let held = match self.shape {
            MinPhaseShape::Sine => (TAU * (self.phase - delay * self.increment)).sin(),
            shape => {
                let cycle = shape.shifted(self.phase);
                shape.cycle_value(cycle) - delay * (shape.cycle_slope(cycle) * self.increment)
            }
        };
        let output = held + self.ring[self.position];
        self.ring[self.position] = 0.0;
        self.position = (self.position + 1) % RING_SIZE;
        self.advance();
        (self.sign * output) as f32
    }

    fn advance(&mut self) {
        let (from, increment) = (self.phase, self.increment);
        if increment <= 0.0 {
            return;
        }
        let to = from + increment;
        self.phase = if to < 1.0 { to } else { to - 1.0 };
        for (position, step, slope_change) in self.breakpoints {
            if step == 0.0 && slope_change == 0.0 {
                continue;
            }
            let below = if from < position { -1.0 } else { 0.0 };
            let mut crossing = position + below + 1.0;
            while crossing <= to {
                self.add_residual((to - crossing) / increment, step, slope_change * increment);
                crossing += 1.0;
            }
        }
    }

    fn add_residual(&mut self, since_samples: f64, step: f64, slope_change: f64) {
        if step == 0.0 && slope_change == 0.0 {
            return;
        }
        let table = &*self.table;
        let (wrapped, ahead) = self.ring.split_at_mut(self.position);
        let slots = ahead.iter_mut().chain(wrapped.iter_mut());
        for (offset, slot) in slots.take(MIN_BLEP_TAPS).enumerate() {
            let (step_residual, ramp_residual) = table.residual(since_samples + offset as f64);
            *slot += step * step_residual + slope_change * ramp_residual;
        }
    }
}

#[cfg(test)]
#[path = "min_phase_tests.rs"]
mod tests;
