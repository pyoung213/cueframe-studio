use super::*;

const RATE: f32 = 48_000.0;

fn noise(frames: usize, amplitude: f32) -> Vec<Frame> {
    let mut state = 0x1234_5678_u32;
    (0..frames)
        .map(|_| {
            let mut next = || {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state as f32 / u32::MAX as f32 * 2.0 - 1.0) * amplitude
            };
            [next(), next()]
        })
        .collect()
}

fn sine(hz: f32, frames: usize, amplitude: f32) -> Vec<Frame> {
    (0..frames)
        .map(|i| {
            let s = (std::f32::consts::TAU * hz * i as f32 / RATE).sin() * amplitude;
            [s, s]
        })
        .collect()
}

fn rms(frames: &[Frame]) -> f32 {
    (frames.iter().map(|[l, r]| l * l + r * r).sum::<f32>() / (2 * frames.len()) as f32).sqrt()
}

#[test]
fn clean_voice_keeps_hot_input_under_its_ceiling() {
    let mut chain = Chain::new(&ChainSpec::voice_clean(), RATE).unwrap();
    assert!(chain.latency_samples() > 0);
    let input = noise(RATE as usize * 2, 0.99);
    let output = chain.render(&input);
    assert_eq!(output.len(), input.len());
    let ceiling = 10f32.powf(-1.0 / 20.0);
    let peak = output
        .iter()
        .flatten()
        .fold(0f32, |peak, s| peak.max(s.abs()));
    assert!(
        peak <= ceiling + 1e-3,
        "peak {peak} above ceiling {ceiling}"
    );
    assert!(output.iter().flatten().all(|s| s.is_finite()));
}

#[test]
fn silence_stays_silent() {
    let mut chain = Chain::new(&ChainSpec::voice_clean(), RATE).unwrap();
    let output = chain.render(&vec![[0.0; 2]; 4_800]);
    assert!(output.iter().flatten().all(|s| s.abs() < 1e-9));
}

#[test]
fn rumble_is_cut_while_speech_band_passes() {
    let spec = ChainSpec {
        slots: ChainSpec::voice_clean().slots.into_iter().take(2).collect(),
        ..ChainSpec::voice_clean()
    };
    let settle = RATE as usize / 2;
    let level = |hz| {
        let mut chain = Chain::new(&spec, RATE).unwrap();
        rms(&chain.render(&sine(hz, RATE as usize, 0.25))[settle..])
            / rms(&sine(hz, RATE as usize, 0.25))
    };
    assert!(level(30.0) < 0.2, "30 Hz rumble kept at {}", level(30.0));
    assert!(
        level(1_000.0) > 0.8,
        "1 kHz speech reduced to {}",
        level(1_000.0)
    );
}

#[test]
fn render_removes_the_chain_latency() {
    let spec = ChainSpec {
        schema_version: CHAIN_SCHEMA_VERSION,
        id: "limit".into(),
        name: "Limit".into(),
        slots: vec![Effect::Limiter {
            ceiling_db: -1.0,
            input_db: 0.0,
            release_ms: 50.0,
        }],
    };
    let mut chain = Chain::new(&spec, RATE).unwrap();
    let mut input = vec![[0.0; 2]; 2_000];
    input[500] = [0.1, 0.1];
    let output = chain.render(&input);
    let loudest = output
        .iter()
        .enumerate()
        .max_by(|a, b| a.1[0].abs().total_cmp(&b.1[0].abs()))
        .unwrap()
        .0;
    assert_eq!(loudest, 500);
}

#[test]
fn bad_chain_files_name_the_problem() {
    let mut spec: serde_json::Value = serde_json::to_value(ChainSpec::voice_clean()).unwrap();
    spec["slots"][2]["ratio"] = 0.5.into();
    let err = ChainSpec::from_json(&serde_json::to_vec(&spec).unwrap()).unwrap_err();
    assert!(
        matches!(err, ChainError::Invalid { slot: Some(2), .. }),
        "{err}"
    );

    spec["schema_version"] = (CHAIN_SCHEMA_VERSION + 1).into();
    assert_eq!(
        ChainSpec::from_json(&serde_json::to_vec(&spec).unwrap()),
        Err(ChainError::UnsupportedSchema(CHAIN_SCHEMA_VERSION + 1))
    );
    assert!(matches!(
        ChainSpec::from_json(
            br#"{"schema_version":1,"id":"x","name":"X","slots":[{"effect":"flanger"}]}"#
        ),
        Err(ChainError::Json(_))
    ));
    assert!(Chain::new(&ChainSpec::voice_clean(), 0.0).is_err());
}

fn band_level(tone: cueframe_core::Tone, hz: f32) -> f32 {
    let spec = crate::tone::voice_chain(&tone).unwrap();
    let mut chain = Chain::new(&spec, RATE).unwrap();
    let input = sine(hz, RATE as usize, 0.05);
    rms(&chain.render(&input)[RATE as usize / 2..]) / rms(&input)
}

