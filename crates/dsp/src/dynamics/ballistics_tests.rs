use super::*;
use std::f64::consts::{E, TAU};

const RATE_HZ: f32 = 48_000.0;

#[test]
fn coefficients_follow_the_time_constant_and_reject_invalid_times() {
    let c = coefficient(10.0, RATE_HZ).unwrap();
    assert!((c - (-1.0_f64 / 480.0).exp()).abs() < 1e-15);
    assert_eq!(coefficient(0.0, RATE_HZ), Some(0.0));
    for (time_ms, rate_hz) in [
        (-1.0, RATE_HZ),
        (f32::NAN, RATE_HZ),
        (5.0, 0.0),
        (5.0, f32::INFINITY),
    ] {
        assert!(coefficient(time_ms, rate_hz).is_none());
    }
}

#[test]
fn attack_reaches_one_minus_one_over_e_after_its_time_constant() {
    let mut ballistics = Ballistics::new(5.0, 100.0, RATE_HZ).unwrap();
    let mut level = 0.0;
    for _ in 0..240 {
        level = ballistics.process(1.0);
    }
    assert!((f64::from(level) - (1.0 - E.recip())).abs() < 1e-6);
}

#[test]
fn release_falls_to_one_over_e_after_its_time_constant() {
    let mut ballistics = Ballistics::new(5.0, 100.0, RATE_HZ).unwrap();
    ballistics.reset(1.0);
    let mut level = 1.0;
    for _ in 0..4_800 {
        level = ballistics.process(0.0);
    }
    assert!((f64::from(level) - E.recip()).abs() < 1e-6);
}

#[test]
fn zero_times_follow_the_input_and_invalid_updates_keep_the_old_times() {
    let mut ballistics = Ballistics::new(0.0, 0.0, RATE_HZ).unwrap();
    assert_eq!(ballistics.process(0.75), 0.75);
    assert_eq!(ballistics.process(0.25), 0.25);
    assert!(!ballistics.set_times(f32::NAN, 1.0, RATE_HZ));
    assert_eq!(ballistics.process(0.5), 0.5);
}

#[test]
fn peak_detector_holds_a_sine_crest_with_slow_release() {
    let mut detector = PeakDetector::new(0.0, 1_000.0, RATE_HZ).unwrap();
    let mut level = 0.0;
    for n in 0..4_800 {
        level = detector.process(-(TAU * 100.0 * f64::from(n) / 48_000.0).sin() as f32 * 0.5);
    }
    assert!((level - 0.5).abs() < 0.5 * 0.01);
}

#[test]
fn rms_detector_settles_on_amplitude_over_root_two() {
    let mut detector = RmsDetector::new(50.0, RATE_HZ).unwrap();
    assert!(detector.set_time_constant(50.0, RATE_HZ));
    let mut level = 0.0;
    for n in 0..48_000 {
        level = detector.process((TAU * 1_000.0 * f64::from(n) / 48_000.0).sin() as f32 * 0.8);
    }
    let expected = 0.8 / 2.0_f32.sqrt();
    assert!((level - expected).abs() < expected * 1e-3, "{level}");
    detector.reset();
    assert_eq!(detector.process(0.0), 0.0);
}

#[test]
fn subnormal_state_is_flushed_to_zero() {
    let mut ballistics = Ballistics::new(0.0, 1.0, RATE_HZ).unwrap();
    ballistics.process(1e-30);
    let mut level = 1e-30;
    for _ in 0..10_000 {
        level = ballistics.process(0.0);
    }
    assert_eq!(level, 0.0);
}

#[test]
fn non_finite_samples_count_as_silence_and_do_not_latch() {
    let mut peak = PeakDetector::new(0.0, 10.0, RATE_HZ).unwrap();
    let mut rms = RmsDetector::new(10.0, RATE_HZ).unwrap();
    for x in [0.5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(peak.process(x).is_finite());
        assert!(rms.process(x).is_finite());
    }
    assert_eq!(
        PeakDetector::new(0.0, 0.0, RATE_HZ)
            .unwrap()
            .process(f32::NAN),
        0.0
    );
    let mut ballistics = Ballistics::new(1.0, 1.0, RATE_HZ).unwrap();
    ballistics.reset(f32::INFINITY);
    assert_eq!(ballistics.process(0.0), 0.0);
}
