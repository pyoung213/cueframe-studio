use super::*;

const RATE_HZ: f32 = 48_000.0;

fn envelope(curve: EnvelopeCurve, times: AdsrTimes) -> Envelope {
    let mut envelope = Envelope::new(curve, Retrigger::FromCurrent);
    envelope.set_times(times, RATE_HZ);
    envelope
}

fn times(attack_ms: f32, decay_ms: f32, sustain: f32, release_ms: f32) -> AdsrTimes {
    AdsrTimes {
        attack_ms,
        decay_ms,
        sustain,
        release_ms,
    }
}

fn samples_while(envelope: &mut Envelope, mut condition: impl FnMut(&Envelope) -> bool) -> usize {
    let mut count = 0;
    while condition(envelope) && count < 10_000_000 {
        envelope.process();
        count += 1;
    }
    count
}

fn assert_near(actual: usize, expected: usize) {
    assert!(actual.abs_diff(expected) <= 1, "{actual} vs {expected}");
}

#[test]
fn stages_take_their_full_scale_times_at_each_sample_rate() {
    for curve in [
        EnvelopeCurve::Linear,
        EnvelopeCurve::Exponential,
        EnvelopeCurve::Normalised,
    ] {
        for rate_hz in [44_100.0, 48_000.0, 96_000.0] {
            let samples = |ms: f32| (ms * rate_hz / 1000.0).round() as usize;
            let mut envelope = Envelope::new(curve, Retrigger::FromZero);
            envelope.set_times(times(10.0, 20.0, 0.0, 30.0), rate_hz);
            envelope.note_on();
            assert_near(
                samples_while(&mut envelope, |e| e.stage() == Stage::Attack),
                samples(10.0),
            );
            assert_near(
                samples_while(&mut envelope, |e| e.level() > 0.0),
                samples(20.0),
            );
            envelope.set_times(times(10.0, 20.0, 1.0, 30.0), rate_hz);
            envelope.note_on();
            samples_while(&mut envelope, |e| e.stage() == Stage::Attack);
            envelope.note_off();
            assert_near(
                samples_while(&mut envelope, |e| e.is_active()),
                samples(30.0),
            );
            assert_eq!(envelope.level(), 0.0, "{curve:?} at {rate_hz} Hz");
        }
    }
}

#[test]
fn linear_decay_to_a_sustain_level_takes_its_share_of_the_full_scale_time() {
    let mut envelope = envelope(EnvelopeCurve::Linear, times(0.0, 20.0, 0.5, 30.0));
    envelope.note_on();
    envelope.process();
    assert_near(samples_while(&mut envelope, |e| e.level() > 0.5), 480);
    envelope.note_off();
    assert_near(samples_while(&mut envelope, |e| e.is_active()), 720);
}

#[test]
fn exponential_stages_follow_the_overshoot_curve_at_half_time() {
    let mut envelope = envelope(EnvelopeCurve::Exponential, times(10.0, 10.0, 0.0, 10.0));
    envelope.note_on();
    let attack: Vec<f32> = (0..240).map(|_| envelope.process()).collect();
    let r = ATTACK_OVERSHOOT;
    let expected = (1.0 + r) * (1.0 - (r / (1.0 + r)).sqrt());
    assert!(
        (f64::from(attack[239]) - expected).abs() < 1e-3,
        "{}",
        attack[239]
    );
    assert!(attack.windows(2).all(|pair| pair[1] > pair[0]));
    samples_while(&mut envelope, |e| e.stage() == Stage::Attack);
    let decay: Vec<f32> = (0..240).map(|_| envelope.process()).collect();
    let r = DECAY_OVERSHOOT;
    let expected = -r + (1.0 + r) * (r / (1.0 + r)).sqrt();
    assert!(
        (f64::from(decay[239]) - expected).abs() < 1e-3,
        "{}",
        decay[239]
    );
    assert!(decay.windows(2).all(|pair| pair[1] < pair[0]));
}

