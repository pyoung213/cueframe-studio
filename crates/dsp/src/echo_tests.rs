use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;

fn wet(time_ms: f32, feedback: f32) -> Controls {
    Controls {
        time_ms,
        feedback,
        mix: 1.0,
        ..Controls::NEUTRAL
    }
}

fn run(echo: &mut Echo, input: &[[f32; 2]], controls: Controls) -> Vec<[f32; 2]> {
    input
        .iter()
        .map(|&frame| echo.process(frame, controls))
        .collect()
}

fn impulse(frames: usize, left: f32, right: f32) -> Vec<[f32; 2]> {
    let mut signal = vec![[0.0; 2]; frames];
    signal[0] = [left, right];
    signal
}

fn burst(frequency_hz: f64, amplitude: f64, burst_frames: usize, frames: usize) -> Vec<[f32; 2]> {
    (0..frames)
        .map(|n| {
            let x = if n < burst_frames {
                let window = 0.5 - 0.5 * (TAU * n as f64 / burst_frames as f64).cos();
                (window * amplitude * (TAU * frequency_hz * n as f64 / f64::from(RATE_HZ)).sin())
                    as f32
            } else {
                0.0
            };
            [x, x]
        })
        .collect()
}

fn peak(signal: &[[f32; 2]], range: std::ops::Range<usize>, channel: usize) -> f32 {
    signal[range]
        .iter()
        .fold(0.0, |p, frame| p.max(frame[channel].abs()))
}

#[test]
fn zero_mix_passes_every_bit() {
    let input = burst(440.0, 0.9, 4800, 4800);
    let mut echo = Echo::new(Controls::NEUTRAL, RATE_HZ).unwrap();
    assert_eq!(run(&mut echo, &input, Controls::NEUTRAL), input);
}

#[test]
fn a_whole_sample_delay_returns_the_impulse_exactly_on_time() {
    let controls = wet(10.0, 0.0);
    let mut echo = Echo::new(controls, RATE_HZ).unwrap();
    let output = run(&mut echo, &impulse(1000, 0.5, -0.25), controls);
    for (n, frame) in output.iter().enumerate() {
        let expected = if n == 480 { [0.5, -0.25] } else { [0.0, 0.0] };
        assert_eq!(*frame, expected, "frame {n}");
    }
}

#[test]
fn each_repeat_falls_by_the_feedback_gain() {
    let controls = wet(50.0, 0.5);
    let mut echo = Echo::new(controls, RATE_HZ).unwrap();
    let output = run(&mut echo, &burst(1000.0, 0.05, 240, 12_000), controls);
    let echoes: Vec<f32> = (1..5)
        .map(|k| peak(&output, k * 2400..k * 2400 + 480, 0))
        .collect();
    for pair in echoes.windows(2) {
        let ratio_db = 20.0 * (pair[1] / pair[0]).log10();
        assert!(
            (ratio_db - 20.0 * 0.5f32.log10()).abs() <= 0.05,
            "{ratio_db}"
        );
    }
}

#[test]
fn ping_pong_feeds_the_mono_input_left_and_alternates_sides() {
    let controls = Controls {
        ping_pong: true,
        ..wet(10.0, 0.5)
    };
    let mut echo = Echo::new(controls, RATE_HZ).unwrap();
    let output = run(&mut echo, &burst(1000.0, 0.05, 48, 2000), controls);
    let [left, right] = [0, 1].map(|c| [1, 2, 3].map(|k| peak(&output, k * 480..k * 480 + 96, c)));
    assert!(left[0] > 0.02 && right[0] == 0.0);
    assert!(right[1] > 0.005 && left[1] == 0.0);
    assert!(left[2] > 0.002 && right[2] < 0.01 * left[2]);
}

#[test]
fn the_feedback_high_cut_darkens_later_repeats() {
    let controls = Controls {
        high_cut_hz: 1000.0,
        ..wet(50.0, 0.9)
    };
    let decay = |frequency_hz: f64| {
        let mut echo = Echo::new(controls, RATE_HZ).unwrap();
        let output = run(&mut echo, &burst(frequency_hz, 0.05, 480, 12_000), controls);
        peak(&output, 4 * 2400..4 * 2400 + 960, 0) / peak(&output, 2400..2400 + 960, 0)
    };
    assert!(decay(8000.0) < 0.01 * decay(300.0));
}

#[test]
fn full_feedback_stays_bounded_by_the_loop_saturation() {
    let controls = Controls {
        drive_db: 12.0,
        ..wet(3.0, MAX_FEEDBACK)
    };
    let mut echo = Echo::new(controls, RATE_HZ).unwrap();
    let output = run(&mut echo, &burst(200.0, 1.0, 96_000, 96_000), controls);
    assert!(
        output
            .iter()
            .flatten()
            .all(|x| x.is_finite() && x.abs() <= 1.0 + 0.25)
    );
}

