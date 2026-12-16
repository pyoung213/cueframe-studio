mod golden;

use dsp::filter::{Biquad, Design, Response, StateVariable};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    LowPass,
    HighPass,
    BandPass,
    Notch,
    AllPass,
    LowShelf,
    HighShelf,
    Peak,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    mode: Mode,
    cutoff_hz: f32,
    q: f32,
    gain_db: f32,
}

impl Case {
    fn design(self, rate_hz: u32) -> Design {
        let gain_db = self.gain_db;
        let mode = match self.mode {
            Mode::LowPass => Response::LowPass,
            Mode::HighPass => Response::HighPass,
            Mode::BandPass => Response::BandPass,
            Mode::Notch => Response::Notch,
            Mode::AllPass => Response::AllPass,
            Mode::LowShelf => Response::LowShelf { gain_db },
            Mode::HighShelf => Response::HighShelf { gain_db },
            Mode::Peak => Response::Peak { gain_db },
        };
        Design::new(mode, self.cutoff_hz, self.q, rate_hz as f32).unwrap()
    }
}

#[test]
fn rbj_matches_the_bilinear_transform_of_each_analog_prototype() {
    assert_matches_golden(
        GoldenBlock {
            name: "filters",
            prepare: |case: Case, rate| {
                let design = case.design(rate);
                let mut channels = std::array::from_fn::<_, 2, _>(|_| Biquad::new(design).unwrap());
                move |[left, right]: [f32; 2]| {
                    [channels[0].process(left), channels[1].process(right)]
                }
            },
        },
        1e-6,
    );
}

#[test]
fn tpt_matches_the_bilinear_transform_of_each_analog_prototype() {
    assert_matches_golden(
        GoldenBlock {
            name: "filters",
            prepare: |case: Case, rate| {
                let design = case.design(rate);
                let mut channels = std::array::from_fn::<_, 2, _>(|_| StateVariable::new(design));
                move |[left, right]: [f32; 2]| {
                    [channels[0].process(left), channels[1].process(right)]
                }
            },
        },
        1e-6,
    );
}
