use std::f64::consts::TAU;

const MAX_INCREMENT: f64 = 0.5;
pub const CHAOS_TIME_PER_CYCLE: f64 = 1.0;
pub const MAX_CHAOS_STEP: f64 = 0.01;
const LORENZ_SIGMA: f64 = 10.0;
const LORENZ_RHO: f64 = 28.0;
const LORENZ_BETA: f64 = 8.0 / 3.0;
const LORENZ_SCALE: f64 = 0.05114;
const LORENZ_START: [f64; 3] = [1.0, 1.0, 1.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LfoShape {
    Sine,
    Triangle,
    RampUp,
    RampDown,
    Square,
    SampleAndHold,
    Ramp,
    QuarterPulse,
    EighthPulse,
    TriSaw,
    Random,
    Chaos,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rate {
    Hz(f32),
    Beats(f64),
}

pub struct Lfo {
    shape: LfoShape,
    seed: u32,
    rate: Rate,
    increment: f64,
    phase: f64,
    cycle: i64,
    offset: f64,
    chaos: [f64; 3],
    chaos_runs_always: bool,
}

impl Lfo {
    pub fn new(shape: LfoShape, seed: u32) -> Self {
        Self {
            shape,
            seed,
            rate: Rate::Hz(0.0),
            increment: 0.0,
            phase: 0.0,
            cycle: 0,
            offset: 0.0,
            chaos: LORENZ_START,
            chaos_runs_always: false,
        }
    }

    pub fn set_seed(&mut self, seed: u32) {
        self.seed = seed;
    }

    pub(crate) fn run_chaos_always(&mut self) {
        self.chaos_runs_always = true;
    }

    pub fn set_shape(&mut self, shape: LfoShape) {
        self.shape = shape;
    }

    pub fn set_rate(&mut self, rate: Rate, tempo_bpm: f64, sample_rate_hz: f32) {
        self.rate = rate;
        let cycles_per_second = match rate {
            Rate::Hz(hz) => f64::from(hz),
            Rate::Beats(beats) => tempo_bpm / 60.0 / beats,
        };
        let increment = cycles_per_second / f64::from(sample_rate_hz);
        self.increment = if increment.is_finite() {
            increment.clamp(0.0, MAX_INCREMENT)
        } else {
            0.0
        };
    }

    pub fn set_phase_offset(&mut self, cycles: f64) {
        self.offset = if cycles.is_finite() {
            cycles.rem_euclid(1.0)
        } else {
            0.0
        };
    }

    pub fn phase(&self) -> f64 {
        self.phase
    }

    pub fn retrigger(&mut self) {
        self.phase = 0.0;
        self.cycle = self.cycle.wrapping_add(1);
    }

    pub fn align(&mut self, position_beats: f64) {
        let Rate::Beats(beats) = self.rate else {
            return;
        };
        let cycles = position_beats / beats;
        if cycles.is_finite() && beats > 0.0 {
            self.phase = cycles.rem_euclid(1.0);
            self.cycle = cycles.floor() as i64;
        }
    }

    pub fn process(&mut self) -> f32 {
        let shifted = self.phase + self.offset;
        let wraps = i64::from(shifted >= 1.0);
        let output = self.value(shifted.rem_euclid(1.0), self.cycle.wrapping_add(wraps));
        if self.chaos_runs_always || self.shape == LfoShape::Chaos {
            self.step_chaos();
        }
        self.advance_phase();
        output
    }

    pub(crate) fn advance_phase(&mut self) {
        self.phase += self.increment;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
            self.cycle = self.cycle.wrapping_add(1);
        }
    }

    fn value(&self, phase: f64, cycle: i64) -> f32 {
        let value = match self.shape {
            LfoShape::Sine => (TAU * phase).sin(),
            LfoShape::Triangle => 4.0 * ((phase - 0.25).rem_euclid(1.0) - 0.5).abs() - 1.0,
            LfoShape::RampUp => 2.0 * phase - 1.0,
            LfoShape::RampDown => 1.0 - 2.0 * phase,
            LfoShape::Square if phase < 0.5 => 1.0,
            LfoShape::Square => -1.0,
            LfoShape::SampleAndHold => return held(self.seed, cycle),
            LfoShape::Ramp => 2.0 * (phase + 0.5).rem_euclid(1.0) - 1.0,
            LfoShape::QuarterPulse if phase < 0.25 => 1.0,
            LfoShape::EighthPulse if phase < 0.125 => 1.0,
            LfoShape::QuarterPulse | LfoShape::EighthPulse => -1.0,
            LfoShape::TriSaw if phase < 0.5 => 1.0 - 2.0 * phase,
            LfoShape::TriSaw => 2.0 * phase - 2.0,
            LfoShape::Random => interpolated(self.seed, cycle, phase),
            LfoShape::Chaos => (self.chaos[0] * LORENZ_SCALE).clamp(-1.0, 1.0),
        };
        value as f32
    }

    fn step_chaos(&mut self) {
        let dt = (self.increment * CHAOS_TIME_PER_CYCLE).min(MAX_CHAOS_STEP);
        let state = self.chaos;
        let shifted = |by: [f64; 3], scale: f64| std::array::from_fn(|i| state[i] + scale * by[i]);
        let k1 = lorenz(state);
        let k2 = lorenz(shifted(k1, 0.5 * dt));
        let k3 = lorenz(shifted(k2, 0.5 * dt));
        let k4 = lorenz(shifted(k3, dt));
        self.chaos = std::array::from_fn(|i| {
            state[i] + dt / 6.0 * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i])
        });
    }
}

fn lorenz([x, y, z]: [f64; 3]) -> [f64; 3] {
    [
        LORENZ_SIGMA * (y - x),
        x * (LORENZ_RHO - z) - y,
        x * y - LORENZ_BETA * z,
    ]
}

fn interpolated(seed: u32, cycle: i64, phase: f64) -> f64 {
    let second_half = phase >= 0.5;
    let index = cycle.wrapping_mul(2).wrapping_add(i64::from(second_half));
    let from = f64::from(held(seed, index));
    let to = f64::from(held(seed, index.wrapping_add(1)));
    let fraction = if second_half {
        2.0 * phase - 1.0
    } else {
        2.0 * phase
    };
    from + (to - from) * fraction
}

fn held(seed: u32, cycle: i64) -> f32 {
    let mut x = (u64::from(seed) << 32 ^ cycle as u64).wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    ((x >> 40) as f32 / (1u64 << 23) as f32) - 1.0
}

#[cfg(test)]
#[path = "lfo_tests.rs"]
mod tests;
