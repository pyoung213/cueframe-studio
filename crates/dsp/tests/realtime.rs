use dsp::compressor::{Compressor, Controls as CompressorControls, Detection};
use dsp::delay::{FractionalDelay, Interpolation};
use dsp::drums::{Drum, Kit, Settings as DrumSettings};
use dsp::dynamics::{GainComputer, Lookahead, PeakDetector, RmsDetector, TruePeak};
use dsp::echo::{Controls as EchoControls, Echo};
use dsp::epiano::{Settings as EpianoSettings, Synth as EpianoSynth};
use dsp::equalizer::{BANDS, Band, Equalizer, SHAPES};
use dsp::filter::ladder::{Ladder, Settings as LadderSettings, Tap};
use dsp::filter::moog::{Moog, Settings as MoogSettings, Tap as MoogTap};
use dsp::filter::{Biquad, Design, Response, StateVariable};
use dsp::fm::{OperatorSettings, Patch as FmPatch, Synth as FmSynth};
use dsp::limiter::{Controls as LimiterControls, Limiter};
use dsp::modal::{Model as ModalModel, Settings as ModalSettings, Synth as ModalSynth};
use dsp::modulation::{
    AdsrTimes, Envelope, EnvelopeCurve, Lfo, LfoShape, ModMatrix, Rate, Retrigger, Route,
};
use dsp::modulator::{Controls as ModulatorControls, Mode as ModulatorMode, Modulator};
use dsp::multiband::{Band as MultibandBand, Controls as MultibandControls, Multiband};
use dsp::oscillator::unison::{Drift, Settings as UnisonSettings, Unison};
use dsp::oscillator::{
    MinBlep, MinPhaseOscillator, MinPhaseShape, Oscillator, PinkNoise, Shape, Wavetable,
    WavetableOscillator, WhiteNoise,
};
use dsp::oversample::Oversampler;
use dsp::ramp::LinearRamp;
use dsp::reverb::{Controls as ReverbControls, Reverb};
use dsp::saturator::{Controls, Saturator};
use dsp::shaper::{AntialiasedShaper, Curve};
use dsp::strings::{Body, BodySettings, PluckedString, Settings as StringSettings};
use dsp::synth::effects::{Controls as EffectsControls, DistortionKind, Effects, TiltSlope};
use dsp::synth::{
    Destination, FilterInput, GlideMode, ModRoute, ModSource, Patch, Synth, Target,
    Waveform as SynthWaveform,
};
use dsp::taper::{LogRange, gain_to_db};
use dsp::transient::{Controls as TransientControls, TransientShaper};
use dsp::voice::{
    BlockSplitter, Controllers, Event, Glide, MonoVoice, Note, SUSTAIN_CONTROL, Steal,
    VoiceAllocator,
};
use dsp::wavetable::{
    Destination as WavetableDestination, FactoryTable, ModRoute as WavetableRoute,
    Patch as WavetablePatch, Source as WavetableSource, Synth as WavetableSynth, table_exchange,
};
use nice_assert_no_alloc::assert_no_alloc;
use std::hint::black_box;

#[global_allocator]
static ALLOCATOR: nice_assert_no_alloc::AllocDisabler = nice_assert_no_alloc::AllocDisabler;

const RATE_HZ: f32 = 48000.0;
const FRAMES: usize = 128;

fn ramped_samples() -> [f32; FRAMES] {
    let mut ramp = LinearRamp::new(0.0);
    ramp.set_target(1.0, 63);
    let taper = LogRange::from_db(-60.0, 6.0).unwrap();
    std::array::from_fn(|_| taper.value_at(ramp.next_value()))
}

#[test]
fn filters_and_delays_allocate_nothing_per_sample() {
    let design = Design::new(Response::LowPass, 1000.0, 0.707, RATE_HZ).unwrap();
    let mut biquad = Biquad::new(design).unwrap();
    let mut svf = StateVariable::new(design);
    let mut delays = [Interpolation::Lagrange, Interpolation::Allpass].map(|mode| {
        let mut delay = FractionalDelay::new(8, mode).unwrap();
        assert!(delay.set_delay(3.125));
        delay
    });
    let samples = ramped_samples();
    assert_no_alloc(|| {
        assert!(biquad.set_design(design));
        svf.set_design(design);
        for sample in samples {
            black_box(biquad.process(sample));
            black_box(svf.process(sample));
            for delay in &mut delays {
                black_box(delay.process(sample));
            }
        }
    });
}