#[test]
fn a_full_scale_input_ducks_the_echoes_by_the_duck_amount() {
    let ducked = Controls {
        duck_db: 12.0,
        ..wet(20.0, 0.0)
    };
    let gains = [wet(20.0, 0.0), ducked].map(|controls| {
        let mut echo = Echo::new(controls, RATE_HZ).unwrap();
        let output = run(&mut echo, &vec![[1.0, 1.0]; 9600], controls);
        output.last().unwrap()[0]
    });
    let ratio_db = 20.0 * (gains[1] / gains[0]).log10();
    assert!((ratio_db + 12.0).abs() <= 0.05, "{ratio_db}");
}

#[test]
fn a_small_time_change_glides_with_a_fifty_millisecond_time_constant() {
    let mut echo = Echo::new(wet(100.0, 0.0), RATE_HZ).unwrap();
    run(&mut echo, &vec![[0.0; 2]; 2400], wet(110.0, 0.0));
    let progress = (echo.delay_samples() - 4800.0) / 480.0;
    assert!(
        (progress - (1.0 - (-1.0f64).exp())).abs() <= 1e-3,
        "{progress}"
    );
    echo.snap_time(300.0);
    assert_eq!(echo.delay_samples(), 14_400.0);
}

#[test]
fn a_large_time_change_moves_at_most_one_sample_per_sample() {
    let mut echo = Echo::new(wet(250.0, 0.0), RATE_HZ).unwrap();
    let mut previous = echo.delay_samples();
    for _ in 0..48_000 {
        echo.process([0.0; 2], wet(4000.0, 0.0));
        let now = echo.delay_samples();
        assert!((now - previous).abs() <= MAX_GLIDE_SAMPLES_PER_SAMPLE + 1e-9);
        previous = now;
    }
    assert_eq!(echo.delay_samples(), 12_000.0 + 48_000.0);
}

#[test]
fn the_line_wraps_and_still_returns_the_impulse_on_time() {
    let rate_hz = 8000.0;
    let controls = wet(10.0, 0.0);
    let mut echo = Echo::new(controls, rate_hz).unwrap();
    let frames = 40_000;
    let mut input = vec![[0.0; 2]; frames];
    input[35_000] = [1.0, -1.0];
    let output = run(&mut echo, &input, controls);
    assert_eq!(output[35_080], [1.0, -1.0]);
    assert!(output[35_081..].iter().flatten().all(|&x| x == 0.0));
}

#[test]
fn the_longest_time_returns_the_impulse_after_four_seconds() {
    let rate_hz = 8000.0;
    let controls = wet(MAX_DELAY_MS, 0.0);
    let mut echo = Echo::new(controls, rate_hz).unwrap();
    let mut input = vec![[0.0; 2]; 32_010];
    input[0] = [0.5, 0.5];
    let output = run(&mut echo, &input, controls);
    assert_eq!(output[32_000], [0.5, 0.5]);
}

#[test]
fn reset_clears_the_line_and_filters() {
    let controls = wet(5.0, 0.8);
    let mut echo = Echo::new(controls, RATE_HZ).unwrap();
    run(&mut echo, &burst(500.0, 0.8, 480, 960), controls);
    echo.reset();
    let output = run(&mut echo, &vec![[0.0; 2]; 960], controls);
    assert!(output.iter().flatten().all(|&x| x == 0.0));
}

#[test]
fn invalid_rates_and_controls_are_handled() {
    assert!(Echo::new(Controls::NEUTRAL, f32::NAN).is_none());
    assert!(Echo::new(Controls::NEUTRAL, 1.0).is_none());
    let controls = Controls {
        time_ms: f32::NAN,
        feedback: f32::NAN,
        low_cut_hz: f32::NAN,
        high_cut_hz: f32::NAN,
        drive_db: f32::NAN,
        duck_db: f32::NAN,
        mix: f32::NAN,
        ..wet(10.0, 0.5)
    };
    let mut echo = Echo::new(wet(10.0, 0.5), RATE_HZ).unwrap();
    let output = run(&mut echo, &burst(500.0, 0.8, 960, 960), controls);
    assert!(output.iter().flatten().all(|x| x.is_finite()));
    let after = run(&mut echo, &burst(500.0, 0.8, 960, 960), wet(10.0, 0.5));
    assert!(after.iter().flatten().all(|x| x.is_finite()));
}
