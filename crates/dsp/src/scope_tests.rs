use super::*;
use std::f64::consts::TAU;

fn sine(frequency_hz: f64, amplitude: f64, offset: f64, count: usize, rate: f64) -> Vec<f32> {
    (0..count)
        .map(|index| (offset + amplitude * (TAU * frequency_hz * index as f64 / rate).sin()) as f32)
        .collect()
}

fn traced(samples: &[f32], rate: f32) -> Trace {
    ScopeTracer::new(rate).unwrap().trace(samples).unwrap()
}

#[test]
fn a_tone_triggers_on_a_rising_crossing_and_spans_four_periods() {
    for rate in [44_100.0, 48_000.0, 96_000.0] {
        let tracer = ScopeTracer::new(rate).unwrap();
        let samples = sine(220.0, 0.5, 0.0, tracer.history_frames(), f64::from(rate));
        let trace = traced(&samples, rate);
        assert!(trace.triggered, "{rate}");
        assert!((trace.pitch_hz.unwrap() - 220.0).abs() < 0.5, "{rate}");
        assert!(
            samples[trace.start].abs() < 0.05 && samples[trace.start + 1] > samples[trace.start]
        );
        assert!(samples[trace.start - 1] < 0.0);
        let span = (trace.end - trace.start) as f64;
        assert!(
            (span - 4.0 * f64::from(rate) / 220.0).abs() <= 1.0,
            "{rate}: {span}"
        );
        assert_eq!(
            trace.end,
            (trace.start + span as usize).min(samples.len() - 1)
        );
    }
}

#[test]
fn silence_free_runs_without_pitch() {
    let tracer = ScopeTracer::new(48_000.0).unwrap();
    let trace = traced(&vec![0.0; tracer.history_frames()], 48_000.0);
    assert!(!trace.triggered);
    assert_eq!(trace.pitch_hz, None);
    assert!(trace.end - trace.start >= 2_400);
    assert_eq!(trace.end, tracer.history_frames() - 1);
}

#[test]
fn the_lowest_pitch_locks_and_shows_all_four_periods() {
    let tracer = ScopeTracer::new(48_000.0).unwrap();
    let samples = sine(30.0, 0.5, 0.0, tracer.history_frames(), 48_000.0);
    let trace = traced(&samples, 48_000.0);
    assert!(trace.triggered);
    assert!((trace.pitch_hz.unwrap() - 30.0).abs() < 0.1);
    assert!(((trace.end - trace.start) as f64 - 4.0 * 48_000.0 / 30.0).abs() <= 1.0);
}

#[test]
fn tones_outside_the_tracked_range_have_no_pitch() {
    let tracer = ScopeTracer::new(48_000.0).unwrap();
    for frequency_hz in [3_000.0, 2_040.0, 29.0] {
        let samples = sine(frequency_hz, 0.5, 0.0, tracer.history_frames(), 48_000.0);
        assert_eq!(traced(&samples, 48_000.0).pitch_hz, None, "{frequency_hz}");
    }
}

#[test]
fn offset_tones_keep_their_pitch_but_do_not_trigger() {
    let tracer = ScopeTracer::new(48_000.0).unwrap();
    let samples = sine(440.0, 0.25, 0.5, tracer.history_frames(), 48_000.0);
    let trace = traced(&samples, 48_000.0);
    assert!((trace.pitch_hz.unwrap() - 440.0).abs() < 0.5);
    assert!(!trace.triggered);
}

#[test]
fn unusable_rates_and_short_histories_give_no_tracer_or_trace() {
    for rate in [f32::NAN, f32::INFINITY, 0.0, f32::MIN_POSITIVE, 1e12] {
        assert!(ScopeTracer::new(rate).is_none(), "{rate}");
    }
    assert!(ScopeTracer::new(4_000.0).is_some());
    let mut tracer = ScopeTracer::new(48_000.0).unwrap();
    assert_eq!(tracer.trace(&[0.0; 100]), None);
}

#[test]
fn history_holds_the_window_five_periods_and_twice_the_free_run() {
    let tracer = ScopeTracer::new(48_000.0).unwrap();
    assert_eq!(tracer.history_frames(), 9_626);
    assert_eq!(ScopeTracer::new(4_000.0).unwrap().history_frames(), 1_024);
    assert_eq!(ScopeTracer::new(96_000.0).unwrap().history_frames(), 19_244);
}

#[test]
fn a_known_period_locks_the_trace_without_estimating_again() {
    let mut tracer = ScopeTracer::new(48_000.0).unwrap();
    let samples = sine(220.0, 0.5, 0.0, tracer.history_frames(), 48_000.0);
    let period = tracer.period(&samples);
    assert_eq!(
        tracer.trace_locked(&samples, period, None),
        tracer.trace(&samples)
    );
    let free = tracer.trace_locked(&samples, None, None).unwrap();
    assert_eq!(free.pitch_hz, None);
    assert!(free.triggered);
    assert_eq!(free.end - free.start, 2_400);
}

