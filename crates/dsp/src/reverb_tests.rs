use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;

fn dry() -> Controls {
    Controls {
        predelay_ms: 0.0,
        size: 1.0,
        decay_s: 1.0,
        damping_hz: 30_000.0,
        modulation: 0.0,
        freeze: false,
        mix: 1.0,
    }
}

fn run(reverb: &mut Reverb, input: &[[f32; 2]], controls: Controls) -> Vec<[f32; 2]> {
    input
        .iter()
        .map(|&frame| reverb.process(frame, controls))
        .collect()
}

fn impulse(frames: usize) -> Vec<[f32; 2]> {
    let mut input = vec![[0.0f32; 2]; frames];
    input[0] = [1.0, 1.0];
    input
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

fn energy(signal: &[[f32; 2]]) -> f64 {
    signal.iter().flatten().map(|&x| f64::from(x).powi(2)).sum()
}

fn schroeder_decay_s(response: &[[f32; 2]], from_db: f64, to_db: f64) -> f64 {
    let mut remaining: Vec<f64> = response
        .iter()
        .rev()
        .scan(0.0, |sum, frame| {
            *sum += frame.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
            Some(*sum)
        })
        .collect();
    remaining.reverse();
    let total = remaining[0];
    let level = |n: usize| 10.0 * (remaining[n] / total).log10();
    let start = (0..remaining.len()).find(|&n| level(n) <= from_db).unwrap();
    let end = (0..remaining.len()).find(|&n| level(n) <= to_db).unwrap();
    let seconds = (end - start) as f64 / f64::from(RATE_HZ);
    seconds * 60.0 / (from_db - to_db)
}

#[test]
fn zero_mix_returns_the_input_bit_for_bit() {
    let input = noise(1, 4800);
    let controls = Controls {
        mix: 0.0,
        modulation: 1.0,
        ..dry()
    };
    let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
    assert_eq!(run(&mut reverb, &input, controls), input);
}

#[test]
fn the_impulse_response_decays_at_the_set_time() {
    for (size, decay_s) in [(1.0f32, 0.5f32), (1.0, 1.5), (0.5, 1.0), (2.0, 3.0)] {
        let controls = Controls {
            size,
            decay_s,
            ..dry()
        };
        let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
        let frames = (f64::from(decay_s) * 3.0 * f64::from(RATE_HZ)) as usize;
        let response = run(&mut reverb, &impulse(frames), controls);
        let measured = schroeder_decay_s(&response, -15.0, -45.0);
        assert!(
            (measured / f64::from(decay_s) - 1.0).abs() <= 0.05,
            "size {size}, {decay_s} s: T30 {measured}"
        );
    }
}

#[test]
fn damping_makes_high_frequencies_die_faster() {
    let controls = Controls {
        decay_s: 3.0,
        damping_hz: 2000.0,
        ..dry()
    };
    let tail_ratio_db = |frequency_hz: f64| {
        let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
        let burst: Vec<[f32; 2]> = (0..48_000)
            .map(|n| {
                let x = if n < 4800 {
                    (TAU * frequency_hz * n as f64 / f64::from(RATE_HZ)).sin() as f32
                } else {
                    0.0
                };
                [x, x]
            })
            .collect();
        let output = run(&mut reverb, &burst, controls);
        10.0 * (energy(&output[24_000..]) / energy(&output[..9600])).log10()
    };
    let low = tail_ratio_db(300.0);
    let high = tail_ratio_db(8000.0);
    assert!(high < low - 20.0, "low {low} dB, high {high} dB");
}

#[test]
fn freeze_holds_the_tank_and_ignores_new_input() {
    let controls = Controls {
        predelay_ms: 50.0,
        decay_s: 2.0,
        modulation: 1.0,
        damping_hz: 4000.0,
        ..dry()
    };
    let frozen = Controls {
        freeze: true,
        ..controls
    };
    let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
    run(&mut reverb, &noise(2, 24_000), controls);
    run(&mut reverb, &vec![[0.0f32; 2]; 4800], frozen);
    let stored = |reverb: &Reverb| -> f64 {
        reverb
            .lines
            .iter()
            .zip(reverb.delays)
            .map(|(line, delay)| line.recent_energy(delay as usize))
            .sum()
    };
    let before = stored(&reverb);
    let silence = vec![[0.0f32; 2]; 24_000];
    for input in [silence.clone(), noise(3, 24_000), silence] {
        run(&mut reverb, &input, frozen);
        let ratio = stored(&reverb) / before;
        assert!((ratio - 1.0).abs() <= 1e-4, "stored energy ratio {ratio}");
    }
}

#[test]
fn predelay_postpones_the_first_reflection() {
    let controls = Controls {
        predelay_ms: 50.0,
        ..dry()
    };
    let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
    let response = run(&mut reverb, &impulse(9600), controls);
    let first = response
        .iter()
        .position(|f| f[0] != 0.0 || f[1] != 0.0)
        .unwrap();
    let expected = ((50.0 + EARLY_TAPS[0].0) * 1e-3 * f64::from(RATE_HZ)).round() as usize;
    assert_eq!(first, expected);
}

#[test]
fn the_stereo_tail_is_decorrelated_and_balanced() {
    let rooms = [
        (1.0, 2.0, 0.0, 30_000.0, 0.1, 1.0),
        (1.0, 2.0, 0.5, 8000.0, 0.1, 1.0),
        (1.0, 2.0, 1.0, 4000.0, 0.1, 1.0),
        (0.5, 0.5, 1.0, 1000.0, 0.2, 3.0),
        (0.5, 0.5, 0.0, 2000.0, 0.2, 3.0),
    ];
    for (size, decay_s, modulation, damping_hz, max_correlation, max_balance_db) in rooms {
        let controls = Controls {
            size,
            decay_s,
            modulation,
            damping_hz,
            ..dry()
        };
        let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
        let response = run(&mut reverb, &impulse(48_000), controls);
        let tail = &response[4800..24_000];
        let cross: f64 = tail.iter().map(|f| f64::from(f[0]) * f64::from(f[1])).sum();
        let left: f64 = tail.iter().map(|f| f64::from(f[0]).powi(2)).sum();
        let right: f64 = tail.iter().map(|f| f64::from(f[1]).powi(2)).sum();
        let correlation = cross / (left * right).sqrt();
        let balance_db = 10.0 * (left / right).log10();
        assert!(
            correlation.abs() <= max_correlation && balance_db.abs() <= max_balance_db,
            "size {size} {modulation} {damping_hz}: {correlation}, {balance_db} dB"
        );
    }
}

#[test]
fn freezing_and_thawing_fade_without_steps() {
    let controls = Controls {
        decay_s: 3.0,
        modulation: 1.0,
        damping_hz: 4000.0,
        ..dry()
    };
    let tone: Vec<[f32; 2]> = (0..96_000)
        .map(|n| {
            let x = (TAU * 200.0 * n as f64 / f64::from(RATE_HZ)).sin() as f32;
            [x, x]
        })
        .collect();
    let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
    let mut output = Vec::new();
    for (n, &frame) in tone.iter().enumerate() {
        let freeze = (36_000..72_000).contains(&n);
        output.push(reverb.process(frame, Controls { freeze, ..controls })[0]);
    }
    let largest_step = |range: std::ops::Range<usize>| {
        output[range]
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0f32, f32::max)
    };
    for edge in [36_000, 72_000] {
        let steady =
            largest_step(edge - 12_000..edge - 100).max(largest_step(edge + 4800..edge + 9600));
        let around = largest_step(edge - 100..edge + 4800);
        assert!(around <= 1.5 * steady, "edge {edge}: {around} vs {steady}");
    }
}

