use super::*;
use std::f64::consts::{PI, TAU};

const RATE_HZ: f32 = 48_000.0;
const WINDOW: usize = 4800;
const WARMUP: usize = 2400;

fn note(key: u8) -> Note {
    Note { channel: 0, key }
}

fn saw_table() -> Wavetable {
    let saw: Vec<Harmonic> = (1..=HARMONICS)
        .map(|k| Harmonic::sine((2.0 / (PI * k as f64)) as f32))
        .collect();
    table_from_harmonics(&[saw]).unwrap()
}

fn render(synth: &mut Synth<2>, tables: [&Wavetable; 2], frames: usize) -> Vec<f32> {
    (0..frames).map(|_| synth.process(tables)).collect()
}

fn played(patch: &Patch, table: &Wavetable, key: u8, bend: f32, frames: usize) -> Vec<f32> {
    let mut synth = Synth::<2>::new(RATE_HZ).unwrap();
    synth.set_patch(patch);
    synth.set_bend(bend);
    synth.note_on(note(key), 1.0);
    render(&mut synth, [table; 2], frames)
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

fn key_hz(key: u8) -> f64 {
    440.0 * 2.0_f64.powf((f64::from(key) - 69.0) / 12.0)
}

#[test]
fn a_note_sweep_keeps_aliases_below_the_ceiling() {
    let table = saw_table();
    let mut worst = (f64::MIN, 0);
    for key in (24..=108).step_by(6) {
        let target_hz = (key_hz(key) / 10.0).round() * 10.0;
        let bend = (12.0 * (target_hz / key_hz(key)).log2()) as f32;
        let output = played(&Patch::default(), &table, key, bend, WARMUP + WINDOW);
        let measured = unwanted_db(&output[WARMUP..], target_hz);
        if measured > worst.0 {
            worst = (measured, key);
        }
    }
    assert!(worst.0 < -80.0, "key {}: {} dB", worst.1, worst.0);
}

#[test]
fn morph_position_matches_the_blend_of_neighbouring_frames() {
    let table = FactoryTable::BasicShapes.build().unwrap();
    let at = |position: f32| {
        let mut patch = Patch::default();
        patch.oscillators[0].position = position;
        patch.filter.cutoff_hz = 3000.0;
        patch.filter.resonance = 0.4;
        played(&patch, &table, 57, 0.0, 2000)
    };
    let (low, high, between) = (at(0.0), at(1.0 / 3.0), at(0.2));
    for (n, ((&a, &b), &x)) in low.iter().zip(&high).zip(&between).enumerate() {
        let expected = 0.4 * a + 0.6 * b;
        assert!((x - expected).abs() < 2e-6, "sample {n}: {x} vs {expected}");
    }
}

#[test]
fn a_routed_position_equals_the_same_static_position() {
    let table = FactoryTable::BasicShapes.build().unwrap();
    let mut routed = Patch::default();
    routed.routes[3] = Some(ModRoute {
        source: Source::ModWheel,
        destination: Destination::Position1,
        amount: 0.45,
    });
    let mut synth = Synth::<2>::new(RATE_HZ).unwrap();
    synth.set_patch(&routed);
    synth.set_mod_wheel(1.0);
    synth.note_on(note(60), 1.0);
    let modulated = render(&mut synth, [&table; 2], 1000);
    let mut fixed = Patch::default();
    fixed.oscillators[0].position = 0.45;
    assert_eq!(modulated, played(&fixed, &table, 60, 0.0, 1000));
}

#[test]
fn pitch_routes_and_bend_move_the_fundamental() {
    let table = saw_table();
    let mut patch = Patch::default();
    patch.routes[0] = Some(ModRoute {
        source: Source::Velocity,
        destination: Destination::Pitch,
        amount: 0.5,
    });
    let mut synth = Synth::<2>::new(RATE_HZ).unwrap();
    synth.set_patch(&patch);
    synth.note_on(note(45), 1.0);
    let output = render(&mut synth, [&table; 2], WARMUP + WINDOW);
    let up = power_at(&output[WARMUP..], 220.0);
    assert!((10.0 * up.log10() - 20.0 * (2.0 / PI).log10()).abs() < 0.1);
    let bent = played(&Patch::default(), &table, 69, -12.0, WARMUP + WINDOW);
    assert!(power_at(&bent[WARMUP..], 220.0) > 0.3);
}

#[test]
fn the_second_oscillator_transposes_and_mixes_in() {
    let table = saw_table();
    let mut patch = Patch::default();
    patch.oscillators[0].level = 0.0;
    patch.oscillators[1] = OscillatorSettings {
        level: 0.5,
        position: 0.0,
        transpose_semitones: 7.0,
        detune_cents: 1.955,
    };
    let output = played(&patch, &table, 57, 0.0, WARMUP + WINDOW);
    let fifth = power_at(&output[WARMUP..], 330.0).sqrt();
    assert!((fifth / (1.0 / PI) - 1.0).abs() < 1e-3, "{fifth}");
}

#[test]
fn cutoff_follows_key_tracking_and_the_envelope_route() {
    let table = saw_table();
    let level_at = |key_tracking: f32, routed: bool, key: u8| {
        let mut patch = Patch::default();
        patch.filter.cutoff_hz = 1000.0;
        patch.filter.key_tracking = key_tracking;
        if routed {
            patch.routes[7] = Some(ModRoute {
                source: Source::Envelope,
                destination: Destination::Cutoff,
                amount: 0.125,
            });
        }
        let output = played(&patch, &table, key, 0.0, WARMUP + WINDOW);
        let fundamental = key_hz(key).round();
        10.0 * power_at(&output[WARMUP..], 10.0 * fundamental).log10()
    };
    let (open, tracked, routed) = (
        level_at(0.0, false, 72),
        level_at(1.0, false, 72),
        level_at(0.0, true, 72),
    );
    assert!(tracked - open > 6.0, "{open} {tracked}");
    assert!((routed - tracked).abs() < 0.05, "{routed} {tracked}");
}

#[test]
fn release_sustain_and_choke_end_voices() {
    let table = saw_table();
    let mut patch = Patch::default();
    patch.amp.release_ms = 5.0;
    let mut synth = Synth::<2>::new(RATE_HZ).unwrap();
    synth.set_patch(&patch);
    synth.set_sustain(true);
    synth.note_on(note(60), 0.8);
    synth.note_off(note(60));
    render(&mut synth, [&table; 2], 1000);
    assert!(synth.is_active());
    synth.set_sustain(false);
    render(&mut synth, [&table; 2], 1000);
    assert!(!synth.is_active());
    synth.note_on(note(62), 0.8);
    synth.choke(note(62));
    assert!(!synth.is_active());
    synth.note_on(note(64), f32::NAN);
    assert!(!synth.is_active());
    assert!(Synth::<2>::new(1000.0).is_none());
}

#[test]
fn velocity_sensitivity_scales_the_voice() {
    let table = saw_table();
    let patch = Patch {
        velocity_sensitivity: 1.0,
        ..Patch::default()
    };
    let mut synth = Synth::<2>::new(RATE_HZ).unwrap();
    synth.set_patch(&patch);
    synth.note_on(note(60), 0.25);
    let soft = render(&mut synth, [&table; 2], 500);
    let loud = played(&Patch::default(), &table, 60, 0.0, 500);
    for (&s, &l) in soft.iter().zip(&loud) {
        assert!((s - 0.25 * l).abs() < 1e-6);
    }
}

#[test]
fn harmonics_draw_at_their_levels_and_phases() {
    let harmonics = [
        Harmonic::sine(1.0),
        Harmonic {
            amplitude: 0.5,
            phase_cycles: 0.25,
        },
        Harmonic::sine(0.0),
        Harmonic::sine(-0.25),
    ];
    let cycle = cycle_from_harmonics(&harmonics).unwrap();
    for (n, &x) in cycle.iter().enumerate() {
        let phase = n as f64 / FRAME_SIZE as f64;
        let expected = (TAU * phase).sin() + 0.5 * (2.0 * TAU * phase).cos()
            - 0.25 * (4.0 * TAU * phase).sin();
        assert!((f64::from(x) - expected).abs() < 1e-6, "sample {n}");
    }
    assert!(cycle_from_harmonics(&[Harmonic::sine(f32::NAN)]).is_none());
    assert!(cycle_from_harmonics(&vec![Harmonic::sine(1.0); HARMONICS + 1]).is_none());
    assert_eq!(cycle_from_harmonics(&[]).unwrap(), vec![0.0; FRAME_SIZE]);
    assert!(table_from_harmonics(&vec![vec![]; MAX_FRAMES + 1]).is_none());
}

#[test]
fn drawn_harmonics_play_at_their_levels() {
    let table = table_from_harmonics(&[vec![
        Harmonic::sine(1.0),
        Harmonic::sine(0.5),
        Harmonic::sine(0.0),
        Harmonic::sine(0.25),
    ]])
    .unwrap();
    let output = played(&Patch::default(), &table, 45, 0.0, WARMUP + WINDOW);
    for (k, amplitude) in [(1.0, 1.0), (2.0, 0.5), (4.0, 0.25)] {
        let measured = power_at(&output[WARMUP..], 110.0 * k).sqrt();
        let error_db = 20.0 * (measured / amplitude).log10();
        assert!(error_db.abs() < 0.01, "harmonic {k}: {error_db} dB");
    }
    assert!(power_at(&output[WARMUP..], 330.0) < 1e-10);
}

#[test]
fn breakpoints_draw_straight_segments_that_wrap() {
    let triangle = cycle_from_points(&[(0.0, -1.0), (0.5, 1.0)]).unwrap();
    for (n, &x) in triangle.iter().enumerate() {
        let phase = n as f64 / FRAME_SIZE as f64;
        let expected = if phase < 0.5 {
            4.0 * phase - 1.0
        } else {
            3.0 - 4.0 * phase
        };
        assert!((f64::from(x) - expected).abs() < 1e-6, "sample {n}");
    }
    let shifted = cycle_from_points(&[(0.25, 1.0), (0.75, -1.0)]).unwrap();
    assert!(shifted[0].abs() < 1e-6);
    assert!((shifted[FRAME_SIZE / 4] - 1.0).abs() < 1e-6);
    assert!((shifted[FRAME_SIZE / 8] - 0.5).abs() < 1e-6);
    assert_eq!(
        cycle_from_points(&[(0.3, 0.7)]).unwrap(),
        vec![0.7; FRAME_SIZE]
    );
    for invalid in [
        vec![],
        vec![(0.5, 0.0), (0.25, 0.0)],
        vec![(0.5, 0.0), (0.5, 1.0)],
        vec![(1.0, 0.0)],
        vec![(-0.1, 0.0)],
        vec![(0.0, f32::INFINITY)],
    ] {
        assert!(cycle_from_points(&invalid).is_none(), "{invalid:?}");
    }
    let table = table_from_points(&[vec![(0.0, -1.0), (0.5, 1.0)], vec![(0.0, 1.0)]]).unwrap();
    assert_eq!((table.size(), table.frames()), (FRAME_SIZE, 2));
}

#[test]
fn factory_tables_are_normalised_and_shaped() {
    let frames: Vec<usize> = FACTORY_TABLES.iter().map(|t| t.cycles().len()).collect();
    assert_eq!(frames, [4, 16, 5, 8]);
    for table in FACTORY_TABLES {
        assert!(!table.name().is_empty());
        for cycle in table.cycles() {
            let peak = cycle.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
            assert!((peak - 1.0).abs() < 1e-6, "{}", table.name());
        }
        assert!(table.build().is_some());
    }
    let shapes = FactoryTable::BasicShapes.cycles();
    let spectrum = |cycle: &[f32], k: usize| {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &x) in cycle.iter().enumerate() {
            let angle = TAU * (k * n) as f64 / FRAME_SIZE as f64;
            re += f64::from(x) * angle.cos();
            im -= f64::from(x) * angle.sin();
        }
        re.hypot(im) * 2.0 / FRAME_SIZE as f64
    };
    assert!(spectrum(&shapes[0], 2) < 1e-6);
    assert!(spectrum(&shapes[3], 2) < 1e-6 && spectrum(&shapes[3], 3) > 0.2);
    let pulses = FactoryTable::PulseWidth.cycles();
    assert!(spectrum(&pulses[0], 2) < 1e-6 && spectrum(&pulses[15], 2) > 0.05);
    let duty =
        |cycle: &[f32]| cycle.iter().filter(|&&x| x > 0.0).count() as f64 / FRAME_SIZE as f64;
    assert!((duty(&pulses[0]) - 0.5).abs() < 0.01 && (duty(&pulses[15]) - 0.05).abs() < 0.01);
}
