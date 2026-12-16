use super::*;

fn silent(_: usize) -> f32 {
    0.0
}

fn n(key: u8) -> Note {
    Note { channel: 0, key }
}

fn keys<const N: usize>(allocator: &VoiceAllocator<N>) -> Vec<Option<u8>> {
    (0..N)
        .map(|voice| allocator.note(voice).map(|note| note.key))
        .collect()
}

fn full(steal: Steal) -> VoiceAllocator<4> {
    let mut allocator = VoiceAllocator::new(steal);
    for key in [64, 60, 72, 67] {
        allocator.note_on(n(key), 0.5, silent);
    }
    allocator
}

#[test]
fn notes_fill_idle_voices_in_order_and_a_repeated_key_reuses_its_voice() {
    let mut allocator = VoiceAllocator::<4>::new(Steal::Oldest);
    for (key, voice) in [(60, 0), (64, 1), (67, 2)] {
        let allocation = allocator.note_on(n(key), 0.8, silent).unwrap();
        assert_eq!(
            allocation,
            Allocation {
                voice,
                stolen: None,
                same_key: false
            }
        );
    }
    let again = allocator.note_on(n(64), 0.3, silent).unwrap();
    assert_eq!(
        again,
        Allocation {
            voice: 1,
            stolen: None,
            same_key: true
        }
    );
    assert_eq!(allocator.velocity(1), 0.3);
    assert_eq!(keys(&allocator), [Some(60), Some(64), Some(67), None]);
    assert_eq!(allocator.state(3), VoiceState::Idle);
    assert!(
        VoiceAllocator::<0>::new(Steal::Oldest)
            .note_on(n(60), 1.0, silent)
            .is_none()
    );
}

#[test]
fn each_steal_policy_picks_its_victim_when_every_voice_is_held() {
    let level = |voice: usize| [0.9, 0.2, 0.7, 0.4][voice];
    for (steal, stolen) in [
        (Steal::Oldest, 64),
        (Steal::Lowest, 60),
        (Steal::Highest, 72),
        (Steal::Quietest, 60),
    ] {
        let mut allocator = full(steal);
        let allocation = allocator.note_on(n(48), 1.0, level).unwrap();
        assert_eq!(allocation.stolen, Some(n(stolen)), "{steal:?}");
        assert_eq!(allocator.note(allocation.voice), Some(n(48)));
    }
    let mut allocator = full(Steal::Quietest);
    let allocation = allocator.note_on(n(48), 1.0, |_| f32::NAN).unwrap();
    assert_eq!(allocation.stolen, Some(n(64)));
}

#[test]
fn released_then_sustained_voices_are_reused_before_held_ones_are_stolen() {
    let mut allocator = full(Steal::Highest);
    allocator.set_sustain(true, |_| {});
    assert_eq!(allocator.note_off(n(60)), None);
    allocator.set_sustain(false, |_| {});
    allocator.set_sustain(true, |_| {});
    assert_eq!(allocator.note_off(n(67)), None);
    let reused = allocator.note_on(n(50), 1.0, silent).unwrap();
    assert_eq!((reused.voice, reused.stolen), (1, Some(n(60))));
    let next = allocator.note_on(n(52), 1.0, silent).unwrap();
    assert_eq!((next.voice, next.stolen), (3, Some(n(67))));
}

#[test]
fn sustain_defers_note_offs_until_the_pedal_lifts() {
    let mut allocator = VoiceAllocator::<4>::new(Steal::Oldest);
    for key in [60, 64, 67] {
        allocator.note_on(n(key), 1.0, silent);
    }
    let mut controllers = Controllers::new(2.0);
    controllers.apply(Event::Control {
        number: SUSTAIN_CONTROL,
        value: 1.0,
    });
    allocator.set_sustain(controllers.sustain(), |_| {});
    assert_eq!(allocator.note_off(n(60)), None);
    assert_eq!(allocator.note_off(n(64)), None);
    assert_eq!(allocator.state(0), VoiceState::Sustained);
    let mut released = Vec::new();
    allocator.set_sustain(false, |voice| released.push(voice));
    assert_eq!(released, [0, 1]);
    assert_eq!(allocator.state(2), VoiceState::Held);
    assert_eq!(allocator.note_off(n(67)), Some(2));
    assert!(allocator.finished(2));
    assert_eq!(allocator.note(2), None);
    let mut all = Vec::new();
    allocator.note_on(n(70), 1.0, silent);
    allocator.release_all(|voice| all.push(voice));
    assert_eq!(all, [2]);
}

#[test]
fn controllers_scale_bend_and_clamp_values() {
    let mut controllers = Controllers::new(12.0);
    controllers.apply(Event::PitchBend { normalized: -0.5 });
    assert_eq!(controllers.bend_semitones(), -6.0);
    controllers.apply(Event::PitchBend { normalized: 3.0 });
    assert_eq!(controllers.bend_semitones(), 12.0);
    controllers.apply(Event::PitchBend {
        normalized: f32::NAN,
    });
    assert_eq!(controllers.bend_semitones(), 0.0);
    controllers.apply(Event::Control {
        number: MOD_WHEEL_CONTROL,
        value: 0.25,
    });
    controllers.apply(Event::Control {
        number: 200,
        value: 1.0,
    });
    assert_eq!(controllers.control(MOD_WHEEL_CONTROL), 0.25);
    assert_eq!(controllers.control(200), 0.0);
    controllers.apply(Event::Control {
        number: SUSTAIN_CONTROL,
        value: 0.49,
    });
    assert!(!controllers.sustain());
    Controllers::new(f32::INFINITY).apply(Event::AllNotesOff);
}

