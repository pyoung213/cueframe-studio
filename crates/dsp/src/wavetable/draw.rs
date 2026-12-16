use crate::fft;
use crate::oscillator::Wavetable;
use std::f64::consts::{PI, TAU};

pub const FRAME_SIZE: usize = 2048;
pub const HARMONICS: usize = FRAME_SIZE / 2 - 1;
pub const MAX_FRAMES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Harmonic {
    pub amplitude: f32,
    pub phase_cycles: f32,
}

impl Harmonic {
    pub const fn sine(amplitude: f32) -> Self {
        Self {
            amplitude,
            phase_cycles: 0.0,
        }
    }
}

pub fn cycle_from_harmonics(harmonics: &[Harmonic]) -> Option<Vec<f32>> {
    let valid = harmonics.len() <= HARMONICS
        && harmonics
            .iter()
            .all(|h| h.amplitude.is_finite() && h.phase_cycles.is_finite());
    if !valid {
        return None;
    }
    let (mut re, mut im) = (vec![0.0; FRAME_SIZE], vec![0.0; FRAME_SIZE]);
    let half = FRAME_SIZE as f64 / 2.0;
    for (index, harmonic) in harmonics.iter().enumerate() {
        let k = index + 1;
        let (sin, cos) = (TAU * f64::from(harmonic.phase_cycles)).sin_cos();
        let magnitude = f64::from(harmonic.amplitude) * half;
        re[k] = magnitude * sin;
        im[k] = -magnitude * cos;
        re[FRAME_SIZE - k] = magnitude * sin;
        im[FRAME_SIZE - k] = magnitude * cos;
    }
    fft::transform(&mut re, &mut im, true);
    Some(re.iter().map(|&x| x as f32).collect())
}

pub fn cycle_from_points(points: &[(f32, f32)]) -> Option<Vec<f32>> {
    let valid = !points.is_empty()
        && points.iter().all(|&(phase, value)| {
            value.is_finite() && phase.is_finite() && (0.0..1.0).contains(&phase)
        })
        && points.windows(2).all(|pair| pair[0].0 < pair[1].0);
    if !valid {
        return None;
    }
    let wrapped: Vec<(f64, f64)> = points
        .iter()
        .map(|&(phase, value)| (f64::from(phase), f64::from(value)))
        .chain(std::iter::once((
            f64::from(points[0].0) + 1.0,
            f64::from(points[0].1),
        )))
        .collect();
    let (first_phase, _) = wrapped[0];
    let last_segment = wrapped.len() - 2;
    Some(
        (0..FRAME_SIZE)
            .map(|n| {
                let mut phase = n as f64 / FRAME_SIZE as f64;
                if phase < first_phase {
                    phase += 1.0;
                }
                let segment = wrapped
                    .partition_point(|&(at, _)| at <= phase)
                    .saturating_sub(1)
                    .min(last_segment);
                let ((from, start), (to, end)) = (wrapped[segment], wrapped[segment + 1]);
                (start + (end - start) * (phase - from) / (to - from)) as f32
            })
            .collect(),
    )
}

pub fn normalise(cycle: &mut [f32]) {
    let peak = cycle.iter().fold(0.0_f32, |peak, x| peak.max(x.abs()));
    if peak > 0.0 {
        let scale = 1.0 / peak;
        cycle.iter_mut().for_each(|x| *x *= scale);
    }
}

pub fn table_from_harmonics(frames: &[Vec<Harmonic>]) -> Option<Wavetable> {
    if frames.len() > MAX_FRAMES {
        return None;
    }
    let cycles: Option<Vec<Vec<f32>>> = frames.iter().map(|f| cycle_from_harmonics(f)).collect();
    Wavetable::new(&cycles?)
}

