use super::*;

#[test]
fn hard_knee_passes_below_and_divides_the_overshoot_above() {
    let computer = GainComputer::new(-20.0, 4.0, 0.0).unwrap();
    assert_eq!(computer.output_db(-30.0), -30.0);
    assert_eq!(computer.output_db(-20.0), -20.0);
    assert_eq!(computer.output_db(0.0), -15.0);
    assert_eq!(computer.gain_db(0.0), -15.0);
}

#[test]
fn soft_knee_is_continuous_and_meets_the_lines_at_its_edges() {
    let computer = GainComputer::new(-12.0, 3.0, 6.0).unwrap();
    assert!((computer.output_db(-15.0) - -15.0).abs() < 1e-6);
    assert!((computer.output_db(-9.0) - (-12.0 + 3.0 / 3.0)).abs() < 1e-6);
    let at_threshold = -12.0 + (1.0 / 3.0 - 1.0) * 6.0 / 8.0;
    assert!((computer.output_db(-12.0) - at_threshold).abs() < 1e-6);
    let mut previous = computer.output_db(-40.0);
    for step in 1..=800 {
        let input = -40.0 + step as f32 * 0.05;
        let output = computer.output_db(input);
        assert!(output >= previous && output - previous <= 0.05 + 1e-5);
        previous = output;
    }
}

#[test]
fn infinite_ratio_limits_at_the_threshold() {
    let computer = GainComputer::new(-1.0, f32::INFINITY, 0.0).unwrap();
    assert_eq!(computer.output_db(6.0), -1.0);
    assert_eq!(computer.gain_db(6.0), -7.0);
}

#[test]
fn silence_and_nan_get_unity_gain_and_invalid_settings_are_rejected() {
    let computer = GainComputer::new(-20.0, 2.0, 4.0).unwrap();
    assert_eq!(computer.gain_db(f32::NEG_INFINITY), 0.0);
    assert_eq!(computer.gain_db(f32::NAN), 0.0);
    for (threshold, ratio, knee) in [
        (f32::NAN, 2.0, 0.0),
        (-20.0, 0.5, 0.0),
        (-20.0, f32::NAN, 0.0),
        (-20.0, 2.0, -1.0),
        (-20.0, 2.0, f32::INFINITY),
    ] {
        assert!(GainComputer::new(threshold, ratio, knee).is_none());
    }
}

#[test]
fn infinite_input_gets_full_reduction_instead_of_nan() {
    let limiter = GainComputer::new(-1.0, f32::INFINITY, 2.0).unwrap();
    assert_eq!(limiter.gain_db(f32::INFINITY), f32::NEG_INFINITY);
    assert_eq!(limiter.output_db(f32::INFINITY), -1.0);
    let compressor = GainComputer::new(-1.0, 4.0, 0.0).unwrap();
    assert_eq!(compressor.gain_db(f32::INFINITY), f32::NEG_INFINITY);
}

#[test]
fn reduction_above_the_knee_is_exact_in_float32() {
    let computer = GainComputer::new(-20.0, 4.0, 0.0).unwrap();
    assert_eq!(computer.gain_db(1000.0), -0.75 * 1020.0);
}
