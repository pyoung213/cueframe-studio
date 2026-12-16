mod golden;

use dsp::strings::{Body, BodySettings, PluckedString, Settings};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsCase {
    decay_s: f32,
    release_s: f32,
    damping: f32,
    dispersion: f32,
    pick_position: f32,
    pick_direction: f32,
    noise: f32,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct BodyCase {
    mix: f32,
    size: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StringsCase {
    seed: u32,
    settings: SettingsCase,
    body: BodyCase,
    plucks: Vec<(usize, f32, f32)>,
    releases: Vec<usize>,
    changes: Vec<(usize, SettingsCase)>,
    body_changes: Vec<(usize, BodyCase)>,
}

fn settings(case: SettingsCase) -> Settings {
    Settings {
        decay_s: case.decay_s,
        release_s: case.release_s,
        damping: case.damping,
        dispersion: case.dispersion,
        pick_position: case.pick_position,
        pick_direction: case.pick_direction,
        noise: case.noise,
    }
}

fn body(case: BodyCase) -> BodySettings {
    BodySettings {
        mix: case.mix,
        size: case.size,
    }
}

#[test]
fn the_plucked_string_and_body_match_the_reference_model() {
    let block = GoldenBlock {
        name: "strings",
        prepare: |case: StringsCase, rate_hz| {
            let mut string = PluckedString::new(rate_hz as f32, case.seed).unwrap();
            string.set(settings(case.settings));
            let mut resonator = Body::new(rate_hz as f32).unwrap();
            resonator.set(body(case.body));
            let mut frame = 0;
            move |_: [f32; 2]| {
                for (_, change) in case.changes.iter().filter(|change| change.0 == frame) {
                    string.set(settings(*change));
                }
                for (_, change) in case.body_changes.iter().filter(|change| change.0 == frame) {
                    resonator.set(body(*change));
                }
                for &(_, frequency_hz, velocity) in
                    case.plucks.iter().filter(|pluck| pluck.0 == frame)
                {
                    string.pluck(frequency_hz, velocity);
                }
                if case.releases.contains(&frame) {
                    string.release();
                }
                frame += 1;
                let dry = string.process();
                [dry, resonator.process(dry)]
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
