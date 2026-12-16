use super::*;

const RATE_HZ: f32 = 48_000.0;

fn lfo(shape: LfoShape, rate: Rate) -> Lfo {
    let mut lfo = Lfo::new(shape, 3);
    lfo.set_rate(rate, 120.0, RATE_HZ);
    lfo
}

fn take(lfo: &mut Lfo, frames: usize) -> Vec<f32> {
    (0..frames).map(|_| lfo.process()).collect()
}

fn assert_close(actual: &[f32], expected: &[f32]) {
    for (a, e) in actual.iter().zip(expected) {
        assert!((a - e).abs() < 1e-6, "{actual:?} vs {expected:?}");
    }
}

#[test]
fn shapes_take_their_defined_values_at_each_quarter_cycle() {
    for (shape, expected) in [
        (LfoShape::Sine, [0.0, 1.0, 0.0, -1.0]),
        (LfoShape::Triangle, [0.0, 1.0, 0.0, -1.0]),
        (LfoShape::RampUp, [-1.0, -0.5, 0.0, 0.5]),
        (LfoShape::RampDown, [1.0, 0.5, 0.0, -0.5]),
        (LfoShape::Square, [1.0, 1.0, -1.0, -1.0]),
    ] {
        let mut lfo = lfo(shape, Rate::Hz(RATE_HZ / 4.0));
        assert_close(&take(&mut lfo, 8), &[expected, expected].concat());
    }
}

#[test]
fn free_and_tempo_synced_rates_keep_their_period_without_drift() {
    for (rate, period) in [
        (Rate::Hz(1.0), 48_000),
        (Rate::Beats(1.0), 24_000),
        (Rate::Beats(0.25), 6_000),
        (Rate::Beats(1.5), 36_000),
    ] {
        let mut lfo = lfo(LfoShape::Sine, rate);
        let output = take(&mut lfo, 100 * period + period / 4 + 1);
        assert!(output[100 * period].abs() < 1e-6, "{rate:?}");
        assert!(
            (output[100 * period + period / 4] - 1.0).abs() < 1e-6,
            "{rate:?}"
        );
    }
}

#[test]
fn align_locks_synced_phase_to_the_host_position_and_ignores_free_rates() {
    let mut synced = lfo(LfoShape::RampUp, Rate::Beats(2.0));
    synced.align(3.0);
    assert_close(&take(&mut synced, 1), &[0.0]);
    synced.align(-0.5);
    assert_close(&take(&mut synced, 1), &[0.5]);
    synced.set_phase_offset(-0.25);
    synced.align(1.0);
    assert_close(&take(&mut synced, 1), &[-0.5]);
    let mut free = lfo(LfoShape::RampUp, Rate::Hz(1.0));
    free.align(1.0);
    assert_close(&take(&mut free, 1), &[-1.0]);
}

#[test]
fn phase_offset_and_retrigger_set_the_starting_point() {
    let mut lfo = lfo(LfoShape::Sine, Rate::Hz(RATE_HZ / 4.0));
    lfo.set_phase_offset(1.25);
    assert_close(&take(&mut lfo, 2), &[1.0, 0.0]);
    lfo.retrigger();
    lfo.set_phase_offset(f64::NAN);
    assert_close(&take(&mut lfo, 2), &[0.0, 1.0]);
}

#[test]
fn sample_and_hold_holds_per_cycle_and_replays_for_the_same_position() {
    let mut lfo = lfo(LfoShape::SampleAndHold, Rate::Beats(0.25));
    lfo.align(8.0);
    let first = take(&mut lfo, 6_000 * 400);
    let cycles: Vec<f32> = first.chunks(6_000).map(|cycle| cycle[1]).collect();
    assert!(
        first
            .chunks(6_000)
            .all(|c| c[1..5_999].iter().all(|x| x == &c[1]))
    );
    assert!(cycles.windows(2).all(|pair| pair[0] != pair[1]));
    assert!(cycles.iter().all(|x| (-1.0..1.0).contains(x)));
    let mean = cycles.iter().sum::<f32>() / cycles.len() as f32;
    assert!(mean.abs() < 0.1, "{mean}");
    lfo.align(8.0);
    assert_eq!(take(&mut lfo, 12_000), first[..12_000]);
    let mut other = Lfo::new(LfoShape::SampleAndHold, 4);
    other.set_rate(Rate::Beats(0.25), 120.0, RATE_HZ);
    other.align(8.0);
    assert_ne!(other.process(), first[0]);
}

