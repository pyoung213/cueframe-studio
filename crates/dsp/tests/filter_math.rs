use dsp::filter::{Biquad, Design, Response, StateVariable};

const SAMPLE_RATE_HZ: f32 = 48000.;
const CENTER_HZ: f32 = 3000.;
const Q: f32 = std::f32::consts::FRAC_1_SQRT_2;

fn impulse_magnitudes(mut process: impl FnMut(f32) -> f32) -> [f64; 3] {
    let mut bins = [(0.0, 0.0); 3];
    for n in 0..1024 {
        let sample = f64::from(process(if n == 0 { 1.0 } else { 0.0 }));
        for ((re, im), hz) in
            bins.iter_mut()
                .zip([0., f64::from(CENTER_HZ), f64::from(SAMPLE_RATE_HZ) * 0.5])
        {
            let theta = std::f64::consts::TAU * hz * f64::from(n) / f64::from(SAMPLE_RATE_HZ);
            *re += sample * theta.cos();
            *im -= sample * theta.sin();
        }
    }
    bins.map(|(re, im)| re.hypot(im))
}

#[test]
fn filter_responses_have_the_analytic_dc_center_and_nyquist_gains() {
    let q = f64::from(Q);
    let gain = 2.0;
    let gain_db = 20.0 * 2.0f32.log10();
    for (mode, expected) in [
        (Response::LowPass, [1.0, q, 0.0]),
        (Response::HighPass, [0.0, q, 1.0]),
        (Response::BandPass, [0.0, 1.0, 0.0]),
        (Response::Notch, [1.0, 0.0, 1.0]),
        (Response::AllPass, [1.0; 3]),
        (Response::Peak { gain_db }, [1.0, gain, 1.0]),
        (Response::LowShelf { gain_db }, [gain, gain.sqrt(), 1.0]),
        (Response::HighShelf { gain_db }, [1.0, gain.sqrt(), gain]),
    ] {
        let design = Design::new(mode, CENTER_HZ, Q, SAMPLE_RATE_HZ).unwrap();
        let mut biquad = Biquad::new(design).unwrap();
        let mut svf = StateVariable::new(design);
        for measured in [
            impulse_magnitudes(|x| biquad.process(x)),
            impulse_magnitudes(|x| svf.process(x)),
        ] {
            for (actual, target) in measured.into_iter().zip(expected) {
                assert!(
                    (actual - target).abs() <= 2e-6,
                    "actual {actual}, expected {target}"
                );
            }
        }
    }
}

#[test]
fn invalid_designs_are_rejected_and_reset_removes_the_tail() {
    for (hz, q, fs) in [
        (0.0, Q, SAMPLE_RATE_HZ),
        (24000.0, Q, SAMPLE_RATE_HZ),
        (1.0, 0.0, SAMPLE_RATE_HZ),
        (1.0, Q, f32::NAN),
    ] {
        assert!(Design::new(Response::LowPass, hz, q, fs).is_none());
    }
    assert!(
        Design::new(
            Response::Peak {
                gain_db: f32::INFINITY
            },
            CENTER_HZ,
            Q,
            SAMPLE_RATE_HZ
        )
        .is_none()
    );
    let design = Design::new(Response::LowPass, CENTER_HZ, Q, SAMPLE_RATE_HZ).unwrap();
    let mut biquad = Biquad::new(design).unwrap();
    let mut svf = StateVariable::new(design);
    biquad.process(1.0);
    svf.process(1.0);
    biquad.reset();
    svf.reset();
    assert_eq!(biquad.process(0.0), 0.0);
    assert_eq!(svf.process(0.0), 0.0);
}

#[test]
fn filter_impulse_tails_decay_below_minus_120_dbfs_without_subnormal_outputs() {
    let design = Design::new(Response::LowPass, 400.0, 2.0, SAMPLE_RATE_HZ).unwrap();
    let mut rbj = Biquad::new(design).unwrap();
    let mut tpt = StateVariable::new(design);
    for n in 0..16384 {
        let input = if n == 0 { 1.0 } else { 0.0 };
        for output in [rbj.process(input), tpt.process(input)] {
            assert!(output.is_finite() && !output.is_subnormal());
            if n >= 4096 {
                assert!(output.abs() < 1e-6);
            }
        }
    }
}

#[test]
fn retuning_preserves_filter_history_and_an_unstable_biquad_update_leaves_it_untouched() {
    let design = Design::new(Response::LowPass, CENTER_HZ, Q, SAMPLE_RATE_HZ).unwrap();
    let updated = Design::new(Response::HighPass, 900.0, 0.9, SAMPLE_RATE_HZ).unwrap();
    let unstable = Design::new(Response::LowPass, CENTER_HZ, f32::MAX, SAMPLE_RATE_HZ).unwrap();
    let mut biquad = Biquad::new(design).unwrap();
    let mut control = Biquad::new(design).unwrap();
    let mut svf = StateVariable::new(design);
    biquad.process(1.0);
    control.process(1.0);
    svf.process(1.0);
    assert!(!biquad.set_design(unstable));
    for sample in [1.0, 0.0, -0.5] {
        assert_eq!(biquad.process(sample), control.process(sample));
    }
    assert!(biquad.set_design(updated));
    svf.set_design(updated);
    assert!(biquad.process(0.0).abs() > 1e-3);
    assert!(svf.process(0.0).abs() > 1e-3);
    biquad.reset();
    svf.reset();
    let mut fresh_biquad = Biquad::new(updated).unwrap();
    let mut fresh_svf = StateVariable::new(updated);
    for sample in [1.0, 0.0, 0.0, 0.0] {
        assert_eq!(biquad.process(sample), fresh_biquad.process(sample));
        assert_eq!(svf.process(sample), fresh_svf.process(sample));
    }
}

#[test]
fn analytic_magnitude_matches_the_measured_impulse_response() {
    let gain_db = 7.5;
    for mode in [
        Response::LowPass,
        Response::HighPass,
        Response::BandPass,
        Response::Notch,
        Response::AllPass,
        Response::Peak { gain_db },
        Response::LowShelf { gain_db },
        Response::HighShelf { gain_db },
    ] {
        let design = Design::new(mode, CENTER_HZ, 1.3, SAMPLE_RATE_HZ).unwrap();
        let mut svf = StateVariable::new(design);
        let measured = impulse_magnitudes(|x| svf.process(x));
        for (actual, hz) in measured
            .into_iter()
            .zip([1e-3, CENTER_HZ, SAMPLE_RATE_HZ * 0.5 - 1e-3])
        {
            let analytic = design.magnitude_at(hz, SAMPLE_RATE_HZ);
            assert!(
                (actual - analytic).abs() <= 2e-5,
                "{hz} Hz: measured {actual}, analytic {analytic}"
            );
        }
    }
}