#[test]
fn shapers_oversamplers_and_the_saturator_allocate_nothing_per_sample() {
    let mut shapers = [
        Curve::Tanh,
        Curve::SoftClip,
        Curve::HardClip,
        Curve::BiasedTanh { bias: 0.4 },
    ]
    .map(AntialiasedShaper::new);
    let mut oversamplers = [1, 2, 4, 8].map(|factor| Oversampler::new(factor).unwrap());
    let mut high = [0.0; 8];
    let mut saturator = Saturator::new(Curve::Tanh, 4, RATE_HZ).unwrap();
    let mut controls = Controls::NEUTRAL;
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for sample in samples {
            for shaper in &mut shapers {
                black_box(shaper.process(sample * 4.0));
            }
            for oversampler in &mut oversamplers {
                oversampler.upsample(sample, &mut high);
                black_box(oversampler.downsample(&high));
            }
            controls.tilt_db = sample;
            black_box(saturator.process(sample, controls));
        }
        for (factor, curve) in [(8, Curve::HardClip), (1, Curve::SoftClip)] {
            assert!(saturator.set_factor(factor));
            saturator.set_curve(curve);
            black_box(saturator.process(0.5, controls));
        }
    });
}

#[test]
fn dynamics_allocate_nothing_per_sample() {
    let mut peak = PeakDetector::new(1.0, 50.0, RATE_HZ).unwrap();
    let mut rms = RmsDetector::new(10.0, RATE_HZ).unwrap();
    let computer = GainComputer::new(-12.0, 4.0, 6.0).unwrap();
    let mut lookahead = Lookahead::new(64).unwrap();
    let mut true_peak = TruePeak::new();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        assert!(peak.set_times(2.0, 80.0, RATE_HZ));
        assert!(rms.set_time_constant(30.0, RATE_HZ));
        for sample in samples {
            let level = peak.process(sample).max(rms.process(sample));
            black_box(computer.gain_db(gain_to_db(level)));
            black_box(lookahead.process(sample));
            black_box(true_peak.process(sample));
        }
    });
}

#[test]
fn oscillators_allocate_nothing_per_sample() {
    let mut oscillator = Oscillator::new(Shape::Saw);
    oscillator.set_frequency(1500.0, RATE_HZ);
    let (mut white, mut pink) = (WhiteNoise::new(1), PinkNoise::new(2));
    let table = Wavetable::new(&[vec![0.5; 64], vec![-0.5; 64]]).unwrap();
    let mut wavetable = WavetableOscillator::new();
    assert_no_alloc(|| {
        oscillator.set_shape(Shape::Pulse { width: 0.3 });
        oscillator.set_sync(Some(700.0), RATE_HZ);
        oscillator.retrigger(0.25);
        wavetable.set_frequency(3000.0, RATE_HZ);
        wavetable.set_position(0.4);
        for _ in 0..FRAMES {
            black_box(oscillator.process() + white.process() + pink.process());
            black_box(wavetable.process(&table));
        }
    });
}

#[test]
fn unison_allocates_nothing_per_sample() {
    let mut unison = Unison::new(Shape::Saw);
    let mut drift = Drift::new(9);
    assert_no_alloc(|| {
        unison.set_settings(UnisonSettings {
            voices: 8,
            detune: 0.6,
            spread: 1.0,
        });
        let cents = drift.next_cents(0.015);
        unison.set_frequency((220.0 * (cents / 1200.0).exp2()) as f32, RATE_HZ);
        unison.retrigger(0.0);
        for _ in 0..FRAMES {
            black_box(unison.process());
        }
    });
}

