use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;

fn tone(frequency_hz: f64, amplitude: f64, frames: usize, rate_hz: f32) -> Vec<[f32; 2]> {
    (0..frames)
        .map(|n| {
            let x = (amplitude * (TAU * frequency_hz * n as f64 / f64::from(rate_hz)).sin()) as f32;
            [x, x]
        })
        .collect()
}

fn run(multiband: &mut Multiband, input: &[[f32; 2]], controls: Controls) -> Vec<[f32; 2]> {
    input
        .iter()
        .map(|&frame| multiband.process(frame, controls))
        .collect()
}

fn rms(signal: &[[f32; 2]]) -> f64 {
    (signal.iter().map(|f| f64::from(f[0]).powi(2)).sum::<f64>() / signal.len() as f64).sqrt()
}

fn steady_gain_db(controls: Controls, frequency_hz: f64, amplitude: f64, rate_hz: f32) -> f64 {
    let frames = rate_hz as usize;
    let input = tone(frequency_hz, amplitude, frames, rate_hz);
    let mut multiband = Multiband::new(controls, rate_hz).unwrap();
    let output = run(&mut multiband, &input, controls);
    20.0 * (rms(&output[frames / 2..]) / rms(&input[frames / 2..])).log10()
}

fn with_band(index: usize, band: Band) -> Controls {
    let mut controls = Controls::NEUTRAL;
    controls.bands[index] = band;
    controls
}

#[test]
fn neutral_bands_sum_to_a_flat_magnitude_at_every_rate() {
    for rate_hz in [44_100.0f32, 48_000.0, 96_000.0] {
        for frequency_hz in [30.0, 100.0, 200.0, 400.0, 1000.0, 3000.0, 6000.0, 15_000.0] {
            let gain_db = steady_gain_db(Controls::NEUTRAL, frequency_hz, 0.5, rate_hz);
            assert!(
                gain_db.abs() <= 0.001,
                "{rate_hz} Hz rate, {frequency_hz} Hz: {gain_db} dB"
            );
        }
    }
}

#[test]
fn crossovers_that_cross_or_leave_the_range_still_sum_flat() {
    for (low_hz, high_hz) in [
        (2000.0, 500.0),
        (1.0, 30_000.0),
        (f32::NAN, f32::INFINITY),
        (800.0, 800.0),
    ] {
        let controls = Controls {
            low_hz,
            high_hz,
            ..Controls::NEUTRAL
        };
        for frequency_hz in [50.0, 800.0, 5000.0] {
            let gain_db = steady_gain_db(controls, frequency_hz, 0.5, RATE_HZ);
            assert!(
                gain_db.abs() <= 0.001,
                "{low_hz}/{high_hz}, {frequency_hz} Hz: {gain_db} dB"
            );
        }
    }
}

#[test]
fn band_makeup_lifts_only_its_own_range() {
    let lifted = |index: usize| Controls {
        low_hz: 100.0,
        high_hz: 6000.0,
        ..with_band(
            index,
            Band {
                makeup_db: 12.0,
                ..Band::NEUTRAL
            },
        )
    };
    let cases = [(0, 20.0), (1, 775.0), (2, 23_000.0)];
    for (index, inside_hz) in cases {
        let inside = steady_gain_db(lifted(index), inside_hz, 0.25, RATE_HZ);
        assert!(
            (inside - 12.0).abs() <= 0.1,
            "band {index} at {inside_hz} Hz: {inside} dB"
        );
        for (other, outside_hz) in cases {
            if other != index {
                let outside = steady_gain_db(lifted(index), outside_hz, 0.25, RATE_HZ);
                assert!(
                    outside.abs() <= 0.15,
                    "band {index} at {outside_hz} Hz: {outside} dB"
                );
            }
        }
    }
}

#[test]
fn a_loud_band_is_compressed_while_the_others_are_left_alone() {
    let squash = Band {
        threshold_db: -30.0,
        ratio: 4.0,
        attack_ms: 1.0,
        release_ms: 50.0,
        makeup_db: 0.0,
    };
    let controls = Controls {
        bands: [squash; BANDS],
        ..Controls::NEUTRAL
    };
    let frames = 48_000;
    let loud_bass = tone(60.0, 0.5, frames, RATE_HZ);
    let quiet_air = tone(10_000.0, 0.005, frames, RATE_HZ);
    let input: Vec<[f32; 2]> = loud_bass
        .iter()
        .zip(&quiet_air)
        .map(|(a, b)| [a[0] + b[0], a[1] + b[1]])
        .collect();
    let mut multiband = Multiband::new(controls, RATE_HZ).unwrap();
    run(&mut multiband, &input, controls);
    let [low, mid, high] = multiband.gain_reduction_db();
    assert!(low >= 15.0, "low {low} dB");
    assert!(mid <= 0.01 && high <= 0.01, "mid {mid} dB, high {high} dB");
}

