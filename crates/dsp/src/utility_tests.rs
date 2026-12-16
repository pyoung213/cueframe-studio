use super::*;
use std::f64::consts::TAU;

const RATES_HZ: [f32; 3] = [44_100.0, 48_000.0, 96_000.0];
const WINDOW_SECONDS: f64 = 0.1;

fn tone(frequency_hz: f64, amplitude: f64, offset: f64, rate_hz: f32, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|n| {
            let phase = TAU * frequency_hz * n as f64 / f64::from(rate_hz);
            (offset + amplitude * phase.sin()) as f32
        })
        .collect()
}

fn render(
    processor: &mut StereoCleanup,
    cleanup: Cleanup,
    left: &[f32],
    right: &[f32],
) -> (Vec<f32>, Vec<f32>) {
    left.iter()
        .zip(right)
        .map(|(&l, &r)| {
            let [l, r] = processor.process([l, r], cleanup);
            (l, r)
        })
        .unzip()
}

fn fresh(cleanup: Cleanup, rate_hz: f32, left: &[f32], right: &[f32]) -> (Vec<f32>, Vec<f32>) {
    render(
        &mut StereoCleanup::new(rate_hz).unwrap(),
        cleanup,
        left,
        right,
    )
}

fn rms(samples: &[f32]) -> f64 {
    (samples.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / samples.len() as f64).sqrt()
}

fn tail(samples: &[f32], rate_hz: f32) -> &[f32] {
    &samples[samples.len() - (WINDOW_SECONDS * f64::from(rate_hz)) as usize..]
}

fn mono_bass(hz: f32) -> Cleanup {
    Cleanup {
        mono_bass: true,
        mono_below_hz: hz,
        ..Cleanup::NEUTRAL
    }
}

fn levels_db(cleanup: Cleanup, rate_hz: f32, frequency_hz: f64, pan: [f64; 2]) -> [f64; 2] {
    let frames = (0.5 * f64::from(rate_hz)) as usize;
    let left = tone(frequency_hz, 0.5 * pan[0], 0.0, rate_hz, frames);
    let right = tone(frequency_hz, 0.5 * pan[1], 0.0, rate_hz, frames);
    let (out_left, out_right) = fresh(cleanup, rate_hz, &left, &right);
    let reference = 0.5 / 2.0_f64.sqrt();
    [out_left, out_right].map(|channel| 20.0 * (rms(tail(&channel, rate_hz)) / reference).log10())
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|x| x.to_bits()).collect()
}

#[test]
fn neutral_settings_pass_every_bit() {
    let left = tone(997.0, 0.8, 0.0, 48_000.0, 512);
    let right = tone(331.0, 0.3, 0.1, 48_000.0, 512);
    let (out_left, out_right) = fresh(Cleanup::NEUTRAL, 48_000.0, &left, &right);
    assert_eq!(
        (bits(&out_left), bits(&out_right)),
        (bits(&left), bits(&right))
    );
}

#[test]
fn phase_flip_negates_only_the_chosen_channel_exactly() {
    let left = tone(440.0, 0.7, 0.0, 48_000.0, 64);
    let right = tone(660.0, 0.4, 0.0, 48_000.0, 64);
    let cleanup = Cleanup {
        flip_right: true,
        ..Cleanup::NEUTRAL
    };
    let (out_left, out_right) = fresh(cleanup, 48_000.0, &left, &right);
    assert_eq!(out_left, left);
    let negated: Vec<f32> = right.iter().map(|x| -x).collect();
    assert_eq!(bits(&out_right), bits(&negated));
}

#[test]
fn dc_block_removes_offset_and_keeps_audio_band_level() {
    for rate_hz in RATES_HZ {
        let frames = 4 * rate_hz as usize;
        let signal = tone(1000.0, 0.5, 0.25, rate_hz, frames);
        let cleanup = Cleanup {
            dc_block: true,
            ..Cleanup::NEUTRAL
        };
        let (out_left, _) = fresh(cleanup, rate_hz, &signal, &signal);
        let window = tail(&out_left, rate_hz);
        let mean = window.iter().map(|&x| f64::from(x)).sum::<f64>() / window.len() as f64;
        assert!(mean.abs() < 1e-4, "{rate_hz} Hz: mean {mean}");
        let level_db = 20.0 * (rms(window) / (0.5 / 2.0_f64.sqrt())).log10();
        assert!(level_db.abs() < 0.01, "{rate_hz} Hz: {level_db} dB");
    }
}

