use super::*;
use crate::voice::{MOD_WHEEL_CONTROL, Note};
use std::f64::consts::TAU;
use std::sync::LazyLock;

static TABLE: LazyLock<Arc<MinBlep>> = LazyLock::new(|| Arc::new(MinBlep::new()));

const RATE_HZ: f32 = 48_000.0;
const SETTLE: usize = 256;

fn ms(time_ms: f64) -> usize {
    (time_ms * f64::from(RATE_HZ) / 1000.0).round() as usize
}

fn sine(volume: f32) -> OscillatorPatch {
    OscillatorPatch {
        waveform: Waveform::Sine,
        volume,
        ..OscillatorPatch::SILENT
    }
}

fn open() -> Patch {
    let mut patch = Patch::DEFAULT;
    patch.drift = 0.0;
    for part in &mut patch.parts {
        part.filter.tap = None;
    }
    patch.parts[0].oscillators[0] = sine(1.0);
    patch
}

fn build(patch: &Patch) -> Synth {
    let mut synth = Synth::new(RATE_HZ, &TABLE).unwrap();
    synth.set_patch(patch);
    synth
}

fn on(synth: &mut Synth, key: u8) {
    synth.handle(Event::NoteOn {
        note: Note { channel: 0, key },
        velocity: 0.8,
    });
}

fn off(synth: &mut Synth, key: u8) {
    synth.handle(Event::NoteOff {
        note: Note { channel: 0, key },
    });
}

fn render(synth: &mut Synth, frames: usize) -> Vec<[f32; 2]> {
    (0..frames).map(|_| synth.process()).collect()
}

fn bin(samples: &[[f32; 2]], channel: usize, frequency_hz: f64, hann: bool) -> f64 {
    let size = samples.len() as f64;
    let (mut re, mut im, mut total) = (0.0, 0.0, 0.0);
    for (n, frame) in samples.iter().enumerate() {
        let weight = if hann {
            0.5 - 0.5 * (TAU * n as f64 / size).cos()
        } else {
            1.0
        };
        let angle = TAU * frequency_hz * n as f64 / f64::from(RATE_HZ);
        re += weight * f64::from(frame[channel]) * angle.cos();
        im += weight * f64::from(frame[channel]) * angle.sin();
        total += weight;
    }
    2.0 * re.hypot(im) / total
}

fn level(samples: &[[f32; 2]], channel: usize, frequency_hz: f64) -> f64 {
    bin(samples, channel, frequency_hz, true)
}

fn peak(samples: &[[f32; 2]], channel: usize) -> f64 {
    samples
        .iter()
        .map(|frame| f64::from(frame[channel].abs()))
        .fold(0.0, f64::max)
}

fn held_level(patch: &Patch) -> [f64; 2] {
    let mut synth = build(patch);
    on(&mut synth, 69);
    render(&mut synth, SETTLE);
    let samples = render(&mut synth, 4800);
    [level(&samples, 0, 440.0), level(&samples, 1, 440.0)]
}

fn assert_ratio(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual / expected - 1.0).abs() <= tolerance,
        "{actual} vs {expected}"
    );
}

#[test]
fn a_centred_sine_peaks_at_the_oscillator_level_times_volume_and_mix() {
    let mut patch = open();
    patch.parts[0].oscillators[0].volume = 0.5;
    patch.parts[0].mix = 0.5;
    let mut synth = build(&patch);
    on(&mut synth, 69);
    render(&mut synth, SETTLE);
    let samples = render(&mut synth, 4800);
    for channel in 0..2 {
        assert_ratio(peak(&samples, channel), 0.468_75 * 0.25, 1e-3);
    }
    for knob in [0.1, 0.25, 0.75, 1.0] {
        let mut scaled = patch;
        scaled.parts[0].oscillators[0].volume = knob;
        assert_ratio(
            held_level(&scaled)[0],
            0.468_75 * 0.5 * f64::from(knob),
            1e-3,
        );
        scaled = patch;
        scaled.parts[0].mix = knob;
        assert_ratio(
            held_level(&scaled)[1],
            0.468_75 * 0.5 * f64::from(knob),
            1e-3,
        );
    }
}

#[test]
fn pan_is_constant_sum_and_parts_and_identical_oscillators_add() {
    let centre = 0.468_75;
    for (pan, gains) in [
        (0.0, [2.0, 0.0]),
        (0.25, [1.5, 0.5]),
        (0.75, [0.5, 1.5]),
        (1.0, [0.0, 2.0]),
    ] {
        let mut patch = open();
        patch.parts[0].oscillators[0].pan = pan;
        let [left, right] = held_level(&patch);
        assert!((left - gains[0] * centre).abs() < 1e-3 * centre, "{pan}");
        assert!((right - gains[1] * centre).abs() < 1e-3 * centre, "{pan}");
    }
    let mut part_b = open();
    part_b.parts[0].oscillators[0] = OscillatorPatch::SILENT;
    part_b.parts[1].oscillators[1] = sine(1.0);
    assert_ratio(held_level(&part_b)[0], centre, 1e-3);
    let mut doubled = open();
    doubled.parts[0].oscillators[1] = sine(1.0);
    assert_ratio(held_level(&doubled)[0], 2.0 * centre, 1e-3);
    let mut inverted = doubled;
    inverted.parts[0].oscillators[1].invert = true;
    assert!(held_level(&inverted)[0] < 1e-6);
}

#[test]
fn the_amp_envelope_sounds_at_its_level_squared_and_ends_in_exact_zeros() {
    for sustain in [0.25f32, 0.5, 0.75, 1.0] {
        let mut patch = open();
        patch.parts[0].amp.sustain = sustain;
        assert_ratio(
            held_level(&patch)[0],
            0.468_75 * f64::from(sustain * sustain),
            1e-3,
        );
    }
    let mut patch = open();
    patch.parts[0].oscillators[0].waveform = Waveform::Saw;
    patch.parts[0].amp = AdsrTimes {
        attack_ms: 0.0,
        decay_ms: 0.0,
        sustain: 1.0,
        release_ms: 100.0,
    };
    let mut synth = build(&patch);
    on(&mut synth, 60);
    render(&mut synth, 1000);
    off(&mut synth, 60);
    let tail = render(&mut synth, ms(100.0) + 1000);
    assert!(tail[..ms(90.0)].iter().any(|frame| frame[0] != 0.0));
    assert!(tail[ms(100.0) + 1..].iter().all(|frame| *frame == [0.0; 2]));
    assert_eq!(synth.active_units(), 0);
}

#[test]
fn the_attack_follows_the_squared_normalised_curve() {
    let mut patch = open();
    patch.parts[0].oscillators[0].transpose_semitones = 12.0;
    patch.parts[0].amp.attack_ms = 100.0;
    let mut synth = build(&patch);
    on(&mut synth, 69 - 12);
    let samples = render(&mut synth, ms(100.0));
    let period = (f64::from(RATE_HZ) / 440.0 * 10.0).round() as usize;
    for start in (period..ms(100.0) - period).step_by(period) {
        let measured = level(&samples[start..start + period], 0, 440.0) / 0.468_75;
        let u = (start as f64 + period as f64 / 2.0) / ms(100.0) as f64;
        let g = (1.0 - (-2.0 * u).exp()) / (1.0 - (-2.0f64).exp());
        assert!(
            (measured - g * g).abs() < 0.01,
            "{u}: {measured} vs {}",
            g * g
        );
    }
}