#[test]
fn min_phase_oscillators_allocate_nothing_per_sample() {
    let table = std::sync::Arc::new(MinBlep::new());
    let mut oscillator = MinPhaseOscillator::new(table, MinPhaseShape::Saw);
    oscillator.set_frequency(1500.0, RATE_HZ);
    assert_no_alloc(|| {
        oscillator.set_shape(MinPhaseShape::FallingRamp);
        oscillator.set_frequency(9000.0, RATE_HZ);
        oscillator.set_invert(true);
        oscillator.retrigger(0.25);
        oscillator.reset(0.5);
        for _ in 0..FRAMES {
            black_box(oscillator.process());
        }
    });
}

#[test]
fn voice_handling_allocates_nothing_per_event() {
    let mut voices = VoiceAllocator::<16>::new(Steal::Quietest);
    let mut mono = MonoVoice::new(true, Glide::Always);
    let mut controllers = Controllers::new(2.0);
    assert_no_alloc(|| {
        mono.set_glide(Glide::Always, 30.0, RATE_HZ);
        let mut splitter = BlockSplitter::new(FRAMES);
        for key in 0..40 {
            black_box(voices.note_on(Note { channel: 0, key }, 0.5, |voice| voice as f32));
            black_box(mono.note_on(key, 0.5));
            controllers.apply(Event::Control {
                number: SUSTAIN_CONTROL,
                value: 1.0,
            });
            voices.set_sustain(controllers.sustain(), black_box_voice);
            black_box(voices.note_off(Note {
                channel: 0,
                key: key / 2,
            }));
            black_box(splitter.until(usize::from(key) * 3));
            black_box(mono.next_pitch_semitones());
        }
        voices.release_all(black_box_voice);
        black_box(splitter.rest());
    });
}

fn black_box_voice(voice: usize) {
    black_box(voice);
}

#[test]
fn modulation_allocates_nothing_per_sample() {
    let mut envelope = Envelope::new(EnvelopeCurve::Exponential, Retrigger::FromCurrent);
    let mut lfo = Lfo::new(LfoShape::SampleAndHold, 5);
    let mut matrix = ModMatrix::<2, 2, 4>::new(5.0, RATE_HZ);
    let route = Route {
        source: 0,
        destination: 1,
        amount: 0.5,
    };
    assert_no_alloc(|| {
        envelope.set_times(
            AdsrTimes {
                attack_ms: 1.0,
                decay_ms: 1.0,
                sustain: 0.5,
                release_ms: 1.0,
            },
            RATE_HZ,
        );
        lfo.set_rate(Rate::Beats(0.25), 140.0, RATE_HZ);
        lfo.align(3.5);
        envelope.note_on();
        assert!(matrix.set_route(0, Some(route)));
        for frame in 0..FRAMES {
            if frame == FRAMES / 2 {
                envelope.note_off();
                assert!(matrix.set_route(0, None));
            }
            matrix.write_source(0, envelope.process());
            matrix.set_source(1, lfo.process());
            black_box(matrix.process());
        }
    });
}

#[test]
fn modulation_extensions_allocate_nothing_per_sample() {
    let mut envelope = Envelope::new(EnvelopeCurve::Normalised, Retrigger::FromZero);
    let mut lfos =
        [LfoShape::Random, LfoShape::Chaos, LfoShape::TriSaw].map(|shape| Lfo::new(shape, 9));
    assert_no_alloc(|| {
        envelope.set_curve_constant(3.0);
        envelope.set_squared(true);
        for lfo in &mut lfos {
            lfo.set_rate(Rate::Hz(7.0), 120.0, RATE_HZ);
            lfo.retrigger();
        }
        envelope.note_on();
        for frame in 0..FRAMES {
            envelope.set_times(
                AdsrTimes {
                    attack_ms: 1.0,
                    decay_ms: 1.0,
                    sustain: if frame < FRAMES / 4 { 0.5 } else { 0.7 },
                    release_ms: 1.0,
                },
                RATE_HZ,
            );
            if frame == FRAMES / 2 {
                envelope.note_off();
                lfos.iter_mut().for_each(Lfo::retrigger);
            }
            black_box(envelope.process());
            lfos.iter_mut().for_each(|lfo| _ = black_box(lfo.process()));
        }
    });
}

