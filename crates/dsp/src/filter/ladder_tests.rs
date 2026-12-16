use super::*;
use std::f64::consts::PI;

const RATE_HZ: f32 = 48_000.0;
const SMALL: f32 = 1e-4;

fn settings(tap: Tap, cutoff_hz: f32, resonance: f32) -> Settings {
    Settings {
        cutoff_hz,
        resonance,
        tap,
        ..Settings::NEUTRAL
    }
}

fn impulse_response(settings: Settings, frames: usize, rate_hz: f32) -> Vec<f64> {
    let mut ladder = Ladder::new(rate_hz).unwrap();
    (0..frames)
        .map(|n| {
            let x = if n == 0 { SMALL } else { 0.0 };
            f64::from(ladder.process(x, settings)) / f64::from(SMALL)
        })
        .collect()
}

fn magnitude_db(response: &[f64], frequency_hz: f64, rate_hz: f32) -> f64 {
    let omega = std::f64::consts::TAU * frequency_hz / f64::from(rate_hz);
    let (re, im) = response
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |(re, im), (n, &x)| {
            let phase = omega * n as f64;
            (re + x * phase.cos(), im - x * phase.sin())
        });
    10.0 * (re * re + im * im).log10()
}

fn peak_hz(response: &[f64], around_hz: f64, rate_hz: f32) -> f64 {
    let loudest = |center: f64, step: f64| {
        let (index, frequency, _) = (-40..=40)
            .map(|offset| center * (step * f64::from(offset)).exp2())
            .map(|frequency| (frequency, magnitude_db(response, frequency, rate_hz)))
            .enumerate()
            .map(|(index, (frequency, db))| (index, frequency, db))
            .max_by(|a, b| a.2.total_cmp(&b.2))
            .unwrap();
        assert!(
            (1..80).contains(&index),
            "peak at the edge near {center} Hz"
        );
        frequency
    };
    let coarse = loudest(around_hz, 1.0 / 128.0);
    loudest(coarse, 1.0 / 8192.0)
}

fn sine(frequency_hz: f64, amplitude: f64, frames: usize, rate_hz: f32) -> Vec<f32> {
    (0..frames)
        .map(|n| {
            (amplitude
                * (std::f64::consts::TAU * frequency_hz * n as f64 / f64::from(rate_hz)).sin())
                as f32
        })
        .collect()
}

fn harmonic_db(signal: &[f32], frequency_hz: f64, rate_hz: f32) -> f64 {
    let response: Vec<f64> = signal.iter().map(|&x| f64::from(x)).collect();
    magnitude_db(&response, frequency_hz, rate_hz)
}

fn cutoff_at(position: f64) -> f32 {
    (PEAK_LAW.0 * PEAK_LAW.1.powf(position)) as f32
}

fn peak_ratio(cutoff_hz: f32, resonance: f32, rate_hz: f32) -> f64 {
    let response = impulse_response(
        settings(Tap::LowPass24, cutoff_hz, resonance),
        rate_hz as usize * 2,
        rate_hz,
    );
    peak_hz(&response, f64::from(cutoff_hz), rate_hz) / f64::from(cutoff_hz)
}

#[test]
fn the_resonant_peak_follows_the_measured_cutoff_law() {
    let measured = [
        (76.0f32, 75.5, 0.015),
        (205.9, 204.2, 0.015),
        (558.0, 557.9, 0.015),
        (1512.0, 1523.2, 0.015),
        (4097.1, 4267.0, 0.015),
        (11101.8, 12198.4, 0.03),
    ];
    for (cutoff_hz, peak_hz, tolerance) in measured {
        let found = peak_ratio(cutoff_hz, 1.0, RATE_HZ) * f64::from(cutoff_hz);
        assert!(
            (found / peak_hz - 1.0).abs() <= tolerance,
            "{cutoff_hz} Hz: {found} Hz against {peak_hz} Hz"
        );
    }
}

