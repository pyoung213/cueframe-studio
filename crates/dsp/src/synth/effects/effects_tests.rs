use super::*;
use std::f64::consts::TAU;

const RATE: f32 = 48000.0;

fn render(controls: &Controls, input: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut effects = Effects::new(controls, RATE).unwrap();
    input
        .iter()
        .map(|frame| effects.process(*frame, controls))
        .collect()
}

fn left(frames: &[[f32; 2]]) -> Vec<f64> {
    frames.iter().map(|frame| f64::from(frame[0])).collect()
}

fn sine(hz: f64, amplitude: f64, frames: usize) -> Vec<[f32; 2]> {
    (0..frames)
        .map(|n| {
            let v = (amplitude * (TAU * hz * n as f64 / f64::from(RATE)).sin()) as f32;
            [v, v]
        })
        .collect()
}

fn impulse(frames: usize) -> Vec<[f32; 2]> {
    let mut input = vec![[0.0; 2]; frames];
    input[0] = [1.0, 1.0];
    input
}

fn burst(frames: usize, at: &[usize]) -> Vec<[f32; 2]> {
    let mut input = vec![[0.0f32; 2]; frames];
    let mut seed = 7u32;
    for &start in at {
        for frame in input.iter_mut().skip(start).take(29) {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = (seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0;
            *frame = [v, v];
        }
    }
    input
}

fn amplitude_at(signal: &[f64], hz: f64) -> f64 {
    let w = TAU * hz / f64::from(RATE);
    let (re, im) = signal
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |(re, im), (n, v)| {
            (re + v * (w * n as f64).cos(), im - v * (w * n as f64).sin())
        });
    2.0 * re.hypot(im) / signal.len() as f64
}

fn response_db(impulse_response: &[f64], hz: f64) -> f64 {
    let w = TAU * hz / f64::from(RATE);
    let (re, im) = impulse_response
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |(re, im), (n, v)| {
            (re + v * (w * n as f64).cos(), im - v * (w * n as f64).sin())
        });
    20.0 * re.hypot(im).log10()
}

fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

fn with(edit: impl FnOnce(&mut Controls)) -> Controls {
    let mut controls = Controls::OFF;
    edit(&mut controls);
    controls
}

fn distortion(kind: DistortionKind, amount: f32, mix: f32) -> Controls {
    with(|c| {
        c.distortion = DistortionControls {
            on: true,
            kind,
            amount,
            mix,
        }
    })
}

const PERIOD: usize = 436;
const NEAR_110_HZ: f64 = 48000.0 / PERIOD as f64;

fn settled(frames: &[[f32; 2]], latency: usize) -> Vec<f64> {
    let start = latency + 4 * PERIOD;
    let cycles = (frames.len() - start) / PERIOD;
    left(&frames[start..start + cycles * PERIOD])
}

#[test]
fn with_every_effect_off_the_chain_is_the_distortion_latency_and_main_volume() {
    let controls = with(|c| c.main_volume = 0.5);
    let input = burst(400, &[0, 150]);
    let output = render(&controls, &input);
    let latency = Effects::new(&controls, RATE).unwrap().latency();
    assert_eq!(latency, 56);
    for (n, frame) in output.iter().enumerate() {
        let expected = if n >= latency {
            input[n - latency].map(|v| v * 0.5)
        } else {
            [0.0; 2]
        };
        assert_eq!(*frame, expected);
    }
}

#[test]
fn overdrive_follows_the_tanh_transfer_at_each_knot() {
    for (amount, gain, level) in [
        (0.0f32, 0.40, 0.705),
        (0.25, 1.25, 0.495),
        (0.5, 5.4, 0.366),
        (1.0, 17.9, 0.323),
    ] {
        let controls = distortion(DistortionKind::Overdrive, amount, 1.0);
        let input = sine(NEAR_110_HZ, 1.0, 9600);
        let output = render(&controls, &input);
        let mut worst = 0.0f64;
        for n in 2000..9600 {
            let x = f64::from(input[n - 56][0]);
            let error = (f64::from(output[n][0]) - level * (gain * x).tanh()).abs();
            worst = worst.max(error);
        }
        assert!(worst < 0.013, "amount {amount}: {worst}");
    }
}

#[test]
fn main_volume_scales_the_distorted_signal_without_changing_its_harmonics() {
    let input = sine(NEAR_110_HZ, 1.0, 4800);
    let full = render(&distortion(DistortionKind::Overdrive, 0.5, 1.0), &input);
    let mut half_controls = distortion(DistortionKind::Overdrive, 0.5, 1.0);
    half_controls.main_volume = 0.5;
    let half = render(&half_controls, &input);
    for (a, b) in full.iter().zip(&half) {
        assert_eq!(a.map(|v| v * 0.5), *b);
    }
}

#[test]
fn the_mix_level_before_the_chain_changes_the_distortion() {
    let controls = distortion(DistortionKind::Overdrive, 0.5, 1.0);
    let thd = |amplitude: f64| {
        let output = settled(&render(&controls, &sine(NEAR_110_HZ, amplitude, 9600)), 56);
        let fundamental = amplitude_at(&output, NEAR_110_HZ);
        let harmonics: f64 = (2..12)
            .map(|k| amplitude_at(&output, NEAR_110_HZ * k as f64).powi(2))
            .sum();
        db(harmonics.sqrt() / fundamental)
    };
    assert!((thd(1.0) - thd(0.5)).abs() > 1.0);
}

#[test]
fn clip_holds_a_flat_top_at_its_ceiling() {
    for (amount, ceiling) in [(0.5f32, 0.383), (1.0, 0.323)] {
        let output = render(
            &distortion(DistortionKind::Clip, amount, 1.0),
            &sine(NEAR_110_HZ, 1.0, 9600),
        );
        let period = PERIOD as f64;
        let peak = |cycle: usize| {
            let at = 56 + ((cycle as f64 + 0.25) * period).round() as usize;
            f64::from(output[at][0])
        };
        for cycle in 4..20 {
            assert!(
                (peak(cycle) - ceiling).abs() < 0.005,
                "{amount}: {}",
                peak(cycle)
            );
        }
    }
}

#[test]
fn decimate_images_sit_at_the_hold_rate() {
    for (amount, hold_hz) in [(0.25f32, 11020.0), (0.5, 1377.0)] {
        let output = settled(
            &render(
                &distortion(DistortionKind::Decimate, amount, 1.0),
                &sine(NEAR_110_HZ, 1.0, 24000),
            ),
            56,
        );
        let image = |hz: f64| amplitude_at(&output, hz);
        let expected = hold_hz - NEAR_110_HZ;
        let found = (0..=80)
            .map(|step| expected * (0.98 + 0.0005 * f64::from(step)))
            .max_by(|a, b| image(*a).total_cmp(&image(*b)))
            .unwrap();
        assert!((found / expected - 1.0).abs() < 0.01, "{amount}: {found}");
        assert!(image(found) > 0.01);
    }
}

#[test]
fn fold_back_at_full_amount_drops_the_fundamental_by_19_db() {
    let input = sine(NEAR_110_HZ, 1.0, 9600);
    let output = settled(
        &render(&distortion(DistortionKind::FoldBack, 1.0, 1.0), &input),
        56,
    );
    let fundamental = db(amplitude_at(&output, NEAR_110_HZ));
    assert!((fundamental + 19.0).abs() < 1.0, "{fundamental}");
    assert!(amplitude_at(&output, 3.0 * NEAR_110_HZ) > amplitude_at(&output, NEAR_110_HZ));
}

