mod golden;

use dsp::apply_width_balance_gain;
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

const F32_ROUNDING_TOLERANCE: f32 = 2.0 * f32::EPSILON;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GainCase {
    gain_linear: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PanCase {
    balance: f32,
}

#[test]
fn gain_matches_reference_within_float32_rounding() {
    let gain = GoldenBlock {
        name: "gain",
        prepare: |params: GainCase, _| {
            move |frame| apply_width_balance_gain(frame, params.gain_linear, 0.0, 1.0)
        },
    };
    assert_matches_golden(gain, F32_ROUNDING_TOLERANCE);
}

#[test]
fn pan_matches_reference_within_float32_rounding() {
    let pan = GoldenBlock {
        name: "pan",
        prepare: |params: PanCase, _| {
            move |frame| apply_width_balance_gain(frame, 1.0, params.balance, 1.0)
        },
    };
    assert_matches_golden(pan, F32_ROUNDING_TOLERANCE);
}
