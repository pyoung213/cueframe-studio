use super::*;

const RATE_HZ: f32 = 48_000.0;
const RADIANS_PER_LEVEL: f64 = 4.0 * PI;
const NOTE: Note = Note {
    channel: 0,
    key: 69,
};

fn silent_operator() -> OperatorSettings {
    OperatorSettings {
        level: 0.0,
        ..OperatorSettings::default()
    }
}

fn fixed(hz: f32, level: f32) -> OperatorSettings {
    OperatorSettings {
        fixed: true,
        fixed_hz: hz,
        level,
        ..OperatorSettings::default()
    }
}

fn ratio(ratio: f32, level: f32) -> OperatorSettings {
    OperatorSettings {
        ratio,
        level,
        ..OperatorSettings::default()
    }
}

fn patch(algorithm: usize, operators: [OperatorSettings; OPERATORS]) -> Patch {
    Patch {
        algorithm,
        feedback: 0.0,
        operators,
    }
}

fn synth<const VOICES: usize>(patch: &Patch) -> Synth<VOICES> {
    let mut synth = Synth::new(RATE_HZ).unwrap();
    synth.set_patch(patch);
    synth
}

fn render<const VOICES: usize>(synth: &mut Synth<VOICES>, frames: usize) -> Vec<f64> {
    (0..frames).map(|_| f64::from(synth.process())).collect()
}

fn played(patch: &Patch, frames: usize) -> Vec<f64> {
    let mut synth = synth::<1>(patch);
    synth.note_on(NOTE, 1.0);
    render(&mut synth, frames)
}

fn amplitude_at(samples: &[f64], hz: f64) -> f64 {
    let step = TAU * hz / f64::from(RATE_HZ);
    let (re, im) = samples
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |(re, im), (n, &y)| {
            let angle = step * n as f64;
            (re + y * angle.cos(), im - y * angle.sin())
        });
    2.0 * re.hypot(im) / samples.len() as f64
}

fn bessel(order: i32, x: f64) -> f64 {
    let n = order.unsigned_abs();
    let mut term = (x / 2.0).powi(n as i32) / (1..=n).map(f64::from).product::<f64>();
    let mut sum = term;
    for m in 1..40 {
        term *= -(x / 2.0).powi(2) / (f64::from(m) * f64::from(m + n));
        sum += term;
    }
    if order < 0 && n % 2 == 1 { -sum } else { sum }
}

fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

#[test]
fn a_single_modulator_pair_puts_bessel_sideband_levels_within_a_tenth_of_a_db() {
    let (carrier_hz, modulator_hz) = (6000.0, 750.0);
    for index in [0.5, 1.0, 2.0, 3.0] {
        let samples = played(
            &patch(
                0,
                [
                    fixed(carrier_hz as f32, 1.0),
                    fixed(modulator_hz as f32, (index / RADIANS_PER_LEVEL) as f32),
                    silent_operator(),
                    silent_operator(),
                ],
            ),
            RATE_HZ as usize,
        );
        let mut checked = 0;
        for k in -6..=6 {
            let expected = bessel(k, index).abs();
            if expected < 0.01 {
                continue;
            }
            let measured = amplitude_at(&samples, carrier_hz + f64::from(k) * modulator_hz);
            let error = db(measured / expected);
            assert!(
                error.abs() <= 0.1,
                "index {index}, sideband {k}: {error} dB"
            );
            checked += 1;
        }
        assert!(checked >= 3, "index {index} checked {checked} sidebands");
    }
}

#[test]
fn zero_index_leaves_a_pure_carrier() {
    let samples = played(
        &patch(
            0,
            [
                fixed(6000.0, 1.0),
                fixed(750.0, 0.0),
                silent_operator(),
                silent_operator(),
            ],
        ),
        RATE_HZ as usize,
    );
    assert!((amplitude_at(&samples, 6000.0) - 1.0).abs() < 1e-6);
    assert!(amplitude_at(&samples, 6750.0) < 1e-6);
}

type Routing = (&'static [(usize, usize)], &'static [usize]);

fn routing(algorithm: usize, levels: [f32; OPERATORS]) -> Vec<f64> {
    let rates = [1.0, 1.5, 2.25, 3.5];
    played(
        &patch(
            algorithm,
            std::array::from_fn(|i| ratio(rates[i], levels[i])),
        ),
        2048,
    )
}