#[test]
fn bit_crush_steps_are_absolute_so_quiet_signals_lose_more_snr() {
    let snr = |amplitude: f64| {
        let input = sine(NEAR_110_HZ, amplitude, 9600);
        let output = settled(
            &render(&distortion(DistortionKind::BitCrush, 0.5, 1.0), &input),
            56,
        );
        let fundamental = amplitude_at(&output, NEAR_110_HZ);
        let total: f64 = output.iter().map(|v| v * v).sum::<f64>() / output.len() as f64;
        10.0 * ((0.5 * fundamental * fundamental) / (total - 0.5 * fundamental * fundamental))
            .log10()
    };
    let full = snr(1.0);
    assert!((full - 26.0).abs() < 2.0, "{full}");
    assert!(snr(0.25) < full - 9.0);
}

#[test]
fn full_bit_crush_truncates_so_a_symmetric_sine_gains_a_negative_offset() {
    let offset = |amount: f32| {
        let output = settled(
            &render(
                &distortion(DistortionKind::BitCrush, amount, 1.0),
                &sine(NEAR_110_HZ, 0.9, 9600),
            ),
            56,
        );
        output.iter().sum::<f64>() / output.len() as f64
    };
    assert!(offset(0.5).abs() < 0.01, "{}", offset(0.5));
    assert!(offset(1.0) < -0.2, "{}", offset(1.0));
}

#[test]
fn every_kind_reports_the_oversampler_latency_for_a_small_impulse() {
    for kind in [
        DistortionKind::Overdrive,
        DistortionKind::FoldBack,
        DistortionKind::Clip,
        DistortionKind::Decimate,
        DistortionKind::BitCrush,
    ] {
        let controls = distortion(kind, 0.0, 1.0);
        let mut input = vec![[0.0f32; 2]; 200];
        input[10] = [0.01, 0.01];
        let output = left(&render(&controls, &input));
        let peak = (0..200)
            .max_by(|a, b| output[*a].abs().total_cmp(&output[*b].abs()))
            .unwrap();
        assert_eq!(peak, 10 + 56, "{kind:?}");
    }
}

#[test]
fn half_dry_wet_halves_the_distortion_products() {
    let products = |mix: f32| {
        let output = settled(
            &render(
                &distortion(DistortionKind::Overdrive, 0.5, mix),
                &sine(NEAR_110_HZ, 1.0, 9600),
            ),
            56,
        );
        (2..40)
            .map(|k| amplitude_at(&output, NEAR_110_HZ * k as f64).powi(2))
            .sum::<f64>()
            .sqrt()
    };
    let ratio = products(0.5) / products(1.0);
    assert!((ratio - 0.5).abs() < 0.05, "{ratio}");
}

fn phaser(edit: impl FnOnce(&mut PhaserControls)) -> Controls {
    with(|c| {
        c.phaser = PhaserControls {
            on: true,
            center: 0.5,
            spread: 0.0,
            feedback: 0.0,
            lfo_gain: 0.0,
            rate_hz: 0.5,
            offset: 0.0,
            width: 1.0,
            mix: 1.0,
        };
        edit(&mut c.phaser);
    })
}

fn notch_near(impulse_response: &[f64], hz: f64) -> f64 {
    (0..=400)
        .map(|step| hz * (0.8 + 0.001 * f64::from(step)))
        .min_by(|a, b| {
            response_db(impulse_response, *a).total_cmp(&response_db(impulse_response, *b))
        })
        .unwrap()
}

fn impulse_response(controls: &Controls, frames: usize) -> Vec<f64> {
    left(&render(controls, &impulse(frames + 56))[56..])
}

#[test]
fn the_phaser_main_notch_follows_the_measured_center_grid_at_half_spread() {
    for (center, hz, tolerance) in [
        (0.0f32, 70.0, 0.11),
        (0.25, 141.0, 0.05),
        (0.5, 463.0, 0.05),
        (0.75, 1998.0, 0.05),
        (1.0, 7450.0, 0.05),
    ] {
        let response = impulse_response(
            &phaser(|p| {
                p.center = center;
                p.spread = 0.5;
            }),
            1 << 15,
        );
        let found = notch_near(&response, hz);
        assert!((found / hz - 1.0).abs() < tolerance, "{center}: {found}");
        assert!(response_db(&response, found) < -40.0);
    }
}

#[test]
fn without_spread_the_notches_sit_at_the_measured_129_445_and_1717_hz() {
    let response = impulse_response(&phaser(|_| {}), 1 << 15);
    for hz in [129.0, 445.0, 1717.0] {
        let found = notch_near(&response, hz);
        assert!((found / hz - 1.0).abs() < 0.02, "{hz}: {found}");
        assert!(response_db(&response, found) < -40.0);
    }
}

#[test]
fn quarter_spread_moves_the_notches_to_the_measured_70_457_and_3732_hz() {
    let response = impulse_response(&phaser(|p| p.spread = 0.25), 1 << 15);
    for hz in [70.0, 457.0, 3732.0] {
        let found = notch_near(&response, hz);
        assert!((found / hz - 1.0).abs() < 0.02, "{hz}: {found}");
    }
}

#[test]
fn below_a_third_of_the_center_range_the_phaser_pins_at_its_lowest_pitch() {
    let low = impulse_response(&phaser(|p| p.center = 0.0), 4096);
    let third = impulse_response(&phaser(|p| p.center = 0.3), 4096);
    assert_eq!(low, third);
}

#[test]
fn half_wet_phaser_notches_are_about_16_db_deep() {
    let response = impulse_response(&phaser(|p| p.mix = 0.5), 1 << 15);
    let depth = response_db(&response, notch_near(&response, 445.0));
    let passband = (25..150)
        .map(|k| response_db(&response, 10.0 * f64::from(k)))
        .fold(f64::NEG_INFINITY, f64::max);
    assert!((depth + 16.0).abs() < 3.0, "{depth}");
    assert!(passband > depth + 12.0, "{passband} {depth}");
}

#[test]
fn phaser_feedback_raises_a_resonant_peak_of_about_12_db() {
    let response = impulse_response(
        &phaser(|p| {
            p.feedback = 0.9;
            p.mix = 0.5;
        }),
        1 << 15,
    );
    let peak = (20..2000)
        .map(|k| response_db(&response, 10.0 * f64::from(k)))
        .fold(f64::NEG_INFINITY, f64::max);
    assert!((peak - 12.0).abs() < 2.0, "{peak}");
}

#[test]
fn a_dry_phaser_passes_the_input_on_time_and_unchanged() {
    let input = burst(4800, &[0, 2000]);
    let plain = render(&Controls::OFF, &input);
    let dry = render(&phaser(|p| p.mix = 0.0), &input);
    assert_eq!(plain, dry);
}

#[test]
fn phaser_width_keeps_each_side_or_shares_the_phased_signal() {
    let input: Vec<[f32; 2]> = impulse(4096).iter().map(|f| [f[0], 0.0]).collect();
    let right = |width: f32| -> Vec<f32> {
        render(&phaser(|p| p.width = width), &input)
            .iter()
            .map(|f| f[1])
            .collect()
    };
    assert!(right(1.0).iter().all(|v| *v == 0.0));
    assert!(right(0.0).iter().any(|v| v.abs() > 0.01));
    let shared = render(&phaser(|p| p.width = 0.0), &input);
    for frame in &shared[57..] {
        assert!((frame[0] - frame[1]).abs() < 1e-6, "{frame:?}");
    }
}

