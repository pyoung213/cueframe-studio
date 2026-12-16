use super::*;

const RATE_HZ: f32 = 48_000.0;

#[test]
fn mono_plays_the_last_note_and_returns_to_held_ones() {
    let mut mono = MonoVoice::new(true, Glide::Off);
    assert_eq!(
        mono.note_on(60, 0.7),
        MonoAction::Trigger {
            key: 60,
            velocity: 0.7
        }
    );
    assert_eq!(mono.note_on(64, 0.2), MonoAction::Legato { key: 64 });
    assert_eq!(mono.note_on(67, 0.2), MonoAction::Legato { key: 67 });
    assert_eq!(mono.note_off(64), MonoAction::None);
    assert_eq!(mono.note_off(67), MonoAction::Legato { key: 60 });
    assert_eq!(mono.next_pitch_semitones(), 60.0);
    assert_eq!(mono.note_off(60), MonoAction::Release);
    assert_eq!(mono.current_key(), None);
    let mut retriggering = MonoVoice::new(false, Glide::Off);
    retriggering.note_on(60, 0.7);
    assert_eq!(
        retriggering.note_on(62, 0.4),
        MonoAction::Trigger {
            key: 62,
            velocity: 0.4
        }
    );
    assert_eq!(
        retriggering.note_off(62),
        MonoAction::Trigger {
            key: 60,
            velocity: 0.7
        }
    );
}

#[test]
fn glide_reaches_the_target_in_the_set_time() {
    let mut mono = MonoVoice::new(true, Glide::Always);
    mono.set_glide(Glide::Always, 10.0, RATE_HZ);
    mono.note_on(60, 1.0);
    assert_eq!(mono.next_pitch_semitones(), 60.0);
    mono.note_off(60);
    mono.note_on(72, 1.0);
    let path: Vec<f32> = (0..480).map(|_| mono.next_pitch_semitones()).collect();
    assert!((path[239] - 66.0).abs() < 1e-3, "{}", path[239]);
    assert!(path.windows(2).all(|pair| pair[1] >= pair[0]));
    assert_eq!(path[479], 72.0);
    assert_eq!(mono.next_pitch_semitones(), 72.0);
}

#[test]
fn legato_glide_only_slides_between_overlapping_notes() {
    let mut mono = MonoVoice::new(false, Glide::Legato);
    mono.set_glide(Glide::Legato, 5.0, RATE_HZ);
    mono.note_on(60, 1.0);
    mono.note_off(60);
    mono.note_on(67, 1.0);
    assert_eq!(mono.next_pitch_semitones(), 67.0);
    mono.note_on(55, 1.0);
    assert!(mono.next_pitch_semitones() > 55.0);
    mono.set_glide(Glide::Legato, f32::NAN, RATE_HZ);
    mono.note_on(48, 1.0);
    assert_eq!(mono.next_pitch_semitones(), 48.0);
}

#[test]
fn mono_sustain_holds_the_last_note_and_the_stack_drops_its_oldest_key() {
    let mut mono = MonoVoice::new(true, Glide::Off);
    mono.set_sustain(true);
    mono.note_on(60, 1.0);
    assert_eq!(mono.note_off(60), MonoAction::None);
    assert_eq!(mono.set_sustain(false), MonoAction::Release);
    for key in 0..=NOTE_STACK as u8 {
        mono.note_on(key, 1.0);
    }
    assert_eq!(mono.note_off(0), MonoAction::None);
    for key in (2..=NOTE_STACK as u8).rev() {
        mono.note_off(key);
    }
    assert_eq!(mono.current_key(), Some(1));
    assert_eq!(mono.release_all(), MonoAction::Release);
    assert_eq!(mono.release_all(), MonoAction::None);
}

#[test]
fn slow_glides_stay_on_their_line_and_never_overshoot() {
    for (from, to, time_ms, rate_hz) in [
        (60, 61, 2000.0, 96_000.0),
        (60, 72, 10_000.0, 48_000.0),
        (100, 101, 5000.0, 48_000.0),
    ] {
        let mut mono = MonoVoice::new(true, Glide::Always);
        mono.set_glide(Glide::Always, time_ms, rate_hz);
        mono.note_on(from, 1.0);
        mono.note_off(from);
        mono.note_on(to, 1.0);
        let samples = (time_ms * rate_hz / 1000.0) as usize;
        let mut previous = f32::from(from);
        for index in 1..=samples {
            let pitch = mono.next_pitch_semitones();
            let expected = f64::from(from) + f64::from(to - from) * index as f64 / samples as f64;
            assert!(
                (f64::from(pitch) - expected).abs() < 1e-4,
                "{from}->{to} sample {index}: {pitch}"
            );
            assert!(pitch >= previous && pitch <= f32::from(to));
            previous = pitch;
        }
        assert_eq!(previous, f32::from(to));
    }
}

#[test]
fn mono_returns_to_a_held_key_with_its_own_velocity_and_infinite_glide_never_arrives() {
    let mut mono = MonoVoice::new(false, Glide::Off);
    mono.note_on(60, 0.9);
    mono.note_on(64, 0.2);
    assert_eq!(
        mono.note_off(64),
        MonoAction::Trigger {
            key: 60,
            velocity: 0.9
        }
    );
    let mut endless = MonoVoice::new(true, Glide::Always);
    endless.set_glide(Glide::Always, f32::INFINITY, RATE_HZ);
    endless.note_on(60, 1.0);
    endless.note_on(72, 1.0);
    let pitch = (0..48_000)
        .map(|_| endless.next_pitch_semitones())
        .last()
        .unwrap();
    assert!(pitch > 60.0 && pitch < 60.01, "{pitch}");
}
