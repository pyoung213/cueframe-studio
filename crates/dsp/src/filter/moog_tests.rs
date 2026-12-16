use super::*;

const RATE_HZ: f32 = 48_000.0;
const SMALL: f32 = 1e-4;

fn settings(tap: Tap, cutoff_hz: f32, resonance: f32) -> Settings {
    Settings {
        cutoff_hz,
        resonance,
        tap,
        ..Settings::NEUTRAL
    }
}

fn render(filter: &mut Moog, input: &[f32], settings: Settings) -> Vec<f32> {
    input.iter().map(|&x| filter.process(x, settings)).collect()
}

fn impulse_response(settings: Settings, frames: usize, rate_hz: f32, factor: usize) -> Vec<f64> {
    let mut filter = Moog::new(rate_hz, factor).unwrap();
    (0..frames)
        .map(|n| {
            let x = if n == 0 { SMALL } else { 0.0 };
            f64::from(filter.process(x, settings)) / f64::from(SMALL)
        })
        .collect()
}

fn spectrum(response: &[f64], frequency_hz: f64, rate_hz: f32) -> (f64, f64) {
    let omega = std::f64::consts::TAU * frequency_hz / f64::from(rate_hz);
    response
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |(re, im), (n, &x)| {
            let phase = omega * n as f64;
            (re + x * phase.cos(), im - x * phase.sin())
        })
}

fn magnitude_db(response: &[f64], frequency_hz: f64, rate_hz: f32) -> f64 {
    let (re, im) = spectrum(response, frequency_hz, rate_hz);
    10.0 * (re * re + im * im).log10()
}

fn tone_db(signal: &[f32], frequency_hz: f64, rate_hz: f32) -> f64 {
    let response: Vec<f64> = signal
        .iter()
        .map(|&x| f64::from(x) * 2.0 / signal.len() as f64)
        .collect();
    magnitude_db(&response, frequency_hz, rate_hz)
}

fn sine(frequency_hz: f64, amplitude: f64, frames: usize, rate_hz: f32) -> Vec<f32> {
    (0..frames)
        .map(|n| {
            (amplitude
                * (std::f64::consts::TAU * frequency_hz * n as f64 / f64::from(rate_hz)).sin())
                as f32
        })
        .collect()
}

fn prototype_db(frequency_hz: f64, cutoff_hz: f64, k: f64, rate_hz: f64) -> f64 {
    let w = (std::f64::consts::PI * frequency_hz / rate_hz).tan()
        / (std::f64::consts::PI * cutoff_hz / rate_hz).tan();
    let (mut re, mut im) = (1.0, 0.0);
    for _ in 0..4 {
        (re, im) = (re - im * w, im + re * w);
    }
    re += k;
    -10.0 * (re * re + im * im).log10()
}

fn peak(signal: &[f32]) -> f32 {
    signal.iter().fold(0.0f32, |p, x| p.max(x.abs()))
}

fn zero_crossing_hz(signal: &[f32], rate_hz: f32) -> f64 {
    let ups: Vec<f64> = signal
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
        .map(|(n, w)| n as f64 + f64::from(-w[0] / (w[1] - w[0])))
        .collect();
    (ups.len() - 1) as f64 * f64::from(rate_hz) / (ups[ups.len() - 1] - ups[0])
}

fn audible_prototype_error_db(
    factor: usize,
    rate_hz: f32,
    cutoff_hz: f32,
    resonance: f32,
    highest_hz: f64,
    floor_db: f64,
) -> f64 {
    let response = impulse_response(
        settings(Tap::LowPass24, cutoff_hz, resonance),
        4 * rate_hz as usize,
        rate_hz,
        factor,
    );
    let high_rate_hz = f64::from(rate_hz) * factor as f64;
    (0..=64)
        .map(|step| 20.0 * (highest_hz / 20.0).powf(f64::from(step) / 64.0))
        .map(|frequency_hz| {
            let expected = prototype_db(
                frequency_hz,
                f64::from(cutoff_hz),
                4.0 * f64::from(resonance),
                high_rate_hz,
            );
            if expected < floor_db {
                0.0
            } else {
                (magnitude_db(&response, frequency_hz, rate_hz) - expected).abs()
            }
        })
        .inspect(|error| assert!(error.is_finite(), "{cutoff_hz} Hz at {resonance}: {error}"))
        .fold(0.0, f64::max)
}