#[test]
fn a_phaser_swept_fast_at_full_feedback_stays_within_its_loop_bound() {
    let rate = 44100.0;
    let controls = phaser(|p| {
        p.center = 0.01;
        p.spread = 0.85;
        p.feedback = 0.95;
        p.lfo_gain = 10.0;
        p.rate_hz = 40.0;
    });
    let mut effects = Effects::new(&controls, rate).unwrap();
    for n in 0..44100 {
        let x = (TAU * 440.0 * f64::from(n) / f64::from(rate)).sin() as f32;
        for v in effects.process([x, x], &controls) {
            assert!(v.abs() < 8.0, "{n}: {v}");
        }
    }
}

#[test]
fn a_float_maximum_polarity_reversal_through_the_phaser_stays_finite() {
    let controls = phaser(|p| p.center = 1.0);
    let input: Vec<[f32; 2]> = (0..4800)
        .map(|n| {
            if n < 2400 {
                [f32::MAX; 2]
            } else {
                [-f32::MAX; 2]
            }
        })
        .collect();
    let output = render(&controls, &input);
    assert!(output.iter().flatten().all(|v| v.is_finite()));
}

#[test]
fn the_phaser_pitch_law_and_pole_clamps_follow_the_spec() {
    assert!((phaser::phaser_pitch(0.5) - 0.5).abs() < 1e-12);
    assert!((phaser::phaser_pitch(0.0) + 1.0).abs() < 1e-12);
    let rate = f64::from(RATE);
    let lowest = (-std::f64::consts::TAU * PHASER_PITCH_HZ / (2.0 * rate)).exp();
    let pole = |pitch: f64, sample_rate_hz: f32| {
        phaser::phaser_pole(
            pitch,
            phaser::phaser_highest_pitch(sample_rate_hz),
            sample_rate_hz,
        )
    };
    assert!((pole(-3.0, RATE) - lowest).abs() < 1e-12);
    assert!((pole(f64::NAN, RATE) - lowest).abs() < 1e-12);
    let a4 = (-std::f64::consts::TAU * 440.0 / (2.0 * rate)).exp();
    assert!((pole(0.5, RATE) - a4).abs() < 1e-12);
    let top = (-std::f64::consts::PI).exp();
    assert!((pole(5.0, RATE) - top).abs() < 1e-12);
    assert!((pole(5.0, 8000.0) - top).abs() < 1e-12);
    assert!((PHASER_LFO_DEPTH * 0.5 * PHASER_PITCH_OCTAVES - 1.0).abs() < 1e-12);
}

fn chorus(edit: impl FnOnce(&mut ChorusControls)) -> Controls {
    with(|c| {
        c.chorus = ChorusControls {
            on: true,
            delay_ms: 20.5,
            depth: 0.0,
            rate_hz: 1.0,
            feedback: 0.0,
            dual: false,
            mix: 1.0,
        };
        edit(&mut c.chorus);
    })
}

fn peaks_ms(signal: &[f64], threshold: f64) -> Vec<f64> {
    let mut peaks = Vec::new();
    let mut n = 1;
    while n + 1 < signal.len() {
        if signal[n].abs() > threshold
            && signal[n].abs() >= signal[n - 1].abs()
            && signal[n].abs() >= signal[n + 1].abs()
        {
            peaks.push(n as f64 * 1000.0 / f64::from(RATE));
            n += 48;
        } else {
            n += 1;
        }
    }
    peaks
}

#[test]
fn the_chorus_tap_sits_0_118_ms_below_the_delay() {
    for delay_ms in [1.0f32, 20.5, 40.0] {
        let response = impulse_response(&chorus(|c| c.delay_ms = delay_ms), 2400);
        let peaks = peaks_ms(&response, 0.5);
        let expected = f64::from(delay_ms) - CHORUS_CENTRE_OFFSET_MS;
        assert!((peaks[0] - expected).abs() < 0.05, "{peaks:?}");
    }
}

#[test]
fn the_chorus_swing_matches_the_measured_grid_whatever_the_delay() {
    let measured = [
        (10.75, 0.25, 10.545, 10.717),
        (10.75, 0.5, 9.296, 11.97),
        (10.75, 0.75, 3.877, 17.388),
        (10.75, 1.0, 0.381, 20.882),
        (20.5, 0.5, 19.045, 21.718),
        (20.5, 1.0, 0.382, 40.381),
        (30.25, 0.75, 23.375, 36.887),
        (30.25, 1.0, 8.787, 51.476),
        (40.0, 0.25, 39.796, 39.967),
        (40.0, 0.75, 33.127, 46.637),
    ];
    for (delay_ms, depth, low, high) in measured {
        let swing = CHORUS_SWING_MS * f64::powi(depth, CHORUS_DEPTH_POWER);
        let found = (
            chorus_tap_ms(delay_ms, swing, -1.0),
            chorus_tap_ms(delay_ms, swing, 1.0),
        );
        assert!(
            (found.0 - low).abs() < 0.01 && (found.1 - high).abs() < 0.01,
            "{delay_ms} {depth}: {found:?}"
        );
    }
}

#[test]
fn chorus_depth_swings_the_tap_by_the_fourth_power_and_right_leads_left_by_a_quarter() {
    let controls = chorus(|c| c.depth = 0.5);
    let period = 2400;
    let starts: Vec<usize> = (0..19).map(|k| k * period).collect();
    let input = burst(20 * period, &starts);
    let output = render(&controls, &input);
    let delays = |channel: usize| -> Vec<f64> {
        starts
            .iter()
            .map(|&start| {
                let window: Vec<f64> = output[start + 56..start + 56 + period]
                    .iter()
                    .map(|f| f64::from(f[channel]))
                    .collect();
                let energy =
                    |from: usize| window[from..from + 29].iter().map(|v| v * v).sum::<f64>();
                let best = (0..period - 29)
                    .max_by(|a, b| energy(*a).total_cmp(&energy(*b)))
                    .unwrap();
                best as f64 * 1000.0 / f64::from(RATE)
            })
            .collect()
    };
    let (l, r) = (delays(0), delays(1));
    let (low, high) = l
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    assert!(
        (low - 19.045).abs() < 0.1 && (high - 21.718).abs() < 0.1,
        "{low} {high}"
    );
    let quarter = 12000 / period;
    let lead = l
        .iter()
        .skip(quarter)
        .zip(&r)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max);
    assert!(lead < 0.15, "{lead}");
}

#[test]
fn a_float_maximum_step_through_the_chorus_leaves_a_finite_tail() {
    let controls = chorus(|_| {});
    let input: Vec<[f32; 2]> = (0..9600)
        .map(|n| {
            if (2400..4800).contains(&n) {
                [f32::MAX; 2]
            } else {
                [0.0; 2]
            }
        })
        .collect();
    let output = render(&controls, &input);
    assert!(output.iter().flatten().all(|v| v.is_finite()));
}

#[test]
fn dual_chorus_adds_a_tap_at_one_and_a_half_times_the_delay() {
    let response = impulse_response(&chorus(|c| c.dual = true), 2400);
    let peaks = peaks_ms(&response, 0.25);
    assert!(
        (peaks[0] - 20.382).abs() < 0.05 && (peaks[1] - 30.632).abs() < 0.05,
        "{peaks:?}"
    );
}

#[test]
fn chorus_feedback_adds_a_tap_at_twice_the_delay() {
    let response = impulse_response(&chorus(|c| c.feedback = 0.5), 2400);
    let peaks = peaks_ms(&response, 0.25);
    assert!((peaks[1] - 40.764).abs() < 0.05, "{peaks:?}");
}