#[test]
fn velocity_alone_does_not_change_the_level() {
    let levels: Vec<f64> = [0.1f32, 0.5, 1.0]
        .into_iter()
        .map(|velocity| {
            let mut synth = build(&open());
            synth.handle(Event::NoteOn {
                note: Note {
                    channel: 0,
                    key: 69,
                },
                velocity,
            });
            render(&mut synth, SETTLE);
            level(&render(&mut synth, 4800), 0, 440.0)
        })
        .collect();
    assert!(levels.windows(2).all(|pair| pair[0] == pair[1]));
}

fn steal_patch(polyphony: usize, legato: bool) -> Patch {
    let mut patch = open();
    patch.tuning_hz = 1000.0;
    patch.polyphony = polyphony;
    patch.legato = legato;
    patch.parts[0].amp.attack_ms = 1000.0;
    patch
}

const LOW: u8 = 69;
const HIGH: u8 = 81;

fn window_level(samples: &[[f32; 2]], centre: usize, frequency_hz: f64) -> f64 {
    let half = ms(1.0) / 2;
    bin(
        &samples[centre - half..centre + half],
        0,
        frequency_hz,
        false,
    ) / 0.468_75
}

#[test]
fn a_mono_steal_fades_the_old_note_over_twenty_milliseconds_while_the_new_one_attacks_from_zero() {
    let mut synth = build(&steal_patch(1, false));
    on(&mut synth, LOW);
    render(&mut synth, ms(1200.0));
    on(&mut synth, HIGH);
    let samples = render(&mut synth, ms(30.0));
    let old_hz = 1000.0;
    let new_hz = 2000.0;
    assert!((window_level(&samples, ms(1.0), old_hz) - 0.95).abs() < 0.01);
    assert!((window_level(&samples, ms(10.0), old_hz) - 0.5).abs() < 0.01);
    assert!(window_level(&samples, ms(21.0), old_hz) < 1e-3);
    let new = window_level(&samples, ms(25.0), new_hz);
    let g = (1.0 - (-2.0 * 0.025f64).exp()) / (1.0 - (-2.0f64).exp());
    assert!((new / (g * g) - 1.0).abs() < 0.05, "{new} vs {}", g * g);
    assert!(
        samples[ms(20.0)..]
            .iter()
            .all(|frame| frame[0].abs() < 0.01)
    );
    assert_eq!(synth.active_units(), 1);
}

#[test]
fn polyphony_lets_an_earlier_note_play_on_and_release_on_its_own_key() {
    let mut synth = build(&steal_patch(8, false));
    on(&mut synth, LOW);
    render(&mut synth, ms(1200.0));
    let before = window_level(&render(&mut synth, ms(2.0)), ms(1.0), 1000.0);
    on(&mut synth, HIGH);
    let during = render(&mut synth, ms(30.0));
    let level_db = |value: f64| 20.0 * value.log10();
    let after = window_level(&during, ms(20.0), 1000.0);
    assert!((level_db(after) - level_db(before)).abs() < 0.1);
    assert_eq!(synth.active_units(), 2);
    off(&mut synth, LOW);
    render(&mut synth, 10);
    assert_eq!(synth.active_units(), 1);
}

#[test]
fn mono_legato_keeps_the_level_on_overlaps_and_retriggers_separated_notes() {
    let mut synth = build(&steal_patch(1, true));
    on(&mut synth, LOW);
    render(&mut synth, ms(1200.0));
    on(&mut synth, HIGH);
    let overlapped = render(&mut synth, ms(30.0));
    let level_db = |value: f64| 20.0 * value.log10();
    let moved = window_level(&overlapped, ms(20.0), 2000.0);
    assert!(level_db(moved).abs() < 0.1, "{moved}");
    assert!(window_level(&overlapped, ms(10.0), 1000.0) < 1e-3);
    assert_eq!(synth.active_units(), 1);
    off(&mut synth, HIGH);
    off(&mut synth, LOW);
    render(&mut synth, 10);
    on(&mut synth, LOW);
    let separated = render(&mut synth, ms(30.0));
    let g = (1.0 - (-2.0 * 0.012f64).exp()) / (1.0 - (-2.0f64).exp());
    let restarted = window_level(&separated, ms(12.0), 1000.0);
    assert!((restarted / (g * g) - 1.0).abs() < 0.05, "{restarted}");
}

fn glide_patch(mode: GlideMode, polyphony: usize) -> Patch {
    let mut patch = open();
    patch.glide_mode = mode;
    patch.polyphony = polyphony;
    patch.glide_ms = glide_ms(0.6);
    patch
}

fn pitch_track(synth: &mut Synth, frames: usize) -> Vec<f64> {
    (0..frames)
        .map(|_| {
            synth.process();
            synth.units[synth.latest.unwrap()].pitch()
        })
        .collect()
}

fn assert_glide(track: &[f64], from: f64, to: f64) {
    let length = ms(233.28);
    for (n, pitch) in track.iter().enumerate().take(length) {
        let line = from + (to - from) * (n + 1) as f64 / length as f64;
        assert!(
            (pitch - line).abs() * 100.0 < 1e-9,
            "{n}: {pitch} vs {line}"
        );
    }
    assert!(track[length - 2] != to);
    assert!(track[length - 1..].iter().all(|&pitch| pitch == to));
}

#[test]
fn the_glide_time_law_and_slide_glides_every_note_but_the_first() {
    assert!((glide_ms(0.6) - 233.28).abs() < 1e-3);
    assert_eq!(glide_ms(1.0), MAX_GLIDE_MS);
    assert_eq!(glide_ms(f32::NAN), 0.0);
    for polyphony in [1, 8] {
        let mut synth = build(&glide_patch(GlideMode::Slide, polyphony));
        on(&mut synth, 57);
        assert!(pitch_track(&mut synth, 10).iter().all(|&p| p == 57.0));
        on(&mut synth, 69);
        assert_glide(&pitch_track(&mut synth, ms(300.0)), 57.0, 69.0);
        off(&mut synth, 57);
        off(&mut synth, 69);
        render(&mut synth, 10);
        on(&mut synth, 76);
        assert_glide(&pitch_track(&mut synth, ms(300.0)), 69.0, 76.0);
        on(&mut synth, 64);
        assert_glide(&pitch_track(&mut synth, ms(300.0)), 76.0, 64.0);
    }
}

#[test]
fn normal_glides_only_between_overlapping_notes() {
    for polyphony in [1, 8] {
        let mut synth = build(&glide_patch(GlideMode::Normal, polyphony));
        on(&mut synth, 57);
        render(&mut synth, 100);
        off(&mut synth, 57);
        render(&mut synth, 100);
        on(&mut synth, 69);
        assert!(pitch_track(&mut synth, 10).iter().all(|&p| p == 69.0));
        on(&mut synth, 81);
        assert_glide(&pitch_track(&mut synth, ms(300.0)), 69.0, 81.0);
    }
}

