mod golden;

use dsp::modulation::{AdsrTimes, LfoShape};
use dsp::oscillator::Wavetable;
use dsp::voice::Note;
use dsp::wavetable::{
    DESTINATIONS, Destination, FACTORY_TABLES, FilterMode, FilterSettings, Harmonic, LfoSettings,
    ModRoute, OSCILLATORS, OscillatorSettings, Patch, ROUTES, SOURCES, Source, Synth,
    table_from_harmonics, table_from_points,
};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TableCase {
    Factory(usize),
    Harmonics(Vec<Vec<(f32, f32)>>),
    Points(Vec<Vec<(f32, f32)>>),
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct OscillatorCase {
    level: f32,
    position: f32,
    transpose_semitones: f32,
    detune_cents: f32,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilterCase {
    mode: String,
    cutoff_hz: f32,
    resonance: f32,
    key_tracking: f32,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct TimesCase {
    attack_ms: f32,
    decay_ms: f32,
    sustain: f32,
    release_ms: f32,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct LfoCase {
    shape: String,
    rate_hz: f32,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteCase {
    source: String,
    destination: String,
    amount: f32,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchCase {
    oscillators: [OscillatorCase; OSCILLATORS],
    filter: FilterCase,
    amp: TimesCase,
    envelope: TimesCase,
    lfos: [LfoCase; 2],
    routes: [Option<RouteCase>; ROUTES],
    velocity_sensitivity: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WavetableCase {
    tables: [TableCase; OSCILLATORS],
    patch: PatchCase,
    notes: Vec<(usize, u8, f32)>,
    sustain: Vec<(usize, bool)>,
    bends: Vec<(usize, f32)>,
    wheel: Vec<(usize, f32)>,
    patches: Vec<(usize, PatchCase)>,
}

const SOURCE_NAMES: [&str; 6] = ["envelope", "lfo1", "lfo2", "velocity", "key", "mod_wheel"];
const DESTINATION_NAMES: [&str; 7] = [
    "position1",
    "position2",
    "pitch",
    "cutoff",
    "resonance",
    "level1",
    "level2",
];

fn source(name: &str) -> Source {
    SOURCES[SOURCE_NAMES.iter().position(|n| *n == name).unwrap()]
}

fn destination(name: &str) -> Destination {
    DESTINATIONS[DESTINATION_NAMES.iter().position(|n| *n == name).unwrap()]
}

fn shape(name: &str) -> LfoShape {
    match name {
        "sine" => LfoShape::Sine,
        "triangle" => LfoShape::Triangle,
        "ramp_up" => LfoShape::RampUp,
        "ramp_down" => LfoShape::RampDown,
        "square" => LfoShape::Square,
        "sample_and_hold" => LfoShape::SampleAndHold,
        other => panic!("{other}"),
    }
}

fn times(case: TimesCase) -> AdsrTimes {
    AdsrTimes {
        attack_ms: case.attack_ms,
        decay_ms: case.decay_ms,
        sustain: case.sustain,
        release_ms: case.release_ms,
    }
}

fn patch(case: &PatchCase) -> Patch {
    Patch {
        oscillators: case.oscillators.map(|o| OscillatorSettings {
            level: o.level,
            position: o.position,
            transpose_semitones: o.transpose_semitones,
            detune_cents: o.detune_cents,
        }),
        filter: FilterSettings {
            mode: match case.filter.mode.as_str() {
                "low_pass" => FilterMode::LowPass,
                "band_pass" => FilterMode::BandPass,
                _ => FilterMode::HighPass,
            },
            cutoff_hz: case.filter.cutoff_hz,
            resonance: case.filter.resonance,
            key_tracking: case.filter.key_tracking,
        },
        amp: times(case.amp),
        envelope: times(case.envelope),
        lfos: case.lfos.clone().map(|lfo| LfoSettings {
            shape: shape(&lfo.shape),
            rate_hz: lfo.rate_hz,
        }),
        routes: case.routes.clone().map(|route| {
            route.map(|route| ModRoute {
                source: source(&route.source),
                destination: destination(&route.destination),
                amount: route.amount,
            })
        }),
        velocity_sensitivity: case.velocity_sensitivity,
    }
}

fn harmonics(frames: &[Vec<(f32, f32)>]) -> Vec<Vec<Harmonic>> {
    frames
        .iter()
        .map(|frame| {
            frame
                .iter()
                .map(|&(amplitude, phase_cycles)| Harmonic {
                    amplitude,
                    phase_cycles,
                })
                .collect()
        })
        .collect()
}

fn table(case: &TableCase) -> Wavetable {
    match case {
        TableCase::Factory(index) => FACTORY_TABLES[*index].build(),
        TableCase::Harmonics(frames) => table_from_harmonics(&harmonics(frames)),
        TableCase::Points(frames) => table_from_points(frames),
    }
    .unwrap()
}

#[test]
fn the_wavetable_synth_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "wavetable",
        prepare: |case: WavetableCase, rate_hz| {
            let mut synth = Synth::<4>::new(rate_hz as f32).unwrap();
            synth.set_patch(&patch(&case.patch));
            let tables = [table(&case.tables[0]), table(&case.tables[1])];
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
                for &(_, value) in case.wheel.iter().filter(|wheel| wheel.0 == frame) {
                    synth.set_mod_wheel(value);
                }
                for &(_, down) in case.sustain.iter().filter(|pedal| pedal.0 == frame) {
                    synth.set_sustain(down);
                }
                for &(_, key, velocity) in case.notes.iter().filter(|note| note.0 == frame) {
                    synth.note_on(Note { channel: 0, key }, velocity);
                }
                frame += 1;
                let sample = synth.process([&tables[0], &tables[1]]);
                [sample, sample]
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
