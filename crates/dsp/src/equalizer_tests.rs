use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;
const SETTLE: usize = 9600;
const WINDOW: usize = 4800;

fn band(shape: Shape, frequency_hz: f32, gain_db: f32, q: f32, stages: usize) -> Band {
    Band {
        enabled: true,
        shape,
        frequency_hz,
        gain_db,
        q,
        stages,
    }
}

fn mix() -> [Band; BANDS] {
    [
        band(Shape::LowCut, 30.0, 0.0, BUTTERWORTH_Q, 3),
        band(Shape::LowShelf, 120.0, 4.0, 0.8, 1),
        band(Shape::Bell, 400.0, -6.0, 2.5, 1),
        Band::OFF,
        band(Shape::Bell, 2500.0, 3.0, 1.0, 1),
        band(Shape::Notch, 6000.0, 0.0, 8.0, 1),
        band(Shape::HighShelf, 9000.0, -3.0, BUTTERWORTH_Q, 1),
        band(Shape::HighCut, 18_000.0, 0.0, 1.2, 2),
    ]
}

fn sine(frequency_hz: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|n| (0.25 * (TAU * frequency_hz * n as f64 / f64::from(RATE_HZ)).sin()) as f32)
        .collect()
}

fn render(eq: &mut Equalizer, input: &[f32], bands: &[Band; BANDS]) -> Vec<f32> {
    input
        .iter()
        .map(|&x| eq.process([x, -x], bands, 1.0)[0])
        .collect()
}

fn amplitude_at(samples: &[f32], frequency_hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &x) in samples.iter().enumerate() {
        let phase = TAU * frequency_hz * n as f64 / f64::from(RATE_HZ);
        re += f64::from(x) * phase.cos();
        im -= f64::from(x) * phase.sin();
    }
    2.0 * re.hypot(im) / samples.len() as f64
}

