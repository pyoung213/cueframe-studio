use super::*;
use std::f64::consts::TAU;

const RATE_HZ: f32 = 48_000.0;
const NOTE_57_HZ: f32 = 220.0;

fn cents(ratio: f64) -> f64 {
    1200.0 * ratio.log2()
}

fn settings(voices: usize, detune: f32, spread: f32) -> Settings {
    Settings {
        voices,
        detune,
        spread,
    }
}

fn render(shape: Shape, settings: Settings, frames: usize) -> Vec<[f32; 2]> {
    let mut unison = Unison::new(shape);
    unison.set_settings(settings);
    unison.set_frequency(NOTE_57_HZ, RATE_HZ);
    (0..frames).map(|_| unison.process()).collect()
}

fn peak(signal: &[[f32; 2]], channel: usize) -> f32 {
    signal.iter().fold(0.0, |p, f| p.max(f[channel].abs()))
}

fn dominant_hz(signal: &[f32], around_hz: f64) -> f64 {
    let power = |hz: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &x) in signal.iter().enumerate() {
            let phase = TAU * hz * n as f64 / f64::from(RATE_HZ);
            re += f64::from(x) * phase.cos();
            im += f64::from(x) * phase.sin();
        }
        re * re + im * im
    };
    (-400..=400)
        .map(|step| around_hz * (1.0 + f64::from(step) * 1e-4))
        .max_by(|a, b| power(*a).total_cmp(&power(*b)))
        .unwrap()
}

#[test]
fn the_voices_knob_steps_in_ninths_up_to_eight() {
    let cases = [
        (0.0, 0),
        (0.11, 0),
        (0.112, 1),
        (0.5, 4),
        (0.9, 8),
        (1.0, 8),
        (-1.0, 0),
        (f32::NAN, 0),
    ];
    for (knob, voices) in cases {
        assert_eq!(voices_from_knob(knob), voices, "{knob}");
    }
}

#[test]
fn four_voices_at_detune_045_sit_at_the_design_offsets() {
    let ratios = ratios(4, 0.45);
    let offsets: Vec<f64> = ratios[..4].iter().map(|&r| cents(r)).collect();
    for (offset, expected) in offsets.iter().zip([-18.66, -6.24, 6.24, 18.66]) {
        assert!((offset - expected).abs() <= 0.01, "{offsets:?}");
    }
}

#[test]
fn detune_spreads_voices_evenly_in_linear_frequency() {
    for voices in 2..=MAX_VOICES {
        for detune in [0.15f32, 0.45, 1.0] {
            let ratios = ratios(voices, detune);
            let amount = voices as f64 * f64::from(detune).powi(3);
            let last = (voices - 1) as f64;
            for (index, &ratio) in ratios[..voices].iter().enumerate() {
                let position = 2.0 * index as f64 - last;
                let upward = 1.0 + position.abs() / last * 0.029_731_547 * amount;
                let expected = if position < 0.0 { 1.0 / upward } else { upward };
                assert!(cents(ratio / expected).abs() <= 0.001, "{voices} {detune}");
            }
            assert!(ratios[..voices].windows(2).all(|w| w[0] < w[1]));
            for index in 0..voices {
                let partner = ratios[voices - 1 - index];
                assert!((ratios[index] * partner - 1.0).abs() <= 1e-12);
            }
            assert!(ratios[voices..].iter().all(|&r| r == 1.0));
        }
    }
}

#[test]
fn zero_detune_and_single_voices_stay_in_tune() {
    assert_eq!(ratios(1, 1.0)[0], 1.0);
    for voices in 1..=MAX_VOICES {
        assert!(ratios(voices, 0.0).iter().all(|&r| r == 1.0));
        assert!(ratios(voices, f32::NAN).iter().all(|&r| r == 1.0));
    }
    assert_eq!(ratios(5, 0.7)[2], 1.0);
    assert_eq!(ratios(4, 2.0), ratios(4, 1.0));
}

#[test]
fn the_rendered_voices_play_at_their_ratios() {
    let output = render(Shape::Sine, settings(2, 1.0, 1.0), 48_000);
    let expected = ratios(2, 1.0);
    for (channel, ratio) in [(0, expected[0]), (1, expected[1])] {
        let signal: Vec<f32> = output[480..].iter().map(|f| f[channel]).collect();
        let around = f64::from(NOTE_57_HZ) * ratio;
        let measured = dominant_hz(&signal, around);
        assert!(
            cents(measured / around).abs() <= 0.2,
            "{channel}: {measured}"
        );
    }
}