#[test]
fn a_glide_interrupted_midway_starts_the_next_from_where_it_was() {
    let mut synth = build(&glide_patch(GlideMode::Slide, 1));
    on(&mut synth, 57);
    on(&mut synth, 69);
    let track = pitch_track(&mut synth, ms(100.0));
    let midway = *track.last().unwrap();
    on(&mut synth, 60);
    assert_glide(&pitch_track(&mut synth, ms(300.0)), midway, 60.0);
}

#[test]
fn oscillators_follow_the_key_tuning_transpose_and_bend() {
    let mut patch = open();
    patch.parts[0].oscillators[0].transpose_semitones = -12.0;
    patch.tuning_hz = 432.0;
    patch.bend_range_semitones = 12.0;
    let mut synth = build(&patch);
    on(&mut synth, 81);
    render(&mut synth, SETTLE);
    let samples = render(&mut synth, 4800);
    assert_ratio(level(&samples, 0, 432.0), 0.468_75, 1e-3);
    synth.handle(Event::PitchBend { normalized: 1.0 });
    render(&mut synth, SETTLE);
    let bent = render(&mut synth, 4800);
    assert_ratio(level(&bent, 0, 864.0), 0.468_75, 1e-3);
}

#[test]
fn each_note_draws_one_shared_drift_offset_from_the_engine_sequence() {
    let mut patch = open();
    patch.drift = 0.1;
    let mut synth = build(&patch);
    let mut expected = Drift::new(DRIFT_SEED);
    for key in [60, 64, 67, 60] {
        on(&mut synth, key);
        render(&mut synth, 1);
        let unit = &synth.units[synth.latest.unwrap()];
        assert_eq!(unit.drift_semitones(), expected.next_cents(0.1) / 100.0);
        assert!(unit.drift_semitones().abs() <= 0.2);
    }
}

#[test]
fn filter_input_routing_takes_its_own_part_both_parts_or_nothing() {
    let mut silent = open();
    silent.parts[0].filter.input = FilterInput::None;
    let mut synth = build(&silent);
    on(&mut synth, 69);
    assert!(
        render(&mut synth, 4800)
            .iter()
            .all(|frame| *frame == [0.0; 2])
    );
    let mut ladder = open();
    ladder.parts[0].filter.tap = Some(Tap::LowPass24);
    ladder.parts[0].filter.input = FilterInput::None;
    let mut synth = build(&ladder);
    on(&mut synth, 69);
    let quiet = render(&mut synth, 4800);
    assert!(peak(&quiet, 0) < 1e-6, "{}", peak(&quiet, 0));
    let mut both = open();
    both.parts[0].oscillators[0] = OscillatorPatch::SILENT;
    both.parts[1].oscillators[0] = sine(1.0);
    both.parts[1].mix = 0.0;
    both.parts[0].filter.input = FilterInput::Both;
    assert_ratio(held_level(&both)[0], 0.468_75, 1e-3);
    both.parts[0].filter.input = FilterInput::Own;
    assert!(held_level(&both)[0] < 1e-9);
}

#[test]
fn the_part_filter_and_its_controls_shape_the_tone() {
    let mut patch = open();
    patch.parts[0].oscillators[0].waveform = Waveform::Saw;
    patch.parts[0].filter.tap = Some(Tap::LowPass24);
    patch.parts[0].filter.cutoff_hz = 500.0;
    let harmonic = |patch: &Patch| {
        let mut synth = build(patch);
        on(&mut synth, 45);
        render(&mut synth, 2400);
        level(&render(&mut synth, 4800), 0, 16.0 * 110.0)
    };
    let closed = harmonic(&patch);
    patch.filter_control.cutoff_octaves = 2.0;
    let opened = harmonic(&patch);
    assert!(opened > 10.0 * closed, "{closed} {opened}");
    patch.filter_control.cutoff_octaves = 0.0;
    patch.filter_control.keytrack = 1.0;
    let tracked = harmonic(&patch);
    assert!(tracked > 10.0 * closed, "{closed} {tracked}");
}

#[test]
fn retriggered_notes_start_on_the_same_samples() {
    let mut patch = open();
    patch.parts[0].oscillators[0].waveform = Waveform::Saw;
    patch.parts[0].oscillators[0].phase = 0.25;
    let mut synth = build(&patch);
    on(&mut synth, 60);
    let first = render(&mut synth, 200);
    off(&mut synth, 60);
    render(&mut synth, 10);
    on(&mut synth, 60);
    let second = render(&mut synth, 200);
    assert!(first.iter().zip(&second).all(|(a, b)| a == b));
}

#[test]
fn every_waveform_sounds_and_noise_is_not_periodic() {
    for waveform in [
        Waveform::Sine,
        Waveform::Saw,
        Waveform::Triangle,
        Waveform::Pulse,
        Waveform::QuarterPulse,
        Waveform::EighthPulse,
        Waveform::FallingRamp,
        Waveform::Noise,
    ] {
        let mut patch = open();
        patch.parts[0].oscillators[0].waveform = waveform;
        let mut synth = build(&patch);
        on(&mut synth, 69);
        let samples = render(&mut synth, 4800);
        let fundamental = level(&samples[SETTLE..SETTLE + 4400], 0, 440.0);
        if waveform == Waveform::Noise {
            assert!(
                fundamental < 0.05 && peak(&samples, 0) > 0.3,
                "{fundamental}"
            );
        } else {
            assert!(fundamental > 0.2, "{waveform:?}: {fundamental}");
        }
    }
}

#[test]
fn noise_peaks_at_its_design_level_over_the_sine() {
    let peak_of = |waveform| {
        let mut patch = open();
        patch.parts[0].oscillators[0].waveform = waveform;
        let mut synth = build(&patch);
        on(&mut synth, 69);
        peak(&render(&mut synth, 48_000)[SETTLE..], 0)
    };
    let ratio = peak_of(Waveform::Noise) / peak_of(Waveform::Sine);
    assert!(
        (ratio / f64::from(NOISE_LEVEL) - 1.0).abs() < 0.01,
        "{ratio}"
    );
}

#[test]
fn choke_all_notes_off_and_the_sustain_pedal_end_notes() {
    let mut patch = open();
    patch.parts[0].amp.release_ms = 50.0;
    let mut synth = build(&patch);
    on(&mut synth, 60);
    render(&mut synth, 100);
    synth.handle(Event::Choke {
        note: Note {
            channel: 0,
            key: 60,
        },
    });
    render(&mut synth, ms(STEAL_FADE_MS.into()));
    assert_eq!(synth.active_units(), 0);
    synth.handle(Event::Control {
        number: SUSTAIN_CONTROL,
        value: 1.0,
    });
    on(&mut synth, 62);
    off(&mut synth, 62);
    render(&mut synth, ms(100.0));
    assert_eq!(synth.active_units(), 1);
    synth.handle(Event::Control {
        number: SUSTAIN_CONTROL,
        value: 0.0,
    });
    render(&mut synth, ms(60.0));
    assert_eq!(synth.active_units(), 0);
    on(&mut synth, 64);
    on(&mut synth, 65);
    synth.handle(Event::AllNotesOff);
    render(&mut synth, ms(60.0));
    assert_eq!(synth.active_units(), 0);
}