fn tilt(edit: impl FnOnce(&mut TiltControls)) -> Controls {
    with(|c| {
        c.equalizer = TiltControls {
            on: true,
            ..TiltControls::OFF
        };
        edit(&mut c.equalizer);
    })
}

#[test]
fn flat_tilt_gains_leave_the_spectrum_flat() {
    let response = impulse_response(&tilt(|_| {}), 1 << 14);
    for hz in [20.0, 100.0, 1000.0, 10000.0, 20000.0] {
        assert!(response_db(&response, hz).abs() < 0.1);
    }
}

#[test]
fn a_one_pole_bass_tilt_lifts_lows_cuts_highs_and_crosses_over_2_4_times_above_the_corner() {
    let response = impulse_response(&tilt(|t| t.bass_db = 15.0), 1 << 15);
    let (low, high) = (response_db(&response, 31.5), response_db(&response, 4000.0));
    assert!(
        (low - 9.0).abs() < 1.0 && (high + 5.4).abs() < 1.0,
        "{low} {high}"
    );
    let middle = 0.5 * (low + high);
    let crossing = (0..400)
        .map(|k| 100.0 * 1.005f64.powi(k))
        .min_by(|a, b| {
            (response_db(&response, *a) - middle)
                .abs()
                .total_cmp(&(response_db(&response, *b) - middle).abs())
        })
        .unwrap();
    assert!((crossing / 260.0 - 1.0).abs() < 0.15, "{crossing}");
    let half = impulse_response(&tilt(|t| t.bass_db = 7.5), 1 << 15);
    let span = response_db(&half, 31.5) - response_db(&half, 4000.0);
    assert!((span - 7.0).abs() < 1.0, "{span}");
}

#[test]
fn a_treble_tilt_mirrors_the_bass_tilt_about_its_corner() {
    let response = impulse_response(&tilt(|t| t.treble_db = 15.0), 1 << 15);
    let below = response_db(&response, 3520.0 / 2.4 / 8.0);
    let above = response_db(&response, (3520.0 / 2.4 * 8.0f64).min(23000.0));
    assert!(
        (below + 5.4).abs() < 1.0 && (above - 9.0).abs() < 1.0,
        "{below} {above}"
    );
}

#[test]
fn a_two_pole_tilt_doubles_the_span() {
    let response = impulse_response(
        &tilt(|t| {
            t.slope = TiltSlope::TwoPole;
            t.bass_db = 15.0;
        }),
        1 << 15,
    );
    let (low, high) = (response_db(&response, 20.0), response_db(&response, 8000.0));
    assert!(
        (low - 15.0).abs() < 1.0 && (high + 14.5).abs() < 1.0,
        "{low} {high}"
    );
}

fn reverb(edit: impl FnOnce(&mut ReverbControls)) -> Controls {
    with(|c| {
        c.reverb = ReverbControls {
            on: true,
            size: 0.5,
            damping: 0.0,
            width: 1.0,
            predelay_ms: 0.0,
            mix: 1.0,
        };
        edit(&mut c.reverb);
    })
}

fn decay_time_s(signal: &[f64], from_db: f64, to_db: f64) -> f64 {
    let mut energy: Vec<f64> = signal.iter().map(|v| v * v).collect();
    for n in (0..energy.len() - 1).rev() {
        energy[n] += energy[n + 1];
    }
    let total = energy[0];
    let level = |n: usize| 10.0 * (energy[n] / total).log10();
    let start = (0..energy.len()).find(|&n| level(n) <= from_db).unwrap();
    let end = (start..energy.len()).find(|&n| level(n) <= to_db).unwrap();
    60.0 / (to_db - from_db).abs() * (end - start) as f64 / f64::from(RATE)
}

fn band(signal: &[f64], response: crate::filter::Response, hz: f32) -> Vec<f64> {
    let design = crate::filter::Design::new(response, hz, 0.707, RATE).unwrap();
    let mut first = crate::filter::StateVariable::new(design);
    let mut second = crate::filter::StateVariable::new(design);
    signal
        .iter()
        .map(|v| f64::from(second.process(first.process(*v as f32))))
        .collect()
}

#[test]
fn reverb_onset_is_16_ms_plus_predelay() {
    for (predelay, onset) in [(0.0f32, 16.0), (100.0, 116.0)] {
        let output = left(&render(
            &reverb(|r| r.predelay_ms = predelay),
            &impulse(8000),
        ));
        let first = output.iter().position(|v| v.abs() > 1e-4).unwrap() - 56;
        let ms = first as f64 * 1000.0 / f64::from(RATE);
        assert!((ms - onset).abs() < 0.5, "{ms}");
    }
}

#[test]
fn reverb_size_sets_the_decay_time() {
    for (size, rt60) in [(0.0f32, 0.243), (0.25, 0.66), (0.5, 1.738), (0.75, 4.841)] {
        let frames = (2.2 * rt60 * f64::from(RATE)) as usize;
        let output = left(&render(&reverb(|r| r.size = size), &burst(frames, &[0])));
        let measured = decay_time_s(&output[56..], -5.0, -35.0);
        assert!((measured / rt60 - 1.0).abs() < 0.1, "{size}: {measured}");
    }
}

#[test]
fn a_full_size_reverb_decays_by_tens_of_seconds() {
    let rate_hz = 8000.0;
    let controls = reverb(|r| r.size = 1.0);
    let mut effects = Effects::new(&controls, rate_hz).unwrap();
    let frames = 8 * 8000;
    let output: Vec<f64> = (0..frames)
        .map(|n| {
            let v = if n == 0 { 1.0 } else { 0.0 };
            let [l, r] = effects.process([v, v], &controls);
            f64::from(l).powi(2) + f64::from(r).powi(2)
        })
        .collect();
    let window = |second: usize| -> f64 { output[second * 8000..(second + 1) * 8000].iter().sum() };
    let drop_db = 10.0 * (window(1) / window(7)).log10();
    let rt60_s = 60.0 * 6.0 / drop_db;
    assert!((rt60_s / 90.0 - 1.0).abs() < 0.2, "{rt60_s}");
}

#[test]
fn undamped_reverb_decays_at_the_same_rate_in_the_low_and_high_bands() {
    let output = left(&render(&reverb(|_| {}), &burst(96000, &[0])));
    let low = decay_time_s(
        &band(&output, crate::filter::Response::LowPass, 300.0),
        -5.0,
        -35.0,
    );
    let high = decay_time_s(
        &band(&output, crate::filter::Response::HighPass, 4000.0),
        -5.0,
        -35.0,
    );
    assert!((low / high - 1.0).abs() < 0.05, "{low} {high}");
}

#[test]
fn reverb_damping_shortens_the_high_band_more_than_the_low() {
    let decays = |damping: f32| {
        let output = left(&render(
            &reverb(|r| r.damping = damping),
            &burst(96000, &[0]),
        ));
        let high = decay_time_s(
            &band(&output, crate::filter::Response::HighPass, 4000.0),
            -5.0,
            -25.0,
        );
        let low = decay_time_s(
            &band(&output, crate::filter::Response::LowPass, 300.0),
            -5.0,
            -35.0,
        );
        (high, low)
    };
    let (open_high, open_low) = decays(0.0);
    let (half_high, half_low) = decays(0.5);
    let (full_high, full_low) = decays(1.0);
    assert!((half_high / 0.76 - 1.0).abs() < 0.1, "{half_high}");
    assert!((full_high / 0.43 - 1.0).abs() < 0.1, "{full_high}");
    assert!(half_high < 0.6 * open_high, "{open_high} {half_high}");
    assert!(full_high < 0.6 * half_high, "{half_high} {full_high}");
    for low in [half_low, full_low] {
        assert!((low / open_low - 1.0).abs() < 0.15, "{open_low} {low}");
    }
}