#[test]
fn the_equalizer_allocates_nothing_while_retuning_and_switching_shapes() {
    let mut bands = [Band::OFF; BANDS];
    let mut equalizer = Equalizer::new(&bands, RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, &sample) in samples.iter().enumerate() {
            for (number, band) in bands.iter_mut().enumerate() {
                band.enabled = (index + number) % 40 < 30;
                band.shape = SHAPES[(index / 16 + number) % SHAPES.len()];
                band.stages = 1 + (index / 32 + number) % 4;
                band.frequency_hz = 100.0 + 10_000.0 * sample;
                band.gain_db = 12.0 * sample;
            }
            black_box(equalizer.process([sample, -sample], &bands, 0.5));
        }
        equalizer.reset();
    });
}

#[test]
fn the_compressor_allocates_nothing_while_its_controls_move() {
    let base = CompressorControls {
        threshold_db: -20.0,
        ratio: 4.0,
        ..CompressorControls::NEUTRAL
    };
    let mut compressor = Compressor::new(base, RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, &sample) in samples.iter().enumerate() {
            let controls = CompressorControls {
                threshold_db: -40.0 * sample,
                attack_ms: 0.1 + sample,
                detection: if index % 2 == 0 {
                    Detection::Peak
                } else {
                    Detection::Rms
                },
                sidechain_hpf_hz: (index % 3 == 0).then_some(50.0 + 200.0 * sample),
                auto_makeup: index % 5 == 0,
                ..base
            };
            black_box(compressor.process([sample, -sample], controls));
        }
        compressor.reset();
    });
}

#[test]
fn the_echo_allocates_nothing_while_its_time_and_filters_move() {
    let mut echo = Echo::new(EchoControls::NEUTRAL, RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, &sample) in samples.iter().enumerate() {
            let controls = EchoControls {
                time_ms: 1.0 + 3000.0 * sample,
                feedback: sample,
                low_cut_hz: 20.0 + 500.0 * sample,
                high_cut_hz: 20_000.0 - 15_000.0 * sample,
                drive_db: 24.0 * sample,
                ping_pong: index % 2 == 0,
                duck_db: 12.0,
                mix: 0.5,
            };
            black_box(echo.process([sample, -sample], controls));
        }
        echo.snap_time(100.0);
        echo.reset();
    });
}

#[test]
fn the_limiter_allocates_nothing_while_its_controls_move() {
    let mut limiter = Limiter::new(LimiterControls::NEUTRAL, RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for &sample in &samples {
            let controls = LimiterControls {
                input_db: 24.0 * sample,
                ceiling_db: -12.0 * sample,
                release_ms: 1.0 + 999.0 * sample,
            };
            black_box(limiter.process([sample, -sample], controls));
        }
        limiter.reset();
    });
}

#[test]
fn the_modulator_allocates_nothing_while_its_mode_and_controls_move() {
    let mut modulator = Modulator::new(ModulatorControls::NEUTRAL, RATE_HZ).unwrap();
    let samples = ramped_samples();
    let modes = [
        ModulatorMode::Chorus,
        ModulatorMode::Flanger,
        ModulatorMode::Phaser,
    ];
    assert_no_alloc(|| {
        for (index, &sample) in samples.iter().enumerate() {
            let controls = ModulatorControls {
                mode: modes[index / 64 % 3],
                rate_hz: 0.01 + 19.0 * sample,
                depth: sample,
                feedback: 0.9 * sample,
                spread: sample,
                mix: 0.5,
            };
            black_box(modulator.process([sample, -sample], controls));
        }
        modulator.reset();
    });
}

#[test]
fn the_reverb_allocates_nothing_while_its_controls_move() {
    let mut reverb = Reverb::new(ReverbControls::NEUTRAL, RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, &sample) in samples.iter().enumerate() {
            let controls = ReverbControls {
                predelay_ms: 200.0 * sample,
                size: 0.5 + 1.5 * sample,
                decay_s: 0.1 + 29.0 * sample,
                damping_hz: 1000.0 + 20_000.0 * sample,
                modulation: sample,
                freeze: index % 100 < 10,
                mix: 0.5,
            };
            black_box(reverb.process([sample, -sample], controls));
        }
        reverb.reset();
    });
}