#[test]
fn every_algorithm_routes_exactly_its_listed_modulators_and_carriers() {
    let expected: [Routing; 8] = [
        (&[(1, 0), (2, 1), (3, 2)], &[0]),
        (&[(1, 0), (2, 1), (3, 1)], &[0]),
        (&[(1, 0), (2, 1), (3, 0)], &[0]),
        (&[(1, 0), (2, 0), (3, 2)], &[0]),
        (&[(1, 0), (3, 2)], &[0, 2]),
        (&[(3, 0), (3, 1), (3, 2)], &[0, 1, 2]),
        (&[(3, 2)], &[0, 1, 2]),
        (&[], &[0, 1, 2, 3]),
    ];
    for (algorithm, (edges, carriers)) in expected.iter().enumerate() {
        let alone: [Vec<f64>; OPERATORS] = std::array::from_fn(|i| {
            let mut levels = [0.0; OPERATORS];
            levels[i] = 1.0;
            routing(algorithm, levels)
        });
        for (i, samples) in alone.iter().enumerate() {
            let peak = samples.iter().fold(0.0_f64, |peak, y| peak.max(y.abs()));
            let expected_peak = 1.0 / carriers.len() as f64;
            if carriers.contains(&i) {
                assert!(
                    (peak - expected_peak).abs() < 1e-3,
                    "{algorithm}: op {i} peak {peak}"
                );
            } else {
                assert_eq!(peak, 0.0, "{algorithm}: op {i} is not a carrier");
            }
        }
        let levels = [0.9, 0.4, 0.3, 0.2];
        let rendered = routing(algorithm, levels);
        let rates = [1.0, 1.5, 2.25, 3.5];
        let increment = |i: usize| 440.0 * rates[i] / f64::from(RATE_HZ);
        let mut phases = [0.0_f64; OPERATORS];
        for (n, &sample) in rendered.iter().enumerate() {
            let mut outputs = [0.0; OPERATORS];
            for target in (0..OPERATORS).rev() {
                let modulation: f64 = edges
                    .iter()
                    .filter(|edge| edge.1 == target)
                    .map(|edge| outputs[edge.0])
                    .sum();
                outputs[target] = (TAU * phases[target] + RADIANS_PER_LEVEL * modulation).sin()
                    * f64::from(levels[target]);
                phases[target] = (phases[target] + increment(target)).fract();
            }
            let expected =
                carriers.iter().map(|&i| outputs[i]).sum::<f64>() / carriers.len() as f64;
            assert!(
                (sample - expected).abs() < 1e-5,
                "algorithm {algorithm}, frame {n}: {sample} vs {expected}"
            );
        }
    }
}

fn feedback_only(feedback: f32) -> Patch {
    Patch {
        algorithm: 7,
        feedback,
        operators: [
            silent_operator(),
            silent_operator(),
            silent_operator(),
            fixed(220.0, 1.0),
        ],
    }
}

fn nyquist_amplitude(samples: &[f64]) -> f64 {
    let sum: f64 = samples
        .iter()
        .enumerate()
        .map(|(n, y)| if n % 2 == 0 { *y } else { -*y })
        .sum();
    (sum / samples.len() as f64).abs()
}

#[test]
fn maximum_feedback_stays_bounded_without_hunting_at_nyquist() {
    for rate_hz in [44_100.0, 48_000.0, 96_000.0] {
        let mut synth = Synth::<1>::new(rate_hz).unwrap();
        synth.set_patch(&feedback_only(1.0));
        synth.note_on(NOTE, 1.0);
        let samples = render(&mut synth, rate_hz as usize);
        let peak = samples.iter().fold(0.0_f64, |peak, y| peak.max(y.abs()));
        assert!(peak <= 0.25 + 1e-6, "{rate_hz}: peak {peak}");
        assert!(samples.iter().all(|y| y.is_finite()));
        let hunting = nyquist_amplitude(&samples[samples.len() / 2..]);
        assert!(hunting < 1e-4, "{rate_hz}: Nyquist amplitude {hunting}");
    }
}

