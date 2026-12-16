use super::*;
use std::f64::consts::PI;

const RATE_HZ: f32 = 48_000.0;
const SETTLE: usize = 480;
const WINDOW: usize = 4800;

type Series = fn(f64) -> f64;

fn render(shape: Shape, frequency_hz: f32, sync_hz: Option<f32>, frames: usize) -> Vec<f32> {
    let mut oscillator = Oscillator::new(shape);
    oscillator.set_frequency(frequency_hz, RATE_HZ);
    oscillator.set_sync(sync_hz, RATE_HZ);
    (0..frames).map(|_| oscillator.process()).collect()
}

fn naive(shape: Shape, frequency_hz: f32, sync_hz: Option<f32>, frames: usize) -> Vec<f32> {
    let increment = f64::from(frequency_hz / RATE_HZ);
    let master = sync_hz.map(|hz| f64::from(hz / RATE_HZ));
    let (mut phase, mut master_phase) = (0.0_f64, 0.0_f64);
    (0..frames)
        .map(|_| {
            let output = shape.value(phase) as f32;
            phase = (phase + increment).rem_euclid(1.0);
            if let Some(master) = master {
                master_phase += master;
                if master_phase >= 1.0 {
                    master_phase -= 1.0;
                    phase = master_phase / master * increment;
                }
            }
            output
        })
        .collect()
}

fn power_at(samples: &[f32], frequency_hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &x) in samples.iter().enumerate() {
        let phase = 2.0 * PI * frequency_hz * n as f64 / f64::from(RATE_HZ);
        re += f64::from(x) * phase.cos();
        im -= f64::from(x) * phase.sin();
    }
    let scale = 2.0 / samples.len() as f64;
    (re * scale).powi(2) + (im * scale).powi(2)
}

fn window(samples: &[f32]) -> &[f32] {
    &samples[SETTLE..SETTLE + WINDOW]
}

fn alias_db(samples: &[f32], fundamental_hz: f64) -> f64 {
    let window = window(samples);
    let mean = window.iter().map(|&x| f64::from(x)).sum::<f64>() / window.len() as f64;
    let total = 2.0 * window.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>()
        / window.len() as f64
        - 2.0 * mean * mean;
    let harmonics: f64 = (1..)
        .map(|k| fundamental_hz * f64::from(k))
        .take_while(|&hz| hz < f64::from(RATE_HZ) / 2.0)
        .map(|hz| power_at(window, hz))
        .sum();
    10.0 * ((total - harmonics) / power_at(window, fundamental_hz)).log10()
}

#[test]
fn low_harmonic_amplitudes_match_the_fourier_series_of_each_shape() {
    let fundamental_hz = 480.0;
    let cases: [(Shape, Series); 5] = [
        (Shape::Sine, |k| if k == 1.0 { 1.0 } else { 0.0 }),
        (Shape::Saw, |k| 2.0 / (PI * k)),
        (Shape::Pulse { width: 0.5 }, |k| {
            4.0 / (PI * k) * (PI * k * 0.5).sin().abs()
        }),
        (Shape::Pulse { width: 0.2 }, |k| {
            4.0 / (PI * k) * (PI * k * 0.2).sin().abs()
        }),
        (Shape::Triangle, |k| {
            if k % 2.0 == 1.0 {
                8.0 / (PI * PI * k * k)
            } else {
                0.0
            }
        }),
    ];
    for (shape, amplitude) in cases {
        let output = render(shape, fundamental_hz as f32, None, SETTLE + WINDOW);
        for k in 1..=5 {
            let expected = amplitude(f64::from(k));
            let measured = power_at(window(&output), fundamental_hz * f64::from(k)).sqrt();
            if expected > 1e-3 {
                let error_db = 20.0 * (measured / expected).log10();
                let tolerance_db = 0.03 * f64::from(k);
                assert!(
                    error_db.abs() < tolerance_db,
                    "{shape:?} harmonic {k}: {error_db} dB"
                );
            } else {
                assert!(measured < 1e-3, "{shape:?} harmonic {k}: {measured}");
            }
        }
    }
}

