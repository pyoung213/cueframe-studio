use super::*;
use std::f64::consts::TAU;

const RATE: f32 = 48_000.0;

fn settings(decay_ms: f32, tone: f32) -> Settings {
    Settings {
        level: 1.0,
        tune_semitones: 0.0,
        decay_ms,
        tone,
    }
}

fn render(drum: Drum, settings: Settings, frames: usize) -> Vec<f32> {
    let mut kit = Kit::new(RATE, 1).unwrap();
    kit.set(drum, settings);
    kit.trigger(drum, 1.0);
    (0..frames).map(|_| kit.process()).collect()
}

fn crossings(samples: &[f32]) -> Vec<f64> {
    samples
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| pair[0] < 0.0 && pair[1] >= 0.0)
        .map(|(index, pair)| {
            let fraction = f64::from(pair[0]) / f64::from(pair[0] - pair[1]);
            index as f64 + fraction
        })
        .collect()
}

fn centroid_hz(samples: &[f32]) -> f64 {
    let size = samples.len();
    let window: Vec<f64> = samples
        .iter()
        .enumerate()
        .map(|(n, &x)| {
            let fade = (2 * n).saturating_sub(size) as f64 / size as f64;
            f64::from(x) * (0.5 + 0.5 * (TAU * 0.5 * fade).cos())
        })
        .collect();
    let (mut weighted, mut total) = (0.0, 0.0);
    for bin in 1..size / 2 {
        let (step_sin, step_cos) = (TAU * bin as f64 / size as f64).sin_cos();
        let (mut re, mut im, mut sin, mut cos) = (0.0, 0.0, 0.0_f64, 1.0_f64);
        for &x in &window {
            re += x * cos;
            im -= x * sin;
            (sin, cos) = (
                sin * step_cos + cos * step_sin,
                cos * step_cos - sin * step_sin,
            );
        }
        let power = re * re + im * im;
        weighted += power * bin as f64 * f64::from(RATE) / size as f64;
        total += power;
    }
    weighted / total
}

fn peak(samples: &[f32]) -> f64 {
    samples
        .iter()
        .fold(0.0, |max, x| max.max(f64::from(x.abs())))
}

#[test]
fn the_general_midi_map_round_trips_and_accepts_the_alternate_keys() {
    for drum in Drum::ALL {
        assert_eq!(Drum::from_note(drum.note()), Some(drum));
    }
    let aliases = [
        (35, Drum::Kick),
        (40, Drum::Snare),
        (44, Drum::ClosedHat),
        (43, Drum::LowTom),
        (47, Drum::MidTom),
        (50, Drum::HighTom),
    ];
    for (note, drum) in aliases {
        assert_eq!(Drum::from_note(note), Some(drum));
    }
    for note in [0, 34, 37, 49, 51, 60, 127] {
        assert_eq!(Drum::from_note(note), None);
    }
}

#[test]
fn the_kick_sweeps_from_three_and_a_half_times_its_pitch_to_fifty_hertz_within_two_percent() {
    let samples = render(Drum::Kick, settings(1500.0, 0.0), 48_000);
    let zero = crossings(&samples);
    for pair in zero.windows(2) {
        let middle_seconds = (pair[0] + pair[1]) * 0.5 / f64::from(RATE);
        let measured = f64::from(RATE) / (pair[1] - pair[0]);
        let expected = 50.0 * (1.0 + 2.5 * (-middle_seconds / 0.030).exp());
        assert!(
            (measured / expected - 1.0).abs() <= 0.02,
            "{measured} Hz at {middle_seconds} s, expected {expected}"
        );
    }
    let last = f64::from(RATE) / (zero[zero.len() - 1] - zero[zero.len() - 2]);
    assert!((last - 50.0).abs() <= 0.05, "settled at {last} Hz");
}

#[test]
fn tuning_scales_the_kick_by_equal_tempered_semitones_within_a_tenth_of_a_cent() {
    let tuned = Settings {
        tune_semitones: -7.0,
        ..settings(2000.0, 0.0)
    };
    let samples = render(Drum::Kick, tuned, 96_000);
    let zero = crossings(&samples[48_000..]);
    let hz = f64::from(RATE) * (zero.len() - 1) as f64 / (zero[zero.len() - 1] - zero[0]);
    let cents = 1200.0 * (hz / (50.0 * (-7.0_f64 / 12.0).exp2())).log2();
    assert!(cents.abs() <= 0.1, "{cents} cents");
}

