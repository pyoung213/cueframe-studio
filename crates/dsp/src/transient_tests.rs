use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;

fn run(shaper: &mut TransientShaper, input: &[[f32; 2]], controls: Controls) -> Vec<[f32; 2]> {
    input
        .iter()
        .map(|&frame| shaper.process(frame, controls))
        .collect()
}

fn hits(frames: usize, period: usize, decay_ms: f64) -> Vec<[f32; 2]> {
    let tau = decay_ms * 1e-3 * f64::from(RATE_HZ);
    (0..frames)
        .map(|n| {
            let since = (n % period) as f64;
            let x =
                ((TAU * 200.0 * n as f64 / f64::from(RATE_HZ)).sin() * (-since / tau).exp()) as f32;
            [x, x]
        })
        .collect()
}

fn energy(signal: &[[f32; 2]]) -> f64 {
    signal.iter().map(|f| f64::from(f[0]).powi(2)).sum()
}

fn shaped(controls: Controls, input: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut shaper = TransientShaper::new(RATE_HZ).unwrap();
    run(&mut shaper, input, controls)
}

#[test]
fn neutral_controls_return_the_input_bit_for_bit() {
    let input = hits(96_000, 48_000, 80.0);
    assert_eq!(shaped(Controls::NEUTRAL, &input), input);
    let dry = Controls {
        attack: 1.0,
        sustain: -1.0,
        mix: 0.0,
        ..Controls::NEUTRAL
    };
    assert_eq!(shaped(dry, &input), input);
}

#[test]
fn a_steady_tone_is_left_at_unity_gain() {
    let tone: Vec<[f32; 2]> = (0..96_000)
        .map(|n| {
            let x = (0.5 * (TAU * 1000.0 * n as f64 / f64::from(RATE_HZ)).sin()) as f32;
            [x, x]
        })
        .collect();
    let mut shaper = TransientShaper::new(RATE_HZ).unwrap();
    let controls = Controls {
        attack: 1.0,
        sustain: 1.0,
        ..Controls::NEUTRAL
    };
    for (n, &frame) in tone.iter().enumerate() {
        shaper.process(frame, controls);
        if n > 72_000 {
            assert!(
                shaper.gain_db().abs() <= 0.05,
                "frame {n}: {} dB",
                shaper.gain_db()
            );
        }
    }
}

#[test]
fn attack_lifts_and_cuts_the_onsets_only() {
    let input = hits(96_000, 48_000, 80.0);
    let onset = |signal: &[[f32; 2]]| energy(&signal[48_000..48_480]);
    let tail = |signal: &[[f32; 2]]| energy(&signal[54_000..60_000]);
    let boosted = shaped(
        Controls {
            attack: 1.0,
            ..Controls::NEUTRAL
        },
        &input,
    );
    let cut = shaped(
        Controls {
            attack: -1.0,
            ..Controls::NEUTRAL
        },
        &input,
    );
    let ratio_db = |a: f64, b: f64| 10.0 * (a / b).log10();
    assert!(ratio_db(onset(&boosted), onset(&input)) >= 9.0);
    assert!(ratio_db(onset(&cut), onset(&input)) <= -9.0);
    assert!(ratio_db(tail(&boosted), tail(&input)).abs() <= 0.1);
    assert!(ratio_db(tail(&cut), tail(&input)).abs() <= 0.1);
}

#[test]
fn sustain_lifts_and_cuts_the_tails_only() {
    let input = hits(96_000, 48_000, 80.0);
    let onset = |signal: &[[f32; 2]]| energy(&signal[48_000..48_240]);
    let tail = |signal: &[[f32; 2]]| energy(&signal[54_000..60_000]);
    let ratio_db = |a: f64, b: f64| 10.0 * (a / b).log10();
    for (sustain, sign) in [(1.0, 1.0), (-1.0, -1.0)] {
        let output = shaped(
            Controls {
                sustain,
                ..Controls::NEUTRAL
            },
            &input,
        );
        let tail_db = ratio_db(tail(&output), tail(&input));
        let onset_db = ratio_db(onset(&output), onset(&input));
        assert!(sign * tail_db >= 5.0, "{sustain}: tail {tail_db} dB");
        assert!(onset_db.abs() <= 0.5, "{sustain}: onset {onset_db} dB");
    }
}

