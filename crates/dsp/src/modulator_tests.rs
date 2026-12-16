use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;
const MODES: [Mode; 3] = [Mode::Chorus, Mode::Flanger, Mode::Phaser];
const SLOPE: f32 = 1e-4;

fn controls(mode: Mode) -> Controls {
    Controls {
        mode,
        rate_hz: 2.0,
        depth: 0.0,
        feedback: 0.0,
        spread: 0.0,
        mix: 1.0,
    }
}

fn run(modulator: &mut Modulator, input: &[[f32; 2]], controls: Controls) -> Vec<[f32; 2]> {
    input
        .iter()
        .map(|&frame| modulator.process(frame, controls))
        .collect()
}

fn sine(frequency_hz: f64, frames: usize) -> Vec<[f32; 2]> {
    (0..frames)
        .map(|n| {
            let x = (TAU * frequency_hz * n as f64 / f64::from(RATE_HZ)).sin() as f32;
            [x, x]
        })
        .collect()
}

fn noise(seed: u64, frames: usize) -> Vec<[f32; 2]> {
    let mut state = seed;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    };
    (0..frames).map(|_| [next(), next()]).collect()
}

fn delays_ms(controls: Controls, frames: usize) -> Vec<[f64; 2]> {
    let mut modulator = Modulator::new(controls, RATE_HZ).unwrap();
    let ramp: Vec<[f32; 2]> = (0..frames).map(|n| [SLOPE * n as f32; 2]).collect();
    run(&mut modulator, &ramp, controls)
        .iter()
        .enumerate()
        .map(|(n, frame)| {
            frame.map(|y| (n as f64 - f64::from(y) / f64::from(SLOPE)) / f64::from(RATE_HZ) * 1e3)
        })
        .collect()
}

#[test]
fn zero_mix_returns_the_input_bit_for_bit() {
    let input = noise(1, 4800);
    for mode in MODES {
        let dry = Controls {
            depth: 1.0,
            feedback: 0.9,
            spread: 1.0,
            mix: 0.0,
            ..controls(mode)
        };
        let mut modulator = Modulator::new(dry, RATE_HZ).unwrap();
        assert_eq!(run(&mut modulator, &input, dry), input, "{mode:?}");
    }
}

#[test]
fn a_still_chorus_is_the_input_delayed_by_its_centre_time() {
    let input = noise(2, 4800);
    let still = controls(Mode::Chorus);
    let mut modulator = Modulator::new(still, RATE_HZ).unwrap();
    let output = run(&mut modulator, &input, still);
    let delay = (CHORUS_DELAY_MS * 1e-3 * f64::from(RATE_HZ)) as usize;
    assert_eq!(&output[delay..], &input[..input.len() - delay]);
}

#[test]
fn the_chorus_sweeps_its_delay_around_the_centre_with_mirrored_channels() {
    let sweep = Controls {
        depth: 1.0,
        spread: 1.0,
        ..controls(Mode::Chorus)
    };
    let delays = delays_ms(sweep, 72_000);
    let settled = &delays[2400..];
    let (low, high) = settled
        .iter()
        .flatten()
        .fold((f64::MAX, f64::MIN), |(lo, hi), &d| (lo.min(d), hi.max(d)));
    assert!(
        (low - 5.0).abs() <= 0.01 && (high - 25.0).abs() <= 0.01,
        "{low}..{high}"
    );
    for (n, [left, right]) in settled.iter().enumerate() {
        assert!(
            (left + right - 30.0).abs() <= 0.01,
            "frame {n}: {left} + {right}"
        );
    }
    for n in 2400..48_000 {
        assert!(
            (delays[n][0] - delays[n + 24_000][0]).abs() <= 0.01,
            "frame {n}"
        );
    }
}

#[test]
fn the_flanger_sweeps_from_its_minimum_delay() {
    let sweep = Controls {
        depth: 1.0,
        ..controls(Mode::Flanger)
    };
    let delays = delays_ms(sweep, 48_000);
    let (low, high) = delays[2400..]
        .iter()
        .flatten()
        .fold((f64::MAX, f64::MIN), |(lo, hi), &d| (lo.min(d), hi.max(d)));
    let top = FLANGER_MIN_MS + FLANGER_SWEEP_MS;
    assert!(
        (low - FLANGER_MIN_MS).abs() <= 0.01 && (high - top).abs() <= 0.01,
        "{low}..{high}"
    );
}

