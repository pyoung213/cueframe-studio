mod golden;

use dsp::limiter::{Controls, Limiter};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LimiterCase {
    input_db: f32,
    ceiling_db: f32,
    release_ms: f32,
}

#[test]
fn limiter_matches_the_scipy_reference() {
    let block = GoldenBlock {
        name: "limiter",
        prepare: |case: LimiterCase, rate_hz| {
            let controls = Controls {
                input_db: case.input_db,
                ceiling_db: case.ceiling_db,
                release_ms: case.release_ms,
            };
            let mut limiter = Limiter::new(controls, rate_hz as f32).unwrap();
            move |frame: [f32; 2]| limiter.process(frame, controls)
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