#[test]
fn the_small_signal_response_is_the_bilinear_analog_ladder_at_any_rate() {
    for rate_hz in [44_100.0f32, 48_000.0, 96_000.0] {
        for cutoff_hz in [50.0f32, 700.0, 6000.0, 0.45 * rate_hz] {
            for resonance in [0.0f32, 0.5, 0.95] {
                let error = audible_prototype_error_db(
                    1,
                    rate_hz,
                    cutoff_hz,
                    resonance,
                    0.45 * f64::from(rate_hz),
                    -90.0,
                );
                assert!(
                    error <= 0.01,
                    "{rate_hz}: {cutoff_hz} Hz at {resonance} off by {error} dB"
                );
            }
        }
    }
}

#[test]
fn oversampling_keeps_the_passband_on_the_analog_ladder() {
    for factor in [2, 4] {
        for cutoff_hz in [300.0f32, 4000.0, 0.45 * RATE_HZ] {
            for resonance in [0.0f32, 0.9] {
                let error = audible_prototype_error_db(
                    factor,
                    RATE_HZ,
                    cutoff_hz,
                    resonance,
                    0.4 * f64::from(RATE_HZ),
                    -60.0,
                );
                assert!(
                    error <= 0.05,
                    "{factor}x: {cutoff_hz} Hz at {resonance} off by {error} dB"
                );
            }
        }
    }
}

#[test]
fn oversampling_loses_about_a_tenth_of_a_decibel_at_the_top_cutoff() {
    let top_hz = 0.45 * RATE_HZ;
    for factor in [2, 4] {
        for resonance in [0.0f32, 0.9] {
            let response = impulse_response(
                settings(Tap::LowPass24, top_hz, resonance),
                4 * RATE_HZ as usize,
                RATE_HZ,
                factor,
            );
            let expected = prototype_db(
                f64::from(top_hz),
                f64::from(top_hz),
                4.0 * f64::from(resonance),
                f64::from(RATE_HZ) * factor as f64,
            );
            let loss = expected - magnitude_db(&response, f64::from(top_hz), RATE_HZ);
            assert!(
                (0.0..=0.15).contains(&loss),
                "{factor}x at {resonance}: {loss} dB"
            );
        }
    }
}

#[test]
fn latency_is_the_oversampler_round_trip() {
    for factor in FACTORS {
        let filter = Moog::new(RATE_HZ, factor).unwrap();
        assert_eq!(filter.factor(), factor);
        assert_eq!(
            filter.latency(),
            Oversampler::new(factor).unwrap().latency()
        );
    }
    assert_eq!(Moog::new(RATE_HZ, 1).unwrap().latency(), 0);
}

#[test]
fn slopes_and_peaks_match_each_tap() {
    let cases = [
        (Tap::LowPass24, 100.0f32, 1600.0, -24.0),
        (Tap::LowPass12, 100.0, 1600.0, -12.0),
        (Tap::BandPass12, 100.0, 1600.0, -6.0),
        (Tap::BandPass24, 100.0, 1600.0, -12.0),
        (Tap::BandPass12, 2000.0, 30.0, 6.0),
        (Tap::BandPass24, 2000.0, 30.0, 12.0),
        (Tap::HighPass12, 2000.0, 30.0, 12.0),
        (Tap::HighPass24, 300.0, 30.0, 24.0),
    ];
    for (tap, cutoff_hz, low_hz, slope_db) in cases {
        let response = impulse_response(settings(tap, cutoff_hz, 0.0), 48_000, RATE_HZ, 1);
        let measured = magnitude_db(&response, 2.0 * low_hz, RATE_HZ)
            - magnitude_db(&response, low_hz, RATE_HZ);
        assert!(
            (measured - slope_db).abs() <= 0.5,
            "{tap:?}: {measured} dB/oct"
        );
    }
    for tap in [Tap::BandPass12, Tap::BandPass24] {
        let response = impulse_response(settings(tap, 1000.0, 0.0), 48_000, RATE_HZ, 1);
        let at_cutoff = magnitude_db(&response, 1000.0, RATE_HZ);
        assert!(
            at_cutoff.abs() <= 0.01,
            "{tap:?}: {at_cutoff} dB at the cutoff"
        );
    }
    for tap in [Tap::HighPass12, Tap::HighPass24] {
        let response = impulse_response(settings(tap, 200.0, 0.0), 48_000, RATE_HZ, 1);
        let passband = magnitude_db(&response, 12_000.0, RATE_HZ);
        assert!(passband.abs() <= 0.01, "{tap:?}: {passband} dB passband");
    }
}

