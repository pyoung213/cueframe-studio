mod golden;

use dsp::modulator::{Controls, Mode, Modulator};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModulatorCase {
    mode: String,
    rate_hz: f32,
    depth: f32,
    feedback: f32,
    spread: f32,
    mix: f32,
}

#[test]
fn modulator_matches_the_scipy_reference() {
    let block = GoldenBlock {
        name: "modulator",
        prepare: |case: ModulatorCase, rate_hz| {
            let controls = Controls {
                mode: match case.mode.as_str() {
                    "chorus" => Mode::Chorus,
                    "flanger" => Mode::Flanger,
                    "phaser" => Mode::Phaser,
                    other => panic!("unknown mode {other}"),
                },
                rate_hz: case.rate_hz,
                depth: case.depth,
                feedback: case.feedback,
                spread: case.spread,
                mix: case.mix,
            };
            let mut modulator = Modulator::new(controls, rate_hz as f32).unwrap();
            move |frame: [f32; 2]| modulator.process(frame, controls)
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