#[test]
fn a_polyphony_limit_steals_with_a_fade_and_freed_voices_are_reused() {
    let mut patch = open();
    patch.polyphony = 2;
    let mut synth = build(&patch);
    for key in [60, 62, 64] {
        on(&mut synth, key);
        render(&mut synth, 10);
    }
    assert_eq!(synth.active_units(), 3);
    render(&mut synth, ms(STEAL_FADE_MS.into()));
    assert_eq!(synth.active_units(), 2);
    for key in 0..40 {
        on(&mut synth, 70 + key);
    }
    assert_eq!(synth.active_units(), UNITS);
    render(&mut synth, ms(STEAL_FADE_MS.into()));
    assert_eq!(synth.active_units(), 2);
    synth.handle(Event::AllNotesOff);
    render(&mut synth, 10);
    for key in [60, 62] {
        on(&mut synth, key);
    }
    render(&mut synth, ms(STEAL_FADE_MS.into()));
    assert_eq!(synth.active_units(), 2);
}

#[test]
fn switching_between_mono_and_poly_releases_held_notes() {
    let mut patch = open();
    let mut synth = build(&patch);
    on(&mut synth, 60);
    on(&mut synth, 64);
    patch.polyphony = 1;
    synth.set_patch(&patch);
    render(&mut synth, 10);
    assert_eq!(synth.active_units(), 0);
    on(&mut synth, 60);
    patch.polyphony = 4;
    synth.set_patch(&patch);
    render(&mut synth, 10);
    assert_eq!(synth.active_units(), 0);
}

#[test]
fn invalid_settings_and_rates_stay_finite_or_are_refused() {
    assert!(Synth::new(f32::NAN, &TABLE).is_none());
    assert!(Synth::new(0.0, &TABLE).is_none());
    let mut patch = open();
    patch.tuning_hz = f32::NAN;
    patch.glide_ms = f32::INFINITY;
    patch.drift = f32::NAN;
    patch.bend_range_semitones = f32::NAN;
    patch.filter_control = FilterControl {
        cutoff_octaves: f32::NAN,
        resonance: f32::INFINITY,
        keytrack: f32::NAN,
    };
    for part in &mut patch.parts {
        part.mix = f32::NAN;
        part.filter.tap = Some(Tap::BandPass24);
        part.filter.cutoff_hz = f32::NAN;
        part.filter.resonance = f32::NAN;
        part.filter.drive = f32::NAN;
        part.amp.attack_ms = f32::NAN;
        part.oscillators.fill(OscillatorPatch {
            waveform: Waveform::Saw,
            transpose_semitones: f32::NAN,
            volume: f32::INFINITY,
            pan: f32::NAN,
            phase: f32::NAN,
            ..OscillatorPatch::SILENT
        });
    }
    let mut synth = build(&patch);
    on(&mut synth, 60);
    synth.handle(Event::Control {
        number: MOD_WHEEL_CONTROL,
        value: f32::NAN,
    });
    on(&mut synth, 72);
    assert!(
        render(&mut synth, 4800)
            .iter()
            .all(|frame| frame.iter().all(|sample| sample.is_finite()))
    );
}

#[test]
fn the_phase_knob_sets_where_each_retriggered_note_starts_in_the_cycle() {
    let render_from = |phase: f32| {
        let mut patch = open();
        patch.tuning_hz = 750.0;
        patch.parts[0].oscillators[0].waveform = Waveform::Saw;
        patch.parts[0].oscillators[0].phase = phase;
        let mut synth = build(&patch);
        on(&mut synth, 69);
        render(&mut synth, 600)
    };
    let (start, quarter) = (render_from(0.0), render_from(0.25));
    for n in 300..500 {
        assert!((quarter[n][0] - start[n + 16][0]).abs() < 1e-5, "{n}");
    }
}

fn pluck() -> Patch {
    let mut patch = open();
    for part in &mut patch.parts {
        part.amp = AdsrTimes {
            attack_ms: 0.0,
            decay_ms: 20.0,
            sustain: 0.0,
            release_ms: 1.0,
        };
    }
    patch
}

#[test]
fn a_note_that_decays_to_silence_while_held_frees_its_voice_for_the_next_note() {
    let mut synth = build(&pluck());
    on(&mut synth, 60);
    render(&mut synth, ms(40.0));
    assert_eq!(synth.active_units(), 0);
    assert_eq!(synth.allocator.state(0), VoiceState::Idle);
    let mut sustain = pluck();
    sustain.parts[0].amp.sustain = 1.0;
    synth.set_patch(&sustain);
    on(&mut synth, 64);
    render(&mut synth, 100);
    off(&mut synth, 60);
    synth.handle(Event::Control {
        number: SUSTAIN_CONTROL,
        value: 1.0,
    });
    synth.handle(Event::Control {
        number: SUSTAIN_CONTROL,
        value: 0.0,
    });
    render(&mut synth, 100);
    assert_eq!(synth.active_units(), 1);
    assert_ratio(
        level(&render(&mut synth, 4800), 0, key_hz(64.0)),
        0.468_75,
        1e-3,
    );
}

fn key_hz(key: f64) -> f64 {
    440.0 * ((key - 69.0) / 12.0).exp2()
}

#[test]
fn resetting_all_controllers_lifts_the_sustain_pedal() {
    let mut synth = build(&open());
    synth.handle(Event::Control {
        number: SUSTAIN_CONTROL,
        value: 1.0,
    });
    on(&mut synth, 60);
    off(&mut synth, 60);
    synth.handle(Event::Control {
        number: crate::voice::RESET_CONTROLLERS,
        value: 0.0,
    });
    render(&mut synth, 10);
    assert_eq!(synth.active_units(), 0);
}

#[test]
fn returning_to_mono_leaves_poly_release_tails_alone() {
    let mut patch = open();
    patch.polyphony = 1;
    let mut synth = build(&patch);
    on(&mut synth, 60);
    off(&mut synth, 60);
    render(&mut synth, 10);
    patch.polyphony = 4;
    patch.parts[0].amp.release_ms = 2000.0;
    synth.set_patch(&patch);
    on(&mut synth, 64);
    render(&mut synth, 10);
    off(&mut synth, 64);
    patch.polyphony = 1;
    synth.set_patch(&patch);
    on(&mut synth, 67);
    render(&mut synth, ms(50.0));
    assert_eq!(synth.active_units(), 2);
}

#[test]
fn choking_a_held_mono_key_below_the_top_keeps_it_from_returning() {
    let mut patch = open();
    patch.polyphony = 1;
    let mut synth = build(&patch);
    on(&mut synth, 60);
    on(&mut synth, 64);
    synth.handle(Event::Choke {
        note: Note {
            channel: 0,
            key: 60,
        },
    });
    off(&mut synth, 64);
    render(&mut synth, ms(25.0));
    assert_eq!(synth.active_units(), 0);
}

