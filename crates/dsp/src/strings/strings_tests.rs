use super::*;
use crate::fft;
use std::f64::consts::TAU;

const RATES_HZ: [f32; 3] = [44_100.0, 48_000.0, 96_000.0];

fn note_hz(note: u8) -> f32 {
    (440.0 * 2.0_f64.powf((f64::from(note) - 69.0) / 12.0)) as f32
}

fn settings(decay_s: f32, damping: f32, dispersion: f32, pick_position: f32) -> Settings {
    Settings {
        decay_s,
        damping,
        dispersion,
        pick_position,
        pick_direction: 0.0,
        ..Settings::default()
    }
}

fn render(
    rate_hz: f32,
    frequency_hz: f32,
    settings: Settings,
    frames: usize,
    seed: u32,
) -> Vec<f64> {
    let mut string = PluckedString::new(rate_hz, seed).unwrap();
    string.set(settings);
    string.pluck(frequency_hz, 1.0);
    (0..frames).map(|_| f64::from(string.process())).collect()
}

fn projection(signal: &[f64], start: usize, len: usize, cycles_per_sample: f64) -> (f64, f64) {
    (0..len).fold((0.0, 0.0), |(re, im), i| {
        let n = start + i;
        let window = 0.5 - 0.5 * (TAU * i as f64 / len as f64).cos();
        let (sin, cos) = (TAU * cycles_per_sample * n as f64).sin_cos();
        (re + signal[n] * window * cos, im - signal[n] * window * sin)
    })
}

fn magnitude((re, im): (f64, f64)) -> f64 {
    re.hypot(im)
}

fn measured_fundamental_hz(rate_hz: f32, frequency_hz: f32, settings: Settings) -> f64 {
    let period = f64::from(rate_hz / frequency_hz);
    let window = (8.0 * period).round() as usize;
    let first = (4.0 * period).round() as usize;
    let signal = render(rate_hz, frequency_hz, settings, first + 2 * window, 3);
    let cycles = f64::from(frequency_hz) / f64::from(rate_hz);
    let (a, b) = (
        projection(&signal, first, window, cycles),
        projection(&signal, first + window, window, cycles),
    );
    let turned = (b.1 * a.0 - b.0 * a.1).atan2(b.0 * a.0 + b.1 * a.1);
    (cycles + turned / (TAU * window as f64)) * f64::from(rate_hz)
}

#[test]
fn the_fundamental_is_tuned_within_one_cent_from_note_28_to_100() {
    let variants = [
        settings(10.0, 0.0, 0.0, 0.13),
        settings(10.0, 0.8, 0.6, 0.13),
    ];
    for rate_hz in RATES_HZ {
        for note in 28..=100 {
            for variant in variants {
                let frequency_hz = note_hz(note);
                let measured = measured_fundamental_hz(rate_hz, frequency_hz, variant);
                let cents = 1200.0 * (measured / f64::from(frequency_hz)).log2();
                assert!(
                    cents.abs() < 1.0,
                    "{rate_hz} Hz, note {note}: {cents} cents"
                );
            }
        }
    }
}

fn partial_t60_s(signal: &[f64], rate_hz: f32, partial_hz: f64, window: usize, gap: usize) -> f64 {
    let cycles = partial_hz / f64::from(rate_hz);
    let early = magnitude(projection(signal, window, window, cycles));
    let late = magnitude(projection(signal, window + gap, window, cycles));
    60.0 * gap as f64 / f64::from(rate_hz) / (20.0 * (early / late).log10())
}

#[test]
fn the_fundamental_decays_sixty_decibels_in_the_decay_time_within_ten_percent() {
    let rate_hz = 48_000.0;
    for note in [28, 40, 52, 64, 76, 88, 100] {
        for decay_s in [0.3, 1.5, 6.0] {
            for damping in [0.0, 0.7] {
                let frequency_hz = note_hz(note);
                let window = (8.0 * rate_hz / frequency_hz).round() as usize;
                let gap = (decay_s * rate_hz / 3.0) as usize;
                let signal = render(
                    rate_hz,
                    frequency_hz,
                    settings(decay_s, damping, 0.0, 0.13),
                    2 * window + gap,
                    5,
                );
                let t60_s = partial_t60_s(&signal, rate_hz, f64::from(frequency_hz), window, gap);
                assert!(
                    (t60_s / f64::from(decay_s) - 1.0).abs() < 0.1,
                    "note {note}, decay {decay_s}, damping {damping}: {t60_s}"
                );
            }
        }
    }
}

