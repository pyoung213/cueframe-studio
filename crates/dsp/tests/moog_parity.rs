mod golden;

use dsp::filter::moog::{Moog, Settings, Tap};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoogCase {
    factor: usize,
    cutoff_hz: f32,
    resonance: f32,
    drive: f32,
    compensation: f32,
    tap: String,
}

fn tap(name: &str) -> Tap {
    match name {
        "low_pass_12" => Tap::LowPass12,
        "low_pass_24" => Tap::LowPass24,
        "band_pass_12" => Tap::BandPass12,
        "band_pass_24" => Tap::BandPass24,
        "high_pass_12" => Tap::HighPass12,
        "high_pass_24" => Tap::HighPass24,
        other => panic!("unknown tap {other}"),
    }
}

#[test]
fn moog_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "moog",
        prepare: |case: MoogCase, rate_hz| {
            let settings = Settings {
                cutoff_hz: case.cutoff_hz,
                resonance: case.resonance,
                drive: case.drive,
                compensation: case.compensation,
                tap: tap(&case.tap),
            };
            let mut channels = [
                Moog::new(rate_hz as f32, case.factor).unwrap(),
                Moog::new(rate_hz as f32, case.factor).unwrap(),
            ];
            move |frame: [f32; 2]| {
                [
                    channels[0].process(frame[0], settings),
                    channels[1].process(frame[1], settings),
                ]
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