#[test]
fn band_limiting_lowers_aliases_against_the_naive_waveform() {
    let fundamental_hz = 2950.0;
    for (shape, improvement_db) in [
        (Shape::Saw, 12.0),
        (Shape::Pulse { width: 0.5 }, 12.0),
        (Shape::Pulse { width: 0.3 }, 12.0),
        (Shape::Triangle, 10.0),
    ] {
        let frames = SETTLE + WINDOW;
        let limited = alias_db(&render(shape, 2950.0, None, frames), fundamental_hz);
        let plain = alias_db(&naive(shape, 2950.0, None, frames), fundamental_hz);
        assert!(
            limited < plain - improvement_db,
            "{shape:?}: {limited} dB vs naive {plain} dB"
        );
    }
}

#[test]
fn hard_sync_is_band_limited_and_bounded() {
    let (master_hz, slave_hz) = (590.0, 1397.3);
    let frames = SETTLE + WINDOW;
    for shape in [
        Shape::Saw,
        Shape::Triangle,
        Shape::Sine,
        Shape::Pulse { width: 0.4 },
    ] {
        let synced = render(shape, slave_hz, Some(master_hz), frames);
        assert!(synced.iter().all(|x| x.abs() <= 1.2), "{shape:?}");
        let limited = alias_db(&synced, f64::from(master_hz));
        let plain = alias_db(
            &naive(shape, slave_hz, Some(master_hz), frames),
            f64::from(master_hz),
        );
        assert!(
            limited < plain - 6.0,
            "{shape:?}: {limited} dB vs naive {plain} dB"
        );
    }
}

#[test]
fn sync_corrects_slope_breaks_and_edges_after_the_reset() {
    let frames = SETTLE + WINDOW;
    for (shape, master_hz, slave_hz, ceiling_db) in [
        (Shape::Sine, 2950.0, 7013.0, -23.0),
        (Shape::Pulse { width: 0.02 }, 590.0, 9001.0, 25.0),
    ] {
        let synced = render(shape, slave_hz, Some(master_hz), frames);
        let measured = alias_db(&synced, f64::from(master_hz));
        assert!(measured < ceiling_db, "{shape:?}: {measured} dB");
    }
}

#[test]
fn sync_at_the_same_frequency_changes_nothing() {
    for shape in [Shape::Saw, Shape::Triangle, Shape::Pulse { width: 0.25 }] {
        let free = render(shape, 1000.0, None, 960);
        let synced = render(shape, 1000.0, Some(1000.0), 960);
        for (a, b) in free.iter().zip(&synced) {
            assert!((a - b).abs() < 1e-5, "{shape:?}");
        }
    }
}

#[test]
fn output_is_delayed_by_one_sample_and_pulse_width_sets_the_mean() {
    let output = render(Shape::Saw, 100.0, None, 4);
    assert!((output[0] - -0.5).abs() < 1e-2, "{}", output[0]);
    assert!((output[1] - -1.0).abs() < 1e-2);
    let pulse = render(Shape::Pulse { width: 0.25 }, 480.0, None, SETTLE + WINDOW);
    let mean = window(&pulse).iter().map(|&x| f64::from(x)).sum::<f64>() / WINDOW as f64;
    assert!((mean - -0.5).abs() < 1e-3, "{mean}");
}

#[test]
fn frequencies_clamp_below_half_the_sample_rate_and_invalid_rates_silence() {
    let shrill = render(Shape::Saw, 40_000.0, None, 256);
    assert!(shrill.iter().all(|x| x.is_finite() && x.abs() <= 1.5));
    let mut oscillator = Oscillator::new(Shape::Saw);
    oscillator.set_frequency(440.0, f32::NAN);
    oscillator.process();
    assert_eq!(oscillator.process(), -1.0);
}