#[test]
fn invalid_rates_hold_still_and_fast_rates_clamp_at_nyquist() {
    for rate in [
        Rate::Hz(f32::NAN),
        Rate::Hz(-3.0),
        Rate::Beats(0.0),
        Rate::Beats(-1.0),
    ] {
        let mut lfo = lfo(LfoShape::RampUp, rate);
        assert_close(&take(&mut lfo, 3), &[-1.0, -1.0, -1.0]);
        lfo.align(1.5);
        assert!(lfo.process().is_finite());
    }
    let mut fast = lfo(LfoShape::Square, Rate::Hz(1e9));
    assert_close(&take(&mut fast, 4), &[1.0, -1.0, 1.0, -1.0]);
}

#[test]
fn retriggered_sample_and_hold_draws_a_new_value_per_note_and_seed() {
    let mut lfo = lfo(LfoShape::SampleAndHold, Rate::Hz(1.0));
    let notes: Vec<f32> = (0..4)
        .map(|_| {
            lfo.retrigger();
            lfo.process()
        })
        .collect();
    assert!(notes.windows(2).all(|pair| pair[0] != pair[1]), "{notes:?}");
    lfo.set_seed(99);
    lfo.retrigger();
    assert!(!notes.contains(&lfo.process()));
}

#[test]
fn extended_shapes_take_their_defined_values_at_each_eighth_cycle() {
    for (shape, expected) in [
        (
            LfoShape::Ramp,
            [0.0, 0.25, 0.5, 0.75, -1.0, -0.75, -0.5, -0.25],
        ),
        (
            LfoShape::QuarterPulse,
            [1.0, 1.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0],
        ),
        (
            LfoShape::EighthPulse,
            [1.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0],
        ),
        (
            LfoShape::TriSaw,
            [1.0, 0.75, 0.5, 0.25, -1.0, -0.75, -0.5, -0.25],
        ),
    ] {
        let mut lfo = lfo(shape, Rate::Hz(RATE_HZ / 8.0));
        assert_close(&take(&mut lfo, 16), &[expected, expected].concat());
    }
}

#[test]
fn pulses_keep_their_dc_bias_and_the_tri_saw_is_half_wave_symmetric() {
    let period = 4_096;
    for (shape, mean) in [
        (LfoShape::QuarterPulse, -0.5),
        (LfoShape::EighthPulse, -0.75),
        (LfoShape::TriSaw, 0.0),
        (LfoShape::Ramp, 0.0),
    ] {
        let mut lfo = lfo(shape, Rate::Hz(RATE_HZ / period as f32));
        let cycle = take(&mut lfo, period);
        let actual = cycle.iter().map(|&x| f64::from(x)).sum::<f64>() / period as f64;
        assert!((actual - mean).abs() < 1e-3, "{shape:?}: {actual}");
    }
    let mut tri_saw = lfo(LfoShape::TriSaw, Rate::Hz(RATE_HZ / period as f32));
    let cycle = take(&mut tri_saw, period);
    let (first, second) = cycle.split_at(period / 2);
    assert!(first.iter().zip(second).all(|(a, b)| (a + b).abs() < 1e-6));
}

#[test]
fn retrigger_starts_each_shape_at_its_note_on_point() {
    for (shape, start, rising) in [
        (LfoShape::Sine, 0.0, true),
        (LfoShape::Triangle, 0.0, true),
        (LfoShape::RampUp, -1.0, true),
        (LfoShape::RampDown, 1.0, false),
        (LfoShape::Ramp, 0.0, true),
        (LfoShape::Square, 1.0, false),
        (LfoShape::QuarterPulse, 1.0, false),
        (LfoShape::EighthPulse, 1.0, false),
        (LfoShape::TriSaw, 1.0, false),
    ] {
        let mut lfo = lfo(shape, Rate::Hz(3.0));
        take(&mut lfo, 7_777);
        lfo.retrigger();
        let start_values = take(&mut lfo, 2);
        assert!((start_values[0] - start).abs() < 1e-6, "{shape:?}");
        let moved = start_values[1] - start_values[0];
        if rising {
            assert!(moved > 0.0, "{shape:?}");
        } else {
            assert!(moved <= 0.0, "{shape:?}");
        }
    }
}

