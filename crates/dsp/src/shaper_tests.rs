use super::*;
use std::f64::consts::TAU;

const CURVES: [Curve; 4] = [
    Curve::Tanh,
    Curve::SoftClip,
    Curve::HardClip,
    Curve::BiasedTanh { bias: 0.4 },
];
const SAMPLE_RATE: f64 = 48_000.0;
const TONE_HZ: f64 = 5_000.0;
const FRAMES: usize = 4_800;

fn grid(from: f64, to: f64, step: f64) -> impl Iterator<Item = f64> {
    let count = ((to - from) / step).round() as usize;
    (0..=count).map(move |i| from + step * i as f64)
}

#[test]
fn each_antiderivative_differentiates_back_to_its_curve() {
    let h = 1e-6;
    for curve in CURVES {
        for x in grid(-6.0, 6.0, 0.01) {
            let slope = (curve.antiderivative(x + h) - curve.antiderivative(x - h)) / (2.0 * h);
            assert!(
                (slope - curve.shape(x)).abs() < 1e-6,
                "{curve:?} at {x}: {slope} vs {}",
                curve.shape(x)
            );
        }
    }
}

#[test]
fn curves_pass_through_the_origin_with_a_zero_antiderivative() {
    for curve in CURVES {
        assert_eq!(curve.shape(0.0), 0.0, "{curve:?}");
        assert_eq!(curve.antiderivative(0.0), 0.0, "{curve:?}");
    }
}

#[test]
fn symmetric_curves_are_odd_and_saturate_at_unity() {
    for curve in [Curve::Tanh, Curve::SoftClip, Curve::HardClip] {
        for x in grid(0.0, 20.0, 0.05) {
            assert_eq!(curve.shape(-x), -curve.shape(x), "{curve:?} at {x}");
            assert!(curve.shape(x) <= 1.0, "{curve:?} at {x}");
        }
        assert!((curve.shape(20.0) - 1.0).abs() < 1e-12, "{curve:?}");
    }
}

#[test]
fn a_bias_makes_the_tanh_asymmetric() {
    let biased = Curve::BiasedTanh { bias: 0.4 };
    let (up, down) = (biased.shape(3.0), -biased.shape(-3.0));
    assert!(
        up < down,
        "positive swing {up} should compress harder than {down}"
    );
}

#[test]
fn a_held_input_settles_on_the_static_curve() {
    for curve in CURVES {
        let mut shaper = AntialiasedShaper::new(curve);
        shaper.process(0.8);
        let settled = shaper.process(0.8);
        assert_eq!(settled, curve.shape(f64::from(0.8_f32)) as f32, "{curve:?}");
    }
}

#[test]
fn a_slow_ramp_follows_the_curve_at_the_half_sample_midpoint_away_from_kinks() {
    let kinks = [-1.0, 1.0];
    for curve in CURVES {
        let mut shaper = AntialiasedShaper::new(curve);
        let mut previous = 0.0_f32;
        for x in grid(0.000_37, 3.0, 1e-3).map(|x| x as f32) {
            let output = f64::from(shaper.process(x));
            let (low, high) = (f64::from(previous), f64::from(x));
            let straddles = kinks.iter().any(|k| low < *k && *k < high);
            let midpoint = 0.5 * (low + high);
            if !straddles {
                assert!(
                    (output - curve.shape(midpoint)).abs() < 2e-6,
                    "{curve:?} at {x}"
                );
            }
            previous = x;
        }
    }
}

#[test]
fn an_infinite_input_poisons_the_output_until_reset() {
    let mut shaper = AntialiasedShaper::new(Curve::Tanh);
    shaper.process(0.5);
    assert!(shaper.process(f32::INFINITY).is_nan());
    assert!(shaper.process(0.5).is_nan());
    shaper.reset();
    assert!(shaper.process(0.5).is_finite());
}

#[test]
fn reset_forgets_the_previous_sample() {
    let mut shaper = AntialiasedShaper::new(Curve::HardClip);
    shaper.process(4.0);
    shaper.reset();
    let mut fresh = AntialiasedShaper::new(Curve::HardClip);
    assert_eq!(shaper.process(0.3), fresh.process(0.3));
}

fn power_at(signal: &[f64], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, x) in signal.iter().enumerate() {
        let phase = TAU * hz * n as f64 / SAMPLE_RATE;
        re += x * phase.cos();
        im -= x * phase.sin();
    }
    (re * re + im * im) / (signal.len() * signal.len()) as f64
}

fn alias_power(mut shape: impl FnMut(f32) -> f32, drive: f64, below_hz: f64) -> f64 {
    let tone: Vec<f32> = (0..2 * FRAMES)
        .map(|n| (drive * (TAU * TONE_HZ * n as f64 / SAMPLE_RATE).sin()) as f32)
        .collect();
    let output: Vec<f64> = tone.into_iter().map(|x| f64::from(shape(x))).collect();
    let steady = &output[FRAMES..];
    (1..24)
        .map(|k| 1_000.0 * f64::from(k))
        .filter(|hz| hz % TONE_HZ != 0.0 && *hz < below_hz)
        .map(|hz| power_at(steady, hz))
        .sum()
}

fn alias_reduction_db(curve: Curve, drive: f64, below_hz: f64) -> f64 {
    let mut held = 0.0_f32;
    let averaged_naive = |x: f32| {
        let shaped = curve.shape(f64::from(x)) as f32;
        let output = 0.5 * (shaped + held);
        held = shaped;
        output
    };
    let naive = alias_power(averaged_naive, drive, below_hz);
    let mut shaper = AntialiasedShaper::new(curve);
    let antialiased = alias_power(|x| shaper.process(x), drive, below_hz);
    10.0 * (naive / antialiased).log10()
}

#[test]
fn antiderivative_antialiasing_lowers_folded_harmonics_below_8_khz() {
    for curve in CURVES {
        let low_band = alias_reduction_db(curve, 4.0, 8_000.0);
        assert!(low_band >= 18.0, "{curve:?}: {low_band:.1} dB below 8 kHz");
    }
}