#[test]
fn reverb_width_decorrelates_the_tail_or_collapses_it_to_mono() {
    for (width, check) in [(1.0f32, 0usize), (0.0, 1)] {
        let output = render(&reverb(|r| r.width = width), &burst(48000, &[0]));
        let tail = &output[56 + 4800..];
        let (mut lr, mut ll, mut rr) = (0.0, 0.0, 0.0);
        for f in tail {
            let (l, r) = (f64::from(f[0]), f64::from(f[1]));
            lr += l * r;
            ll += l * l;
            rr += r * r;
        }
        let correlation = lr / (ll * rr).sqrt();
        if check == 0 {
            assert!(correlation.abs() < 0.03, "{correlation}");
        } else {
            assert!((correlation - 1.0).abs() < 1e-9, "{correlation}");
        }
    }
}

#[test]
fn reverb_tail_energy_rises_with_size() {
    let energy = |size: f32| {
        let output = render(&reverb(|r| r.size = size), &burst(96000, &[0]));
        output
            .iter()
            .map(|f| f64::from(f[0]).powi(2) + f64::from(f[1]).powi(2))
            .sum::<f64>()
    };
    let input = burst(96000, &[0]);
    let dry: f64 = input.iter().map(|f| 2.0 * f64::from(f[0]).powi(2)).sum();
    let levels = [0.0f32, 0.5, 1.0].map(|size| 10.0 * (energy(size) / dry).log10());
    for (level, target) in levels.iter().zip([-12.9, -6.5, 5.3]) {
        assert!((level - target).abs() < 0.5, "{levels:?}");
    }
}

#[test]
fn reverb_delay_lengths_follow_the_prime_series_and_stretch() {
    let combs = |right| reverb_lengths(REVERB_COMBS, REVERB_COMB_STRETCH, right, 48000.0);
    let allpasses =
        |right| reverb_lengths(REVERB_ALLPASSES, REVERB_ALLPASS_STRETCH, right, 48000.0);
    assert_eq!(combs(false), [762, 994, 1098, 1342, 1416, 1692, 1742, 2044]);
    assert_eq!(combs(true), [817, 928, 1176, 1252, 1517, 1579, 1867, 1908]);
    assert_eq!(allpasses(false), [273, 562, 654, 1027]);
    assert_eq!(allpasses(true), [327, 469, 784, 856]);
    assert_eq!(first_prime_from(700), 701);
    assert_eq!(first_prime_from(1000), 1009);
}

#[test]
fn reverb_size_feedback_damping_and_mix_laws_hit_their_ends() {
    assert!((reverb_feedback(0.0) + 0.002).abs() < 1e-4);
    assert!((reverb_feedback(1.0) - 0.998).abs() < 1e-4);
    assert!((reverb_damping(1.0) - 0.416).abs() < 1e-6);
    assert_eq!(reverb_damping(0.0), 0.0);
    assert_eq!(reverb_dry_gain(0.0), 1.0);
    assert_eq!(reverb_dry_gain(REVERB_DRY_UNITY_MIX as f32), 1.0);
    assert!(reverb_dry_gain(0.03) < 1.0);
    assert_eq!(reverb_dry_gain(1.0), 0.0);
    assert!((reverb_dry_gain(0.5) - 0.708_41).abs() < 1e-5);
    assert_eq!(reverb_predelay_samples(250.0, 48000.0), 9600);
    assert_eq!(reverb_predelay_samples(f32::NAN, 48000.0), 0);
}

#[test]
fn a_fully_dry_reverb_passes_the_input_unchanged() {
    let input = burst(4800, &[0]);
    let output = render(&reverb(|r| r.mix = 0.0), &input);
    let plain = render(&with(|_| {}), &input);
    assert_eq!(output, plain);
}

#[test]
fn the_compressor_detector_reads_one_channel_3_db_below_both() {
    let level = |both: bool| {
        let controls = compressor(|c| {
            c.threshold_db = -60.0;
            c.ratio = 100.0;
        });
        let mut effects = Effects::new(&controls, RATE).unwrap();
        let mut reduction = 0.0;
        for n in 0..24000 {
            let v = (0.5 * (TAU * 440.0 * n as f64 / f64::from(RATE)).sin()) as f32;
            effects.process([v, if both { v } else { 0.0 }], &controls);
            reduction = effects.gain_reduction_db();
        }
        f64::from(reduction)
    };
    let difference = level(true) - level(false);
    assert!((difference - 3.01 * 0.99).abs() < 0.1, "{difference}");
}

#[test]
fn the_reverb_dry_gain_never_rises_as_the_mix_opens() {
    for step in 1..=100 {
        let (low, high) = (
            reverb_dry_gain((step - 1) as f32 / 100.0),
            reverb_dry_gain(step as f32 / 100.0),
        );
        assert!(high <= low && high <= 1.0, "{step}: {low} {high}");
    }
}

#[test]
fn the_first_reverb_arrival_is_the_scaled_sum_after_the_shortest_comb() {
    let input: Vec<[f32; 2]> = [[1.0, 1.0]]
        .into_iter()
        .chain(std::iter::repeat_n([0.0; 2], 2000))
        .collect();
    let output = left(&render(&reverb(|_| {}), &input));
    let first = output.iter().position(|v| v.abs() > 1e-9).unwrap();
    assert_eq!(first, 56 + 762);
    assert!((output[first] - 0.015).abs() < 1e-7, "{}", output[first]);
}

#[test]
fn a_sustained_full_scale_float_input_leaves_a_finite_reverb() {
    for mix in [0.0f32, 1.0] {
        let input: Vec<[f32; 2]> = std::iter::repeat_n([f32::MAX; 2], 20000)
            .chain(std::iter::repeat_n([0.0; 2], 4000))
            .collect();
        let controls = reverb(|r| {
            r.size = 1.0;
            r.mix = mix;
        });
        let output = render(&controls, &input);
        assert!(output.iter().flatten().all(|v| v.is_finite()), "{mix}");
    }
}

#[test]
fn a_dry_reverb_passes_the_float_maximum_and_zeroes_a_nan() {
    let controls = reverb(|r| r.mix = 0.0);
    let mut effects = Effects::new(&controls, RATE).unwrap();
    let out = effects
        .reverb
        .process([f32::MAX, f32::NAN], &controls.reverb);
    assert_eq!(out, [f32::MAX, 0.0]);
}

#[test]
fn a_nan_reaching_the_reverb_does_not_poison_its_tail() {
    let controls = reverb(|_| {});
    let mut effects = Effects::new(&controls, RATE).unwrap();
    effects.reverb.process([f32::NAN, 0.0], &controls.reverb);
    let tail: Vec<[f32; 2]> = (0..4000)
        .map(|n| {
            let v = if n == 0 { 1.0 } else { 0.0 };
            effects.reverb.process([v, v], &controls.reverb)
        })
        .collect();
    assert!(tail.iter().flatten().all(|v| v.is_finite()));
    assert!(tail.iter().flatten().any(|v| *v != 0.0));
}

