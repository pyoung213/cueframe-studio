//! Turns a track's simple tone knobs into the processing chain that runs behind them.

use crate::{BandSpec, CHAIN_SCHEMA_VERSION, ChainError, ChainSpec, Detection, Effect, Shape};
use cueframe_core::{Effects, Stage, Tone};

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

/// The chain for a track's rack: its devices in the track's order, at the preset's settings or
/// the track's own.
pub fn preset_chain(effects: &Effects) -> Result<ChainSpec, ChainError> {
    effects.validate().map_err(|e| ChainError::Invalid {
        slot: None,
        message: e.to_string(),
    })?;
    let slots = effects
        .order
        .iter()
        .filter(|stage| effects.enabled(**stage))
        .map(|stage| match stage {
            Stage::Cleanup => Effect::Cleanup { dc_block: true },
            Stage::Equalizer => {
                let equalizer = effects.equalizer();
                Effect::Equalizer {
                    bands: equalizer.bands.iter().map(band).collect(),
                    output_db: equalizer.output_db,
                }
            }
            Stage::Compressor => {
                let value = effects.compressor();
                Effect::Compressor {
                    threshold_db: value.threshold_db,
                    ratio: value.ratio,
                    knee_db: value.knee_db,
                    attack_ms: value.attack_ms,
                    release_ms: value.release_ms,
                    detection: Detection::Rms,
                    makeup_db: value.makeup_db,
                }
            }
            Stage::Limiter => {
                let value = effects.limiter();
                Effect::Limiter {
                    ceiling_db: value.ceiling_db,
                    input_db: value.input_db,
                    release_ms: value.release_ms,
                }
            }
            Stage::Utility => {
                let value = effects.utility();
                Effect::Utility {
                    gain_db: value.gain_db,
                    pan: value.pan,
                    width: value.width,
                }
            }
            Stage::Reverb => {
                let value = effects.reverb();
                Effect::Reverb {
                    decay_s: value.decay_s,
                    damping_hz: value.damping_hz,
                    mix: value.mix,
                }
            }
            Stage::Delay => {
                let value = effects.delay();
                Effect::Delay {
                    time_ms: value.time_ms,
                    feedback: value.feedback,
                    damping_hz: value.damping_hz,
                    mix: value.mix,
                    ping_pong: value.ping_pong,
                }
            }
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

fn band(band: &cueframe_core::devices::Band) -> BandSpec {
    use cueframe_core::devices::Shape as Core;
    BandSpec {
        shape: match band.shape {
            Core::LowCut => Shape::LowCut,
            Core::LowShelf => Shape::LowShelf,
            Core::Bell => Shape::Bell,
            Core::Notch => Shape::Notch,
            Core::HighShelf => Shape::HighShelf,
            Core::HighCut => Shape::HighCut,
        },
        frequency_hz: band.frequency_hz,
        gain_db: band.gain_db,
        q: band.q,
        stages: usize::from(band.stages),
    }
}

/// The level an EQ adds at each frequency, as it is heard at this sample rate.
pub fn response(
    equalizer: &cueframe_core::devices::Equalizer,
    frequencies_hz: &[f32],
    rate: f32,
) -> Vec<f32> {
    let bands: Vec<_> = equalizer.bands.iter().map(band).collect();
    let curve = dsp::equalizer::Curve::new(&crate::band_table(&bands), rate);
    let each = frequencies_hz.iter();
    each.map(|hz| curve.db_at(*hz) + equalizer.output_db)
        .collect()
}