fn largest_step(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

#[test]
fn disabled_bands_and_unity_output_pass_every_bit() {
    let bands = [Band::OFF; BANDS];
    let mut eq = Equalizer::new(&bands, RATE_HZ).unwrap();
    for frame in [[0.5, -0.25], [f32::EPSILON, -0.0], [1.0, 1e-30]] {
        assert_eq!(
            eq.process(frame, &bands, 1.0).map(f32::to_bits),
            frame.map(f32::to_bits)
        );
    }
}

#[test]
fn measured_sine_gains_match_the_analytic_response_within_a_hundredth_of_a_db() {
    let bands = mix();
    for frequency_hz in [50.0, 120.0, 400.0, 1000.0, 2500.0, 5000.0, 9000.0, 15_000.0] {
        let mut eq = Equalizer::new(&bands, RATE_HZ).unwrap();
        let output = render(&mut eq, &sine(frequency_hz, SETTLE + WINDOW), &bands);
        let measured_db = 20.0 * (amplitude_at(&output[SETTLE..], frequency_hz) / 0.25).log10();
        let analytic_db = f64::from(response_db(&bands, frequency_hz as f32, RATE_HZ));
        assert!(
            (measured_db - analytic_db).abs() <= 0.01,
            "{frequency_hz} Hz: measured {measured_db}, analytic {analytic_db}"
        );
    }
}

#[test]
fn butterworth_cuts_reach_minus_three_db_at_the_corner_and_twelve_db_per_octave_per_stage() {
    for stages in 1..=MAX_STAGES {
        for shape in [Shape::LowCut, Shape::HighCut] {
            let mut bands = [Band::OFF; BANDS];
            bands[0] = band(shape, 1000.0, 0.0, BUTTERWORTH_Q, stages);
            let corner = response_db(&bands, 1000.0, RATE_HZ);
            assert!(
                (corner + 3.0103).abs() <= 1e-3,
                "{shape:?} x{stages}: {corner}"
            );
        }
        let mut bands = [Band::OFF; BANDS];
        bands[0] = band(Shape::LowCut, 1000.0, 0.0, BUTTERWORTH_Q, stages);
        let octave = response_db(&bands, 125.0, RATE_HZ) - response_db(&bands, 62.5, RATE_HZ);
        let slope_db = 40.0 * 2f32.log10() * stages as f32;
        assert!(
            (octave - slope_db).abs() <= 5e-3,
            "x{stages}: {octave} dB per octave"
        );
    }
}

#[test]
fn raising_the_q_of_a_cut_adds_a_resonant_peak_at_the_corner() {
    let mut bands = [Band::OFF; BANDS];
    bands[0] = band(Shape::LowCut, 1000.0, 0.0, 4.0, 2);
    assert!(response_db(&bands, 1000.0, RATE_HZ) > 9.0);
}

#[test]
fn frequencies_above_the_limit_are_clamped_below_nyquist() {
    let mut bands = [Band::OFF; BANDS];
    bands[0] = band(Shape::Bell, 40_000.0, 6.0, 1.0, 1);
    let mut eq = Equalizer::new(&bands, 44_100.0).unwrap();
    let output = render(&mut eq, &sine(1000.0, 2048), &bands);
    assert!(output.iter().all(|x| x.is_finite()));
    assert!(response_db(&bands, 20_000.0, 44_100.0).is_finite());
}

#[test]
fn enabling_a_band_fades_it_in_over_five_milliseconds() {
    let off = [Band::OFF; BANDS];
    let mut on = off;
    on[0] = band(Shape::Bell, 1000.0, 12.0, 1.0, 1);
    let input = sine(1000.0, 4800);
    let mut eq = Equalizer::new(&off, RATE_HZ).unwrap();
    let mut output = render(&mut eq, &input[..2400], &off);
    output.extend(render(&mut eq, &input[2400..], &on));
    let mut settled = Equalizer::new(&on, RATE_HZ).unwrap();
    let reference = render(&mut settled, &input, &on);
    assert!(largest_step(&output) <= largest_step(&reference) * 1.01);
    let fade = (FADE_MS * 0.001 * RATE_HZ) as usize;
    let after = 2400 + fade + 2400 / 2;
    let ratio = amplitude_at(&output[after - 480..after], 1000.0)
        / amplitude_at(&reference[after - 480..after], 1000.0);
    assert!((ratio - 1.0).abs() <= 0.01, "{ratio}");
}

#[test]
fn changing_the_shape_fades_out_switches_and_fades_back_in() {
    let mut before = [Band::OFF; BANDS];
    before[0] = band(Shape::HighCut, 500.0, 0.0, BUTTERWORTH_Q, 4);
    let mut after = before;
    after[0].shape = Shape::LowCut;
    let input = sine(2000.0, 4800);
    let mut eq = Equalizer::new(&before, RATE_HZ).unwrap();
    let mut output = render(&mut eq, &input[..2400], &before);
    output.extend(render(&mut eq, &input[2400..], &after));
    assert!(largest_step(&output[2400..]) <= largest_step(&input) * 1.05);
    let fade = (FADE_MS * 0.001 * RATE_HZ) as usize;
    let dry_peak = output[2400 + fade - 48..2400 + fade + 48]
        .iter()
        .fold(0.0f32, |peak, x| peak.max(x.abs()));
    assert!(
        dry_peak >= 0.2,
        "the dry signal passes between the fades: {dry_peak}"
    );
    let tail = &output[4800 - 960..];
    let mut settled = Equalizer::new(&after, RATE_HZ).unwrap();
    let reference = render(&mut settled, &input, &after);
    let ratio = amplitude_at(tail, 2000.0) / amplitude_at(&reference[4800 - 960..], 2000.0);
    assert!((ratio - 1.0).abs() <= 0.01, "{ratio}");
}

#[test]
fn continuous_changes_retune_without_fading() {
    let mut low = [Band::OFF; BANDS];
    low[0] = band(Shape::Bell, 1000.0, -12.0, 1.0, 1);
    let mut eq = Equalizer::new(&low, RATE_HZ).unwrap();
    let mut high = low;
    high[0].gain_db = 12.0;
    let input = sine(1000.0, 4800);
    render(&mut eq, &input[..2400], &low);
    let output = render(&mut eq, &input[2400..], &high);
    assert!(output[..48].iter().any(|x| x.abs() > 0.5));
}

#[test]
fn reset_clears_the_filter_tails() {
    let mut bands = [Band::OFF; BANDS];
    bands[0] = band(Shape::Bell, 100.0, 12.0, 4.0, 1);
    let mut eq = Equalizer::new(&bands, RATE_HZ).unwrap();
    eq.process([1.0, 1.0], &bands, 1.0);
    eq.reset();
    assert_eq!(eq.process([0.0, 0.0], &bands, 1.0), [0.0, 0.0]);
}

#[test]
fn invalid_sample_rates_are_rejected() {
    assert!(Equalizer::new(&[Band::OFF; BANDS], f32::NAN).is_none());
    assert!(Equalizer::new(&[Band::OFF; BANDS], 0.0).is_none());
}

#[test]
fn a_band_designs_at_its_frequency_clamped_below_nyquist() {
    let high = band(Shape::Bell, 18_000.0, 6.0, 1.0, 1);
    assert_eq!(high.effective_frequency_hz(48_000.0), Some(18_000.0));
    assert_eq!(high.effective_frequency_hz(32_000.0), Some(15_680.0));
    assert_eq!(
        band(Shape::Bell, 2.0, 6.0, 1.0, 1).effective_frequency_hz(48_000.0),
        Some(MIN_FREQUENCY_HZ)
    );
    assert_eq!(high.effective_frequency_hz(10.0), None);
    assert_eq!(highest_frequency_hz(32_000.0), Some(15_680.0));
    let clamped = band(Shape::Bell, 15_680.0, 6.0, 1.0, 1);
    assert_eq!(
        high.magnitude_at(9000.0, 32_000.0),
        clamped.magnitude_at(9000.0, 32_000.0)
    );
}

#[test]
fn a_prepared_response_matches_the_per_call_response() {
    let bands = mix();
    for rate_hz in [32_000.0, RATE_HZ, 96_000.0] {
        let prepared = Curve::new(&bands, rate_hz);
        for frequency_hz in [20.0, 63.0, 440.0, 1000.0, 3150.0, 9000.0, 15_000.0] {
            let expected = response_db(&bands, frequency_hz, rate_hz);
            let actual = prepared.db_at(frequency_hz);
            assert!(
                (actual - expected).abs() < 1e-4,
                "{frequency_hz} Hz at {rate_hz}: {actual} vs {expected}"
            );
        }
    }
    assert_eq!(Curve::new(&[Band::OFF; BANDS], RATE_HZ).db_at(1000.0), 0.0);
}
