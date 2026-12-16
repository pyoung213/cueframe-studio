mod golden;

use dsp::transient::{Controls, TransientShaper};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TransientCase {
    attack: f32,
    sustain: f32,
    output_db: f32,
    mix: f32,
}

#[test]
fn transient_shaper_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "transient",
        prepare: |case: TransientCase, rate_hz| {
            let controls = Controls {
                attack: case.attack,
                sustain: case.sustain,
                output_db: case.output_db,
                mix: case.mix,
            };
            let mut shaper = TransientShaper::new(rate_hz as f32).unwrap();
            move |frame: [f32; 2]| shaper.process(frame, controls)
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