#[test]
fn each_detector_caps_at_twelve_decibels_and_output_trim_scales_exactly() {
    let input = hits(96_000, 48_000, 5.0);
    for controls in [
        Controls {
            attack: 1.0,
            ..Controls::NEUTRAL
        },
        Controls {
            sustain: 1.0,
            ..Controls::NEUTRAL
        },
    ] {
        let mut shaper = TransientShaper::new(RATE_HZ).unwrap();
        let mut trimmed = TransientShaper::new(RATE_HZ).unwrap();
        let mut highest = f32::MIN;
        for &frame in &input {
            let output = shaper.process(frame, controls);
            let quieter = trimmed.process(
                frame,
                Controls {
                    output_db: -6.0,
                    ..controls
                },
            );
            highest = highest.max(shaper.gain_db());
            for (loud, quiet) in output.iter().zip(quieter) {
                assert!((quiet - loud * db_to_gain(-6.0)).abs() <= 1e-6 * loud.abs().max(1e-30));
            }
        }
        assert_eq!(highest, MAX_DETECT_DB, "{controls:?}");
    }
}

#[test]
fn a_forty_hertz_tone_stays_within_a_quarter_decibel_at_any_rate() {
    let controls = Controls {
        attack: 1.0,
        sustain: 1.0,
        ..Controls::NEUTRAL
    };
    for rate_hz in [22_050.0f32, 48_000.0, 192_000.0] {
        let mut shaper = TransientShaper::new(rate_hz).unwrap();
        let frames = (rate_hz * 2.0) as usize;
        for n in 0..frames {
            let x = (0.5 * (TAU * 40.0 * n as f64 / f64::from(rate_hz)).sin()) as f32;
            shaper.process([x, x], controls);
            if n > frames / 2 {
                assert!(
                    shaper.gain_db().abs() <= 0.25,
                    "{rate_hz} Hz, frame {n}: {} dB",
                    shaper.gain_db()
                );
            }
        }
    }
}

#[test]
fn a_non_finite_input_sample_does_not_poison_the_envelopes() {
    let controls = Controls {
        attack: 1.0,
        sustain: 1.0,
        ..Controls::NEUTRAL
    };
    let input = hits(9600, 4800, 40.0);
    let clean = shaped(controls, &input);
    let mut shaper = TransientShaper::new(RATE_HZ).unwrap();
    for bad in [
        [f32::NAN, 0.5],
        [f32::INFINITY, f32::NAN],
        [f32::NAN, f32::NAN],
    ] {
        shaper.process(bad, controls);
        assert!(shaper.gain_db().is_finite());
    }
    run(&mut shaper, &vec![[0.0; 2]; 480_000], controls);
    assert_eq!(run(&mut shaper, &input, controls), clean);
}

#[test]
fn reset_clears_the_envelopes() {
    let controls = Controls {
        attack: 1.0,
        sustain: 1.0,
        ..Controls::NEUTRAL
    };
    let input = hits(9600, 4800, 40.0);
    let mut shaper = TransientShaper::new(RATE_HZ).unwrap();
    let first = run(&mut shaper, &input, controls);
    shaper.reset();
    assert_eq!(shaper.gain_db(), 0.0);
    assert_eq!(run(&mut shaper, &input, controls), first);
}

#[test]
fn invalid_construction_is_rejected_and_bad_controls_stay_finite() {
    assert!(TransientShaper::new(f32::NAN).is_none());
    assert!(TransientShaper::new(0.0).is_none());
    let broken = Controls {
        attack: f32::NAN,
        sustain: f32::INFINITY,
        output_db: f32::NAN,
        mix: f32::NAN,
    };
    let output = shaped(broken, &hits(4800, 1200, 10.0));
    assert!(output.iter().flatten().all(|x| x.is_finite()));
}