#[test]
fn zero_mix_returns_the_neutral_crossover_output_bit_for_bit() {
    let input: Vec<[f32; 2]> = tone(80.0, 0.8, 9600, RATE_HZ)
        .iter()
        .zip(tone(4000.0, 0.3, 9600, RATE_HZ))
        .map(|(a, b)| [a[0] + b[0], a[1] - b[1]])
        .collect();
    let heavy = Band {
        threshold_db: -40.0,
        ratio: 20.0,
        attack_ms: 0.1,
        release_ms: 10.0,
        makeup_db: 12.0,
    };
    let dry = Controls {
        bands: [heavy; BANDS],
        mix: 0.0,
        ..Controls::NEUTRAL
    };
    let mut a = Multiband::new(dry, RATE_HZ).unwrap();
    let mut b = Multiband::new(Controls::NEUTRAL, RATE_HZ).unwrap();
    assert_eq!(
        run(&mut a, &input, dry),
        run(&mut b, &input, Controls::NEUTRAL)
    );
}

#[test]
fn output_trim_scales_the_sum() {
    let trimmed = Controls {
        output_db: -6.0,
        ..Controls::NEUTRAL
    };
    let gain_db = steady_gain_db(trimmed, 1000.0, 0.5, RATE_HZ);
    assert!((gain_db + 6.0).abs() <= 0.001, "{gain_db} dB");
}

#[test]
fn jumping_the_crossovers_across_their_range_swells_the_neutral_sum_by_at_most_two_decibels() {
    for frequency_hz in [60.0, 300.0, 1500.0, 6000.0] {
        let input = tone(frequency_hz, 0.5, 96_000, RATE_HZ);
        let mut multiband = Multiband::new(Controls::NEUTRAL, RATE_HZ).unwrap();
        let mut peak = 0.0f32;
        for (n, &frame) in input.iter().enumerate() {
            let cycle = n % 9600;
            let position = if cycle < 4800 { 1.0 } else { 0.0 };
            let controls = Controls {
                low_hz: 1000.0 - 960.0 * position,
                high_hz: 12_000.0 - 11_000.0 * position,
                ..Controls::NEUTRAL
            };
            let output = multiband.process(frame, controls);
            peak = peak.max(output[0].abs());
        }
        let swell_db = 20.0 * (peak / 0.5).log10();
        assert!(swell_db <= 2.0, "{frequency_hz} Hz: {swell_db} dB");
    }
}

#[test]
fn a_non_finite_input_sample_is_treated_as_silence() {
    let controls = Controls {
        bands: [Band {
            threshold_db: -20.0,
            ratio: 4.0,
            ..Band::NEUTRAL
        }; BANDS],
        ..Controls::NEUTRAL
    };
    let mut input = tone(200.0, 0.5, 4800, RATE_HZ);
    let mut poisoned = input.clone();
    input[100] = [0.0, 0.0];
    poisoned[100] = [f32::NAN, f32::INFINITY];
    poisoned[101][1] = f32::NEG_INFINITY;
    input[101][1] = 0.0;
    let mut clean = Multiband::new(controls, RATE_HZ).unwrap();
    let mut dirty = Multiband::new(controls, RATE_HZ).unwrap();
    assert_eq!(
        run(&mut dirty, &poisoned, controls),
        run(&mut clean, &input, controls)
    );
}

#[test]
fn crossed_crossovers_meet_at_the_low_one() {
    let controls = Controls {
        low_hz: 2000.0,
        high_hz: 500.0,
        ..with_band(
            2,
            Band {
                makeup_db: 12.0,
                ..Band::NEUTRAL
            },
        )
    };
    let below = steady_gain_db(controls, 1000.0, 0.25, RATE_HZ);
    assert!(below.abs() <= 0.15, "{below} dB");
}

#[test]
fn reset_clears_the_filters_and_detectors() {
    let controls = with_band(
        0,
        Band {
            threshold_db: -30.0,
            ratio: 8.0,
            ..Band::NEUTRAL
        },
    );
    let input = tone(100.0, 0.9, 4800, RATE_HZ);
    let mut multiband = Multiband::new(controls, RATE_HZ).unwrap();
    let first = run(&mut multiband, &input, controls);
    multiband.reset();
    assert_eq!(multiband.gain_reduction_db(), [0.0; BANDS]);
    assert_eq!(run(&mut multiband, &input, controls), first);
}

