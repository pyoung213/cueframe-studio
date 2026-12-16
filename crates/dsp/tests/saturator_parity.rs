mod golden;

use dsp::saturator::{Controls, Saturator};
use dsp::shaper::Curve;
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaturatorCase {
    curve_name: String,
    factor: usize,
    drive_db: f32,
    tilt_db: f32,
    mix: f32,
    output_db: f32,
}

fn curve(name: &str) -> Curve {
    match name {
        "tanh" => Curve::Tanh,
        "soft_clip" => Curve::SoftClip,
        "hard_clip" => Curve::HardClip,
        "biased_tanh" => Curve::BiasedTanh { bias: 0.4 },
        other => panic!("unknown curve {other}"),
    }
}

#[test]
fn saturator_chain_matches_the_scipy_reference() {
    let block = GoldenBlock {
        name: "saturator",
        prepare: |case: SaturatorCase, rate_hz| {
            let controls = Controls {
                drive_db: case.drive_db,
                tilt_db: case.tilt_db,
                mix: case.mix,
                output_db: case.output_db,
            };
            let mut channels = [(); 2].map(|()| {
                Saturator::new(curve(&case.curve_name), case.factor, rate_hz as f32).unwrap()
            });
            move |[left, right]: [f32; 2]| {
                [
                    channels[0].process(left, controls),
                    channels[1].process(right, controls),
                ]
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