#[test]
fn feedback_adds_harmonics_that_grow_with_the_amount() {
    let distortion = |feedback| {
        let samples = played(&feedback_only(feedback), 48_000);
        let harmonics: f64 = (2..=12)
            .map(|h| amplitude_at(&samples, 220.0 * f64::from(h)).powi(2))
            .sum();
        harmonics.sqrt() / amplitude_at(&samples, 220.0)
    };
    let (none, half, full) = (distortion(0.0), distortion(0.5), distortion(1.0));
    assert!(none < 1e-5, "{none}");
    assert!(half > 0.1 && full > half, "{half} {full}");
}

#[test]
fn every_algorithm_stays_bounded_and_finite_at_maximum_index_and_feedback() {
    for algorithm in 0..ALGORITHMS.len() {
        let mut synth = Synth::<4>::new(RATE_HZ).unwrap();
        synth.set_patch(&Patch {
            algorithm,
            feedback: 1.0,
            operators: std::array::from_fn(|i| ratio([1.0, 7.0, 13.0, 32.0][i], 1.0)),
        });
        for key in [96, 108, 120, 127] {
            synth.note_on(Note { channel: 0, key }, 1.0);
        }
        let samples = render(&mut synth, 24_000);
        let peak = samples.iter().fold(0.0_f64, |peak, y| peak.max(y.abs()));
        assert!(samples.iter().all(|y| y.is_finite()), "{algorithm}");
        assert!(peak <= 4.0 + 1e-6, "algorithm {algorithm}: peak {peak}");
    }
}

fn first_frame(synth: &mut Synth<1>, mut done: impl FnMut(&Synth<1>) -> bool) -> usize {
    (1..=RATE_HZ as usize)
        .find(|_| {
            synth.process();
            done(synth)
        })
        .unwrap()
}

#[test]
fn envelopes_follow_their_stage_times() {
    let mut carrier = ratio(1.0, 1.0);
    carrier.envelope = AdsrTimes {
        attack_ms: 10.0,
        decay_ms: 20.0,
        sustain: 0.5,
        release_ms: 30.0,
    };
    let mut synth = synth::<1>(&patch(
        7,
        [
            carrier,
            silent_operator(),
            silent_operator(),
            silent_operator(),
        ],
    ));
    synth.note_on(NOTE, 1.0);
    let level = |synth: &Synth<1>| synth.voices[0].operators[0].envelope.level();
    let peak = first_frame(&mut synth, |synth| level(synth) >= 1.0);
    assert!(peak.abs_diff(480) <= 1, "attack peak at {peak}");
    let settled = first_frame(&mut synth, |synth| level(synth) <= 0.5);
    assert!(
        (0.85 * 960.0..=960.0).contains(&(settled as f64)),
        "decay {settled}"
    );
    synth.note_off(NOTE);
    let silent = first_frame(&mut synth, |synth| !synth.is_active());
    assert!(
        (0.85 * 1440.0..=1440.0).contains(&(silent as f64)),
        "release {silent}"
    );
}

#[test]
fn each_operator_keeps_its_own_envelope() {
    let mut modulator = fixed(750.0, 0.2);
    modulator.envelope = AdsrTimes {
        attack_ms: 0.0,
        decay_ms: 50.0,
        sustain: 0.0,
        release_ms: 0.0,
    };
    let samples = played(
        &patch(
            0,
            [
                fixed(6000.0, 1.0),
                modulator,
                silent_operator(),
                silent_operator(),
            ],
        ),
        RATE_HZ as usize,
    );
    let early = amplitude_at(&samples[..1200], 6750.0);
    let late = amplitude_at(&samples[24_000..], 6750.0);
    let carrier = amplitude_at(&samples[24_000..], 6000.0);
    assert!(early > 0.1, "{early}");
    assert!(late < 1e-6, "{late}");
    assert!((carrier - 1.0).abs() < 1e-6, "{carrier}");
}

#[test]
fn ratio_fixed_and_detuned_operators_land_on_their_frequencies() {
    let mut detuned = ratio(2.0, 1.0);
    detuned.detune_cents = 50.0;
    let cases = [
        (ratio(1.0, 1.0), 440.0),
        (ratio(0.5, 1.0), 220.0),
        (ratio(3.0, 1.0), 1320.0),
        (fixed(1000.0, 1.0), 1000.0),
        (detuned, 880.0 * 2.0_f64.powf(50.0 / 1200.0)),
    ];
    for (operator, hz) in cases {
        let samples = played(
            &patch(
                7,
                [
                    operator,
                    silent_operator(),
                    silent_operator(),
                    silent_operator(),
                ],
            ),
            RATE_HZ as usize,
        );
        let amplitude = amplitude_at(&samples, hz);
        assert!((amplitude - 0.25).abs() < 1e-3, "{hz} Hz: {amplitude}");
    }
}