fn routes(destination: Destination, amount: f32) -> [ModRoute; ROUTES_PER_SOURCE] {
    [
        ModRoute {
            destination: Some(destination),
            amount,
        },
        ModRoute::NONE,
    ]
}

fn slot(source: ModSource, destination: Destination, amount: f32) -> ModSlotPatch {
    ModSlotPatch {
        source: Some(source),
        routes: routes(destination, amount),
    }
}

fn wheel(synth: &mut Synth, value: f32) {
    synth.handle(Event::Control {
        number: MOD_WHEEL_CONTROL,
        value,
    });
}

fn wheeled(patch: &Patch, value: f32, key: u8, frames: usize) -> Vec<[f32; 2]> {
    let mut synth = build(patch);
    wheel(&mut synth, value);
    on(&mut synth, key);
    render(&mut synth, frames)
}

fn modded() -> Patch {
    let quiet = OscillatorPatch {
        waveform: Waveform::Sine,
        transpose_semitones: 24.0,
        ..OscillatorPatch::SILENT
    };
    let mut patch = open();
    patch.parts[0].oscillators[1] = quiet;
    patch.parts[1].oscillators = [quiet; OSCILLATORS];
    patch
}

fn two_sines() -> Patch {
    let mut patch = modded();
    patch.parts[1].oscillators[0] = OscillatorPatch {
        transpose_semitones: 7.0,
        ..sine(1.0)
    };
    patch
}

fn assert_same(actual: &[[f32; 2]], expected: &[[f32; 2]], tolerance: f32) {
    for (n, (a, e)) in actual.iter().zip(expected).enumerate() {
        for channel in 0..2 {
            assert!(
                (a[channel] - e[channel]).abs() <= tolerance,
                "{n}: {a:?} vs {e:?}"
            );
        }
    }
}

#[test]
fn pitch_routes_move_their_part_by_a_hundred_and_twenty_semitones_per_unit() {
    let fifth = key_hz(76.0);
    for (target, shifted) in [(Target::A, [true, false]), (Target::Both, [true, true])] {
        let mut patch = two_sines();
        patch.mod_slots[0] = slot(ModSource::ModWheel, Destination::Pitch(target), 0.05);
        let samples = &wheeled(&patch, 0.5, 69, SETTLE + 4800)[SETTLE..];
        let a_hz = if shifted[0] {
            440.0 * 2.0f64.powf(0.25)
        } else {
            440.0
        };
        let b_hz = if shifted[1] {
            fifth * 2.0f64.powf(0.25)
        } else {
            fifth
        };
        assert_ratio(level(samples, 0, a_hz), 0.468_75, 0.01);
        assert_ratio(level(samples, 0, b_hz), 0.468_75, 0.01);
    }
}

#[test]
fn key_track_is_the_distance_from_middle_c_over_sixty_keys() {
    let mut patch = modded();
    patch.mod_slots[2] = slot(ModSource::KeyTrack, Destination::Pitch(Target::A), -0.5);
    for key in [36, 60, 84] {
        let samples = &wheeled(&patch, 0.0, key, SETTLE + 4800)[SETTLE..];
        assert_ratio(level(samples, 0, key_hz(60.0)), 0.468_75, 0.01);
    }
    patch.polyphony = 1;
    patch.legato = true;
    let mut synth = build(&patch);
    on(&mut synth, 48);
    on(&mut synth, 72);
    render(&mut synth, SETTLE);
    let samples = render(&mut synth, 4800);
    assert_ratio(level(&samples, 0, key_hz(60.0)), 0.468_75, 0.01);
}

#[test]
fn velocity_scales_through_a_route_and_volume_adds_to_the_knob() {
    let mut patch = modded();
    patch.mod_slots[1] = slot(ModSource::Velocity, Destination::Volume(Target::A), -0.5);
    assert_ratio(held_level(&patch)[0], 0.468_75 * 0.6, 1e-3);
    patch.parts[0].oscillators[0].volume = 0.0;
    patch.mod_slots[1] = slot(ModSource::Velocity, Destination::Volume(Target::Both), 2.0);
    assert_ratio(held_level(&patch)[0], 0.468_75 * 0.8, 1e-3);
}

#[test]
fn a_mod_envelope_is_unsquared_and_follows_its_own_times() {
    let mut patch = modded();
    patch.parts[0].oscillators[0].volume = 0.0;
    patch.mod_envelopes[1] = ModEnvelopePatch {
        times: AdsrTimes {
            attack_ms: 0.0,
            decay_ms: 10.0,
            sustain: 0.25,
            release_ms: 0.0,
        },
        routes: routes(Destination::Volume(Target::A), 1.0),
    };
    let samples = &wheeled(&patch, 0.0, 69, ms(40.0) + 4800)[ms(40.0)..];
    assert_ratio(level(samples, 0, 440.0), 0.468_75 * 0.25, 2e-3);
    patch.parts[0].amp.release_ms = 1000.0;
    let mut synth = build(&patch);
    on(&mut synth, 69);
    render(&mut synth, ms(40.0));
    off(&mut synth, 69);
    render(&mut synth, SETTLE);
    assert!(level(&render(&mut synth, 4800), 0, 440.0) < 1e-4);
    let mut synth = build(&patch);
    on(&mut synth, 69);
    render(&mut synth, ms(40.0));
    patch.mod_envelopes[1].times.sustain = 0.5;
    synth.set_patch(&patch);
    render(&mut synth, ms(40.0));
    assert_ratio(
        level(&render(&mut synth, 4800), 0, 440.0),
        0.468_75 * 0.5,
        2e-3,
    );
}

#[test]
fn the_amp_envelope_of_one_part_can_drive_the_other() {
    let mut patch = two_sines();
    patch.parts[0].amp.sustain = 0.5;
    patch.parts[1].oscillators[0].volume = 0.0;
    patch.mod_slots[3] = slot(
        ModSource::AmpEnvelope(0),
        Destination::Volume(Target::B),
        1.0,
    );
    let samples = &wheeled(&patch, 0.0, 69, SETTLE + 4800)[SETTLE..];
    assert_ratio(level(samples, 0, key_hz(76.0)), 0.468_75 * 0.25, 2e-3);
}

fn square_lfo(rate: Rate, gain: f32, offset: f32) -> Patch {
    let mut patch = modded();
    patch.lfos[0] = LfoPatch {
        shape: LfoShape::Square,
        rate,
        gain,
        offset,
        free: false,
        routes: routes(Destination::Pan(Target::A), 1.0),
    };
    patch
}

fn left_level(samples: &[[f32; 2]], from_ms: f64, to_ms: f64) -> f64 {
    let window = &samples[ms(from_ms)..ms(to_ms)];
    let rms = window
        .iter()
        .map(|frame| f64::from(frame[0]).powi(2))
        .sum::<f64>()
        / window.len() as f64;
    rms.sqrt() * 2.0f64.sqrt() / 0.468_75
}

