use serde::{Deserialize, de::DeserializeOwned};
use std::{fs, path::Path};

type Frame = [f32; 2];
const FRAME_BYTES: usize = size_of::<Frame>();

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest<P> {
    block: String,
    frames: usize,
    sample_rate_hz: u32,
    cases: Vec<P>,
}

pub struct GoldenBlock<P, F> {
    pub name: &'static str,
    pub prepare: fn(P, u32) -> F,
}

fn read_frames(path: &Path, frames: usize) -> Vec<Frame> {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    assert_eq!(
        bytes.len(),
        frames.checked_mul(FRAME_BYTES).unwrap(),
        "{}",
        path.display()
    );
    bytes
        .as_chunks::<FRAME_BYTES>()
        .0
        .iter()
        .map(|frame| {
            let left = f32::from_le_bytes(frame[..4].try_into().unwrap());
            let right = f32::from_le_bytes(frame[4..].try_into().unwrap());
            assert!(left.is_finite() && right.is_finite(), "{}", path.display());
            [left, right]
        })
        .collect()
}

pub fn assert_matches_golden<P: DeserializeOwned, F: FnMut(Frame) -> Frame>(
    block: GoldenBlock<P, F>,
    tolerance: f32,
) {
    assert_matches_golden_per_case(block, |_| (tolerance, 0.0));
}

pub fn assert_matches_golden_per_case<P: DeserializeOwned, F: FnMut(Frame) -> Frame>(
    block: GoldenBlock<P, F>,
    tolerance_for: impl Fn(&P) -> (f32, f32),
) {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/golden")
        .join(block.name);
    let metadata = fs::read(directory.join("manifest.json")).unwrap();
    let manifest: Manifest<P> = serde_json::from_slice(&metadata).unwrap();
    assert_eq!(manifest.block, block.name);
    assert!(manifest.frames > 0 && manifest.sample_rate_hz > 0 && !manifest.cases.is_empty());
    let input = read_frames(&directory.join("input.f32"), manifest.frames);
    let total_frames = manifest.frames.checked_mul(manifest.cases.len()).unwrap();
    let expected = read_frames(&directory.join("expected.f32"), total_frames);
    for (case, (params, reference)) in manifest
        .cases
        .into_iter()
        .zip(expected.chunks_exact(manifest.frames))
        .enumerate()
    {
        let (absolute, relative) = tolerance_for(&params);
        assert!(
            [absolute, relative]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.0)
        );
        let mut process = (block.prepare)(params, manifest.sample_rate_hz);
        for (frame, (&sample, target)) in input.iter().zip(reference).enumerate() {
            let actual = process(sample);
            for channel in 0..2 {
                let tolerance = absolute + relative * target[channel].abs();
                let error = (actual[channel] - target[channel]).abs();
                assert!(
                    error <= tolerance,
                    "{} case {case}, frame {frame}, channel {channel}: got {}, expected {}, error {error} exceeds {tolerance}",
                    block.name,
                    actual[channel],
                    target[channel]
                );
            }
        }
    }
}