#[test]
fn the_transient_shaper_allocates_nothing_while_its_controls_move() {
    let mut shaper = TransientShaper::new(RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for &sample in &samples {
            let controls = TransientControls {
                attack: 2.0 * sample - 1.0,
                sustain: 1.0 - 2.0 * sample,
                output_db: 24.0 * sample - 12.0,
                mix: sample,
            };
            black_box(shaper.process([sample, -sample], controls));
        }
        shaper.reset();
    });
}

#[test]
fn the_multiband_allocates_nothing_while_its_crossovers_move() {
    let mut multiband = Multiband::new(MultibandControls::NEUTRAL, RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for &sample in &samples {
            let band = MultibandBand {
                threshold_db: -40.0 * sample,
                ratio: 1.0 + 19.0 * sample,
                attack_ms: 0.1 + 50.0 * sample,
                release_ms: 5.0 + 500.0 * sample,
                makeup_db: 12.0 * sample,
            };
            let controls = MultibandControls {
                low_hz: 40.0 + 960.0 * sample,
                high_hz: 1000.0 + 11_000.0 * sample,
                bands: [band; 3],
                mix: sample,
                output_db: 24.0 * sample - 12.0,
            };
            black_box(multiband.process([sample, -sample], controls));
        }
        multiband.reset();
    });
}

#[test]
fn the_moog_ladder_allocates_nothing_while_its_controls_move() {
    let mut filters = [1, 2, 4].map(|factor| Moog::new(RATE_HZ, factor).unwrap());
    let samples = ramped_samples();
    let taps = [
        MoogTap::LowPass12,
        MoogTap::LowPass24,
        MoogTap::BandPass12,
        MoogTap::BandPass24,
        MoogTap::HighPass12,
        MoogTap::HighPass24,
    ];
    assert_no_alloc(|| {
        for filter in &mut filters {
            for (n, &sample) in samples.iter().enumerate() {
                let settings = MoogSettings {
                    cutoff_hz: 20.0 + 15_000.0 * sample,
                    resonance: 1.2 * sample,
                    drive: sample,
                    compensation: 1.0 - sample,
                    tap: taps[n % taps.len()],
                };
                black_box(filter.process(sample, settings));
            }
            filter.reset();
        }
    });
}

#[test]
fn the_ladder_allocates_nothing_while_its_controls_move() {
    let mut ladder = Ladder::new(RATE_HZ).unwrap();
    let samples = ramped_samples();
    let taps = [
        Tap::LowPass12,
        Tap::LowPass24,
        Tap::BandPass12,
        Tap::BandPass24,
        Tap::HighPass12,
        Tap::HighPass24,
    ];
    assert_no_alloc(|| {
        for (n, &sample) in samples.iter().enumerate() {
            let settings = LadderSettings {
                cutoff_hz: 20.0 + 15_000.0 * sample,
                resonance: 2.0 * sample,
                drive: sample,
                warm: n % 2 == 0,
                tap: taps[n % taps.len()],
            };
            black_box(ladder.process(sample, settings));
        }
        ladder.reset();
    });
}

#[test]
fn the_drum_kit_allocates_nothing_while_it_plays_chokes_and_retunes() {
    let mut kit = Kit::new(RATE_HZ, 7).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, sample) in samples.into_iter().enumerate() {
            let drum = Drum::ALL[index % Drum::ALL.len()];
            if index % 16 == 0 {
                kit.set(
                    drum,
                    DrumSettings {
                        level: sample,
                        tune_semitones: 24.0 * sample - 12.0,
                        decay_ms: 10.0 + 500.0 * sample,
                        tone: sample,
                    },
                );
                kit.trigger(drum, sample);
            }
            if index == 100 {
                kit.choke(Drum::OpenHat);
            }
            black_box(kit.process_voices());
            black_box(kit.process());
        }
        kit.reset();
    });
}

