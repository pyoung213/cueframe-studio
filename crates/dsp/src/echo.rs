use crate::delay::Line;
use crate::dynamics::{PeakDetector, coefficient};
use crate::filter::{Design, Response, StateVariable};
use crate::subnormal::flush_state;
use crate::taper::db_to_gain;

pub const MIN_DELAY_MS: f32 = 1.0;
pub const MAX_DELAY_MS: f32 = 4000.0;
pub const TIME_GLIDE_MS: f32 = 50.0;
pub const MAX_GLIDE_SAMPLES_PER_SAMPLE: f64 = 1.0;
pub const FILTER_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;
pub const MAX_FEEDBACK: f32 = 1.0;
pub const DUCK_ATTACK_MS: f32 = 5.0;
pub const DUCK_RELEASE_MS: f32 = 200.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub time_ms: f32,
    pub feedback: f32,
    pub low_cut_hz: f32,
    pub high_cut_hz: f32,
    pub drive_db: f32,
    pub ping_pong: bool,
    pub duck_db: f32,
    pub mix: f32,
}

impl Controls {
    pub const NEUTRAL: Self = Self {
        time_ms: 250.0,
        feedback: 0.0,
        low_cut_hz: 20.0,
        high_cut_hz: 20_000.0,
        drive_db: 0.0,
        ping_pong: false,
        duck_db: 0.0,
        mix: 0.0,
    };
}

pub struct Echo {
    lines: [Line; 2],
    low_cut: [StateVariable; 2],
    high_cut: [StateVariable; 2],
    ducker: PeakDetector,
    delay_samples: f64,
    glide: f64,
    filters_hz: (f32, f32),
    sample_rate_hz: f32,
    longest_samples: f64,
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn design(response: Response, hz: f32, sample_rate_hz: f32) -> Option<Design> {
    let highest_hz = sample_rate_hz * 0.49;
    Design::new(
        response,
        hz.clamp(10.0, highest_hz.max(10.0)),
        FILTER_Q,
        sample_rate_hz,
    )
}

impl Echo {
    pub fn new(controls: Controls, sample_rate_hz: f32) -> Option<Self> {
        let longest_samples = f64::from(MAX_DELAY_MS) * 1e-3 * f64::from(sample_rate_hz);
        if !(longest_samples.is_finite() && longest_samples >= 8.0) {
            return None;
        }
        let len = longest_samples.ceil() as usize + 4;
        let low = StateVariable::new(design(
            Response::HighPass,
            controls.low_cut_hz,
            sample_rate_hz,
        )?);
        let high = StateVariable::new(design(
            Response::LowPass,
            controls.high_cut_hz,
            sample_rate_hz,
        )?);
        let mut echo = Self {
            lines: [Line::new(len)?, Line::new(len)?],
            low_cut: [low.clone(), low],
            high_cut: [high.clone(), high],
            ducker: PeakDetector::new(DUCK_ATTACK_MS, DUCK_RELEASE_MS, sample_rate_hz)?,
            delay_samples: 0.0,
            glide: coefficient(TIME_GLIDE_MS, sample_rate_hz)?,
            filters_hz: (controls.low_cut_hz, controls.high_cut_hz),
            sample_rate_hz,
            longest_samples,
        };
        echo.delay_samples = echo.target_samples(controls.time_ms).unwrap_or(2.0);
        Some(echo)
    }

    pub fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::reset);
        self.low_cut
            .iter_mut()
            .chain(&mut self.high_cut)
            .for_each(StateVariable::reset);
        self.ducker.reset();
    }

    pub fn snap_time(&mut self, time_ms: f32) {
        if let Some(samples) = self.target_samples(time_ms) {
            self.delay_samples = samples;
        }
    }

    pub fn delay_samples(&self) -> f64 {
        self.delay_samples
    }

    fn target_samples(&self, time_ms: f32) -> Option<f64> {
        time_ms.is_finite().then(|| {
            let ms = time_ms.clamp(MIN_DELAY_MS, MAX_DELAY_MS);
            (f64::from(ms) * 1e-3 * f64::from(self.sample_rate_hz)).clamp(2.0, self.longest_samples)
        })
    }

    fn retune_filters(&mut self, low_cut_hz: f32, high_cut_hz: f32) {
        if low_cut_hz != self.filters_hz.0
            && let Some(low) = design(Response::HighPass, low_cut_hz, self.sample_rate_hz)
        {
            self.filters_hz.0 = low_cut_hz;
            self.low_cut.iter_mut().for_each(|svf| svf.set_design(low));
        }
        if high_cut_hz != self.filters_hz.1
            && let Some(high) = design(Response::LowPass, high_cut_hz, self.sample_rate_hz)
        {
            self.filters_hz.1 = high_cut_hz;
            self.high_cut
                .iter_mut()
                .for_each(|svf| svf.set_design(high));
        }
    }

    fn feedback_path(&mut self, channel: usize, tap: f32, drive: f32) -> f32 {
        let filtered = self.high_cut[channel].process(self.low_cut[channel].process(tap));
        (f64::from(drive) * f64::from(filtered)).tanh() as f32 / drive
    }

    pub fn process(&mut self, frame: [f32; 2], controls: Controls) -> [f32; 2] {
        self.retune_filters(controls.low_cut_hz, controls.high_cut_hz);
        if let Some(target) = self.target_samples(controls.time_ms) {
            let step = (1.0 - self.glide) * (target - self.delay_samples);
            let limited = step.clamp(-MAX_GLIDE_SAMPLES_PER_SAMPLE, MAX_GLIDE_SAMPLES_PER_SAMPLE);
            self.delay_samples = flush_state(self.delay_samples + limited);
        }
        let taps = [0, 1].map(|c| self.lines[c].read(self.delay_samples) as f32);
        let drive = db_to_gain(finite_or_zero(controls.drive_db).clamp(0.0, 36.0));
        let returned = [0, 1].map(|c| self.feedback_path(c, taps[c], drive));
        let feedback = if controls.feedback.is_finite() {
            controls.feedback.clamp(0.0, MAX_FEEDBACK)
        } else {
            0.0
        };
        let writes = if controls.ping_pong {
            [
                0.5 * (frame[0] + frame[1]) + feedback * returned[1],
                feedback * returned[0],
            ]
        } else {
            [0, 1].map(|c| frame[c] + feedback * returned[c])
        };
        for (line, sample) in self.lines.iter_mut().zip(writes) {
            line.write(sample);
        }
        let level = self
            .ducker
            .process(frame[0].abs().max(frame[1].abs()))
            .min(1.0);
        let duck = db_to_gain(-finite_or_zero(controls.duck_db).clamp(0.0, 48.0) * level);
        let mix = if controls.mix.is_finite() {
            controls.mix.clamp(0.0, 1.0)
        } else {
            0.0
        };
        [0, 1].map(|c| frame[c] + mix * (taps[c] * duck - frame[c]))
    }
}

#[cfg(test)]
#[path = "echo_tests.rs"]
mod tests;
