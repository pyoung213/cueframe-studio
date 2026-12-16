use crate::compressor::{self, Compressor, Detection};
use crate::dynamics::coefficient;
use crate::filter::{Design, Response, StateVariable};
use crate::taper::db_to_gain;
use std::f32::consts::FRAC_1_SQRT_2;

pub const BANDS: usize = 3;
pub const MIN_CROSSOVER_HZ: f32 = 20.0;
pub const MAX_CROSSOVER_RATIO: f32 = 0.45;
pub const KNEE_DB: f32 = 6.0;
pub const MAX_OUTPUT_DB: f32 = 24.0;
pub const GLIDE_MS: f32 = 20.0;
pub const SNAP_RATIO: f32 = 1.0001;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
}

impl Band {
    pub const NEUTRAL: Self = Self {
        threshold_db: 0.0,
        ratio: 1.0,
        attack_ms: 10.0,
        release_ms: 100.0,
        makeup_db: 0.0,
    };

    fn compressor(self, mix: f32) -> compressor::Controls {
        compressor::Controls {
            threshold_db: self.threshold_db,
            ratio: self.ratio,
            knee_db: KNEE_DB,
            attack_ms: self.attack_ms,
            release_ms: self.release_ms,
            detection: Detection::Peak,
            sidechain_hpf_hz: None,
            auto_makeup: false,
            makeup_db: self.makeup_db,
            mix,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub low_hz: f32,
    pub high_hz: f32,
    pub bands: [Band; BANDS],
    pub mix: f32,
    pub output_db: f32,
}

impl Controls {
    pub const NEUTRAL: Self = Self {
        low_hz: 200.0,
        high_hz: 3000.0,
        bands: [Band::NEUTRAL; BANDS],
        mix: 1.0,
        output_db: 0.0,
    };
}

#[derive(Clone)]
struct Split {
    low: [StateVariable; 2],
    all_pass: StateVariable,
}

impl Split {
    fn new(hz: f32, sample_rate_hz: f32) -> Option<Self> {
        let low = StateVariable::new(design(Response::LowPass, hz, sample_rate_hz)?);
        Some(Self {
            low: [low.clone(), low],
            all_pass: StateVariable::new(design(Response::AllPass, hz, sample_rate_hz)?),
        })
    }

    fn tune(&mut self, hz: f32, sample_rate_hz: f32) {
        if let (Some(low), Some(all_pass)) = (
            design(Response::LowPass, hz, sample_rate_hz),
            design(Response::AllPass, hz, sample_rate_hz),
        ) {
            self.low.iter_mut().for_each(|svf| svf.set_design(low));
            self.all_pass.set_design(all_pass);
        }
    }

    fn reset(&mut self) {
        self.low.iter_mut().for_each(StateVariable::reset);
        self.all_pass.reset();
    }

    fn process(&mut self, input: f32) -> (f32, f32) {
        let [first, second] = &mut self.low;
        let low = second.process(first.process(input));
        (low, self.all_pass.process(input) - low)
    }
}

fn design(response: Response, hz: f32, sample_rate_hz: f32) -> Option<Design> {
    Design::new(response, hz, FRAC_1_SQRT_2, sample_rate_hz)
}

#[derive(Clone)]
struct Crossover {
    lower: Split,
    upper: Split,
    align: StateVariable,
}

impl Crossover {
    fn new(low_hz: f32, high_hz: f32, sample_rate_hz: f32) -> Option<Self> {
        Some(Self {
            lower: Split::new(low_hz, sample_rate_hz)?,
            upper: Split::new(high_hz, sample_rate_hz)?,
            align: StateVariable::new(design(Response::AllPass, high_hz, sample_rate_hz)?),
        })
    }

    fn tune(&mut self, low_hz: f32, high_hz: f32, sample_rate_hz: f32) {
        self.lower.tune(low_hz, sample_rate_hz);
        self.upper.tune(high_hz, sample_rate_hz);
        if let Some(align) = design(Response::AllPass, high_hz, sample_rate_hz) {
            self.align.set_design(align);
        }
    }

    fn reset(&mut self) {
        self.lower.reset();
        self.upper.reset();
        self.align.reset();
    }

    fn process(&mut self, input: f32) -> [f32; BANDS] {
        let (low, rest) = self.lower.process(input);
        let (mid, high) = self.upper.process(rest);
        [self.align.process(low), mid, high]
    }
}

pub struct Multiband {
    crossovers: [Crossover; 2],
    compressors: [Compressor; BANDS],
    tuned: (f32, f32),
    glide: f32,
    sample_rate_hz: f32,
}

impl Multiband {
    pub fn new(controls: Controls, sample_rate_hz: f32) -> Option<Self> {
        let (low_hz, high_hz) = crossover_hz(controls, sample_rate_hz)?;
        let crossover = Crossover::new(low_hz, high_hz, sample_rate_hz)?;
        let mix = mix(controls.mix);
        let [low, mid, high] = controls.bands;
        Some(Self {
            crossovers: [crossover.clone(), crossover],
            compressors: [
                Compressor::new(low.compressor(mix), sample_rate_hz)?,
                Compressor::new(mid.compressor(mix), sample_rate_hz)?,
                Compressor::new(high.compressor(mix), sample_rate_hz)?,
            ],
            tuned: (low_hz, high_hz),
            glide: coefficient(GLIDE_MS, sample_rate_hz)? as f32,
            sample_rate_hz,
        })
    }

    pub fn reset(&mut self) {
        self.crossovers.iter_mut().for_each(Crossover::reset);
        self.compressors.iter_mut().for_each(Compressor::reset);
    }

    pub fn gain_reduction_db(&self) -> [f32; BANDS] {
        self.compressors
            .each_ref()
            .map(Compressor::gain_reduction_db)
    }

    pub fn process(&mut self, frame: [f32; 2], controls: Controls) -> [f32; 2] {
        if let Some(target) = crossover_hz(controls, self.sample_rate_hz)
            && target != self.tuned
        {
            let tuned = (
                glide(self.tuned.0, target.0, self.glide),
                glide(self.tuned.1, target.1, self.glide),
            );
            self.crossovers
                .iter_mut()
                .for_each(|crossover| crossover.tune(tuned.0, tuned.1, self.sample_rate_hz));
            self.tuned = tuned;
        }
        let [left, right] = [
            self.crossovers[0].process(finite_or_silent(frame[0])),
            self.crossovers[1].process(finite_or_silent(frame[1])),
        ];
        let mix = mix(controls.mix);
        let mut output = [0.0f32; 2];
        for (band, compressor) in self.compressors.iter_mut().enumerate() {
            let shaped = compressor.process(
                [left[band], right[band]],
                controls.bands[band].compressor(mix),
            );
            output[0] += shaped[0];
            output[1] += shaped[1];
        }
        let gain = db_to_gain(trim_db(controls.output_db));
        output.map(|sample| sample * gain)
    }
}

fn glide(current: f32, target: f32, coefficient: f32) -> f32 {
    let next = target * (current / target).powf(coefficient);
    if (next / target).max(target / next) <= SNAP_RATIO {
        target
    } else {
        next
    }
}

#[derive(Clone, Copy)]
pub struct BandResponse {
    sections: [Design; 4],
    sample_rate_hz: f32,
    crossovers_hz: (f32, f32),
}

impl BandResponse {
    pub fn new(controls: Controls, sample_rate_hz: f32) -> Option<Self> {
        let (low_hz, high_hz) = crossover_hz(controls, sample_rate_hz)?;
        Some(Self {
            sections: [
                design(Response::LowPass, low_hz, sample_rate_hz)?,
                design(Response::HighPass, low_hz, sample_rate_hz)?,
                design(Response::LowPass, high_hz, sample_rate_hz)?,
                design(Response::HighPass, high_hz, sample_rate_hz)?,
            ],
            sample_rate_hz,
            crossovers_hz: (low_hz, high_hz),
        })
    }

    pub fn crossovers_hz(&self) -> (f32, f32) {
        self.crossovers_hz
    }

    pub fn magnitudes(&self, frequency_hz: f32) -> [f64; BANDS] {
        let [below_low, above_low, below_high, above_high] = self.sections.map(|section| {
            section
                .magnitude_at(frequency_hz, self.sample_rate_hz)
                .powi(2)
        });
        [below_low, above_low * below_high, above_low * above_high]
    }
}

pub fn band_gain_db(controls: Controls, band: usize, reduction_db: f32) -> Option<f32> {
    let makeup_db = controls.bands.get(band)?.makeup_db;
    if !makeup_db.is_finite() {
        return None;
    }
    let wet_db = makeup_db.min(compressor::MAX_MAKEUP_DB) - reduction_db;
    Some(
        crate::taper::gain_to_db(compressor::blended_gain(wet_db, mix(controls.mix)))
            + trim_db(controls.output_db),
    )
}

fn trim_db(output_db: f32) -> f32 {
    if output_db.is_finite() {
        output_db.clamp(-MAX_OUTPUT_DB, MAX_OUTPUT_DB)
    } else {
        0.0
    }
}

fn finite_or_silent(sample: f32) -> f32 {
    if sample.is_finite() { sample } else { 0.0 }
}

fn mix(mix: f32) -> f32 {
    if mix.is_finite() {
        mix.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

fn crossover_hz(controls: Controls, sample_rate_hz: f32) -> Option<(f32, f32)> {
    let highest = sample_rate_hz * MAX_CROSSOVER_RATIO;
    if highest.is_nan() || highest <= MIN_CROSSOVER_HZ {
        return None;
    }
    let clamp = |hz: f32, low: f32| {
        if hz.is_finite() {
            hz.clamp(low, highest)
        } else {
            low
        }
    };
    let low_hz = clamp(controls.low_hz, MIN_CROSSOVER_HZ);
    Some((low_hz, clamp(controls.high_hz, low_hz)))
}

#[cfg(test)]
#[path = "multiband_tests.rs"]
mod tests;
