mod golden;

use dsp::shaper::{AntialiasedShaper, Curve};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShaperCase {
    curve_name: String,
    drive: f32,
    bias: f64,
}

fn curve(case: &ShaperCase) -> Curve {
    match case.curve_name.as_str() {
        "tanh" => Curve::Tanh,
        "soft_clip" => Curve::SoftClip,
        "hard_clip" => Curve::HardClip,
        "biased_tanh" => Curve::BiasedTanh { bias: case.bias },
        other => panic!("unknown curve {other}"),
    }
}

#[test]
fn antialiased_shapers_match_numerically_integrated_references() {
    let block = GoldenBlock {
        name: "shaper",
        prepare: |case: ShaperCase, _| {
            let mut channels = [curve(&case), curve(&case)].map(AntialiasedShaper::new);
            move |[left, right]: [f32; 2]| {
                [
                    channels[0].process(left * case.drive),
                    channels[1].process(right * case.drive),
                ]
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