fn sixth_and_first_t60_s(rate_hz: f32, damping: f32) -> (f64, f64) {
    let (frequency_hz, decay_s) = (220.0, 1.5);
    let window = (16.0 * rate_hz / frequency_hz) as usize;
    let gap = (0.1 * rate_hz) as usize;
    let signal = render(
        rate_hz,
        frequency_hz,
        settings(decay_s, damping, 0.0, 0.13),
        2 * window + gap,
        9,
    );
    (
        partial_t60_s(&signal, rate_hz, 6.0 * 220.0, window, gap),
        partial_t60_s(&signal, rate_hz, 220.0, window, gap),
    )
}

#[test]
fn damping_shortens_the_sixth_partial_while_the_fundamental_keeps_its_decay() {
    let mut previous_s = f64::INFINITY;
    for damping in [0.0, 0.25, 0.5, 1.0] {
        let (sixth_s, fundamental_s) = sixth_and_first_t60_s(48_000.0, damping);
        assert!(
            (fundamental_s / 1.5 - 1.0).abs() < 0.1,
            "{damping}: {fundamental_s}"
        );
        if damping == 0.0 {
            assert!((sixth_s / fundamental_s - 1.0).abs() < 0.1, "{sixth_s}");
        }
        assert!(
            sixth_s < previous_s,
            "{damping}: {sixth_s} after {previous_s}"
        );
        previous_s = sixth_s;
    }
    assert!(previous_s < 0.25 * 1.5, "{previous_s}");
}

#[test]
fn damping_and_pick_softness_sound_the_same_at_every_rate() {
    let (reference_s, _) = sixth_and_first_t60_s(48_000.0, 0.7);
    for rate_hz in [44_100.0, 96_000.0, 192_000.0] {
        let (sixth_s, _) = sixth_and_first_t60_s(rate_hz, 0.7);
        assert!(
            (sixth_s / reference_s - 1.0).abs() < 0.1,
            "{rate_hz}: {sixth_s} vs {reference_s}"
        );
    }
    let softened = |rate_hz: f32| {
        let mut string = PluckedString::new(rate_hz, 1).unwrap();
        string.set(Settings {
            pick_direction: 1.0,
            ..Settings::default()
        });
        string.excitation.pole().ln() * f64::from(rate_hz)
    };
    assert!(
        (softened(96_000.0) / softened(44_100.0) - 1.0).abs() < 1e-9,
        "{} {}",
        softened(96_000.0),
        softened(44_100.0)
    );
}

fn offsets(steps: &[(usize, f32, Settings)]) -> (f64, f64) {
    let mut string = PluckedString::new(48_000.0, 4).unwrap();
    let (mut early, mut late) = (0.0, 0.0);
    for frame in 0..(6.5 * 48_000.0) as usize {
        for &(at, frequency_hz, settings) in steps {
            if at == frame {
                string.set(settings);
                if frequency_hz > 0.0 {
                    string.pluck(frequency_hz, 1.0);
                }
            }
        }
        let sample = f64::from(string.process());
        match frame / 24_000 {
            2 => early += sample / 24_000.0,
            12 => late += sample / 24_000.0,
            _ => {}
        }
    }
    (early, late)
}

#[test]
fn pick_changes_mid_burst_leave_no_offset_and_retrigger_offsets_die_away() {
    let base = settings(3.0, 1.0, 0.0, 0.2);
    let moved = Settings {
        pick_position: 0.4,
        ..base
    };
    let (_, late) = offsets(&[(0, 2000.0, base), (8, 0.0, moved)]);
    assert!(late.abs() < 1e-7, "{late}");
    for steps in [
        vec![(0, 1500.0, base), (10, 1800.0, base)],
        vec![(0, 3000.0, base), (5, 2500.0, moved), (9, 1200.0, base)],
    ] {
        let (early, late) = offsets(&steps);
        assert!(early.abs() > 1e-4, "{early}");
        assert!(
            late.abs() <= 0.01 * early.abs() + 1e-7,
            "{early} then {late}"
        );
    }
}

