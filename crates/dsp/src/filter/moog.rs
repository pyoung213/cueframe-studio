use std::f64::consts::PI;

pub use super::ladder::Tap;
use crate::oscillator::WhiteNoise;
use crate::oversample::Oversampler;
use crate::subnormal::flush_state;

pub const SELF_OSCILLATION_FEEDBACK: f64 = 4.0;
pub const MAX_RESONANCE: f32 = 1.2;
pub const MIN_CUTOFF_HZ: f32 = 10.0;
pub const MAX_CUTOFF_RATIO: f32 = 0.45;
pub const MAX_DRIVE_DB: f32 = 24.0;
pub const MAX_INPUT: f32 = 1e4;
pub const NOISE_LEVEL: f64 = 1e-7;
pub const FACTORS: [usize; 3] = [1, 2, 4];
const TOLERANCE: f64 = 1e-12;
const SECANT_SPAN: f64 = 1e-6;
const MAX_ITERATIONS: usize = 60;
const NEWTON_ITERATIONS: usize = 8;
const MAX_FACTOR: usize = 4;
const NOISE_SEED: u32 = 0x9E37_79B9;

fn is_low_pass(tap: Tap) -> bool {
    matches!(tap, Tap::LowPass12 | Tap::LowPass24)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub cutoff_hz: f32,
    pub resonance: f32,
    pub drive: f32,
    pub compensation: f32,
    pub tap: Tap,
}

impl Settings {
    pub const NEUTRAL: Self = Self {
        cutoff_hz: 1000.0,
        resonance: 0.0,
        drive: 0.0,
        compensation: 0.0,
        tap: Tap::LowPass24,
    };
}

pub fn drive_gain(drive: f32) -> f64 {
    let amount = finite_or(drive, 0.0).clamp(0.0, 1.0);
    10f64.powf(f64::from(amount * MAX_DRIVE_DB) / 20.0)
}

pub fn feedback(resonance: f32) -> f64 {
    SELF_OSCILLATION_FEEDBACK * f64::from(finite_or(resonance, 0.0).clamp(0.0, MAX_RESONANCE))
}

fn solve_stage(drive: f64, g: f64, guess: f64) -> (f64, f64) {
    let (mut low, mut high) = (drive - g, drive + g);
    let mut y = guess.clamp(low, high);
    let mut previous = high - low;
    for _ in 0..MAX_ITERATIONS {
        let t = y.tanh();
        let error = y + g * t - drive;
        if error > 0.0 {
            high = y;
        } else {
            low = y;
        }
        let newton = y - error / (1.0 + g * (1.0 - t * t));
        if (newton - y).abs() <= TOLERANCE * (1.0 + y.abs()) {
            return (y, t);
        }
        let next = safeguarded(y, newton, low, high, previous);
        previous = next - y;
        y = next;
    }
    (y, y.tanh())
}

fn safeguarded(current: f64, newton: f64, low: f64, high: f64, previous: f64) -> f64 {
    if newton > low && newton < high && 2.0 * (newton - current).abs() <= previous.abs() {
        newton
    } else {
        0.5 * (low + high)
    }
}