#[test]
fn random_glides_between_new_points_twice_per_cycle() {
    let period = 4_800;
    let mut random = lfo(LfoShape::Random, Rate::Hz(RATE_HZ / period as f32));
    let output = take(&mut random, period * 200);
    let largest = output
        .windows(2)
        .map(|p| (p[1] - p[0]).abs())
        .fold(0.0, f32::max);
    assert!(largest <= 4.0 / period as f32 * 1.0001, "{largest}");
    let points: Vec<f32> = output.iter().step_by(period / 2).copied().collect();
    assert!(points.windows(2).all(|pair| pair[0] != pair[1]));
    for (index, window) in output.chunks(period / 2).enumerate().take(50) {
        let (from, to) = (points[index], points[index + 1]);
        let middle = window[period / 4];
        assert!((middle - (from + to) / 2.0).abs() < 1e-6, "{index}");
    }
    assert!(points.iter().all(|x| (-1.0..1.0).contains(x)));
    let mean = points.iter().sum::<f32>() / points.len() as f32;
    assert!(mean.abs() < 0.1, "{mean}");
    let mut synced = lfo(LfoShape::Random, Rate::Beats(0.5));
    synced.align(4.25);
    let first = take(&mut synced, 9_000);
    synced.align(4.25);
    assert_eq!(take(&mut synced, 9_000), first);
}

#[test]
fn chaos_follows_the_lorenz_system_from_its_load_state_at_one_unit_per_cycle() {
    let mut slow = lfo(LfoShape::Chaos, Rate::Hz(1.0));
    let mut fast = lfo(LfoShape::Chaos, Rate::Hz(2.0));
    assert!((slow.process() - 0.05114).abs() < 1e-7);
    let slow = take(&mut slow, 15_600);
    let fast = take(&mut fast, 7_801);
    let x = f64::from(slow[15_599]) / LORENZ_SCALE;
    assert!((x - 18.849).abs() < 0.01, "{x}");
    let mut stepped = lfo(LfoShape::Chaos, Rate::Hz(480.0));
    let stepped = take(&mut stepped, 33);
    let x = f64::from(stepped[32]) / LORENZ_SCALE;
    assert!((x - 18.508_113).abs() < 0.01, "{x}");
    assert!((slow[15_599] - fast[7_800]).abs() < 1e-4);
}

#[test]
fn chaos_wanders_smoothly_and_ignores_retriggers_and_seeds() {
    let mut chaos = lfo(LfoShape::Chaos, Rate::Hz(2.0));
    let output = take(&mut chaos, 48_000 * 20);
    assert!(output.iter().all(|x| x.abs() <= 1.0));
    let largest = output
        .windows(2)
        .map(|p| (p[1] - p[0]).abs())
        .fold(0.0, f32::max);
    assert!(largest < 1e-3, "{largest}");
    let (low, high) = output
        .iter()
        .fold((0.0f32, 0.0f32), |(lo, hi), &x| (lo.min(x), hi.max(x)));
    assert!(low < -0.6 && high > 0.6, "{low} {high}");
    let crossings = output
        .windows(2)
        .filter(|p| p[0].signum() != p[1].signum())
        .count();
    assert!((5..200).contains(&crossings), "{crossings}");
    let mut retriggered = Lfo::new(LfoShape::Chaos, 4);
    retriggered.set_rate(Rate::Hz(2.0), 120.0, RATE_HZ);
    let mut joined = take(&mut retriggered, 24_000);
    retriggered.retrigger();
    retriggered.set_seed(9);
    joined.extend(take(&mut retriggered, 24_000));
    assert_eq!(joined, output[..48_000]);
}

#[test]
fn chaos_holds_its_state_while_another_shape_runs() {
    let mut lfo = lfo(LfoShape::Sine, Rate::Hz(5.0));
    take(&mut lfo, 10_000);
    lfo.set_shape(LfoShape::Chaos);
    let resumed = take(&mut lfo, 1_000);
    let mut fresh = Lfo::new(LfoShape::Chaos, 3);
    fresh.set_rate(Rate::Hz(5.0), 120.0, RATE_HZ);
    assert_eq!(resumed, take(&mut fresh, 1_000));
}

#[test]
fn chaos_holds_at_rate_zero_and_caps_its_step_at_fast_rates() {
    let mut still = lfo(LfoShape::Chaos, Rate::Hz(0.0));
    let held = take(&mut still, 100);
    assert!(held.iter().all(|x| x == &held[0]));
    let mut capped = lfo(LfoShape::Chaos, Rate::Hz(1e9));
    let mut reference = lfo(
        LfoShape::Chaos,
        Rate::Hz((MAX_CHAOS_STEP / CHAOS_TIME_PER_CYCLE) as f32 * RATE_HZ),
    );
    let fast = take(&mut capped, 2_000);
    assert!(fast.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
    assert_close(&fast[..200], &take(&mut reference, 200));
}
