mod golden;

use dsp::compressor::{Compressor, Controls, Detection};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompressorCase {
    threshold_db: f32,
    ratio: f32,
    knee_db: f32,
    attack_ms: f32,
    release_ms: f32,
    detection: String,
    sidechain_hpf_hz: Option<f32>,
    auto_makeup: bool,
    makeup_db: f32,
    mix: f32,
}

#[test]
fn compressor_matches_the_scipy_reference() {
    let block = GoldenBlock {
        name: "compressor",
        prepare: |case: CompressorCase, rate_hz| {
            let controls = Controls {
                threshold_db: case.threshold_db,
                ratio: case.ratio,
                knee_db: case.knee_db,
                attack_ms: case.attack_ms,
                release_ms: case.release_ms,
                detection: match case.detection.as_str() {
                    "peak" => Detection::Peak,
                    "rms" => Detection::Rms,
                    other => panic!("unknown detection {other}"),
                },
                sidechain_hpf_hz: case.sidechain_hpf_hz,
                auto_makeup: case.auto_makeup,
                makeup_db: case.makeup_db,
                mix: case.mix,
            };
            let mut compressor = Compressor::new(controls, rate_hz as f32).unwrap();
            move |frame: [f32; 2]| compressor.process(frame, controls)
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
