use super::*;
use std::f64::consts::TAU;

const BASE_RATE: f64 = 48_000.0;

fn magnitude_db(taps: &[f64], cycles_per_sample: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, tap) in taps.iter().enumerate() {
        let phase = TAU * cycles_per_sample * n as f64;
        re += tap * phase.cos();
        im -= tap * phase.sin();
    }
    10.0 * (re * re + im * im).log10()
}

fn sine(hz: f64, rate: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|n| (0.5 * (TAU * hz * n as f64 / rate).sin()) as f32)
        .collect()
}

fn power_db(signal: &[f32], hz: f64, rate: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, x) in signal.iter().enumerate() {
        let phase = TAU * hz * n as f64 / rate;
        re += f64::from(*x) * phase.cos();
        im -= f64::from(*x) * phase.sin();
    }
    let amplitude = 2.0 * (re * re + im * im).sqrt() / signal.len() as f64;
    20.0 * amplitude.max(1e-300).log10()
}

#[test]
fn kaiser_beta_follows_the_published_formula() {
    assert!((kaiser_beta(100.0) - 10.06126).abs() < 1e-5);
    assert!((kaiser_beta(40.0) - 3.395321).abs() < 1e-5);
    assert_eq!(kaiser_beta(20.0), 0.0);
}

#[test]
fn half_band_designs_are_symmetric_with_unity_dc_gain_and_zero_even_offsets() {
    for &(taps, padding) in &STAGE_TAPS {
        let design = half_band(taps, padding);
        assert_eq!(design.len(), taps + 2 * padding);
        assert!((design.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        let middle = design.len() / 2;
        for (n, tap) in design.iter().enumerate() {
            assert_eq!(*tap, design[design.len() - 1 - n]);
            if n != middle && (n as isize - middle as isize) % 2 == 0 {
                assert_eq!(*tap, 0.0, "tap {n}");
            }
        }
        assert!((design[middle] - 0.5).abs() < 1e-3);
    }
}

#[test]
fn first_stage_passes_to_20_khz_and_stops_above_28_khz_at_48_khz() {
    let design = half_band(STAGE_TAPS[0].0, 0);
    let high_rate = 2.0 * BASE_RATE;
    let ripple = (0..=200)
        .map(|i| magnitude_db(&design, 20_000.0 * f64::from(i) / 200.0 / high_rate).abs())
        .fold(0.0, f64::max);
    let stopband = (0..=200)
        .map(|i| {
            let hz = 28_000.0 + (high_rate / 2.0 - 28_000.0) * f64::from(i) / 200.0;
            magnitude_db(&design, hz / high_rate)
        })
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(ripple < 1e-4, "passband ripple {ripple} dB");
    assert!(stopband < -STOPBAND_DB + 1.0, "stopband {stopband} dB");
}

#[test]
fn later_stages_reject_images_of_the_base_band() {
    for (index, &(taps, padding)) in STAGE_TAPS.iter().enumerate().skip(1) {
        let design = half_band(taps, padding);
        let input_rate = BASE_RATE * f64::from(1 << index);
        let high_rate = 2.0 * input_rate;
        let ripple = (0..=100)
            .map(|i| magnitude_db(&design, 20_000.0 * f64::from(i) / 100.0 / high_rate).abs())
            .fold(0.0, f64::max);
        let stopband = (0..=100)
            .map(|i| {
                let low = input_rate - 20_000.0;
                let hz = low + (high_rate / 2.0 - low) * f64::from(i) / 100.0;
                magnitude_db(&design, hz / high_rate)
            })
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(ripple < 1e-4, "stage {index} ripple {ripple} dB");
        assert!(
            stopband < -STOPBAND_DB + 1.0,
            "stage {index} stopband {stopband} dB"
        );
    }
}

#[test]
fn factors_report_whole_sample_latency_and_reject_others() {
    let latencies: Vec<_> = [1, 2, 4, 8]
        .map(|factor| Oversampler::new(factor).unwrap().latency())
        .into();
    assert_eq!(latencies, [0, 47, 56, 60]);
    for factor in [0, 3, 16] {
        assert!(Oversampler::new(factor).is_none());
    }
}

fn round_trip(factor: usize, input: &[f32]) -> Vec<f32> {
    let mut oversampler = Oversampler::new(factor).unwrap();
    let mut high = [0.0; 8];
    input
        .iter()
        .map(|x| {
            oversampler.upsample(*x, &mut high);
            oversampler.downsample(&high)
        })
        .collect()
}

#[test]
fn a_round_trip_delays_passband_tones_by_the_reported_latency() {
    for factor in [1, 2, 4, 8] {
        let latency = Oversampler::new(factor).unwrap().latency();
        for hz in [997.0, 9_973.0, 19_001.0] {
            let input = sine(hz, BASE_RATE, 4_096);
            let output = round_trip(factor, &input);
            let error = (1_024..4_096)
                .map(|n| (output[n] - input[n - latency]).abs())
                .fold(0.0, f32::max);
            assert!(error < 2e-5, "{factor}x {hz} Hz: error {error}");
        }
    }
}

#[test]
fn upsampled_images_sit_at_least_95_db_below_the_tone() {
    for factor in [2, 4, 8] {
        let mut oversampler = Oversampler::new(factor).unwrap();
        let rate = BASE_RATE * factor as f64;
        let mut high = vec![0.0; 8];
        let mut stream = Vec::new();
        for x in sine(1_000.0, BASE_RATE, 9_600) {
            oversampler.upsample(x, &mut high);
            stream.extend_from_slice(&high[..factor]);
        }
        let steady = &stream[stream.len() / 2..];
        let tone = power_db(steady, 1_000.0, rate);
        for image in (1..factor).flat_map(|k| {
            [
                k as f64 * BASE_RATE - 1_000.0,
                k as f64 * BASE_RATE + 1_000.0,
            ]
        }) {
            let level = power_db(steady, image, rate) - tone;
            assert!(
                level < -95.0,
                "{factor}x image at {image} Hz: {level:.1} dB"
            );
        }
    }
}

#[test]
fn content_above_the_base_band_is_removed_before_decimation() {
    for factor in [2, 4, 8] {
        let mut oversampler = Oversampler::new(factor).unwrap();
        let rate = BASE_RATE * factor as f64;
        let high_tone = sine(30_000.0, rate, 9_600 * factor);
        let output: Vec<f32> = high_tone
            .chunks_exact(factor)
            .map(|chunk| oversampler.downsample(chunk))
            .collect();
        let steady = &output[output.len() / 2..];
        let folded = power_db(steady, BASE_RATE - 30_000.0, BASE_RATE)
            - power_db(&high_tone, 30_000.0, rate);
        assert!(folded < -95.0, "{factor}x: folded tone at {folded:.1} dB");
    }
}

#[test]
fn reset_clears_every_stage() {
    let mut oversampler = Oversampler::new(8).unwrap();
    let mut high = [0.0; 8];
    oversampler.upsample(1.0, &mut high);
    oversampler.downsample(&high);
    oversampler.reset();
    oversampler.upsample(0.0, &mut high);
    assert_eq!(high, [0.0; 8]);
    assert_eq!(oversampler.downsample(&[0.0; 8]), 0.0);
}

fn folded_harmonic_power(output: &[f32]) -> f64 {
    (1..24)
        .map(|k| 1_000.0 * f64::from(k))
        .filter(|hz| hz % 5_000.0 != 0.0)
        .map(|hz| 10f64.powf(power_db(output, hz, BASE_RATE) / 10.0))
        .sum()
}

fn clipped(factor: usize, input: &[f32]) -> Vec<f32> {
    let mut oversampler = Oversampler::new(factor).unwrap();
    let mut high = [0.0; 8];
    input
        .iter()
        .map(|x| {
            oversampler.upsample(*x, &mut high);
            high.iter_mut().for_each(|h| *h = h.clamp(-1.0, 1.0));
            oversampler.downsample(&high)
        })
        .collect()
}

#[test]
fn oversampling_a_hard_clip_removes_folded_harmonics_across_the_band() {
    let drive: Vec<f32> = sine(5_000.0, BASE_RATE, 9_600)
        .iter()
        .map(|x| 8.0 * x)
        .collect();
    let naive: Vec<f32> = drive.iter().map(|x| x.clamp(-1.0, 1.0)).collect();
    let reference = folded_harmonic_power(&naive[4_800..]);
    for (factor, minimum_db) in [(2, 12.0), (4, 14.0), (8, 15.0)] {
        let output = clipped(factor, &drive);
        let reduction = 10.0 * (reference / folded_harmonic_power(&output[4_800..])).log10();
        assert!(reduction >= minimum_db, "{factor}x: {reduction:.1} dB");
    }
}

#[test]
fn each_half_band_stage_runs_one_branch_as_a_single_delay_tap() {
    let oversampler = Oversampler::new(8).unwrap();
    for stage in &oversampler.stages {
        let delays = [&stage.even, &stage.odd]
            .into_iter()
            .filter(|phase| matches!(phase, Phase::Delay { gain, .. } if (gain - 0.5).abs() < 1e-3))
            .count();
        assert_eq!(delays, 1);
    }
}