#[test]
fn compensation_restores_the_bass_that_resonance_takes() {
    for resonance in [0.0f32, 0.5, 0.95] {
        let k = feedback(resonance);
        for (compensation, expected_db) in [(0.0f32, -20.0 * (1.0 + k).log10()), (1.0, 0.0)] {
            let low = Settings {
                compensation,
                ..settings(Tap::LowPass24, 2000.0, resonance)
            };
            let response = impulse_response(low, 48_000, RATE_HZ, 1);
            let bass = magnitude_db(&response, 20.0, RATE_HZ);
            assert!(
                (bass - expected_db).abs() <= 0.01,
                "{resonance}, {compensation}: {bass} dB"
            );
            let high = Settings {
                compensation,
                ..settings(Tap::HighPass24, 200.0, resonance)
            };
            let response = impulse_response(high, 48_000, RATE_HZ, 1);
            let treble = magnitude_db(&response, 12_000.0, RATE_HZ);
            assert!(
                treble.abs() <= 0.01,
                "{resonance}, {compensation}: high pass {treble} dB"
            );
        }
    }
}

#[test]
fn drive_saturates_without_changing_the_small_signal_gain() {
    for drive in [0.0f32, 0.5, 1.0] {
        let input = sine(100.0, 1e-4, 48_000, RATE_HZ);
        let mut filter = Moog::new(RATE_HZ, 1).unwrap();
        let output = render(
            &mut filter,
            &input,
            Settings {
                drive,
                ..settings(Tap::LowPass24, 8000.0, 0.0)
            },
        );
        let gain_db =
            tone_db(&output[24_000..], 100.0, RATE_HZ) - tone_db(&input[24_000..], 100.0, RATE_HZ);
        assert!(gain_db.abs() <= 0.01, "drive {drive}: {gain_db} dB");
    }
    assert!((20.0 * drive_gain(1.0).log10() - f64::from(MAX_DRIVE_DB)).abs() <= 1e-9);
}

#[test]
fn louder_input_never_comes_out_quieter_and_only_odd_harmonics_appear() {
    let mut previous = f64::NEG_INFINITY;
    let mut loudest = 0.0f32;
    for level in [0.01f64, 0.1, 0.5, 1.0, 2.0, 5.0, 20.0, 100.0, 1e4] {
        let input = sine(100.0, level, 48_000, RATE_HZ);
        let mut filter = Moog::new(RATE_HZ, 2).unwrap();
        let output = render(
            &mut filter,
            &input,
            Settings {
                drive: 1.0,
                ..settings(Tap::LowPass24, 5000.0, 0.0)
            },
        );
        let tail = &output[24_000..];
        let fundamental = tone_db(tail, 100.0, RATE_HZ);
        assert!(
            fundamental >= previous - 0.01,
            "{level}: {fundamental} dB after {previous} dB"
        );
        previous = fundamental;
        loudest = loudest.max(peak(tail));
        let second = tone_db(tail, 200.0, RATE_HZ) - fundamental;
        assert!(second <= -200.0, "{level}: H2 {second} dB");
    }
    assert!(loudest < 0.2, "saturated level {loudest}");
}

#[test]
fn oversampling_pushes_down_the_images_of_saturation() {
    let image = |factor: usize| {
        let input = sine(7000.0, 0.5, 48_000, RATE_HZ);
        let mut filter = Moog::new(RATE_HZ, factor).unwrap();
        let output = render(
            &mut filter,
            &input,
            Settings {
                drive: 1.0,
                ..settings(Tap::LowPass24, 18_000.0, 0.3)
            },
        );
        let tail = &output[24_000..];
        tone_db(tail, 13_000.0, RATE_HZ) - tone_db(tail, 7000.0, RATE_HZ)
    };
    let (once, twice, four) = (image(1), image(2), image(4));
    assert!(once > -25.0, "1x image {once} dB");
    assert!(twice <= -50.0, "2x image {twice} dB");
    assert!(four <= -90.0, "4x image {four} dB");
}

#[test]
fn resonance_one_is_the_self_oscillation_threshold() {
    let windows = |resonance: f32| {
        let mut filter = Moog::new(RATE_HZ, 1).unwrap();
        let mut input = vec![0.0; 144_000];
        input[0] = 0.01;
        let output = render(
            &mut filter,
            &input,
            settings(Tap::LowPass24, 1000.0, resonance),
        );
        output.chunks(48_000).map(peak).collect::<Vec<_>>()
    };
    for resonance in [0.9f32, 0.99, 0.999] {
        let levels = windows(resonance);
        assert!(
            levels
                .windows(2)
                .all(|pair| pair[1] < pair[0] || pair[1] == 0.0)
                && levels[1] < levels[0],
            "{resonance}: {levels:?}"
        );
    }
    let growing = windows(1.01);
    assert!(growing[2] >= 0.04 && growing[1] > 1e-3, "1.01: {growing:?}");
}

