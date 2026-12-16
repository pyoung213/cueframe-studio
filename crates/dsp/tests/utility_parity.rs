mod golden;

use dsp::apply_width_balance_gain;
use dsp::utility::{Cleanup, StereoCleanup};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UtilityCase {
    gain_linear: f32,
    balance: f32,
    width: f32,
    flip_left: bool,
    flip_right: bool,
    dc_block: bool,
    mono_bass: bool,
    mono_below_hz: f32,
}

#[test]
fn utility_chain_matches_the_scipy_reference() {
    let block = GoldenBlock {
        name: "utility",
        prepare: |case: UtilityCase, rate_hz| {
            let cleanup = Cleanup {
                flip_left: case.flip_left,
                flip_right: case.flip_right,
                dc_block: case.dc_block,
                mono_bass: case.mono_bass,
                mono_below_hz: case.mono_below_hz,
            };
            let mut processor = StereoCleanup::new(rate_hz as f32).unwrap();
            move |frame: [f32; 2]| {
                apply_width_balance_gain(
                    processor.process(frame, cleanup),
                    case.gain_linear,
                    case.balance,
                    case.width,
                )
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
