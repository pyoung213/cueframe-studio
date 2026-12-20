//! Effect chains for voice, music and recordings, built on the `dsp` crate.
//!
//! A chain is described by a versioned JSON [`ChainSpec`] and run by a [`Chain`]
//! on 32-bit float stereo frames. Processing allocates nothing.

use dsp::{compressor, echo, equalizer, limiter, reverb, utility};
use serde::{Deserialize, Serialize};
use std::fmt;

pub mod analysis;
pub mod deesser;
pub mod duck;
pub mod pitch;
pub mod restore;
pub mod tone;
mod tuning;

pub use tuning::Tuning;

/// Version 2 added the utility effect, 3 the reverb and delay.
pub const CHAIN_SCHEMA_VERSION: u32 = 3;
pub const MAX_SLOTS: usize = 16;
pub type Frame = [f32; 2];

#[derive(Clone, Debug, PartialEq)]
pub enum ChainError {
    UnsupportedSchema(u32),
    Invalid {
        slot: Option<usize>,
        message: String,
    },
    Json(String),
}

impl fmt::Display for ChainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedSchema(v) => {
                write!(f, "Chain format {v} is newer than this build reads.")
            }
            Self::Invalid {
                slot: Some(slot),
                message,
            } => write!(f, "Effect {}: {message}", slot + 1),
            Self::Invalid {
                slot: None,
                message,
            } => f.write_str(message),
            Self::Json(message) => write!(f, "The chain file is not valid: {message}"),
        }
    }
}

impl std::error::Error for ChainError {}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChainSpec {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub slots: Vec<Effect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    LowCut,
    LowShelf,
    Bell,
    Notch,
    HighShelf,
    HighCut,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BandSpec {
    pub shape: Shape,
    pub frequency_hz: f32,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default = "butterworth_q")]
    pub q: f32,
    #[serde(default = "one")]
    pub stages: usize,
}

fn butterworth_q() -> f32 {
    std::f32::consts::FRAC_1_SQRT_2
}

