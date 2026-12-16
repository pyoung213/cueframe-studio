use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;

fn controls(threshold_db: f32, ratio: f32, detection: Detection) -> Controls {
    Controls {
        threshold_db,
        ratio,
        detection,
        attack_ms: 1.0,
        release_ms: 50.0,
        ..Controls::NEUTRAL
    }
}

fn run(compressor: &mut Compressor, input: &[[f32; 2]], controls: Controls) -> Vec<[f32; 2]> {
    input
        .iter()
        .map(|&frame| compressor.process(frame, controls))
        .collect()
}

fn dc(level: f32, frames: usize) -> Vec<[f32; 2]> {
    vec![[level, level]; frames]
}

fn sine(frequency_hz: f64, amplitude: f64, frames: usize) -> Vec<[f32; 2]> {
    (0..frames)
        .map(|n| {
            let x = (amplitude * (TAU * frequency_hz * n as f64 / f64::from(RATE_HZ)).sin()) as f32;
            [x, x]
        })
        .collect()
}

fn db(gain: f32) -> f32 {
    gain_to_db(gain.abs())
}

#[test]
fn unity_ratio_and_zero_mix_pass_every_bit() {
    let input = sine(997.0, 0.9, 512);
    for settings in [
        Controls::NEUTRAL,
        Controls {
            mix: 0.0,
            ..controls(-30.0, 8.0, Detection::Peak)
        },
    ] {
        let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
        let output = run(&mut compressor, &input, settings);
        assert_eq!(output, input);
    }
}

#[test]
fn a_steady_level_settles_on_the_static_curve_for_both_detectors() {
    for detection in [Detection::Peak, Detection::Rms] {
        let settings = controls(-18.0, 4.0, detection);
        let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
        let output = run(&mut compressor, &dc(0.5, 48_000), settings);
        let expected_db = -18.0 + (gain_to_db(0.5) + 18.0) / 4.0;
        let measured_db = db(output.last().unwrap()[0]);
        assert!(
            (measured_db - expected_db).abs() <= 1e-3,
            "{detection:?}: {measured_db}"
        );
    }
}

#[test]
fn gain_reduction_reaches_one_minus_one_over_e_after_the_attack_and_release_times() {
    let settings = Controls {
        attack_ms: 2.0,
        release_ms: 20.0,
        ..controls(-20.0, 2.0, Detection::Peak)
    };
    let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
    let full_db = 10.0;
    let attack_frames = (2.0e-3 * RATE_HZ) as usize;
    run(&mut compressor, &dc(1.0, attack_frames), settings);
    let attack_fraction = compressor.gain_reduction_db() / full_db;
    assert!(
        (attack_fraction - (1.0 - (-1.0f32).exp())).abs() <= 1e-3,
        "{attack_fraction}"
    );
    run(&mut compressor, &dc(1.0, 48_000), settings);
    let release_frames = (20.0e-3 * RATE_HZ) as usize;
    run(&mut compressor, &dc(0.0, release_frames), settings);
    let release_fraction = compressor.gain_reduction_db() / full_db;
    assert!(
        (release_fraction - (-1.0f32).exp()).abs() <= 1e-3,
        "{release_fraction}"
    );
}

#[test]
fn auto_makeup_restores_a_full_scale_level_to_full_scale() {
    let settings = Controls {
        auto_makeup: true,
        ..controls(-20.0, 4.0, Detection::Peak)
    };
    assert!((settings.auto_makeup_db() - 15.0).abs() <= 1e-5);
    let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
    let output = run(&mut compressor, &dc(1.0, 48_000), settings);
    assert!(db(output.last().unwrap()[0]).abs() <= 1e-3);
}

#[test]
fn a_steady_level_settles_on_the_drawn_static_curve() {
    let cases = [
        controls(-24.0, 4.0, Detection::Peak),
        Controls {
            knee_db: 12.0,
            makeup_db: 3.0,
            ..controls(-18.0, 2.5, Detection::Peak)
        },
        Controls {
            auto_makeup: true,
            mix: 0.4,
            ..controls(-30.0, 8.0, Detection::Rms)
        },
        Controls {
            auto_makeup: true,
            makeup_db: 24.0,
            ..controls(-50.0, 20.0, Detection::Peak)
        },
    ];
    for settings in cases {
        for level_db in [-48.0, -24.0, -18.0, -12.0, -3.0] {
            let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
            let output = run(&mut compressor, &dc(db_to_gain(level_db), 48_000), settings);
            let measured = db(output.last().unwrap()[0]);
            let drawn = settings.static_output_db(level_db);
            assert!(
                (measured - drawn).abs() <= 1e-3,
                "{settings:?} at {level_db} dB: measured {measured}, drawn {drawn}"
            );
        }
    }
}

#[test]
fn the_static_curve_of_invalid_settings_is_unity() {
    let settings = controls(-20.0, 0.5, Detection::Peak);
    assert_eq!(settings.static_output_db(-6.0), -6.0);
    let valid = controls(-20.0, 4.0, Detection::Peak);
    for settings in [
        Controls {
            makeup_db: f32::NAN,
            ..valid
        },
        Controls {
            mix: f32::NAN,
            ..valid
        },
    ] {
        assert_eq!(settings.static_output_db(-6.0), -6.0);
    }
}