#[test]
fn reverb_input_is_the_scaled_mono_sum() {
    let output = render(
        &reverb(|r| r.width = 0.0),
        &[[1.0, -1.0]]
            .into_iter()
            .chain(std::iter::repeat_n([0.0; 2], 4000))
            .collect::<Vec<_>>(),
    );
    assert!(output.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
}

fn delay(edit: impl FnOnce(&mut DelayControls)) -> Controls {
    with(|c| {
        c.delay = DelayControls {
            on: true,
            left_ms: 250.0,
            right_ms: 500.0,
            feedback: 0.5,
            ping_pong: false,
            low_cut_hz: 3.2325,
            high_cut_hz: 21120.0,
            smear: 0.0,
            spread: 0.0,
            width: 1.0,
            mix: 1.0,
        };
        edit(&mut c.delay);
    })
}

fn echoes(output: &[[f32; 2]], channel: usize, near_ms: &[f64]) -> Vec<(f64, f64)> {
    near_ms
        .iter()
        .map(|&ms| {
            let centre = 56 + (ms * f64::from(RATE) / 1000.0) as usize;
            let energy = |at: usize| {
                output[at..at + 29]
                    .iter()
                    .map(|f| f64::from(f[channel]).powi(2))
                    .sum::<f64>()
            };
            let best = (centre - 96..centre + 96)
                .max_by(|a, b| energy(*a).total_cmp(&energy(*b)))
                .unwrap();
            (
                (best - 56) as f64 * 1000.0 / f64::from(RATE),
                10.0 * energy(best).log10(),
            )
        })
        .collect()
}

#[test]
fn delay_echoes_land_on_time_and_fall_by_0_97_times_feedback_per_repeat() {
    for (feedback, step_db, tolerance) in [(0.5f32, -6.3, 0.5), (0.9, -1.2, 0.2)] {
        let output = render(&delay(|d| d.feedback = feedback), &burst(48000, &[0]));
        let left = echoes(&output, 0, &[250.0, 500.0, 750.0]);
        let right = echoes(&output, 1, &[500.0]);
        for (k, (ms, _)) in left.iter().enumerate() {
            assert!((ms - 250.0 * (k + 1) as f64).abs() < 1.0, "{left:?}");
        }
        assert!((right[0].0 - 500.0).abs() < 1.0);
        for pair in left.windows(2) {
            let step = pair[1].1 - pair[0].1;
            assert!((step - step_db).abs() < tolerance, "{feedback}: {step}");
        }
    }
}

#[test]
fn ping_pong_cross_feeds_the_lines_and_halves_the_first_echo() {
    let output = render(&delay(|d| d.ping_pong = true), &burst(96000, &[0]));
    let plain = render(&delay(|_| {}), &burst(96000, &[0]));
    let left = echoes(&output, 0, &[250.0, 750.0, 1000.0, 1500.0]);
    let right = echoes(&output, 1, &[500.0, 750.0, 1250.0, 1500.0]);
    for (found, expected) in left.iter().zip([250.0, 750.0, 1000.0, 1500.0]) {
        assert!((found.0 - expected).abs() < 1.0, "{left:?}");
    }
    for (found, expected) in right.iter().zip([500.0, 750.0, 1250.0, 1500.0]) {
        assert!((found.0 - expected).abs() < 1.0, "{right:?}");
    }
    let skipped = echoes(&output, 0, &[500.0])[0].1;
    assert!(skipped < left[0].1 - 60.0, "{skipped}");
    let first = left[0].1 - echoes(&plain, 0, &[250.0])[0].1;
    assert!((first + 6.0).abs() < 0.5, "{first}");
}

#[test]
fn ping_pong_spread_splits_the_input_between_the_lines_as_measured() {
    for (spread, pan_left, left, right) in [
        (0.0f32, true, 0.5, 0.0),
        (0.5, true, 0.75, 0.0),
        (1.0, true, 1.0, 0.0),
        (0.0, false, 0.0, 0.5),
        (0.5, false, 0.25, 0.25),
        (1.0, false, 0.5, 0.0),
    ] {
        let x = if pan_left { [1.0, 0.0] } else { [0.0, 1.0] };
        let [l, r] = ping_pong_inputs(x, spread);
        assert!(
            (l - left).abs() < 1e-12 && (r - right).abs() < 1e-12,
            "{spread} {pan_left}: {l} {r}"
        );
    }
}

#[test]
fn spread_carries_a_hard_left_input_into_the_right_line_only_through_feedback() {
    let input: Vec<[f32; 2]> = burst(48000, &[0]).iter().map(|f| [f[0], 0.0]).collect();
    let level = |controls: &Controls, channel: usize, ms: f64| {
        echoes(&render(controls, &input), channel, &[ms])[0].1
    };
    let plain = level(&delay(|d| d.feedback = 0.0), 0, 250.0);
    for (spread, ratio) in [(0.0f32, 0.5f64), (0.5, 0.75), (1.0, 1.0)] {
        let dry = delay(|d| {
            d.feedback = 0.0;
            d.ping_pong = true;
            d.spread = spread;
        });
        let found = level(&dry, 0, 250.0) - plain;
        assert!((found - db(ratio)).abs() < 0.2, "{spread}: {found}");
        assert!(level(&dry, 1, 500.0) < plain - 60.0);
        let fed = delay(|d| {
            d.feedback = 0.5;
            d.ping_pong = true;
            d.spread = spread;
        });
        let step = level(&fed, 1, 750.0) - level(&fed, 0, 250.0);
        assert!((step - db(0.97 * 0.5)).abs() < 0.3, "{spread}: {step}");
    }
}

#[test]
fn a_float_maximum_impulse_into_full_spread_ping_pong_leaves_a_finite_tail() {
    let controls = delay(|d| {
        d.ping_pong = true;
        d.spread = 1.0;
        d.feedback = 1.0;
        d.left_ms = 5.0;
        d.right_ms = 7.0;
    });
    let mut input = vec![[0.0f32; 2]; 9600];
    input[0] = [f32::MAX; 2];
    let output = render(&controls, &input);
    assert!(output.iter().flatten().all(|v| v.is_finite()));
}

#[test]
fn in_loop_high_cut_removes_more_highs_on_every_repeat() {
    let output = render(&delay(|d| d.high_cut_hz = 1300.0), &burst(48000, &[0]));
    let mut previous = f64::INFINITY;
    for k in 1..4 {
        let start = 56 + k * 12000 - 200;
        let window: Vec<f64> = output[start..start + 1600]
            .iter()
            .map(|f| f64::from(f[0]))
            .collect();
        let highs = band(&window, crate::filter::Response::HighPass, 4000.0);
        let ratio =
            highs.iter().map(|v| v * v).sum::<f64>() / window.iter().map(|v| v * v).sum::<f64>();
        assert!(ratio < previous, "{k}: {ratio}");
        previous = ratio;
    }
}

#[test]
fn half_wet_echoes_sit_13_3_db_below_full_wet() {
    let full = echoes(&render(&delay(|_| {}), &burst(24000, &[0])), 0, &[250.0]);
    let half = echoes(
        &render(&delay(|d| d.mix = 0.5), &burst(24000, &[0])),
        0,
        &[250.0],
    );
    let difference = half[0].1 - full[0].1;
    assert!((difference + 13.3).abs() < 0.3, "{difference}");
}

#[test]
fn zero_delay_width_sums_to_mono() {
    let output = render(
        &delay(|d| {
            d.width = 0.0;
            d.ping_pong = true;
        }),
        &burst(48000, &[0, 7000]),
    );
    for frame in &output {
        assert!((frame[0] - frame[1]).abs() <= 1e-6);
    }
}

#[test]
fn smear_spreads_each_echo_without_moving_its_onset() {
    let plain = left(&render(&delay(|d| d.feedback = 0.0), &burst(24000, &[0])));
    let smeared = left(&render(
        &delay(|d| {
            d.feedback = 0.0;
            d.smear = 1.0;
        }),
        &burst(24000, &[0]),
    ));
    let onset = |signal: &[f64]| signal.iter().position(|v| v.abs() > 1e-3).unwrap();
    assert_eq!(onset(&plain), onset(&smeared));
    let spread = |signal: &[f64]| {
        let energy: Vec<f64> = signal.iter().map(|v| v * v).collect();
        let total: f64 = energy.iter().sum();
        let peak = energy.iter().copied().fold(0.0, f64::max);
        peak / total
    };
    assert!(spread(&smeared) < 0.5 * spread(&plain));
}

fn compressor(edit: impl FnOnce(&mut CompressorControls)) -> Controls {
    with(|c| {
        c.compressor = CompressorControls {
            on: true,
            threshold_db: -20.0,
            ratio: 4.0,
            attack_ms: 10.0,
            release_ms: 100.0,
        };
        edit(&mut c.compressor);
    })
}

fn sine_level_db(controls: &Controls, level_db: f64) -> f64 {
    let amplitude = 10f64.powf(level_db / 20.0);
    let output = render(controls, &sine(440.0, amplitude, 24000));
    let tail: Vec<f64> = left(&output[19200..]);
    db(amplitude_at(&tail, 440.0))
}

#[test]
fn the_compressor_adds_makeup_below_the_knee_and_slopes_by_one_over_ratio_above() {
    let controls = compressor(|_| {});
    for level in [-40.0, -30.0, -20.0] {
        let gain = sine_level_db(&controls, level) - level;
        assert!((gain - 4.48).abs() < 0.2, "{level}: {gain}");
    }
    let slope = (sine_level_db(&controls, 0.0) - sine_level_db(&controls, -8.0)) / 8.0;
    assert!((slope - 0.25).abs() < 0.02, "{slope}");
    let knee = -14.1;
    let below = sine_level_db(&controls, knee - 0.5) - (knee - 0.5);
    let above = sine_level_db(&controls, knee + 2.0) - (knee + 2.0);
    assert!(
        (below - 4.48).abs() < 0.2 && above < below - 1.0,
        "{below} {above}"
    );
}

#[test]
fn a_ratio_of_100_nearly_limits_with_6_8_db_of_makeup() {
    let controls = compressor(|c| c.ratio = 100.0);
    let gain = sine_level_db(&controls, -30.0) + 30.0;
    assert!((gain - 6.8).abs() < 0.3, "{gain}");
    let slope = (sine_level_db(&controls, 0.0) - sine_level_db(&controls, -8.0)) / 8.0;
    assert!(slope < 0.05, "{slope}");
}

fn step_time_constant_ms(controls: &Controls, rising: bool) -> f64 {
    let (low, high) = (10f64.powf(-20.0 / 20.0), 10f64.powf(-10.5 / 20.0));
    let (first, second) = if rising { (low, high) } else { (high, low) };
    let frames = 48000;
    let input: Vec<[f32; 2]> = (0..frames)
        .map(|n| {
            let amplitude = if n < frames / 2 { first } else { second };
            let v = (amplitude * (TAU * 440.0 * n as f64 / f64::from(RATE)).sin()) as f32;
            [v, v]
        })
        .collect();
    let mut effects = Effects::new(controls, RATE).unwrap();
    let gains: Vec<f64> = input
        .iter()
        .map(|frame| {
            effects.process(*frame, controls);
            f64::from(effects.gain_reduction_db())
        })
        .collect();
    let (start, end) = (gains[frames / 2 - 1], gains[frames - 1]);
    let target = end + (start - end) / std::f64::consts::E;
    let crossing = (frames / 2..frames)
        .find(|&n| (gains[n] - target) * (start - target).signum() <= 0.0)
        .unwrap();
    (crossing - frames / 2) as f64 * 1000.0 / f64::from(RATE)
}

#[test]
fn compressor_attack_and_release_act_as_one_pole_time_constants() {
    for (attack, expected) in [(10.0f32, 12.0), (50.0, 50.0), (0.0, 4.5)] {
        let measured = step_time_constant_ms(&compressor(|c| c.attack_ms = attack), true);
        let tolerance = if attack == 0.0 { 2.0 } else { 0.2 * expected };
        assert!(
            (measured - expected).abs() < tolerance,
            "attack {attack}: {measured}"
        );
    }
    for (release, expected) in [(100.0f32, 88.0), (0.0, 4.5)] {
        let measured = step_time_constant_ms(&compressor(|c| c.release_ms = release), false);
        let tolerance = if release == 0.0 { 2.0 } else { 0.2 * expected };
        assert!(
            (measured - expected).abs() < tolerance,
            "release {release}: {measured}"
        );
    }
}

#[test]
fn the_compressor_sits_before_main_volume() {
    let controls = compressor(|_| {});
    let mut quiet = controls;
    quiet.main_volume = 0.5;
    let input = sine(440.0, 0.3, 9600);
    let (full, half) = (render(&controls, &input), render(&quiet, &input));
    for (a, b) in full.iter().zip(&half) {
        assert_eq!(a.map(|v| v * 0.5), *b);
    }
}

#[test]
fn switching_an_effect_fades_over_10_ms_and_restarts_it_from_silence() {
    let on = delay(|d| d.left_ms = 20.0);
    let off = with(|c| {
        c.delay = DelayControls {
            on: false,
            ..on.delay
        }
    });
    let mut effects = Effects::new(&on, RATE).unwrap();
    for frame in burst(2400, &[0]) {
        effects.process(frame, &on);
    }
    let fading: Vec<f32> = (0..480)
        .map(|_| effects.process([0.0; 2], &off)[0])
        .collect();
    assert!(fading.iter().any(|v| *v != 0.0));
    for _ in 0..10 {
        assert_eq!(effects.process([0.0; 2], &off), [0.0; 2]);
    }
    for _ in 0..4800 {
        assert_eq!(effects.process([0.0; 2], &on), [0.0; 2]);
    }
}

fn non_finite_controls() -> Controls {
    let mut controls = Controls::OFF;
    controls.distortion = DistortionControls {
        on: true,
        kind: DistortionKind::BitCrush,
        amount: f32::NAN,
        mix: f32::INFINITY,
    };
    controls.phaser = PhaserControls {
        on: true,
        center: f32::NAN,
        spread: f32::INFINITY,
        feedback: f32::NAN,
        lfo_gain: f32::NEG_INFINITY,
        rate_hz: f32::NAN,
        offset: f32::NAN,
        width: f32::NAN,
        mix: f32::NAN,
    };
    controls.chorus = ChorusControls {
        on: true,
        delay_ms: f32::NAN,
        depth: f32::INFINITY,
        rate_hz: f32::INFINITY,
        feedback: f32::NAN,
        dual: true,
        mix: 0.5,
    };
    controls.equalizer = TiltControls {
        on: true,
        slope: TiltSlope::TwoPole,
        bass_db: f32::NAN,
        bass_hz: f32::NAN,
        treble_db: f32::INFINITY,
        treble_hz: f32::NEG_INFINITY,
    };
    non_finite_tail(&mut controls);
    controls
}

fn non_finite_tail(controls: &mut Controls) {
    controls.reverb = ReverbControls {
        on: true,
        size: f32::NAN,
        damping: f32::NAN,
        width: f32::NAN,
        predelay_ms: f32::INFINITY,
        mix: f32::NAN,
    };
    controls.delay = DelayControls {
        on: true,
        left_ms: f32::NAN,
        right_ms: f32::INFINITY,
        feedback: f32::INFINITY,
        ping_pong: true,
        low_cut_hz: f32::NAN,
        high_cut_hz: f32::NAN,
        smear: f32::NAN,
        spread: f32::NAN,
        width: f32::NAN,
        mix: 1.0,
    };
    controls.compressor = CompressorControls {
        on: true,
        threshold_db: f32::NAN,
        ratio: f32::NAN,
        attack_ms: f32::NAN,
        release_ms: f32::NEG_INFINITY,
    };
    controls.main_volume = f32::NAN;
}

#[test]
fn non_finite_controls_keep_the_output_finite() {
    let mut controls = non_finite_controls();
    let output = render(&controls, &burst(4800, &[0, 2000]));
    assert!(output.iter().flatten().all(|v| v.is_finite()));
    controls.main_volume = 1.0;
    let output = render(&controls, &burst(4800, &[0, 2000]));
    assert!(output.iter().flatten().all(|v| v.is_finite()));
    assert!(output.iter().flatten().any(|v| *v != 0.0));
}

fn every_effect() -> Controls {
    let mut controls = distortion(DistortionKind::Overdrive, 0.5, 1.0);
    controls.phaser = phaser(|_| {}).phaser;
    controls.chorus = chorus(|_| {}).chorus;
    controls.equalizer = tilt(|t| t.bass_db = 6.0).equalizer;
    controls.reverb = reverb(|_| {}).reverb;
    controls.delay = delay(|d| d.mix = 0.5).delay;
    controls.compressor = compressor(|_| {}).compressor;
    controls
}

#[test]
fn non_finite_input_samples_are_treated_as_silence() {
    let controls = every_effect();
    let mut effects = Effects::new(&controls, RATE).unwrap();
    for frame in [[f32::NAN, f32::INFINITY], [f32::NEG_INFINITY, f32::NAN]] {
        assert!(
            effects
                .process(frame, &controls)
                .iter()
                .all(|v| v.is_finite())
        );
    }
    let output: Vec<[f32; 2]> = burst(4800, &[0])
        .into_iter()
        .map(|frame| effects.process(frame, &controls))
        .collect();
    assert!(output.iter().flatten().all(|v| v.is_finite()));
    assert!(output.iter().flatten().any(|v| *v != 0.0));
}

#[test]
fn every_effect_restarts_from_silence_after_switching_off_and_on() {
    let cases = [
        distortion(DistortionKind::Decimate, 1.0, 1.0),
        reverb(|_| {}),
        delay(|d| d.left_ms = 20.0),
        chorus(|c| c.feedback = 0.9),
        phaser(|p| p.feedback = 0.9),
    ];
    for on in cases {
        let mut off = on;
        off.distortion.on = false;
        off.phaser.on = false;
        off.chorus.on = false;
        off.reverb.on = false;
        off.delay.on = false;
        let mut effects = Effects::new(&on, RATE).unwrap();
        for frame in burst(2400, &[0, 2300]) {
            effects.process(frame, &on);
        }
        for _ in 0..960 {
            effects.process([0.0; 2], &off);
        }
        for _ in 0..4800 {
            assert_eq!(effects.process([0.0; 2], &on), [0.0; 2]);
        }
    }
}

#[test]
fn a_delay_switched_on_jumps_to_its_new_time_instead_of_gliding() {
    let before = delay(|d| d.left_ms = 250.0);
    let mut off = delay(|d| d.left_ms = 100.0);
    off.delay.on = false;
    let after = delay(|d| d.left_ms = 100.0);
    let mut effects = Effects::new(&before, RATE).unwrap();
    for _ in 0..480 {
        effects.process([0.0; 2], &before);
    }
    for _ in 0..960 {
        effects.process([0.0; 2], &off);
    }
    let output: Vec<[f32; 2]> = burst(9600, &[0])
        .into_iter()
        .map(|frame| effects.process(frame, &after))
        .collect();
    let landed = echoes(&output, 0, &[100.0]);
    assert!((landed[0].0 - 100.0).abs() < 0.1, "{landed:?}");
}

#[test]
fn a_chorus_delay_change_glides_instead_of_jumping() {
    let short = chorus(|c| {
        c.delay_ms = 5.0;
        c.depth = 0.0;
        c.mix = 1.0;
    });
    let mut long = short;
    long.chorus.delay_ms = 35.0;
    let input = sine(110.0, 1.0, 9600);
    let mut effects = Effects::new(&short, RATE).unwrap();
    let mut output = Vec::new();
    for (n, frame) in input.iter().enumerate() {
        let controls = if n < 4800 { &short } else { &long };
        output.push(effects.process(*frame, controls)[0]);
    }
    let largest_step = output[4000..]
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0f32, f32::max);
    assert!(largest_step < 0.05, "{largest_step}");
}

