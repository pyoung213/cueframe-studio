mod golden;

use dsp::delay::{FractionalDelay, Interpolation};
use dsp::ramp::LinearRamp;
use dsp::subnormal::flush_subnormal;
use dsp::taper::{LogRange, gain_to_db};
use golden::{GoldenBlock, assert_matches_golden, assert_matches_golden_per_case};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ramp {
    steps: u32,
    target: f32,
}

#[test]
fn linear_ramps_match_the_reference_within_one_float_epsilon() {
    assert_matches_golden(
        GoldenBlock {
            name: "smoothing",
            prepare: |p: Ramp, _| {
                let mut ramp = LinearRamp::new(0.0);
                ramp.set_target(p.target, p.steps);
                move |input: [f32; 2]| {
                    let gain = ramp.next_value();
                    input.map(|sample| sample * gain)
                }
            },
        },
        f32::EPSILON,
    );
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TaperMode {
    Db,
    Hz,
    GainToDb,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Taper {
    mode: TaperMode,
}

#[test]
fn tapers_match_reference_in_native_units() {
    assert_matches_golden_per_case(
        GoldenBlock {
            name: "tapers",
            prepare: |p: Taper, _| {
                let frequency = LogRange::new(20.0, 20000.0).unwrap();
                let gain = LogRange::from_db(-60.0, 6.0).unwrap();
                move |input: [f32; 2]| {
                    input.map(|sample| match p.mode {
                        TaperMode::Hz => frequency.value_at(sample),
                        TaperMode::Db => gain.value_at(sample),
                        TaperMode::GainToDb => gain_to_db(sample.abs().max(1e-6)),
                    })
                }
            },
        },
        |p| match p.mode {
            TaperMode::Hz | TaperMode::Db => (0.0, 2.0 * f32::EPSILON),
            TaperMode::GainToDb => (2e-5, 0.0),
        },
    );
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoParameters {}

#[test]
fn denormal_magnitudes_match_the_ieee_threshold() {
    assert_matches_golden(
        GoldenBlock {
            name: "denormal",
            prepare: |_: NoParameters, _| |frame: [f32; 2]| frame.map(flush_subnormal),
        },
        0.0,
    );
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Method {
    Lagrange,
    Allpass,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delay {
    method: Method,
    delay_samples: f32,
}

#[test]
fn delay_lines_match_scipy_fir_and_iir_renders() {
    assert_matches_golden(
        GoldenBlock {
            name: "delay",
            prepare: |p: Delay, _| {
                let mode = match p.method {
                    Method::Lagrange => Interpolation::Lagrange,
                    Method::Allpass => Interpolation::Allpass,
                };
                let mut channels = std::array::from_fn::<_, 2, _>(|_| {
                    let mut delay = FractionalDelay::new(6, mode).unwrap();
                    assert!(delay.set_delay(p.delay_samples));
                    delay
                });
                move |[left, right]: [f32; 2]| {
                    [channels[0].process(left), channels[1].process(right)]
                }
            },
        },
        2.0 * f32::EPSILON,
    );
}
