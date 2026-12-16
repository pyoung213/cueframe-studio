use crate::filter::{Design, Response, StateVariable};
use crate::ramp::LinearRamp;

pub const BANDS: usize = 8;
pub const MAX_STAGES: usize = 4;
pub const FADE_MS: f32 = 5.0;
pub const MIN_FREQUENCY_HZ: f32 = 10.0;
pub const MAX_FREQUENCY_RATIO: f32 = 0.49;
pub const MIN_Q: f32 = 0.025;
pub const MAX_Q: f32 = 40.0;
pub const MAX_GAIN_DB: f32 = 30.0;
pub const BUTTERWORTH_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    LowCut,
    LowShelf,
    Bell,
    Notch,
    HighShelf,
    HighCut,
}

pub const SHAPES: [Shape; 6] = [
    Shape::LowCut,
    Shape::LowShelf,
    Shape::Bell,
    Shape::Notch,
    Shape::HighShelf,
    Shape::HighCut,
];

impl Shape {
    pub fn is_cut(self) -> bool {
        matches!(self, Self::LowCut | Self::HighCut)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub enabled: bool,
    pub shape: Shape,
    pub frequency_hz: f32,
    pub gain_db: f32,
    pub q: f32,
    pub stages: usize,
}

impl Band {
    pub const OFF: Self = Self {
        enabled: false,
        shape: Shape::Bell,
        frequency_hz: 1000.0,
        gain_db: 0.0,
        q: BUTTERWORTH_Q,
        stages: 1,
    };

    fn stage_count(&self) -> usize {
        if self.shape.is_cut() {
            self.stages.clamp(1, MAX_STAGES)
        } else {
            1
        }
    }

    fn same_structure(&self, other: &Self) -> bool {
        self.enabled == other.enabled
            && self.shape == other.shape
            && self.stage_count() == other.stage_count()
    }

    pub fn stage_q(&self, stage: usize) -> f32 {
        let q = f64::from(self.q.clamp(MIN_Q, MAX_Q));
        if !self.shape.is_cut() {
            return q as f32;
        }
        let count = self.stage_count();
        let angle = (2 * stage + 1) as f64 * std::f64::consts::PI / (4 * count) as f64;
        let butterworth = 1.0 / (2.0 * angle.cos());
        if stage + 1 == count {
            (butterworth * (q / std::f64::consts::FRAC_1_SQRT_2)) as f32
        } else {
            butterworth as f32
        }
    }

    pub fn design(&self, stage: usize, sample_rate_hz: f32) -> Option<Design> {
        let gain_db = self.gain_db.clamp(-MAX_GAIN_DB, MAX_GAIN_DB);
        let response = match self.shape {
            Shape::LowCut => Response::HighPass,
            Shape::LowShelf => Response::LowShelf { gain_db },
            Shape::Bell => Response::Peak { gain_db },
            Shape::Notch => Response::Notch,
            Shape::HighShelf => Response::HighShelf { gain_db },
            Shape::HighCut => Response::LowPass,
        };
        let frequency_hz = self.effective_frequency_hz(sample_rate_hz)?;
        Design::new(response, frequency_hz, self.stage_q(stage), sample_rate_hz)
    }

    pub fn effective_frequency_hz(&self, sample_rate_hz: f32) -> Option<f32> {
        let highest_hz = highest_frequency_hz(sample_rate_hz)?;
        Some(self.frequency_hz.clamp(MIN_FREQUENCY_HZ, highest_hz))
    }

    pub fn magnitude_at(&self, frequency_hz: f32, sample_rate_hz: f32) -> f64 {
        if !self.enabled {
            return 1.0;
        }
        (0..self.stage_count())
            .filter_map(|stage| self.design(stage, sample_rate_hz))
            .map(|design| design.magnitude_at(frequency_hz, sample_rate_hz))
            .product()
    }
}

pub struct Curve {
    designs: Vec<Design>,
    sample_rate_hz: f32,
}

impl Curve {
    pub fn new(bands: &[Band; BANDS], sample_rate_hz: f32) -> Self {
        let designs = bands
            .iter()
            .filter(|band| band.enabled)
            .flat_map(|band| {
                (0..band.stage_count()).filter_map(move |stage| band.design(stage, sample_rate_hz))
            })
            .collect();
        Self {
            designs,
            sample_rate_hz,
        }
    }

