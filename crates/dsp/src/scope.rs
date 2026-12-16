use crate::pitch::{MAXIMUM_WINDOW_FRAMES, PitchEstimator, rising_crossings};
use std::ops::RangeInclusive;

pub const LOWEST_PITCH_HZ: f64 = 30.0;
pub const HIGHEST_PITCH_HZ: f64 = 2_000.0;
pub const CYCLES: usize = 4;
pub const FREE_RUN_SECONDS: f64 = 0.05;
pub const HYSTERESIS_FRACTION: f32 = 0.1;
pub const PITCH_TOLERANCE: f64 = 0.002;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trace {
    pub start: usize,
    pub lead: f64,
    pub end: usize,
    pub period_frames: Option<f64>,
    pub pitch_hz: Option<f64>,
    pub triggered: bool,
}

pub struct ScopeTracer {
    sample_rate_hz: f64,
    estimator: Option<PitchEstimator>,
    lags: RangeInclusive<usize>,
    history_frames: usize,
}

impl ScopeTracer {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        Self::within(sample_rate_hz, usize::MAX)
    }

    pub fn within(sample_rate_hz: f32, history_limit: usize) -> Option<Self> {
        let rate = f64::from(sample_rate_hz);
        let longest = (rate / LOWEST_PITCH_HZ * (1.0 + PITCH_TOLERANCE)).ceil();
        let shortest = (rate / HIGHEST_PITCH_HZ * (1.0 - PITCH_TOLERANCE)).floor();
        if !rate.is_finite()
            || rate < 1.0
            || longest < 1.0
            || 4.0 * longest > MAXIMUM_WINDOW_FRAMES as f64
        {
            return None;
        }
        let longest = longest as usize;
        let window_frames = (4 * longest).next_power_of_two();
        let free_run = (rate * FREE_RUN_SECONDS).ceil() as usize;
        let history_frames = window_frames
            .max((CYCLES + 2) * longest + 2)
            .max(2 * free_run + 2);
        if history_frames > history_limit {
            return None;
        }
        let estimator = if rate / HIGHEST_PITCH_HZ >= 2.0 {
            PitchEstimator::new(window_frames)
        } else {
            None
        };
        Some(Self {
            sample_rate_hz: rate,
            estimator,
            lags: (shortest as usize).max(1)..=longest,
            history_frames,
        })
    }

    pub fn history_frames(&self) -> usize {
        self.history_frames
    }

    pub fn sample_rate_hz(&self) -> f64 {
        self.sample_rate_hz
    }

    pub fn trace(&mut self, samples: &[f32]) -> Option<Trace> {
        let period = self.period(samples);
        self.trace_locked(samples, period, None)
    }

    pub fn trace_locked(
        &self,
        samples: &[f32],
        period: Option<f64>,
        near: Option<f64>,
    ) -> Option<Trace> {
        let count = samples.len();
        let period = period
            .filter(|&period| period >= 1.0 && (period * CYCLES as f64).ceil() < count as f64);
        let segment = period
            .map_or(self.sample_rate_hz * FREE_RUN_SECONDS, |period| {
                period * CYCLES as f64
            })
            .ceil() as usize;
        let latest_start = count.checked_sub(segment.checked_add(1)?)?;
        let search = period.unwrap_or(segment as f64).ceil() as usize;
        let tail = count.saturating_sub(segment + search + 1);
        let peak = samples[tail..]
            .iter()
            .fold(0.0_f32, |peak, x| peak.max(x.abs()));
        let trigger = self.estimator.as_ref().and_then(|_| {
            let crossings = rising_crossings(
                samples,
                latest_start.saturating_sub(search).max(1)..=latest_start,
                peak * HYSTERESIS_FRACTION,
            );
            let distance = |crossing: usize| {
                period
                    .zip(near.filter(|near| near.is_finite()))
                    .map_or(0.0, |(period, near)| {
                        phase_distance(crossing as f64 - lead(samples, crossing), near, period)
                    })
            };
            crossings
                .fold(None, |best: Option<(usize, f64)>, crossing| {
                    let measured = distance(crossing);
                    match best {
                        Some((_, closest)) if measured > closest => best,
                        _ => Some((crossing, measured)),
                    }
                })
                .map(|(crossing, _)| crossing)
        });
        let start = trigger.unwrap_or(latest_start);
        Some(Trace {
            start,
            lead: trigger.map_or(0.0, |start| lead(samples, start)),
            end: (start + segment).min(count - 1),
            period_frames: period,
            pitch_hz: period.map(|period| self.sample_rate_hz / period),
            triggered: trigger.is_some() && peak > 0.0,
        })
    }

    pub fn period(&mut self, samples: &[f32]) -> Option<f64> {
        let estimator = self.estimator.as_mut()?;
        let window = samples.len().checked_sub(estimator.window_frames())?;
        let period = estimator.period_frames(&samples[window..], self.lags.clone())?;
        is_tracked(self.sample_rate_hz / period).then_some(period)
    }
}

fn lead(samples: &[f32], crossing: usize) -> f64 {
    let before = f64::from(samples[crossing - 1]);
    let after = f64::from(samples[crossing]);
    if after > before {
        (after / (after - before)).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn phase_distance(crossing: f64, near: f64, period: f64) -> f64 {
    let offset = (crossing - near).rem_euclid(period);
    offset.min(period - offset)
}

pub fn is_tracked(pitch_hz: f64) -> bool {
    (LOWEST_PITCH_HZ * (1.0 - PITCH_TOLERANCE)..=HIGHEST_PITCH_HZ * (1.0 + PITCH_TOLERANCE))
        .contains(&pitch_hz)
}

#[cfg(test)]
#[path = "scope_tests.rs"]
mod tests;