#[test]
fn a_still_flanger_notches_the_frequency_whose_half_period_is_its_delay() {
    let notch = Controls {
        mix: 0.5,
        ..controls(Mode::Flanger)
    };
    let notch_hz = 1e3 / (2.0 * FLANGER_MIN_MS);
    let mut modulator = Modulator::new(notch, RATE_HZ).unwrap();
    let output = run(&mut modulator, &sine(notch_hz, 4800), notch);
    let residue = output[100..]
        .iter()
        .flatten()
        .fold(0.0f32, |p, x| p.max(x.abs()));
    assert!(residue <= 1e-5, "{residue}");
}

#[test]
fn a_still_phaser_cancels_its_centre_frequency() {
    let notch = Controls {
        mix: 0.5,
        ..controls(Mode::Phaser)
    };
    let mut modulator = Modulator::new(notch, RATE_HZ).unwrap();
    let output = run(&mut modulator, &sine(PHASER_CENTER_HZ, 9600), notch);
    let residue = output[4800..]
        .iter()
        .flatten()
        .fold(0.0f32, |p, x| p.max(x.abs()));
    assert!(residue <= 1e-4, "{residue}");
}

#[test]
fn full_feedback_stays_bounded_in_every_mode() {
    let input = noise(3, 96_000);
    for mode in MODES {
        for feedback in [MAX_FEEDBACK, -MAX_FEEDBACK, 5.0] {
            let loud = Controls {
                depth: 1.0,
                feedback,
                spread: 1.0,
                ..controls(mode)
            };
            let mut modulator = Modulator::new(loud, RATE_HZ).unwrap();
            let output = run(&mut modulator, &input, loud);
            let peak = output.iter().flatten().fold(0.0f32, |p, x| p.max(x.abs()));
            assert!(
                peak.is_finite() && peak <= 25.0,
                "{mode:?} {feedback}: {peak}"
            );
        }
    }
}

#[test]
fn reset_and_mode_changes_clear_the_lines() {
    let mut modulator = Modulator::new(controls(Mode::Chorus), RATE_HZ).unwrap();
    run(&mut modulator, &noise(4, 2000), controls(Mode::Chorus));
    let silence = vec![[0.0f32; 2]; 2000];
    let switched = run(&mut modulator, &silence, controls(Mode::Flanger));
    assert!(switched.iter().flatten().all(|&x| x == 0.0));
    run(&mut modulator, &noise(5, 2000), controls(Mode::Flanger));
    modulator.reset();
    let after = run(&mut modulator, &silence, controls(Mode::Flanger));
    assert!(after.iter().flatten().all(|&x| x == 0.0));
}

#[test]
fn non_finite_rate_and_spread_count_as_zero() {
    let input = noise(7, 9600);
    let sweep = Controls {
        depth: 1.0,
        ..controls(Mode::Chorus)
    };
    let broken = Controls {
        rate_hz: f32::NAN,
        spread: f32::NAN,
        ..sweep
    };
    let zero = Controls {
        rate_hz: 0.0,
        spread: 0.0,
        ..sweep
    };
    let mut first = Modulator::new(broken, RATE_HZ).unwrap();
    let mut second = Modulator::new(zero, RATE_HZ).unwrap();
    assert_eq!(
        run(&mut first, &input, broken),
        run(&mut second, &input, zero)
    );
}

#[test]
fn invalid_construction_is_rejected_and_bad_controls_stay_finite() {
    assert!(Modulator::new(Controls::NEUTRAL, f32::NAN).is_none());
    assert!(Modulator::new(Controls::NEUTRAL, 100.0).is_none());
    for mode in MODES {
        let broken = Controls {
            mode,
            rate_hz: f32::NAN,
            depth: f32::INFINITY,
            feedback: f32::NAN,
            spread: f32::NAN,
            mix: f32::NAN,
        };
        let mut modulator = Modulator::new(controls(mode), RATE_HZ).unwrap();
        let output = run(&mut modulator, &noise(6, 2000), broken);
        assert!(output.iter().flatten().all(|x| x.is_finite()), "{mode:?}");
    }
}

