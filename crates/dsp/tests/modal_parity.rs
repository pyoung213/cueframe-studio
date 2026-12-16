mod golden;

use dsp::modal::{Model, Settings, Synth};
use dsp::voice::Note;
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsCase {
    model: usize,
    hardness: f32,
    position: f32,
    decay_s: f32,
    damping: f32,
    release_s: f32,
    tube: f32,
    tremolo_rate_hz: f32,
    tremolo_depth: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModalCase {
    settings: SettingsCase,
    notes: Vec<(usize, u8, f32)>,
    sustain: Vec<(usize, bool)>,
    changes: Vec<(usize, SettingsCase)>,
}

fn settings(case: SettingsCase) -> Settings {
    Settings {
        model: Model::from_index(case.model),
        hardness: case.hardness,
        position: case.position,
        decay_s: case.decay_s,
        damping: case.damping,
        release_s: case.release_s,
        tube: case.tube,
        tremolo_rate_hz: case.tremolo_rate_hz,
        tremolo_depth: case.tremolo_depth,
    }
}

#[test]
fn the_modal_synth_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "modal",
        prepare: |case: ModalCase, rate_hz| {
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
                let sample = synth.process();
                [sample, sample]
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
