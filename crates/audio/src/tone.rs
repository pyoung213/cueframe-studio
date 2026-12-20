//! Turns a track's simple tone knobs into the processing chain that runs behind them.

use crate::{BandSpec, CHAIN_SCHEMA_VERSION, ChainError, ChainSpec, Detection, Effect, Shape};
use cueframe_core::{Effects, Preset, Stage, Tone};

struct VoiceSettings {
    shelves: [f32; 4],
    threshold_db: f32,
    ratio: f32,
    makeup_db: f32,
}
impl From<&Tone> for VoiceSettings {
    fn from(tone: &Tone) -> Self {
        Self {
            shelves: [
                4.0 * tone.warmth,
                -0.5 - 1.5 * tone.clarity,
                3.0 * tone.clarity,
                4.0 * tone.air,
            ],
            threshold_db: -14.0 - 12.0 * tone.evenness,
            ratio: 1.5 + 3.5 * tone.evenness,
            makeup_db: 1.0 + 5.0 * tone.evenness,
        }
    }
}

impl crate::Chain {
    pub fn preset_adjustments(tone: &Tone, rate: f32) -> Result<Self, ChainError> {
        let mut spec = voice_chain(tone)?;
        spec.slots
            .retain(|slot| matches!(slot, Effect::Equalizer { .. } | Effect::Compressor { .. }));
        if let Effect::Equalizer { bands, .. } = &mut spec.slots[0] {
            bands.remove(0);
        }
        let mut chain = Self::new(&spec, rate)?;
        chain.set_voice_tone(tone);
        Ok(chain)
    }

    /// Change the custom voice stages in place, keeping filter and compressor history.
    pub fn set_voice_tone(&mut self, tone: &Tone) {
        use crate::Stage;
        if let [
            Stage::Equalizer(_, bands, _),
            Stage::Compressor(_, controls),
        ] = self.stages.as_mut_slice()
        {
            bands[0].gain_db = 4.0 * tone.warmth;
            bands[1].gain_db = -1.5 * tone.clarity;
            bands[2].gain_db = 3.0 * tone.clarity;
            bands[3].gain_db = 4.0 * tone.air;
            controls.threshold_db = -14.0 - 12.0 * tone.evenness;
            controls.ratio = 1.0 + 3.5 * tone.evenness;
            controls.makeup_db = 5.0 * tone.evenness;
        } else if let [
            Stage::Cleanup(..),
            Stage::Equalizer(_, bands, _),
            Stage::Compressor(_, controls),
            Stage::Limiter(..),
        ] = self.stages.as_mut_slice()
        {
            let settings = VoiceSettings::from(tone);
            for (band, gain) in bands[1..5].iter_mut().zip(settings.shelves) {
                band.gain_db = gain;
            }
            controls.threshold_db = settings.threshold_db;
            controls.ratio = settings.ratio;
            controls.makeup_db = settings.makeup_db;
        }
    }
}

/// The hidden chain for a voice track: rumble cut, body, clarity, air, level control and a
/// −1 dBFS safety limiter. People only ever see the [`Tone`] knobs.
pub fn voice_chain(tone: &Tone) -> Result<ChainSpec, ChainError> {
    tone.validate().map_err(|e| ChainError::Invalid {
        slot: None,
        message: e.to_string(),
    })?;
    let settings = VoiceSettings::from(tone);
    let [warmth, body, presence, air] = settings.shelves;
    let band = |shape, frequency_hz, gain_db, q| BandSpec {
        shape,
        frequency_hz,
        gain_db,
        q,
        stages: 1,
    };
    let spec = ChainSpec {
        schema_version: CHAIN_SCHEMA_VERSION,
        id: "voice-tone".into(),
        name: "Voice tone".into(),
        slots: vec![
            Effect::Cleanup { dc_block: true },
            Effect::Equalizer {
                bands: vec![
                    BandSpec {
                        stages: 2,
                        ..band(Shape::LowCut, 80.0, 0.0, std::f32::consts::FRAC_1_SQRT_2)
                    },
                    band(Shape::LowShelf, 180.0, warmth, 0.7),
                    band(Shape::Bell, 320.0, body, 1.0),
                    band(Shape::Bell, 3_500.0, presence, 0.9),
                    band(Shape::HighShelf, 10_000.0, air, 0.7),
                ],
                output_db: 0.0,
            },
            Effect::Compressor {
                threshold_db: settings.threshold_db,
                ratio: settings.ratio,
                knee_db: 6.0,
                attack_ms: 8.0,
                release_ms: 120.0,
                detection: Detection::Rms,
                makeup_db: settings.makeup_db,
            },
            Effect::Limiter {
                ceiling_db: -1.0,
                input_db: 0.0,
                release_ms: 80.0,
            },
        ],
    };
    spec.validate()?;
    Ok(spec)
}

