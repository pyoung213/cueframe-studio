use super::*;
use crate::fft;

const RATES_HZ: [f32; 3] = [44_100.0, 48_000.0, 96_000.0];

fn settings(model: Model) -> Settings {
    Settings {
        model,
        hardness: 1.0,
        position: 0.0,
        decay_s: 8.0,
        damping: 0.0,
        ..Settings::default()
    }
}

fn render(rate_hz: f32, key: u8, settings: &Settings, frames: usize) -> (ModalVoice, Vec<f64>) {
    let mut voice = ModalVoice::new(rate_hz).unwrap();
    voice.strike(key, 1.0, settings);
    let signal = (0..frames).map(|_| voice.process()).collect();
    (voice, signal)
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

#[test]
fn every_mode_rings_within_one_cent_of_its_table_frequency() {
    for rate_hz in RATES_HZ {
        let rate = f64::from(rate_hz);
        let window = (0.25 * rate) as usize;
        for model in Model::ALL {
            for key in [48, 60, 72] {
                let (voice, signal) = render(rate_hz, key, &settings(model), 300 + 2 * window);
                let mut checked = 0;
                for mode in voice.modes().iter().filter(|mode| mode.frequency_hz > 0.0) {
                    let hz = measured_hz(&signal, rate, 300, window, mode.frequency_hz);
                    let error = cents(hz, mode.frequency_hz);
                    assert!(
                        error.abs() <= 1.0,
                        "{model:?} key {key} at {rate_hz}: {error} cents"
                    );
                    checked += 1;
                }
                assert!(checked >= 3, "{model:?} key {key}");
            }
        }
    }
}

#[test]
fn table_frequencies_follow_the_published_ratios() {
    let ratios = |model: Model| -> Vec<f64> {
        model
            .modes()
            .iter()
            .map(|mode| mode.ratio.value())
            .collect()
    };
    let bar = ratios(Model::UniformBar);
    for (ratio, published) in bar.iter().zip([1.0, 2.756, 5.404, 8.933, 13.344, 18.638]) {
        assert!(
            (ratio / published - 1.0).abs() < 2e-4,
            "{ratio} vs {published}"
        );
    }
    let chime = ratios(Model::TubularBell);
    assert!((chime[3] - 2.0).abs() < 1e-12);
    assert!((chime[4] / chime[3] - 1.494).abs() < 1e-3);
    assert!((chime[5] / chime[3] - 2.086).abs() < 1e-3);
    let glass = ratios(Model::Glass);
    for (ratio, published) in glass.iter().zip([1.0, 2.828, 5.423, 8.771, 12.867, 17.709]) {
        assert!(
            (ratio / published - 1.0).abs() < 2e-4,
            "{ratio} vs {published}"
        );
    }
    assert_eq!(ratios(Model::Marimba), [1.0, 4.0, 9.2]);
    assert_eq!(ratios(Model::Vibraphone), [1.0, 4.0, 10.0]);
    assert_eq!(
        ratios(Model::ChurchBell),
        [0.5, 1.0, 1.2, 1.5, 2.0, 2.5, 2.667, 3.0, 4.0]
    );
}

#[test]
fn beam_roots_solve_the_free_free_frequency_equation() {
    for root in BEAM_ROOTS {
        let residual = (root.cos() * root.cosh() - 1.0) / root.cosh();
        assert!(residual.abs() < 1e-14, "{root}: {residual}");
    }
}

fn measured_t60_s(signal: &[f64], rate: f64, start: usize, gap: usize, hz: f64) -> f64 {
    let window = (0.25 * rate) as usize;
    let cycles = hz / rate;
    let first = magnitude(projection(signal, start, window, cycles));
    let second = magnitude(projection(signal, start + gap, window, cycles));
    60.0 * gap as f64 / rate / (20.0 * (first / second).log10())
}

#[test]
fn every_mode_decays_sixty_decibels_in_its_table_time_within_one_percent() {
    for rate_hz in [44_100.0, 96_000.0] {
        let rate = f64::from(rate_hz);
        for model in Model::ALL {
            let shaped = Settings {
                decay_s: 1.5,
                damping: 0.6,
                ..settings(model)
            };
            let probe = render(rate_hz, 60, &shaped, 1).0;
            let longest_gap = probe
                .modes()
                .iter()
                .map(|mode| (mode.decay_s * rate / 4.0) as usize)
                .max()
                .unwrap();
            let frames = 300 + longest_gap + (0.25 * rate) as usize;
            let (voice, signal) = render(rate_hz, 60, &shaped, frames);
            for mode in voice.modes().iter().filter(|mode| mode.frequency_hz > 0.0) {
                let gap = (mode.decay_s * rate / 4.0) as usize;
                let t60 = measured_t60_s(&signal, rate, 300, gap, mode.frequency_hz);
                let error = t60 / mode.decay_s - 1.0;
                assert!(
                    error.abs() <= 0.01,
                    "{model:?} {mode:?} at {rate_hz}: {t60}"
                );
            }
        }
    }
}

#[test]
fn damping_shortens_upper_modes_and_release_caps_every_mode() {
    let mut voice = ModalVoice::new(48_000.0).unwrap();
    let damped = Settings {
        damping: 1.0,
        ..settings(Model::UniformBar)
    };
    voice.strike(60, 1.0, &damped);
    let modes = voice.modes().to_vec();
    for pair in modes.windows(2) {
        assert!(pair[1].decay_s < pair[0].decay_s);
    }
    let expected = 8.0 * 0.6 / modes[1].frequency_hz * modes[0].frequency_hz;
    assert!((modes[1].decay_s / expected - 1.0).abs() < 1e-12);
    voice.release(&Settings {
        release_s: 0.1,
        ..damped
    });
    assert!(
        voice
            .modes()
            .iter()
            .all(|mode| mode.decay_s <= f64::from(0.1_f32))
    );
}

fn spectral_centroid_hz(signal: &[f64], rate: f64) -> f64 {
    let size = signal.len().next_power_of_two();
    let mut re = vec![0.0; size];
    let mut im = vec![0.0; size];
    re[..signal.len()].copy_from_slice(signal);
    fft::transform(&mut re, &mut im, false);
    let (weighted, total) = (1..size / 2).fold((0.0, 0.0), |(weighted, total), k| {
        let power = re[k] * re[k] + im[k] * im[k];
        (weighted + power * k as f64, total + power)
    });
    weighted / total * rate / size as f64
}

#[test]
fn a_harder_mallet_raises_the_spectral_centroid() {
    let rate = 48_000.0;
    for model in Model::ALL {
        let centroids: Vec<f64> = [0.0, 0.25, 0.5, 0.75, 1.0]
            .into_iter()
            .map(|hardness| {
                let struck = Settings {
                    hardness,
                    position: 0.0,
                    decay_s: 1.0,
                    ..settings(model)
                };
                spectral_centroid_hz(&render(rate as f32, 64, &struck, 2048).1, rate)
            })
            .collect();
        for pair in centroids.windows(2) {
            assert!(pair[1] > pair[0], "{model:?}: {centroids:?}");
        }
        assert!(
            centroids[4] > 1.2 * centroids[0],
            "{model:?}: {centroids:?}"
        );
    }
}

#[test]
fn the_mallet_is_a_unit_area_raised_cosine_as_long_as_the_contact_time() {
    let rate_hz = 48_000.0;
    for (hardness, samples) in [(0.0, 144), (1.0, 10)] {
        let struck = Settings {
            hardness,
            ..Settings::default()
        };
        let mut voice = ModalVoice::new(rate_hz).unwrap();
        voice.strike(60, 0.5, &struck);
        assert_eq!(voice.pulse_length(), samples);
        let mut mallet = Mallet::default();
        mallet.strike(samples, 0.5);
        let area: f64 = (0..samples).map(|_| mallet.next_force()).sum();
        assert!((area - 0.5).abs() < 1e-12);
        assert_eq!(mallet.next_force(), 0.0);
    }
    let mut mallet = Mallet::default();
    mallet.strike(0, 1.0);
    assert_eq!(mallet.length(), 1);
    assert_eq!(mallet.next_force(), 2.0);
    mallet.strike(8, 1.0);
    mallet.stop();
    assert_eq!(mallet.next_force(), 0.0);
}

fn node(root: f64, low: f64, high: f64) -> f64 {
    let (mut low, mut high) = (low, high);
    for _ in 0..80 {
        let middle = 0.5 * (low + high);
        if beam_shape(root, low).signum() == beam_shape(root, middle).signum() {
            low = middle;
        } else {
            high = middle;
        }
    }
    0.5 * (low + high)
}

fn mode_levels_db(position: f32) -> Vec<f64> {
    let rate = 48_000.0;
    let struck = Settings {
        position,
        ..settings(Model::UniformBar)
    };
    let window = 12_000;
    let (voice, signal) = render(rate as f32, 57, &struck, 300 + window);
    voice
        .modes()
        .iter()
        .map(|mode| {
            let level = magnitude(projection(&signal, 300, window, mode.frequency_hz / rate));
            20.0 * level.log10()
        })
        .collect()
}

#[test]
fn striking_a_node_suppresses_the_modes_that_have_a_node_there() {
    let first_node = node(BEAM_ROOTS[0], 0.2, 0.25);
    let second_node = node(BEAM_ROOTS[1], 0.1, 0.15);
    assert!((first_node - 0.224).abs() < 5e-4, "{first_node}");
    assert!((second_node - 0.132).abs() < 5e-4, "{second_node}");
    let end = mode_levels_db(0.0);
    let at_first = mode_levels_db(first_node as f32);
    let centre = mode_levels_db(0.5);
    let at_second = mode_levels_db(second_node as f32);
    assert!(end[0] - at_first[0] > 60.0, "{end:?} {at_first:?}");
    assert!(end[1] - at_second[1] > 60.0, "{end:?} {at_second:?}");
    for odd in [1, 3, 5] {
        assert!(end[odd] - centre[odd] > 60.0, "{end:?} {centre:?}");
    }
    for even in [0, 2, 4] {
        assert!(end[even] - centre[even] < 12.0, "{end:?} {centre:?}");
    }
    assert!(end[1] - at_first[1] < 12.0);
}

#[test]
fn shells_ignore_the_strike_position() {
    for model in [Model::ChurchBell, Model::Glass] {
        let levels = |position| {
            render(
                48_000.0,
                60,
                &Settings {
                    position,
                    ..settings(model)
                },
                1,
            )
            .0
            .modes()
            .to_vec()
        };
        assert_eq!(levels(0.0), levels(0.37));
    }
}

#[test]
fn modes_above_the_band_limit_or_below_twenty_hertz_are_dropped() {
    for rate_hz in RATES_HZ {
        let rate = f64::from(rate_hz);
        for model in Model::ALL {
            for key in [0, 24, 108, 127] {
                let voice = render(rate_hz, key, &settings(model), 1).0;
                for mode in voice.modes() {
                    let inside =
                        (MIN_MODE_HZ..=MAX_MODE_FRACTION * rate).contains(&mode.frequency_hz);
                    assert!(inside || *mode == voice::ModeDesign::default());
                }
            }
        }
    }
}

fn hostile(step: usize) -> Settings {
    let wild = [
        f32::NAN,
        f32::INFINITY,
        -f32::INFINITY,
        -3.0,
        1e9,
        0.0,
        0.5,
        1.0,
    ];
    let pick = |offset: usize| wild[(step + offset) % wild.len()];
    Settings {
        model: Model::from_index(step),
        hardness: pick(0),
        position: pick(1),
        decay_s: pick(2),
        damping: pick(3),
        release_s: pick(4),
        tube: pick(5),
        tremolo_rate_hz: pick(6),
        tremolo_depth: pick(7),
    }
}

#[test]
fn hostile_settings_and_notes_stay_finite_and_bounded_at_every_rate() {
    for rate_hz in [MIN_RATE_HZ, 44_100.0, 192_000.0, MAX_RATE_HZ] {
        let mut synth = Synth::<4>::new(rate_hz).unwrap();
        for step in 0..48 {
            synth.set(hostile(step));
            let key = ((step * 37) % 128) as u8;
            let velocity = [f32::NAN, 2.0, -1.0, 1.0, 0.3, f32::INFINITY][step % 6];
            synth.note_on(Note { channel: 0, key }, velocity);
            if step % 5 == 0 {
                synth.set_sustain(step % 10 == 0);
            }
            for _ in 0..400 {
                let sample = synth.process();
                assert!(sample.is_finite() && sample.abs() <= 8.0, "{sample}");
            }
        }
    }
}

#[test]
fn two_dry_strikes_stay_under_twice_their_velocity() {
    for model in Model::ALL {
        for (key, velocity) in [(21, 1.0), (60, 0.7), (96, 0.4)] {
            let mut voice = ModalVoice::new(48_000.0).unwrap();
            let struck = Settings {
                hardness: 1.0,
                position: 0.0,
                ..settings(model)
            };
            voice.strike(key, velocity, &struck);
            voice.strike(key, velocity, &struck);
            let peak = (0..48_000)
                .map(|_| voice.process().abs())
                .fold(0.0, f64::max);
            assert!(
                peak <= 2.0 * f64::from(velocity) && peak > 0.0,
                "{model:?} {peak}"
            );
        }
    }
}

fn play(synth: &mut Synth<4>, frames: usize) -> Vec<u32> {
    (0..frames).map(|_| synth.process().to_bits()).collect()
}

#[test]
fn every_render_replays_bit_for_bit_and_reset_restarts_it() {
    let tremolo = Settings {
        model: Model::Vibraphone,
        tube: 0.5,
        tremolo_depth: 0.6,
        ..Settings::default()
    };
    let run = |synth: &mut Synth<4>| {
        synth.note_on(
            Note {
                channel: 0,
                key: 60,
            },
            0.8,
        );
        synth.note_on(
            Note {
                channel: 0,
                key: 67,
            },
            0.5,
        );
        play(synth, 6000)
    };
    let mut first = Synth::<4>::new(48_000.0).unwrap();
    first.set(tremolo);
    let mut second = Synth::<4>::new(48_000.0).unwrap();
    second.set(tremolo);
    let a = run(&mut first);
    assert_eq!(a, run(&mut second));
    first.reset();
    assert_eq!(a, run(&mut first));
}

#[test]
fn tremolo_scales_the_sum_by_a_raised_cosine_gain() {
    let rate = 48_000.0;
    let plain = Settings {
        model: Model::Vibraphone,
        ..Settings::default()
    };
    let wobbled = Settings {
        tremolo_rate_hz: 6.0,
        tremolo_depth: 0.8,
        ..plain
    };
    let mut a = Synth::<2>::new(rate).unwrap();
    a.set(plain);
    let mut b = Synth::<2>::new(rate).unwrap();
    b.set(wobbled);
    a.note_on(
        Note {
            channel: 0,
            key: 65,
        },
        1.0,
    );
    b.note_on(
        Note {
            channel: 0,
            key: 65,
        },
        1.0,
    );
    for n in 0..24_000 {
        let (dry, wet) = (f64::from(a.process()), f64::from(b.process()));
        let gain = 1.0 - 0.8 * 0.5 * (1.0 - (TAU * 6.0 * n as f64 / f64::from(rate)).cos());
        assert!(
            (wet - dry * gain).abs() <= 1e-6,
            "{n}: {wet} vs {}",
            dry * gain
        );
    }
}

#[test]
fn velocity_scales_the_strike_linearly() {
    let loud: Vec<f64> = render(48_000.0, 60, &Settings::default(), 2000).1;
    let mut voice = ModalVoice::new(48_000.0).unwrap();
    voice.strike(60, 0.25, &Settings::default());
    for sample in loud {
        assert!((voice.process() - 0.25 * sample).abs() <= 1e-15);
    }
}

#[test]
fn a_released_note_dies_and_frees_its_voice_unless_sustained() {
    let rate = 48_000.0;
    let short = Settings {
        release_s: 0.05,
        ..Settings::default()
    };
    let mut synth = Synth::<1>::new(rate).unwrap();
    synth.set(short);
    let note = Note {
        channel: 0,
        key: 60,
    };
    synth.set_sustain(true);
    synth.note_on(note, 1.0);
    synth.note_off(note);
    play_mono(&mut synth, 9600);
    assert!(synth.is_active());
    synth.set_sustain(false);
    play_mono(&mut synth, 9600);
    assert!(!synth.is_active());
    assert_eq!(synth.allocator.state(0), VoiceState::Idle);
    assert_eq!(synth.process(), 0.0);
}

fn play_mono<const VOICES: usize>(synth: &mut Synth<VOICES>, frames: usize) {
    for _ in 0..frames {
        synth.process();
    }
}

#[test]
fn restriking_a_ringing_key_adds_to_it_and_a_new_key_starts_clean() {
    let mut voice = ModalVoice::new(48_000.0).unwrap();
    let base = Settings::default();
    voice.strike(60, 1.0, &base);
    let ringing: Vec<f64> = (0..500).map(|_| voice.process()).collect();
    voice.strike(60, 1.0, &base);
    let restruck = voice.process();
    assert!(restruck.abs() > 0.0 && restruck.to_bits() != 0);
    let mut fresh = ModalVoice::new(48_000.0).unwrap();
    fresh.strike(67, 1.0, &base);
    voice.strike(67, 1.0, &base);
    assert!(ringing.iter().any(|sample| *sample != 0.0));
    for _ in 0..2000 {
        assert_eq!(voice.process().to_bits(), fresh.process().to_bits());
    }
}

#[test]
fn a_voice_with_the_tube_on_fades_out_before_it_goes_idle() {
    for (decay_s, release) in [(0.05, false), (30.0, true)] {
        let tubed = Settings {
            model: Model::Vibraphone,
            decay_s,
            release_s: 0.01,
            tube: 1.0,
            ..Settings::default()
        };
        let mut voice = ModalVoice::new(48_000.0).unwrap();
        voice.strike(48, 1.0, &tubed);
        if release {
            voice.release(&tubed);
        }
        let mut last = 0.0_f64;
        while voice.is_active() {
            last = voice.process();
        }
        assert!(last.abs() < 1e-5, "{decay_s}: {last}");
    }
}

#[test]
fn shortening_and_restoring_a_ringing_decay_never_raises_the_level() {
    for key in [24, 36, 60] {
        let long = Settings {
            decay_s: 30.0,
            release_s: 0.01,
            ..Settings::default()
        };
        let mut steady = ModalVoice::new(48_000.0).unwrap();
        let mut damped = ModalVoice::new(48_000.0).unwrap();
        steady.strike(key, 1.0, &long);
        damped.strike(key, 1.0, &long);
        let mut peak = (0.0_f64, 0.0_f64);
        for n in 0..48_000 {
            if n == 4000 {
                damped.release(&long);
            }
            if n == 4020 {
                damped.update(&long);
                damped.strike(key, 1e-9, &long);
            }
            let (a, b) = (steady.process(), damped.process());
            if n > 4020 {
                peak = (peak.0.max(a.abs()), peak.1.max(b.abs()));
            }
        }
        assert!(peak.1 <= peak.0, "key {key}: {peak:?}");
    }
}
