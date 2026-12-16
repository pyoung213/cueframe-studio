use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;
const SETTLE: usize = 1024;
const WINDOW: usize = 4800;

fn controls(drive_db: f32, tilt_db: f32, mix: f32) -> Controls {
    Controls {
        drive_db,
        tilt_db,
        mix,
        output_db: 0.0,
    }
}

fn tone(frequency_hz: f64, amplitude: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|n| (amplitude * (TAU * frequency_hz * n as f64 / f64::from(RATE_HZ)).sin()) as f32)
        .collect()
}

fn render(saturator: &mut Saturator, input: &[f32], controls: Controls) -> Vec<f32> {
    input
        .iter()
        .map(|&x| saturator.process(x, controls))
        .collect()
}

fn steady(output: &[f32]) -> &[f32] {
    &output[SETTLE..SETTLE + WINDOW]
}

fn power_at(samples: &[f32], frequency_hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &x) in samples.iter().enumerate() {
        let phase = TAU * frequency_hz * n as f64 / f64::from(RATE_HZ);
        re += f64::from(x) * phase.cos();
        im -= f64::from(x) * phase.sin();
    }
    let scale = 2.0 / samples.len() as f64;
    (re * scale).powi(2) + (im * scale).powi(2)
}

fn gain_db(curve: Curve, factor: usize, tilt_db: f32, frequency_hz: f64) -> f64 {
    let amplitude = 1e-3;
    let mut saturator = Saturator::new(curve, factor, RATE_HZ).unwrap();
    let input = tone(frequency_hz, amplitude, SETTLE + WINDOW);
    let output = render(&mut saturator, &input, controls(0.0, tilt_db, 1.0));
    10.0 * (power_at(steady(&output), frequency_hz) / (amplitude * amplitude)).log10()
}

fn alias_power_db(factor: usize) -> f64 {
    let fundamental_hz = 5000.0;
    let mut saturator = Saturator::new(Curve::HardClip, factor, RATE_HZ).unwrap();
    let input = tone(fundamental_hz, 0.9, SETTLE + WINDOW);
    let output = render(&mut saturator, &input, controls(18.0, 0.0, 1.0));
    let window = steady(&output);
    let folded: f64 = (1..20)
        .filter(|k| k % 5 != 0)
        .map(|k| power_at(window, 1000.0 * f64::from(k)))
        .sum();
    10.0 * (folded / power_at(window, fundamental_hz)).log10()
}

#[test]
fn latency_matches_the_oversampler_and_unsupported_factors_are_rejected() {
    for (factor, latency) in [(1, 0), (2, 47), (4, 56), (8, 60)] {
        let saturator = Saturator::new(Curve::Tanh, factor, RATE_HZ).unwrap();
        assert_eq!(saturator.latency(), latency);
    }
    assert!(Saturator::new(Curve::Tanh, 3, RATE_HZ).is_none());
    let mut saturator = Saturator::new(Curve::Tanh, 2, RATE_HZ).unwrap();
    assert!(!saturator.set_factor(16));
    assert_eq!(saturator.latency(), 47);
    assert!(saturator.set_factor(8));
    assert_eq!(saturator.latency(), 60);
}

