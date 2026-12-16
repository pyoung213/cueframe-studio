mod golden;

use dsp::oscillator::Shape;
use dsp::oscillator::unison::{Settings, Unison};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnisonCase {
    shape: String,
    width: f64,
    voices: usize,
    detune: f32,
    spread: f32,
    frequency_hz: f32,
    change_at: usize,
    change_voices: usize,
    change_spread: f32,
}

fn shape(name: &str, width: f64) -> Shape {
    match name {
        "sine" => Shape::Sine,
        "saw" => Shape::Saw,
        "pulse" => Shape::Pulse { width },
        "triangle" => Shape::Triangle,
        other => panic!("unknown shape {other}"),
    }
}

#[test]
fn unison_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "unison",
        prepare: |case: UnisonCase, rate_hz| {
            let mut unison = Unison::new(shape(&case.shape, case.width));
            unison.set_settings(Settings {
                voices: case.voices,
                detune: case.detune,
                spread: case.spread,
            });
            unison.set_frequency(case.frequency_hz, rate_hz as f32);
            let mut frame = 0;
            move |_: [f32; 2]| {
                if case.change_at > 0 && frame == case.change_at {
                    unison.set_settings(Settings {
                        voices: case.change_voices,
                        detune: case.detune,
                        spread: case.change_spread,
                    });
                }
                frame += 1;
                unison.process()
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
