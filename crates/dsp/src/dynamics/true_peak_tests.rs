use super::*;
use std::f64::consts::{FRAC_PI_4, TAU};

fn sine(frequency_hz: f64, phase: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|n| (TAU * frequency_hz * n as f64 / 48_000.0 + phase).sin() as f32)
        .collect()
}

fn settled_peak(input: &[f32]) -> f32 {
    let mut meter = TruePeak::new();
    input
        .iter()
        .enumerate()
        .map(|(n, &x)| (n, meter.process(x)))
        .filter(|&(n, _)| n >= 2 * TAPS)
        .fold(0.0, |peak, (_, value)| peak.max(value))
}

fn db(amplitude: f32) -> f32 {
    20.0 * amplitude.log10()
}

#[test]
fn a_quarter_rate_sine_between_samples_reads_its_true_amplitude() {
    let input = sine(12_000.0, FRAC_PI_4, 480);
    let sample_peak = input.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
    assert!((db(sample_peak) + 3.01).abs() < 0.01);
    assert!(db(settled_peak(&input)).abs() < 0.3);
}

#[test]
fn low_frequency_sines_read_their_sample_peak_within_the_filter_ripple() {
    for frequency_hz in [100.0, 997.0, 5_000.0] {
        let peak = db(settled_peak(&sine(frequency_hz, 0.3, 9_600)));
        assert!(peak.abs() < 0.2, "{frequency_hz} Hz: {peak} dB");
    }
}

#[test]
fn dc_settles_on_the_largest_phase_sum() {
    let peak = settled_peak(&[1.0; 64]);
    let largest: f64 = FIRST.iter().sum();
    assert!((f64::from(peak) - largest).abs() < 1e-6);
}

#[test]
fn an_impulse_peaks_at_the_reported_latency() {
    let mut meter = TruePeak::new();
    let readings: Vec<f32> = (0..32)
        .map(|n| meter.process(if n == 0 { 1.0 } else { 0.0 }))
        .collect();
    let peak_index = (0..readings.len())
        .max_by(|&a, &b| readings[a].total_cmp(&readings[b]))
        .unwrap();
    assert_eq!(peak_index, TruePeak::LATENCY_SAMPLES);
}

#[test]
fn non_finite_input_counts_as_silence_and_reset_clears_history() {
    let mut meter = TruePeak::new();
    assert_eq!(meter.process(f32::NAN), 0.0);
    assert_eq!(meter.process(f32::INFINITY), 0.0);
    meter.process(1.0);
    meter.reset();
    assert_eq!(meter.process(0.0), 0.0);
}
