use super::*;

fn pseudo_random(count: usize) -> Vec<f32> {
    let mut state = 0x2545_f491_u32;
    (0..count)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f32 / u32::MAX as f32) * 2.0 - 1.0
        })
        .collect()
}

#[test]
fn audio_is_delayed_and_the_window_maximum_covers_the_lookahead() {
    let input = pseudo_random(2000);
    for delay in [0, 1, 5, 64] {
        let mut lookahead = Lookahead::new(delay).unwrap();
        for (n, &x) in input.iter().enumerate() {
            let (delayed, peak) = lookahead.process(x);
            let expected_delayed = if n >= delay { input[n - delay] } else { 0.0 };
            let window = &input[n.saturating_sub(delay)..=n];
            let expected_peak = window.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
            assert_eq!(delayed, expected_delayed, "delay {delay} sample {n}");
            assert_eq!(peak, expected_peak, "delay {delay} sample {n}");
        }
    }
}

#[test]
fn reset_clears_audio_and_peaks() {
    let mut lookahead = Lookahead::new(3).unwrap();
    for x in [1.0, -0.5, 0.25] {
        lookahead.process(x);
    }
    lookahead.reset();
    assert_eq!(lookahead.process(0.1), (0.0, 0.1));
    assert_eq!(lookahead.delay_samples(), 3);
}

#[test]
fn nan_levels_do_not_evict_real_peaks_and_sidechain_levels_drive_the_maximum() {
    let mut lookahead = Lookahead::new(2).unwrap();
    lookahead.process(1.0);
    lookahead.process(f32::NAN);
    let (_, peak) = lookahead.process(0.1);
    assert_eq!(peak, 1.0);
    let mut sidechain = Lookahead::new(1).unwrap();
    assert_eq!(sidechain.process_sidechain(0.5, 2.0), (0.0, 2.0));
    assert_eq!(sidechain.process_sidechain(0.25, 0.0), (0.5, 2.0));
    assert_eq!(sidechain.process_sidechain(0.0, 0.0), (0.25, 0.0));
}
