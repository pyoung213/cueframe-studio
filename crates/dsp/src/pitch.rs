use crate::fft::{transform_with, twiddles};
use std::f64::consts::PI;
use std::ops::RangeInclusive;

pub const KEY_MAXIMUM_THRESHOLD: f64 = 0.9;
pub const MINIMUM_CLARITY: f64 = 0.5;
pub const MAXIMUM_WINDOW_FRAMES: usize = 1 << 24;
const MAXIMUM_REFINEMENTS: usize = 4;
const MAXIMUM_DIVISOR: usize = 8;
const DIVISOR_HEIGHT_TOLERANCE: f64 = 0.005;
const ALWAYS_REFINED_LAGS: usize = 8;
const REFINEMENT_ITERATIONS: usize = 16;
const REFINEMENT_CANDIDATE_FRACTION: f64 = 0.3;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Peak {
    lag: f64,
    height: f64,
}

pub struct PitchEstimator {
    window_frames: usize,
    centred: Vec<f64>,
    real: Vec<f64>,
    imaginary: Vec<f64>,
    power: Vec<f64>,
    prefix_energy: Vec<f64>,
    nsdf: Vec<f64>,
    maxima: Vec<usize>,
    interpolated: Vec<Peak>,
    twiddles: Vec<(f64, f64)>,
}

impl PitchEstimator {
    pub fn new(window_frames: usize) -> Option<Self> {
        if !(16..=MAXIMUM_WINDOW_FRAMES).contains(&window_frames)
            || !window_frames.is_power_of_two()
        {
            return None;
        }
        let fft_size = 2 * window_frames;
        Some(Self {
            window_frames,
            centred: vec![0.0; window_frames],
            real: vec![0.0; fft_size],
            imaginary: vec![0.0; fft_size],
            power: vec![0.0; window_frames + 1],
            prefix_energy: vec![0.0; window_frames + 1],
            nsdf: Vec::with_capacity(window_frames),
            maxima: Vec::with_capacity(window_frames),
            interpolated: Vec::with_capacity(window_frames),
            twiddles: twiddles(fft_size),
        })
    }

    pub fn window_frames(&self) -> usize {
        self.window_frames
    }

    pub fn period_frames(&mut self, samples: &[f32], lags: RangeInclusive<usize>) -> Option<f64> {
        let (lowest, highest) = (*lags.start(), *lags.end());
        if samples.len() != self.window_frames
            || lowest < 1
            || highest >= self.window_frames.saturating_sub(2)
        {
            return None;
        }
        if samples.iter().all(|&x| x == samples[0]) {
            return None;
        }
        let mean = samples.iter().map(|&x| f64::from(x)).sum::<f64>() / samples.len() as f64;
        for (centred, &sample) in self.centred.iter_mut().zip(samples) {
            *centred = f64::from(sample) - mean;
        }
        self.autocorrelate();
        self.normalised_square_differences(highest + 2);
        let peak = self.key_maximum()?;
        (lowest as f64 - 0.5 <= peak.lag && peak.lag <= highest as f64 + 0.5).then_some(peak.lag)
    }

    fn autocorrelate(&mut self) {
        self.real.fill(0.0);
        self.imaginary.fill(0.0);
        self.real[..self.window_frames].copy_from_slice(&self.centred);
        transform_with(&mut self.real, &mut self.imaginary, false, &self.twiddles);
        for (real, imaginary) in self.real.iter_mut().zip(self.imaginary.iter_mut()) {
            *real = *real * *real + *imaginary * *imaginary;
            *imaginary = 0.0;
        }
        self.power
            .copy_from_slice(&self.real[..=self.window_frames]);
        transform_with(&mut self.real, &mut self.imaginary, true, &self.twiddles);
    }

    fn normalised_square_differences(&mut self, maximum_lag: usize) {
        self.nsdf.clear();
        let scale = self.real[0];
        if scale <= 0.0 {
            self.nsdf.resize(maximum_lag, 0.0);
            return;
        }
        for (index, sample) in self.centred.iter().enumerate() {
            self.prefix_energy[index + 1] = self.prefix_energy[index] + sample * sample;
        }
        for lag in 0..maximum_lag {
            let height = self.square_difference(self.real[lag] / scale, lag as f64);
            self.nsdf.push(height);
        }
    }