#[test]
fn mono_bass_rolls_off_the_side_as_a_fourth_order_linkwitz_riley() {
    for rate_hz in RATES_HZ {
        for cutoff_hz in [80.0, 250.0] {
            let side = |ratio: f64| {
                levels_db(
                    mono_bass(cutoff_hz),
                    rate_hz,
                    f64::from(cutoff_hz) * ratio,
                    [1.0, -1.0],
                )[0]
            };
            assert!((side(1.0) - -6.02).abs() < 0.05, "{rate_hz} {cutoff_hz}");
            assert!((side(0.5) - -24.6).abs() < 0.5, "{rate_hz} {cutoff_hz}");
            assert!(side(16.0).abs() < 0.01, "{rate_hz} {cutoff_hz}");
            let mid = levels_db(
                mono_bass(cutoff_hz),
                rate_hz,
                f64::from(cutoff_hz),
                [1.0, 1.0],
            );
            assert!(
                mid.iter().all(|db| db.abs() < 0.01),
                "{rate_hz} {cutoff_hz}: {mid:?}"
            );
        }
    }
}

#[test]
fn mono_bass_keeps_hard_panned_sound_in_place_above_the_crossover() {
    for (ratio, near_db, far_ceiling_db) in [(2.0, 0.5, -28.0), (4.0, 0.1, -45.0)] {
        let [left, right] = levels_db(mono_bass(120.0), 48_000.0, 120.0 * ratio, [1.0, 0.0]);
        assert!(left.abs() < near_db, "{ratio}x: left {left} dB");
        assert!(right < far_ceiling_db, "{ratio}x: right {right} dB");
    }
    let [left, right] = levels_db(mono_bass(120.0), 48_000.0, 30.0, [1.0, 0.0]);
    assert!(
        (left - right).abs() < 0.1 && (left - -6.02).abs() < 0.1,
        "{left} {right}"
    );
}

#[test]
fn mono_below_clamps_its_cutoff_and_ignores_non_finite_values() {
    let side = |hz: f32, at_hz: f64| levels_db(mono_bass(hz), 48_000.0, at_hz, [1.0, -1.0])[0];
    assert!((side(5.0, 20.0) - -6.02).abs() < 0.05);
    assert!((side(9000.0, 500.0) - -6.02).abs() < 0.05);
    assert!((side(f32::NAN, 120.0) - -6.02).abs() < 0.05);
}

#[test]
fn switching_stages_fades_over_five_milliseconds_without_steps() {
    let rate_hz = 48_000.0;
    let fade = (FADE_MS * 0.001 * rate_hz) as usize;
    let left = tone(60.0, 0.5, 0.2, rate_hz, 4800);
    let silent = vec![0.0; 4800];
    let mut processor = StereoCleanup::new(rate_hz).unwrap();
    let on = Cleanup {
        flip_left: true,
        dc_block: true,
        ..mono_bass(120.0)
    };
    let (mut out, _) = render(&mut processor, on, &left, &silent);
    let (off, _) = render(&mut processor, Cleanup::NEUTRAL, &left, &silent);
    out.extend(off);
    let largest_step = out
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(largest_step < 0.02, "step {largest_step}");
    assert_eq!(bits(&out[4800 + fade..]), bits(&left[fade..]));
}

#[test]
fn reset_settles_on_the_next_settings_without_fading() {
    let rate_hz = 48_000.0;
    let signal = tone(150.0, 0.6, 0.2, rate_hz, 300);
    let on = Cleanup {
        dc_block: true,
        ..mono_bass(200.0)
    };
    let mut used = StereoCleanup::new(rate_hz).unwrap();
    render(&mut used, Cleanup::NEUTRAL, &signal, &signal);
    used.reset();
    assert_eq!(
        render(&mut used, on, &signal, &signal),
        fresh(on, rate_hz, &signal, &signal)
    );
    assert!(StereoCleanup::new(f32::NAN).is_none());
}
