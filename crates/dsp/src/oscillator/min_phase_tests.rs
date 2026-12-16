use super::*;
use std::f64::consts::TAU;
use std::sync::LazyLock;

static TABLE: LazyLock<Arc<MinBlep>> = LazyLock::new(|| Arc::new(MinBlep::new()));

const SHAPES: [MinPhaseShape; 6] = [
    MinPhaseShape::Saw,
    MinPhaseShape::Pulse,
    MinPhaseShape::QuarterPulse,
    MinPhaseShape::EighthPulse,
    MinPhaseShape::FallingRamp,
    MinPhaseShape::Triangle,
];

fn oscillator(shape: MinPhaseShape, frequency_hz: f32, rate_hz: f32) -> MinPhaseOscillator {
    let mut oscillator = MinPhaseOscillator::new(Arc::clone(&TABLE), shape);
    oscillator.set_frequency(frequency_hz, rate_hz);
    oscillator.reset(0.0);
    oscillator
}

fn render(oscillator: &mut MinPhaseOscillator, frames: usize) -> Vec<f32> {
    (0..frames).map(|_| oscillator.process()).collect()
}

fn note_hz(note: u8) -> f32 {
    440.0 * 2.0_f32.powf((f32::from(note) - 69.0) / 12.0)
}

fn harmonic(samples: &[f32], cycles: f64) -> (f64, f64) {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &x) in samples.iter().enumerate() {
        let angle = TAU * cycles * n as f64 / samples.len() as f64;
        re += f64::from(x) * angle.cos();
        im -= f64::from(x) * angle.sin();
    }
    let scale = 2.0 / samples.len() as f64;
    (re * scale, im * scale)
}

fn series(shape: MinPhaseShape, k: f64) -> f64 {
    let odd = k % 2.0 == 1.0;
    let pulse = |width: f64| 4.0 / (PI * k) * (PI * k * width).sin().abs();
    match shape {
        MinPhaseShape::Saw => 2.0 / (PI * k),
        MinPhaseShape::Pulse => pulse(0.5),
        MinPhaseShape::QuarterPulse => pulse(0.25),
        MinPhaseShape::EighthPulse => pulse(0.125),
        MinPhaseShape::FallingRamp if odd => {
            2.0 * ((PI * k).powi(-2) + 4.0 * (PI * k).powi(-4)).sqrt()
        }
        MinPhaseShape::Triangle if odd => 8.0 / (PI * k).powi(2),
        _ => 0.0,
    }
}

#[test]
fn harmonic_levels_follow_the_fourier_series_of_each_shape() {
    let (rate_hz, period) = (48_000.0, 128);
    for shape in SHAPES {
        let mut oscillator = oscillator(shape, rate_hz / period as f32, rate_hz);
        let output = render(&mut oscillator, 256 + 32 * period);
        let window = &output[256..];
        let fundamental = series(shape, 1.0);
        assert!(
            harmonic(window, 0.0).0.abs() / 2.0 < 1e-5 * fundamental,
            "{shape:?} DC"
        );
        for k in 1..=40 {
            let (re, im) = harmonic(window, 32.0 * f64::from(k));
            let measured = re.hypot(im);
            let expected = series(shape, f64::from(k));
            if expected > 1e-9 {
                let error_db = 20.0 * (measured / expected).log10();
                assert!(
                    error_db.abs() < 0.01,
                    "{shape:?} harmonic {k}: {error_db} dB"
                );
            } else {
                let level_db = 20.0 * (measured / fundamental).log10();
                assert!(level_db < -90.0, "{shape:?} harmonic {k}: {level_db} dB");
            }
        }
    }
}

fn blackman_harris(n: usize, size: usize) -> f64 {
    let x = TAU * n as f64 / size as f64;
    0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() - 0.01168 * (3.0 * x).cos()
}