#[test]
fn switching_the_tilt_slope_starts_the_new_path_from_silence() {
    let two_pole = tilt(|t| {
        t.slope = TiltSlope::TwoPole;
        t.bass_db = 12.0;
    });
    let mut one_pole = two_pole;
    one_pole.equalizer.slope = TiltSlope::OnePole;
    let mut switched = Effects::new(&two_pole, RATE).unwrap();
    let mut fresh = Effects::new(&two_pole, RATE).unwrap();
    for frame in impulse(200) {
        switched.process(frame, &two_pole);
        fresh.process([0.0; 2], &two_pole);
    }
    for _ in 0..200 {
        switched.process([0.0; 2], &one_pole);
        fresh.process([0.0; 2], &one_pole);
    }
    for frame in impulse(2400) {
        assert_eq!(
            switched.process(frame, &two_pole),
            fresh.process(frame, &two_pole)
        );
    }
}

#[test]
fn the_chain_runs_from_8_khz_to_192_khz_and_refuses_lower_rates() {
    let controls = every_effect();
    assert!(Effects::new(&controls, 7999.0).is_none());
    for rate in [8000.0, 44100.0, 96000.0, 192_000.0] {
        let mut effects = Effects::new(&controls, rate).unwrap();
        let output: Vec<[f32; 2]> = burst(9600, &[0, 4000])
            .into_iter()
            .map(|frame| effects.process(frame, &controls))
            .collect();
        assert!(output.iter().flatten().all(|v| v.is_finite()), "{rate}");
        assert!(output.iter().flatten().any(|v| *v != 0.0), "{rate}");
    }
}