    fn square_difference(&self, correlation_ratio: f64, lag: f64) -> f64 {
        let energy = self.prefix_energy[self.window_frames];
        let overlap = self.prefix_energy_at(self.window_frames as f64 - lag) + energy
            - self.prefix_energy_at(lag);
        if overlap > 0.0 {
            2.0 * correlation_ratio * energy / overlap
        } else {
            0.0
        }
    }

    fn prefix_energy_at(&self, position: f64) -> f64 {
        let lower = (position.floor().max(0.0) as usize).min(self.window_frames);
        let upper = (lower + 1).min(self.window_frames);
        let fraction = position - lower as f64;
        self.prefix_energy[lower]
            + (self.prefix_energy[upper] - self.prefix_energy[lower]) * fraction
    }

    fn band_limited_correlation_ratio(&self, lag: f64) -> f64 {
        let nyquist = self.power.len() - 1;
        let (rotation_sin, rotation_cos) = (PI * lag / nyquist as f64).sin_cos();
        let (mut cos, mut sin) = (1.0, 0.0);
        let mut correlation = self.power[0];
        let mut total = self.power[0];
        for &power in &self.power[1..nyquist] {
            (cos, sin) = (
                cos * rotation_cos - sin * rotation_sin,
                sin * rotation_cos + cos * rotation_sin,
            );
            correlation += 2.0 * power * cos;
            total += 2.0 * power;
        }
        correlation += self.power[nyquist] * (PI * lag).cos();
        total += self.power[nyquist];
        if total > 0.0 {
            correlation / total
        } else {
            0.0
        }
    }

    fn band_limited_height(&self, lag: f64) -> f64 {
        self.square_difference(self.band_limited_correlation_ratio(lag), lag)
    }

    fn band_limited_peak(&self, near: f64) -> Peak {
        let ratio = (5.0_f64.sqrt() - 1.0) / 2.0;
        let (mut low, mut high) = ((near - 1.0).max(0.0), near + 1.0);
        let mut left = high - ratio * (high - low);
        let mut right = low + ratio * (high - low);
        let mut left_height = self.band_limited_height(left);
        let mut right_height = self.band_limited_height(right);
        for _ in 0..REFINEMENT_ITERATIONS {
            if left_height < right_height {
                low = left;
                left = right;
                left_height = right_height;
                right = low + ratio * (high - low);
                right_height = self.band_limited_height(right);
            } else {
                high = right;
                right = left;
                right_height = left_height;
                left = high - ratio * (high - low);
                left_height = self.band_limited_height(left);
            }
        }
        let lag = (low + high) / 2.0;
        Peak {
            lag,
            height: self.band_limited_height(lag),
        }
    }

    fn shortest_period(&self, peak: Peak, highest: f64) -> Peak {
        let first_lobe_end = self.nsdf.iter().position(|&value| value < 0.0);
        let mut chosen = peak;
        loop {
            let mut reference = None;
            let Some(shorter) = (2..=MAXIMUM_DIVISOR).rev().find_map(|divisor| {
                let target = chosen.lag / divisor as f64;
                if target < 1.0
                    || divisor > 2 && !self.sampled_maximum_near(target, highest, first_lobe_end)
                {
                    return None;
                }
                let required = if divisor == 2 {
                    KEY_MAXIMUM_THRESHOLD * highest
                } else {
                    let reference = *reference.get_or_insert_with(|| {
                        self.band_limited_peak(chosen.lag).height.max(chosen.height)
                    });
                    (KEY_MAXIMUM_THRESHOLD * highest).max(reference - DIVISOR_HEIGHT_TOLERANCE)
                };
                let peak = self.band_limited_peak(target);
                (peak.height >= required && (peak.lag - target).abs() < 0.5).then_some(peak)
            }) else {
                return chosen;
            };
            chosen = shorter;
        }
    }

    fn sampled_maximum_near(
        &self,
        target: f64,
        highest: f64,
        first_lobe_end: Option<usize>,
    ) -> bool {
        let Some(first_lobe_end) = first_lobe_end else {
            return false;
        };
        let nearest = target.round() as usize;
        (nearest.saturating_sub(1).max(first_lobe_end + 1)..=nearest + 1)
            .filter(|&lag| lag + 1 < self.nsdf.len())
            .any(|lag| {
                let height = self.nsdf[lag];
                height >= self.nsdf[lag - 1]
                    && height >= self.nsdf[lag + 1]
                    && height >= REFINEMENT_CANDIDATE_FRACTION * highest
            })
    }

