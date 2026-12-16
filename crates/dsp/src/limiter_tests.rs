use super::*;
use std::f64::consts::{FRAC_PI_4, TAU};

const RATE_HZ: f32 = 48_000.0;

fn run(limiter: &mut Limiter, input: &[[f32; 2]], controls: Controls) -> Vec<[f32; 2]> {
    input
        .iter()
        .map(|&frame| limiter.process(frame, controls))
        .collect()
}

fn sine(frequency_hz: f64, amplitude: f64, phase: f64, frames: usize) -> Vec<[f32; 2]> {
    (0..frames)
        .map(|n| {
            let x = (amplitude * (TAU * frequency_hz * n as f64 / f64::from(RATE_HZ) + phase).sin())
                as f32;
            [x, -x]
        })
        .collect()
}

fn true_peak_db(signal: &[[f32; 2]]) -> f32 {
    let mut meters = [TruePeak::new(), TruePeak::new()];
    let mut peak = 0.0f32;
    for frame in signal {
        for (meter, &sample) in meters.iter_mut().zip(frame) {
            peak = peak.max(meter.process(sample)).max(sample.abs());
        }
    }
    gain_to_db(peak)
}

fn sinc_peak_db(signal: &[[f32; 2]]) -> f32 {
    const FACTOR: usize = 16;
    const HALF: isize = 64;
    let mut peak = 0.0f64;
    for channel in 0..2 {
        for n in HALF as usize..signal.len() - HALF as usize {
            for phase in 0..FACTOR {
                let t = phase as f64 / FACTOR as f64;
                let value: f64 = (-HALF + 1..=HALF)
                    .map(|k| {
                        let x = k as f64 - t;
                        let window = 0.5 + 0.5 * (std::f64::consts::PI * x / HALF as f64).cos();
                        let sinc = if x == 0.0 {
                            1.0
                        } else {
                            (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                        };
                        f64::from(signal[(n as isize + k) as usize][channel]) * sinc * window
                    })
                    .sum();
                peak = peak.max(value.abs());
            }
        }
    }
    gain_to_db(peak as f32)
}

fn low_passed(signal: &[[f32; 2]], cutoff_hz: f32) -> Vec<[f32; 2]> {
    use crate::filter::{Design, Response, StateVariable};
    let stage =
        |q: f32| StateVariable::new(Design::new(Response::LowPass, cutoff_hz, q, RATE_HZ).unwrap());
    let mut filters: Vec<[StateVariable; 2]> = [0.541_196_1, 1.306_563]
        .iter()
        .map(|&q| [stage(q), stage(q)])
        .collect();
    signal
        .iter()
        .map(|frame| {
            [0, 1].map(|c| {
                filters
                    .iter_mut()
                    .fold(frame[c], |x, pair| pair[c].process(x))
            })
        })
        .collect()
}

fn noise(seed: u64, amplitude: f32, frames: usize) -> Vec<[f32; 2]> {
    let mut state = seed;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((state >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0) * amplitude
    };
    (0..frames).map(|_| [next(), next()]).collect()
}

#[test]
fn quiet_input_passes_delayed_by_the_reported_latency_bit_for_bit() {
    let mut limiter = Limiter::new(Controls::NEUTRAL, RATE_HZ).unwrap();
    let latency = limiter.latency_samples();
    assert_eq!(latency, 240 + DETECTOR_LATENCY);
    let input = noise(1, 0.5, 4800);
    let output = run(&mut limiter, &input, Controls::NEUTRAL);
    assert_eq!(&output[latency..], &input[..input.len() - latency]);
    assert!(output[..latency].iter().flatten().all(|&x| x == 0.0));
}

#[test]
fn intersample_peaks_stay_under_the_ceiling() {
    let controls = Controls {
        input_db: 12.0,
        ceiling_db: -1.0,
        release_ms: 50.0,
    };
    for (frequency_hz, phase) in [(12_000.0, FRAC_PI_4), (11_025.0, 0.3), (997.0, 0.0)] {
        let mut limiter = Limiter::new(controls, RATE_HZ).unwrap();
        let output = run(
            &mut limiter,
            &sine(frequency_hz, 1.0, phase, 9600),
            controls,
        );
        let peak_db = true_peak_db(&output);
        assert!(peak_db <= -1.0 + 1e-3, "{frequency_hz} Hz: {peak_db} dBTP");
        let reconstructed_db = sinc_peak_db(&output[2400..]);
        assert!(
            reconstructed_db <= -1.0 + 1e-3,
            "{frequency_hz} Hz: {reconstructed_db} dB reconstructed"
        );
    }
}

#[test]
fn loud_noise_bursts_never_exceed_the_ceiling() {
    let controls = Controls {
        input_db: 18.0,
        ceiling_db: -0.3,
        release_ms: 20.0,
    };
    let mut limiter = Limiter::new(controls, RATE_HZ).unwrap();
    let mut input = noise(7, 0.05, 48_000);
    for burst in input.chunks_mut(4000).step_by(2) {
        for frame in burst.iter_mut() {
            *frame = frame.map(|x| x * 20.0);
        }
    }
    let output = run(&mut limiter, &input, controls);
    let peak_db = true_peak_db(&output);
    assert!(peak_db <= -0.3 + 1e-3, "{peak_db} dBTP");
    let band_limited = low_passed(&input, 16_000.0);
    let mut limiter = Limiter::new(controls, RATE_HZ).unwrap();
    let output = run(&mut limiter, &band_limited, controls);
    let reconstructed_db = sinc_peak_db(&output[..12_000]);
    assert!(
        reconstructed_db <= -0.3 + 0.1,
        "{reconstructed_db} dB reconstructed"
    );
}

#[test]
fn impulses_and_squares_keep_their_sample_peaks_under_the_ceiling_at_every_rate() {
    let controls = Controls {
        input_db: 3.0,
        ceiling_db: 0.0,
        release_ms: 10.0,
    };
    for rate_hz in [22_050.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        let mut limiter = Limiter::new(controls, rate_hz).unwrap();
        let lookahead = ((LOOKAHEAD_MS * 1e-3 * rate_hz).round() as usize) / 2 * 2;
        assert_eq!(limiter.latency_samples(), lookahead + DETECTOR_LATENCY);
        let mut input = vec![[0.0f32; 2]; 8192];
        input[100] = [1.0, -1.0];
        for (n, frame) in input.iter_mut().enumerate().skip(2000) {
            let x = if (n / 40) % 2 == 0 { 1.0 } else { -1.0 };
            *frame = [x, x];
        }
        let output = run(&mut limiter, &input, controls);
        let peak = output.iter().flatten().fold(0.0f32, |p, x| p.max(x.abs()));
        assert!(peak <= 1.0, "{rate_hz} Hz: sample peak {peak}");
    }
}

#[test]
fn lowering_the_ceiling_mid_stream_never_lets_the_output_past_the_current_ceiling() {
    let input = sine(1000.0, 1.0, 0.0, 19_200);
    let mut limiter = Limiter::new(Controls::NEUTRAL, RATE_HZ).unwrap();
    for (n, &frame) in input.iter().enumerate() {
        let ceiling_db = match n {
            0..4800 => 0.0,
            4800..9600 => -12.0,
            _ => -12.0 + 12.0 * ((n - 9600) as f32 / 9600.0),
        };
        let controls = Controls {
            input_db: 0.0,
            ceiling_db,
            release_ms: 50.0,
        };
        let output = limiter.process(frame, controls);
        let limit = db_to_gain(ceiling_db) * (1.0 + 1e-6);
        assert!(
            output.iter().all(|x| x.abs() <= limit),
            "sample {n}: {output:?} over {ceiling_db} dB"
        );
    }
}

#[test]
fn non_finite_and_huge_samples_never_break_the_ceiling() {
    for input_db in [0.0, 36.0] {
        let controls = Controls {
            input_db,
            ceiling_db: -1.0,
            release_ms: 100.0,
        };
        let mut limiter = Limiter::new(controls, RATE_HZ).unwrap();
        let mut input = noise(4, 0.01, 4000);
        input[10] = [f32::NAN, f32::INFINITY];
        input[20] = [f32::MAX, -f32::MAX];
        input[30] = [1e20, -1e12];
        let output = run(&mut limiter, &input, controls);
        let limit = db_to_gain(-1.0) * (1.0 + 1e-6);
        assert!(
            output
                .iter()
                .flatten()
                .all(|x| x.is_finite() && x.abs() <= limit),
            "{input_db} dB"
        );
    }
}

#[test]
fn a_held_tone_settles_at_the_ceiling_and_releases_with_the_release_time() {
    let controls = Controls {
        input_db: 6.0,
        ceiling_db: -6.0,
        release_ms: 100.0,
    };
    let mut limiter = Limiter::new(controls, RATE_HZ).unwrap();
    run(&mut limiter, &sine(1000.0, 1.0, 0.0, 48_000), controls);
    let settled = f64::from(limiter.gain_reduction_db());
    assert!((settled - 12.0).abs() <= 0.05, "{settled}");
    let hold = (LOOKAHEAD_MS * 1e-3 * RATE_HZ) as usize + 2 + DETECTOR_LATENCY;
    let mut released = Vec::new();
    for _ in 0..hold + 4800 {
        limiter.process([0.0; 2], controls);
        released.push(f64::from(limiter.gain_reduction_db()) / settled);
    }
    let tail = &released[hold..];
    let expected: Vec<f64> = (0..tail.len())
        .map(|n| (-(n as f64 + 1.0) / 4800.0).exp())
        .collect();
    let error = tail
        .iter()
        .zip(&expected)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max);
    assert!(error <= 2e-3, "release curve off by {error}");
}