    pub fn db_at(&self, frequency_hz: f32) -> f32 {
        let magnitude: f64 = self
            .designs
            .iter()
            .map(|design| design.magnitude_at(frequency_hz, self.sample_rate_hz))
            .product();
        (20.0 * magnitude.max(1e-12).log10()) as f32
    }
}

pub fn highest_frequency_hz(sample_rate_hz: f32) -> Option<f32> {
    let highest_hz = sample_rate_hz * MAX_FREQUENCY_RATIO;
    (highest_hz > MIN_FREQUENCY_HZ && highest_hz.is_finite()).then_some(highest_hz)
}

pub fn response_db(bands: &[Band; BANDS], frequency_hz: f32, sample_rate_hz: f32) -> f32 {
    let magnitude: f64 = bands
        .iter()
        .map(|band| band.magnitude_at(frequency_hz, sample_rate_hz))
        .product();
    (20.0 * magnitude.max(1e-12).log10()) as f32
}

struct BandFilter {
    applied: Band,
    pending: Option<Band>,
    stages: [[StateVariable; 2]; MAX_STAGES],
    mix: LinearRamp,
    mix_target: f32,
    sample_rate_hz: f32,
}

impl BandFilter {
    fn new(band: Band, sample_rate_hz: f32) -> Option<Self> {
        let neutral = StateVariable::new(Band::OFF.design(0, sample_rate_hz)?);
        let level = if band.enabled { 1.0 } else { 0.0 };
        let mut filter = Self {
            applied: band,
            pending: None,
            stages: std::array::from_fn(|_| [neutral.clone(), neutral.clone()]),
            mix: LinearRamp::new(level),
            mix_target: level,
            sample_rate_hz,
        };
        filter.retune();
        Some(filter)
    }

    fn retune(&mut self) {
        for (stage, channels) in self.stages[..self.applied.stage_count()]
            .iter_mut()
            .enumerate()
        {
            if let Some(design) = self.applied.design(stage, self.sample_rate_hz) {
                channels.iter_mut().for_each(|svf| svf.set_design(design));
            }
        }
    }

    fn reset(&mut self) {
        self.stages
            .iter_mut()
            .flatten()
            .for_each(StateVariable::reset);
    }

    fn fade_to(&mut self, level: f32, fade_samples: u32) {
        if self.mix_target != level {
            self.mix_target = level;
            self.mix.set_target(level, fade_samples);
        }
    }

    fn update(&mut self, band: &Band, fade_samples: u32) {
        if band.same_structure(&self.applied) {
            self.pending = None;
            if *band != self.applied {
                self.applied = *band;
                if band.enabled {
                    self.retune();
                }
            }
            if band.enabled {
                self.fade_to(1.0, fade_samples);
            }
        } else {
            self.pending = Some(*band);
            self.fade_to(0.0, fade_samples);
        }
        if self.mix.is_settled()
            && self.mix_target == 0.0
            && let Some(next) = self.pending.take()
        {
            self.applied = next;
            self.reset();
            self.retune();
            if next.enabled {
                self.fade_to(1.0, fade_samples);
            }
        }
    }

    fn process(&mut self, input: [f32; 2]) -> [f32; 2] {
        let silent = self.mix.is_settled() && self.mix_target == 0.0;
        let mix = self.mix.next_value();
        if silent {
            return input;
        }
        let mut output = input;
        for channels in &mut self.stages[..self.applied.stage_count()] {
            for (sample, svf) in output.iter_mut().zip(channels.iter_mut()) {
                *sample = svf.process(*sample);
            }
        }
        if mix == 1.0 {
            output
        } else {
            [0, 1].map(|c| input[c] + mix * (output[c] - input[c]))
        }
    }
}

pub struct Equalizer {
    bands: [BandFilter; BANDS],
    fade_samples: u32,
}

impl Equalizer {
    pub fn new(bands: &[Band; BANDS], sample_rate_hz: f32) -> Option<Self> {
        let filters = bands.map(|band| BandFilter::new(band, sample_rate_hz));
        if filters.iter().any(Option::is_none) {
            return None;
        }
        Some(Self {
            bands: filters.map(Option::unwrap),
            fade_samples: (FADE_MS * 0.001 * sample_rate_hz).round() as u32,
        })
    }

    pub fn reset(&mut self) {
        for band in &mut self.bands {
            band.reset();
            band.mix.finish();
        }
    }

    pub fn process(
        &mut self,
        frame: [f32; 2],
        bands: &[Band; BANDS],
        output_gain: f32,
    ) -> [f32; 2] {
        let mut signal = frame;
        for (filter, band) in self.bands.iter_mut().zip(bands) {
            filter.update(band, self.fade_samples);
            signal = filter.process(signal);
        }
        signal.map(|sample| sample * output_gain)
    }
}

#[cfg(test)]
#[path = "equalizer_tests.rs"]
mod tests;