#[test]
fn every_voice_falls_silent_within_two_samples_of_its_decay_time() {
    for drum in Drum::ALL {
        for decay_ms in [40.0, 250.0] {
            let mut kit = Kit::new(RATE, 3).unwrap();
            kit.set(drum, settings(decay_ms, 0.5));
            kit.trigger(drum, 1.0);
            let mut frames: usize = 0;
            while kit.is_active() {
                kit.process();
                frames += 1;
            }
            let burst_frames = if drum == Drum::Clap {
                3 * (10.0 * RATE / 1000.0) as usize
            } else {
                0
            };
            let expected = burst_frames + (decay_ms * RATE / 1000.0) as usize;
            assert!(
                frames.abs_diff(expected) <= 2,
                "{drum:?} at {decay_ms} ms ran {frames} frames, expected {expected}"
            );
        }
    }
}

#[test]
fn a_snare_mode_reaches_minus_twenty_decibels_at_a_third_of_its_decay_within_half_a_decibel() {
    let mut mode = Membrane::mode(200.0, RATE, 1);
    mode.set(settings(600.0, 0.0));
    mode.trigger(1.0);
    let samples: Vec<f32> = (0..28_800).map(|_| mode.process()).collect();
    let period = 240;
    let reference = peak(&samples[..period]);
    let overshoot = crate::modulation::DECAY_OVERSHOOT;
    let ratio = ((0.1 + overshoot) / (1.0 + overshoot)).ln() / (overshoot / (1.0 + overshoot)).ln();
    let at = (ratio * 28_800.0) as usize;
    let level = peak(&samples[at - period / 2..at + period / 2]);
    let db = 20.0 * (level / reference).log10();
    assert!((db + 20.0).abs() <= 0.5, "{db} dB at frame {at}");
}

#[test]
fn voices_rank_by_spectral_centroid_and_tone_brightens_each_noise_voice() {
    let centroid = |drum, tone| centroid_hz(&render(drum, settings(400.0, tone), 4096));
    let kick = centroid(Drum::Kick, 0.0);
    let tom = centroid(Drum::MidTom, 0.0);
    let snare = centroid(Drum::Snare, 0.6);
    let clap = centroid(Drum::Clap, 0.4);
    let hat = centroid(Drum::OpenHat, 0.5);
    assert!(kick < 250.0, "kick {kick}");
    assert!(kick < tom && tom < 400.0, "tom {tom}");
    assert!((3000.0..9000.0).contains(&snare), "snare {snare}");
    assert!((900.0..2500.0).contains(&clap), "clap {clap}");
    assert!((5000.0..12_000.0).contains(&hat), "hat {hat}");
    let onset = |tone| centroid_hz(&render(Drum::Kick, settings(400.0, tone), 512));
    assert!(onset(1.0) > 2.0 * onset(0.0));
    assert!(centroid(Drum::Snare, 1.0) > 1.5 * centroid(Drum::Snare, 0.0));
    assert!(centroid(Drum::OpenHat, 1.0) > 1.5 * centroid(Drum::OpenHat, 0.0));
}

#[test]
fn the_closed_hat_chokes_the_open_hat_within_the_choke_time() {
    let mut kit = Kit::new(RATE, 1).unwrap();
    kit.trigger(Drum::OpenHat, 1.0);
    let before: Vec<[f32; 8]> = (0..2000).map(|_| kit.process_voices()).collect();
    assert!(before[1900][Drum::OpenHat.index()] != 0.0);
    kit.trigger(Drum::ClosedHat, 1.0);
    let choke_frames = (CHOKE_MS * RATE / 1000.0) as usize;
    let after: Vec<[f32; 8]> = (0..2 * choke_frames)
        .map(|_| kit.process_voices())
        .collect();
    assert!(
        after[..choke_frames - 1]
            .iter()
            .any(|v| v[Drum::OpenHat.index()] != 0.0)
    );
    assert!(
        after[choke_frames + 1..]
            .iter()
            .all(|v| v[Drum::OpenHat.index()] == 0.0)
    );
    assert!(after.iter().all(|v| v[Drum::ClosedHat.index()].is_finite()));
    assert!(
        after[10..50]
            .iter()
            .any(|v| v[Drum::ClosedHat.index()] != 0.0)
    );
}