#[test]
fn tone_knobs_move_the_parts_of_the_spectrum_they_name() {
    use cueframe_core::Tone;
    let warm = Tone {
        warmth: 1.0,
        ..Tone::default()
    };
    let thin = Tone {
        warmth: -1.0,
        ..Tone::default()
    };
    assert!(band_level(warm, 150.0) > 1.6 * band_level(thin, 150.0));
    assert!(
        (band_level(warm, 2_000.0) / band_level(thin, 2_000.0) - 1.0).abs() < 0.2,
        "warmth leaves the mids alone"
    );

    let airy = Tone {
        air: 1.0,
        ..Tone::default()
    };
    let dark = Tone {
        air: -1.0,
        ..Tone::default()
    };
    assert!(band_level(airy, 12_000.0) > 1.6 * band_level(dark, 12_000.0));

    let clear = Tone {
        clarity: 1.0,
        ..Tone::default()
    };
    let soft = Tone {
        clarity: -1.0,
        ..Tone::default()
    };
    assert!(band_level(clear, 3_500.0) > 1.6 * band_level(soft, 3_500.0));
}

#[test]
fn evenness_narrows_the_gap_between_loud_and_quiet_speech() {
    use cueframe_core::Tone;
    let spread = |evenness| {
        let mut chain = Chain::new(
            &crate::tone::voice_chain(&Tone {
                evenness,
                ..Tone::default()
            })
            .unwrap(),
            RATE,
        )
        .unwrap();
        let second = RATE as usize;
        let mut input = sine(1_000.0, second, 0.5);
        input.extend(sine(1_000.0, second, 0.05));
        let output = chain.render(&input);
        rms(&output[second / 2..second]) / rms(&output[second + second / 2..])
    };
    assert!(
        spread(1.0) < 0.6 * spread(0.0),
        "{} vs {}",
        spread(1.0),
        spread(0.0)
    );
}

#[test]
fn every_tone_setting_builds_a_valid_chain_and_bad_ones_are_refused() {
    use cueframe_core::Tone;
    for w in [-1.0, 0.0, 1.0] {
        for e in [0.0, 1.0] {
            let tone = Tone {
                warmth: w,
                clarity: -w,
                air: w,
                evenness: e,
            };
            Chain::new(&crate::tone::voice_chain(&tone).unwrap(), RATE).unwrap();
        }
    }
    assert!(
        crate::tone::voice_chain(&Tone {
            warmth: 2.0,
            ..Tone::default()
        })
        .is_err()
    );
}

fn mono_sine(hz: f32, seconds: f32) -> Vec<f32> {
    (0..(RATE * seconds) as usize)
        .map(|i| (std::f32::consts::TAU * hz * i as f32 / RATE).sin() * 0.5)
        .collect()
}

fn frequency(samples: &[f32]) -> f64 {
    let mut estimator = dsp::pitch::PitchEstimator::new(4096).unwrap();
    let middle = samples.len() / 2 - 2048;
    let period = estimator
        .period_frames(&samples[middle..middle + 4096], 20..=2_000)
        .unwrap();
    f64::from(RATE) / period
}

#[test]
fn pitch_shift_moves_the_note_and_keeps_the_length() {
    let input = mono_sine(220.0, 0.6);
    for semitones in [12.0f32, 5.0, -5.0, -12.0] {
        let output = crate::pitch::shift(&input, RATE, semitones).unwrap();
        assert_eq!(output.len(), input.len());
        let expected = 220.0 * 2f64.powf(f64::from(semitones) / 12.0);
        let measured = frequency(&output);
        assert!(
            (measured / expected - 1.0).abs() < 0.01,
            "{semitones}: {measured} Hz, wanted {expected}"
        );
        assert!(output.iter().all(|s| s.is_finite() && s.abs() < 1.0));
    }
    assert_eq!(crate::pitch::shift(&input, RATE, 0.0).unwrap(), input);
    assert!(crate::pitch::shift(&input, RATE, 13.0).is_err());
    assert!(crate::pitch::shift(&input, RATE, f32::NAN).is_err());
}

#[test]
fn every_preset_in_every_order_builds_and_keeps_speech_under_its_ceiling() {
    use cueframe_core::{Effects, Preset, Stage};
    let orders = [
        Stage::ALL.to_vec(),
        vec![
            Stage::Limiter,
            Stage::Compressor,
            Stage::Equalizer,
            Stage::Cleanup,
        ],
        vec![Stage::Equalizer],
        vec![Stage::Compressor, Stage::Limiter],
    ];
    let hot = noise(RATE as usize, 1.5);
    for preset in Preset::ALL {
        for order in &orders {
            let effects = Effects {
                bypassed: Vec::new(),
                devices: cueframe_core::devices::Devices::default(),
                preset,
                order: order.clone(),
            };
            let spec = crate::tone::preset_chain(&effects).unwrap();
            assert_eq!(spec.slots.len(), order.len());
            let out = Chain::new(&spec, RATE).unwrap().render(&hot);
            assert!(out.iter().flatten().all(|s| s.is_finite()));
            if order.last() == Some(&Stage::Limiter) {
                let peak = out.iter().flatten().fold(0f32, |m, s| m.max(s.abs()));
                assert!(peak < 0.95, "{preset:?} {order:?} peaked at {peak}");
            }
        }
    }
    let twice = Effects {
        bypassed: Vec::new(),
        devices: cueframe_core::devices::Devices::default(),
        preset: Preset::Clean,
        order: vec![Stage::Limiter, Stage::Limiter],
    };
    assert!(crate::tone::preset_chain(&twice).is_err());
    let none = Effects {
        bypassed: Vec::new(),
        devices: cueframe_core::devices::Devices::default(),
        preset: Preset::Clean,
        order: vec![],
    };
    assert!(crate::tone::preset_chain(&none).is_err());
}