#[test]
fn spread_pans_each_voice_by_the_stereo_amount() {
    for spread in [0.25f32, 0.5, 0.75, 1.0] {
        let gains = gains(4, spread);
        let sides: Vec<f64> = gains[..4]
            .iter()
            .map(|g| f64::from(g[0] - g[1]) / f64::from(g[0] + g[1]))
            .collect();
        for (side, expected) in sides.iter().zip([1.0, -1.0, 1.0, -1.0]) {
            assert!(
                (side - expected * f64::from(spread)).abs() <= 1e-4,
                "{sides:?}"
            );
        }
        for gain in &gains[..4] {
            assert!((gain[0] + gain[1] - 2.0 * 1.6 / 4.0).abs() <= 1e-6);
        }
    }
}

#[test]
fn odd_counts_keep_the_centre_voice_centred_and_balance_the_rest() {
    assert_eq!(sides(1)[0], 0.0);
    assert_eq!(&sides(3)[..3], &[1.0, 0.0, -1.0]);
    assert_eq!(&sides(5)[..5], &[1.0, -1.0, 0.0, 1.0, -1.0]);
    assert_eq!(
        &sides(8)[..8],
        &[1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0]
    );
    assert_eq!(&sides(7)[..7], &[1.0, -1.0, 1.0, 0.0, -1.0, 1.0, -1.0]);
    for voices in 1..=MAX_VOICES {
        let total: f64 = sides(voices).iter().sum();
        assert_eq!(total, 0.0, "{voices}");
        let each = (1.0 + 0.2 * (voices - 1) as f32) / voices as f32;
        for gain in &gains(voices, 0.6)[..voices] {
            assert!((gain[0] + gain[1] - 2.0 * each).abs() <= 1e-6, "{voices}");
        }
    }
}

#[test]
fn coherent_voices_sum_to_the_stack_gain() {
    let single = render(Shape::Saw, Settings::SINGLE, 4800);
    let single_peak = peak(&single, 0);
    assert!((single_peak - 1.0).abs() <= 0.1);
    for voices in 1..=MAX_VOICES {
        let output = render(Shape::Saw, settings(voices, 0.0, 0.0), 4800);
        let expected = 1.0 + 0.2 * (voices - 1) as f32;
        for channel in 0..2 {
            let ratio = peak(&output, channel) / single_peak;
            assert!((ratio / expected - 1.0).abs() <= 0.005, "{voices}: {ratio}");
        }
    }
}

#[test]
fn detuned_voices_keep_the_stack_gain_in_power() {
    for voices in [2usize, 5, 8] {
        let output = render(Shape::Sine, settings(voices, 0.6, 0.0), 96_000);
        let rms = (output[4800..]
            .iter()
            .map(|f| f64::from(f[0]).powi(2))
            .sum::<f64>()
            / (output.len() - 4800) as f64)
            .sqrt();
        let each = (1.0 + 0.2 * (voices - 1) as f64) / voices as f64;
        let expected = each * (voices as f64 / 2.0).sqrt();
        assert!(
            (rms / expected - 1.0).abs() <= 0.05,
            "{voices}: {rms} vs {expected}"
        );
    }
}

#[test]
fn drift_is_uniform_across_its_range() {
    let mut drift = Drift::new(1);
    let mut draws: Vec<f64> = (0..4096).map(|_| drift.next_cents(DEFAULT_DRIFT)).collect();
    assert!(draws.iter().all(|&c| (-3.0..3.0).contains(&c)));
    draws.sort_by(f64::total_cmp);
    let n = draws.len() as f64;
    let statistic = draws
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let expected = (c + 3.0) / 6.0;
            (expected - i as f64 / n)
                .abs()
                .max((i as f64 + 1.0) / n - expected)
        })
        .fold(0.0, f64::max);
    assert!(statistic <= 1.63 / n.sqrt(), "KS {statistic}");
}