#[test]
fn self_oscillation_sits_on_the_cutoff_and_saturation_pulls_it_flat() {
    for factor in [1, 2] {
        for cutoff_hz in [1000.0f32, 5000.0, 15_000.0, 21_000.0] {
            let pitch = |resonance: f32| {
                let mut filter = Moog::new(RATE_HZ, factor).unwrap();
                let output = render(
                    &mut filter,
                    &vec![0.0; 144_000],
                    settings(Tap::LowPass24, cutoff_hz, resonance),
                );
                zero_crossing_hz(&output[96_000..], RATE_HZ) / f64::from(cutoff_hz) - 1.0
            };
            let (edge, strong) = (pitch(1.01), pitch(1.2));
            assert!(
                (-0.005..=0.0).contains(&edge),
                "{factor}x {cutoff_hz} Hz at 1.01: {edge}"
            );
            assert!(
                (-0.04..=-0.004).contains(&strong),
                "{factor}x {cutoff_hz} Hz at 1.2: {strong}"
            );
        }
    }
}

#[test]
fn self_oscillation_starts_from_silence_quickly() {
    for (factor, cutoff_hz, within_s) in [1, 2].into_iter().flat_map(|factor| {
        [
            (factor, 100.0f32, 0.7),
            (factor, 1000.0, 0.07),
            (factor, 5000.0, 0.015),
        ]
    }) {
        let mut filter = Moog::new(RATE_HZ, factor).unwrap();
        let output = render(
            &mut filter,
            &vec![0.0; 144_000],
            settings(Tap::LowPass24, cutoff_hz, 1.2),
        );
        let level = peak(&output[96_000..]);
        let start = output.iter().position(|x| x.abs() >= 0.5 * level).unwrap();
        assert!(level >= 0.15, "{cutoff_hz} Hz: level {level}");
        assert!(
            start as f64 / f64::from(RATE_HZ) <= within_s,
            "{cutoff_hz} Hz: starts at {start}"
        );
    }
}

#[test]
fn silence_below_the_threshold_stays_exactly_silent() {
    let mut filter = Moog::new(RATE_HZ, 2).unwrap();
    let output = render(
        &mut filter,
        &vec![0.0; 9600],
        Settings {
            drive: 1.0,
            compensation: 1.0,
            ..settings(Tap::HighPass24, 300.0, 0.99)
        },
    );
    assert!(output.iter().all(|&x| x == 0.0));
}

#[test]
fn reset_returns_to_a_fresh_filter() {
    let input = sine(220.0, 0.8, 4800, RATE_HZ);
    let ringing = Settings {
        drive: 0.7,
        ..settings(Tap::LowPass24, 900.0, 1.1)
    };
    let mut fresh = Moog::new(RATE_HZ, 2).unwrap();
    let expected = render(&mut fresh, &input, ringing);
    let mut used = Moog::new(RATE_HZ, 2).unwrap();
    render(&mut used, &input, ringing);
    used.reset();
    assert_eq!(render(&mut used, &input, ringing), expected);
}

#[test]
fn invalid_construction_is_refused() {
    assert!(Moog::new(RATE_HZ, 3).is_none());
    assert!(Moog::new(RATE_HZ, 8).is_none());
    assert!(Moog::new(f32::NAN, 1).is_none());
    assert!(Moog::new(20.0, 1).is_none());
}

#[test]
fn controls_clamp_and_non_finite_values_fall_back() {
    let mut filter = Moog::new(RATE_HZ, 1).unwrap();
    filter.process(0.0, settings(Tap::LowPass24, 1.0, 0.0));
    assert_eq!(filter.cutoff_hz(), MIN_CUTOFF_HZ);
    filter.process(0.0, settings(Tap::LowPass24, 1e6, 0.0));
    assert_eq!(filter.cutoff_hz(), MAX_CUTOFF_RATIO * RATE_HZ);
    filter.process(0.0, settings(Tap::LowPass24, 2500.0, 0.0));
    filter.process(0.0, settings(Tap::LowPass24, f32::NAN, 0.0));
    assert_eq!(filter.cutoff_hz(), 2500.0);
    assert_eq!(feedback(f32::NAN), 0.0);
    assert_eq!(
        feedback(5.0),
        SELF_OSCILLATION_FEEDBACK * f64::from(MAX_RESONANCE)
    );
    assert_eq!(drive_gain(f32::INFINITY), 1.0);
    let wild = Settings {
        drive: f32::NAN,
        compensation: f32::NAN,
        ..settings(Tap::HighPass24, 2500.0, f32::NAN)
    };
    for input in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(filter.process(input, wild), 0.0);
    }
    let output = filter.process(1e30, settings(Tap::LowPass24, 2500.0, 0.0));
    assert!(output.is_finite());
}

