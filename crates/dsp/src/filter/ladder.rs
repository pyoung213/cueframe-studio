use std::f64::consts::TAU;

pub const SEED: f64 = 1e-16;
pub const MAX_INPUT: f64 = 1e4;
pub const MAX_RESONANCE: f32 = 2.0;
pub const MIN_CUTOFF_HZ: f32 = 10.0;
pub const MAX_CUTOFF_RATIO: f32 = 0.5;
pub const KEY_PIVOT: f32 = 8.3;
pub const DRIVE_POINTS_DB: [f32; 5] = [0.0, 9.7, 11.6, 12.3, 12.7];
pub const HIGH_PASS_24_SCALE: f64 = 2.5;
pub const HIGH_PASS_24_OFFSET: f64 = 4.0;
const OVERSAMPLING: usize = 2;
const PEAK_LAW: (f64, f64) = (10.35, 21341.28);
const PITCH_LAW: (f64, f64) = (1.4381, -0.038);
const PITCH_HZ: f64 = 13.75;
const PITCH_OCTAVES: f64 = 10.0;
const RESONANCE_CUBIC: [f64; 3] = [2.741973, -6.303611, 4.248185];
const RESONANCE_FLOOR: f64 = 0.8844;
const RESONANCE_SCALE: f64 = 1.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    LowPass12,
    LowPass24,
    BandPass12,
    BandPass24,
    HighPass12,
    HighPass24,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub cutoff_hz: f32,
    pub resonance: f32,
    pub drive: f32,
    pub warm: bool,
    pub tap: Tap,
}

impl Settings {
    pub const NEUTRAL: Self = Self {
        cutoff_hz: 1000.0,
        resonance: 0.0,
        drive: 0.0,
        warm: false,
        tap: Tap::LowPass24,
    };
}

pub fn saturate(x: f64) -> f64 {
    x / (1.0 + 0.25 * x * x)
}

pub fn tracked_cutoff_hz(cutoff_hz: f32, keytrack: f32, note: f32) -> f32 {
    cutoff_hz * (keytrack * (note - KEY_PIVOT) / 12.0).exp2()
}

pub fn drive_gain(drive: f32) -> f64 {
    let position = finite_or(drive, 0.0).clamp(0.0, 1.0) * 4.0;
    let index = (position as usize).min(3);
    let fraction = position - index as f32;
    let db =
        DRIVE_POINTS_DB[index] + fraction * (DRIVE_POINTS_DB[index + 1] - DRIVE_POINTS_DB[index]);
    10f64.powf(f64::from(db) / 20.0)
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Coefficients {
    g: f64,
    k_per_resonance: f64,
}

impl Coefficients {
    fn new(cutoff_hz: f32, sample_rate_hz: f32) -> Self {
        let pole = pole(cutoff_hz, sample_rate_hz);
        let [a, b, c] = RESONANCE_CUBIC;
        Self {
            g: 1.0 - pole,
            k_per_resonance: RESONANCE_SCALE
                * (3.0 * pole * (c + pole * (b + pole * a)) + RESONANCE_FLOOR),
        }
    }
}

fn pole(cutoff_hz: f32, sample_rate_hz: f32) -> f64 {
    let rate = OVERSAMPLING as f64 * f64::from(sample_rate_hz);
    let position = (f64::from(cutoff_hz) / PEAK_LAW.0).ln() / PEAK_LAW.1.ln();
    let highest = ((rate / PITCH_HZ).log2() - 1.0) / PITCH_OCTAVES;
    let pitch = (PITCH_LAW.0 * position + PITCH_LAW.1).min(highest);
    (-TAU * PITCH_HZ * (PITCH_OCTAVES * pitch).exp2() / rate).exp()
}

pub struct Ladder {
    stages: [f64; 4],
    sample_rate_hz: f32,
    cutoff_hz: f32,
    coefficients: Coefficients,
    drive: f32,
    gain: f64,
}

impl Ladder {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        if !(sample_rate_hz.is_finite() && sample_rate_hz * MAX_CUTOFF_RATIO > MIN_CUTOFF_HZ) {
            return None;
        }
        let cutoff_hz = Settings::NEUTRAL
            .cutoff_hz
            .min(sample_rate_hz * MAX_CUTOFF_RATIO);
        Some(Self {
            stages: [0.0; 4],
            sample_rate_hz,
            cutoff_hz,
            coefficients: Coefficients::new(cutoff_hz, sample_rate_hz),
            drive: 0.0,
            gain: 1.0,
        })
    }

    pub fn reset(&mut self) {
        self.stages = [0.0; 4];
    }

    pub fn resonant_cutoff_hz(&self) -> f32 {
        self.cutoff_hz
    }

    fn tune(&mut self, cutoff_hz: f32) {
        let highest = self.sample_rate_hz * MAX_CUTOFF_RATIO;
        let clamped = finite_or(cutoff_hz, self.cutoff_hz).clamp(MIN_CUTOFF_HZ, highest);
        if clamped != self.cutoff_hz {
            self.cutoff_hz = clamped;
            self.coefficients = Coefficients::new(clamped, self.sample_rate_hz);
        }
    }

    pub fn process(&mut self, input: f32, settings: Settings) -> f32 {
        self.tune(settings.cutoff_hz);
        let Coefficients { g, k_per_resonance } = self.coefficients;
        let resonance = f64::from(finite_or(settings.resonance, 0.0).clamp(0.0, MAX_RESONANCE));
        let k = k_per_resonance * resonance;
        if settings.drive.to_bits() != self.drive.to_bits() {
            self.drive = settings.drive;
            self.gain = drive_gain(settings.drive);
        }
        let gain = self.gain;
        let x = if input.is_finite() {
            f64::from(input).clamp(-MAX_INPUT, MAX_INPUT)
        } else {
            0.0
        };
        let [s1, s2, s3, s4] = &mut self.stages;
        let mut u = 0.0;
        for _ in 0..OVERSAMPLING {
            let first = *s1;
            u = if settings.warm {
                let u = gain * x + SEED - k * *s4;
                *s1 += g * (saturate(u) - saturate(*s1));
                let averaged = 0.5 * (*s1 + first);
                *s2 += g * (saturate(averaged) - saturate(*s2));
                *s3 += g * (saturate(*s2) - saturate(*s3));
                *s4 += g * (saturate(*s3) - saturate(*s4));
                u
            } else {
                let u = saturate(gain * x + SEED - k * saturate(*s4));
                *s1 += g * (u - *s1);
                let averaged = 0.5 * (*s1 + first);
                *s2 += g * (averaged - *s2);
                *s3 += g * (*s2 - *s3);
                *s4 += g * (*s3 - *s4);
                u
            };
        }
        let (s1, s2, s3, s4) = (*s1, *s2, *s3, *s4);
        let output = match settings.tap {
            Tap::LowPass12 => s2,
            Tap::LowPass24 => s4,
            Tap::BandPass12 => s1 - s2,
            Tap::BandPass24 => s2 - 2.0 * s3 + if settings.warm { s4 } else { saturate(s4) },
            Tap::HighPass12 => u - s1,
            Tap::HighPass24 => {
                ((u - s3) + 3.0 * (s2 - s1)) * HIGH_PASS_24_SCALE / (HIGH_PASS_24_OFFSET + gain)
            }
        };
        output as f32
    }
}

#[cfg(test)]
#[path = "ladder_tests.rs"]
mod tests;
