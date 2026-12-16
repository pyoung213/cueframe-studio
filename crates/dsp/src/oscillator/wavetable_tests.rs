use super::*;
use std::f64::consts::{PI, TAU};

const RATE_HZ: f32 = 48_000.0;
const SIZE: usize = 2048;
const WINDOW: usize = 4800;

fn cycle(shape: impl Fn(f64) -> f64) -> Vec<f32> {
    (0..SIZE)
        .map(|n| shape(n as f64 / SIZE as f64) as f32)
        .collect()
}

fn sine(harmonic: f64) -> Vec<f32> {
    cycle(|phase| (TAU * harmonic * phase).sin())
}

fn saw() -> Vec<f32> {
    cycle(|phase| 2.0 * phase - 1.0)
}

fn render(table: &Wavetable, frequency_hz: f32, position: f32, frames: usize) -> Vec<f32> {
    let mut oscillator = WavetableOscillator::new();
    oscillator.set_frequency(frequency_hz, RATE_HZ);
    oscillator.set_position(position);
    (0..frames).map(|_| oscillator.process(table)).collect()
}

fn power_at(samples: &[f32], frequency_hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &x) in samples.iter().enumerate() {
        let phase = TAU * frequency_hz * n as f64 / f64::from(RATE_HZ);
        re += f64::from(x) * phase.cos();
        im -= f64::from(x) * phase.sin();
    }
    let scale = 2.0 / samples.len() as f64;
    (re * scale).powi(2) + (im * scale).powi(2)
}

fn unwanted_db(samples: &[f32], fundamental_hz: f64) -> f64 {
    let total =
        2.0 * samples.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / samples.len() as f64;
    let harmonics: f64 = (1..)
        .map(|k| fundamental_hz * f64::from(k))
        .take_while(|&hz| hz < f64::from(RATE_HZ) / 2.0)
        .map(|hz| power_at(samples, hz))
        .sum();
    10.0 * ((total - harmonics).max(1e-30) / power_at(samples, fundamental_hz)).log10()
}

#[test]
fn invalid_tables_are_rejected() {
    assert!(Wavetable::new(&[]).is_none());
    assert!(Wavetable::new(&[vec![0.0; 1000]]).is_none());
    assert!(Wavetable::new(&[vec![0.0; 4]]).is_none());
    assert!(Wavetable::new(&[vec![0.0; MAX_TABLE_SIZE * 2]]).is_none());
    assert!(Wavetable::new(&[vec![0.0; 64], vec![0.0; 128]]).is_none());
    let mut broken = vec![0.0; 64];
    broken[3] = f32::NAN;
    assert!(Wavetable::new(&[broken]).is_none());
    let table = Wavetable::new(&[vec![0.0; 64], vec![1.0; 64]]).unwrap();
    assert_eq!((table.size(), table.frames()), (64, 2));
}

#[test]
fn a_sine_table_plays_the_sine_sample_for_sample() {
    let table = Wavetable::new(&[sine(1.0)]).unwrap();
    let output = render(&table, 1000.0, 0.0, 480);
    for (n, &x) in output.iter().enumerate() {
        let expected = (TAU * 1000.0 * n as f64 / f64::from(RATE_HZ)).sin();
        assert!((f64::from(x) - expected).abs() < 1e-5, "sample {n}: {x}");
    }
}

#[test]
fn every_kept_harmonic_stays_below_nyquist_within_one_octave_of_it() {
    let table = Wavetable::new(&[saw()]).unwrap();
    for frequency_hz in [
        20.0, 55.0, 440.0, 1000.0, 2950.0, 7000.0, 15_000.0, 23_000.0,
    ] {
        let increment = f64::from(frequency_hz / RATE_HZ);
        let harmonics = table.harmonics_for(increment) as f64;
        assert!(harmonics * increment <= 0.5, "{frequency_hz} Hz");
        assert!(
            harmonics == (SIZE / 2) as f64 || 2.0 * harmonics * increment > 0.5,
            "{frequency_hz} Hz keeps only {harmonics} harmonics"
        );
    }
}

#[test]
fn a_saw_table_keeps_its_fourier_series_and_adds_no_aliases() {
    let table = Wavetable::new(&[saw()]).unwrap();
    for (frequency_hz, ceiling_db) in [
        (100.0, -100.0),
        (480.0, -90.0),
        (2950.0, -90.0),
        (9000.0, -90.0),
    ] {
        let output = render(&table, frequency_hz, 0.0, WINDOW);
        let measured = unwanted_db(&output, f64::from(frequency_hz));
        assert!(measured < ceiling_db, "{frequency_hz} Hz: {measured} dB");
    }
    let output = render(&table, 480.0, 0.0, WINDOW);
    for k in 1..=5 {
        let expected = 2.0 / (PI * f64::from(k));
        let measured = power_at(&output, 480.0 * f64::from(k)).sqrt();
        let error_db = 20.0 * (measured / expected).log10();
        assert!(error_db.abs() < 0.01, "harmonic {k}: {error_db} dB");
    }
}