#[test]
fn an_lfo_is_half_its_gain_times_the_shape_plus_its_offset_from_a_retriggered_start() {
    let cases = [
        (1.0, 0.0, [0.5, 1.5]),
        (0.5, 0.5, [0.5, 1.0]),
        (0.0, -1.0, [1.5, 1.5]),
        (0.0, 3.0, [0.5, 0.5]),
    ];
    for (gain, offset, expected) in cases {
        let mut patch = square_lfo(Rate::Hz(10.0), gain, offset);
        patch.lfos[0].routes[0].amount = 0.5;
        let mut synth = build(&patch);
        for _ in 0..2 {
            on(&mut synth, 69);
            let samples = render(&mut synth, ms(70.0));
            assert!((left_level(&samples, 5.0, 45.0) - expected[0]).abs() < 0.02);
            assert!((left_level(&samples, 55.0, 65.0) - expected[1]).abs() < 0.02);
            off(&mut synth, 69);
            render(&mut synth, ms(5.0));
        }
    }
}

#[test]
fn lfo_rates_follow_the_tempo_and_rate_routes_in_octaves() {
    let mut beats = square_lfo(Rate::Beats(0.5), 1.0, 0.0);
    let samples = wheeled(&beats, 0.0, 69, ms(250.0));
    assert!(left_level(&samples, 5.0, 120.0) < 0.02);
    assert!((left_level(&samples, 130.0, 245.0) - 2.0).abs() < 0.02);
    let mut synth = build(&beats);
    synth.set_tempo(240.0);
    synth.set_tempo(f64::NAN);
    assert_eq!(synth.tempo_bpm(), 240.0);
    on(&mut synth, 69);
    let samples = render(&mut synth, ms(125.0));
    assert!((left_level(&samples, 67.0, 120.0) - 2.0).abs() < 0.02);
    beats.mod_slots[0] = slot(ModSource::ModWheel, Destination::LfoRate(0), 1.0 / 12.0);
    let samples = wheeled(&beats, 1.0, 69, ms(125.0));
    assert!((left_level(&samples, 67.0, 120.0) - 2.0).abs() < 0.02);
    beats.lfos[0].free = true;
    let mut synth = build(&beats);
    synth.set_tempo(240.0);
    wheel(&mut synth, 1.0);
    on(&mut synth, 69);
    let samples = render(&mut synth, ms(125.0));
    assert!((left_level(&samples, 67.0, 120.0) - 2.0).abs() < 0.02);
}

#[test]
fn an_lfo_gain_route_can_silence_the_lfo() {
    let mut patch = square_lfo(Rate::Hz(10.0), 1.0, 0.0);
    patch.mod_slots[0] = slot(ModSource::ModWheel, Destination::LfoGain(0), -1.0);
    let samples = wheeled(&patch, 1.0, 69, ms(100.0));
    for window in [(5.0, 45.0), (55.0, 95.0)] {
        assert!((left_level(&samples, window.0, window.1) - 1.0).abs() < 0.02);
    }
}

#[test]
fn an_lfo_gain_route_adds_two_gain_units_per_amount_unit() {
    let mut routed = square_lfo(Rate::Hz(10.0), 0.25, 0.0);
    routed.mod_slots[0] = slot(ModSource::ModWheel, Destination::LfoGain(0), 0.125);
    let full = square_lfo(Rate::Hz(10.0), 0.5, 0.0);
    assert_same(
        &wheeled(&routed, 1.0, 69, ms(100.0)),
        &wheeled(&full, 1.0, 69, ms(100.0)),
        1e-6,
    );
}

#[test]
fn a_chaos_lfo_runs_freely_across_notes_from_load() {
    let render_with = |free: bool, preroll_ms: f64| {
        let mut patch = square_lfo(Rate::Hz(3.0), 1.0, 0.0);
        patch.lfos[0].shape = LfoShape::Chaos;
        patch.lfos[0].free = free;
        let mut synth = build(&patch);
        render(&mut synth, ms(preroll_ms));
        on(&mut synth, 69);
        let mut samples = render(&mut synth, ms(60.0));
        off(&mut synth, 69);
        on(&mut synth, 72);
        samples.extend(render(&mut synth, ms(60.0)));
        samples
    };
    let held = render_with(false, 40.0);
    assert_same(&held, &render_with(true, 40.0), 0.0);
    let balance = |samples: &[[f32; 2]]| left_level(samples, 5.0, 25.0);
    let later = render_with(false, 400.0);
    assert!((balance(&held) - balance(&later)).abs() > 0.01);
    let mut patch = square_lfo(Rate::Hz(3.0), 1.0, 0.0);
    patch.lfos[0].shape = LfoShape::Chaos;
    let mut steady = build(&patch);
    render(&mut steady, ms(40.0));
    let mut switched_patch = patch;
    switched_patch.lfos[0].shape = LfoShape::Sine;
    let mut switched = build(&switched_patch);
    render(&mut switched, ms(40.0));
    switched.set_patch(&patch);
    for synth in [&mut steady, &mut switched] {
        on(synth, 69);
    }
    assert_same(
        &render(&mut switched, ms(60.0)),
        &render(&mut steady, ms(60.0)),
        0.0,
    );
}

#[test]
fn a_held_note_keeps_its_lfo_phase_through_a_chaos_round_trip() {
    let mut sine = square_lfo(Rate::Hz(3.0), 1.0, 0.0);
    sine.lfos[0].shape = LfoShape::Sine;
    let mut chaos = sine;
    chaos.lfos[0].shape = LfoShape::Chaos;
    let mut continuous = build(&sine);
    let mut round_trip = build(&sine);
    for synth in [&mut continuous, &mut round_trip] {
        on(synth, 69);
        render(synth, ms(50.0));
    }
    round_trip.set_patch(&chaos);
    let during = render(&mut round_trip, ms(50.0));
    let steady = render(&mut continuous, ms(50.0));
    assert!(during.iter().zip(&steady).any(|(a, b)| a != b));
    round_trip.set_patch(&sine);
    assert_same(
        &render(&mut round_trip, ms(60.0)),
        &render(&mut continuous, ms(60.0)),
        0.0,
    );
}

#[test]
fn a_held_note_resumes_its_own_lfo_phase_after_free_is_switched_off() {
    let local = square_lfo(Rate::Hz(1.0), 1.0, 0.0);
    let mut free = local;
    free.lfos[0].free = true;
    let mut toggled = build(&local);
    let mut reference = build(&local);
    for synth in [&mut toggled, &mut reference] {
        on(synth, 69);
        render(synth, ms(100.0));
    }
    toggled.set_patch(&free);
    render(&mut toggled, ms(500.0));
    toggled.set_patch(&local);
    let resumed = render(&mut toggled, ms(500.0));
    let expected = render(&mut reference, ms(500.0));
    for (from, to) in [(5.0, 370.0), (420.0, 480.0)] {
        let level = left_level(&resumed, from, to);
        let target = left_level(&expected, from, to);
        assert!((level - target).abs() < 0.02, "{from}: {level} vs {target}");
    }
}