/// The chain for a track's advanced preset: its stages in the track's order. Settings come only
/// from the preset, so every preset in every order validates.
pub fn preset_chain(effects: &Effects) -> Result<ChainSpec, ChainError> {
    effects.validate().map_err(|e| ChainError::Invalid {
        slot: None,
        message: e.to_string(),
    })?;
    let band = |shape, frequency_hz, gain_db, q| BandSpec {
        shape,
        frequency_hz,
        gain_db,
        q,
        stages: 1,
    };
    let low_cut = |frequency_hz| BandSpec {
        stages: 2,
        ..band(
            Shape::LowCut,
            frequency_hz,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        )
    };
    let compressor = |threshold_db, ratio, makeup_db| Effect::Compressor {
        threshold_db,
        ratio,
        knee_db: 6.0,
        attack_ms: 8.0,
        release_ms: 120.0,
        detection: Detection::Rms,
        makeup_db,
    };
    let (bands, squeeze) = match effects.preset {
        Preset::Clean => (
            vec![
                low_cut(80.0),
                band(Shape::Bell, 300.0, -2.5, 1.0),
                band(Shape::Bell, 4_000.0, 2.0, 0.9),
                band(Shape::HighShelf, 10_000.0, 1.5, 0.7),
            ],
            compressor(-20.0, 3.0, 4.0),
        ),
        Preset::Podcast => (
            vec![
                low_cut(70.0),
                band(Shape::LowShelf, 160.0, 2.5, 0.7),
                band(Shape::Bell, 350.0, -2.0, 1.0),
                band(Shape::Bell, 3_000.0, 1.5, 0.9),
            ],
            compressor(-24.0, 4.0, 6.0),
        ),
        Preset::Broadcast => (
            vec![
                low_cut(100.0),
                band(Shape::Bell, 250.0, -3.0, 1.0),
                band(Shape::Bell, 3_200.0, 3.0, 0.8),
                band(Shape::HighShelf, 9_000.0, 2.5, 0.7),
            ],
            compressor(-28.0, 6.0, 9.0),
        ),
        Preset::MusicBed => (
            vec![low_cut(40.0), band(Shape::HighShelf, 8_000.0, -1.5, 0.7)],
            compressor(-18.0, 2.0, 2.0),
        ),
    };
    let slots = effects
        .order
        .iter()
        .filter(|stage| effects.enabled(**stage))
        .map(|stage| match stage {
            Stage::Cleanup => Effect::Cleanup { dc_block: true },
            Stage::Equalizer => Effect::Equalizer {
                bands: bands.clone(),
                output_db: 0.0,
            },
            Stage::Compressor => squeeze.clone(),
            Stage::Limiter => Effect::Limiter {
                ceiling_db: -1.0,
                input_db: 0.0,
                release_ms: 80.0,
            },
        })
        .collect();
    let spec = ChainSpec {
        schema_version: CHAIN_SCHEMA_VERSION,
        id: "track-preset".into(),
        name: effects.preset.name().into(),
        slots,
    };
    spec.validate()?;
    Ok(spec)
}