fn worst_alias_db(samples: &[f32], fundamental_hz: f64, rate_hz: f64) -> f64 {
    let size = samples.len();
    let mut re: Vec<f64> = samples
        .iter()
        .enumerate()
        .map(|(n, &x)| f64::from(x) * blackman_harris(n, size))
        .collect();
    let mut im = vec![0.0; size];
    fft::transform(&mut re, &mut im, false);
    let bin_hz = rate_hz / size as f64;
    let magnitude = |bin: usize| re[bin].hypot(im[bin]);
    let centre = (fundamental_hz / bin_hz).round() as usize;
    let fundamental = (centre - 3..=centre + 3).map(magnitude).fold(0.0, f64::max);
    let near_harmonic = |hz: f64| {
        let k = (hz / fundamental_hz).round().max(1.0);
        k * fundamental_hz < rate_hz / 2.0 && (hz - k * fundamental_hz).abs() <= 6.0 * bin_hz
    };
    let worst = (7..size / 2)
        .map(|bin| (bin as f64 * bin_hz, bin))
        .filter(|&(hz, _)| hz < 20_000.0 && !near_harmonic(hz))
        .map(|(_, bin)| magnitude(bin))
        .fold(0.0, f64::max);
    20.0 * (worst / fundamental).log10()
}

fn sweep_pitches_hz() -> impl Iterator<Item = f32> {
    let steps = (0..30).map(|step| 127.0 - 3.07 * step as f32);
    let pitches = steps.map(|note| 440.0 * 2.0_f32.powf((note - 69.0) / 12.0));
    pitches.chain([12_075.0, 8050.0, 6040.0, 3450.0])
}