#[test]
fn zero_mix_returns_the_input_delayed_by_the_latency_bit_for_bit() {
    for factor in FACTORS {
        let mut saturator = Saturator::new(Curve::HardClip, factor, RATE_HZ).unwrap();
        let input = tone(997.0, 0.8, 512);
        let output = render(&mut saturator, &input, controls(24.0, 6.0, 0.0));
        let latency = saturator.latency();
        assert!(output[..latency].iter().all(|&x| x == 0.0));
        assert_eq!(
            output[latency..]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
            input[..512 - latency]
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn quiet_signals_pass_at_unity_through_every_curve_and_factor() {
    for curve in [
        Curve::Tanh,
        Curve::SoftClip,
        Curve::HardClip,
        Curve::BiasedTanh { bias: 0.4 },
    ] {
        for factor in [2, 4, 8] {
            let slope_db = match curve {
                Curve::SoftClip => 20.0 * 1.5_f64.log10(),
                Curve::BiasedTanh { bias } => 20.0 * (1.0 - bias.tanh().powi(2)).log10(),
                _ => 0.0,
            };
            let measured = gain_db(curve, factor, 0.0, 1000.0);
            assert!(
                (measured - slope_db).abs() < 0.01,
                "{curve:?} at {factor}x: {measured} dB, expected {slope_db}"
            );
        }
    }
}

#[test]
fn tilt_pivots_at_one_kilohertz_and_splits_its_gain_between_the_ends() {
    for tilt_db in [-6.0, 4.5, 12.0] {
        let low = gain_db(Curve::Tanh, 8, tilt_db, 40.0);
        let pivot = gain_db(Curve::Tanh, 8, tilt_db, 1000.0);
        let high = gain_db(Curve::Tanh, 8, tilt_db, 16000.0);
        let half = f64::from(tilt_db) / 2.0;
        assert!((low + half).abs() < 0.05, "{tilt_db}: low {low}");
        assert!(pivot.abs() < 0.01, "{tilt_db}: pivot {pivot}");
        assert!((high - half).abs() < 0.15, "{tilt_db}: high {high}");
    }
}

#[test]
fn symmetric_curves_add_no_even_harmonics_and_the_biased_curve_does() {
    let second_db = |curve| {
        let mut saturator = Saturator::new(curve, 4, RATE_HZ).unwrap();
        let input = tone(1000.0, 0.5, SETTLE + WINDOW);
        let output = render(&mut saturator, &input, controls(12.0, 0.0, 1.0));
        let window = steady(&output);
        10.0 * (power_at(window, 2000.0) / power_at(window, 1000.0)).log10()
    };
    assert!(second_db(Curve::Tanh) < -100.0);
    assert!(second_db(Curve::BiasedTanh { bias: 0.4 }) > -30.0);
}

#[test]
fn oversampling_lowers_folded_harmonics_of_a_driven_hard_clip() {
    let [one, two, four, eight] = FACTORS.map(alias_power_db);
    assert!(two < one - 20.0, "1x {one} dB, 2x {two} dB");
    assert!(four < two - 6.0, "2x {two} dB, 4x {four} dB");
    assert!(eight < four - 12.0, "4x {four} dB, 8x {eight} dB");
}

#[test]
fn output_trim_scales_the_mixed_signal() {
    let input = tone(440.0, 0.25, 600);
    let mut reference = Saturator::new(Curve::Tanh, 2, RATE_HZ).unwrap();
    let mut trimmed = Saturator::new(Curve::Tanh, 2, RATE_HZ).unwrap();
    let base = render(&mut reference, &input, controls(6.0, 3.0, 0.5));
    let mut louder = controls(6.0, 3.0, 0.5);
    louder.output_db = -6.0;
    let scaled = render(&mut trimmed, &input, louder);
    let gain = db_to_gain(-6.0);
    for (a, b) in base.iter().zip(&scaled) {
        assert!((a * gain - b).abs() <= 2.0 * f32::EPSILON);
    }
}

#[test]
fn reset_clears_the_history() {
    let input = tone(220.0, 0.7, 300);
    let mut used = Saturator::new(Curve::SoftClip, 4, RATE_HZ).unwrap();
    render(&mut used, &input, controls(12.0, 6.0, 0.7));
    used.reset();
    let mut fresh = Saturator::new(Curve::SoftClip, 4, RATE_HZ).unwrap();
    assert_eq!(
        render(&mut used, &input, controls(12.0, 6.0, 0.7)),
        render(&mut fresh, &input, controls(12.0, 6.0, 0.7))
    );
}

#[test]
fn the_asymmetric_curve_leaves_no_dc_offset_after_settling() {
    let mut saturator = Saturator::new(Curve::BiasedTanh { bias: 0.4 }, 2, RATE_HZ).unwrap();
    let input = tone(1000.0, 0.5, 4 * 48_000);
    let output = render(&mut saturator, &input, controls(24.0, 0.0, 1.0));
    let tail = &output[output.len() - WINDOW..];
    let mean = tail.iter().map(|&x| f64::from(x)).sum::<f64>() / tail.len() as f64;
    assert!(mean.abs() < 1e-4, "mean {mean}");
}

#[test]
fn a_one_kilohertz_tone_peaks_within_three_percent_of_the_static_transfer() {
    for (curve, drive_db, mix, output_db) in [
        (Curve::Tanh, 12.0, 1.0, 0.0),
        (Curve::SoftClip, 6.0, 0.5, -3.0),
        (Curve::HardClip, 18.0, 1.0, 6.0),
    ] {
        let controls = Controls {
            drive_db,
            tilt_db: 0.0,
            mix,
            output_db,
        };
        let mut saturator = Saturator::new(curve, 4, RATE_HZ).unwrap();
        let input = tone(1000.0, 0.5, SETTLE + WINDOW);
        let output = render(&mut saturator, &input, controls);
        let peak = steady(&output).iter().fold(0.0_f32, |peak, x| peak.max(*x));
        let expected = transfer(curve, controls, 0.5);
        assert!(
            (peak - expected).abs() < 0.03 * expected,
            "{curve:?}: {peak} vs {expected}"
        );
    }
}