#[test]
fn the_resonant_peak_holds_its_place_across_rates_and_rises_at_the_threshold() {
    for rate_hz in [44_100.0f32, 48_000.0, 96_000.0] {
        for position in [0.2, 0.3, 0.4, 0.5] {
            let cutoff_hz = cutoff_at(position);
            let (moderate, edge) = (
                peak_ratio(cutoff_hz, 1.0, rate_hz),
                peak_ratio(cutoff_hz, 1.13, rate_hz),
            );
            assert!(
                (moderate - 1.0).abs() <= 0.015,
                "{rate_hz}: {cutoff_hz} Hz at 1.0 off by {moderate}"
            );
            assert!(
                (0.02..=0.045).contains(&(edge - moderate)),
                "{rate_hz}: {cutoff_hz} Hz edge {edge} against {moderate}"
            );
        }
    }
}

#[test]
fn the_pole_follows_the_pitch_law_and_holds_at_the_top() {
    assert!((pole(558.0, RATE_HZ) - 0.963_406_786_905).abs() <= 1e-11);
    assert!(pole(RATE_HZ * MAX_CUTOFF_RATIO, RATE_HZ) > (-PI).exp());
    assert!((pole(1e9, RATE_HZ) - (-PI).exp()).abs() <= 1e-12);
}

#[test]
fn slopes_match_each_tap() {
    let cutoff_hz = 500.0;
    let cases = [
        (Tap::LowPass24, 4000.0, 8000.0, -24.0, 1.0),
        (Tap::LowPass12, 4000.0, 8000.0, -12.0, 1.0),
        (Tap::BandPass12, 4000.0, 8000.0, -6.0, 1.0),
        (Tap::BandPass12, 30.0, 60.0, 6.0, 0.5),
        (Tap::BandPass24, 4000.0, 8000.0, -12.0, 1.5),
        (Tap::BandPass24, 30.0, 60.0, 12.0, 0.5),
        (Tap::HighPass12, 30.0, 60.0, 6.0, 0.5),
    ];
    for (tap, low_hz, high_hz, slope_db, tolerance) in cases {
        let response = impulse_response(settings(tap, cutoff_hz, 0.0), 48_000, RATE_HZ);
        let measured =
            magnitude_db(&response, high_hz, RATE_HZ) - magnitude_db(&response, low_hz, RATE_HZ);
        assert!(
            (measured - slope_db).abs() <= tolerance,
            "{tap:?} {low_hz}–{high_hz} Hz: {measured} dB/oct"
        );
    }
}

#[test]
fn the_three_pole_high_pass_leaks_a_first_order_term_that_falls_with_the_sample_period() {
    let leak = |rate_hz: f32| {
        let response = impulse_response(
            settings(Tap::HighPass24, cutoff_at(0.584), 0.0),
            rate_hz as usize,
            rate_hz,
        );
        magnitude_db(&response, 27.5, rate_hz)
    };
    let (at_48, at_96) = (leak(48_000.0), leak(96_000.0));
    assert!(
        (at_48 - at_96 - 5.5).abs() <= 0.3,
        "48 kHz {at_48} dB, 96 kHz {at_96} dB"
    );
    let response = impulse_response(
        settings(Tap::HighPass24, cutoff_at(0.584), 0.0),
        48_000,
        RATE_HZ,
    );
    let floor = magnitude_db(&response, 27.5, RATE_HZ);
    let slope = magnitude_db(&response, 55.0, RATE_HZ) - floor;
    assert!((floor + 58.5).abs() <= 0.5, "{floor} dB at 27.5 Hz");
    assert!((slope - 6.0).abs() <= 0.2, "{slope} dB/oct below cutoff");
}

#[test]
fn drive_sets_the_small_signal_gain_from_its_design_points() {
    for (drive, expected_db) in [
        (0.0f32, 0.0),
        (0.25, 9.7),
        (0.5, 11.6),
        (0.625, 11.95),
        (1.0, 12.7),
    ] {
        let mut ladder = Ladder::new(RATE_HZ).unwrap();
        let low = Settings {
            drive,
            ..settings(Tap::LowPass24, 8000.0, 0.0)
        };
        let input = sine(50.0, 1e-4, 48_000, RATE_HZ);
        let output: Vec<f32> = input.iter().map(|&x| ladder.process(x, low)).collect();
        let gain_db = harmonic_db(&output[24_000..], 50.0, RATE_HZ)
            - harmonic_db(&input[24_000..], 50.0, RATE_HZ);
        assert!(
            (gain_db - expected_db).abs() <= 0.05,
            "drive {drive}: {gain_db} dB"
        );
    }
}