#[test]
fn each_stage_is_solved_exactly_from_any_guess() {
    for g in [1e-4f64, 0.3, 1.0, 2.98, 6.3, 25.0] {
        for drive in [-40.0f64, -3.0, -0.2, -0.124, 0.0, 1e-9, 0.7, 4.0, 60.0] {
            for guess in [-100.0f64, -3.0, -1.0, 0.0, drive, 1.0, 3.0, 100.0] {
                let (y, t) = solve_stage(drive, g, guess);
                assert_eq!(t, y.tanh());
                let residual = y + g * y.tanh() - drive;
                assert!(
                    residual.abs() <= 2e-12 * (1.0 + g) * (1.0 + drive.abs()),
                    "g {g}, drive {drive}, guess {guess}: {residual}"
                );
            }
        }
    }
}

#[test]
fn a_heavily_driven_tone_near_the_cutoff_never_collapses() {
    for factor in FACTORS {
        let mut previous = f64::NEG_INFINITY;
        for level in [0.01f64, 0.1, 0.25, 0.5, 1.0, 2.0, 8.0] {
            let input = sine(12_000.0, level, 9600, RATE_HZ);
            let mut filter = Moog::new(RATE_HZ, factor).unwrap();
            let driven = Settings {
                drive: 1.0,
                ..settings(Tap::LowPass24, 18_000.0, 0.0)
            };
            let output = render(&mut filter, &input, driven);
            let fundamental = tone_db(&output[4800..], 12_000.0, RATE_HZ);
            assert!(
                fundamental >= previous - 0.01,
                "{factor}x {level}: {fundamental} dB after {previous} dB"
            );
            previous = fundamental;
        }
    }
}

#[test]
fn the_newton_solve_and_the_bracketed_fallback_agree() {
    let mut seed = 0x1234_5678u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        f64::from(seed) / f64::from(u32::MAX) * 2.0 - 1.0
    };
    let mut compared = 0;
    for _ in 0..2000 {
        let mut kernel = Kernel::SILENT;
        kernel.state = std::array::from_fn(|_| 3.0 * next());
        kernel.nodes = std::array::from_fn(|_| 3.0 * next());
        kernel.tanh = kernel.nodes.map(f64::tanh);
        let g = 6.0 * (next() + 1.0);
        let k = 2.4 * (next() + 1.0);
        let target = 20.0 * next();
        let guesses = kernel.predict(target, g, k);
        let fallback = kernel.bracketed(target, g, k, guesses);
        let residual = fallback.nodes[0] + k * fallback.nodes[4] - target;
        assert!(residual.abs() <= 1e-9 * (1.0 + target.abs()), "{residual}");
        if let Some(fast) = kernel.newton(target, g, k, guesses) {
            compared += 1;
            for (a, b) in fast.nodes.iter().zip(&fallback.nodes) {
                assert!(
                    (a - b).abs() <= 1e-9 * (1.0 + a.abs()),
                    "{:?} vs {:?}",
                    fast.nodes,
                    fallback.nodes
                );
            }
        }
    }
    assert!(
        compared >= 1000,
        "Newton settled on only {compared} of 2000 states"
    );
    let mut ringing = Kernel::SILENT;
    ringing.state = [0.3, -0.2, 0.1, 0.05];
    let guesses = ringing.predict(0.8, 0.4, 3.0);
    let fast = ringing
        .newton(0.8, 0.4, 3.0, guesses)
        .expect("Newton settles");
    let fallback = ringing.bracketed(0.8, 0.4, 3.0, guesses);
    for (a, b) in fast.nodes.iter().zip(&fallback.nodes) {
        assert!(
            (a - b).abs() <= 1e-12,
            "{:?} vs {:?}",
            fast.nodes,
            fallback.nodes
        );
    }
}