#[test]
fn fixed_operators_ignore_the_key_and_bend_while_ratio_operators_follow_both() {
    let single = |operator, key, bend| {
        let mut synth = synth::<1>(&patch(
            7,
            [
                operator,
                silent_operator(),
                silent_operator(),
                silent_operator(),
            ],
        ));
        synth.set_bend(bend);
        synth.note_on(Note { channel: 0, key }, 1.0);
        render(&mut synth, RATE_HZ as usize)
    };
    let fixed_samples = single(fixed(1000.0, 1.0), 40, 12.0);
    assert!((amplitude_at(&fixed_samples, 1000.0) - 0.25).abs() < 1e-3);
    let ratio_samples = single(ratio(1.0, 1.0), 57, 12.0);
    assert!((amplitude_at(&ratio_samples, 440.0) - 0.25).abs() < 1e-3);
}

#[test]
fn velocity_sensitivity_scales_operator_level() {
    let mut carrier = fixed(1000.0, 0.8);
    carrier.velocity_sensitivity = 0.5;
    let level = |velocity| {
        let mut synth = synth::<1>(&patch(
            7,
            [
                carrier,
                silent_operator(),
                silent_operator(),
                silent_operator(),
            ],
        ));
        synth.note_on(NOTE, velocity);
        4.0 * amplitude_at(&render(&mut synth, RATE_HZ as usize), 1000.0)
    };
    assert!((level(1.0) - 0.8).abs() < 1e-5);
    assert!((level(0.5) - 0.8 * 0.75).abs() < 1e-5);
    assert!((level(0.1) - 0.8 * 0.55).abs() < 1e-5);
}

fn plucked() -> Patch {
    let mut carrier = fixed(1000.0, 1.0);
    carrier.envelope.release_ms = 10.0;
    patch(
        7,
        [
            carrier,
            silent_operator(),
            silent_operator(),
            silent_operator(),
        ],
    )
}

#[test]
fn notes_share_voices_and_the_oldest_is_stolen() {
    let mut synth = synth::<2>(&plucked());
    for key in [60, 64, 67] {
        synth.note_on(Note { channel: 0, key }, 1.0);
    }
    assert_eq!(
        synth.allocator.note(0),
        Some(Note {
            channel: 0,
            key: 67
        })
    );
    assert_eq!(
        synth.allocator.note(1),
        Some(Note {
            channel: 0,
            key: 64
        })
    );
    let samples = render(&mut synth, 4800);
    let peak = samples.iter().fold(0.0_f64, |peak, y| peak.max(y.abs()));
    assert!((peak - 0.5).abs() < 1e-3, "{peak}");
}

#[test]
fn released_voices_free_their_slot_after_the_release() {
    let mut synth = synth::<2>(&plucked());
    synth.note_on(NOTE, 1.0);
    render(&mut synth, 100);
    synth.note_off(NOTE);
    assert_eq!(synth.allocator.state(0), VoiceState::Released);
    render(&mut synth, 480);
    assert!(!synth.is_active());
    render(&mut synth, 1);
    assert_eq!(synth.allocator.state(0), VoiceState::Idle);
}

#[test]
fn the_sustain_pedal_holds_released_notes_until_it_lifts() {
    let mut synth = synth::<2>(&plucked());
    synth.set_sustain(true);
    synth.note_on(NOTE, 1.0);
    synth.note_off(NOTE);
    render(&mut synth, 4800);
    assert!(synth.is_active());
    synth.set_sustain(false);
    render(&mut synth, 480);
    assert!(!synth.is_active());
}

#[test]
fn reset_silences_every_voice() {
    let mut synth = synth::<2>(&plucked());
    synth.note_on(NOTE, 1.0);
    render(&mut synth, 10);
    synth.reset();
    assert!(!synth.is_active());
    assert_eq!(synth.allocator.state(0), VoiceState::Idle);
    assert_eq!(synth.process(), 0.0);
}

