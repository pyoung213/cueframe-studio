mod golden;

use dsp::drums::{Drum, Kit, Settings};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VoiceCase {
    level: f32,
    tune_semitones: f32,
    decay_ms: f32,
    tone: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DrumsCase {
    seed: u32,
    voices: BTreeMap<String, VoiceCase>,
    hits: Vec<(usize, String, f32)>,
    chokes: Vec<(usize, String)>,
    changes: Vec<(usize, String, VoiceCase)>,
}

fn drum(name: &str) -> Drum {
    match name {
        "kick" => Drum::Kick,
        "snare" => Drum::Snare,
        "clap" => Drum::Clap,
        "closed_hat" => Drum::ClosedHat,
        "open_hat" => Drum::OpenHat,
        "low_tom" => Drum::LowTom,
        "mid_tom" => Drum::MidTom,
        "high_tom" => Drum::HighTom,
        other => panic!("unknown drum {other}"),
    }
}

fn settings(voice: &VoiceCase) -> Settings {
    Settings {
        level: voice.level,
        tune_semitones: voice.tune_semitones,
        decay_ms: voice.decay_ms,
        tone: voice.tone,
    }
}

#[test]
fn the_drum_kit_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "drums",
        prepare: |case: DrumsCase, rate_hz| {
            let mut kit = Kit::new(rate_hz as f32, case.seed).unwrap();
            for (name, voice) in &case.voices {
                kit.set(drum(name), settings(voice));
            }
            let hits: Vec<(usize, Drum, f32)> = case
                .hits
                .iter()
                .map(|(frame, name, velocity)| (*frame, drum(name), *velocity))
                .collect();
            let chokes: Vec<(usize, Drum)> = case
                .chokes
                .iter()
                .map(|(frame, name)| (*frame, drum(name)))
                .collect();
            let changes: Vec<(usize, Drum, Settings)> = case
                .changes
                .iter()
                .map(|(frame, name, voice)| (*frame, drum(name), settings(voice)))
                .collect();
            let mut frame = 0;
            move |_: [f32; 2]| {
                for &(_, drum, settings) in changes.iter().filter(|change| change.0 == frame) {
                    kit.set(drum, settings);
                }
                for &(_, drum, velocity) in hits.iter().filter(|hit| hit.0 == frame) {
                    kit.trigger(drum, velocity);
                }
                for &(_, drum) in chokes.iter().filter(|choke| choke.0 == frame) {
                    kit.choke(drum);
                }
                frame += 1;
                let sample = kit.process();
                [sample, sample]
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
