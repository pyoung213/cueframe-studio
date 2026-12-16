mod golden;

use dsp::epiano::{Settings, Synth};
use dsp::voice::Note;
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsCase {
    hardness: f32,
    decay_s: f32,
    tone_bar: f32,
    offset: f32,
    drive: f32,
    damper_s: f32,
    thump: f32,
    tremolo_rate_hz: f32,
    tremolo_depth: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EpianoCase {
    settings: SettingsCase,
    notes: Vec<(usize, u8, f32)>,
    sustain: Vec<(usize, bool)>,
    changes: Vec<(usize, SettingsCase)>,
}

fn settings(case: SettingsCase) -> Settings {
    Settings {
        hardness: case.hardness,
        decay_s: case.decay_s,
        tone_bar: case.tone_bar,
        offset: case.offset,
        drive: case.drive,
        damper_s: case.damper_s,
        thump: case.thump,
        tremolo_rate_hz: case.tremolo_rate_hz,
        tremolo_depth: case.tremolo_depth,
    }
}

#[test]
fn the_electric_piano_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "epiano",
        prepare: |case: EpianoCase, rate_hz| {
            let mut synth = Synth::<4>::new(rate_hz as f32).unwrap();
            synth.set(settings(case.settings));
            let mut frame = 0;
            move |_: [f32; 2]| {
                for (_, change) in case.changes.iter().filter(|change| change.0 == frame) {
                    synth.set(settings(*change));
                }
                for &(_, down) in case.sustain.iter().filter(|pedal| pedal.0 == frame) {
                    synth.set_sustain(down);
                }
                for &(_, key, velocity) in case.notes.iter().filter(|note| note.0 == frame) {
                    synth.note_on(Note { channel: 0, key }, velocity);
                }
                frame += 1;
                synth.process()
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
