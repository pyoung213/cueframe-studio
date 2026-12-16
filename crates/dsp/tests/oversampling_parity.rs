mod golden;

use dsp::oversample::Oversampler;
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OversamplingCase {
    factor: usize,
    process: String,
    drive: f32,
}

#[test]
fn oversampling_round_trips_match_scipy_upfirdn_references() {
    let block = GoldenBlock {
        name: "oversampling",
        prepare: |case: OversamplingCase, _| {
            let mut channels = [(); 2].map(|()| Oversampler::new(case.factor).unwrap());
            let clip = case.process == "hard_clip";
            let mut high = [0.0; 8];
            move |frame: [f32; 2]| {
                let mut output = [0.0; 2];
                for (channel, oversampler) in channels.iter_mut().enumerate() {
                    oversampler.upsample(frame[channel] * case.drive, &mut high);
                    if clip {
                        high.iter_mut().for_each(|x| *x = x.clamp(-1.0, 1.0));
                    }
                    output[channel] = oversampler.downsample(&high);
                }
                output
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
