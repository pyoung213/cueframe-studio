use super::{MinPhaseOscillator, MinPhaseShape, Oscillator, Shape};

pub const MAX_VOICES: usize = 8;
pub const DETUNE_SPAN: f64 = 0.029_731_547;
pub const STACK_GAIN: f64 = 0.2;
pub const MAX_DRIFT_CENTS: f64 = 200.0;
pub const DEFAULT_DRIFT: f32 = 0.015;
pub const GAIN_RAMP_SAMPLES: u32 = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub voices: usize,
    pub detune: f32,
    pub spread: f32,
}

impl Settings {
    pub const SINGLE: Self = Self {
        voices: 1,
        detune: 0.0,
        spread: 0.0,
    };
}

fn unit(value: f32) -> f64 {
    if value.is_finite() {
        f64::from(value).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub fn voices_from_knob(knob: f32) -> usize {
    if !knob.is_finite() {
        return 0;
    }
    (9.0 * f64::from(knob.clamp(0.0, 1.0)))
        .floor()
        .min(MAX_VOICES as f64) as usize
}

pub fn detune_amount(voices: usize, detune: f32) -> f64 {
    voices.min(MAX_VOICES) as f64 * unit(detune).powi(3)
}

pub fn ratios(voices: usize, detune: f32) -> [f64; MAX_VOICES] {
    let mut ratios = [1.0; MAX_VOICES];
    let voices = voices.min(MAX_VOICES);
    if voices < 2 {
        return ratios;
    }
    let span = DETUNE_SPAN * detune_amount(voices, detune);
    let last = (voices - 1) as f64;
    for (index, ratio) in ratios.iter_mut().take(voices).enumerate() {
        let position = 2.0 * index as f64 - last;
        let upward = 1.0 + position.abs() / last * span;
        *ratio = if position < 0.0 { 1.0 / upward } else { upward };
    }
    ratios
}

pub fn sides(voices: usize) -> [f64; MAX_VOICES] {
    let mut sides = [0.0; MAX_VOICES];
    let voices = voices.min(MAX_VOICES);
    if voices < 2 {
        return sides;
    }
    let centre = (voices % 2 == 1).then_some(voices / 2);
    let mut left = true;
    for (index, side) in sides.iter_mut().take(voices).enumerate() {
        if Some(index) == centre {
            continue;
        }
        *side = if left { 1.0 } else { -1.0 };
        left = !left;
    }
    sides
}

pub fn gains(voices: usize, spread: f32) -> [[f32; 2]; MAX_VOICES] {
    let mut gains = [[0.0; 2]; MAX_VOICES];
    let voices = voices.min(MAX_VOICES);
    if voices == 0 {
        return gains;
    }
    let each = (1.0 + STACK_GAIN * (voices - 1) as f64) / voices as f64;
    let spread = unit(spread);
    for (gain, side) in gains.iter_mut().zip(sides(voices)).take(voices) {
        let pan = spread * side;
        *gain = [(each * (1.0 + pan)) as f32, (each * (1.0 - pan)) as f32];
    }
    gains
}

pub fn cents_to_ratio(cents: f64) -> f64 {
    (cents / 1200.0).exp2()
}

pub struct Drift {
    state: u32,
}

impl Drift {
    const MULTIPLIER: u32 = 1_664_525;
    const INCREMENT: u32 = 1_013_904_223;

    pub fn new(seed: u32) -> Self {
        Self { state: seed }
    }

    pub fn next_cents(&mut self, amount: f32) -> f64 {
        self.state = self
            .state
            .wrapping_mul(Self::MULTIPLIER)
            .wrapping_add(Self::INCREMENT);
        let position = f64::from(self.state >> 8) / f64::from(1u32 << 24);
        (2.0 * position - 1.0) * MAX_DRIFT_CENTS * unit(amount)
    }
}

pub trait Stackable {
    type Shape: Copy;

    fn set_shape(&mut self, shape: Self::Shape);
    fn set_frequency(&mut self, frequency_hz: f32, sample_rate_hz: f32);
    fn reset(&mut self, phase_cycles: f64);
    fn retrigger(&mut self, phase_cycles: f64);
    fn process(&mut self) -> f32;
}

impl Stackable for Oscillator {
    type Shape = Shape;

    fn set_shape(&mut self, shape: Shape) {
        Oscillator::set_shape(self, shape);
    }

    fn set_frequency(&mut self, frequency_hz: f32, sample_rate_hz: f32) {
        Oscillator::set_frequency(self, frequency_hz, sample_rate_hz);
    }

    fn reset(&mut self, phase_cycles: f64) {
        Oscillator::reset(self, phase_cycles);
    }

    fn retrigger(&mut self, phase_cycles: f64) {
        Oscillator::retrigger(self, phase_cycles);
    }

    fn process(&mut self) -> f32 {
        Oscillator::process(self)
    }
}

impl Stackable for MinPhaseOscillator {
    type Shape = MinPhaseShape;

    fn set_shape(&mut self, shape: MinPhaseShape) {
        MinPhaseOscillator::set_shape(self, shape);
    }

    fn set_frequency(&mut self, frequency_hz: f32, sample_rate_hz: f32) {
        MinPhaseOscillator::set_frequency(self, frequency_hz, sample_rate_hz);
    }

    fn reset(&mut self, phase_cycles: f64) {
        MinPhaseOscillator::reset(self, phase_cycles);
    }

    fn retrigger(&mut self, phase_cycles: f64) {
        MinPhaseOscillator::retrigger(self, phase_cycles);
    }

    fn process(&mut self) -> f32 {
        MinPhaseOscillator::process(self)
    }
}

pub struct Unison<O = Oscillator> {
    oscillators: [O; MAX_VOICES],
    settings: Settings,
    voices: usize,
    sounding: usize,
    ratios: [f64; MAX_VOICES],
    targets: [[f32; 2]; MAX_VOICES],
    gains: [[f32; 2]; MAX_VOICES],
    ramp_left: u32,
    settled: bool,
    pitch: (f32, f32),
}

impl Unison<Oscillator> {
    pub fn new(shape: Shape) -> Self {
        Self::stack(std::array::from_fn(|_| Oscillator::new(shape)))
    }
}

impl<O: Stackable> Unison<O> {
    pub fn stack(oscillators: [O; MAX_VOICES]) -> Self {
        let mut unison = Self {
            oscillators,
            settings: Settings::SINGLE,
            voices: 1,
            sounding: 1,
            ratios: [1.0; MAX_VOICES],
            targets: [[0.0; 2]; MAX_VOICES],
            gains: [[0.0; 2]; MAX_VOICES],
            ramp_left: 0,
            settled: true,
            pitch: (0.0, 0.0),
        };
        unison.apply(Settings::SINGLE);
        unison
    }

    pub fn voices(&self) -> usize {
        self.voices
    }

    pub fn ratios(&self) -> &[f64] {
        &self.ratios[..self.voices]
    }

    pub fn gains(&self) -> &[[f32; 2]] {
        &self.targets[..self.voices]
    }

    pub fn set_shape(&mut self, shape: O::Shape) {
        for oscillator in &mut self.oscillators {
            oscillator.set_shape(shape);
        }
    }

    pub fn set_settings(&mut self, settings: Settings) {
        let settings = Settings {
            voices: settings.voices.min(MAX_VOICES),
            detune: unit(settings.detune) as f32,
            spread: unit(settings.spread) as f32,
        };
        if settings != self.settings {
            self.apply(settings);
        }
    }

    fn apply(&mut self, settings: Settings) {
        let (voices, sounding) = (settings.voices, self.sounding);
        self.settings = settings;
        self.voices = voices;
        self.ratios[..voices].copy_from_slice(&ratios(voices, settings.detune)[..voices]);
        self.targets = gains(voices, settings.spread);
        if self.settled {
            self.settle();
        } else {
            self.sounding = self.sounding.max(voices);
            self.ramp_left = GAIN_RAMP_SAMPLES;
        }
        self.tune();
        for oscillator in self.oscillators.iter_mut().take(voices).skip(sounding) {
            oscillator.reset(0.0);
        }
    }

    fn settle(&mut self) {
        self.gains = self.targets;
        self.sounding = self.voices;
        self.ramp_left = 0;
    }

    pub fn set_frequency(&mut self, frequency_hz: f32, sample_rate_hz: f32) {
        self.pitch = (frequency_hz, sample_rate_hz);
        self.tune();
    }

    fn tune(&mut self) {
        let (frequency_hz, sample_rate_hz) = self.pitch;
        let tuned = self.sounding.max(self.voices);
        for (oscillator, ratio) in self.oscillators[..tuned].iter_mut().zip(self.ratios) {
            oscillator.set_frequency((f64::from(frequency_hz) * ratio) as f32, sample_rate_hz);
        }
    }

    pub fn retrigger(&mut self, phase_cycles: f64) {
        for oscillator in &mut self.oscillators[..self.voices] {
            oscillator.retrigger(phase_cycles);
        }
        self.settle();
    }

    pub fn reset(&mut self, phase_cycles: f64) {
        for oscillator in &mut self.oscillators {
            oscillator.reset(phase_cycles);
        }
        self.settle();
        self.settled = true;
    }

    pub fn process(&mut self) -> [f32; 2] {
        self.settled = false;
        if self.ramp_left > 0 {
            let left = self.ramp_left as f32;
            for (gain, target) in self.gains.iter_mut().zip(self.targets).take(self.sounding) {
                for (value, aim) in gain.iter_mut().zip(target) {
                    *value += (aim - *value) / left;
                }
            }
            self.ramp_left -= 1;
            if self.ramp_left == 0 {
                self.settle();
            }
        }
        let mut output = [0.0f32; 2];
        for (oscillator, gain) in self.oscillators[..self.sounding].iter_mut().zip(self.gains) {
            let sample = oscillator.process();
            output[0] += gain[0] * sample;
            output[1] += gain[1] * sample;
        }
        output
    }
}

#[cfg(test)]
#[path = "unison_tests.rs"]
mod tests;