#[test]
fn saturation_adds_odd_harmonics_only_and_the_warm_kernel_adds_more_near_cutoff() {
    let input = sine(110.0, 0.05, 48_000, RATE_HZ);
    let third = |warm: bool| {
        let mut ladder = Ladder::new(RATE_HZ).unwrap();
        let driven = Settings {
            drive: 1.0,
            warm,
            ..settings(Tap::LowPass24, 440.0, 0.0)
        };
        let output: Vec<f32> = input.iter().map(|&x| ladder.process(x, driven)).collect();
        let tail = &output[24_000..];
        let fundamental = harmonic_db(tail, 110.0, RATE_HZ);
        let second = harmonic_db(tail, 220.0, RATE_HZ) - fundamental;
        assert!(second <= -90.0, "warm {warm}: H2 {second} dB");
        harmonic_db(tail, 330.0, RATE_HZ) - fundamental
    };
    let (normal, warm) = (third(false), third(true));
    assert!(normal > -80.0, "normal H3 {normal} dB");
    assert!(
        warm >= normal + 6.0,
        "normal H3 {normal} dB, warm {warm} dB"
    );
}

#[test]
fn resonance_self_oscillates_from_silence_just_above_its_threshold() {
    let run = |resonance: f32| {
        let mut ladder = Ladder::new(RATE_HZ).unwrap();
        let ringing = settings(Tap::LowPass24, 1000.0, resonance);
        let output: Vec<f32> = (0..96_000).map(|_| ladder.process(0.0, ringing)).collect();
        output[48_000..]
            .iter()
            .fold(0.0f32, |peak, x| peak.max(x.abs()))
    };
    assert!(run(1.12) <= 1e-12, "1.12: {}", run(1.12));
    assert!(run(1.2) >= 0.1, "1.2: {}", run(1.2));
}

#[test]
fn the_limit_cycle_runs_near_the_cutoff_and_grows_with_resonance() {
    let cycle = |resonance: f32| {
        let mut ladder = Ladder::new(RATE_HZ).unwrap();
        let ringing = settings(Tap::LowPass24, 1000.0, resonance);
        let output: Vec<f32> = (0..96_000).map(|_| ladder.process(0.0, ringing)).collect();
        let tail = &output[48_000..];
        let crossings = tail
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count();
        let rms =
            (tail.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / tail.len() as f64).sqrt();
        (crossings as f64, rms)
    };
    let (frequency, quiet) = cycle(1.2);
    let (_, loud) = cycle(2.0);
    assert!((frequency / 1000.0 - 1.0).abs() <= 0.05, "{frequency} Hz");
    assert!(loud > quiet * 2.0, "{quiet} vs {loud}");
}

#[test]
fn resonance_below_the_threshold_rings_down_at_its_design_rate() {
    let decay_db = |resonance: f32| {
        let response = impulse_response(
            settings(Tap::LowPass24, cutoff_at(0.4), resonance),
            14_400,
            RATE_HZ,
        );
        let energy =
            |range: std::ops::Range<usize>| response[range].iter().map(|x| x * x).sum::<f64>();
        20.0 * (energy(480..2880) / energy(2880..5280)).log10()
    };
    for (resonance, per_tenth_db) in [(1.0f32, 100.0), (1.05, 66.0), (1.1, 30.0)] {
        let measured = decay_db(resonance);
        assert!(
            (measured / per_tenth_db - 1.0).abs() <= 0.1,
            "{resonance}: {measured} dB per 0.1 s"
        );
    }
}

