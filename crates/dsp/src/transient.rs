use crate::dynamics::{Ballistics, RmsDetector};
use crate::taper::{db_to_gain, gain_to_db};

pub const LEVEL_MS: f32 = 5.0;
pub const FAST_ATTACK_MS: f32 = 1.0;
pub const SLOW_ATTACK_MS: f32 = 25.0;
pub const ONSET_RELEASE_MS: f32 = 150.0;
pub const SHORT_RELEASE_MS: f32 = 60.0;
pub const LONG_RELEASE_MS: f32 = 400.0;
pub const MAX_DETECT_DB: f32 = 12.0;
pub const MAX_OUTPUT_DB: f32 = 24.0;
pub const FLOOR_DB: f32 = -120.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub attack: f32,
    pub sustain: f32,
    pub output_db: f32,
    pub mix: f32,
}

impl Controls {
    pub const NEUTRAL: Self = Self {
        attack: 0.0,
        sustain: 0.0,
        output_db: 0.0,
        mix: 1.0,
    };
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn level_db(envelope: f32) -> f32 {
    gain_to_db(envelope).max(FLOOR_DB)
}

pub struct TransientShaper {
    level: RmsDetector,
    fast: Ballistics,
    slow: Ballistics,
    long: Ballistics,
    short: Ballistics,
    gain_db: f32,
}

impl TransientShaper {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        Some(Self {
            level: RmsDetector::new(LEVEL_MS, sample_rate_hz)?,
            fast: Ballistics::new(FAST_ATTACK_MS, ONSET_RELEASE_MS, sample_rate_hz)?,
            slow: Ballistics::new(SLOW_ATTACK_MS, 0.0, sample_rate_hz)?,
            long: Ballistics::new(0.0, LONG_RELEASE_MS, sample_rate_hz)?,
            short: Ballistics::new(0.0, SHORT_RELEASE_MS, sample_rate_hz)?,
            gain_db: 0.0,
        })
    }

    pub fn reset(&mut self) {
        self.level.reset();
        for envelope in [
            &mut self.fast,
            &mut self.slow,
            &mut self.long,
            &mut self.short,
        ] {
            envelope.reset(0.0);
        }
        self.gain_db = 0.0;
    }

    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    pub fn process(&mut self, frame: [f32; 2], controls: Controls) -> [f32; 2] {
        let linked = frame[0].abs().max(frame[1].abs());
        let level = self.level.process(linked);
        let fast = self.fast.process(level);
        let onset_db = (level_db(fast) - level_db(self.slow.process(fast))).min(MAX_DETECT_DB);
        let tail_db = (level_db(self.long.process(level)) - level_db(self.short.process(level)))
            .min(MAX_DETECT_DB);
        let attack = finite_or_zero(controls.attack).clamp(-1.0, 1.0);
        let sustain = finite_or_zero(controls.sustain).clamp(-1.0, 1.0);
        self.gain_db = attack * onset_db + sustain * tail_db;
        let output_db = finite_or_zero(controls.output_db).clamp(-MAX_OUTPUT_DB, MAX_OUTPUT_DB);
        let gain = db_to_gain(self.gain_db + output_db);
        let mix = finite_or_zero(controls.mix).clamp(0.0, 1.0);
        frame.map(|sample| (1.0 - mix) * sample + mix * (gain * sample))
    }
}

#[cfg(test)]
#[path = "transient_tests.rs"]
mod tests;
