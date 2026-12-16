use crate::dynamics::{Ballistics, GainComputer, RmsDetector};
use crate::filter::{Design, Response, StateVariable};
use crate::taper::{db_to_gain, gain_to_db};

pub const RMS_WINDOW_MS: f32 = 10.0;
pub const SIDECHAIN_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;
pub const MIN_SIDECHAIN_HZ: f32 = 10.0;
pub const MAX_MAKEUP_DB: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detection {
    Peak,
    Rms,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub detection: Detection,
    pub sidechain_hpf_hz: Option<f32>,
    pub auto_makeup: bool,
    pub makeup_db: f32,
    pub mix: f32,
}

impl Controls {
    pub const NEUTRAL: Self = Self {
        threshold_db: 0.0,
        ratio: 1.0,
        knee_db: 0.0,
        attack_ms: 10.0,
        release_ms: 100.0,
        detection: Detection::Peak,
        sidechain_hpf_hz: None,
        auto_makeup: false,
        makeup_db: 0.0,
        mix: 1.0,
    };

    pub fn auto_makeup_db(&self) -> f32 {
        GainComputer::new(
            self.threshold_db,
            self.ratio.max(1.0),
            self.knee_db.max(0.0),
        )
        .map_or(0.0, |computer| -computer.gain_db(0.0))
    }

    pub fn static_output_db(&self, input_db: f32) -> f32 {
        let Some(computer) = GainComputer::new(self.threshold_db, self.ratio, self.knee_db) else {
            return input_db;
        };
        if !(self.makeup_db.is_finite() && self.mix.is_finite()) {
            return input_db;
        }
        let wet_db = self.total_makeup_db(&computer) + computer.gain_db(input_db);
        input_db + gain_to_db(blended_gain(wet_db, self.mix.clamp(0.0, 1.0)))
    }

    fn total_makeup_db(&self, computer: &GainComputer) -> f32 {
        let auto = if self.auto_makeup {
            -computer.gain_db(0.0)
        } else {
            0.0
        };
        (self.makeup_db + auto).min(MAX_MAKEUP_DB)
    }
}

pub(crate) fn blended_gain(wet_db: f32, mix: f32) -> f32 {
    1.0 + mix * (db_to_gain(wet_db) - 1.0)
}

pub struct Compressor {
    sidechain: [StateVariable; 2],
    sidechain_hz: f32,
    rms: RmsDetector,
    smoothing: Ballistics,
    computer: GainComputer,
    applied: Controls,
    makeup_db: f32,
    mix: f32,
    sample_rate_hz: f32,
    gain_reduction_db: f32,
}

impl Compressor {
    pub fn new(controls: Controls, sample_rate_hz: f32) -> Option<Self> {
        let design = Design::new(
            Response::HighPass,
            MIN_SIDECHAIN_HZ,
            SIDECHAIN_Q,
            sample_rate_hz,
        )?;
        let mut compressor = Self {
            sidechain: [StateVariable::new(design), StateVariable::new(design)],
            sidechain_hz: MIN_SIDECHAIN_HZ,
            rms: RmsDetector::new(RMS_WINDOW_MS, sample_rate_hz)?,
            smoothing: Ballistics::new(controls.attack_ms, controls.release_ms, sample_rate_hz)?,
            computer: GainComputer::new(controls.threshold_db, controls.ratio, controls.knee_db)?,
            applied: controls,
            makeup_db: 0.0,
            mix: 1.0,
            sample_rate_hz,
            gain_reduction_db: 0.0,
        };
        compressor.apply(controls);
        Some(compressor)
    }

    pub fn reset(&mut self) {
        self.sidechain.iter_mut().for_each(StateVariable::reset);
        self.rms.reset();
        self.smoothing.reset(0.0);
        self.gain_reduction_db = 0.0;
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.gain_reduction_db
    }

    fn apply(&mut self, controls: Controls) {
        if self.applied.sidechain_hpf_hz.is_none() && controls.sidechain_hpf_hz.is_some() {
            self.sidechain.iter_mut().for_each(StateVariable::reset);
        }
        self.applied = controls;
        if let Some(computer) =
            GainComputer::new(controls.threshold_db, controls.ratio, controls.knee_db)
        {
            self.computer = computer;
        }
        self.smoothing
            .set_times(controls.attack_ms, controls.release_ms, self.sample_rate_hz);
        if let Some(hz) = controls.sidechain_hpf_hz
            && hz != self.sidechain_hz
        {
            let highest_hz = self.sample_rate_hz * 0.49;
            let clamped_hz = hz.clamp(MIN_SIDECHAIN_HZ, highest_hz.max(MIN_SIDECHAIN_HZ));
            if let Some(design) = Design::new(
                Response::HighPass,
                clamped_hz,
                SIDECHAIN_Q,
                self.sample_rate_hz,
            ) {
                self.sidechain
                    .iter_mut()
                    .for_each(|svf| svf.set_design(design));
                self.sidechain_hz = hz;
            }
        }
        if controls.makeup_db.is_finite() {
            self.makeup_db = controls.total_makeup_db(&self.computer);
        }
        if controls.mix.is_finite() {
            self.mix = controls.mix.clamp(0.0, 1.0);
        }
    }

    fn level(&mut self, frame: [f32; 2], filtered: bool) -> f32 {
        let keyed = if filtered {
            [
                self.sidechain[0].process(frame[0]),
                self.sidechain[1].process(frame[1]),
            ]
        } else {
            frame
        };
        let linked = keyed[0].abs().max(keyed[1].abs());
        let rms = self.rms.process(linked);
        match self.applied.detection {
            Detection::Peak => linked,
            Detection::Rms => rms,
        }
    }

    pub fn process(&mut self, frame: [f32; 2], controls: Controls) -> [f32; 2] {
        if controls != self.applied {
            self.apply(controls);
        }
        let level = self.level(frame, controls.sidechain_hpf_hz.is_some());
        let target_db = -self.computer.gain_db(gain_to_db(level));
        self.gain_reduction_db = self.smoothing.process(target_db);
        let gain = blended_gain(self.makeup_db - self.gain_reduction_db, self.mix);
        frame.map(|sample| sample * gain)
    }
}

#[cfg(test)]
#[path = "compressor_tests.rs"]
mod tests;