#[test]
fn retrigger_modes_restart_from_zero_from_the_current_level_or_not_at_all() {
    let settings = times(10.0, 10.0, 0.5, 10.0);
    let mut hard = Envelope::new(EnvelopeCurve::Linear, Retrigger::FromZero);
    hard.set_times(settings, RATE_HZ);
    hard.note_on();
    samples_while(&mut hard, |e| e.level() > 0.5 || e.stage() == Stage::Attack);
    hard.note_on();
    assert!((hard.process() - 1.0 / 480.0).abs() < 1e-6);

    let mut soft = envelope(EnvelopeCurve::Linear, settings);
    soft.note_on();
    samples_while(&mut soft, |e| e.level() > 0.5 || e.stage() == Stage::Attack);
    soft.note_off();
    (0..48).for_each(|_| _ = soft.process());
    let before = soft.level();
    soft.note_on();
    assert!((soft.process() - before - 1.0 / 480.0).abs() < 1e-6);

    let mut legato = Envelope::new(EnvelopeCurve::Linear, Retrigger::Legato);
    legato.set_times(settings, RATE_HZ);
    legato.note_on();
    (0..600).for_each(|_| _ = legato.process());
    let before = legato.level();
    legato.note_on();
    assert_eq!(legato.stage(), Stage::Decay);
    assert!(legato.process() < before);
    legato.note_off();
    legato.process();
    legato.note_on();
    assert_eq!(legato.stage(), Stage::Attack);
}

#[test]
fn level_moves_without_steps_through_releases_and_sustain_changes() {
    for curve in [
        EnvelopeCurve::Linear,
        EnvelopeCurve::Exponential,
        EnvelopeCurve::Normalised,
    ] {
        let mut envelope = envelope(curve, times(5.0, 5.0, 0.3, 5.0));
        envelope.note_on();
        let mut output: Vec<f32> = (0..100).map(|_| envelope.process()).collect();
        envelope.note_off();
        output.extend((0..100).map(|_| envelope.process()));
        envelope.note_on();
        output.extend((0..600).map(|_| envelope.process()));
        envelope.set_times(times(5.0, 5.0, 0.8, 5.0), RATE_HZ);
        output.extend((0..600).map(|_| envelope.process()));
        assert!((envelope.level() - 0.8).abs() < 1e-6, "{curve:?}");
        let largest = output
            .windows(2)
            .map(|p| (p[1] - p[0]).abs())
            .fold(0.0, f32::max);
        let natural = match curve {
            EnvelopeCurve::Linear => 1.0 / 240.0,
            EnvelopeCurve::Exponential => {
                1.0 - (DECAY_OVERSHOOT / (1.0 + DECAY_OVERSHOOT)).powf(1.0 / 240.0) as f32
            }
            EnvelopeCurve::Normalised => {
                let k = f64::from(DEFAULT_CURVE_CONSTANT);
                ((1.0 - (-k / 240.0).exp()) / (1.0 - (-k).exp())) as f32
            }
        };
        assert!(
            largest <= natural * 1.001,
            "{curve:?}: {largest} vs {natural}"
        );
    }
}

#[test]
fn zero_and_invalid_settings_act_at_once_and_idle_stays_silent() {
    let mut envelope = envelope(
        EnvelopeCurve::Exponential,
        times(0.0, -3.0, f32::NAN, f32::NAN),
    );
    assert_eq!(envelope.process(), 0.0);
    envelope.note_off();
    assert_eq!(envelope.stage(), Stage::Idle);
    envelope.note_on();
    assert_eq!(envelope.process(), 1.0);
    assert_eq!(envelope.process(), 0.0);
    envelope.note_off();
    envelope.process();
    assert!(!envelope.is_active());
    envelope.set_times(times(1e9, 0.0, 7.0, 0.0), f32::NAN);
    envelope.note_on();
    assert_eq!(envelope.process(), 1.0);
    assert_eq!(envelope.process(), 1.0);
    envelope.reset();
    assert_eq!((envelope.stage(), envelope.level()), (Stage::Idle, 0.0));
}

#[test]
fn decaying_to_a_zero_sustain_ends_the_note_like_a_one_shot() {
    let mut envelope = envelope(EnvelopeCurve::Exponential, times(1.0, 5.0, 0.0, 50.0));
    envelope.note_on();
    let frames = samples_while(&mut envelope, Envelope::is_active);
    assert_near(frames, 48 + 240);
    assert_eq!(envelope.level(), 0.0);
}

fn normalised(constant: f32, settings: AdsrTimes) -> Envelope {
    let mut envelope = envelope(EnvelopeCurve::Normalised, settings);
    envelope.set_curve_constant(constant);
    envelope
}