#[test]
fn the_open_hat_leaves_a_ringing_closed_hat_alone() {
    let mut choked = Kit::new(RATE, 1).unwrap();
    let mut alone = Kit::new(RATE, 1).unwrap();
    choked.trigger(Drum::ClosedHat, 1.0);
    alone.trigger(Drum::ClosedHat, 1.0);
    for frame in 0..2400 {
        if frame == 100 {
            choked.trigger(Drum::OpenHat, 1.0);
        }
        let index = Drum::ClosedHat.index();
        assert_eq!(
            choked.process_voices()[index],
            alone.process_voices()[index]
        );
    }
}

#[test]
fn each_voice_depends_only_on_its_own_hits_and_the_kit_seed() {
    let mut busy = Kit::new(RATE, 99).unwrap();
    let mut quiet = Kit::new(RATE, 99).unwrap();
    for drum in Drum::ALL {
        busy.trigger(drum, 1.0);
    }
    quiet.trigger(Drum::Clap, 1.0);
    quiet.trigger(Drum::Snare, 1.0);
    for _ in 0..4800 {
        let (busy, quiet) = (busy.process_voices(), quiet.process_voices());
        assert_eq!(busy[Drum::Clap.index()], quiet[Drum::Clap.index()]);
        assert_eq!(busy[Drum::Snare.index()], quiet[Drum::Snare.index()]);
    }
    let run = |seed| {
        let mut kit = Kit::new(RATE, seed).unwrap();
        kit.trigger(Drum::Snare, 1.0);
        (0..2400).map(|_| kit.process()).collect::<Vec<_>>()
    };
    assert_eq!(run(5), run(5));
    assert_ne!(run(5), run(6));
}

#[test]
fn reset_replays_the_same_hit_bit_for_bit() {
    let mut kit = Kit::new(RATE, 11).unwrap();
    let hit = |kit: &mut Kit| {
        kit.trigger(Drum::Clap, 0.8);
        kit.trigger(Drum::Kick, 0.8);
        (0..4800)
            .map(|_| kit.process().to_bits())
            .collect::<Vec<_>>()
    };
    let first = hit(&mut kit);
    kit.reset();
    assert!(!kit.is_active());
    assert_eq!(hit(&mut kit), first);
}

#[test]
fn velocity_scales_every_voice_linearly_within_one_micro_unit() {
    for drum in Drum::ALL {
        let mut loud = Kit::new(RATE, 2).unwrap();
        let mut soft = Kit::new(RATE, 2).unwrap();
        loud.trigger(drum, 1.0);
        soft.trigger(drum, 0.25);
        for _ in 0..4800 {
            let (loud, soft) = (loud.process(), soft.process());
            assert!((loud * 0.25 - soft).abs() <= 1e-6, "{drum:?}");
        }
    }
}

#[test]
fn the_clap_fires_three_bursts_at_its_spacing_before_the_tail() {
    let mut clap = Clap::new(RATE, 4).unwrap();
    clap.set(settings(200.0, 0.5));
    clap.trigger(1.0);
    let spacing = (10.0 * RATE / 1000.0) as usize;
    let samples: Vec<f32> = (0..4 * spacing).map(|_| clap.process()).collect();
    let windows: Vec<f64> = samples
        .chunks(spacing / 4)
        .map(|chunk| chunk.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>())
        .collect();
    for burst in 0..3 {
        let onset = windows[4 * burst];
        let fade = windows[4 * burst + 3];
        assert!(onset > 10.0 * fade, "burst {burst}: {onset} vs {fade}");
    }
    assert!(windows[12] > 0.5 * windows[0]);
}

