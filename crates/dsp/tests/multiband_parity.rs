mod golden;

use dsp::multiband::{Band, Controls, Multiband};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BandCase {
    threshold_db: f32,
    ratio: f32,
    attack_ms: f32,
    release_ms: f32,
    makeup_db: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MultibandCase {
    low_hz: f32,
    high_hz: f32,
    bands: [BandCase; 3],
    mix: f32,
    output_db: f32,
}

#[test]
fn multiband_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "multiband",
        prepare: |case: MultibandCase, rate_hz| {
            let controls = Controls {
                low_hz: case.low_hz,
                high_hz: case.high_hz,
                bands: case.bands.map(|band| Band {
                    threshold_db: band.threshold_db,
                    ratio: band.ratio,
                    attack_ms: band.attack_ms,
                    release_ms: band.release_ms,
                    makeup_db: band.makeup_db,
                }),
                mix: case.mix,
                output_db: case.output_db,
            };
            let mut multiband = Multiband::new(controls, rate_hz as f32).unwrap();
            move |frame: [f32; 2]| multiband.process(frame, controls)
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
