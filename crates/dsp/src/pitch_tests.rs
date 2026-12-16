use super::*;
use crate::oscillator::WhiteNoise;
use std::f64::consts::TAU;

const RATE: f64 = 48_000.0;
const LAGS: RangeInclusive<usize> = 24..=1_600;

fn sine(frequency_hz: f64, amplitude: f64, count: usize, rate: f64) -> Vec<f32> {
    (0..count)
        .map(|index| (amplitude * (TAU * frequency_hz * index as f64 / rate).sin()) as f32)
        .collect()
}

fn partials(fundamental_hz: f64, amplitudes: &[(f64, f64)]) -> Vec<f32> {
    let rendered: Vec<Vec<f32>> = amplitudes
        .iter()
        .map(|&(harmonic, amplitude)| sine(fundamental_hz * harmonic, amplitude, 8_192, RATE))
        .collect();
    (0..8_192)
        .map(|index| rendered.iter().map(|partial| partial[index]).sum())
        .collect()
}

fn estimator(window: usize) -> PitchEstimator {
    PitchEstimator::new(window).unwrap()
}

#[test]
fn pure_tones_read_their_period() {
    for frequency_hz in [30.0, 110.0, 440.0, 1_000.0, 1_975.0] {
        let tone = sine(frequency_hz, 0.5, 8_192, RATE);
        let period = estimator(8_192).period_frames(&tone, LAGS).unwrap();
        let expected = RATE / frequency_hz;
        assert!(
            (period - expected).abs() / expected < 1e-3,
            "{frequency_hz}: {period}"
        );
    }
}

#[test]
fn a_harmonic_tone_reads_the_fundamental_not_a_harmonic() {
    let tone = partials(110.0, &[(1.0, 0.3), (2.0, 0.5), (3.0, 0.35), (4.0, 0.2)]);
    let period = estimator(8_192).period_frames(&tone, LAGS).unwrap();
    assert!((period - RATE / 110.0).abs() < 0.5, "{period}");
}

#[test]
fn noise_and_silence_have_no_pitch_and_windows_must_be_powers_of_two() {
    let mut white = WhiteNoise::new(7);
    let noise: Vec<f32> = (0..8_192).map(|_| white.process()).collect();
    let mut estimator = estimator(8_192);
    assert_eq!(estimator.period_frames(&noise, LAGS), None);
    assert_eq!(estimator.period_frames(&[0.0; 8_192], LAGS), None);
    assert_eq!(estimator.period_frames(&[0.0, 1.0], LAGS), None);
    assert!(PitchEstimator::new(1_000).is_none());
    assert!(PitchEstimator::new(8).is_none());
    assert!(PitchEstimator::new(MAXIMUM_WINDOW_FRAMES * 2).is_none());
}

#[test]
fn tones_above_the_lag_range_are_rejected_rather_than_read_as_a_subharmonic() {
    let tone = sine(3_000.0, 0.5, 8_192, RATE);
    assert_eq!(estimator(8_192).period_frames(&tone, LAGS), None);
}

#[test]
fn lag_ranges_must_leave_room_for_interpolation() {
    let tone = sine(4_000.0, 0.5, 64, RATE);
    let mut estimator = estimator(64);
    assert!(estimator.period_frames(&tone, 2..=61).is_some());
    assert_eq!(estimator.period_frames(&tone, 2..=62), None);
    assert_eq!(estimator.period_frames(&tone, 0..=20), None);
}

#[test]
fn short_periods_are_resolved_between_lags() {
    let mut estimator = estimator(1_024);
    let tone = sine(8_000.0 / 4.5, 0.5, 1_024, 8_000.0);
    let period = estimator.period_frames(&tone, 3..=268).unwrap();
    assert!((period - 4.5).abs() < 0.05, "{period}");
    let too_high = sine(3_200.0, 0.5, 1_024, 8_000.0);
    if let Some(period) = estimator.period_frames(&too_high, 3..=268) {
        assert!((period - 2.5).abs() < 0.05, "{period}");
    }
}