#[test]
fn the_splitter_covers_the_block_once_and_clamps_late_or_early_events() {
    let mut splitter = BlockSplitter::new(64);
    assert_eq!(splitter.until(10), 0..10);
    assert_eq!(splitter.until(10), 10..10);
    assert_eq!(splitter.until(4), 10..10);
    assert_eq!(splitter.until(40), 10..40);
    assert_eq!(splitter.until(900), 40..64);
    assert_eq!(splitter.rest(), 64..64);
}

#[test]
fn a_zero_velocity_note_on_releases_the_key() {
    let mut allocator = VoiceAllocator::<2>::new(Steal::Oldest);
    allocator.note_on(n(60), 1.0, silent);
    assert_eq!(allocator.note_on(n(60), 0.0, silent), None);
    assert_eq!(allocator.state(0), VoiceState::Released);
    let mut mono = MonoVoice::new(true, Glide::Off);
    mono.note_on(60, 1.0);
    assert_eq!(mono.note_on(60, 0.0), MonoAction::Release);
    assert_eq!(mono.current_key(), None);
}

#[test]
fn finished_only_ends_a_released_voice() {
    let mut allocator = VoiceAllocator::<1>::new(Steal::Oldest);
    allocator.note_on(n(60), 1.0, silent);
    allocator.note_off(n(60));
    allocator.note_on(n(62), 1.0, silent);
    assert!(!allocator.finished(0));
    assert_eq!(allocator.note_off(n(62)), Some(0));
    assert!(allocator.finished(0));
    assert!(!allocator.finished(7));
}

#[test]
fn the_voice_released_first_is_reused_first() {
    let mut allocator = VoiceAllocator::<2>::new(Steal::Oldest);
    allocator.note_on(n(40), 1.0, silent);
    allocator.note_on(n(41), 1.0, silent);
    allocator.note_off(n(41));
    allocator.note_off(n(40));
    let allocation = allocator.note_on(n(50), 1.0, silent).unwrap();
    assert_eq!(allocation.stolen, Some(n(41)));
}

#[test]
fn channels_keep_the_same_key_apart_and_choke_frees_a_voice_at_once() {
    let mut allocator = VoiceAllocator::<4>::new(Steal::Oldest);
    let (low, high) = (
        Note {
            channel: 0,
            key: 60,
        },
        Note {
            channel: 9,
            key: 60,
        },
    );
    allocator.note_on(low, 1.0, silent);
    allocator.note_on(high, 1.0, silent);
    assert_eq!(allocator.note_off(high), Some(1));
    assert_eq!(allocator.state(0), VoiceState::Held);
    assert_eq!(allocator.choke(low), Some(0));
    assert_eq!(allocator.state(0), VoiceState::Idle);
    assert_eq!(allocator.choke(low), None);
}

#[test]
fn release_all_leaves_the_pedal_state_alone() {
    let mut allocator = VoiceAllocator::<2>::new(Steal::Oldest);
    allocator.set_sustain(true, |_| {});
    allocator.note_on(n(60), 1.0, silent);
    allocator.release_all(|_| {});
    allocator.note_on(n(62), 1.0, silent);
    assert_eq!(allocator.note_off(n(62)), None);
    let mut controllers = Controllers::new(2.0);
    controllers.apply(Event::PitchBend { normalized: 1.0 });
    controllers.apply(Event::Control {
        number: MOD_WHEEL_CONTROL,
        value: 0.5,
    });
    controllers.apply(Event::Control {
        number: RESET_CONTROLLERS,
        value: 0.0,
    });
    assert_eq!(
        (
            controllers.bend_semitones(),
            controllers.control(MOD_WHEEL_CONTROL)
        ),
        (0.0, 0.0)
    );
}

#[test]
fn a_polyphony_limit_steals_within_the_first_voices_and_reuses_a_key_above_it() {
    let mut allocator = VoiceAllocator::<4>::new(Steal::Oldest);
    for key in [60, 62, 64] {
        allocator.note_on(n(key), 0.5, silent);
    }
    allocator.set_polyphony(2);
    let stolen = allocator.note_on(n(65), 0.5, silent).unwrap();
    assert_eq!((stolen.voice, stolen.stolen), (0, Some(n(60))));
    assert_eq!(allocator.note_on(n(64), 0.5, silent).unwrap().voice, 2);
    allocator.note_off(n(62));
    assert_eq!(allocator.note_on(n(67), 0.5, silent).unwrap().voice, 1);
    allocator.set_polyphony(0);
    assert_eq!(allocator.note_on(n(69), 0.5, silent).unwrap().voice, 0);
    allocator.set_polyphony(usize::MAX);
    assert_eq!(allocator.note_on(n(71), 0.5, silent).unwrap().voice, 3);
}