pub fn table_from_points(frames: &[Vec<(f32, f32)>]) -> Option<Wavetable> {
    if frames.len() > MAX_FRAMES {
        return None;
    }
    let cycles: Option<Vec<Vec<f32>>> = frames.iter().map(|f| cycle_from_points(f)).collect();
    Wavetable::new(&cycles?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactoryTable {
    BasicShapes,
    PulseWidth,
    Formant,
    HarmonicSweep,
}

pub const FACTORY_TABLES: [FactoryTable; 4] = [
    FactoryTable::BasicShapes,
    FactoryTable::PulseWidth,
    FactoryTable::Formant,
    FactoryTable::HarmonicSweep,
];

const PULSE_FRAMES: usize = 16;
const FORMANT_HARMONICS: usize = 128;
const FORMANT_WIDTH: f64 = 1.5;
const FORMANT_GAINS: [f64; 3] = [1.0, 0.5, 0.25];
const VOWEL_FORMANTS_HZ: [[f64; 3]; 5] = [
    [730.0, 1090.0, 2440.0],
    [570.0, 840.0, 2410.0],
    [300.0, 870.0, 2240.0],
    [270.0, 2290.0, 3010.0],
    [530.0, 1840.0, 2480.0],
];
const FORMANT_FUNDAMENTAL_HZ: f64 = 110.0;
const SWEEP_FRAMES: u32 = 8;

impl FactoryTable {
    pub const fn name(self) -> &'static str {
        match self {
            Self::BasicShapes => "Basic shapes",
            Self::PulseWidth => "Pulse width",
            Self::Formant => "Formant",
            Self::HarmonicSweep => "Harmonic sweep",
        }
    }

    pub fn harmonics(self) -> Vec<Vec<Harmonic>> {
        match self {
            Self::BasicShapes => basic_shapes(),
            Self::PulseWidth => (0..PULSE_FRAMES).map(pulse).collect(),
            Self::Formant => VOWEL_FORMANTS_HZ.iter().map(formant).collect(),
            Self::HarmonicSweep => (0..SWEEP_FRAMES).map(sweep).collect(),
        }
    }

    pub fn cycles(self) -> Vec<Vec<f32>> {
        self.harmonics()
            .iter()
            .filter_map(|frame| {
                let mut cycle = cycle_from_harmonics(frame)?;
                normalise(&mut cycle);
                Some(cycle)
            })
            .collect()
    }

    pub fn build(self) -> Option<Wavetable> {
        Wavetable::new(&self.cycles())
    }
}

fn series(amplitude: impl Fn(usize) -> f64) -> Vec<Harmonic> {
    (1..=HARMONICS)
        .map(|k| Harmonic::sine(amplitude(k) as f32))
        .collect()
}

fn basic_shapes() -> Vec<Vec<Harmonic>> {
    let odd = |k: usize| k % 2 == 1;
    vec![
        series(|k| if k == 1 { 1.0 } else { 0.0 }),
        series(|k| {
            if odd(k) {
                let sign = if (k / 2) % 2 == 0 { 1.0 } else { -1.0 };
                sign * 8.0 / (PI * PI * (k * k) as f64)
            } else {
                0.0
            }
        }),
        series(|k| 2.0 / (PI * k as f64)),
        series(|k| if odd(k) { 4.0 / (PI * k as f64) } else { 0.0 }),
    ]
}

fn pulse(frame: usize) -> Vec<Harmonic> {
    let width = 0.5 - 0.45 * frame as f64 / (PULSE_FRAMES - 1) as f64;
    (1..=HARMONICS)
        .map(|k| {
            let angle = TAU * k as f64 * width;
            let scale = 2.0 / (PI * k as f64);
            let (cosine, sine) = (scale * angle.sin(), scale * (1.0 - angle.cos()));
            Harmonic {
                amplitude: cosine.hypot(sine) as f32,
                phase_cycles: (cosine.atan2(sine) / TAU) as f32,
            }
        })
        .collect()
}

fn formant(centres_hz: &[f64; 3]) -> Vec<Harmonic> {
    (1..=FORMANT_HARMONICS)
        .map(|k| {
            let amplitude: f64 = centres_hz
                .iter()
                .zip(FORMANT_GAINS)
                .map(|(&centre_hz, gain)| {
                    let distance = (k as f64 - centre_hz / FORMANT_FUNDAMENTAL_HZ) / FORMANT_WIDTH;
                    gain / (1.0 + distance * distance)
                })
                .sum();
            Harmonic::sine(amplitude as f32)
        })
        .collect()
}

fn sweep(frame: u32) -> Vec<Harmonic> {
    let last = 2_usize.pow(frame + 1).min(HARMONICS);
    (1..=last)
        .map(|k| Harmonic::sine((1.0 / k as f64) as f32))
        .collect()
}
