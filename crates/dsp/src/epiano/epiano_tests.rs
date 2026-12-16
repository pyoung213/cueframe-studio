use super::*;

const RATES_HZ: [f32; 3] = [44_100.0, 48_000.0, 96_000.0];

fn linear() -> Settings {
    Settings {
        hardness: 0.0,
        offset: 0.0,
        drive: 0.0,
        thump: 0.0,
        ..Settings::default()
    }
}

fn render(rate_hz: f32, key: u8, velocity: f32, settings: &Settings, frames: usize) -> Vec<f64> {
    let mut voice = EpianoVoice::new(rate_hz);
    voice.strike(key, velocity, settings);
    (0..frames).map(|_| voice.process()).collect()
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

fn measured_hz(signal: &[f64], rate_hz: f64, start: usize, window: usize, expected_hz: f64) -> f64 {
    let cycles = expected_hz / rate_hz;
    let a = projection(signal, start, window, cycles);
    let b = projection(signal, start + window, window, cycles);
    let turned = (b.1 * a.0 - b.0 * a.1).atan2(b.0 * a.0 + b.1 * a.1);
    (cycles + turned / (TAU * window as f64)) * rate_hz
}

fn cents(measured: f64, expected: f64) -> f64 {
    1200.0 * (measured / expected).log2()
}

fn measured_t60_s(signal: &[f64], rate: f64, start: usize, gap: usize, hz: f64) -> f64 {
    let window = ((8.0 * rate / hz) as usize).max((0.05 * rate) as usize);
    let cycles = hz / rate;
    let first = magnitude(projection(signal, start, window, cycles));
    let second = magnitude(projection(signal, start + gap, window, cycles));
    let db_per_s = 20.0 * (first / second).log10() / (gap as f64 / rate);
    60.0 / db_per_s
}

fn centroid_hz(signal: &[f64], rate: f64) -> f64 {
    let len = signal.len();
    let (mut weighted, mut total) = (0.0, 0.0);
    for bin in 1..len / 2 {
        let level = magnitude(projection(signal, 0, len, bin as f64 / len as f64));
        weighted += level * bin as f64 * rate / len as f64;
        total += level;
    }
    weighted / total
}

fn harmonics(signal: &[f64], rate: f64, hz: f64, count: usize) -> Vec<f64> {
    (1..=count)
        .map(|h| magnitude(projection(signal, 0, signal.len(), h as f64 * hz / rate)))
        .collect()
}

#[test]
fn every_key_sounds_within_one_cent_of_equal_temperament() {
    for rate_hz in RATES_HZ {
        let rate = f64::from(rate_hz);
        let window = (0.25 * rate) as usize;
        for key in (21..=108).step_by(3) {
            let expected = note_hz(key);
            let signal = render(rate_hz, key, 1.0, &linear(), window / 2 + 2 * window);
            let error = cents(
                measured_hz(&signal, rate, window / 2, window, expected),
                expected,
            );
            assert!(error.abs() <= 1.0, "key {key} at {rate_hz}: {error} cents");
        }
    }
}

#[test]
fn tine_partials_follow_the_cantilever_roots() {
    let ratios: Vec<f64> = TINE.iter().map(|mode| mode.ratio.value()).collect();
    for (ratio, published) in ratios.iter().zip([1.0, 6.267, 17.548, 34.386]) {
        assert!((ratio / published - 1.0).abs() < 1e-4, "{ratio}");
    }
    for root in crate::modal::CANTILEVER_ROOTS {
        let residual = (root.cos() * root.cosh() + 1.0) / root.cosh();
        assert!(residual.abs() < 1e-14, "{root}: {residual}");
    }
    let mut voice = EpianoVoice::new(48_000.0);
    voice.strike(48, 1.0, &linear());
    let hz = note_hz(48);
    for (mode, ratio) in voice.modes().iter().zip(&ratios) {
        assert_eq!(mode.frequency_hz, hz * ratio);
    }
    assert_eq!(voice.modes()[TINE.len()].frequency_hz, hz);
}

#[test]
fn the_tone_bar_decay_follows_the_note_law() {
    let rate_hz = 48_000.0;
    let rate = f64::from(rate_hz);
    let settings = Settings {
        tone_bar: 1.0,
        ..linear()
    };
    let mut previous = f64::INFINITY;
    for key in [36, 48, 60, 72, 84] {
        let hz = note_hz(key);
        let expected = settings.decay_s() * (hz / note_hz(60)).powf(-0.5);
        let start = (0.3 * expected * rate) as usize;
        let gap = (0.3 * expected * rate) as usize;
        let signal = render(rate_hz, key, 1.0, &settings, start + gap + rate as usize);
        let measured = measured_t60_s(&signal, rate, start, gap, hz);
        assert!(
            (measured / expected - 1.0).abs() < 0.02,
            "key {key}: {measured} s vs {expected} s"
        );
        assert!(measured < previous, "key {key}");
        previous = measured;
    }
}

#[test]
fn designed_decays_scale_from_the_bar_law_and_clamp() {
    let settings = Settings {
        decay_s: 30.0,
        ..Settings::default()
    };
    let mut voice = EpianoVoice::new(48_000.0);
    voice.strike(21, 1.0, &settings);
    let bar = settings.bar_decay_s(note_hz(21));
    assert!(bar > MAX_DECAY_S.into());
    assert_eq!(voice.modes()[TINE.len()].decay_s, bar.min(60.0));
    for (mode, table) in voice.modes().iter().zip(TINE) {
        assert_eq!(mode.decay_s, (bar * table.decay).clamp(0.005, 60.0));
    }
}

fn centroid_rise(settings: &Settings, key: u8) -> f64 {
    let rate_hz = 48_000.0;
    let mut previous = 0.0;
    let mut first = 0.0;
    for step in 1..=5 {
        let velocity = 0.2 * step as f32;
        let signal = render(rate_hz, key, velocity, settings, 4096);
        let centroid = centroid_hz(&signal, f64::from(rate_hz));
        assert!(centroid > previous, "key {key} velocity {velocity}");
        if step == 1 {
            first = centroid;
        }
        previous = centroid;
    }
    previous / first
}

#[test]
fn brightness_rises_with_velocity() {
    for key in [36, 48, 60, 72, 84] {
        let rise = centroid_rise(&Settings::default(), key);
        assert!(rise > 1.15, "key {key}: {rise}");
    }
}

#[test]
fn a_harder_strike_alone_brightens_through_a_linear_pickup() {
    let settings = Settings {
        hardness: 1.0,
        ..linear()
    };
    for key in [36, 48, 60, 72, 84] {
        let rise = centroid_rise(&settings, key);
        assert!(rise > 1.3, "key {key}: {rise}");
    }
}

#[test]
fn hammer_contact_follows_the_felt_power_law() {
    let settings = Settings::default();
    assert!((CONTACT_EXPONENT - 3.0 / 7.0).abs() < 1e-15);
    let full = settings.contact_periods(1.0);
    for velocity in [0.3, 0.5, 0.8] {
        let ratio = settings.contact_periods(velocity) / full;
        assert!(
            (ratio - velocity.powf(-3.0 / 7.0)).abs() < 1e-12,
            "{velocity}"
        );
    }
    let hard = Settings {
        hardness: 1.0,
        ..settings
    };
    let soft = Settings {
        hardness: 0.0,
        ..settings
    };
    assert!((hard.contact_periods(1.0) - HARD_CONTACT_PERIODS).abs() < 1e-15);
    assert!((soft.contact_periods(1.0) - SOFT_CONTACT_PERIODS).abs() < 1e-15);
    assert_eq!(soft.contact_periods(1e-6), MAX_CONTACT_PERIODS);
    let mut voice = EpianoVoice::new(48_000.0);
    voice.strike(60, 1.0, &soft);
    let expected = (SOFT_CONTACT_PERIODS / note_hz(60) * 48_000.0 + 0.5).floor() as usize;
    assert_eq!(voice.contact_samples(), expected);
    voice.strike(21, 0.01, &soft);
    assert_eq!(
        voice.contact_samples(),
        (MAX_CONTACT_S * 48_000.0).round() as usize
    );
}

fn even_to_odd_db(offset: f32) -> (f64, Vec<f64>) {
    let rate = 48_000.0;
    let hz = 220.0;
    let settings = Settings {
        offset,
        drive: 0.3,
        ..Settings::default()
    };
    let mut pickup = Pickup::default();
    pickup.set(&settings, hz, rate);
    let signal: Vec<f64> = (0..24_000)
        .map(|n| pickup.process(0.5 * (TAU * hz * n as f64 / rate).sin()))
        .collect();
    let levels = harmonics(&signal[4800..], rate, hz, 6);
    let even: f64 = [1, 3, 5].iter().map(|&h| levels[h] * levels[h]).sum();
    let odd: f64 = [0, 2, 4].iter().map(|&h| levels[h] * levels[h]).sum();
    (10.0 * (even / odd).log10(), levels)
}

#[test]
fn pickup_offset_raises_the_even_harmonics() {
    let (centred, levels) = even_to_odd_db(0.0);
    assert!(centred < -35.0, "{centred} dB");
    assert!(levels[1] < 0.02 * levels[0]);
    let mut previous = centred;
    for step in 1..=4 {
        let (ratio, _) = even_to_odd_db(0.25 * step as f32);
        assert!(
            ratio > previous + 5.0,
            "offset {}: {ratio} dB",
            0.25 * step as f32
        );
        previous = ratio;
    }
    assert!(previous > centred + 35.0, "{centred} → {previous} dB");
}

#[test]
fn the_pickup_has_unit_small_signal_gain_at_the_inflection() {
    let rate = 48_000.0;
    let hz = 440.0;
    let settings = Settings {
        offset: 0.0,
        drive: 0.0,
        ..Settings::default()
    };
    assert_eq!(settings.rest(), INFLECTION);
    let mut pickup = Pickup::default();
    pickup.set(&settings, hz, rate);
    let amplitude = 1e-3;
    let signal: Vec<f64> = (0..9600)
        .map(|n| pickup.process(amplitude * (TAU * hz * n as f64 / rate).sin()))
        .collect();
    let peak = signal[100..].iter().fold(0.0_f64, |m, y| m.max(y.abs()));
    assert!(
        (peak / amplitude - 1.0).abs() < 1e-3,
        "{}",
        peak / amplitude
    );
    let slope = 2.0 * INFLECTION / (1.0 + INFLECTION * INFLECTION).powi(2);
    assert!((slope - PEAK_SLOPE).abs() < 1e-15);
}

fn released(rate_hz: f32, settings: &Settings, hold: usize, after: usize) -> Vec<f64> {
    let mut voice = EpianoVoice::new(rate_hz);
    voice.strike(48, 1.0, settings);
    let mut signal: Vec<f64> = (0..hold).map(|_| voice.process()).collect();
    voice.release(settings);
    signal.extend((0..after).map(|_| voice.process()));
    signal
}

#[test]
fn the_damper_sets_the_release_decay() {
    for rate_hz in [44_100.0, 96_000.0] {
        let rate = f64::from(rate_hz);
        for damper_s in [0.1, 0.4] {
            let settings = Settings {
                damper_s,
                ..linear()
            };
            let hold = (0.5 * rate) as usize;
            let signal = released(rate_hz, &settings, hold, (0.5 * rate) as usize);
            let gap = (0.1 * rate) as usize;
            let measured = measured_t60_s(&signal, rate, hold + 200, gap, note_hz(48));
            let expected = f64::from(damper_s);
            assert!(
                (measured / expected - 1.0).abs() < 0.03,
                "{damper_s} s at {rate_hz}: {measured} s"
            );
        }
    }
}

#[test]
fn the_damper_thumps_and_the_voice_falls_silent() {
    let rate_hz = 48_000.0;
    let hold = 24_000;
    let quiet = Settings {
        thump: 0.0,
        damper_s: 0.05,
        ..Settings::default()
    };
    let loud = Settings {
        thump: 1.0,
        ..quiet
    };
    let energy =
        |signal: &[f64]| -> f64 { signal[hold..hold + 2400].iter().map(|y| y * y).sum::<f64>() };
    let without = released(rate_hz, &quiet, hold, 24_000);
    let with = released(rate_hz, &loud, hold, 24_000);
    assert_eq!(without[..hold], with[..hold]);
    let added: Vec<f64> = with.iter().zip(&without).map(|(a, b)| a - b).collect();
    assert!(
        energy(&added) > 0.04 * energy(&without),
        "{}",
        energy(&added) / energy(&without)
    );
    let mut voice = EpianoVoice::new(rate_hz);
    voice.strike(48, 1.0, &loud);
    for _ in 0..hold {
        voice.process();
    }
    voice.release(&loud);
    assert!(voice.damper_samples() > 0);
    for _ in 0..48_000 {
        voice.process();
    }
    assert!(!voice.is_active());
}

#[test]
fn sustain_holds_and_then_damps() {
    let mut synth = Synth::<4>::new(48_000.0).unwrap();
    synth.set(Settings {
        damper_s: 0.02,
        ..Settings::default()
    });
    let note = Note {
        channel: 0,
        key: 60,
    };
    synth.set_sustain(true);
    synth.note_on(note, 1.0);
    synth.note_off(note);
    for _ in 0..24_000 {
        synth.process();
    }
    assert!(synth.is_active());
    synth.set_sustain(false);
    for _ in 0..12_000 {
        synth.process();
    }
    assert!(!synth.is_active());
}

#[test]
fn tremolo_pans_with_a_constant_sum() {
    let notes = |synth: &mut Synth<4>| {
        for (key, velocity) in [(48, 1.0), (55, 0.8), (64, 0.6)] {
            synth.note_on(Note { channel: 0, key }, velocity);
        }
    };
    let mut dry = Synth::<4>::new(48_000.0).unwrap();
    let mut panned = Synth::<4>::new(48_000.0).unwrap();
    panned.set(Settings {
        tremolo_depth: 1.0,
        tremolo_rate_hz: 5.0,
        ..Settings::default()
    });
    notes(&mut dry);
    notes(&mut panned);
    let mut swing = 0.0_f64;
    for _ in 0..24_000 {
        let [left, right] = panned.process();
        let [mono, other] = dry.process();
        assert_eq!(mono, other);
        assert!((f64::from(left) + f64::from(right) - f64::from(mono)).abs() < 1e-6);
        if mono.abs() > 0.05 {
            swing = swing.max(f64::from((left - right).abs() / mono.abs()));
        }
    }
    assert!(swing > 0.99, "{swing}");
}

#[test]
fn moving_the_pickup_mid_note_joins_the_new_curve_without_a_flux_step() {
    let rate_hz = 48_000.0;
    let settings = Settings::default();
    let moved = Settings {
        offset: 1.0,
        drive: 1.0,
        ..settings
    };
    let mut voice = EpianoVoice::new(rate_hz);
    let mut twin = EpianoVoice::new(rate_hz);
    voice.strike(57, 1.0, &settings);
    twin.strike(57, 1.0, &moved);
    for _ in 0..4800 {
        voice.process();
        twin.process();
    }
    voice.update(&moved);
    for _ in 0..2400 {
        assert_eq!(voice.process(), twin.process());
    }
}

#[test]
fn keys_whose_fundamental_is_out_of_range_are_silent_and_free_their_voice() {
    for (rate_hz, key) in [(48_000.0, 10), (48_000.0, 15), (8_000.0, 110)] {
        let mut voice = EpianoVoice::new(rate_hz);
        voice.strike(key, 1.0, &Settings::default());
        for _ in 0..500 {
            assert_eq!(voice.process(), 0.0);
        }
        assert!(!voice.is_active(), "key {key} at {rate_hz}");
    }
}

fn chords(rate_hz: f32, settings: Settings) -> Vec<[f32; 2]> {
    let mut synth = Synth::<16>::new(rate_hz).unwrap();
    synth.set(settings);
    let mut out = Vec::new();
    for step in 0..48 {
        for key in [21_u8, 33, 45, 57, 64, 69, 76, 88, 96, 108, 0, 127] {
            synth.note_on(
                Note {
                    channel: 0,
                    key: key.saturating_add(step as u8 % 5),
                },
                1.0,
            );
        }
        if step % 3 == 0 {
            synth.release_all();
        }
        out.extend((0..200).map(|_| synth.process()));
    }
    out
}

#[test]
fn hostile_settings_and_full_chords_stay_bounded() {
    let hostile = Settings {
        hardness: f32::NAN,
        decay_s: f32::INFINITY,
        tone_bar: 9.0,
        offset: -3.0,
        drive: 1e9,
        damper_s: f32::NEG_INFINITY,
        thump: 5.0,
        tremolo_rate_hz: 1e9,
        tremolo_depth: f32::NAN,
    };
    let loud = Settings {
        hardness: 1.0,
        offset: 1.0,
        drive: 1.0,
        tone_bar: 1.0,
        thump: 1.0,
        tremolo_depth: 1.0,
        ..Settings::default()
    };
    for rate_hz in [8_000.0, 44_100.0, 768_000.0] {
        for settings in [hostile, loud] {
            for [left, right] in chords(rate_hz, settings) {
                assert!(left.is_finite() && right.is_finite());
                assert!(left.abs() < 16.0 && right.abs() < 16.0, "{left} {right}");
            }
        }
    }
    assert!(Synth::<4>::new(7_999.0).is_none());
    assert!(Synth::<4>::new(f32::NAN).is_none());
}

#[test]
fn a_replay_and_a_reset_are_bit_exact() {
    let settings = Settings {
        tremolo_depth: 0.7,
        ..Settings::default()
    };
    let run = |synth: &mut Synth<8>| -> Vec<[f32; 2]> {
        synth.set(settings);
        let mut out = Vec::new();
        for (step, key) in [60_u8, 64, 67, 60, 72, 48].into_iter().enumerate() {
            synth.note_on(Note { channel: 0, key }, 0.3 + 0.1 * step as f32);
            out.extend((0..1000).map(|_| synth.process()));
            synth.note_off(Note { channel: 0, key });
        }
        out
    };
    let mut first = Synth::<8>::new(48_000.0).unwrap();
    let mut second = Synth::<8>::new(48_000.0).unwrap();
    let a = run(&mut first);
    assert_eq!(a, run(&mut second));
    first.reset();
    assert!(!first.is_active());
    assert_eq!(a, run(&mut first));
}

#[test]
fn level_grows_with_velocity_and_a_chord_is_a_sum() {
    let rate_hz = 48_000.0;
    let soft = render(rate_hz, 60, 0.25, &linear(), 4800);
    let hard = render(rate_hz, 60, 1.0, &linear(), 4800);
    let peak = |signal: &[f64]| signal.iter().fold(0.0_f64, |m, y| m.max(y.abs()));
    let ratio = peak(&hard) / peak(&soft);
    assert!(ratio > 4.0, "{ratio}");
    let mut synth = Synth::<4>::new(rate_hz).unwrap();
    synth.set(linear());
    synth.note_on(
        Note {
            channel: 0,
            key: 60,
        },
        1.0,
    );
    synth.note_on(
        Note {
            channel: 0,
            key: 64,
        },
        0.25,
    );
    let other = render(rate_hz, 64, 0.25, &linear(), 4800);
    for (n, sample) in (0..4800).map(|_| synth.process()).enumerate() {
        assert!((f64::from(sample[0]) - (hard[n] + other[n])).abs() < 1e-6);
    }
}

#[test]
fn non_positive_velocities_release_and_out_of_range_keys_are_silent() {
    let mut synth = Synth::<4>::new(48_000.0).unwrap();
    synth.note_on(
        Note {
            channel: 0,
            key: 60,
        },
        1.0,
    );
    synth.note_on(
        Note {
            channel: 0,
            key: 60,
        },
        0.0,
    );
    assert!(synth.voice(0).unwrap().modes()[0].decay_s <= 0.12 + 1e-12);
    let mut high = Synth::<4>::new(8_000.0).unwrap();
    high.note_on(
        Note {
            channel: 0,
            key: 127,
        },
        1.0,
    );
    for _ in 0..1000 {
        assert_eq!(high.process(), [0.0, 0.0]);
    }
}