#[test]
fn drift_amount_scales_the_range() {
    let mut drift = Drift::new(7);
    let draws: Vec<f64> = (0..4096).map(|_| drift.next_cents(0.1)).collect();
    let low = draws.iter().copied().fold(f64::INFINITY, f64::min);
    let high = draws.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!((-20.0..-19.9).contains(&low), "{low}");
    assert!(high < 20.0 && high > 19.9, "{high}");
    assert!((0..16).all(|_| drift.next_cents(0.0) == 0.0));
    assert!((0..16).all(|_| drift.next_cents(f32::NAN) == 0.0));
}

#[test]
fn drift_is_one_deterministic_sequence_per_seed() {
    let sequence = |seed| {
        let mut drift = Drift::new(seed);
        (0..32).map(|_| drift.next_cents(1.0)).collect::<Vec<_>>()
    };
    assert_eq!(sequence(3), sequence(3));
    assert_ne!(sequence(3), sequence(4));
    let draws = sequence(3);
    assert!(draws.windows(2).all(|w| w[0] != w[1]));
    assert!((cents_to_ratio(1200.0) - 2.0).abs() <= 1e-15);
    assert_eq!(cents_to_ratio(0.0), 1.0);
}

#[test]
fn settings_changes_retune_and_new_voices_start_band_limited() {
    let mut unison = Unison::new(Shape::Saw);
    unison.set_frequency(NOTE_57_HZ, RATE_HZ);
    for _ in 0..1000 {
        unison.process();
    }
    unison.set_settings(settings(8, 0.8, 1.0));
    assert_eq!(unison.voices(), 8);
    assert_eq!(unison.ratios(), &ratios(8, 0.8)[..]);
    assert_eq!(unison.gains(), &gains(8, 1.0)[..]);
    let after: Vec<[f32; 2]> = (0..4800).map(|_| unison.process()).collect();
    let limit = 2.0 * (1.0 + 0.2 * 7.0) / 8.0 * 4.0 * 1.2;
    assert!(
        after
            .iter()
            .flatten()
            .all(|x| x.is_finite() && x.abs() <= limit)
    );
    let mut reference = Unison::new(Shape::Saw);
    reference.set_settings(settings(8, 0.8, 1.0));
    reference.set_frequency(NOTE_57_HZ, RATE_HZ);
    let fresh: Vec<f32> = (0..48_000).map(|_| reference.process()[0]).collect();
    let mut tuned = Unison::new(Shape::Saw);
    tuned.set_frequency(NOTE_57_HZ, RATE_HZ);
    tuned.set_settings(settings(8, 0.8, 1.0));
    let retuned: Vec<f32> = (0..48_000).map(|_| tuned.process()[0]).collect();
    assert_eq!(fresh, retuned);
}

#[test]
fn zero_voices_are_silent() {
    let output = render(Shape::Saw, settings(0, 0.5, 0.5), 480);
    assert!(output.iter().flatten().all(|&x| x == 0.0));
    let clamped = render(Shape::Saw, settings(99, 0.5, 0.5), 480);
    assert_eq!(clamped, render(Shape::Saw, settings(8, 0.5, 0.5), 480));
}

#[test]
fn retrigger_and_reset_restart_every_voice_together() {
    let mut unison = Unison::new(Shape::Saw);
    unison.set_settings(settings(4, 0.5, 0.5));
    unison.set_frequency(NOTE_57_HZ, RATE_HZ);
    let first: Vec<[f32; 2]> = (0..2400).map(|_| unison.process()).collect();
    unison.reset(0.0);
    let again: Vec<[f32; 2]> = (0..2400).map(|_| unison.process()).collect();
    assert_eq!(first, again);
    let mut single = Oscillator::new(Shape::Saw);
    single.set_frequency(NOTE_57_HZ, RATE_HZ);
    let mut level = Unison::new(Shape::Saw);
    level.set_settings(settings(4, 0.0, 0.0));
    level.set_frequency(NOTE_57_HZ, RATE_HZ);
    for _ in 0..1234 {
        level.process();
        single.process();
    }
    level.retrigger(0.25);
    single.retrigger(0.25);
    for _ in 0..2400 {
        let stacked = level.process();
        let expected = 1.6 * single.process();
        assert!((stacked[0] - expected).abs() <= 1e-5 && stacked[0] == stacked[1]);
    }
}

#[test]
fn bad_controls_stay_finite() {
    let broken = settings(8, f32::INFINITY, f32::NAN);
    let output = render(Shape::Saw, broken, 2400);
    assert!(output.iter().flatten().all(|x| x.is_finite()));
    assert_eq!(gains(3, f32::NAN), gains(3, 0.0));
    assert_eq!(gains(3, 5.0), gains(3, 1.0));
}

