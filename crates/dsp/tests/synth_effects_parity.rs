mod golden;

use dsp::synth::effects::{
    ChorusControls, CompressorControls, Controls, DelayControls, DistortionControls,
    DistortionKind, Effects, PhaserControls, ReverbControls, TiltControls, TiltSlope,
};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DistortionCase {
    kind: String,
    amount: f32,
    mix: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PhaserCase {
    center: f32,
    spread: f32,
    feedback: f32,
    lfo_gain: f32,
    rate_hz: f32,
    offset: f32,
    width: f32,
    mix: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChorusCase {
    delay_ms: f32,
    depth: f32,
    rate_hz: f32,
    feedback: f32,
    dual: bool,
    mix: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EqualizerCase {
    slope: String,
    bass_db: f32,
    bass_hz: f32,
    treble_db: f32,
    treble_hz: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReverbCase {
    size: f32,
    damping: f32,
    width: f32,
    predelay_ms: f32,
    mix: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DelayCase {
    left_ms: f32,
    right_ms: f32,
    feedback: f32,
    ping_pong: bool,
    low_cut_hz: f32,
    high_cut_hz: f32,
    smear: f32,
    spread: f32,
    width: f32,
    mix: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompressorCase {
    threshold_db: f32,
    ratio: f32,
    attack_ms: f32,
    release_ms: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EffectsCase {
    distortion: Option<DistortionCase>,
    phaser: Option<PhaserCase>,
    chorus: Option<ChorusCase>,
    equalizer: Option<EqualizerCase>,
    reverb: Option<ReverbCase>,
    delay: Option<DelayCase>,
    compressor: Option<CompressorCase>,
    main_volume: f32,
}

fn kind(name: &str) -> DistortionKind {
    match name {
        "overdrive" => DistortionKind::Overdrive,
        "fold_back" => DistortionKind::FoldBack,
        "clip" => DistortionKind::Clip,
        "decimate" => DistortionKind::Decimate,
        "bit_crush" => DistortionKind::BitCrush,
        other => panic!("unknown distortion {other}"),
    }
}

impl DistortionCase {
    fn controls(self) -> DistortionControls {
        DistortionControls {
            on: true,
            kind: kind(&self.kind),
            amount: self.amount,
            mix: self.mix,
        }
    }
}

impl PhaserCase {
    fn controls(self) -> PhaserControls {
        PhaserControls {
            on: true,
            center: self.center,
            spread: self.spread,
            feedback: self.feedback,
            lfo_gain: self.lfo_gain,
            rate_hz: self.rate_hz,
            offset: self.offset,
            width: self.width,
            mix: self.mix,
        }
    }
}

impl ChorusCase {
    fn controls(self) -> ChorusControls {
        ChorusControls {
            on: true,
            delay_ms: self.delay_ms,
            depth: self.depth,
            rate_hz: self.rate_hz,
            feedback: self.feedback,
            dual: self.dual,
            mix: self.mix,
        }
    }
}

impl EqualizerCase {
    fn controls(self) -> TiltControls {
        TiltControls {
            on: true,
            slope: match self.slope.as_str() {
                "one_pole" => TiltSlope::OnePole,
                "two_pole" => TiltSlope::TwoPole,
                other => panic!("unknown slope {other}"),
            },
            bass_db: self.bass_db,
            bass_hz: self.bass_hz,
            treble_db: self.treble_db,
            treble_hz: self.treble_hz,
        }
    }
}

impl ReverbCase {
    fn controls(self) -> ReverbControls {
        ReverbControls {
            on: true,
            size: self.size,
            damping: self.damping,
            width: self.width,
            predelay_ms: self.predelay_ms,
            mix: self.mix,
        }
    }
}

impl DelayCase {
    fn controls(self) -> DelayControls {
        DelayControls {
            on: true,
            left_ms: self.left_ms,
            right_ms: self.right_ms,
            feedback: self.feedback,
            ping_pong: self.ping_pong,
            low_cut_hz: self.low_cut_hz,
            high_cut_hz: self.high_cut_hz,
            smear: self.smear,
            spread: self.spread,
            width: self.width,
            mix: self.mix,
        }
    }
}

impl CompressorCase {
    fn controls(self) -> CompressorControls {
        CompressorControls {
            on: true,
            threshold_db: self.threshold_db,
            ratio: self.ratio,
            attack_ms: self.attack_ms,
            release_ms: self.release_ms,
        }
    }
}

fn controls(case: EffectsCase) -> Controls {
    let off = Controls::OFF;
    Controls {
        distortion: case
            .distortion
            .map_or(off.distortion, DistortionCase::controls),
        phaser: case.phaser.map_or(off.phaser, PhaserCase::controls),
        chorus: case.chorus.map_or(off.chorus, ChorusCase::controls),
        equalizer: case
            .equalizer
            .map_or(off.equalizer, EqualizerCase::controls),
        reverb: case.reverb.map_or(off.reverb, ReverbCase::controls),
        delay: case.delay.map_or(off.delay, DelayCase::controls),
        compressor: case
            .compressor
            .map_or(off.compressor, CompressorCase::controls),
        main_volume: case.main_volume,
    }
}

#[test]
fn the_master_effect_chain_matches_the_numpy_reference() {
    let block = GoldenBlock {
        name: "synth_effects",
        prepare: |case: EffectsCase, rate_hz| {
            let controls = controls(case);
            let mut effects = Effects::new(&controls, rate_hz as f32).unwrap();
            move |frame: [f32; 2]| effects.process(frame, &controls)
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}