#[test]
fn unusable_settings_are_clamped_to_finite_output() {
    let wild = OperatorSettings {
        fixed: false,
        ratio: f32::NAN,
        fixed_hz: f32::INFINITY,
        detune_cents: f32::NAN,
        level: 7.0,
        velocity_sensitivity: -3.0,
        envelope: AdsrTimes {
            attack_ms: f32::NAN,
            decay_ms: f32::INFINITY,
            sustain: f32::NAN,
            release_ms: -1.0,
        },
    };
    let mut synth = synth::<2>(&Patch {
        algorithm: 99,
        feedback: f32::NAN,
        operators: [wild; OPERATORS],
    });
    synth.set_bend(f32::NAN);
    synth.note_on(NOTE, 1.0);
    let samples = render(&mut synth, 4800);
    assert!(
        samples
            .iter()
            .all(|y| y.is_finite() && y.abs() <= 1.0 + 1e-6)
    );
    assert!(samples.iter().any(|y| y.abs() > 0.01));
    assert!(Synth::<1>::new(f32::NAN).is_none());
    assert!(Synth::<1>::new(1000.0).is_none());
}

#[test]
fn a_note_after_silence_restarts_every_phase_and_the_feedback_history() {
    let mut patch = feedback_only(0.7);
    patch.algorithm = 4;
    patch.operators[0] = ratio(1.0, 0.8);
    patch.operators[1] = ratio(2.0, 0.3);
    patch.operators[2] = ratio(1.5, 0.6);
    patch.operators[3].level = 0.2;
    for operator in &mut patch.operators {
        operator.envelope.release_ms = 5.0;
    }
    let mut synth = synth::<1>(&patch);
    synth.note_on(NOTE, 1.0);
    let first = render(&mut synth, 1000);
    synth.note_off(NOTE);
    render(&mut synth, 1037);
    assert!(!synth.is_active());
    synth.note_on(NOTE, 1.0);
    assert_eq!(render(&mut synth, 1000), first);
    synth.reset();
    synth.note_on(NOTE, 1.0);
    assert_eq!(render(&mut synth, 1000), first);
}

#[test]
fn a_non_finite_velocity_releases_a_held_key_without_leaving_it_stuck() {
    let mut fresh = synth::<2>(&plucked());
    fresh.note_on(NOTE, f32::INFINITY);
    assert!(render(&mut fresh, 100).iter().all(|y| *y == 0.0));
    let mut synth = synth::<2>(&plucked());
    synth.note_on(NOTE, 1.0);
    render(&mut synth, 100);
    for velocity in [f32::INFINITY, f32::NAN] {
        synth.note_on(NOTE, velocity);
        render(&mut synth, 1000);
        assert!(!synth.is_active(), "{velocity}");
        synth.note_on(NOTE, 1.0);
        render(&mut synth, 100);
    }
}

#[test]
fn modulators_left_ringing_by_silent_carriers_do_not_return_after_an_algorithm_change() {
    let mut carrier = fixed(1000.0, 1.0);
    carrier.envelope.release_ms = 1.0;
    let mut modulator = fixed(300.0, 1.0);
    modulator.envelope.release_ms = 2000.0;
    let mut synth = synth::<1>(&patch(
        0,
        [carrier, modulator, silent_operator(), silent_operator()],
    ));
    synth.note_on(NOTE, 1.0);
    render(&mut synth, 100);
    synth.note_off(NOTE);
    render(&mut synth, 200);
    assert!(!synth.is_active());
    synth.set_patch(&patch(
        7,
        [carrier, modulator, silent_operator(), silent_operator()],
    ));
    assert!(!synth.is_active());
    assert!(render(&mut synth, 100).iter().all(|y| *y == 0.0));
}

#[test]
fn a_choke_silences_its_note_at_once_even_under_the_pedal() {
    let mut synth = synth::<2>(&plucked());
    synth.set_sustain(true);
    let other = Note {
        channel: 1,
        key: 69,
    };
    synth.note_on(NOTE, 1.0);
    synth.note_on(other, 1.0);
    synth.note_off(NOTE);
    render(&mut synth, 10);
    synth.choke(NOTE);
    assert_eq!(synth.allocator.state(0), VoiceState::Idle);
    assert!(!synth.voices[0].sounding(synth.prepared.algorithm));
    assert!(synth.voices[1].sounding(synth.prepared.algorithm));
    synth.choke(other);
    assert!(!synth.is_active());
    assert_eq!(synth.process(), 0.0);
}