#[test]
fn hostile_settings_stay_finite_and_bounded() {
    let hostile = [
        (f32::NAN, f32::NAN, f32::NAN),
        (f32::INFINITY, f32::INFINITY, f32::INFINITY),
        (f32::NEG_INFINITY, -1.0, f32::NEG_INFINITY),
    ];
    for (tune_semitones, decay_ms, tone) in hostile {
        for rate in [MIN_RATE_HZ, RATE, MAX_RATE_HZ] {
            let mut kit = Kit::new(rate, 0).unwrap();
            for drum in Drum::ALL {
                let settings = Settings {
                    level: 4.0,
                    tune_semitones,
                    decay_ms,
                    tone,
                };
                kit.set(drum, settings);
                kit.trigger(drum, f32::NAN);
                kit.trigger(drum, 2.0);
            }
            let mut loudest = 0.0_f32;
            for _ in 0..9600 {
                for voice in kit.process_voices() {
                    assert!(
                        voice.is_finite() && voice.abs() <= 4.0,
                        "{voice} at {rate} Hz"
                    );
                    loudest = loudest.max(voice.abs());
                }
                assert!(kit.process().is_finite());
            }
            assert!(loudest > 0.01, "silent at {rate} Hz");
        }
    }
    for rate in [
        0.0,
        MIN_RATE_HZ - 1.0,
        MAX_RATE_HZ * 2.0,
        f32::NAN,
        f32::INFINITY,
    ] {
        assert!(Kit::new(rate, 1).is_none());
    }
}

#[test]
fn infinite_settings_clamp_to_the_matching_end_and_nan_to_the_bottom() {
    let settings = |value| Settings {
        level: value,
        tune_semitones: value,
        decay_ms: value,
        tone: value,
    };
    let top = settings(f32::INFINITY);
    assert_eq!(
        (top.level(), top.tune_ratio(), top.decay_ms(), top.tone()),
        (4.0, 4.0, MAX_DECAY_MS, 1.0)
    );
    let bottom = settings(f32::NEG_INFINITY);
    assert_eq!(
        (
            bottom.level(),
            bottom.tune_ratio(),
            bottom.decay_ms(),
            bottom.tone()
        ),
        (0.0, 0.25, 1.0, 0.0)
    );
    let missing = settings(f32::NAN);
    assert_eq!(
        (
            missing.level(),
            missing.tune_ratio(),
            missing.decay_ms(),
            missing.tone()
        ),
        (0.0, 1.0, 1.0, 0.0)
    );
}

#[test]
fn every_choke_fades_out_within_the_choke_time_without_a_step() {
    let choke_frames = (CHOKE_MS * RATE / 1000.0) as usize;
    for drum in Drum::ALL {
        for at in [30_usize, 300, 3000] {
            let mut kit = Kit::new(RATE, 8).unwrap();
            kit.set(drum, settings(800.0, 1.0));
            kit.trigger(drum, 1.0);
            let before: Vec<f32> = (0..at).map(|_| kit.process()).collect();
            kit.choke(drum);
            let after: Vec<f32> = (0..2 * choke_frames).map(|_| kit.process()).collect();
            let energy = |window: &[f32]| {
                window.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / window.len() as f64
            };
            let quarter = choke_frames / 4;
            let start = energy(&after[..quarter]);
            let end = energy(&after[2 * quarter..3 * quarter]);
            assert!(
                energy(&after[quarter..2 * quarter]) > 0.0,
                "{drum:?} at {at} faded too fast"
            );
            assert!(start > 0.0, "{drum:?} at {at} cut at once");
            assert!(end < 0.5 * start, "{drum:?} at {at}: {end} vs {start}");
            assert!(
                start <= energy(&before[at.saturating_sub(quarter)..]) * 4.0,
                "{drum:?} at {at} steps up at the choke"
            );
            assert!(
                after[choke_frames + 1..].iter().all(|x| *x == 0.0),
                "{drum:?} at {at}"
            );
            assert!(!kit.is_active(), "{drum:?} at {at}");
        }
    }
}

#[test]
fn a_click_longer_than_the_decay_still_finishes() {
    let mut kit = Kit::new(RATE, 1).unwrap();
    kit.set(Drum::Kick, settings(2.0, 1.0));
    kit.trigger(Drum::Kick, 1.0);
    let samples: Vec<f32> = (0..480).map(|_| kit.process()).collect();
    let click_frames = (5.0 * RATE / 1000.0) as usize;
    assert!(samples[100..click_frames - 20].iter().any(|x| *x != 0.0));
    assert!(samples[click_frames + 1..].iter().all(|x| *x == 0.0));
}