fn curve(constant: f64, from: f64, to: f64, u: f64) -> f64 {
    to + (from - to) * ((-constant * u).exp() - (-constant).exp()) / (1.0 - (-constant).exp())
}

#[test]
fn normalised_stages_take_exactly_their_time_whatever_the_levels() {
    for rate_hz in [44_100.0, 48_000.0, 96_000.0] {
        let samples = |ms: f32| (ms * rate_hz / 1000.0).round() as usize;
        let mut envelope = Envelope::new(EnvelopeCurve::Normalised, Retrigger::FromCurrent);
        envelope.set_times(times(10.0, 20.0, 0.5, 30.0), rate_hz);
        envelope.note_on();
        let attack = samples_while(&mut envelope, |e| e.stage() == Stage::Attack);
        assert_eq!(attack, samples(10.0));
        let decay = samples_while(&mut envelope, |e| e.level() > 0.5);
        assert_eq!(decay, samples(20.0));
        envelope.note_off();
        (0..100).for_each(|_| _ = envelope.process());
        envelope.note_on();
        let partial = samples_while(&mut envelope, |e| e.stage() == Stage::Attack);
        assert_eq!(partial, samples(10.0));
        (0..samples(5.0)).for_each(|_| _ = envelope.process());
        envelope.note_off();
        let release = samples_while(&mut envelope, Envelope::is_active);
        assert_eq!(release, samples(30.0));
        assert_eq!(envelope.level(), 0.0);
    }
}

#[test]
fn normalised_stages_follow_the_closed_form_curve() {
    for constant in [0.5, 2.0, 5.0] {
        let mut envelope = normalised(constant, times(10.0, 10.0, 0.25, 10.0));
        let k = f64::from(constant);
        envelope.note_on();
        let attack: Vec<f32> = (0..480).map(|_| envelope.process()).collect();
        let decay: Vec<f32> = (0..480).map(|_| envelope.process()).collect();
        envelope.note_off();
        let release: Vec<f32> = (0..480).map(|_| envelope.process()).collect();
        for (n, ((a, d), r)) in attack.iter().zip(&decay).zip(&release).enumerate() {
            let u = (n + 1) as f64 / 480.0;
            for (actual, from, to) in [(a, 0.0, 1.0), (d, 1.0, 0.25), (r, 0.25, 0.0)] {
                let expected = curve(k, from, to, u);
                assert!(
                    (f64::from(*actual) - expected).abs() < 1e-6,
                    "k {k} n {n}: {actual} vs {expected}"
                );
            }
        }
        assert_eq!(envelope.stage(), Stage::Idle);
    }
}

#[test]
fn the_curve_constant_bends_the_stage_and_clamps_to_its_range() {
    let midpoint = |constant: f32| {
        let mut envelope = normalised(constant, times(10.0, 10.0, 1.0, 10.0));
        envelope.note_on();
        (0..240).map(|_| envelope.process()).last().unwrap()
    };
    assert!((midpoint(MIN_CURVE_CONSTANT) - 0.5).abs() < 1e-3);
    let default = (1.0 - (-1.0f64).exp()) / (1.0 - (-2.0f64).exp());
    assert!((f64::from(midpoint(DEFAULT_CURVE_CONSTANT)) - default).abs() < 1e-6);
    assert_eq!(midpoint(f32::NAN), midpoint(DEFAULT_CURVE_CONSTANT));
    assert_eq!(midpoint(-4.0), midpoint(MIN_CURVE_CONSTANT));
    assert_eq!(midpoint(1e6), midpoint(MAX_CURVE_CONSTANT));
    assert!(midpoint(MAX_CURVE_CONSTANT) > 0.999_999);
}

#[test]
fn squared_output_follows_the_level_squared_for_every_curve() {
    for curve in [
        EnvelopeCurve::Linear,
        EnvelopeCurve::Exponential,
        EnvelopeCurve::Normalised,
    ] {
        let mut envelope = envelope(curve, times(5.0, 5.0, 0.5, 5.0));
        envelope.set_squared(true);
        envelope.note_on();
        for _ in 0..2_000 {
            let output = envelope.process();
            assert!((output - envelope.level() * envelope.level()).abs() < 1e-7);
        }
        assert_eq!((envelope.level(), envelope.process()), (0.5, 0.25));
        envelope.set_squared(false);
        assert_eq!(envelope.process(), 0.5);
    }
}

