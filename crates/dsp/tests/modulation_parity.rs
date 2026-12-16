mod golden;

use dsp::modulation::{AdsrTimes, Envelope, EnvelopeCurve, Lfo, LfoShape, Rate, Retrigger};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
enum ModulationCase {
    Envelope {
        attack_ms: f32,
        decay_ms: f32,
        sustain: f32,
        release_ms: f32,
        curve_constant: f32,
        squared: bool,
        retrigger: String,
        note_off: usize,
        note_on_again: usize,
    },
    Lfo {
        shape: String,
        rate_hz: f32,
        seed: u32,
        phase_offset: f64,
        retrigger_frame: usize,
    },
}

fn shape(name: &str) -> LfoShape {
    match name {
        "sine" => LfoShape::Sine,
        "ramp" => LfoShape::Ramp,
        "quarter_pulse" => LfoShape::QuarterPulse,
        "eighth_pulse" => LfoShape::EighthPulse,
        "tri_saw" => LfoShape::TriSaw,
        "random" => LfoShape::Random,
        "chaos" => LfoShape::Chaos,
        other => panic!("unknown shape {other}"),
    }
}

fn retrigger(name: &str) -> Retrigger {
    match name {
        "from_zero" => Retrigger::FromZero,
        "from_current" => Retrigger::FromCurrent,
        other => panic!("unknown retrigger {other}"),
    }
}

fn source(case: ModulationCase, rate_hz: u32) -> Box<dyn FnMut() -> [f32; 2]> {
    let rate_hz = rate_hz as f32;
    match case {
        ModulationCase::Envelope {
            attack_ms,
            decay_ms,
            sustain,
            release_ms,
            curve_constant,
            squared,
            retrigger: mode,
            note_off,
            note_on_again,
        } => {
            let mut envelope = Envelope::new(EnvelopeCurve::Normalised, retrigger(&mode));
            envelope.set_curve_constant(curve_constant);
            envelope.set_squared(squared);
            let times = AdsrTimes {
                attack_ms,
                decay_ms,
                sustain,
                release_ms,
            };
            let mut frame = 0;
            Box::new(move || {
                envelope.set_times(times, rate_hz);
                if frame == 0 || frame == note_on_again {
                    envelope.note_on();
                }
                if frame == note_off {
                    envelope.note_off();
                }
                frame += 1;
                [envelope.process(), envelope.level()]
            })
        }
        ModulationCase::Lfo {
            shape: name,
            rate_hz: hz,
            seed,
            phase_offset,
            retrigger_frame,
        } => {
            let mut lfos = [
                Lfo::new(shape(&name), seed),
                Lfo::new(shape(&name), seed + 1),
            ];
            for lfo in &mut lfos {
                lfo.set_rate(Rate::Hz(hz), 120.0, rate_hz);
            }
            lfos[1].set_phase_offset(phase_offset);
            let mut frame = 0;
            Box::new(move || {
                if frame == retrigger_frame {
                    lfos[0].retrigger();
                }
                frame += 1;
                [lfos[0].process(), lfos[1].process()]
            })
        }
    }
}

#[test]
fn modulation_sources_match_the_reference_model() {
    let block = GoldenBlock {
        name: "modulation",
        prepare: |case: ModulationCase, rate_hz| {
            let mut next = source(case, rate_hz);
            move |_: [f32; 2]| next()
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