#[test]
fn the_magnitude_matches_the_steady_state_gain_of_a_held_sweep() {
    for (fs, mix) in [(RATE_HZ, 0.5), (44_100.0, 1.0)] {
        for mode in MODES {
            for feedback in [0.0, 0.6, -0.8] {
                let held = Controls {
                    feedback,
                    mix,
                    ..controls(mode)
                };
                for frequency_hz in [110.0, 1000.0, 1250.0, 6000.0, 18_000.0] {
                    let mut modulator = Modulator::new(held, fs).unwrap();
                    let input: Vec<[f32; 2]> = (0..48_000)
                        .map(|n| {
                            let x = (TAU * frequency_hz * n as f64 / f64::from(fs)).sin() as f32;
                            [x, x]
                        })
                        .collect();
                    let output = run(&mut modulator, &input, held);
                    let (re, im) = output[38_400..].iter().enumerate().fold(
                        (0.0, 0.0),
                        |(re, im), (n, frame)| {
                            let phase = TAU * frequency_hz * n as f64 / f64::from(fs);
                            let y = f64::from(frame[0]);
                            (re + y * phase.cos(), im + y * phase.sin())
                        },
                    );
                    let measured = 2.0 * re.hypot(im) / 9600.0;
                    let expected = magnitude(held, 0.0, fs, frequency_hz);
                    assert!(
                        (measured - expected).abs() < 1e-3 + 0.006 * expected,
                        "{fs} {mode:?} {feedback} {frequency_hz} Hz: {measured} vs {expected}"
                    );
                }
            }
        }
    }
    let wet = Controls {
        mix: 1.0,
        ..controls(Mode::Chorus)
    };
    assert!(magnitude(wet, 0.0, 44_100.0, 20_000.0) < 0.3);
    assert!(magnitude(wet, 0.0, 20.0, 5.0).is_finite());
    assert!(magnitude(controls(Mode::Phaser), 0.0, 20.0, 5.0).is_finite());
}

#[test]
fn the_magnitude_follows_the_lfo_through_the_sweep() {
    let swept = |mode, lfo| {
        let controls = Controls {
            depth: 1.0,
            mix: 0.5,
            ..controls(mode)
        };
        magnitude(controls, lfo, RATE_HZ, 1000.0)
    };
    assert!(swept(Mode::Phaser, 0.0) < 1e-6);
    assert!(swept(Mode::Phaser, 1.0) > 0.1);
    let notch_hz = 1000.0 / (FLANGER_MIN_MS + FLANGER_SWEEP_MS) / 2.0;
    let flanger = Controls {
        depth: 1.0,
        mix: 0.5,
        ..controls(Mode::Flanger)
    };
    assert!(magnitude(flanger, 1.0, RATE_HZ, notch_hz) < 1e-6);
    assert!(magnitude(flanger, -1.0, RATE_HZ, notch_hz) > 0.5);
    assert_eq!(
        magnitude(flanger, f64::NAN, RATE_HZ, 100.0),
        magnitude(flanger, 0.0, RATE_HZ, 100.0)
    );
}

#[test]
fn comb_extrema_fall_every_half_period_of_the_delay() {
    let full = Controls {
        depth: 1.0,
        mix: 0.5,
        ..controls(Mode::Chorus)
    };
    let spacing = comb_extrema_spacing_hz(full, 1.0, RATE_HZ).unwrap();
    assert!((spacing - 20.0).abs() < 1e-9);
    assert!(magnitude(full, 1.0, RATE_HZ, 17_020.0) < 1e-6);
    assert!((magnitude(full, 1.0, RATE_HZ, 17_000.0) - 1.0).abs() < 0.05);
    assert_eq!(
        comb_extrema_spacing_hz(controls(Mode::Phaser), 0.0, RATE_HZ),
        None
    );
}

#[test]
fn the_lfo_phase_advances_by_the_rate() {
    let mut modulator = Modulator::new(controls(Mode::Chorus), RATE_HZ).unwrap();
    run(
        &mut modulator,
        &vec![[0.0; 2]; 6000],
        controls(Mode::Chorus),
    );
    assert!((modulator.lfo_phase() - 0.25).abs() < 1e-9);
}
