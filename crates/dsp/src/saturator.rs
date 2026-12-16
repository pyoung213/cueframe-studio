use crate::delay::{FractionalDelay, Interpolation};
use crate::filter::{Design, Response, StateVariable};
use crate::oversample::Oversampler;
use crate::shaper::{AntialiasedShaper, Curve};
use crate::taper::db_to_gain;

pub const FACTORS: [usize; 4] = [1, 2, 4, 8];
pub const CURVES: [Curve; 4] = [
    Curve::Tanh,
    Curve::SoftClip,
    Curve::HardClip,
    Curve::BiasedTanh { bias: 0.4 },
];
pub const TILT_PIVOT_HZ: f32 = 1000.0;
pub const TILT_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;
pub const MAX_TILT_DB: f32 = 12.0;
pub const DC_BLOCK_HZ: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub drive_db: f32,
    pub tilt_db: f32,
    pub mix: f32,
    pub output_db: f32,
}

impl Controls {
    pub const NEUTRAL: Self = Self {
        drive_db: 0.0,
        tilt_db: 0.0,
        mix: 1.0,
        output_db: 0.0,
    };
}

pub struct Saturator {
    oversamplers: [Oversampler; 4],
    active: usize,
    shaper: AntialiasedShaper,
    dc_block: StateVariable,
    tilt: StateVariable,
    tilt_db: f32,
    tilt_trim: f32,
    sample_rate_hz: f32,
    dry: FractionalDelay,
    high: [f32; 8],
}

fn tilt_design(tilt_db: f32, sample_rate_hz: f32) -> Option<Design> {
    Design::new(
        Response::HighShelf {
            gain_db: tilt_db.clamp(-MAX_TILT_DB, MAX_TILT_DB),
        },
        TILT_PIVOT_HZ,
        TILT_Q,
        sample_rate_hz,
    )
}

impl Saturator {
    pub fn new(curve: Curve, factor: usize, sample_rate_hz: f32) -> Option<Self> {
        let active = FACTORS.iter().position(|&f| f == factor)?;
        let oversamplers = [1, 2, 4, 8].map(Oversampler::new);
        let [Some(a), Some(b), Some(c), Some(d)] = oversamplers else {
            return None;
        };
        let longest = d.latency();
        let mut saturator = Self {
            oversamplers: [a, b, c, d],
            active,
            shaper: AntialiasedShaper::new(curve),
            dc_block: StateVariable::new(Design::new(
                Response::HighPass,
                DC_BLOCK_HZ,
                TILT_Q,
                sample_rate_hz,
            )?),
            tilt: StateVariable::new(tilt_design(0.0, sample_rate_hz)?),
            tilt_db: 0.0,
            tilt_trim: 1.0,
            sample_rate_hz,
            dry: FractionalDelay::new(longest, Interpolation::Lagrange)?,
            high: [0.0; 8],
        };
        saturator.dry.set_delay(saturator.latency() as f32);
        Some(saturator)
    }

    pub fn latency(&self) -> usize {
        self.oversamplers[self.active].latency()
    }

    pub fn max_latency(&self) -> usize {
        self.oversamplers
            .iter()
            .map(Oversampler::latency)
            .max()
            .unwrap_or(0)
    }

    pub fn set_curve(&mut self, curve: Curve) {
        self.shaper = AntialiasedShaper::new(curve);
    }

    pub fn set_factor(&mut self, factor: usize) -> bool {
        let Some(active) = FACTORS.iter().position(|&f| f == factor) else {
            return false;
        };
        if active != self.active {
            self.active = active;
            self.oversamplers[active].reset();
            self.shaper.reset();
            self.dry.set_delay(self.latency() as f32);
        }
        true
    }

    pub fn reset(&mut self) {
        self.oversamplers.iter_mut().for_each(Oversampler::reset);
        self.shaper.reset();
        self.dc_block.reset();
        self.tilt.reset();
        self.dry.reset();
    }

    fn update_tilt(&mut self, tilt_db: f32) {
        if tilt_db == self.tilt_db {
            return;
        }
        self.tilt_db = tilt_db;
        if let Some(design) = tilt_design(tilt_db, self.sample_rate_hz) {
            self.tilt.set_design(design);
            self.tilt_trim = db_to_gain(-0.5 * tilt_db.clamp(-MAX_TILT_DB, MAX_TILT_DB));
        }
    }

    pub fn process(&mut self, input: f32, controls: Controls) -> f32 {
        self.update_tilt(controls.tilt_db);
        let drive = db_to_gain(controls.drive_db);
        let oversampler = &mut self.oversamplers[self.active];
        let high = &mut self.high[..oversampler.factor()];
        oversampler.upsample(input, high);
        for sample in high.iter_mut() {
            *sample = self.shaper.process(*sample * drive);
        }
        let shaped = oversampler.downsample(high);
        let centred = self.dc_block.process(shaped);
        let wet = self.tilt.process(centred) * self.tilt_trim;
        let dry = self.dry.process(input);
        (dry + controls.mix * (wet - dry)) * db_to_gain(controls.output_db)
    }
}

pub fn transfer(curve: Curve, controls: Controls, input: f32) -> f32 {
    let wet = curve.shape(f64::from(input * db_to_gain(controls.drive_db))) as f32;
    (input + controls.mix * (wet - input)) * db_to_gain(controls.output_db)
}

#[cfg(test)]
#[path = "saturator_tests.rs"]
mod tests;