fn two_crossing_tone(count: usize, offset: usize) -> Vec<f32> {
    (offset..offset + count)
        .map(|index| {
            let phase = TAU * index as f64 / 240.0;
            (0.25 * phase.sin() + 0.5 * (2.0 * phase).sin()) as f32
        })
        .collect()
}

#[test]
fn a_locked_trace_keeps_the_phase_it_started_on_when_a_period_has_two_crossings() {
    let mut tracer = ScopeTracer::new(48_000.0).unwrap();
    let count = tracer.history_frames();
    let first = two_crossing_tone(count, 0);
    let period = tracer.period(&first).unwrap();
    assert!((period - 240.0).abs() < 0.05, "{period}");
    let mut trigger = tracer
        .trace_locked(&first, Some(period), None)
        .unwrap()
        .start as f64;
    let mut phases = Vec::new();
    for step in 1..=12 {
        let advance = 37 * step;
        let samples = two_crossing_tone(count, advance);
        let near = trigger - 37.0;
        let trace = tracer
            .trace_locked(&samples, Some(period), Some(near))
            .unwrap();
        assert!(trace.triggered);
        phases.push((trace.start + advance) % 240);
        trigger = trace.start as f64;
    }
    assert!(
        phases.windows(2).all(|pair| pair[0] == pair[1]),
        "{phases:?}"
    );
    let unlocked: Vec<usize> = (1..=12)
        .map(|step| {
            let advance = 37 * step;
            let samples = two_crossing_tone(count, advance);
            (tracer
                .trace_locked(&samples, Some(period), None)
                .unwrap()
                .start
                + advance)
                % 240
        })
        .collect();
    assert!(
        unlocked.windows(2).any(|pair| pair[0] != pair[1]),
        "{unlocked:?}"
    );
}

#[test]
fn unusable_periods_free_run_and_unusable_lags_are_rejected() {
    let mut tracer = ScopeTracer::new(48_000.0).unwrap();
    let samples = sine(220.0, 0.5, 0.0, tracer.history_frames(), 48_000.0);
    let free = tracer.trace_locked(&samples, None, None);
    for period in [f64::INFINITY, f64::NAN, 0.0, -5.0, 1e30] {
        assert_eq!(
            tracer.trace_locked(&samples, Some(period), None),
            free,
            "{period}"
        );
    }
    assert!(tracer.trace(&samples).is_some());
    let short = &samples[..3_000];
    let boundary = tracer.trace_locked(short, Some(749.875), None).unwrap();
    assert_eq!(boundary.period_frames, None);
    assert_eq!(boundary.end - boundary.start, 2_400);
    let mut estimator = crate::pitch::PitchEstimator::new(8_192).unwrap();
    assert_eq!(
        estimator.period_frames(&samples[..8_192], 1..=usize::MAX),
        None
    );
}

#[test]
fn a_history_limit_rejects_rates_that_need_more() {
    let history = ScopeTracer::new(48_000.0).unwrap().history_frames();
    assert!(ScopeTracer::within(48_000.0, history).is_some());
    assert!(ScopeTracer::within(48_000.0, history - 1).is_none());
    assert!(ScopeTracer::within(768_000.0, 160_000).is_some());
    assert!(ScopeTracer::within(1_000_000.0, 160_000).is_none());
}

#[test]
fn the_interpolated_crossing_holds_a_high_tone_still_between_windows() {
    let mut tracer = ScopeTracer::new(48_000.0).unwrap();
    let count = tracer.history_frames();
    let frequency = 1_950.0;
    for step in 0..30 {
        let offset = step * 1_601;
        let samples: Vec<f32> = (offset..offset + count)
            .map(|index| (TAU * frequency * index as f64 / 48_000.0).sin() as f32)
            .collect();
        let trace = tracer.trace(&samples).unwrap();
        assert!(trace.triggered);
        assert!((0.0..1.0).contains(&trace.lead), "{}", trace.lead);
        let crossing = (offset + trace.start) as f64 - trace.lead;
        let phase = (frequency * crossing / 48_000.0).rem_euclid(1.0);
        let error = phase.min(1.0 - phase);
        assert!(error < 0.002, "step {step}: {error}");
    }
}

#[test]
fn the_lowest_pitch_triggers_from_every_starting_phase() {
    for rate in [28_800.0_f32, 48_000.0, 768_000.0] {
        let mut tracer = ScopeTracer::new(rate).unwrap();
        let count = tracer.history_frames();
        let period = f64::from(rate) / 30.0;
        for step in 0..24 {
            let phase = TAU * f64::from(step) / 24.0;
            let samples: Vec<f32> = (0..count)
                .map(|index| (TAU * index as f64 / period + phase).sin() as f32)
                .collect();
            let trace = tracer.trace(&samples).unwrap();
            assert!(trace.triggered, "{rate} Hz, step {step}");
            assert!(
                (trace.pitch_hz.unwrap() - 30.0).abs() < 0.1,
                "{rate} Hz, step {step}"
            );
        }
    }
}