#[test]
fn re_enabled_voices_restart_instead_of_resuming_stale_phase() {
    let run = |unison: &mut Unison, frames: usize| -> Vec<[f32; 2]> {
        (0..frames).map(|_| unison.process()).collect()
    };
    let mut toggled = Unison::new(Shape::Saw);
    toggled.set_frequency(NOTE_57_HZ, RATE_HZ);
    toggled.set_settings(settings(8, 0.0, 0.0));
    run(&mut toggled, 1000);
    toggled.set_settings(settings(1, 0.0, 0.0));
    run(&mut toggled, 1000);
    toggled.set_settings(settings(8, 0.0, 0.0));
    let mut steady = Unison::new(Shape::Saw);
    steady.set_frequency(NOTE_57_HZ, RATE_HZ);
    run(&mut steady, 2000);
    steady.set_settings(settings(8, 0.0, 0.0));
    assert_eq!(run(&mut toggled, 2400), run(&mut steady, 2400));
}

#[test]
fn outer_voices_land_on_the_design_cents() {
    for (voices, detune, outer) in [
        (8, 1.0f32, 369.407_126),
        (3, 1.0, 147.914_147),
        (7, 0.5, 44.462_362),
    ] {
        let ratios = ratios(voices, detune);
        assert!(
            (cents(ratios[voices - 1]) - outer).abs() <= 0.001,
            "{voices}"
        );
        assert!((cents(ratios[0]) + outer).abs() <= 0.001, "{voices}");
    }
}

#[test]
fn the_drift_sequence_is_pinned() {
    let mut drift = Drift::new(1);
    for expected in [
        -105.417_799_949_646,
        -52.291_750_907_897_95,
        1.696_801_185_607_910_2,
        81.953_287_124_633_79,
    ] {
        assert!((drift.next_cents(1.0) - expected).abs() <= 1e-9);
    }
}

#[test]
fn gain_changes_ramp_and_dropped_voices_fade_out() {
    let mut unison = Unison::new(Shape::Saw);
    unison.set_settings(settings(8, 0.5, 0.0));
    unison.set_frequency(NOTE_57_HZ, RATE_HZ);
    for _ in 0..100 {
        unison.process();
    }
    unison.set_settings(settings(1, 0.5, 1.0));
    assert_eq!(unison.voices(), 1);
    let mut previous = unison.gains;
    for step in 1..=GAIN_RAMP_SAMPLES {
        unison.process();
        if step < GAIN_RAMP_SAMPLES {
            assert_eq!(unison.sounding, 8);
            for (now, before) in unison.gains.iter().zip(previous).take(8) {
                for channel in 0..2 {
                    assert!((now[channel] - before[channel]).abs() <= 1.0 / 64.0 + 1e-6);
                }
            }
        }
        previous = unison.gains;
    }
    assert_eq!(unison.sounding, 1);
    assert_eq!(unison.gains[0], gains(1, 1.0)[0]);
    assert!(
        unison.gains[1..]
            .iter()
            .all(|g| g[0].abs() <= 1e-6 && g[1].abs() <= 1e-6)
    );
}

#[test]
fn retriggering_mid_fade_settles_at_once() {
    let mut unison = Unison::new(Shape::Saw);
    unison.set_settings(settings(8, 0.5, 0.5));
    unison.set_frequency(NOTE_57_HZ, RATE_HZ);
    unison.process();
    unison.set_settings(settings(2, 0.5, 0.5));
    unison.process();
    unison.retrigger(0.0);
    assert_eq!(unison.sounding, 2);
    assert_eq!(&unison.gains[..2], &gains(2, 0.5)[..2]);
    unison.set_settings(settings(5, 0.5, 0.5));
    unison.process();
    unison.retrigger(0.5);
    assert!((0..480).all(|_| unison.process().iter().all(|x| x.is_finite())));
}

#[test]
fn non_finite_controls_compare_equal_once_sanitised() {
    let mut unison = Unison::new(Shape::Saw);
    unison.set_settings(settings(4, f32::NAN, f32::NAN));
    assert_eq!(unison.settings, settings(4, 0.0, 0.0));
    unison.set_settings(settings(9, 3.0, -1.0));
    assert_eq!(unison.settings, settings(8, 1.0, 0.0));
}
