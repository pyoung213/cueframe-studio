mod golden;

use dsp::oscillator::{MinBlep, MinPhaseOscillator, MinPhaseShape};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;
use std::sync::{Arc, LazyLock};

static TABLE: LazyLock<Arc<MinBlep>> = LazyLock::new(|| Arc::new(MinBlep::new()));

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MinPhaseCase {
    shape: String,
    frequency_hz: f32,
    second_hz: f32,
    second_shape: String,
    retrigger_phase: f64,
    reset_phase: f64,
}

fn shape(name: &str) -> MinPhaseShape {
    match name {
        "sine" => MinPhaseShape::Sine,
        "saw" => MinPhaseShape::Saw,
        "pulse" => MinPhaseShape::Pulse,
        "quarter_pulse" => MinPhaseShape::QuarterPulse,
        "eighth_pulse" => MinPhaseShape::EighthPulse,
        "falling_ramp" => MinPhaseShape::FallingRamp,
        "triangle" => MinPhaseShape::Triangle,
        other => panic!("unknown shape {other}"),
    }
}

#[test]
fn min_phase_oscillators_match_the_reference_model() {
    const FRAMES: usize = 4096;
    let block = GoldenBlock {
        name: "min_phase",
        prepare: |case: MinPhaseCase, rate_hz| {
            let rate_hz = rate_hz as f32;
            let mut plain = MinPhaseOscillator::new(Arc::clone(&TABLE), shape(&case.shape));
            plain.set_frequency(case.frequency_hz, rate_hz);
            let mut varied = MinPhaseOscillator::new(Arc::clone(&TABLE), shape(&case.shape));
            varied.set_invert(true);
            varied.set_frequency(case.frequency_hz, rate_hz);
            let mut frame = 0;
            move |_: [f32; 2]| {
                if frame == FRAMES * 3 / 8 {
                    varied.set_frequency(case.second_hz, rate_hz);
                }
                if frame == FRAMES / 2 {
                    varied.set_shape(shape(&case.second_shape));
                }
                if frame == FRAMES * 5 / 8 {
                    plain.reset(case.reset_phase);
                }
                if frame == FRAMES * 3 / 4 {
                    varied.retrigger(case.retrigger_phase);
                }
                frame += 1;
                [plain.process(), varied.process()]
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