#[test]
fn keytracking_moves_the_cutoff_an_octave_per_twelve_notes() {
    assert_eq!(tracked_cutoff_hz(440.0, 1.0, KEY_PIVOT), 440.0);
    assert!((tracked_cutoff_hz(440.0, 1.0, KEY_PIVOT + 12.0) - 880.0).abs() <= 1e-3);
    assert!((tracked_cutoff_hz(440.0, 0.5, KEY_PIVOT + 24.0) - 880.0).abs() <= 1e-3);
    assert_eq!(tracked_cutoff_hz(440.0, 0.0, 100.0), 440.0);
}

#[test]
fn cutoff_clamps_to_its_range_and_bad_values_stay_finite() {
    assert!(Ladder::new(f32::NAN).is_none());
    assert!(Ladder::new(19.0).is_none());
    let mut ladder = Ladder::new(RATE_HZ).unwrap();
    ladder.process(0.0, settings(Tap::LowPass24, 1e9, 0.0));
    assert_eq!(ladder.resonant_cutoff_hz(), RATE_HZ * MAX_CUTOFF_RATIO);
    ladder.process(0.0, settings(Tap::LowPass24, 0.0, 0.0));
    assert_eq!(ladder.resonant_cutoff_hz(), MIN_CUTOFF_HZ);
    let broken = Settings {
        cutoff_hz: f32::NAN,
        resonance: f32::NAN,
        drive: f32::INFINITY,
        warm: true,
        tap: Tap::HighPass24,
    };
    for input in [0.5, f32::NAN, f32::INFINITY, -1.0, 3e38, -3e38] {
        assert!(ladder.process(input, broken).is_finite());
    }
}

#[test]
fn reset_clears_the_stages() {
    let ringing = settings(Tap::BandPass24, 700.0, 1.05);
    let input = sine(220.0, 0.5, 4800, RATE_HZ);
    let mut ladder = Ladder::new(RATE_HZ).unwrap();
    let first: Vec<f32> = input.iter().map(|&x| ladder.process(x, ringing)).collect();
    ladder.reset();
    let second: Vec<f32> = input.iter().map(|&x| ladder.process(x, ringing)).collect();
    assert_eq!(first, second);
}

#[test]
fn the_saturator_is_odd_peaks_at_two_and_folds_back_beyond() {
    assert_eq!(saturate(2.0), 1.0);
    assert_eq!(saturate(-2.0), -1.0);
    assert!(saturate(1.9) < 1.0 && saturate(2.1) < 1.0);
    assert!(saturate(4.0) < saturate(2.0));
    let dc = |level: f32| {
        let mut ladder = Ladder::new(RATE_HZ).unwrap();
        let held = Settings {
            drive: 1.0,
            ..settings(Tap::LowPass24, 1000.0, 0.0)
        };
        (0..4800)
            .map(|_| ladder.process(level, held))
            .last()
            .unwrap()
    };
    assert!(dc(2.0) < dc(0.46), "{} vs {}", dc(2.0), dc(0.46));
}

#[test]
fn the_three_pole_high_pass_passband_scales_with_drive() {
    for drive in [0.0f32, 0.5, 1.0] {
        let driven = Settings {
            drive,
            ..settings(Tap::HighPass24, 50.0, 0.0)
        };
        let response = impulse_response(driven, 48_000, RATE_HZ);
        let gain = drive_gain(drive);
        let expected = 20.0 * (2.5 * gain / (4.0 + gain)).log10();
        let measured = magnitude_db(&response, 8000.0, RATE_HZ);
        assert!(
            (measured - expected).abs() <= 0.1,
            "drive {drive}: {measured} dB vs {expected}"
        );
    }
}

#[test]
fn the_warm_kernel_also_oscillates_near_the_cutoff_just_above_threshold() {
    let mut ladder = Ladder::new(RATE_HZ).unwrap();
    let ringing = Settings {
        warm: true,
        ..settings(Tap::LowPass24, 1000.0, 1.2)
    };
    let output: Vec<f32> = (0..96_000).map(|_| ladder.process(0.0, ringing)).collect();
    let tail = &output[48_000..];
    let crossings = tail
        .windows(2)
        .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
        .count() as f64;
    assert!((crossings / 1000.0 - 1.0).abs() <= 0.05, "{crossings} Hz");
}
