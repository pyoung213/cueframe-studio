mod golden;

use dsp::fm::{OPERATORS, OperatorSettings, Patch, Synth};
use dsp::modulation::AdsrTimes;
use dsp::voice::Note;
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct OperatorCase {
    fixed: bool,
    ratio: f32,
    fixed_hz: f32,
    detune_cents: f32,
    level: f32,
    velocity_sensitivity: f32,
    attack_ms: f32,
    decay_ms: f32,
    sustain: f32,
    release_ms: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchCase {
    algorithm: usize,
    feedback: f32,
    operators: [OperatorCase; OPERATORS],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FmCase {
    patch: PatchCase,
    notes: Vec<(usize, u8, f32)>,
    sustain: Vec<(usize, bool)>,
    bends: Vec<(usize, f32)>,
    patches: Vec<(usize, PatchCase)>,
}

fn patch(case: &PatchCase) -> Patch {
    Patch {
        algorithm: case.algorithm,
        feedback: case.feedback,
        operators: case.operators.map(|op| OperatorSettings {
            fixed: op.fixed,
            ratio: op.ratio,
            fixed_hz: op.fixed_hz,
            detune_cents: op.detune_cents,
            level: op.level,
            velocity_sensitivity: op.velocity_sensitivity,
            envelope: AdsrTimes {
                attack_ms: op.attack_ms,
                decay_ms: op.decay_ms,
                sustain: op.sustain,
                release_ms: op.release_ms,
            },
        }),
    }
}

#[test]
fn the_fm_synth_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "fm",
        prepare: |case: FmCase, rate_hz| {
            let mut synth = Synth::<4>::new(rate_hz as f32).unwrap();
            synth.set_patch(&patch(&case.patch));
            let patches: Vec<(usize, Patch)> = case
                .patches
                .iter()
                .map(|(frame, changed)| (*frame, patch(changed)))
                .collect();
            let mut frame = 0;
            move |_: [f32; 2]| {
                for (_, changed) in patches.iter().filter(|change| change.0 == frame) {
                    synth.set_patch(changed);
                }
                for &(_, semitones) in case.bends.iter().filter(|bend| bend.0 == frame) {
                    synth.set_bend(semitones);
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