fn largest_step(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

#[test]
fn shape_and_width_changes_land_as_band_limited_steps() {
    let mut oscillator = Oscillator::new(Shape::Pulse { width: 0.5 });
    oscillator.set_frequency(480.0, RATE_HZ);
    let mut output: Vec<f32> = (0..43).map(|_| oscillator.process()).collect();
    oscillator.set_shape(Shape::Pulse { width: 0.3 });
    output.extend((0..8).map(|_| oscillator.process()));
    assert!(output[43].abs() < 0.05, "{:?}", &output[40..48]);
    assert!(largest_step(&output[2..]) < 1.2, "{output:?}");
    let mut saw = Oscillator::new(Shape::Saw);
    saw.set_frequency(1800.0, RATE_HZ);
    let mut output: Vec<f32> = (0..10).map(|_| saw.process()).collect();
    saw.set_shape(Shape::Pulse { width: 0.5 });
    output.extend((0..4).map(|_| saw.process()));
    assert!(largest_step(&output[2..]) < 1.2, "{output:?}");
}

#[test]
fn retrigger_keeps_the_output_continuous() {
    let mut oscillator = Oscillator::new(Shape::Saw);
    oscillator.set_frequency(1000.0, RATE_HZ);
    let mut output: Vec<f32> = (0..6).map(|_| oscillator.process()).collect();
    oscillator.retrigger(0.0);
    output.extend((0..6).map(|_| oscillator.process()));
    assert!(output[2..].iter().all(|x| x.abs() > 0.05), "{output:?}");
    assert!(largest_step(&output[1..]) < 1.0, "{output:?}");
}

#[test]
fn non_finite_phases_restart_at_zero() {
    for phase in [f64::NAN, f64::INFINITY] {
        let mut oscillator = Oscillator::new(Shape::Saw);
        oscillator.set_frequency(1000.0, RATE_HZ);
        oscillator.reset(phase);
        let output: Vec<f32> = (0..64).map(|_| oscillator.process()).collect();
        assert_eq!(output, render(Shape::Saw, 1000.0, None, 64));
    }
}

#[test]
fn reset_restarts_from_the_given_phase() {
    let mut oscillator = Oscillator::new(Shape::Saw);
    oscillator.set_frequency(1000.0, RATE_HZ);
    let first: Vec<f32> = (0..64).map(|_| oscillator.process()).collect();
    oscillator.reset(0.0);
    let again: Vec<f32> = (0..64).map(|_| oscillator.process()).collect();
    assert_eq!(first, again);
}

#[test]
fn white_noise_is_flat_and_pink_noise_falls_three_db_per_octave() {
    let frames = 1 << 17;
    let mut white = WhiteNoise::new(7);
    let mut pink = PinkNoise::new(7);
    let white: Vec<f32> = (0..frames).map(|_| white.process()).collect();
    let pink: Vec<f32> = (0..frames).map(|_| pink.process()).collect();
    assert!(white.iter().all(|x| (-1.0..=1.0).contains(x)));
    let band_db = |samples: &[f32], centre_hz: f64| {
        let mut total = 0.0;
        for segment in samples.as_chunks::<WINDOW>().0 {
            for offset in -5..=5 {
                total += power_at(segment, centre_hz + 10.0 * f64::from(offset));
            }
        }
        10.0 * total.log10()
    };
    let white_tilt = band_db(&white, 8000.0) - band_db(&white, 125.0);
    assert!(white_tilt.abs() < 1.5, "white tilt {white_tilt} dB");
    let pink_tilt = band_db(&pink, 8000.0) - band_db(&pink, 125.0);
    assert!(
        (pink_tilt - -18.06).abs() < 1.5,
        "pink tilt {pink_tilt} dB over 6 octaves"
    );
    assert!(pink.iter().all(|x| x.abs() < 1.0));
}