#[test]
fn a_dc_offset_does_not_hide_the_pitch() {
    let mut estimator = estimator(8_192);
    let offset: Vec<f32> = sine(440.0, 0.25, 8_192, RATE)
        .into_iter()
        .map(|x| x + 0.5)
        .collect();
    let period = estimator.period_frames(&offset, LAGS).unwrap();
    assert!((period - RATE / 440.0).abs() < 0.1, "{period}");
    let faint: Vec<f32> = sine(440.0, 0.000_01, 8_192, RATE)
        .into_iter()
        .map(|x| x + 0.7)
        .collect();
    let period = estimator.period_frames(&faint, LAGS).unwrap();
    assert!((period - RATE / 440.0).abs() < 0.5, "{period}");
}

#[test]
fn tones_near_nyquist_read_their_own_period() {
    for period_frames in [3.5, 4.4, 5.3] {
        let tone = sine(RATE / period_frames, 0.5, 8_192, RATE);
        let mut estimator = estimator(8_192);
        assert_eq!(estimator.period_frames(&tone, LAGS), None);
        let period = estimator.period_frames(&tone, 2..=1_600).unwrap();
        assert!(
            (period - period_frames).abs() < 0.01,
            "{period_frames}: {period}"
        );
    }
}

#[test]
fn harmonic_rich_tones_just_above_the_range_are_not_read_an_octave_low() {
    let harmonics: Vec<(f64, f64)> = (1..=10).map(|n| (f64::from(n), 0.08)).collect();
    let tone = partials(RATE / 23.5, &harmonics);
    let mut estimator = estimator(8_192);
    let period = estimator.period_frames(&tone, 23..=1_600).unwrap();
    assert!((period - 23.5).abs() < 0.05, "{period}");
    assert_eq!(estimator.period_frames(&tone, 25..=1_600), None);
}

#[test]
fn harmonic_rich_tones_in_range_read_their_fundamental() {
    let harmonics: Vec<(f64, f64)> = (1..=25).map(|n| (f64::from(n), 0.03)).collect();
    let tone = partials(RATE / 60.5, &harmonics);
    let period = estimator(8_192).period_frames(&tone, LAGS).unwrap();
    assert!((period - 60.5).abs() < 0.05, "{period}");
}

#[test]
fn sparse_harmonic_tones_are_checked_at_half_their_lag() {
    let tone = partials(RATE / 23.5, &[(1.0, 0.1), (6.0, 0.2), (7.0, 0.2)]);
    assert_eq!(estimator(8_192).period_frames(&tone, 25..=1_600), None);
}

#[test]
fn the_trigger_finds_every_armed_rising_crossing_in_range() {
    let samples = [0.5, -0.5, 0.5, 0.02, -0.01, 0.01, -0.5, -0.2, 0.3, 0.6];
    assert_eq!(
        rising_crossings(&samples, 0..=9, 0.1).collect::<Vec<_>>(),
        [2, 8]
    );
    assert_eq!(
        rising_crossings(&samples, 0..=7, 0.1).collect::<Vec<_>>(),
        [2]
    );
    assert_eq!(rising_crossings(&samples, 3..=5, 0.1).count(), 0);
    assert_eq!(
        rising_crossings(&samples, 3..=5, 0.0).collect::<Vec<_>>(),
        [5]
    );
    assert_eq!(rising_crossings(&[], 0..=5, 0.0).count(), 0);
}

#[test]
fn a_constant_window_has_no_pitch() {
    let mut estimator = PitchEstimator::new(1_024).unwrap();
    for level in [0.0, 0.25, -1.0] {
        assert_eq!(estimator.period_frames(&[level; 1_024], 2..=500), None);
    }
}

fn every_crossing(samples: &[f32], hysteresis: f32) -> Vec<usize> {
    let mut armed = false;
    let mut found = Vec::new();
    for index in 0..samples.len() {
        if samples[index] <= -hysteresis {
            armed = true;
        }
        if armed && index >= 1 && samples[index - 1] < 0.0 && samples[index] >= 0.0 {
            found.push(index);
            armed = false;
        }
    }
    found
}

