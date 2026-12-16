//! Turns a track's simple tone knobs into the processing chain that runs behind them.

use crate::{BandSpec, CHAIN_SCHEMA_VERSION, ChainError, ChainSpec, Detection, Effect, Shape};
use cueframe_core::Tone;

/// The hidden chain for a voice track: rumble cut, body, clarity, air, level control and a
/// −1 dBFS safety limiter. People only ever see the [`Tone`] knobs.
pub fn voice_chain(tone: &Tone) -> Result<ChainSpec, ChainError> {
    tone.validate().map_err(|e| ChainError::Invalid {
        slot: None,
        message: e.to_string(),
    })?;
    let Tone {
        warmth,
        clarity,
        air,
        evenness,
    } = *tone;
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
                    band(Shape::LowShelf, 180.0, 4.0 * warmth, 0.7),
                    band(Shape::Bell, 320.0, -0.5 - 1.5 * clarity, 1.0),
                    band(Shape::Bell, 3_500.0, 3.0 * clarity, 0.9),
                    band(Shape::HighShelf, 10_000.0, 4.0 * air, 0.7),
                ],
                output_db: 0.0,
            },
            Effect::Compressor {
                threshold_db: -14.0 - 12.0 * evenness,
                ratio: 1.5 + 3.5 * evenness,
                knee_db: 6.0,
                attack_ms: 8.0,
                release_ms: 120.0,
                detection: Detection::Rms,
                makeup_db: 1.0 + 5.0 * evenness,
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