#[test]
fn a_long_damped_string_with_a_leaked_offset_never_grows() {
    let mut string = PluckedString::new(48_000.0, 2).unwrap();
    string.set(settings(30.0, 1.0, 1.0, 0.3));
    string.pluck(1500.0, 1.0);
    let mut signal = Vec::with_capacity(10 * 48_000);
    for frame in 0..10 * 48_000 {
        if frame == 10 {
            string.pluck(1800.0, 1.0);
        }
        signal.push(f64::from(string.process()));
    }
    let second = |index: usize| &signal[index * 48_000..(index + 1) * 48_000];
    let energy = |index: usize| -> f64 { second(index).iter().map(|x| x * x).sum() };
    let mean = |index: usize| second(index).iter().sum::<f64>() / 48_000.0;
    assert!(energy(9) < energy(1), "{} vs {}", energy(9), energy(1));
    assert!(mean(1).abs() > 1e-4, "{}", mean(1));
    assert!(
        mean(9).abs() < 0.5 * mean(1).abs(),
        "{} vs {}",
        mean(9),
        mean(1)
    );
}

#[test]
fn tuning_holds_at_the_rate_extremes_and_at_the_shortest_period() {
    for (rate_hz, notes) in [(8000.0, 28..=76), (768_000.0, 28..=100)] {
        for note in notes.step_by(4) {
            let measured =
                measured_fundamental_hz(rate_hz, note_hz(note), settings(10.0, 0.8, 0.6, 0.13));
            let cents = 1200.0 * (measured / f64::from(note_hz(note))).log2();
            assert!(
                cents.abs() < 1.0,
                "{rate_hz} Hz, note {note}: {cents} cents"
            );
        }
    }
    for rate_hz in RATES_HZ {
        let shortest_hz = rate_hz / MIN_PERIOD_SAMPLES;
        let measured =
            measured_fundamental_hz(rate_hz, shortest_hz, settings(10.0, 1.0, 1.0, 0.13));
        let cents = 1200.0 * (measured / f64::from(shortest_hz)).log2();
        assert!(
            cents.abs() < 1.0,
            "{rate_hz} Hz shortest period: {cents} cents"
        );
    }
}

#[test]
fn a_body_with_hostile_settings_stays_finite() {
    for (mix, size) in [
        (f32::NAN, f32::NAN),
        (f32::INFINITY, f32::NEG_INFINITY),
        (-1.0, 0.0),
    ] {
        let mut body = Body::new(48_000.0).unwrap();
        body.set(BodySettings { mix, size });
        for n in 0..4800 {
            let sample = body.process(if n % 100 == 0 { 1.0 } else { 0.0 });
            assert!(sample.is_finite() && sample.abs() < 4.0);
        }
    }
}

fn harmonic_levels_db(pick_position: f32, harmonics: usize) -> Vec<f64> {
    let (rate_hz, frequency_hz) = (44_100.0, 220.0);
    let period = f64::from(rate_hz / frequency_hz);
    let (start, window) = ((3.0 * period) as usize, (16.0 * period) as usize);
    let mut power = vec![0.0; harmonics + 1];
    for seed in 1..=8 {
        let signal = render(
            rate_hz,
            frequency_hz,
            settings(4.0, 0.0, 0.0, pick_position),
            start + window,
            seed,
        );
        for (k, total) in power.iter_mut().enumerate().skip(1) {
            let cycles = k as f64 * f64::from(frequency_hz / rate_hz);
            *total += magnitude(projection(&signal, start, window, cycles)).powi(2);
        }
    }
    power.iter().map(|p| 10.0 * p.max(1e-300).log10()).collect()
}

#[test]
fn the_pick_position_notches_every_harmonic_at_a_multiple_of_its_inverse() {
    for (pick_position, notches) in [(0.25, [4, 8]), (0.2, [5, 10])] {
        let levels = harmonic_levels_db(pick_position, 11);
        for k in notches {
            let neighbours = 0.5 * (levels[k - 1] + levels[k + 1]);
            assert!(
                levels[k] < neighbours - 15.0,
                "position {pick_position}, harmonic {k}: {} vs {neighbours}",
                levels[k]
            );
        }
    }
}

