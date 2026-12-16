mod golden;

use dsp::reverb::{Controls, Reverb};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReverbCase {
    predelay_ms: f32,
    size: f32,
    decay_s: f32,
    damping_hz: f32,
    modulation: f32,
    mix: f32,
}

#[test]
fn reverb_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "reverb",
        prepare: |case: ReverbCase, rate_hz| {
            let controls = Controls {
                predelay_ms: case.predelay_ms,
                size: case.size,
                decay_s: case.decay_s,
                damping_hz: case.damping_hz,
                modulation: case.modulation,
                freeze: false,
                mix: case.mix,
            };
            let mut reverb = Reverb::new(controls, rate_hz as f32).unwrap();
            move |frame: [f32; 2]| reverb.process(frame, controls)
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