#[test]
fn position_blends_neighbouring_frames_and_clamps() {
    let table = Wavetable::new(&[sine(1.0), sine(3.0), vec![0.0; SIZE]]).unwrap();
    let blended = render(&table, 480.0, 0.25, WINDOW);
    for harmonic in [1.0, 3.0] {
        let level_db = 10.0 * power_at(&blended, 480.0 * harmonic).log10();
        assert!(
            (level_db - -6.02).abs() < 0.01,
            "harmonic {harmonic}: {level_db} dB"
        );
    }
    let last = render(&table, 480.0, 1.0, 64);
    assert!(last.iter().all(|&x| x == 0.0));
    assert_eq!(render(&table, 480.0, 7.0, 64), last);
    assert_eq!(
        render(&table, 480.0, f32::NAN, 64),
        render(&table, 480.0, 0.0, 64)
    );
}

#[test]
fn dc_is_removed_and_reset_restarts_the_phase() {
    let table = Wavetable::new(&[cycle(|phase| 0.5 + (TAU * phase).sin())]).unwrap();
    let output = render(&table, 480.0, 0.0, WINDOW);
    let mean = output.iter().map(|&x| f64::from(x)).sum::<f64>() / WINDOW as f64;
    assert!(mean.abs() < 1e-6, "{mean}");
    let mut oscillator = WavetableOscillator::new();
    oscillator.set_frequency(1000.0, RATE_HZ);
    let first: Vec<f32> = (0..64).map(|_| oscillator.process(&table)).collect();
    oscillator.reset(f64::NAN);
    let again: Vec<f32> = (0..64).map(|_| oscillator.process(&table)).collect();
    assert_eq!(first, again);
}

fn flat() -> Vec<f32> {
    cycle(|phase| {
        (1..=SIZE / 2)
            .map(|k| (TAU * k as f64 * phase).cos())
            .sum::<f64>()
            / (SIZE / 2) as f64
    })
}

fn error_db(table: &Wavetable, cycle: &[f32], frequency_hz: f32) -> f64 {
    let frames = 2400;
    let increment = f64::from(frequency_hz) / f64::from(RATE_HZ);
    let (level, fade) = table.blend_for(increment);
    let (re, im) = spectrum(cycle);
    let mut ideal = vec![0.0_f64; frames];
    let full = harmonics_at_level(SIZE, level);
    let kept = if level + 1 < table.levels.len() {
        harmonics_at_level(SIZE, level + 1)
    } else {
        full
    };
    for k in 1..=full {
        let weight = if k <= kept {
            1.0
        } else {
            1.0 - f64::from(fade)
        };
        let scale = 2.0 / SIZE as f64 * weight;
        let (a, b) = (re[k] * scale, -im[k] * scale);
        let (step_sin, step_cos) = (TAU * k as f64 * increment).sin_cos();
        let (mut cos, mut sin) = (1.0_f64, 0.0_f64);
        for value in ideal.iter_mut() {
            *value += a * cos + b * sin;
            (cos, sin) = (
                cos * step_cos - sin * step_sin,
                sin * step_cos + cos * step_sin,
            );
        }
    }
    let output = render(table, frequency_hz, 0.0, frames);
    let error: f64 = output
        .iter()
        .zip(&ideal)
        .map(|(&x, &y)| (f64::from(x) - y).powi(2))
        .sum::<f64>()
        / frames as f64;
    let power = ideal.iter().map(|y| y * y).sum::<f64>() / frames as f64;
    10.0 * (error.max(1e-30) / power).log10()
}

#[test]
fn every_level_stays_within_the_interpolation_error_budget() {
    let sweep: Vec<f32> = (0..30)
        .map(|step| 21.7 * 2.0_f32.powf(step as f32 / 3.0))
        .collect();
    for (name, cycle, ceiling_db) in [("saw", saw(), -80.0), ("flat", flat(), -66.0)] {
        let table = Wavetable::new(std::slice::from_ref(&cycle)).unwrap();
        let worst = sweep
            .iter()
            .map(|&hz| (error_db(&table, &cycle, hz), hz))
            .fold(
                (f64::MIN, 0.0),
                |worst, next| if next.0 > worst.0 { next } else { worst },
            );
        assert!(
            worst.0 < ceiling_db,
            "{name}: {} dB at {} Hz",
            worst.0,
            worst.1
        );
    }
}

#[test]
fn reads_wrap_through_the_guard_samples() {
    let table = Wavetable::new(&[sine(1.0)]).unwrap();
    let (level, _) = table.blend_for(1000.0 / f64::from(RATE_HZ));
    let level_size = table.levels[level].size as f64;
    for start in [0.5 / level_size, 1.0 - 0.5 / level_size, -1e-20] {
        let mut oscillator = WavetableOscillator::new();
        oscillator.set_frequency(1000.0, RATE_HZ);
        oscillator.reset(start);
        let first = oscillator.process(&table);
        let expected = (TAU * start.rem_euclid(1.0)).sin();
        assert!(
            (f64::from(first) - expected).abs() < 1e-5,
            "{start}: {first}"
        );
    }
}

#[test]
fn levels_crossfade_over_the_top_half_of_each_octave() {
    let table = Wavetable::new(&[saw()]).unwrap();
    let at = |octaves: f64| table.blend_for(2.0_f64.powf(octaves) / SIZE as f64);
    assert_eq!(at(-3.0), (0, 0.0));
    assert_eq!(at(4.25), (5, 0.0));
    let (level, fade) = at(4.75);
    assert_eq!(level, 5);
    assert!((fade - 0.5).abs() < 1e-6);
    assert_eq!(at(20.0), (table.levels.len() - 1, 0.0));
    assert_eq!(table.blend_for(f64::NAN), (0, 0.0));
}
