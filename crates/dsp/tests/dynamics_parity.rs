mod golden;

use dsp::dynamics::{GainComputer, PeakDetector, RmsDetector, TruePeak};
use dsp::taper::{db_to_gain, gain_to_db};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DynamicsCase {
    processor: String,
    attack_ms: Option<f32>,
    release_ms: Option<f32>,
    window_ms: Option<f32>,
    threshold_db: Option<f32>,
    ratio: Option<f32>,
    knee_db: Option<f32>,
}

enum Channel {
    Peak(PeakDetector),
    Rms(RmsDetector),
    Gain(GainComputer),
    TruePeak(TruePeak),
}

impl Channel {
    fn new(case: &DynamicsCase, rate_hz: f32) -> Self {
        match case.processor.as_str() {
            "peak" => Self::Peak(
                PeakDetector::new(case.attack_ms.unwrap(), case.release_ms.unwrap(), rate_hz)
                    .unwrap(),
            ),
            "rms" => Self::Rms(RmsDetector::new(case.window_ms.unwrap(), rate_hz).unwrap()),
            "gain_computer" => Self::Gain(
                GainComputer::new(
                    case.threshold_db.unwrap(),
                    case.ratio.unwrap(),
                    case.knee_db.unwrap(),
                )
                .unwrap(),
            ),
            "true_peak" => Self::TruePeak(TruePeak::new()),
            other => panic!("unknown processor {other}"),
        }
    }

    fn process(&mut self, x: f32) -> f32 {
        match self {
            Self::Peak(detector) => detector.process(x),
            Self::Rms(detector) => detector.process(x),
            Self::Gain(computer) => db_to_gain(computer.gain_db(gain_to_db(x.abs()))),
            Self::TruePeak(meter) => meter.process(x),
        }
    }
}

#[test]
fn detectors_gain_computer_and_true_peak_match_the_scipy_references() {
    let block = GoldenBlock {
        name: "dynamics",
        prepare: |case: DynamicsCase, rate_hz| {
            let mut channels = [(); 2].map(|()| Channel::new(&case, rate_hz as f32));
            move |[left, right]: [f32; 2]| [channels[0].process(left), channels[1].process(right)]
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