#[test]
fn non_finite_input_never_poisons_the_tank() {
    let controls = dry();
    let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
    let mut input = noise(8, 9600);
    input[100] = [f32::NAN, f32::INFINITY];
    let output = run(&mut reverb, &input, controls);
    assert!(output[101..].iter().flatten().all(|x| x.is_finite()));
}

#[test]
fn long_decays_stay_bounded_under_full_scale_noise() {
    let controls = Controls {
        decay_s: MAX_DECAY_S,
        size: MAX_SIZE,
        modulation: 1.0,
        damping_hz: 20_000.0,
        ..dry()
    };
    let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
    let output = run(&mut reverb, &noise(4, 96_000), controls);
    let peak = output.iter().flatten().fold(0.0f32, |p, x| p.max(x.abs()));
    assert!(peak.is_finite() && peak <= 16.0, "{peak}");
}

#[test]
fn reset_clears_the_tank() {
    let controls = dry();
    let mut reverb = Reverb::new(controls, RATE_HZ).unwrap();
    run(&mut reverb, &noise(5, 4800), controls);
    reverb.reset();
    let output = run(&mut reverb, &vec![[0.0; 2]; 4800], controls);
    assert!(output.iter().flatten().all(|&x| x == 0.0));
}

#[test]
fn invalid_construction_is_rejected_and_bad_controls_stay_finite() {
    assert!(Reverb::new(Controls::NEUTRAL, f32::NAN).is_none());
    assert!(Reverb::new(Controls::NEUTRAL, 1000.0).is_none());
    let mut reverb = Reverb::new(dry(), RATE_HZ).unwrap();
    let broken = Controls {
        predelay_ms: f32::NAN,
        size: f32::NAN,
        decay_s: f32::INFINITY,
        damping_hz: f32::NAN,
        modulation: f32::NAN,
        freeze: false,
        mix: f32::NAN,
    };
    let output = run(&mut reverb, &noise(6, 4800), broken);
    assert!(output.iter().flatten().all(|x| x.is_finite()));
}