#[test]
fn a_free_lfo_keeps_one_phase_for_every_note() {
    for free in [false, true] {
        let mut patch = square_lfo(Rate::Hz(10.0), 1.0, 0.0);
        patch.lfos[0].free = free;
        let mut synth = build(&patch);
        render(&mut synth, ms(30.0));
        on(&mut synth, 69);
        let samples = render(&mut synth, ms(60.0));
        let flipped = left_level(&samples, 25.0, 45.0);
        let expected = if free { 2.0 } else { 0.0 };
        assert!((flipped - expected).abs() < 0.02, "{free}: {flipped}");
    }
}

#[test]
fn the_phase_route_offsets_where_retriggered_notes_start() {
    let render_from = |knob: f32, amount: f32| {
        let mut patch = modded();
        patch.tuning_hz = 750.0;
        patch.parts[0].oscillators[0].waveform = Waveform::Saw;
        patch.parts[0].oscillators[0].phase = knob;
        patch.mod_slots[0] = slot(ModSource::Velocity, Destination::Phase(Target::A), amount);
        let mut synth = build(&patch);
        on(&mut synth, 69);
        render(&mut synth, 600)
    };
    assert_same(&render_from(0.0, 0.3125), &render_from(0.25, 0.0), 1e-6);
    assert_same(&render_from(0.5, -0.625), &render_from(0.0, 0.0), 1e-6);
}

#[test]
fn a_note_starts_with_its_settled_lfo_gain_and_rate_routes() {
    let render_with = |knob: f32, routed: bool| {
        let mut patch = modded();
        patch.tuning_hz = 750.0;
        patch.parts[0].oscillators[0].waveform = Waveform::Saw;
        patch.parts[0].oscillators[0].phase = knob;
        if routed {
            patch.lfos[0] = LfoPatch {
                shape: LfoShape::Square,
                routes: routes(Destination::Phase(Target::A), 0.5),
                ..LfoPatch::DEFAULT
            };
            patch.mod_slots[0] = ModSlotPatch {
                source: Some(ModSource::Velocity),
                routes: [
                    ModRoute {
                        destination: Some(Destination::LfoGain(0)),
                        amount: -0.375,
                    },
                    ModRoute {
                        destination: Some(Destination::LfoRate(0)),
                        amount: 1.0,
                    },
                ],
            };
        }
        let mut synth = build(&patch);
        on(&mut synth, 69);
        render(&mut synth, 600)
    };
    assert_same(&render_with(0.0, true), &render_with(0.1, false), 1e-5);
}

type Knob = fn(&mut Patch);

#[test]
fn cutoff_resonance_mix_and_pan_routes_add_to_their_knobs() {
    let mut base = two_sines();
    for part in &mut base.parts {
        part.filter.tap = Some(Tap::LowPass24);
        part.filter.cutoff_hz = 2000.0;
        part.filter.resonance = 0.25;
    }
    let cases: [(Destination, f32, Knob); 4] = [
        (Destination::Cutoff(Target::A), -0.1, |patch| {
            patch.parts[0].filter.cutoff_hz = 1000.0;
        }),
        (Destination::Resonance(Target::Both), 0.5, |patch| {
            patch
                .parts
                .iter_mut()
                .for_each(|part| part.filter.resonance = 0.75);
        }),
        (Destination::Mix(Target::B), -0.75, |patch| {
            patch.parts[1].mix = 0.25;
        }),
        (Destination::Pan(Target::B), 0.25, |patch| {
            patch.parts[1].oscillators[0].pan = 0.75;
        }),
    ];
    for (destination, amount, knob) in cases {
        let mut routed = base;
        routed.mod_slots[0] = slot(ModSource::ModWheel, destination, amount);
        let mut turned = base;
        knob(&mut turned);
        assert_same(
            &wheeled(&routed, 1.0, 69, 2000),
            &wheeled(&turned, 0.0, 69, 2000),
            1e-6,
        );
    }
}

#[test]
fn the_mod_wheel_glides_over_five_milliseconds_but_a_new_note_takes_it_at_once() {
    let mut patch = modded();
    patch.tuning_hz = 1000.0;
    patch.parts[0].oscillators[0].volume = 0.0;
    patch.mod_slots[0] = slot(ModSource::ModWheel, Destination::Volume(Target::A), 1.0);
    let mut synth = build(&patch);
    on(&mut synth, 69);
    render(&mut synth, SETTLE);
    wheel(&mut synth, 1.0);
    let samples = render(&mut synth, ms(10.0));
    assert!((window_level(&samples, ms(2.5), 1000.0) - 0.5).abs() < 0.02);
    assert!((window_level(&samples, ms(8.0), 1000.0) - 1.0).abs() < 0.01);
    on(&mut synth, 81);
    off(&mut synth, 69);
    render(&mut synth, ms(25.0));
    let samples = render(&mut synth, ms(2.0));
    assert!((window_level(&samples, ms(1.0), 2000.0) - 1.0).abs() < 0.01);
    synth.handle(Event::Control {
        number: crate::voice::RESET_CONTROLLERS,
        value: 0.0,
    });
    render(&mut synth, ms(6.0));
    let samples = render(&mut synth, ms(2.0));
    assert!(window_level(&samples, ms(1.0), 2000.0) < 1e-3);
}

#[test]
fn unknown_sources_and_destinations_are_ignored_and_amounts_are_clamped() {
    let mut ignored = modded();
    ignored.mod_slots = [
        slot(
            ModSource::ModEnvelope(5),
            Destination::Volume(Target::A),
            1.0,
        ),
        slot(ModSource::Lfo(2), Destination::Volume(Target::A), 1.0),
        slot(ModSource::ModWheel, Destination::LfoGain(9), 1.0),
        ModSlotPatch {
            source: None,
            routes: routes(Destination::Volume(Target::A), 1.0),
        },
    ];
    ignored.lfos[1].routes = routes(Destination::LfoRate(2), 1.0);
    assert_same(
        &wheeled(&ignored, 1.0, 69, 2000),
        &wheeled(&modded(), 1.0, 69, 2000),
        0.0,
    );
    let mut clamped = modded();
    clamped.mod_slots[0] = slot(ModSource::ModWheel, Destination::Pitch(Target::A), 4.0);
    let mut unit = modded();
    unit.mod_slots[0] = slot(ModSource::ModWheel, Destination::Pitch(Target::A), 1.0);
    assert_same(
        &wheeled(&clamped, 0.1, 30, 2000),
        &wheeled(&unit, 0.1, 30, 2000),
        0.0,
    );
    let mut summed = modded();
    summed.mod_slots = [slot(ModSource::ModWheel, Destination::Pitch(Target::A), 1.0); MOD_SLOTS];
    assert_same(
        &wheeled(&summed, 0.6, 0, 2000),
        &wheeled(&unit, 1.0, 0, 2000),
        0.0,
    );
}

