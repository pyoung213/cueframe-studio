use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;

fn bank(modes: &[Mode]) -> ResonatorBank {
    let mut bank = ResonatorBank::new(RATE_HZ).unwrap();
    bank.set_modes(modes);
    bank
}

fn steady_gain(bank: &mut ResonatorBank, frequency_hz: f64) -> f64 {
    let omega = TAU * frequency_hz / f64::from(RATE_HZ);
    let frames = 96_000;
    (0..frames)
        .map(|n| f64::from(bank.process((omega * n as f64).sin() as f32)))
        .skip(frames - 4800)
        .fold(0.0, |peak: f64, sample| peak.max(sample.abs()))
}

#[test]
fn a_mode_rings_at_its_gain_and_decays_sixty_decibels_in_its_decay_time() {
    for (frequency_hz, decay_s) in [(110.0, 0.4), (440.0, 0.5), (3000.0, 1.5)] {
        let mode = Mode {
            frequency_hz,
            decay_s,
            gain: 0.7,
        };
        assert!((steady_gain(&mut bank(&[mode]), f64::from(frequency_hz)) - 0.7).abs() < 0.7e-2);
        let mut ringing = bank(&[mode]);
        let response: Vec<f64> = (0..(2.0 * decay_s * RATE_HZ) as usize)
            .map(|n| f64::from(ringing.process(if n == 0 { 1.0 } else { 0.0 })))
            .collect();
        let window = (4.0 * RATE_HZ / frequency_hz) as usize;
        let energy =
            |start: usize| -> f64 { response[start..start + window].iter().map(|x| x * x).sum() };
        let gap = (decay_s * RATE_HZ * 0.5) as usize;
        let drop_db = 10.0 * (energy(window) / energy(window + gap)).log10();
        let t60_s = 60.0 * gap as f64 / f64::from(RATE_HZ) / drop_db;
        assert!((t60_s / f64::from(decay_s) - 1.0).abs() < 0.05, "{t60_s}");
    }
}

#[test]
fn modes_past_nyquist_or_with_bad_gains_are_silent_and_extra_modes_are_ignored() {
    let silent = [
        Mode {
            frequency_hz: 30_000.0,
            decay_s: 0.2,
            gain: 1.0,
        },
        Mode {
            frequency_hz: 500.0,
            decay_s: f32::NAN,
            gain: f32::INFINITY,
        },
    ];
    let mut quiet = bank(&silent);
    assert!((0..4800).all(|n| quiet.process(if n == 0 { 1.0 } else { 0.0 }) == 0.0));
    let many = [Mode {
        frequency_hz: 1000.0,
        decay_s: 0.1,
        gain: 1.0,
    }; MAX_MODES + 5];
    assert!(
        (steady_gain(&mut bank(&many), 1000.0) - MAX_MODES as f64).abs() < 0.01 * MAX_MODES as f64
    );
}

#[test]
fn reset_clears_the_ringing() {
    let mut ringing = bank(&[BODY_TEST_MODE]);
    ringing.process(1.0);
    ringing.reset();
    assert_eq!(ringing.process(0.0), 0.0);
}

const BODY_TEST_MODE: Mode = Mode {
    frequency_hz: 300.0,
    decay_s: 0.5,
    gain: 1.0,
};