#[test]
fn invalid_construction_is_rejected_and_bad_controls_stay_finite() {
    assert!(Multiband::new(Controls::NEUTRAL, f32::NAN).is_none());
    assert!(Multiband::new(Controls::NEUTRAL, 40.0).is_none());
    let broken_band = Band {
        threshold_db: f32::NAN,
        ratio: f32::INFINITY,
        attack_ms: f32::NAN,
        release_ms: -1.0,
        makeup_db: f32::NAN,
    };
    let broken = Controls {
        low_hz: f32::NAN,
        high_hz: f32::NAN,
        bands: [broken_band; BANDS],
        mix: f32::NAN,
        output_db: f32::NAN,
    };
    let mut multiband = Multiband::new(Controls::NEUTRAL, RATE_HZ).unwrap();
    let output = run(&mut multiband, &tone(500.0, 0.7, 4800, RATE_HZ), broken);
    assert!(output.iter().flatten().all(|x| x.is_finite()));
}

#[test]
fn band_response_matches_tones_played_through_the_crossover() {
    let controls = Controls {
        low_hz: 250.0,
        high_hz: 4000.0,
        ..Controls::NEUTRAL
    };
    for frequency_hz in [60.0, 250.0, 900.0, 4000.0, 11_000.0] {
        let expected = BandResponse::new(controls, RATE_HZ)
            .unwrap()
            .magnitudes(frequency_hz as f32);
        let mut crossover = Crossover::new(250.0, 4000.0, RATE_HZ).unwrap();
        let input = tone(frequency_hz, 0.5, RATE_HZ as usize, RATE_HZ);
        let bands: Vec<[f32; BANDS]> = input
            .iter()
            .map(|frame| crossover.process(frame[0]))
            .collect();
        let settled = &bands[bands.len() / 2..];
        for band in 0..BANDS {
            let measured = (settled
                .iter()
                .map(|bands| f64::from(bands[band]).powi(2))
                .sum::<f64>()
                / settled.len() as f64)
                .sqrt()
                / (0.5 / std::f64::consts::SQRT_2);
            assert!(
                (measured - expected[band]).abs() < 2e-3,
                "{frequency_hz} Hz band {band}: {measured} vs {}",
                expected[band]
            );
        }
    }
}

#[test]
fn band_gain_matches_a_settled_tone_with_makeup_mix_and_output() {
    let mut controls = with_band(
        1,
        Band {
            makeup_db: 6.0,
            ..Band::NEUTRAL
        },
    );
    controls.mix = 0.5;
    controls.output_db = -2.0;
    let measured = steady_gain_db(controls, 1000.0, 0.1, RATE_HZ);
    let expected = band_gain_db(controls, 1, 0.0).unwrap();
    assert!(
        (measured - f64::from(expected)).abs() < 0.05,
        "{measured} vs {expected}"
    );
    assert!((band_gain_db(controls, 1, 6.0).unwrap() + 2.0).abs() < 1e-5);
    assert!(band_gain_db(Controls::NEUTRAL, 0, 0.0).unwrap().abs() < 1e-6);
}

#[test]
fn band_gain_follows_the_makeup_cap_and_ignores_a_non_finite_trim() {
    let mut controls = with_band(
        0,
        Band {
            makeup_db: 30.0,
            ..Band::NEUTRAL
        },
    );
    controls.output_db = f32::NAN;
    let expected = band_gain_db(controls, 0, 0.0).unwrap();
    assert!((expected - compressor::MAX_MAKEUP_DB).abs() < 1e-4);
    controls.bands[0].makeup_db = f32::NAN;
    assert_eq!(band_gain_db(controls, 0, 0.0), None);
    assert_eq!(band_gain_db(controls, BANDS, 0.0), None);
    controls.bands[0].makeup_db = 30.0;
    let measured = steady_gain_db(controls, 60.0, 0.001, RATE_HZ);
    assert!((measured - f64::from(expected)).abs() < 0.1, "{measured}");
}

#[test]
fn band_response_uses_the_crossovers_the_processor_clamps_to() {
    let controls = Controls {
        low_hz: 200.0,
        high_hz: 12_000.0,
        ..Controls::NEUTRAL
    };
    let response = BandResponse::new(controls, 22_050.0).unwrap();
    assert_eq!(
        response.crossovers_hz(),
        (200.0, 22_050.0 * MAX_CROSSOVER_RATIO)
    );
}