#[test]
fn the_fm_synth_allocates_nothing_while_notes_and_patches_change() {
    let mut synth = FmSynth::<16>::new(RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, sample) in samples.into_iter().enumerate() {
            if index % 8 == 0 {
                synth.set_patch(&FmPatch {
                    algorithm: index / 8,
                    feedback: sample,
                    operators: [OperatorSettings {
                        fixed: index % 16 == 0,
                        ratio: 1.0 + 7.0 * sample,
                        fixed_hz: 100.0 + 900.0 * sample,
                        detune_cents: 20.0 * sample,
                        level: sample,
                        velocity_sensitivity: sample,
                        envelope: AdsrTimes {
                            attack_ms: 2.0 * sample,
                            decay_ms: 50.0 * sample,
                            sustain: sample,
                            release_ms: 10.0,
                        },
                    }; 4],
                });
                let key = (index / 4) as u8 + 40;
                synth.note_on(Note { channel: 0, key }, sample);
                synth.set_bend(sample - 0.5);
            }
            if index % 24 == 0 {
                synth.note_off(Note {
                    channel: 0,
                    key: (index / 8) as u8 + 40,
                });
            }
            synth.set_sustain(index % 32 < 16);
            black_box(synth.process());
        }
        synth.release_all();
        black_box(synth.is_active());
        synth.reset();
    });
}

#[test]
fn the_modal_synth_allocates_nothing_while_it_strikes_damps_and_retunes() {
    let mut synth = ModalSynth::<8>::new(RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, sample) in samples.into_iter().enumerate() {
            if index % 8 == 0 {
                synth.set(ModalSettings {
                    model: ModalModel::from_index(index / 8),
                    hardness: sample,
                    position: 0.5 * sample,
                    decay_s: 0.1 + 4.0 * sample,
                    damping: sample,
                    release_s: 0.05,
                    tube: sample,
                    tremolo_rate_hz: 6.0 * sample,
                    tremolo_depth: sample,
                });
                synth.note_on(
                    Note {
                        channel: 0,
                        key: (index / 4) as u8 + 30,
                    },
                    sample,
                );
            }
            if index % 24 == 0 {
                synth.note_off(Note {
                    channel: 0,
                    key: (index / 8) as u8 + 30,
                });
            }
            synth.set_sustain(index % 32 < 16);
            black_box(synth.process());
        }
        synth.choke(Note {
            channel: 0,
            key: 60,
        });
        synth.release_all();
        black_box(synth.is_active());
        synth.reset();
    });
}

#[test]
fn the_electric_piano_allocates_nothing_while_it_strikes_damps_and_pans() {
    let mut synth = EpianoSynth::<8>::new(RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, sample) in samples.into_iter().enumerate() {
            if index % 8 == 0 {
                synth.set(EpianoSettings {
                    hardness: sample,
                    decay_s: 0.2 + 8.0 * sample,
                    tone_bar: sample,
                    offset: sample,
                    drive: sample,
                    damper_s: 0.05,
                    thump: sample,
                    tremolo_rate_hz: 6.0 * sample,
                    tremolo_depth: sample,
                });
                synth.note_on(
                    Note {
                        channel: 0,
                        key: (index / 8) as u8 + 30,
                    },
                    sample,
                );
            }
            if index % 24 == 0 {
                synth.note_off(Note {
                    channel: 0,
                    key: (index / 8) as u8 + 30,
                });
            }
            synth.set_sustain(index % 32 < 16);
            black_box(synth.process());
        }
        synth.choke(Note {
            channel: 0,
            key: 60,
        });
        synth.release_all();
        black_box(synth.is_active());
        synth.reset();
    });
}

#[test]
fn the_plucked_string_and_body_allocate_nothing_while_they_pluck_restrike_retune_and_release() {
    let mut string = PluckedString::new(RATE_HZ, 7).unwrap();
    let mut body = Body::new(RATE_HZ).unwrap();
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, sample) in samples.into_iter().enumerate() {
            if index % 64 == 0 {
                string.set(StringSettings {
                    decay_s: 0.1 + 4.0 * sample,
                    release_s: 0.05,
                    damping: sample,
                    dispersion: sample,
                    pick_position: 0.5 * sample,
                    pick_direction: sample,
                    noise: sample,
                });
                body.set(BodySettings {
                    mix: sample,
                    size: 0.5 + 1.5 * sample,
                });
                if index % 128 == 0 {
                    string.pluck(40.0 + 2000.0 * sample, sample);
                } else {
                    string.restrike(40.0 + 2000.0 * sample, sample);
                }
            }
            if index % 64 == 32 {
                string.release();
            }
            black_box(body.process(string.process()));
        }
        string.reset();
        body.reset();
    });
}

