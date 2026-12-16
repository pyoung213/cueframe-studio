mod min_phase;
mod noise;
pub mod unison;
mod wavetable;

pub use min_phase::{MinBlep, MinPhaseOscillator, MinPhaseShape};
pub use noise::{PinkNoise, WhiteNoise};
pub use wavetable::{MAX_TABLE_SIZE, MIN_TABLE_SIZE, Wavetable, WavetableOscillator};

use std::f64::consts::TAU;

pub const MAX_INCREMENT: f64 = 0.5;
pub const MIN_PULSE_WIDTH: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Sine,
    Saw,
    Pulse { width: f64 },
    Triangle,
}

impl Shape {
    fn width(self) -> f64 {
        match self {
            Self::Pulse { width } => width.clamp(MIN_PULSE_WIDTH, 1.0 - MIN_PULSE_WIDTH),
            _ => 0.5,
        }
    }

    pub fn value(self, phase: f64) -> f64 {
        match self {
            Self::Sine => (TAU * phase).sin(),
            Self::Saw => 2.0 * phase - 1.0,
            Self::Pulse { .. } if phase < self.width() => 1.0,
            Self::Pulse { .. } => -1.0,
            Self::Triangle if phase < 0.5 => 4.0 * phase - 1.0,
            Self::Triangle => 3.0 - 4.0 * phase,
        }
    }

    fn slope_per_cycle(self, phase: f64) -> f64 {
        match self {
            Self::Sine => TAU * (TAU * phase).cos(),
            Self::Saw => 2.0,
            Self::Pulse { .. } => 0.0,
            Self::Triangle if phase < 0.5 => 4.0,
            Self::Triangle => -4.0,
        }
    }

    fn breakpoints(self) -> [(f64, f64, f64); 2] {
        match self {
            Self::Sine => [(0.0, 0.0, 0.0); 2],
            Self::Saw => [(0.0, -2.0, 0.0), (0.0, 0.0, 0.0)],
            Self::Pulse { .. } => [(0.0, 2.0, 0.0), (self.width(), -2.0, 0.0)],
            Self::Triangle => [(0.0, 0.0, 8.0), (0.5, 0.0, -8.0)],
        }
    }
}

pub struct Oscillator {
    shape: Shape,
    phase: f64,
    increment: f64,
    held: f64,
    master_phase: f64,
    master_increment: Option<f64>,
    jump_from: Option<(f64, f64)>,
}

impl Oscillator {
    pub const LATENCY_SAMPLES: usize = 1;

    pub fn new(shape: Shape) -> Self {
        Self {
            shape,
            phase: 0.0,
            increment: 0.0,
            held: 0.0,
            master_phase: 0.0,
            master_increment: None,
            jump_from: Some((0.0, 0.0)),
        }
    }

    pub fn set_shape(&mut self, shape: Shape) {
        self.mark_jump();
        self.shape = shape;
    }

    pub fn set_frequency(&mut self, frequency_hz: f32, sample_rate_hz: f32) {
        self.increment = increment(frequency_hz, sample_rate_hz);
    }

    pub fn set_sync(&mut self, master_hz: Option<f32>, sample_rate_hz: f32) {
        if self.master_increment.is_none() {
            self.master_phase = 0.0;
        }
        self.master_increment = master_hz.map(|hz| increment(hz, sample_rate_hz));
    }

    pub fn reset(&mut self, phase_cycles: f64) {
        self.phase = wrap(phase_cycles);
        self.master_phase = 0.0;
        self.held = 0.0;
        self.jump_from = Some((0.0, 0.0));
    }

    pub fn retrigger(&mut self, phase_cycles: f64) {
        self.mark_jump();
        self.phase = wrap(phase_cycles);
        self.master_phase = 0.0;
    }

    fn mark_jump(&mut self) {
        let (shape, phase) = (self.shape, self.phase);
        self.jump_from
            .get_or_insert_with(|| (shape.value(phase), shape.slope_per_cycle(phase)));
    }

    pub fn process(&mut self) -> f32 {
        let mut corrections = Corrections::default();
        let start = self.phase;
        if let Some((value, slope_per_cycle)) = self.jump_from.take() {
            let step = self.shape.value(start) - value;
            let slope_change =
                (self.shape.slope_per_cycle(start) - slope_per_cycle) * self.increment;
            corrections.add(1.0, step, slope_change);
        }
        match self.sync_offset() {
            Some(after_sync) => {
                let before = 1.0 - after_sync;
                let at_sync = start + before * self.increment;
                self.crossings(start, before, after_sync, &mut corrections);
                let reset_phase = at_sync.rem_euclid(1.0);
                let step = self.shape.value(0.0) - self.shape.value(reset_phase);
                let slope_change = (self.shape.slope_per_cycle(0.0)
                    - self.shape.slope_per_cycle(reset_phase))
                    * self.increment;
                corrections.add(after_sync, step, slope_change);
                self.crossings(0.0, after_sync, 0.0, &mut corrections);
                self.phase = after_sync * self.increment;
            }
            None => {
                self.crossings(start, 1.0, 0.0, &mut corrections);
                self.phase = start + self.increment;
            }
        }
        self.phase = self.phase.rem_euclid(1.0);
        let output = self.held + corrections.previous;
        self.held = self.shape.value(self.phase) + corrections.current;
        output as f32
    }

    fn sync_offset(&mut self) -> Option<f64> {
        let master = self.master_increment?;
        self.master_phase += master;
        if self.master_phase < 1.0 || master <= 0.0 {
            return None;
        }
        self.master_phase -= 1.0;
        Some((self.master_phase / master).min(1.0))
    }

    fn crossings(&self, from: f64, samples: f64, end_offset: f64, corrections: &mut Corrections) {
        if self.increment <= 0.0 || samples <= 0.0 {
            return;
        }
        let to = from + samples * self.increment;
        for (position, step, slope_change) in self.shape.breakpoints() {
            if step == 0.0 && slope_change == 0.0 {
                continue;
            }
            let mut crossing = position + (from - position).floor() + 1.0;
            if crossing <= from {
                crossing += 1.0;
            }
            while crossing <= to {
                let since = (to - crossing) / self.increment + end_offset;
                corrections.add(since, step, slope_change * self.increment);
                crossing += 1.0;
            }
        }
    }
}

fn wrap(phase_cycles: f64) -> f64 {
    if phase_cycles.is_finite() {
        phase_cycles.rem_euclid(1.0)
    } else {
        0.0
    }
}

fn increment(frequency_hz: f32, sample_rate_hz: f32) -> f64 {
    if !(frequency_hz.is_finite() && sample_rate_hz.is_finite() && sample_rate_hz > 0.0) {
        return 0.0;
    }
    (f64::from(frequency_hz) / f64::from(sample_rate_hz)).clamp(0.0, MAX_INCREMENT)
}

#[derive(Default)]
struct Corrections {
    previous: f64,
    current: f64,
}

impl Corrections {
    fn add(&mut self, since: f64, step: f64, slope_change: f64) {
        let since = since.clamp(0.0, 1.0);
        let until = 1.0 - since;
        self.previous += step * since * since / 2.0 + slope_change * since.powi(3) / 6.0;
        self.current += -step * until * until / 2.0 + slope_change * until.powi(3) / 6.0;
    }
}

#[cfg(test)]
#[path = "oscillator_tests.rs"]
mod tests;