    fn key_maxima(&mut self) {
        let nsdf = &self.nsdf;
        let maxima = &mut self.maxima;
        maxima.clear();
        let mut best: Option<usize> = None;
        let mut positive = false;
        for lag in 1..nsdf.len().saturating_sub(1) {
            if nsdf[lag - 1] < 0.0 && nsdf[lag] >= 0.0 {
                positive = true;
                best = None;
            } else if nsdf[lag - 1] >= 0.0 && nsdf[lag] < 0.0 {
                if positive && let Some(best) = best {
                    maxima.push(best);
                }
                positive = false;
            }
            let local = nsdf[lag] >= nsdf[lag - 1] && nsdf[lag] >= nsdf[lag + 1];
            if positive && local && best.is_none_or(|best| nsdf[lag] > nsdf[best]) {
                best = Some(lag);
            }
        }
        if positive && let Some(best) = best {
            maxima.push(best);
        }
    }

    fn key_maximum(&mut self) -> Option<Peak> {
        self.key_maxima();
        self.interpolated.clear();
        for &lag in &self.maxima {
            self.interpolated.push(parabolic_peak(&self.nsdf, lag));
        }
        let highest_interpolated = self
            .interpolated
            .iter()
            .map(|peak| peak.height)
            .fold(f64::NEG_INFINITY, f64::max);
        if highest_interpolated < REFINEMENT_CANDIDATE_FRACTION * MINIMUM_CLARITY {
            return None;
        }
        let mut highest = highest_interpolated;
        let mut refinements_left = MAXIMUM_REFINEMENTS;
        for index in 0..self.maxima.len() {
            let (lag, candidate) = (self.maxima[index], self.interpolated[index]);
            let mut peak = candidate;
            let plausible = peak.height >= REFINEMENT_CANDIDATE_FRACTION * highest_interpolated;
            let imprecise = lag < ALWAYS_REFINED_LAGS;
            let below = peak.height < KEY_MAXIMUM_THRESHOLD * highest;
            if plausible && (imprecise || below) && refinements_left > 0 {
                refinements_left -= 1;
                peak = self.band_limited_peak(lag as f64);
            }
            highest = highest.max(peak.height);
            if highest >= MINIMUM_CLARITY && peak.height >= KEY_MAXIMUM_THRESHOLD * highest {
                return Some(self.shortest_period(peak, highest));
            }
        }
        None
    }
}

fn parabolic_peak(values: &[f64], index: usize) -> Peak {
    let centre = values[index];
    let flat = Peak {
        lag: index as f64,
        height: centre,
    };
    if index == 0 || index + 1 >= values.len() {
        return flat;
    }
    let (left, right) = (values[index - 1], values[index + 1]);
    let curvature = left - 2.0 * centre + right;
    if curvature >= 0.0 {
        return flat;
    }
    let offset = 0.5 * (left - right) / curvature;
    Peak {
        lag: index as f64 + offset,
        height: centre - 0.25 * (left - right) * offset,
    }
}

pub fn rising_crossings(
    samples: &[f32],
    searching: RangeInclusive<usize>,
    hysteresis: f32,
) -> impl Iterator<Item = usize> + '_ {
    let crossing =
        move |index: usize| index >= 1 && samples[index - 1] < 0.0 && samples[index] >= 0.0;
    let lower = (*searching.start()).max(1);
    let upper = (*searching.end()).min(samples.len().saturating_sub(1));
    let end = if samples.is_empty() || lower > upper {
        lower
    } else {
        upper + 1
    };
    let armed = (0..lower.min(samples.len()))
        .rev()
        .find_map(|index| {
            if crossing(index) {
                Some(false)
            } else {
                (samples[index] <= -hysteresis).then_some(true)
            }
        })
        .unwrap_or(false);
    (lower..end)
        .scan(armed, move |armed, index| {
            if samples[index] <= -hysteresis {
                *armed = true;
            }
            let crossed = *armed && crossing(index);
            if crossed {
                *armed = false;
            }
            Some(crossed.then_some(index))
        })
        .flatten()
}

#[cfg(test)]
#[path = "pitch_tests.rs"]
mod tests;
