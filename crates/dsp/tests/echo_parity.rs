mod golden;

use dsp::echo::{Controls, Echo};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EchoCase {
    time_ms: f32,
    feedback: f32,
    low_cut_hz: f32,
    high_cut_hz: f32,
    drive_db: f32,
    ping_pong: bool,
    duck_db: f32,
    mix: f32,
}

#[test]
fn echo_matches_the_scipy_reference() {
    let block = GoldenBlock {
        name: "echo",
        prepare: |case: EchoCase, rate_hz| {
            let controls = Controls {
                time_ms: case.time_ms,
                feedback: case.feedback,
                low_cut_hz: case.low_cut_hz,
                high_cut_hz: case.high_cut_hz,
                drive_db: case.drive_db,
                ping_pong: case.ping_pong,
                duck_db: case.duck_db,
                mix: case.mix,
            };
            let mut echo = Echo::new(controls, rate_hz as f32).unwrap();
            move |frame: [f32; 2]| echo.process(frame, controls)
        },
    };
    assert_matches_golden(block, 1e-6);
}
