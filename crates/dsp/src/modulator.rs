use crate::delay::{Line, lagrange};
use crate::modulation::{Lfo, LfoShape, Rate};
use crate::subnormal::flush_state;

pub const CHORUS_DELAY_MS: f64 = 15.0;
pub const CHORUS_SWEEP_MS: f64 = 10.0;
pub const FLANGER_MIN_MS: f64 = 0.5;
pub const FLANGER_SWEEP_MS: f64 = 5.0;
pub const PHASER_STAGES: usize = 6;
pub const PHASER_CENTER_HZ: f64 = 1000.0;
pub const PHASER_OCTAVES: f64 = 3.0;
pub const MIN_RATE_HZ: f32 = 0.01;
pub const MAX_RATE_HZ: f32 = 20.0;
pub const MAX_FEEDBACK: f32 = 0.95;
const LONGEST_MS: f64 = CHORUS_DELAY_MS + CHORUS_SWEEP_MS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Chorus,
    Flanger,
    Phaser,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub mode: Mode,
    pub rate_hz: f32,
    pub depth: f32,
    pub feedback: f32,
    pub spread: f32,
    pub mix: f32,
}

impl Controls {
    pub const NEUTRAL: Self = Self {
        mode: Mode::Chorus,
        rate_hz: 0.5,
        depth: 0.5,
        feedback: 0.0,
        spread: 0.5,
        mix: 0.0,
    };
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn delay_samples(mode: Mode, depth: f64, lfo: f64, sample_rate_hz: f32) -> f64 {
    let ms = match mode {
        Mode::Flanger => FLANGER_MIN_MS + FLANGER_SWEEP_MS * depth * 0.5 * (1.0 + lfo),
        _ => CHORUS_DELAY_MS + CHORUS_SWEEP_MS * depth * lfo,
    };
    (ms * 1e-3 * f64::from(sample_rate_hz)).max(2.0)
}

fn allpass_coefficient(depth: f64, lfo: f64, sample_rate_hz: f32) -> f64 {
    let rate = f64::from(sample_rate_hz);
    let hz = (PHASER_CENTER_HZ * (PHASER_OCTAVES * depth * lfo).exp2())
        .clamp(10.0, (0.45 * rate).max(10.0));
    let t = (std::f64::consts::PI * hz / rate).tan();
    (t - 1.0) / (t + 1.0)
}

#[derive(Clone, Copy)]
struct Complex(f64, f64);

impl Complex {
    fn polar(radians: f64) -> Self {
        Self(radians.cos(), -radians.sin())
    }

    fn times(self, other: Self) -> Self {
        Self(
            self.0 * other.0 - self.1 * other.1,
            self.0 * other.1 + self.1 * other.0,
        )
    }

    fn over(self, other: Self) -> Self {
        let norm = other.0 * other.0 + other.1 * other.1;
        Self(
            (self.0 * other.0 + self.1 * other.1) / norm,
            (self.1 * other.0 - self.0 * other.1) / norm,
        )
    }

    fn scale(self, gain: f64) -> Self {
        Self(self.0 * gain, self.1 * gain)
    }