fn spectrum_peak_hz(signal: &[f64], rate_hz: f64, low_hz: f64, high_hz: f64) -> f64 {
    let size = 1 << 17;
    let mut re = vec![0.0; size];
    let mut im = vec![0.0; size];
    for (n, sample) in signal.iter().enumerate() {
        re[n] = sample * (0.5 - 0.5 * (TAU * n as f64 / signal.len() as f64).cos());
    }
    fft::transform(&mut re, &mut im, false);
    let bin_hz = rate_hz / size as f64;
    let level = |k: usize| re[k].hypot(im[k]).ln();
    let peak = ((low_hz / bin_hz) as usize..=(high_hz / bin_hz) as usize)
        .max_by(|&a, &b| level(a).total_cmp(&level(b)))
        .unwrap();
    let (left, centre, right) = (level(peak - 1), level(peak), level(peak + 1));
    (peak as f64 + 0.5 * (left - right) / (left - 2.0 * centre + right)) * bin_hz
}

fn eighth_partial_stretch_cents(frequency_hz: f32, dispersion: f32) -> f64 {
    let rate_hz = 48_000.0;
    let signal = render(
        rate_hz,
        frequency_hz,
        settings(8.0, 0.0, dispersion, 0.07),
        2400 + (1 << 15),
        4,
    );
    let signal = &signal[2400..];
    let f = f64::from(frequency_hz);
    let mut partials = vec![0.0, spectrum_peak_hz(signal, 48_000.0, 0.9 * f, 1.1 * f)];
    for k in 2..=8 {
        let spacing = partials[k - 1] - partials[k - 2];
        let predicted = partials[k - 1] + spacing;
        partials.push(spectrum_peak_hz(
            signal,
            48_000.0,
            predicted - 0.3 * spacing,
            predicted + 0.3 * spacing,
        ));
    }
    1200.0 * (partials[8] / (8.0 * partials[1])).log2()
}

#[test]
fn inharmonicity_rises_with_dispersion_and_holds_across_octaves() {
    let stretches: Vec<f64> = [0.0, 0.25, 0.5, 1.0]
        .into_iter()
        .map(|dispersion| eighth_partial_stretch_cents(110.0, dispersion))
        .collect();
    let octave_up = eighth_partial_stretch_cents(220.0, 0.5);
    assert!(
        (octave_up / stretches[2] - 1.0).abs() < 0.25,
        "{octave_up} vs {stretches:?}"
    );
    assert!(stretches[0].abs() < 1.0, "{stretches:?}");
    assert!(
        stretches.windows(2).all(|pair| pair[1] > pair[0] + 2.0),
        "{stretches:?}"
    );
    assert!(stretches[3] > 100.0, "{stretches:?}");
}

#[test]
fn the_tuning_allpass_hits_its_phase_delay_exactly() {
    for omega in [0.01, 0.2, 0.5] {
        for delay in [0.5, 0.9, 1.49] {
            let coefficient = Allpass::coefficient_for_delay(delay, omega);
            assert!((Allpass::phase_delay(coefficient, omega) - delay).abs() < 1e-12);
        }
    }
    let mut allpass = Allpass::default();
    allpass.set_coefficient(-0.6);
    let energy: f64 = (0..400)
        .map(|n| allpass.process(if n == 0 { 1.0 } else { 0.0 }).powi(2))
        .sum();
    assert!((energy - 1.0).abs() < 1e-12);
}

fn play(string: &mut PluckedString, frames: usize) -> Vec<u32> {
    (0..frames).map(|_| string.process().to_bits()).collect()
}

#[test]
fn each_seed_replays_bit_for_bit_and_reset_restarts_it() {
    let pluck = |seed| {
        let mut string = PluckedString::new(48_000.0, seed).unwrap();
        string.pluck(196.0, 0.8);
        let first = play(&mut string, 4000);
        string.pluck(330.0, 0.6);
        (string, first)
    };
    let (mut a, first_a) = pluck(11);
    let (mut b, first_b) = pluck(11);
    let (_, first_c) = pluck(12);
    assert_eq!(first_a, first_b);
    assert_ne!(first_a, first_c);
    assert_eq!(play(&mut a, 4000), play(&mut b, 4000));
    a.reset();
    a.pluck(196.0, 0.8);
    assert_eq!(play(&mut a, 4000), first_a);
}