fn one() -> usize {
    1
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detection {
    #[default]
    Rms,
    Peak,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case")]
pub enum Effect {
    Cleanup {
        #[serde(default)]
        dc_block: bool,
    },
    Equalizer {
        bands: Vec<BandSpec>,
        #[serde(default)]
        output_db: f32,
    },
    Compressor {
        threshold_db: f32,
        ratio: f32,
        #[serde(default)]
        knee_db: f32,
        attack_ms: f32,
        release_ms: f32,
        #[serde(default)]
        detection: Detection,
        #[serde(default)]
        makeup_db: f32,
    },
    Limiter {
        ceiling_db: f32,
        #[serde(default)]
        input_db: f32,
        release_ms: f32,
    },
    /// Width, then balance, then gain.
    Utility {
        #[serde(default)]
        gain_db: f32,
        #[serde(default)]
        pan: f32,
        #[serde(default = "unity")]
        width: f32,
    },
    Reverb {
        decay_s: f32,
        damping_hz: f32,
        mix: f32,
    },
    Delay {
        time_ms: f32,
        feedback: f32,
        damping_hz: f32,
        mix: f32,
        #[serde(default)]
        ping_pong: bool,
    },
}

fn unity() -> f32 {
    1.0
}

impl ChainSpec {
    /// The built-in cleanup for spoken narration: rumble cut, de-mud, presence, gentle
    /// compression and a −1 dBFS ceiling.
    pub fn voice_clean() -> Self {
        Self::from_json(include_bytes!("../chains/voice-clean.json"))
            .expect("built-in chain is valid")
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, ChainError> {
        #[derive(Deserialize)]
        struct Header {
            schema_version: u32,
        }
        let header: Header =
            serde_json::from_slice(bytes).map_err(|e| ChainError::Json(e.to_string()))?;
        if !(1..=CHAIN_SCHEMA_VERSION).contains(&header.schema_version) {
            return Err(ChainError::UnsupportedSchema(header.schema_version));
        }
        let mut spec: Self =
            serde_json::from_slice(bytes).map_err(|e| ChainError::Json(e.to_string()))?;
        spec.schema_version = CHAIN_SCHEMA_VERSION;
        spec.validate()?;
        Ok(spec)
    }

    pub fn validate(&self) -> Result<(), ChainError> {
        let fail = |slot, message: &str| {
            Err(ChainError::Invalid {
                slot,
                message: message.to_owned(),
            })
        };
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return fail(None, "A chain needs an id and a name.");
        }
        if self.slots.len() > MAX_SLOTS {
            return fail(None, "A chain holds up to 16 effects.");
        }
        for (index, effect) in self.slots.iter().enumerate() {
            if let Err(message) = effect.validate() {
                return fail(Some(index), message);
            }
        }
        Ok(())
    }
}

fn within(value: f32, low: f32, high: f32) -> bool {
    value.is_finite() && (low..=high).contains(&value)
}

impl Effect {
    fn validate(&self) -> Result<(), &'static str> {
        match *self {
            Self::Cleanup { .. } => Ok(()),
            Self::Equalizer {
                ref bands,
                output_db,
            } => {
                if bands.len() > equalizer::BANDS {
                    return Err("An equalizer holds up to 8 bands.");
                }
                let bands_ok = bands.iter().all(|b| {
                    within(b.frequency_hz, 10.0, 22_000.0)
                        && within(b.gain_db, -30.0, 30.0)
                        && within(b.q, 0.1, 30.0)
                        && (1..=4).contains(&b.stages)
                });
                if !bands_ok || !within(output_db, -30.0, 30.0) {
                    return Err("Bands need 10 Hz–22 kHz, ±30 dB gain, Q 0.1–30 and 1–4 stages.");
                }
                Ok(())
            }
            Self::Compressor {
                threshold_db,
                ratio,
                knee_db,
                attack_ms,
                release_ms,
                makeup_db,
                ..
            } => {
                let ok = within(threshold_db, -60.0, 0.0)
                    && within(ratio, 1.0, 20.0)
                    && within(knee_db, 0.0, 24.0)
                    && within(attack_ms, 0.1, 200.0)
                    && within(release_ms, 5.0, 2_000.0)
                    && within(makeup_db, 0.0, compressor::MAX_MAKEUP_DB);
                if ok {
                    Ok(())
                } else {
                    Err("Compressor settings are out of range.")
                }
            }
            Self::Limiter {
                ceiling_db,
                input_db,
                release_ms,
            } => {
                let ok = within(ceiling_db, -24.0, 0.0)
                    && within(input_db, -24.0, 24.0)
                    && within(release_ms, 1.0, 2_000.0);
                if ok {
                    Ok(())
                } else {
                    Err("Limiter settings are out of range.")
                }
            }
            Self::Utility {
                gain_db,
                pan,
                width,
            } => {
                if within(gain_db, -24.0, 24.0) && within(pan, -1.0, 1.0) && within(width, 0.0, 2.0)
                {
                    Ok(())
                } else {
                    Err("Utility settings are out of range.")
                }
            }
            Self::Reverb {
                decay_s,
                damping_hz,
                mix,
            } => {
                if within(decay_s, 0.1, 10.0)
                    && within(damping_hz, 500.0, 20_000.0)
                    && within(mix, 0.0, 1.0)
                {
                    Ok(())
                } else {
                    Err("Reverb settings are out of range.")
                }
            }
            // Feedback stays under 1, so echoes always die away.
            Self::Delay {
                time_ms,
                feedback,
                damping_hz,
                mix,
                ..
            } => {
                if within(time_ms, 20.0, 2_000.0)
                    && within(feedback, 0.0, 0.9)
                    && within(damping_hz, 500.0, 20_000.0)
                    && within(mix, 0.0, 1.0)
                {
                    Ok(())
                } else {
                    Err("Delay settings are out of range.")
                }
            }
        }
    }
}

enum Stage {
    Cleanup(Box<utility::StereoCleanup>, utility::Cleanup),
    Equalizer(
        Box<equalizer::Equalizer>,
        [equalizer::Band; equalizer::BANDS],
        f32,
    ),
    Compressor(Box<compressor::Compressor>, compressor::Controls),
    Limiter(Box<limiter::Limiter>, limiter::Controls),
    Utility(Balance),
    Reverb(Box<reverb::Reverb>, reverb::Controls),
    Delay(Box<echo::Echo>, echo::Controls),
}

fn room(value: cueframe_core::devices::Reverb) -> reverb::Controls {
    reverb::Controls {
        predelay_ms: 20.0,
        decay_s: value.decay_s,
        damping_hz: value.damping_hz,
        mix: value.mix,
        ..reverb::Controls::NEUTRAL
    }
}

fn echoes(value: cueframe_core::devices::Delay) -> echo::Controls {
    echo::Controls {
        time_ms: value.time_ms,
        feedback: value.feedback,
        low_cut_hz: 100.0,
        high_cut_hz: value.damping_hz,
        ping_pong: value.ping_pong,
        mix: value.mix,
        ..echo::Controls::NEUTRAL
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Balance {
    gain: f32,
    pan: f32,
    width: f32,
}

impl Balance {
    fn process(self, [left, right]: Frame) -> Frame {
        let (mid, side) = (
            f32::midpoint(left, right),
            (left - right) / 2.0 * self.width,
        );
        [
            (mid + side) * (1.0 - self.pan.max(0.0)) * self.gain,
            (mid - side) * (1.0 + self.pan.min(0.0)) * self.gain,
        ]
    }
}

fn band_table(bands: &[BandSpec]) -> [equalizer::Band; equalizer::BANDS] {
    let mut table = [equalizer::Band::OFF; equalizer::BANDS];
    for (slot, band) in table.iter_mut().zip(bands) {
        *slot = equalizer::Band {
            enabled: true,
            shape: match band.shape {
                Shape::LowCut => equalizer::Shape::LowCut,
                Shape::LowShelf => equalizer::Shape::LowShelf,
                Shape::Bell => equalizer::Shape::Bell,
                Shape::Notch => equalizer::Shape::Notch,
                Shape::HighShelf => equalizer::Shape::HighShelf,
                Shape::HighCut => equalizer::Shape::HighCut,
            },
            frequency_hz: band.frequency_hz,
            gain_db: band.gain_db,
            q: band.q,
            stages: band.stages,
        };
    }
    table
}

impl Stage {
    fn build(effect: &Effect, sample_rate_hz: f32) -> Option<Self> {
        Some(match *effect {
            Effect::Cleanup { dc_block } => {
                let cleanup = utility::Cleanup {
                    dc_block,
                    ..utility::Cleanup::NEUTRAL
                };
                Self::Cleanup(
                    Box::new(utility::StereoCleanup::new(sample_rate_hz)?),
                    cleanup,
                )
            }
            Effect::Equalizer {
                ref bands,
                output_db,
            } => {
                let table = band_table(bands);
                let gain = 10f32.powf(output_db / 20.0);
                Self::Equalizer(
                    Box::new(equalizer::Equalizer::new(&table, sample_rate_hz)?),
                    table,
                    gain,
                )
            }
            Effect::Compressor {
                threshold_db,
                ratio,
                knee_db,
                attack_ms,
                release_ms,
                detection,
                makeup_db,
            } => {
                let controls = compressor::Controls {
                    threshold_db,
                    ratio,
                    knee_db,
                    attack_ms,
                    release_ms,
                    detection: match detection {
                        Detection::Rms => compressor::Detection::Rms,
                        Detection::Peak => compressor::Detection::Peak,
                    },
                    makeup_db,
                    ..compressor::Controls::NEUTRAL
                };
                Self::Compressor(
                    Box::new(compressor::Compressor::new(controls, sample_rate_hz)?),
                    controls,
                )
            }
            Effect::Limiter {
                ceiling_db,
                input_db,
                release_ms,
            } => {
                let controls = limiter::Controls {
                    input_db,
                    ceiling_db,
                    release_ms,
                };
                Self::Limiter(
                    Box::new(limiter::Limiter::new(controls, sample_rate_hz)?),
                    controls,
                )
            }
            Effect::Utility {
                gain_db,
                pan,
                width,
            } => Self::Utility(Balance {
                gain: 10f32.powf(gain_db / 20.0),
                pan,
                width,
            }),
            Effect::Reverb { .. } | Effect::Delay { .. } => {
                return Self::space(effect, sample_rate_hz);
            }
        })
    }

    fn space(effect: &Effect, sample_rate_hz: f32) -> Option<Self> {
        Some(match *effect {
            Effect::Reverb {
                decay_s,
                damping_hz,
                mix,
            } => {
                let controls = room(cueframe_core::devices::Reverb {
                    decay_s,
                    damping_hz,
                    mix,
                });
                let dsp = reverb::Reverb::new(controls, sample_rate_hz)?;
                Self::Reverb(Box::new(dsp), controls)
            }
            Effect::Delay {
                time_ms,
                feedback,
                damping_hz,
                mix,
                ping_pong,
            } => {
                let controls = echoes(cueframe_core::devices::Delay {
                    time_ms,
                    feedback,
                    damping_hz,
                    mix,
                    ping_pong,
                });
                let dsp = echo::Echo::new(controls, sample_rate_hz)?;
                Self::Delay(Box::new(dsp), controls)
            }
            _ => return None,
        })
    }

    fn process(&mut self, frame: Frame) -> Frame {
        match self {
            Self::Cleanup(dsp, settings) => dsp.process(frame, *settings),
            Self::Equalizer(dsp, bands, gain) => dsp.process(frame, bands, *gain),
            Self::Compressor(dsp, controls) => dsp.process(frame, *controls),
            Self::Limiter(dsp, controls) => dsp.process(frame, *controls),
            Self::Utility(balance) => balance.process(frame),
            Self::Reverb(dsp, controls) => dsp.process(frame, *controls),
            Self::Delay(dsp, controls) => dsp.process(frame, *controls),
        }
    }

    fn latency_samples(&self) -> usize {
        match self {
            Self::Limiter(dsp, _) => dsp.latency_samples(),
            _ => 0,
        }
    }
}

/// A running effect chain at one sample rate.
pub struct Chain {
    stages: Vec<Stage>,
    /// Settings it is moving to.
    target: Option<Tuning>,
}

impl Chain {
    pub fn new(spec: &ChainSpec, sample_rate_hz: f32) -> Result<Self, ChainError> {
        spec.validate()?;
        if !within(sample_rate_hz, 8_000.0, 384_000.0) {
            return Err(ChainError::Invalid {
                slot: None,
                message: "Sample rate must be 8–384 kHz.".into(),
            });
        }
        let stages = spec
            .slots
            .iter()
            .enumerate()
            .map(|(index, effect)| {
                Stage::build(effect, sample_rate_hz).ok_or_else(|| ChainError::Invalid {
                    slot: Some(index),
                    message: "These settings cannot run at this sample rate.".into(),
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            stages,
            target: None,
        })
    }

    /// Delay the chain adds, in samples. Offline renders remove it.
    pub fn latency_samples(&self) -> usize {
        self.stages.iter().map(Stage::latency_samples).sum()
    }

    /// Processes frames in place, keeping state between calls. Safe on the audio thread.
    pub fn process(&mut self, frames: &mut [Frame]) {
        for piece in frames.chunks_mut(tuning::STEP) {
            self.glide();
            for frame in piece {
                *frame = self
                    .stages
                    .iter_mut()
                    .fold(*frame, |signal, stage| stage.process(signal));
            }
        }
    }

    /// Renders a whole clip, flushing the chain's latency so the output lines up with the input.
    pub fn render(&mut self, input: &[Frame]) -> Vec<Frame> {
        let latency = self.latency_samples();
        let mut frames = Vec::with_capacity(input.len() + latency);
        frames.extend_from_slice(input);
        frames.resize(input.len() + latency, [0.0; 2]);
        self.process(&mut frames);
        frames.drain(..latency);
        frames
    }
}

#[cfg(test)]
mod tests;