fn secant(nodes: &[f64; 5], tanh: &[f64; 5], i: usize) -> f64 {
    let span = nodes[i] - nodes[i + 1];
    if span.abs() < SECANT_SPAN {
        1.0 - tanh[i] * tanh[i + 1]
    } else {
        (tanh[i] - tanh[i + 1]) / span
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Loop {
    g: f64,
    k: f64,
    input_gain: f64,
}

#[derive(Clone)]
struct Kernel {
    state: [f64; 4],
    nodes: [f64; 5],
    tanh: [f64; 5],
    noise: WhiteNoise,
}

struct Evaluation {
    nodes: [f64; 5],
    tanh: [f64; 5],
    slope: f64,
}

impl Kernel {
    const SILENT: Self = Self {
        state: [0.0; 4],
        nodes: [0.0; 5],
        tanh: [0.0; 5],
        noise: WhiteNoise::new(NOISE_SEED),
    };

    fn predict(&self, target: f64, g: f64, k: f64) -> [f64; 5] {
        let gains: [f64; 4] = std::array::from_fn(|i| {
            let stage = g * secant(&self.nodes, &self.tanh, i);
            stage / (1.0 + stage)
        });
        let (gamma, offset) = gains
            .iter()
            .zip(&self.state)
            .fold((1.0, 0.0), |(gamma, offset), (gain, state)| {
                (gamma * gain, gain * offset + (1.0 - gain) * state)
            });
        let last = (gamma * target + offset) / (1.0 + k * gamma);
        let mut nodes = [target - k * last, 0.0, 0.0, 0.0, 0.0];
        for i in 0..4 {
            nodes[i + 1] = gains[i] * nodes[i] + (1.0 - gains[i]) * self.state[i];
        }
        nodes
    }

    fn evaluate(&self, u: f64, g: f64, guesses: &[f64; 5]) -> Evaluation {
        let mut nodes = [u, 0.0, 0.0, 0.0, 0.0];
        let mut tanh = [u.tanh(), 0.0, 0.0, 0.0, 0.0];
        let mut slope = 1.0;
        for i in 0..4 {
            let (output, settled) = solve_stage(self.state[i] + g * tanh[i], g, guesses[i + 1]);
            slope *= g * (1.0 - tanh[i] * tanh[i]) / (1.0 + g * (1.0 - settled * settled));
            nodes[i + 1] = output;
            tanh[i + 1] = settled;
        }
        Evaluation { nodes, tanh, slope }
    }

    fn bracketed(&self, target: f64, g: f64, k: f64, guesses: [f64; 5]) -> Evaluation {
        let first = self.evaluate(target, g, &guesses);
        if k == 0.0 || first.nodes[4] == 0.0 {
            return first;
        }
        let other = target - k * first.nodes[4];
        let (mut low, mut high) = (target.min(other), target.max(other));
        let mut u = if guesses[0] > low && guesses[0] < high {
            guesses[0]
        } else {
            0.5 * (low + high)
        };
        let mut guesses = first.nodes;
        let mut previous = high - low;
        for _ in 0..MAX_ITERATIONS {
            let at = self.evaluate(u, g, &guesses);
            let error = u + k * at.nodes[4] - target;
            if error == 0.0 {
                return at;
            }
            if error > 0.0 {
                high = u;
            } else {
                low = u;
            }
            let newton = u - error / (1.0 + k * at.slope);
            if (newton - u).abs() <= TOLERANCE * (1.0 + u.abs()) {
                return at;
            }
            let next = safeguarded(u, newton, low, high, previous);
            previous = next - u;
            guesses = at.nodes;
            u = next;
        }
        self.evaluate(u, g, &guesses)
    }

    fn newton(&self, target: f64, g: f64, k: f64, guesses: [f64; 5]) -> Option<Evaluation> {
        let mut nodes = guesses;
        for _ in 0..NEWTON_ITERATIONS {
            let tanh = nodes.map(f64::tanh);
            let mut offset = 0.0;
            let mut slope = 1.0;
            let mut steps = [(0.0, 0.0); 4];
            for i in 0..4 {
                let settle = 1.0 + g * (1.0 - tanh[i + 1] * tanh[i + 1]);
                let residual = nodes[i + 1] + g * tanh[i + 1] - self.state[i] - g * tanh[i];
                let coupling = g * (1.0 - tanh[i] * tanh[i]) / settle;
                steps[i] = (-residual / settle, coupling);
                offset = steps[i].0 + coupling * offset;
                slope *= coupling;
            }
            let residual = nodes[0] + k * nodes[4] - target;
            let mut change = (-residual - k * offset) / (1.0 + k * slope);
            let mut settled = change.abs() <= TOLERANCE * (1.0 + nodes[0].abs());
            let mut next = nodes;
            next[0] += change;
            for i in 0..4 {
                let (own, coupling) = steps[i];
                change = own + coupling * change;
                settled &= change.abs() <= TOLERANCE * (1.0 + nodes[i + 1].abs());
                next[i + 1] += change;
            }
            if !next.iter().all(|value| value.is_finite()) {
                return None;
            }
            if settled {
                return Some(Evaluation { nodes, tanh, slope });
            }
            nodes = next;
        }
        None
    }

    fn solve(&self, target: f64, g: f64, k: f64) -> Evaluation {
        let guesses = self.predict(target, g, k);
        self.newton(target, g, k, guesses)
            .unwrap_or_else(|| self.bracketed(target, g, k, guesses))
    }

    fn step(&mut self, x: f64, coefficients: Loop) -> [f64; 5] {
        let Loop { g, k, input_gain } = coefficients;
        let x = if k >= SELF_OSCILLATION_FEEDBACK {
            x + NOISE_LEVEL * self.noise.sample()
        } else {
            x
        };
        let Evaluation { nodes, tanh, .. } = self.solve(input_gain * x, g, k);
        for i in 0..4 {
            self.state[i] = flush_state(nodes[i + 1] + g * (tanh[i] - tanh[i + 1]));
        }
        self.nodes = nodes;
        self.tanh = tanh;
        nodes
    }
}

fn tap_output([u, y1, y2, y3, y4]: [f64; 5], tap: Tap) -> f64 {
    match tap {
        Tap::LowPass12 => y2,
        Tap::LowPass24 => y4,
        Tap::BandPass12 => 2.0 * (y1 - y2),
        Tap::BandPass24 => 4.0 * (y2 - 2.0 * y3 + y4),
        Tap::HighPass12 => u - 2.0 * y1 + y2,
        Tap::HighPass24 => u - 4.0 * y1 + 6.0 * y2 - 4.0 * y3 + y4,
    }
}

pub struct Moog {
    kernel: Kernel,
    oversampler: Oversampler,
    sample_rate_hz: f32,
    cutoff_hz: f32,
    g: f64,
    drive: f32,
    gain: f64,
}

impl Moog {
    pub fn new(sample_rate_hz: f32, factor: usize) -> Option<Self> {
        if !(FACTORS.contains(&factor)
            && sample_rate_hz.is_finite()
            && sample_rate_hz * MAX_CUTOFF_RATIO > MIN_CUTOFF_HZ)
        {
            return None;
        }
        let mut filter = Self {
            kernel: Kernel::SILENT,
            oversampler: Oversampler::new(factor)?,
            sample_rate_hz,
            cutoff_hz: f32::NAN,
            g: 0.0,
            drive: 0.0,
            gain: 1.0,
        };
        filter.tune(Settings::NEUTRAL.cutoff_hz);
        Some(filter)
    }

    pub fn factor(&self) -> usize {
        self.oversampler.factor()
    }

    pub fn latency(&self) -> usize {
        self.oversampler.latency()
    }

    pub fn cutoff_hz(&self) -> f32 {
        self.cutoff_hz
    }

    pub fn reset(&mut self) {
        self.kernel = Kernel::SILENT;
        self.oversampler.reset();
    }

    fn tune(&mut self, cutoff_hz: f32) {
        let highest = self.sample_rate_hz * MAX_CUTOFF_RATIO;
        let fallback = if self.cutoff_hz.is_nan() {
            Settings::NEUTRAL.cutoff_hz
        } else {
            self.cutoff_hz
        };
        let clamped = finite_or(cutoff_hz, fallback).clamp(MIN_CUTOFF_HZ, highest);
        if clamped.to_bits() != self.cutoff_hz.to_bits() {
            self.cutoff_hz = clamped;
            let high_rate_hz = f64::from(self.sample_rate_hz) * self.factor() as f64;
            self.g = (PI * f64::from(clamped) / high_rate_hz).tan();
        }
    }

    pub fn process(&mut self, input: f32, settings: Settings) -> f32 {
        self.tune(settings.cutoff_hz);
        if settings.drive.to_bits() != self.drive.to_bits() {
            self.drive = settings.drive;
            self.gain = drive_gain(settings.drive);
        }
        let k = feedback(settings.resonance);
        let compensation = f64::from(finite_or(settings.compensation, 0.0).clamp(0.0, 1.0));
        let coefficients = Loop {
            g: self.g,
            k,
            input_gain: 1.0 + compensation * k,
        };
        let output_scale = if is_low_pass(settings.tap) {
            1.0 / self.gain
        } else {
            1.0 / (self.gain * coefficients.input_gain)
        };
        let x = if input.is_finite() {
            input.clamp(-MAX_INPUT, MAX_INPUT)
        } else {
            0.0
        };
        let factor = self.factor();
        let mut high = [0.0_f32; MAX_FACTOR];
        self.oversampler.upsample(x, &mut high);
        for sample in &mut high[..factor] {
            let nodes = self
                .kernel
                .step(f64::from(*sample) * self.gain, coefficients);
            *sample = (tap_output(nodes, settings.tap) * output_scale) as f32;
        }
        self.oversampler.downsample(&high[..factor])
    }
}

#[cfg(test)]
#[path = "moog_tests.rs"]
mod tests;