fn hostile_settings(step: usize) -> Settings {
    let pick = [f32::NAN, f32::INFINITY, -1.0, 0.0, 0.5, 1.0, 1e9][step % 7];
    Settings {
        decay_s: [f32::NAN, 0.0, 1e9, f32::INFINITY, 0.02, 30.0, 3.0][(step / 7) % 7],
        release_s: pick,
        damping: pick,
        dispersion: [1.0, f32::NAN, 0.0, f32::NEG_INFINITY][step % 4],
        pick_position: pick,
        pick_direction: pick,
        noise: pick,
    }
}

#[test]
fn hostile_settings_and_notes_stay_finite_and_bounded_at_every_rate() {
    for rate_hz in [8000.0, 48_000.0, 768_000.0] {
        let mut string = PluckedString::new(rate_hz, 2).unwrap();
        let notes = [f32::NAN, 0.0, -5.0, 20.0, 440.0, 4000.0, 1e9, f32::INFINITY];
        for step in 0..120 {
            string.set(hostile_settings(step));
            string.pluck(
                notes[step % notes.len()],
                [1.0, f32::NAN, 2.0, 0.3][step % 4],
            );
            for _ in 0..(rate_hz as usize / 100) {
                let sample = string.process();
                assert!(
                    sample.is_finite() && sample.abs() < 8.0,
                    "{rate_hz}, {step}: {sample}"
                );
            }
            if step % 3 == 0 {
                string.release();
            }
        }
    }
    assert!(PluckedString::new(7999.0, 1).is_none());
    assert!(PluckedString::new(f32::NAN, 1).is_none());
}

#[test]
fn a_released_string_falls_silent_and_stops_processing() {
    let mut string = PluckedString::new(48_000.0, 6).unwrap();
    assert!(!string.is_active());
    assert_eq!(string.process(), 0.0);
    string.set(Settings {
        release_s: 0.05,
        ..Settings::default()
    });
    string.pluck(110.0, 1.0);
    play(&mut string, 4800);
    assert!(string.is_active());
    string.release();
    play(&mut string, 12_000);
    assert!(!string.is_active());
    assert!(play(&mut string, 100).iter().all(|&bits| bits == 0));
}

#[test]
fn velocity_scales_the_pluck_linearly() {
    let loud = render(48_000.0, 147.0, Settings::default(), 3000, 8);
    let mut string = PluckedString::new(48_000.0, 8).unwrap();
    string.pluck(147.0, 0.25);
    for &sample in &loud {
        let quiet = f64::from(string.process());
        assert!((quiet - 0.25 * sample).abs() < 1e-6);
    }
}

#[test]
fn notes_clamp_to_twenty_hertz_and_a_twelve_sample_period() {
    let mut string = PluckedString::new(48_000.0, 1).unwrap();
    for (frequency_hz, expected_hz) in [(5.0, 20.0), (f32::NAN, 20.0), (9000.0, 4000.0)] {
        string.pluck(frequency_hz, 1.0);
        assert!((string.frequency_hz() - expected_hz).abs() < 1e-3);
    }
    let design = string.design();
    assert!(design.integer_delay_samples >= 1);
    let dc_limit = (-crate::resonator::LN_1000 / (4000.0 * 3.0)).exp().sqrt();
    assert!(design.loss_gain / (1.0 - design.loss_pole) <= dc_limit + 1e-12);
}

fn largest_step(signal: &[f64]) -> f64 {
    signal
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f64::max)
}

fn ringing(frequency_hz: f32, noise: f32) -> PluckedString {
    let mut string = PluckedString::new(48_000.0, 5).unwrap();
    string.set(Settings {
        decay_s: 20.0,
        noise,
        ..Settings::default()
    });
    string.pluck(frequency_hz, 1.0);
    for _ in 0..24_000 {
        string.process();
    }
    string
}

fn run(string: &mut PluckedString, frames: usize) -> Vec<f64> {
    (0..frames).map(|_| f64::from(string.process())).collect()
}

