mod golden;

use dsp::filter::ladder::{Ladder, Settings, Tap};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LadderCase {
    cutoff_hz: f32,
    resonance: f32,
    drive: f32,
    warm: bool,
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
fn ladder_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "ladder",
        prepare: |case: LadderCase, rate_hz| {
            let settings = Settings {
                cutoff_hz: case.cutoff_hz,
                resonance: case.resonance,
                drive: case.drive,
                warm: case.warm,
                tap: tap(&case.tap),
            };
            let mut channels = [
                Ladder::new(rate_hz as f32).unwrap(),
                Ladder::new(rate_hz as f32).unwrap(),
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