#[test]
fn total_makeup_is_capped_at_twenty_four_db() {
    let settings = Controls {
        auto_makeup: true,
        makeup_db: 24.0,
        ..controls(-60.0, 20.0, Detection::Peak)
    };
    let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
    let output = compressor.process([1e-4, 1e-4], settings);
    assert!((db(output[0]) - (-80.0 + MAX_MAKEUP_DB)).abs() <= 1e-3);
}

#[test]
fn the_sidechain_high_pass_keeps_bass_from_driving_the_compressor() {
    let input = sine(40.0, 0.9, 48_000);
    let plain = controls(-30.0, 8.0, Detection::Rms);
    let keyed = Controls {
        sidechain_hpf_hz: Some(400.0),
        ..plain
    };
    let mut reductions = [plain, keyed].map(|settings| {
        let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
        run(&mut compressor, &input, settings);
        compressor.gain_reduction_db()
    });
    reductions.reverse();
    let [keyed_db, plain_db] = reductions;
    assert!(
        plain_db > 15.0 && keyed_db < plain_db - 12.0,
        "{plain_db} vs {keyed_db}"
    );
}

#[test]
fn both_channels_receive_the_gain_of_the_louder_one() {
    let settings = controls(-20.0, 4.0, Detection::Peak);
    let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
    let output = run(&mut compressor, &vec![[1.0, 0.01]; 48_000], settings);
    let [left, right] = *output.last().unwrap();
    assert!((db(left / 1.0) - db(right / 0.01)).abs() <= 1e-3);
    assert!(db(left) < -10.0);
}

#[test]
fn half_mix_blends_the_dry_and_compressed_gains_linearly() {
    let full = controls(-20.0, 4.0, Detection::Peak);
    let half = Controls { mix: 0.5, ..full };
    let [wet, blended] = [full, half].map(|settings| {
        let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
        run(&mut compressor, &dc(1.0, 48_000), settings)
            .last()
            .unwrap()[0]
    });
    assert!((blended - 0.5 * (1.0 + wet)).abs() <= 1e-6);
}

#[test]
fn reset_releases_all_gain_reduction() {
    let settings = controls(-20.0, 4.0, Detection::Rms);
    let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
    run(&mut compressor, &dc(1.0, 4800), settings);
    assert!(compressor.gain_reduction_db() > 1.0);
    compressor.reset();
    assert_eq!(compressor.gain_reduction_db(), 0.0);
    assert_eq!(compressor.process([0.25, -0.25], settings), [0.25, -0.25]);
}

#[test]
fn invalid_settings_are_rejected_at_construction() {
    assert!(Compressor::new(controls(-20.0, 0.5, Detection::Peak), RATE_HZ).is_none());
    assert!(Compressor::new(Controls::NEUTRAL, f32::NAN).is_none());
}

#[test]
fn invalid_controls_while_running_keep_the_last_valid_ones() {
    let settings = Controls {
        auto_makeup: true,
        makeup_db: 3.0,
        mix: 0.75,
        ..controls(-20.0, 4.0, Detection::Rms)
    };
    let input = sine(220.0, 0.9, 9600);
    let mut reference = Compressor::new(settings, RATE_HZ).unwrap();
    let expected = run(&mut reference, &input, settings);
    for broken in [
        Controls {
            ratio: 0.5,
            ..settings
        },
        Controls {
            threshold_db: f32::NAN,
            ..settings
        },
        Controls {
            knee_db: -1.0,
            ..settings
        },
        Controls {
            attack_ms: -1.0,
            release_ms: f32::NAN,
            ..settings
        },
        Controls {
            makeup_db: f32::NAN,
            ..settings
        },
        Controls {
            mix: f32::NAN,
            ..settings
        },
    ] {
        let mut compressor = Compressor::new(settings, RATE_HZ).unwrap();
        let mut output = run(&mut compressor, &input[..4800], settings);
        output.extend(run(&mut compressor, &input[4800..], broken));
        assert_eq!(output, expected, "{broken:?}");
    }
}

#[test]
fn switching_to_rms_detection_follows_the_current_level_not_a_stale_one() {
    let peak = controls(-30.0, 8.0, Detection::Peak);
    let rms = Controls {
        detection: Detection::Rms,
        ..peak
    };
    let mut switched = Compressor::new(rms, RATE_HZ).unwrap();
    run(&mut switched, &dc(1.0, 4800), rms);
    run(&mut switched, &dc(0.001, 48_000), peak);
    let mut steady = Compressor::new(rms, RATE_HZ).unwrap();
    run(&mut steady, &dc(0.001, 52_800), rms);
    let level = |compressor: &mut Compressor| compressor.process([0.001, 0.001], rms)[0];
    assert!((level(&mut switched) - level(&mut steady)).abs() <= 1e-9);
}