fn sweep_worst_alias_db(shape: MinPhaseShape, rate_hz: f32, size: usize) -> f64 {
    sweep_pitches_hz()
        .map(|frequency_hz| {
            let mut oscillator = oscillator(shape, frequency_hz, rate_hz);
            let output = render(&mut oscillator, 256 + size);
            worst_alias_db(&output[256..], f64::from(frequency_hz), f64::from(rate_hz))
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

#[test]
fn aliases_below_twenty_kilohertz_stay_under_the_ceiling_at_each_rate_and_pitch() {
    for (rate_hz, size, ceiling_db) in [
        (44_100.0, 1 << 15, -68.0),
        (48_000.0, 1 << 15, -75.0),
        (96_000.0, 1 << 16, -83.0),
    ] {
        for shape in SHAPES {
            let worst = sweep_worst_alias_db(shape, rate_hz, size);
            assert!(worst < ceiling_db, "{shape:?} at {rate_hz} Hz: {worst} dB");
        }
    }
}

#[test]
fn the_alias_measure_sees_the_aliases_of_a_naive_saw() {
    let (rate_hz, fundamental_hz) = (44_100.0, f64::from(note_hz(103)));
    let increment = fundamental_hz / rate_hz;
    let naive: Vec<f32> = (0..1 << 15)
        .map(|n| MinPhaseShape::Saw.value((n as f64 * increment).rem_euclid(1.0)) as f32)
        .collect();
    let worst = worst_alias_db(&naive, fundamental_hz, rate_hz);
    assert!(worst > -40.0, "{worst} dB");
}

#[test]
fn an_edge_has_no_ringing_before_it_and_settles_quickly_after() {
    let (rate_hz, frequency_hz) = (48_000.0_f32, 97.0_f32);
    let mut saw = oscillator(MinPhaseShape::Saw, frequency_hz, rate_hz);
    saw.reset(0.5);
    let output = render(&mut saw, 1200);
    let increment = f64::from(frequency_hz) / f64::from(rate_hz);
    let last_before = (1.0 / increment - TABLE.delay_samples()).floor() as usize;
    let curvature = |n: usize| f64::from(output[n + 1] - 2.0 * output[n] + output[n - 1]).abs();
    assert!((120..last_before).all(|n| curvature(n) < 1e-5));
    let crossing = (last_before..).find(|&n| output[n] < 0.0).unwrap();
    assert!(crossing - last_before <= 4, "{}", crossing - last_before);
    let trough = output[last_before..last_before + 16]
        .iter()
        .fold(0.0_f32, |a, &b| a.min(b));
    assert!((trough - -1.26).abs() < 0.02, "{trough}");
    assert!((last_before + MIN_BLEP_TAPS..2 * last_before).all(|n| curvature(n) < 1e-5));
}

#[test]
fn each_shape_starts_at_its_design_origin() {
    for (shape, start, slope) in [
        (MinPhaseShape::Sine, 0.0, TAU),
        (MinPhaseShape::Saw, 0.0, 2.0),
        (MinPhaseShape::Triangle, 0.0, 4.0),
        (MinPhaseShape::FallingRamp, 1.0, -2.0),
        (MinPhaseShape::Pulse, -1.0, 0.0),
        (MinPhaseShape::QuarterPulse, -1.5, 0.0),
        (MinPhaseShape::EighthPulse, -1.75, 0.0),
    ] {
        assert!((shape.value(0.0) - start).abs() < 1e-12, "{shape:?}");
        assert!(
            (shape.slope_per_cycle(0.0) - slope).abs() < 1e-12,
            "{shape:?}"
        );
    }
    for (shape, high) in [
        (MinPhaseShape::Pulse, 1.0),
        (MinPhaseShape::QuarterPulse, 0.5),
        (MinPhaseShape::EighthPulse, 0.25),
    ] {
        assert!((shape.value(1.0 - 1e-9) - high).abs() < 1e-12, "{shape:?}");
    }
}

#[test]
fn the_step_table_starts_at_zero_and_ends_settled() {
    let table = &*TABLE;
    assert!((table.residual(0.0).0 + 1.0).abs() < 1e-3);
    assert!(table.residual(MIN_BLEP_TAPS as f64).0.abs() < 1e-12);
    assert!(table.residual(MIN_BLEP_TAPS as f64).1.abs() < 1e-12);
    assert!(
        (2.0..3.0).contains(&table.delay_samples()),
        "{}",
        table.delay_samples()
    );
}

#[test]
fn reset_starts_each_note_on_the_same_samples() {
    let mut oscillator = oscillator(MinPhaseShape::FallingRamp, 330.0, 48_000.0);
    let first = render(&mut oscillator, 256);
    render(&mut oscillator, 24_000);
    oscillator.reset(0.0);
    assert_eq!(first, render(&mut oscillator, 256));
}

#[test]
fn retrigger_continues_the_output_then_settles_onto_the_new_phase() {
    for shape in SHAPES {
        let mut free = oscillator(shape, 1234.0, 48_000.0);
        let mut jumped = oscillator(shape, 1234.0, 48_000.0);
        render(&mut free, 101);
        render(&mut jumped, 101);
        jumped.retrigger(0.3);
        let continued = free.process();
        assert!((jumped.process() - continued).abs() < 1e-6, "{shape:?}");
        let mut fresh = oscillator(shape, 1234.0, 48_000.0);
        fresh.reset(0.3);
        let settled = render(&mut jumped, 400)[120..].to_vec();
        fresh.process();
        let reference = render(&mut fresh, 400)[120..].to_vec();
        for (a, b) in settled.iter().zip(&reference) {
            assert!((a - b).abs() < 1e-5, "{shape:?}");
        }
    }
}

#[test]
fn invert_negates_every_sample() {
    for shape in SHAPES {
        let mut plain = oscillator(shape, 2500.0, 44_100.0);
        let mut inverted = oscillator(shape, 2500.0, 44_100.0);
        inverted.set_invert(true);
        let (plain, inverted) = (render(&mut plain, 512), render(&mut inverted, 512));
        assert!(
            plain.iter().zip(&inverted).all(|(a, b)| *a == -*b),
            "{shape:?}"
        );
    }
}

#[test]
fn frequency_and_shape_changes_keep_the_next_sample_continuous() {
    let changes: [fn(&mut MinPhaseOscillator); 2] = [
        |oscillator| oscillator.set_frequency(3000.0, 48_000.0),
        |oscillator| oscillator.set_shape(MinPhaseShape::EighthPulse),
    ];
    for change in changes {
        let mut steady = oscillator(MinPhaseShape::Triangle, 1000.0, 48_000.0);
        let mut moved = oscillator(MinPhaseShape::Triangle, 1000.0, 48_000.0);
        render(&mut steady, 37);
        render(&mut moved, 37);
        change(&mut moved);
        assert!((moved.process() - steady.process()).abs() < 1e-6);
    }
}

#[test]
fn a_frequency_sweep_keeps_the_triangle_centred() {
    let mut triangle = oscillator(MinPhaseShape::Triangle, 200.0, 48_000.0);
    render(&mut triangle, MIN_BLEP_TAPS);
    let mut output = Vec::new();
    for step in 0..2000 {
        triangle.set_frequency(200.0 + step as f32, 48_000.0);
        output.extend(render(&mut triangle, 8));
    }
    triangle.set_frequency(480.0, 48_000.0);
    let tail = render(&mut triangle, 9600);
    let mean = tail.iter().map(|&x| f64::from(x)).sum::<f64>() / tail.len() as f64;
    assert!(mean.abs() < 1e-4, "{mean}");
    assert!(output.iter().chain(&tail).all(|x| x.abs() <= 1.01));
}

#[test]
fn invalid_frequencies_hold_the_phase_and_nyquist_bounds_the_increment() {
    let mut held = oscillator(MinPhaseShape::Saw, 440.0, f32::NAN);
    let output = render(&mut held, 200);
    assert!(output[150..].iter().all(|&x| x.abs() < 1e-6));
    let mut shrill = oscillator(MinPhaseShape::EighthPulse, 40_000.0, 44_100.0);
    assert!(
        render(&mut shrill, 2048)
            .iter()
            .all(|x| x.is_finite() && x.abs() < 3.0)
    );
    let mut odd = oscillator(MinPhaseShape::Saw, 1000.0, 48_000.0);
    odd.reset(f64::NAN);
    assert_eq!(
        render(&mut odd, 64),
        render(&mut oscillator(MinPhaseShape::Saw, 1000.0, 48_000.0), 64)
    );
}

#[test]
fn a_phase_that_wraps_to_one_still_band_limits_the_next_edge() {
    let mut ramp = oscillator(MinPhaseShape::FallingRamp, 1000.0, 48_000.0);
    render(&mut ramp, 200);
    ramp.retrigger(-1e-20);
    let output = render(&mut ramp, 200);
    assert!(output.iter().all(|x| x.abs() < 1.5), "{output:?}");
}

#[test]
fn the_sine_is_pure_and_starts_on_the_note_phase() {
    let (rate_hz, period) = (48_000.0, 128usize);
    let mut sine = oscillator(MinPhaseShape::Sine, rate_hz / period as f32, rate_hz);
    render(&mut sine, MIN_BLEP_TAPS);
    let samples = render(&mut sine, 32 * period);
    let fundamental = harmonic(&samples, 32.0);
    assert!((fundamental.0.hypot(fundamental.1) - 1.0).abs() < 1e-6);
    for k in 2..=32 {
        let (re, im) = harmonic(&samples, 32.0 * f64::from(k));
        assert!(20.0 * re.hypot(im).log10() < -120.0, "harmonic {k}");
    }
    for (n, &sample) in samples.iter().enumerate() {
        let expected = (TAU * (n + MIN_BLEP_TAPS) as f64 / period as f64).sin();
        assert!((f64::from(sample) - expected).abs() < 1e-6);
    }
}

#[test]
fn a_sine_frequency_change_is_continuous_and_settles_on_the_delayed_sine() {
    let mut sine = oscillator(MinPhaseShape::Sine, 1000.0, 48_000.0);
    render(&mut sine, 200);
    let before = sine.process();
    sine.set_frequency(1500.0, 48_000.0);
    let after = sine.process();
    assert!((after - before).abs() < 0.2, "{before} {after}");
    render(&mut sine, MIN_BLEP_TAPS);
    let increment = 1500.0 / 48_000.0;
    let start = sine.phase;
    for n in 0..256 {
        let expected =
            (TAU * (start + n as f64 * increment - TABLE.delay_samples() * increment)).sin();
        assert!((f64::from(sine.process()) - expected).abs() < 1e-6, "{n}");
    }
}