    fn plus(self, other: Self) -> Self {
        Self(self.0 + other.0, self.1 + other.1)
    }
}

pub fn comb_extrema_spacing_hz(controls: Controls, lfo: f64, sample_rate_hz: f32) -> Option<f64> {
    if controls.mode == Mode::Phaser {
        return None;
    }
    let depth = f64::from(finite_or_zero(controls.depth).clamp(0.0, 1.0));
    let lfo = if lfo.is_finite() {
        lfo.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let delay = delay_samples(controls.mode, depth, lfo, sample_rate_hz);
    Some(0.5 * f64::from(sample_rate_hz) / delay)
}

pub fn magnitude(controls: Controls, lfo: f64, sample_rate_hz: f32, frequency_hz: f64) -> f64 {
    let depth = f64::from(finite_or_zero(controls.depth).clamp(0.0, 1.0));
    let feedback = f64::from(finite_or_zero(controls.feedback).clamp(-MAX_FEEDBACK, MAX_FEEDBACK));
    let mix = f64::from(finite_or_zero(controls.mix).clamp(0.0, 1.0));
    let lfo = if lfo.is_finite() {
        lfo.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let omega = std::f64::consts::TAU * frequency_hz / f64::from(sample_rate_hz);
    let one = Complex(1.0, 0.0);
    let wet = if controls.mode == Mode::Phaser {
        let a = allpass_coefficient(depth, lfo, sample_rate_hz);
        let delay = Complex::polar(omega);
        let stage = Complex(a, 0.0).plus(delay).over(one.plus(delay.scale(a)));
        let chain = (0..PHASER_STAGES).fold(one, |chain, _| chain.times(stage));
        chain.over(one.plus(delay.times(chain).scale(-feedback)))
    } else {
        let (base, weights) = lagrange(delay_samples(controls.mode, depth, lfo, sample_rate_hz));
        let delay = weights
            .iter()
            .enumerate()
            .fold(Complex(0.0, 0.0), |sum, (offset, &weight)| {
                sum.plus(Complex::polar(omega * (base + offset) as f64).scale(weight))
            });
        delay.over(one.plus(delay.scale(-feedback)))
    };
    let total = wet.scale(mix).plus(Complex(1.0 - mix, 0.0));
    total.0.hypot(total.1)
}

struct Channel {
    line: Line,
    allpasses: [f64; PHASER_STAGES],
    last: f64,
}

impl Channel {
    fn reset(&mut self) {
        self.line.reset();
        self.allpasses = [0.0; PHASER_STAGES];
        self.last = 0.0;
    }

    fn comb(&mut self, input: f32, delay_samples: f64, feedback: f32) -> f32 {
        let tap = self.line.read(delay_samples) as f32;
        self.line.write(input + feedback * tap);
        tap
    }

    fn phase(&mut self, input: f32, coefficient: f64, feedback: f32) -> f32 {
        let mut signal = f64::from(input) + f64::from(feedback) * self.last;
        for state in &mut self.allpasses {
            let output = coefficient * signal + *state;
            *state = flush_state(signal - coefficient * output);
            signal = output;
        }
        self.last = flush_state(signal);
        signal as f32
    }
}

pub struct Modulator {
    lfos: [Lfo; 2],
    channels: [Channel; 2],
    mode: Mode,
    rate_hz: f32,
    spread: f32,
    sample_rate_hz: f32,
}

impl Modulator {
    pub fn new(controls: Controls, sample_rate_hz: f32) -> Option<Self> {
        let longest = LONGEST_MS * 1e-3 * f64::from(sample_rate_hz);
        if !(longest.is_finite() && longest >= 8.0) {
            return None;
        }
        let channel = || {
            Some(Channel {
                line: Line::new(longest.ceil() as usize + 4)?,
                allpasses: [0.0; PHASER_STAGES],
                last: 0.0,
            })
        };
        let mut modulator = Self {
            lfos: [Lfo::new(LfoShape::Sine, 0), Lfo::new(LfoShape::Sine, 0)],
            channels: [channel()?, channel()?],
            mode: controls.mode,
            rate_hz: f32::NAN,
            spread: f32::NAN,
            sample_rate_hz,
        };
        modulator.apply(controls);
        Some(modulator)
    }

    pub fn reset(&mut self) {
        self.channels.iter_mut().for_each(Channel::reset);
        self.lfos.iter_mut().for_each(Lfo::retrigger);
    }

    pub fn lfo_phase(&self) -> f64 {
        self.lfos[0].phase()
    }

    fn apply(&mut self, controls: Controls) {
        if controls.mode != self.mode {
            self.mode = controls.mode;
            self.channels.iter_mut().for_each(Channel::reset);
        }
        let rate_hz = finite_or_zero(controls.rate_hz).clamp(MIN_RATE_HZ, MAX_RATE_HZ);
        if rate_hz != self.rate_hz {
            self.rate_hz = rate_hz;
            for lfo in &mut self.lfos {
                lfo.set_rate(Rate::Hz(rate_hz), 120.0, self.sample_rate_hz);
            }
        }
        let spread = finite_or_zero(controls.spread).clamp(0.0, 1.0);
        if spread != self.spread {
            self.spread = spread;
            self.lfos[1].set_phase_offset(0.5 * f64::from(spread));
        }
    }

    pub fn process(&mut self, frame: [f32; 2], controls: Controls) -> [f32; 2] {
        self.apply(controls);
        let depth = f64::from(finite_or_zero(controls.depth).clamp(0.0, 1.0));
        let feedback = finite_or_zero(controls.feedback).clamp(-MAX_FEEDBACK, MAX_FEEDBACK);
        let mix = finite_or_zero(controls.mix).clamp(0.0, 1.0);
        let mut output = frame;
        for (c, sample) in output.iter_mut().enumerate() {
            let lfo = f64::from(self.lfos[c].process());
            let wet = if self.mode == Mode::Phaser {
                let coefficient = allpass_coefficient(depth, lfo, self.sample_rate_hz);
                self.channels[c].phase(frame[c], coefficient, feedback)
            } else {
                let delay = delay_samples(self.mode, depth, lfo, self.sample_rate_hz);
                self.channels[c].comb(frame[c], delay, feedback)
            };
            *sample = (1.0 - mix) * frame[c] + mix * wet;
        }
        output
    }
}

#[cfg(test)]
#[path = "modulator_tests.rs"]
mod tests;
