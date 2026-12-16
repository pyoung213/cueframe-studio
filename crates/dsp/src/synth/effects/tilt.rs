use super::finite_or;
use crate::filter::{Design, Response, StateVariable};
use crate::subnormal::flush_state;
use crate::taper::db_to_gain;

pub const TILT_MIDPOINT_RATIO: f32 = 2.4;
pub const TILT_ONE_POLE_TRIM: f32 = 0.4;
pub const TILT_MAX_DB: f32 = 24.0;
pub const TILT_Q: f32 = std::f32::consts::FRAC_1_SQRT_2;
const LOWEST_HZ: f32 = 10.0;
const HIGHEST_RATIO: f32 = 0.45;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TiltSlope {
    OnePole,
    TwoPole,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TiltControls {
    pub on: bool,
    pub slope: TiltSlope,
    pub bass_db: f32,
    pub bass_hz: f32,
    pub treble_db: f32,
    pub treble_hz: f32,
}

impl TiltControls {
    pub const OFF: Self = Self {
        on: false,
        slope: TiltSlope::OnePole,
        bass_db: 0.0,
        bass_hz: 110.0,
        treble_db: 0.0,
        treble_hz: 3520.0,
    };

    pub fn midpoints_hz(&self, sample_rate_hz: f32) -> (f32, f32) {
        let clamp = |hz: f32| hz.clamp(LOWEST_HZ, HIGHEST_RATIO * sample_rate_hz);
        (
            clamp(TILT_MIDPOINT_RATIO * finite_or(self.bass_hz, 110.0)),
            clamp(finite_or(self.treble_hz, 3520.0) / TILT_MIDPOINT_RATIO),
        )
    }

    fn gains_db(&self) -> (f32, f32) {
        let clamp = |db: f32| finite_or(db, 0.0).clamp(-TILT_MAX_DB, TILT_MAX_DB);
        (clamp(self.bass_db), clamp(self.treble_db))
    }
}

#[derive(Clone, Copy, Default)]
struct Section {
    b0: f64,
    b1: f64,
    a1: f64,
}

impl Section {
    fn shelf(midpoint_hz: f32, gain_db: f32, high: bool, sample_rate_hz: f32) -> Self {
        let root = 10f64.powf(f64::from(gain_db) / 40.0);
        let (zero, pole) = if high {
            (1.0 / root, root)
        } else {
            (root, 1.0 / root)
        };
        let warped =
            (std::f64::consts::PI * f64::from(midpoint_hz) / f64::from(sample_rate_hz)).tan();
        let (z, p) = (warped * zero, warped * pole);
        let level = if high { root * root } else { 1.0 };
        Self {
            b0: level * (1.0 + z) / (1.0 + p),
            b1: level * (z - 1.0) / (1.0 + p),
            a1: (p - 1.0) / (1.0 + p),
        }
    }
}

pub(super) struct Tilt {
    sections: [Section; 2],
    states: [[(f64, f64); 2]; 2],
    shelves: [[StateVariable; 2]; 2],
    trim: f32,
    applied: Option<(TiltSlope, [f32; 4])>,
    sample_rate_hz: f32,
}

impl Tilt {
    pub(super) fn new(sample_rate_hz: f32) -> Option<Self> {
        let flat = Design::new(
            Response::LowShelf { gain_db: 0.0 },
            1000.0,
            TILT_Q,
            sample_rate_hz,
        )?;
        let pair = || [StateVariable::new(flat), StateVariable::new(flat)];
        Some(Self {
            sections: [Section::default(); 2],
            states: [[(0.0, 0.0); 2]; 2],
            shelves: [pair(), pair()],
            trim: 1.0,
            applied: None,
            sample_rate_hz,
        })
    }

    pub(super) fn reset(&mut self) {
        self.states = [[(0.0, 0.0); 2]; 2];
        self.shelves
            .iter_mut()
            .flatten()
            .for_each(StateVariable::reset);
    }

    fn apply(&mut self, controls: &TiltControls) {
        let rate = self.sample_rate_hz;
        let (bass_hz, treble_hz) = controls.midpoints_hz(rate);
        let (bass_db, treble_db) = controls.gains_db();
        let key = (controls.slope, [bass_hz, treble_hz, bass_db, treble_db]);
        if self.applied == Some(key) {
            return;
        }
        if self
            .applied
            .is_some_and(|(slope, ..)| slope != controls.slope)
        {
            self.reset();
        }
        self.applied = Some(key);
        match controls.slope {
            TiltSlope::OnePole => {
                self.sections = [
                    Section::shelf(bass_hz, bass_db, false, rate),
                    Section::shelf(treble_hz, treble_db, true, rate),
                ];
                self.trim = db_to_gain(-TILT_ONE_POLE_TRIM * (bass_db + treble_db));
            }
            TiltSlope::TwoPole => {
                let designs = [
                    Design::new(
                        Response::LowShelf {
                            gain_db: 2.0 * bass_db,
                        },
                        bass_hz,
                        TILT_Q,
                        rate,
                    ),
                    Design::new(
                        Response::HighShelf {
                            gain_db: 2.0 * treble_db,
                        },
                        treble_hz,
                        TILT_Q,
                        rate,
                    ),
                ];
                for channel in &mut self.shelves {
                    for (shelf, design) in channel.iter_mut().zip(designs) {
                        if let Some(design) = design {
                            shelf.set_design(design);
                        }
                    }
                }
                self.trim = db_to_gain(-(bass_db + treble_db));
            }
        }
    }

    pub(super) fn process(&mut self, frame: [f32; 2], controls: &TiltControls) -> [f32; 2] {
        self.apply(controls);
        match controls.slope {
            TiltSlope::OnePole => {
                let trim = f64::from(self.trim);
                let sections = self.sections;
                [0, 1].map(|c| {
                    let mut signal = f64::from(frame[c]);
                    for (section, (x1, y1)) in sections.iter().zip(&mut self.states[c]) {
                        let y = section.b0 * signal + section.b1 * *x1 - section.a1 * *y1;
                        *x1 = signal;
                        *y1 = flush_state(y);
                        signal = y;
                    }
                    (trim * signal) as f32
                })
            }
            TiltSlope::TwoPole => [0, 1].map(|c| {
                let [low, high] = &mut self.shelves[c];
                high.process(low.process(frame[c])) * self.trim
            }),
        }
    }
}