#[test]
fn stereo_channels_share_one_gain() {
    let controls = Controls {
        input_db: 12.0,
        ..Controls::NEUTRAL
    };
    let mut limiter = Limiter::new(controls, RATE_HZ).unwrap();
    let input: Vec<[f32; 2]> = sine(500.0, 1.0, 0.0, 9600)
        .into_iter()
        .map(|[x, _]| [x, 0.01 * x])
        .collect();
    let output = run(&mut limiter, &input, controls);
    for frame in &output[4800..] {
        assert!((frame[1] - 0.01 * frame[0]).abs() <= 1e-6 * frame[0].abs().max(1e-3));
    }
}

#[test]
fn reset_clears_history_and_releases_the_gain() {
    let controls = Controls {
        input_db: 24.0,
        ..Controls::NEUTRAL
    };
    let mut limiter = Limiter::new(controls, RATE_HZ).unwrap();
    run(&mut limiter, &noise(2, 1.0, 2000), controls);
    limiter.reset();
    assert_eq!(limiter.gain_reduction_db(), 0.0);
    let output = run(&mut limiter, &vec![[0.0; 2]; 1000], Controls::NEUTRAL);
    assert!(output.iter().flatten().all(|&x| x == 0.0));
}

#[test]
fn invalid_construction_is_rejected_and_bad_controls_stay_finite() {
    assert!(Limiter::new(Controls::NEUTRAL, f32::NAN).is_none());
    assert!(Limiter::new(Controls::NEUTRAL, 10.0).is_none());
    let mut limiter = Limiter::new(Controls::NEUTRAL, RATE_HZ).unwrap();
    let broken = Controls {
        input_db: f32::NAN,
        ceiling_db: f32::NAN,
        release_ms: -1.0,
    };
    let output = run(&mut limiter, &noise(3, 1.0, 2000), broken);
    assert!(output.iter().flatten().all(|x| x.is_finite()));
}

#[test]
fn applied_gain_matches_the_attenuation_when_the_ceiling_drops() {
    let level = 0.1_f32;
    let steady = [[level, -level]; 4800];
    let high = Controls {
        ceiling_db: 0.0,
        ..Controls::NEUTRAL
    };
    let low = Controls {
        ceiling_db: -26.0,
        ..Controls::NEUTRAL
    };
    let mut limiter = Limiter::new(high, RATE_HZ).unwrap();
    run(&mut limiter, &steady, high);
    assert_eq!(limiter.applied_gain(), 1.0);
    let mut envelope_lagged = false;
    for &frame in &steady {
        let output = limiter.process(frame, low);
        let attenuation_db = gain_to_db(level) - gain_to_db(output[0].abs());
        let applied_db = -gain_to_db(limiter.applied_gain());
        assert!(
            (applied_db - attenuation_db).abs() < 1e-3,
            "{applied_db} vs {attenuation_db}"
        );
        envelope_lagged |= limiter.gain_reduction_db() < applied_db - 1.0;
    }
    assert!(envelope_lagged);
    assert!(-gain_to_db(limiter.applied_gain()) > 5.0);
    limiter.reset();
    assert_eq!(limiter.applied_gain(), 1.0);
}