#[test]
fn a_quiet_main_volume_never_leaves_subnormal_samples() {
    let controls = with(|c| c.main_volume = 0.01);
    let input = vec![[1e-37f32, -1e-37]; 200];
    for frame in render(&controls, &input) {
        assert_eq!(frame, [0.0; 2]);
    }
}

#[test]
fn restart_takes_the_switches_straight_to_the_given_controls() {
    let on = distortion(DistortionKind::Overdrive, 0.8, 1.0);
    let input = sine(110.0, 0.5, 2000);
    let fresh = render(&on, &input);
    let mut effects = Effects::new(&Controls::OFF, RATE).unwrap();
    for frame in burst(2400, &[0]) {
        effects.process(frame, &Controls::OFF);
    }
    effects.restart(&on);
    let restarted: Vec<[f32; 2]> = input
        .iter()
        .map(|frame| effects.process(*frame, &on))
        .collect();
    assert_eq!(restarted, fresh);
}

#[test]
fn makeup_holds_its_measured_value_below_a_minus_30_db_threshold() {
    let edge = compressor_makeup_db(-30.0, 100.0);
    assert!((edge - 11.24).abs() < 0.02, "{edge}");
    assert_eq!(compressor_makeup_db(-60.0, 100.0), edge);
    assert_eq!(compressor_makeup_db(-45.0, 100.0), edge);
    assert!(compressor_makeup_db(-29.0, 100.0) < edge);
}