#[test]
fn normalised_changes_keep_the_level_and_the_stage_schedule() {
    let mut envelope = normalised(2.0, times(1.0, 10.0, 0.3, 10.0));
    envelope.note_on();
    (0..2_000).for_each(|_| _ = envelope.process());
    for _ in 0..100 {
        envelope.set_times(times(1.0, 10.0, 0.3, 10.0), RATE_HZ);
        envelope.process();
    }
    assert_eq!(envelope.level(), 0.3);
    envelope.set_times(times(1.0, 10.0, 0.8, 10.0), RATE_HZ);
    let glide: Vec<f32> = (0..480).map(|_| envelope.process()).collect();
    assert!(glide.windows(2).all(|pair| pair[1] > pair[0]));
    assert!(glide[478] < 0.8);
    assert_eq!(glide[479], 0.8);
    envelope.note_off();
    (0..240).for_each(|_| {
        envelope.set_times(times(1.0, 10.0, 0.8, 10.0), RATE_HZ);
        envelope.process();
    });
    let halfway = envelope.level();
    assert!((f64::from(halfway) - curve(2.0, 0.8, 0.0, 0.5)).abs() < 1e-6);
    envelope.set_times(times(1.0, 10.0, 0.8, 20.0), RATE_HZ);
    let next = envelope.process();
    assert!((next - halfway).abs() < 2e-3 && next < halfway);
    let rest = samples_while(&mut envelope, Envelope::is_active);
    assert_eq!(rest + 1, 480);
}

#[test]
fn normalised_release_lands_on_schedule_while_its_time_is_modulated() {
    let mut envelope = normalised(2.0, times(1.0, 1.0, 1.0, 10.0));
    envelope.note_on();
    (0..100).for_each(|_| _ = envelope.process());
    envelope.note_off();
    let mut output = vec![envelope.level()];
    for frame in 0..10_000 {
        let release_ms = 10.0 + 0.5 * (frame % 2) as f32;
        envelope.set_times(times(1.0, 1.0, 1.0, release_ms), RATE_HZ);
        output.push(envelope.process());
        if !envelope.is_active() {
            break;
        }
    }
    assert!((481..=505).contains(&output.len()), "{}", output.len());
    assert_eq!(output.last(), Some(&0.0));
    assert!(
        output
            .windows(2)
            .all(|p| p[1] <= p[0] && p[0] - p[1] < 0.01)
    );
}

#[test]
fn switching_curves_continues_from_the_present_level() {
    let mut envelope = normalised(2.0, times(1.0, 10.0, 0.3, 10.0));
    envelope.note_on();
    (0..148).for_each(|_| _ = envelope.process());
    envelope.set_curve(EnvelopeCurve::Exponential);
    (0..200).for_each(|_| _ = envelope.process());
    let before = envelope.level();
    envelope.set_curve(EnvelopeCurve::Normalised);
    let after = envelope.process();
    assert!(after < before && before - after < 0.01, "{before} {after}");
    assert_eq!(samples_while(&mut envelope, |e| e.level() > 0.3), 479);
}

#[test]
fn normalised_retriggers_restart_and_constant_changes_keep_the_schedule() {
    let mut envelope = Envelope::new(EnvelopeCurve::Normalised, Retrigger::FromZero);
    envelope.set_times(times(10.0, 10.0, 0.5, 10.0), RATE_HZ);
    envelope.note_on();
    (0..300).for_each(|_| _ = envelope.process());
    envelope.note_on();
    let first = f64::from(envelope.process());
    assert!((first - curve(2.0, 0.0, 1.0, 1.0 / 480.0)).abs() < 1e-6);
    assert_eq!(
        samples_while(&mut envelope, |e| e.stage() == Stage::Attack),
        479
    );
    (0..200).for_each(|_| _ = envelope.process());
    let from = f64::from(envelope.level());
    envelope.set_curve_constant(6.0);
    let step = f64::from(envelope.process());
    assert!(step < from && from - step < 5e-3, "{from} {step}");
    assert_eq!(samples_while(&mut envelope, |e| e.level() > 0.5), 279);
}
