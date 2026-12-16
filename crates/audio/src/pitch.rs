//! Offline pitch shift that keeps a take's length, for shaping how a line rises and falls.
//!
//! The signal is time-stretched with WSOLA (overlap-add of windowed frames, each placed
//! where it best continues the previous one) and then resampled back to its length.

use crate::ChainError;

pub const MAX_SEMITONES: f32 = 12.0;

/// Shifts mono audio by `semitones`, keeping its length.
pub fn shift(samples: &[f32], sample_rate_hz: f32, semitones: f32) -> Result<Vec<f32>, ChainError> {
    let ok = semitones.is_finite()
        && semitones.abs() <= MAX_SEMITONES
        && (8_000.0..=384_000.0).contains(&sample_rate_hz);
    if !ok {
        return Err(ChainError::Invalid {
            slot: None,
            message: "Pitch shifts up to 12 semitones at 8–384 kHz.".into(),
        });
    }
    if semitones == 0.0 || samples.is_empty() {
        return Ok(samples.to_vec());
    }
    let ratio = 2f64.powf(f64::from(semitones) / 12.0);
    // About 25 ms frames: long enough for low voices, short enough to keep consonants crisp.
    let frame = ((0.025 * sample_rate_hz) as usize).next_power_of_two();
    let pad = frame;
    let mut padded = vec![0.0f32; pad];
    padded.extend_from_slice(samples);
    padded.resize(padded.len() + 2 * pad, 0.0);

    let stretched = wsola(&padded, frame, ratio);
    Ok((0..samples.len())
        .map(|i| {
            let position = (i + pad) as f64 * ratio;
            let index = position as usize;
            let fraction = (position - index as f64) as f32;
            let a = stretched.get(index).copied().unwrap_or(0.0);
            let b = stretched.get(index + 1).copied().unwrap_or(0.0);
            a + (b - a) * fraction
        })
        .collect())
}

/// Stretches `input` to `ratio` times its length.
fn wsola(input: &[f32], frame: usize, ratio: f64) -> Vec<f32> {
    let hop = frame / 2;
    let tolerance = frame / 4;
    // A periodic Hann window sums to one at half-frame overlap.
    let window: Vec<f32> = (0..frame)
        .map(|n| 0.5 - 0.5 * (std::f32::consts::TAU * n as f32 / frame as f32).cos())
        .collect();
    let last_start = input.len() - frame;
    let output_len = (input.len() as f64 * ratio).ceil() as usize;
    let mut output = vec![0.0f32; output_len + frame];
    let mut previous: Option<usize> = None;
    let mut k = 0;
    while k * hop < output_len {
        let nominal = ((k * hop) as f64 / ratio).round() as usize;
        let start = match previous {
            None => nominal.min(last_start),
            Some(previous) => {
                let natural = (previous + hop).min(last_start);
                let low = nominal.saturating_sub(tolerance).min(last_start);
                let high = (nominal + tolerance).min(last_start);
                // Correlate every fourth sample: plenty to find the best alignment, four times faster.
                let score = |candidate: usize| -> f32 {
                    (0..frame)
                        .step_by(4)
                        .map(|n| input[natural + n] * input[candidate + n])
                        .sum()
                };
                (low..=high)
                    .max_by(|&a, &b| score(a).total_cmp(&score(b)))
                    .unwrap_or(nominal.min(last_start))
            }
        };
        for n in 0..frame {
            output[k * hop + n] += window[n] * input[start + n];
        }
        previous = Some(start);
        k += 1;
    }
    output.truncate(output_len);
    output
}
