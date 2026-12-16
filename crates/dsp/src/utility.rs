use crate::filter::{Design, Response, StateVariable};
use crate::ramp::LinearRamp;

pub const DC_BLOCK_HZ: f32 = 10.0;
pub const BUTTERWORTH_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;
pub const MIN_MONO_BELOW_HZ: f32 = 20.0;
pub const MAX_MONO_BELOW_HZ: f32 = 500.0;
pub const DEFAULT_MONO_BELOW_HZ: f32 = 120.0;
pub const FADE_MS: f32 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cleanup {
    pub flip_left: bool,
    pub flip_right: bool,
    pub dc_block: bool,
    pub mono_bass: bool,
    pub mono_below_hz: f32,
}

impl Cleanup {
    pub const NEUTRAL: Self = Self {
        flip_left: false,
        flip_right: false,
        dc_block: false,
        mono_bass: false,
        mono_below_hz: DEFAULT_MONO_BELOW_HZ,
    };
}

struct Fades {
    polarity: [LinearRamp; 2],
    dc_block: LinearRamp,
    mono_bass: LinearRamp,
}

impl Fades {
    fn settled(cleanup: Cleanup) -> Self {
        let polarity = |flip: bool| LinearRamp::new(if flip { -1.0 } else { 1.0 });
        let on = |enabled: bool| LinearRamp::new(if enabled { 1.0 } else { 0.0 });
        Self {
            polarity: [polarity(cleanup.flip_left), polarity(cleanup.flip_right)],
            dc_block: on(cleanup.dc_block),
            mono_bass: on(cleanup.mono_bass),
        }
    }
}

pub struct StereoCleanup {
    dc_block: [StateVariable; 2],
    side: [StateVariable; 2],
    mid: StateVariable,
    mono_below_hz: f32,
    sample_rate_hz: f32,
    fade_samples: u32,
    fades: Fades,
    targets: Option<Cleanup>,
}

fn design(response: Response, cutoff_hz: f32, sample_rate_hz: f32) -> Option<Design> {
    Design::new(response, cutoff_hz, BUTTERWORTH_Q, sample_rate_hz)
}

fn blend(dry: f32, wet: f32, mix: f32) -> f32 {
    if mix == 0.0 {
        dry
    } else if mix == 1.0 {
        wet
    } else {
        dry + mix * (wet - dry)
    }
}

impl StereoCleanup {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        let dc = design(Response::HighPass, DC_BLOCK_HZ, sample_rate_hz)?;
        let side = design(Response::HighPass, DEFAULT_MONO_BELOW_HZ, sample_rate_hz)?;
        let mid = design(Response::AllPass, DEFAULT_MONO_BELOW_HZ, sample_rate_hz)?;
        Some(Self {
            dc_block: [StateVariable::new(dc), StateVariable::new(dc)],
            side: [StateVariable::new(side), StateVariable::new(side)],
            mid: StateVariable::new(mid),
            mono_below_hz: DEFAULT_MONO_BELOW_HZ,
            sample_rate_hz,
            fade_samples: (FADE_MS * 0.001 * sample_rate_hz).round() as u32,
            fades: Fades::settled(Cleanup::NEUTRAL),
            targets: None,
        })
    }

    pub fn reset(&mut self) {
        self.dc_block.iter_mut().for_each(StateVariable::reset);
        self.side.iter_mut().for_each(StateVariable::reset);
        self.mid.reset();
        self.targets = None;
    }

    fn update(&mut self, cleanup: Cleanup) {
        let hz = if cleanup.mono_below_hz.is_finite() {
            cleanup
                .mono_below_hz
                .clamp(MIN_MONO_BELOW_HZ, MAX_MONO_BELOW_HZ)
        } else {
            DEFAULT_MONO_BELOW_HZ
        };
        if hz != self.mono_below_hz
            && let (Some(side), Some(mid)) = (
                design(Response::HighPass, hz, self.sample_rate_hz),
                design(Response::AllPass, hz, self.sample_rate_hz),
            )
        {
            self.mono_below_hz = hz;
            self.side
                .iter_mut()
                .for_each(|stage| stage.set_design(side));
            self.mid.set_design(mid);
        }
        match self.targets {
            None => self.fades = Fades::settled(cleanup),
            Some(previous) if previous == cleanup => return,
            Some(_) => {
                let samples = self.fade_samples;
                let polarity = |flip: bool| if flip { -1.0 } else { 1.0 };
                let on = |enabled: bool| if enabled { 1.0 } else { 0.0 };
                let [left, right] = &mut self.fades.polarity;
                left.set_target(polarity(cleanup.flip_left), samples);
                right.set_target(polarity(cleanup.flip_right), samples);
                self.fades
                    .dc_block
                    .set_target(on(cleanup.dc_block), samples);
                self.fades
                    .mono_bass
                    .set_target(on(cleanup.mono_bass), samples);
            }
        }
        self.targets = Some(cleanup);
    }

    pub fn process(&mut self, [left, right]: [f32; 2], cleanup: Cleanup) -> [f32; 2] {
        self.update(cleanup);
        let [left_polarity, right_polarity] = &mut self.fades.polarity;
        let left = left * left_polarity.next_value();
        let right = right * right_polarity.next_value();
        let dc_mix = self.fades.dc_block.next_value();
        let left = blend(left, self.dc_block[0].process(left), dc_mix);
        let right = blend(right, self.dc_block[1].process(right), dc_mix);
        let mid = left * 0.5 + right * 0.5;
        let side = left * 0.5 - right * 0.5;
        let [first, second] = &mut self.side;
        let side = second.process(first.process(side));
        let mid = self.mid.process(mid);
        let mono_mix = self.fades.mono_bass.next_value();
        [
            blend(left, mid + side, mono_mix),
            blend(right, mid - side, mono_mix),
        ]
    }
}

#[cfg(test)]
#[path = "utility_tests.rs"]
mod tests;