#[test]
fn a_search_window_inherits_the_armed_state_from_before_it() {
    let armed_before = [0.3, -0.5, -0.05, 0.2, -0.05, 0.4];
    assert_eq!(
        rising_crossings(&armed_before, 3..=5, 0.1).collect::<Vec<_>>(),
        [3]
    );
    let consumed_before = [-0.5, 0.2, -0.05, 0.3];
    assert_eq!(rising_crossings(&consumed_before, 2..=3, 0.1).count(), 0);
    let mut state = 0x9e37_79b9_u32;
    let samples: Vec<f32> = (0..2_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as f32 / u32::MAX as f32 - 0.5
        })
        .collect();
    for hysteresis in [0.0, 0.1, 0.3] {
        let all = every_crossing(&samples, hysteresis);
        for (lower, upper) in [(0, 1_999), (1, 50), (700, 900), (1_990, 2_500), (900, 800)] {
            let expected: Vec<usize> = all
                .iter()
                .copied()
                .filter(|&index| index >= lower.max(1) && index <= upper)
                .collect();
            let found: Vec<usize> = rising_crossings(&samples, lower..=upper, hysteresis).collect();
            assert_eq!(found, expected, "{hysteresis} {lower}..={upper}");
        }
    }
}

#[test]
fn spent_refinements_do_not_lock_onto_a_subharmonic() {
    let mut estimator = estimator(8_192);
    let fundamental_hz = RATE * 3.0 / 271.0;
    let tone = partials(
        fundamental_hz,
        &[(1.0, 0.6), (4.0, 1.0), (11.0, 1.0), (40.0, 1.0)],
    );
    let period = estimator.period_frames(&tone, LAGS).unwrap();
    assert!((period - 271.0 / 3.0).abs() < 0.05, "{period}");
}

#[test]
fn a_half_period_off_the_sampled_maxima_is_still_recovered() {
    let mut estimator = estimator(8_192);
    let tone = partials(RATE / 30.5, &[(1.0, 0.3), (7.0, 0.3), (15.0, 0.3)]);
    let period = estimator.period_frames(&tone, LAGS).unwrap();
    assert!((period - 30.5).abs() < 0.05, "{period}");
}

#[test]
fn a_third_period_off_the_sampled_maxima_is_still_recovered() {
    let mut estimator = estimator(8_192);
    let tone = partials(RATE * 3.0 / 151.0, &[(1.0, 0.6), (2.0, 1.0), (24.0, 1.0)]);
    let period = estimator.period_frames(&tone, LAGS).unwrap();
    assert!((period - 151.0 / 3.0).abs() < 0.05, "{period}");
}

#[test]
fn a_harmonic_series_inside_the_first_lobe_is_not_read_as_the_fundamental() {
    let mut estimator = estimator(8_192);
    let mut amplitudes = vec![(1.0, 0.3_f64.sqrt())];
    amplitudes.extend((1..=10).map(|step| (f64::from(step * 8), 0.07_f64.sqrt())));
    let tone = partials(200.0, &amplitudes);
    let period = estimator.period_frames(&tone, LAGS).unwrap();
    assert!((period - 240.0).abs() < 0.05, "{period}");
}

#[test]
fn a_secondary_peak_inside_a_lobe_does_not_shorten_the_period() {
    let mut estimator = estimator(8_192);
    let tone = partials(
        RATE / 288.0,
        &[(1.0, 0.32), (5.0, 1.0), (105.0, 0.86), (135.0, 0.42)],
    );
    let period = estimator.period_frames(&tone, LAGS).unwrap();
    assert!((period - 288.0).abs() < 0.05, "{period}");
}

#[test]
fn a_faint_fundamental_still_holds_its_period() {
    for period_frames in [271.0, 271.1] {
        let mut estimator = estimator(8_192);
        let tone = partials(
            RATE / period_frames,
            &[(1.0, 0.075), (3.0, 0.65), (135.0, 0.5), (129.0, 0.2)],
        );
        let period = estimator.period_frames(&tone, LAGS).unwrap();
        assert!(
            (period - period_frames).abs() < 0.2,
            "{period_frames}: {period}"
        );
    }
}

#[test]
fn spent_refinements_do_not_lock_onto_a_subharmonic_under_noise() {
    let mut estimator = estimator(8_192);
    let mut white = WhiteNoise::new(11);
    let tone: Vec<f32> = partials(
        RATE * 3.0 / 271.0,
        &[(1.0, 0.6), (4.0, 1.0), (11.0, 1.0), (40.0, 1.0)],
    )
    .into_iter()
    .map(|sample| sample + 0.1 * white.process())
    .collect();
    let period = estimator.period_frames(&tone, LAGS).unwrap();
    assert!((period - 271.0 / 3.0).abs() < 0.05, "{period}");
}