fn modulated_synth_patch() -> Patch {
    let mut patch = Patch::DEFAULT;
    for part in &mut patch.parts {
        for oscillator in &mut part.oscillators {
            oscillator.volume = 0.5;
            oscillator.unison = UnisonSettings {
                voices: 8,
                detune: 0.4,
                spread: 0.5,
            };
        }
        part.amp.release_ms = 5.0;
    }
    patch.parts[1].oscillators[1].waveform = SynthWaveform::Noise;
    patch.parts[1].filter.input = FilterInput::Both;
    patch.parts[1].filter.analog = true;
    patch.glide_mode = GlideMode::Slide;
    patch.glide_ms = 2.0;
    let route = |destination, amount| ModRoute {
        destination: Some(destination),
        amount,
    };
    patch.mod_envelopes[0].routes = [
        route(Destination::Cutoff(Target::Both), 0.3),
        route(Destination::LfoRate(1), 0.2),
    ];
    patch.lfos[0].shape = LfoShape::Chaos;
    patch.lfos[0].routes[0] = route(Destination::Pitch(Target::A), 0.01);
    patch.lfos[1].shape = LfoShape::Random;
    patch.lfos[1].rate = Rate::Beats(0.25);
    patch.lfos[1].routes = [
        route(Destination::Pan(Target::B), 0.5),
        route(Destination::LfoGain(0), -0.5),
    ];
    patch.mod_slots[0].source = Some(ModSource::ModWheel);
    patch.mod_slots[0].routes[0] = route(Destination::Volume(Target::Both), -0.3);
    patch.mod_slots[1].source = Some(ModSource::AmpEnvelope(1));
    patch.mod_slots[1].routes[0] = route(Destination::Phase(Target::A), 0.5);
    patch
}

#[test]
fn the_synth_allocates_nothing_while_it_plays_steals_glides_modulates_and_switches_filters() {
    let table = std::sync::Arc::new(MinBlep::new());
    let mut synth = Synth::new(RATE_HZ, &table).unwrap();
    let mut patch = modulated_synth_patch();
    let note = |key| Note { channel: 0, key };
    assert_no_alloc(|| {
        for polyphony in [3, 1] {
            patch.polyphony = polyphony;
            patch.legato = polyphony == 1;
            patch.lfos[1].free = polyphony == 1;
            patch.parts[0].filter.analog = polyphony == 1;
            synth.set_patch(&patch);
            synth.set_tempo(90.0 + polyphony as f64);
            for key in 40..60 {
                synth.handle(Event::NoteOn {
                    note: note(key),
                    velocity: 0.7,
                });
                synth.handle(Event::PitchBend { normalized: 0.25 });
                synth.handle(Event::Control {
                    number: 1,
                    value: f32::from(key) / 60.0,
                });
                for _ in 0..FRAMES / 4 {
                    black_box(synth.process());
                }
                synth.handle(Event::NoteOff {
                    note: note(key - 1),
                });
            }
            synth.handle(Event::Choke { note: note(59) });
            synth.handle(Event::AllNotesOff);
            for _ in 0..FRAMES {
                black_box(synth.process());
            }
        }
    });
}

