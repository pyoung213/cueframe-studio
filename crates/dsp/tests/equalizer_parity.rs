mod golden;

use dsp::equalizer::{BANDS, Band, Equalizer, Shape};
use dsp::taper::db_to_gain;
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BandCase {
    enabled: bool,
    shape: String,
    frequency_hz: f32,
    gain_db: f32,
    q: f32,
    stages: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EqualizerCase {
    bands: [BandCase; BANDS],
    output_db: f32,
}

fn shape(name: &str) -> Shape {
    match name {
        "low_cut" => Shape::LowCut,
        "low_shelf" => Shape::LowShelf,
        "bell" => Shape::Bell,
        "notch" => Shape::Notch,
        "high_shelf" => Shape::HighShelf,
        "high_cut" => Shape::HighCut,
        other => panic!("unknown shape {other}"),
    }
}

#[test]
fn equalizer_chain_matches_the_scipy_reference() {
    let block = GoldenBlock {
        name: "equalizer",
        prepare: |case: EqualizerCase, rate_hz| {
            let bands = case.bands.map(|band| Band {
                enabled: band.enabled,
                shape: shape(&band.shape),
                frequency_hz: band.frequency_hz,
                gain_db: band.gain_db,
                q: band.q,
                stages: band.stages,
            });
            let gain = db_to_gain(case.output_db);
            let mut equalizer = Equalizer::new(&bands, rate_hz as f32).unwrap();
            move |frame: [f32; 2]| equalizer.process(frame, &bands, gain)
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