#[test]
fn invalid_modulation_settings_stay_finite() {
    let mut patch = modded();
    patch.lfos = [LfoPatch {
        shape: LfoShape::Chaos,
        rate: Rate::Hz(f32::NAN),
        gain: f32::INFINITY,
        offset: f32::NAN,
        free: false,
        routes: routes(Destination::Pitch(Target::Both), f32::NAN),
    }; LFOS];
    patch.lfos[1].rate = Rate::Beats(0.0);
    patch.lfos[1].free = true;
    patch.mod_envelopes[0].times.decay_ms = f32::NAN;
    patch.mod_envelopes[0].routes = routes(Destination::LfoRate(0), 1.0);
    patch.mod_slots =
        [slot(ModSource::ModWheel, Destination::Cutoff(Target::Both), 1.0); MOD_SLOTS];
    let mut synth = build(&patch);
    synth.set_tempo(f64::INFINITY);
    wheel(&mut synth, 1.0);
    on(&mut synth, 127);
    on(&mut synth, 0);
    assert!(
        render(&mut synth, 4800)
            .iter()
            .all(|frame| frame.iter().all(|sample| sample.is_finite()))
    );
}

#[test]
fn a_note_on_a_reused_unit_renders_as_on_a_fresh_engine() {
    let mut patch = modded();
    patch.parts[0].oscillators[0] = OscillatorPatch {
        waveform: Waveform::Saw,
        volume: 0.0,
        ..OscillatorPatch::SILENT
    };
    patch.lfos[0] = LfoPatch {
        shape: LfoShape::Square,
        gain: 0.0,
        routes: routes(Destination::Volume(Target::A), 1.0),
        ..LfoPatch::DEFAULT
    };
    patch.mod_slots[0] = slot(ModSource::Velocity, Destination::LfoGain(0), 1.0);
    let note = |synth: &mut Synth, velocity: f32| {
        synth.handle(Event::NoteOn {
            note: Note {
                channel: 0,
                key: 69,
            },
            velocity,
        });
        render(synth, 64)
    };
    let mut reused = build(&patch);
    note(&mut reused, 0.25);
    off(&mut reused, 69);
    render(&mut reused, 64);
    assert_eq!(reused.active_units(), 0);
    let mut fresh = build(&patch);
    assert_same(&note(&mut reused, 1.0), &note(&mut fresh, 1.0), 0.0);
}

#[test]
fn reset_silences_at_once_and_replays_a_sequence_exactly() {
    let mut patch = Patch::DEFAULT;
    patch.parts[0].oscillators[0] = OscillatorPatch {
        unison: UnisonSettings {
            voices: 3,
            detune: 0.4,
            spread: 0.5,
        },
        volume: 0.7,
        ..OscillatorPatch::SILENT
    };
    patch.parts[0].filter.resonance = 0.6;
    patch.glide_mode = GlideMode::Slide;
    patch.glide_ms = 80.0;
    patch.lfos[0].free = true;
    patch.lfos[0].routes[0] = ModRoute {
        destination: Some(Destination::Cutoff(Target::Both)),
        amount: 0.3,
    };
    patch.mod_slots[0] = ModSlotPatch {
        source: Some(ModSource::ModWheel),
        routes: [
            ModRoute {
                destination: Some(Destination::Pitch(Target::Both)),
                amount: 0.05,
            },
            ModRoute::NONE,
        ],
    };
    let play = |synth: &mut Synth| {
        synth.handle(Event::Control {
            number: MOD_WHEEL_CONTROL,
            value: 0.6,
        });
        on(synth, 48);
        let mut output = render(synth, 2000);
        on(synth, 60);
        output.extend(render(synth, 2000));
        output
    };
    let mut synth = build(&patch);
    let first = play(&mut synth);
    synth.reset();
    assert_eq!(synth.active_units(), 0);
    assert!(render(&mut synth, 64).iter().flatten().all(|v| *v == 0.0));
    let mut fresh = build(&patch);
    render(&mut fresh, 64);
    let mut synth_after = synth;
    assert_eq!(play(&mut synth_after), play(&mut fresh));
    assert!(first.iter().flatten().any(|v| *v != 0.0));
}

fn largest_step(samples: &[[f32; 2]]) -> f32 {
    samples
        .windows(2)
        .map(|pair| (pair[1][0] - pair[0][0]).abs())
        .fold(0.0, f32::max)
}

fn switch_steps(
    synth: &mut Synth,
    patch: &mut Patch,
    last: [f32; 2],
    analog: bool,
    frames: usize,
) -> (f32, [f32; 2]) {
    patch.parts[0].filter.analog = analog;
    synth.set_patch(patch);
    let mut block = vec![last];
    block.extend(render(synth, frames));
    (largest_step(&block), block[frames])
}

fn switch_patch() -> Patch {
    let mut patch = open();
    patch.parts[0].oscillators[0].waveform = Waveform::Saw;
    patch.parts[0].filter.tap = Some(Tap::LowPass24);
    patch.parts[0].filter.cutoff_hz = 400.0;
    patch.parts[0].filter.resonance = 0.5;
    patch
}

#[test]
fn switching_the_filter_model_on_a_held_note_crossfades_without_a_click() {
    let mut patch = switch_patch();
    let mut synth = build(&patch);
    on(&mut synth, 45);
    let held = render(&mut synth, ms(200.0));
    let steady = largest_step(&held[ms(100.0)..]);
    assert!(peak(&held[ms(100.0)..], 0) > 10.0 * f64::from(steady));
    let mut last = held[held.len() - 1];
    let control = CONTROL_SAMPLES as usize;
    for (analog, frames) in [
        (true, ms(100.0)),
        (false, ms(100.0)),
        (true, 3 * control),
        (false, ms(100.0)),
    ] {
        let (step, end) = switch_steps(&mut synth, &mut patch, last, analog, frames);
        assert!(step < 1.5 * steady, "{analog} {frames}: {step} vs {steady}");
        last = end;
    }
}

#[test]
fn a_switch_starts_on_the_outgoing_filter_and_a_quick_reversal_returns_to_it_exactly() {
    let mut patch = switch_patch();
    let mut synth = build(&patch);
    let mut twin = build(&patch);
    on(&mut synth, 45);
    on(&mut twin, 45);
    assert_eq!(render(&mut synth, ms(200.0)), render(&mut twin, ms(200.0)));
    let control = CONTROL_SAMPLES as usize;
    patch.parts[0].filter.analog = true;
    synth.set_patch(&patch);
    let fading = render(&mut synth, 3 * control);
    let classic = render(&mut twin, 3 * control);
    assert_eq!(fading[0], classic[0]);
    let mixed = fading
        .iter()
        .zip(&classic)
        .map(|(a, b)| (a[0] - b[0]).abs())
        .fold(0.0, f32::max);
    assert!(mixed > 1e-3, "{mixed}");
    patch.parts[0].filter.analog = false;
    synth.set_patch(&patch);
    let returned = render(&mut synth, ms(20.0));
    let reference = render(&mut twin, ms(20.0));
    assert_ne!(returned[..3 * control - 1], reference[..3 * control - 1]);
    assert_eq!(returned[3 * control..], reference[3 * control..]);
}