#[test]
fn the_wavetable_synth_allocates_nothing_while_notes_routes_and_tables_change() {
    let mut synth = WavetableSynth::<16>::new(RATE_HZ).unwrap();
    let fixed = FactoryTable::Formant.build().unwrap();
    let mut current = Box::new(FactoryTable::BasicShapes.build().unwrap());
    let (sender, mut receiver) = table_exchange();
    sender.send(FactoryTable::PulseWidth.build().unwrap());
    let samples = ramped_samples();
    assert_no_alloc(|| {
        for (index, sample) in samples.into_iter().enumerate() {
            if index % 8 == 0 {
                let mut patch = WavetablePatch::default();
                patch.oscillators[1].level = sample;
                patch.filter.cutoff_hz = 200.0 + 5000.0 * sample;
                patch.routes[index / 16] = Some(WavetableRoute {
                    source: WavetableSource::Lfo1,
                    destination: if index % 16 == 0 {
                        WavetableDestination::Position1
                    } else {
                        WavetableDestination::Cutoff
                    },
                    amount: sample,
                });
                synth.set_patch(&patch);
                synth.note_on(
                    Note {
                        channel: 0,
                        key: (index / 4) as u8 + 40,
                    },
                    sample,
                );
                synth.set_bend(sample - 0.5);
                synth.set_mod_wheel(sample);
            }
            if index % 24 == 0 {
                synth.note_off(Note {
                    channel: 0,
                    key: (index / 8) as u8 + 40,
                });
            }
            if index == 64 {
                assert!(receiver.receive(&mut current));
            }
            synth.set_sustain(index % 32 < 16);
            black_box(synth.process([&current, &fixed]));
        }
        synth.release_all();
        black_box(synth.is_active());
        synth.reset();
    });
    assert_eq!(current.frames(), 16);
    assert!(sender.collect());
}

#[test]
fn the_master_effect_chain_allocates_nothing_while_effects_switch_and_move() {
    let mut controls = EffectsControls::OFF;
    let mut effects = Effects::new(&controls, RATE_HZ).unwrap();
    let samples = ramped_samples();
    let kinds = [
        DistortionKind::Overdrive,
        DistortionKind::FoldBack,
        DistortionKind::Clip,
        DistortionKind::Decimate,
        DistortionKind::BitCrush,
    ];
    assert_no_alloc(|| {
        for round in 0..12 {
            let on = round % 3 != 2;
            controls.distortion.on = on;
            controls.distortion.kind = kinds[round % kinds.len()];
            controls.phaser.on = on;
            controls.chorus.on = on;
            controls.chorus.dual = round % 2 == 0;
            controls.equalizer.on = on;
            controls.equalizer.slope = if round % 2 == 0 {
                TiltSlope::OnePole
            } else {
                TiltSlope::TwoPole
            };
            controls.reverb.on = on;
            controls.delay.on = on;
            controls.delay.ping_pong = round % 2 == 1;
            controls.compressor.on = on;
            for (index, sample) in samples.iter().enumerate() {
                let position = (index as f32) / FRAMES as f32;
                controls.distortion.amount = position;
                controls.phaser.center = position;
                controls.phaser.spread = 1.0 - position;
                controls.phaser.rate_hz = 10.0 * position;
                controls.phaser.offset = 0.5 * position;
                controls.chorus.rate_hz = 5.0 * position;
                controls.chorus.delay_ms = 1.0 + 39.0 * position;
                controls.equalizer.bass_db = 15.0 * position;
                controls.equalizer.treble_hz = 440.0 + 20000.0 * position;
                controls.reverb.size = position;
                controls.reverb.damping = position;
                controls.delay.left_ms = 10.0 + 2990.0 * position;
                controls.delay.high_cut_hz = 200.0 + 21000.0 * position;
                controls.compressor.threshold_db = -40.0 * position;
                controls.compressor.attack_ms = 1.0 + 99.0 * position;
                controls.compressor.release_ms = 10.0 + 990.0 * position;
                controls.main_volume = position;
                black_box(effects.process([*sample, -*sample], &controls));
            }
        }
        effects.reset();
    });
}

#[test]
fn pitch_estimation_and_scope_tracing_allocate_nothing_once_built() {
    let mut estimator = dsp::pitch::PitchEstimator::new(4_096).unwrap();
    let mut tracer = dsp::scope::ScopeTracer::new(RATE_HZ).unwrap();
    let samples: Vec<f32> = (0..tracer.history_frames())
        .map(|index| {
            let phase = std::f32::consts::TAU * 220.0 * index as f32 / RATE_HZ;
            phase.sin() + 0.5 * (2.0 * phase).sin()
        })
        .collect();
    let window = &samples[samples.len() - 4_096..];
    assert!(estimator.period_frames(window, 24..=1_700).is_some());
    assert_no_alloc(|| {
        for _ in 0..3 {
            black_box(estimator.period_frames(window, 24..=1_700));
            let period = tracer.period(&samples);
            black_box(tracer.trace_locked(&samples, period, Some(100.0)));
        }
    });
}
