use super::finite_or;
use crate::dynamics::{Ballistics, GainComputer, RmsDetector};
use crate::taper::{db_to_gain, gain_to_db};

pub const COMPRESSOR_RMS_MS: f32 = 3.0;
pub const COMPRESSOR_KNEE_OFFSET_DB: f32 = 3.010_3;
pub const COMPRESSOR_DETECTOR_LAG_MS: f32 = 4.0;
pub const COMPRESSOR_MAKEUP: f64 = 0.003;
const COMPRESSOR_MAKEUP_THRESHOLD_DB: f64 = -30.0;
pub const COMPRESSOR_MAX_RATIO: f32 = 100.0;
pub const COMPRESSOR_MAX_TIME_MS: f32 = 2000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressorControls {
    pub on: bool,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

impl CompressorControls {
    pub const OFF: Self = Self {
        on: false,
        threshold_db: -20.0,
        ratio: 4.0,
        attack_ms: 10.0,
        release_ms: 100.0,
    };

    fn threshold_db(&self) -> f32 {
        finite_or(self.threshold_db, 0.0).clamp(-60.0, 0.0)
    }

    fn ratio(&self) -> f32 {
        finite_or(self.ratio, 1.0).clamp(1.0, COMPRESSOR_MAX_RATIO)
    }
}

pub fn compressor_makeup_db(threshold_db: f32, ratio: f32) -> f32 {
    let controls = CompressorControls {
        threshold_db,
        ratio,
        ..CompressorControls::OFF
    };
    let threshold = f64::from(controls.threshold_db()).max(COMPRESSOR_MAKEUP_THRESHOLD_DB);
    let ratio = f64::from(controls.ratio());
    let reduction = -threshold * (1.0 - 1.0 / ratio);
    (20.0 * (1.0 + COMPRESSOR_MAKEUP * reduction * reduction).log10()) as f32
}

fn time_ms(ms: f32) -> f32 {
    (finite_or(ms, 0.0).clamp(0.0, COMPRESSOR_MAX_TIME_MS) - COMPRESSOR_DETECTOR_LAG_MS).max(0.0)
}

pub(super) struct Compressor {
    detector: RmsDetector,
    ballistics: Ballistics,
    computer: GainComputer,
    makeup_db: f32,
    applied: Option<[f32; 4]>,
    gain_reduction_db: f32,
    sample_rate_hz: f32,
}

impl Compressor {
    pub(super) fn new(sample_rate_hz: f32) -> Option<Self> {
        Some(Self {
            detector: RmsDetector::new(COMPRESSOR_RMS_MS, sample_rate_hz)?,
            ballistics: Ballistics::new(0.0, 0.0, sample_rate_hz)?,
            computer: GainComputer::new(0.0, 1.0, 0.0)?,
            makeup_db: 0.0,
            applied: None,
            gain_reduction_db: 0.0,
            sample_rate_hz,
        })
    }

    pub(super) fn reset(&mut self) {
        self.detector.reset();
        self.ballistics.reset(0.0);
        self.gain_reduction_db = 0.0;
    }

    pub(super) fn gain_reduction_db(&self) -> f32 {
        self.gain_reduction_db
    }

    fn apply(&mut self, controls: &CompressorControls) {
        let threshold_db = controls.threshold_db();
        let ratio = controls.ratio();
        let attack_ms = time_ms(controls.attack_ms);
        let release_ms = time_ms(controls.release_ms);
        let key = [threshold_db, ratio, attack_ms, release_ms];
        if self.applied == Some(key) {
            return;
        }
        self.applied = Some(key);
        if let Some(computer) =
            GainComputer::new(threshold_db + COMPRESSOR_KNEE_OFFSET_DB, ratio, 0.0)
        {
            self.computer = computer;
        }
        self.ballistics
            .set_times(attack_ms, release_ms, self.sample_rate_hz);
        self.makeup_db = compressor_makeup_db(threshold_db, ratio);
    }

    pub(super) fn process(&mut self, frame: [f32; 2], controls: &CompressorControls) -> [f32; 2] {
        self.apply(controls);
        let [left, right] = frame.map(f64::from);
        let level = self
            .detector
            .process_power(0.5 * (left * left + right * right));
        let target_db = -self.computer.gain_db(gain_to_db(level));
        self.gain_reduction_db = self.ballistics.process(target_db);
        let gain = db_to_gain(self.makeup_db - self.gain_reduction_db);
        frame.map(|sample| sample * gain)
    }
}