#[test]
fn a_restrike_fades_the_ringing_note_out_without_a_click() {
    for (frequency_hz, next_hz) in [(82.41, 82.41), (164.81, 329.63), (1975.5, 110.0)] {
        let mut string = ringing(frequency_hz, 0.0);
        let before = run(&mut string, 2000);
        let level = before.iter().fold(0.0, |max: f64, x| max.max(x.abs()));
        string.restrike(next_hz, 0.05);
        let mut after = vec![*before.last().unwrap()];
        after.extend(run(&mut string, 4000));
        assert!(
            largest_step(&after) <= 3.0 * largest_step(&before),
            "{frequency_hz}: {} vs {}",
            largest_step(&after),
            largest_step(&before)
        );
        let mut silent = ringing(frequency_hz, 0.0);
        silent.restrike(next_hz, 0.0);
        let window = 2 * silent.design().integer_delay_samples + 200;
        let rest = run(&mut silent, window + 2000);
        let leak = rest[window..]
            .iter()
            .fold(0.0, |max: f64, x| max.max(x.abs()));
        assert!(leak < 1e-4 * level, "{frequency_hz}: {leak} vs {level}");
    }
}

#[test]
fn a_second_restrike_within_the_fade_keeps_the_old_note_fading() {
    for (first_hz, second_hz, third_hz) in [
        (82.41, 82.41, 82.41),
        (55.0, 880.0, 440.0),
        (82.41, 1975.5, 1975.5),
    ] {
        let burst = (48_000.0 / f64::from(second_hz)).round() as usize;
        for gap in [0, 1, 30, burst, burst + 30, burst + 100, burst + 300, 1200] {
            let mut string = ringing(first_hz, 0.0);
            let before = run(&mut string, 2000);
            string.restrike(second_hz, 0.05);
            let mut after = vec![*before.last().unwrap()];
            after.extend(run(&mut string, gap));
            string.restrike(third_hz, 0.05);
            after.extend(run(&mut string, 4000));
            let mut fresh = PluckedString::new(48_000.0, 5).unwrap();
            fresh.set(Settings {
                decay_s: 20.0,
                noise: 0.0,
                ..Settings::default()
            });
            fresh.pluck(second_hz, 0.05);
            let mut own = run(&mut fresh, gap);
            fresh.pluck(third_hz, 0.05);
            own.extend(run(&mut fresh, 4000));
            assert!(
                largest_step(&after) <= 3.0 * largest_step(&before) + largest_step(&own),
                "{second_hz} {gap}: {} vs {} and {}",
                largest_step(&after),
                largest_step(&before),
                largest_step(&own)
            );
        }
    }
}

#[test]
fn a_longer_loop_after_a_restrike_never_reads_the_old_note() {
    for frequency_hz in [82.41, 220.0, 440.0] {
        let stiff = Settings {
            decay_s: 20.0,
            dispersion: 1.0,
            damping: 1.0,
            noise: 0.0,
            ..Settings::default()
        };
        let mut string = PluckedString::new(48_000.0, 5).unwrap();
        string.set(stiff);
        string.pluck(frequency_hz, 1.0);
        run(&mut string, 24_000);
        let level = run(&mut string, 2000)
            .iter()
            .fold(0.0, |max: f64, x| max.max(x.abs()));
        string.restrike(frequency_hz, 0.0);
        run(&mut string, 5);
        string.set(Settings {
            dispersion: 0.0,
            damping: 0.0,
            ..stiff
        });
        let window = 2 * string.design().integer_delay_samples + 200;
        let rest = run(&mut string, window + 2000);
        let leak = rest[window..]
            .iter()
            .fold(0.0, |max: f64, x| max.max(x.abs()));
        assert!(leak < 1e-4 * level, "{frequency_hz}: {leak} vs {level}");
    }
}

#[test]
fn restrikes_keep_the_noise_running_and_match_a_pluck_on_a_silent_string() {
    let mut string = ringing(220.0, 1.0);
    string.restrike(220.0, 1.0);
    let mut fresh = ringing(220.0, 1.0);
    fresh.reset();
    fresh.pluck(220.0, 1.0);
    let window = string.design().integer_delay_samples;
    let restruck = run(&mut string, window + 4000);
    let replayed = run(&mut fresh, window + 4000);
    let difference = restruck[window..]
        .iter()
        .zip(&replayed[window..])
        .fold(0.0, |max: f64, (a, b)| max.max((a - b).abs()));
    assert!(difference > 0.01, "{difference}");
    let mut quiet = PluckedString::new(48_000.0, 5).unwrap();
    quiet.restrike(220.0, 1.0);
    let mut plain = PluckedString::new(48_000.0, 5).unwrap();
    plain.pluck(220.0, 1.0);
    assert_eq!(run(&mut quiet, 4000), run(&mut plain, 4000));
}
