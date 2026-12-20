//! The settings inside a preset's devices. A preset gives every device its settings; editing one
//! stores that device's own, and resetting it goes back to the preset's.

use crate::{EditError, Effects, Preset, Stage, invalid};
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

type Range = RangeInclusive<f32>;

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

impl Shape {
    pub const ALL: [Self; 6] = [
        Self::LowCut,
        Self::LowShelf,
        Self::Bell,
        Self::Notch,
        Self::HighShelf,
        Self::HighCut,
    ];

    /// Whether the band's gain does anything. Cuts and notches only have a frequency.
    pub fn has_gain(self) -> bool {
        matches!(self, Self::LowShelf | Self::Bell | Self::HighShelf)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Band {
    pub shape: Shape,
    pub frequency_hz: f32,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default = "Band::flat_q")]
    pub q: f32,
    /// How steep a cut is: 12 dB an octave for each.
    #[serde(default = "Band::one")]
    pub stages: u8,
}

impl Band {
    pub const FREQUENCY_HZ: Range = 20.0..=20_000.0;
    pub const GAIN_DB: Range = -24.0..=24.0;
    pub const Q: Range = 0.1..=18.0;

    fn flat_q() -> f32 {
        std::f32::consts::FRAC_1_SQRT_2
    }

    fn one() -> u8 {
        1
    }

    pub const fn new(shape: Shape, frequency_hz: f32, gain_db: f32, q: f32) -> Self {
        Self {
            shape,
            frequency_hz,
            gain_db,
            q,
            stages: if matches!(shape, Shape::LowCut | Shape::HighCut) {
                2
            } else {
                1
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Equalizer {
    pub bands: Vec<Band>,
    #[serde(default)]
    pub output_db: f32,
}

impl Equalizer {
    pub const MAX_BANDS: usize = 8;
    pub const OUTPUT_DB: Range = -24.0..=24.0;
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compressor {
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
}

impl Compressor {
    pub const THRESHOLD_DB: Range = -60.0..=0.0;
    pub const RATIO: Range = 1.0..=20.0;
    pub const KNEE_DB: Range = 0.0..=24.0;
    pub const ATTACK_MS: Range = 0.1..=200.0;
    pub const RELEASE_MS: Range = 5.0..=2_000.0;
    pub const MAKEUP_DB: Range = 0.0..=24.0;
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limiter {
    pub ceiling_db: f32,
    /// Gain before limiting: more is louder and denser under the same ceiling.
    pub input_db: f32,
    pub release_ms: f32,
}

impl Limiter {
    pub const CEILING_DB: Range = -24.0..=0.0;
    pub const INPUT_DB: Range = -24.0..=24.0;
    pub const RELEASE_MS: Range = 1.0..=2_000.0;
}

/// Level, balance and width of the whole track where the device sits. A clip's own gain and pan
/// come before the rack, and the track's level after it, so each is applied once.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Utility {
    pub gain_db: f32,
    /// −1 left … +1 right.
    pub pan: f32,
    /// 0 mono, 1 unchanged, 2 twice as wide.
    pub width: f32,
}

impl Utility {
    pub const GAIN_DB: Range = -24.0..=24.0;
    pub const PAN: Range = -1.0..=1.0;
    pub const WIDTH: Range = 0.0..=2.0;
    pub const NEUTRAL: Self = Self {
        gain_db: 0.0,
        pan: 0.0,
        width: 1.0,
    };
}

/// The sound of a room. It rings for `decay_s` and never builds up.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reverb {
    /// How long the room takes to fade by 60 dB.
    pub decay_s: f32,
    /// Highs above this fade sooner, as they do in a furnished room.
    pub damping_hz: f32,
    /// 0 only the sound itself, 1 only the room.
    pub mix: f32,
}

impl Reverb {
    pub const DECAY_S: Range = 0.1..=10.0;
    pub const DAMPING_HZ: Range = 500.0..=20_000.0;
    pub const MIX: Range = 0.0..=1.0;
    /// A small room, quiet enough to keep words clear.
    pub const USUAL: Self = Self {
        decay_s: 1.2,
        damping_hz: 6_000.0,
        mix: 0.15,
    };
}

/// Echoes, each quieter than the one before.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delay {
    pub time_ms: f32,
    /// How much of each echo comes back as the next. Below 1, so echoes always die away.
    pub feedback: f32,
    /// Highs above this fade from each echo to the next.
    pub damping_hz: f32,
    /// 0 only the sound itself, 1 only its echoes.
    pub mix: f32,
    /// Echoes alternate left and right.
    #[serde(default)]
    pub ping_pong: bool,
}

impl Delay {
    pub const TIME_MS: Range = 20.0..=2_000.0;
    pub const FEEDBACK: Range = 0.0..=0.9;
    pub const DAMPING_HZ: Range = 500.0..=20_000.0;
    pub const MIX: Range = 0.0..=1.0;
    pub const USUAL: Self = Self {
        time_ms: 300.0,
        feedback: 0.3,
        damping_hz: 5_000.0,
        mix: 0.2,
        ping_pong: false,
    };
}

/// Devices with settings of their own. An absent one plays the preset's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Devices {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equalizer: Option<Equalizer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compressor: Option<Compressor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limiter: Option<Limiter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utility: Option<Utility>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverb: Option<Reverb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delay: Option<Delay>,
}

impl Devices {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn validate(&self) -> Result<(), EditError> {
        // A range never contains a value that is not a number.
        let within = |checks: &[(f32, Range)]| checks.iter().all(|(v, range)| range.contains(v));
        if let Some(equalizer) = &self.equalizer {
            if equalizer.bands.len() > Equalizer::MAX_BANDS {
                return invalid("An EQ holds up to 8 bands.");
            }
            let bands = equalizer.bands.iter().all(|band| {
                (1..=4).contains(&band.stages)
                    && within(&[
                        (band.frequency_hz, Band::FREQUENCY_HZ),
                        (band.gain_db, Band::GAIN_DB),
                        (band.q, Band::Q),
                    ])
            });
            if !bands || !within(&[(equalizer.output_db, Equalizer::OUTPUT_DB)]) {
                return invalid(
                    "EQ bands go from 20 Hz to 20 kHz, ±24 dB, Q 0.1 to 18 and 1 to 4 stages.",
                );
            }
        }
        if let Some(value) = self.compressor
            && !within(&[
                (value.threshold_db, Compressor::THRESHOLD_DB),
                (value.ratio, Compressor::RATIO),
                (value.knee_db, Compressor::KNEE_DB),
                (value.attack_ms, Compressor::ATTACK_MS),
                (value.release_ms, Compressor::RELEASE_MS),
                (value.makeup_db, Compressor::MAKEUP_DB),
            ])
        {
            return invalid(
                "A compressor takes a threshold of −60 to 0 dB, ratio 1 to 20, knee 0 to 24 dB, attack 0.1 to 200 ms, release 5 to 2000 ms and makeup 0 to 24 dB.",
            );
        }
        if let Some(value) = self.limiter
            && !within(&[
                (value.ceiling_db, Limiter::CEILING_DB),
                (value.input_db, Limiter::INPUT_DB),
                (value.release_ms, Limiter::RELEASE_MS),
            ])
        {
            return invalid(
                "A limiter takes a ceiling of −24 to 0 dB, input ±24 dB and release 1 to 2000 ms.",
            );
        }
        if let Some(value) = self.utility
            && !within(&[
                (value.gain_db, Utility::GAIN_DB),
                (value.pan, Utility::PAN),
                (value.width, Utility::WIDTH),
            ])
        {
            return invalid("Utility takes gain of ±24 dB, pan −1 to 1 and width 0 to 2.");
        }
        self.check_space()
    }
}

impl Devices {
    fn check_space(&self) -> Result<(), EditError> {
        if let Some(value) = self.reverb
            && !(Reverb::DECAY_S.contains(&value.decay_s)
                && Reverb::DAMPING_HZ.contains(&value.damping_hz)
                && Reverb::MIX.contains(&value.mix))
        {
            return invalid(
                "Reverb takes a decay of 0.1 to 10 s, damping 500 Hz to 20 kHz and mix 0 to 1.",
            );
        }
        if let Some(value) = self.delay
            && !(Delay::TIME_MS.contains(&value.time_ms)
                && Delay::FEEDBACK.contains(&value.feedback)
                && Delay::DAMPING_HZ.contains(&value.damping_hz)
                && Delay::MIX.contains(&value.mix))
        {
            return invalid(
                "Delay takes a time of 20 to 2000 ms, feedback 0 to 0.9, damping 500 Hz to 20 kHz and mix 0 to 1.",
            );
        }
        Ok(())
    }
}

impl Preset {
    fn equalizer(self) -> Equalizer {
        use Shape::{Bell, HighShelf, LowCut, LowShelf};
        let cut = |frequency_hz| Band::new(LowCut, frequency_hz, 0.0, Band::flat_q());
        let band = Band::new;
        let bands = match self {
            Self::Clean => vec![
                cut(80.0),
                band(Bell, 300.0, -2.5, 1.0),
                band(Bell, 4_000.0, 2.0, 0.9),
                band(HighShelf, 10_000.0, 1.5, 0.7),
            ],
            Self::Podcast => vec![
                cut(70.0),
                band(LowShelf, 160.0, 2.5, 0.7),
                band(Bell, 350.0, -2.0, 1.0),
                band(Bell, 3_000.0, 1.5, 0.9),
            ],
            Self::Broadcast => vec![
                cut(100.0),
                band(Bell, 250.0, -3.0, 1.0),
                band(Bell, 3_200.0, 3.0, 0.8),
                band(HighShelf, 9_000.0, 2.5, 0.7),
            ],
            Self::MusicBed => vec![cut(40.0), band(HighShelf, 8_000.0, -1.5, 0.7)],
        };
        Equalizer {
            bands,
            output_db: 0.0,
        }
    }

    fn compressor(self) -> Compressor {
        let (threshold_db, ratio, makeup_db) = match self {
            Self::Clean => (-20.0, 3.0, 4.0),
            Self::Podcast => (-24.0, 4.0, 6.0),
            Self::Broadcast => (-28.0, 6.0, 9.0),
            Self::MusicBed => (-18.0, 2.0, 2.0),
        };
        Compressor {
            threshold_db,
            ratio,
            knee_db: 6.0,
            attack_ms: 8.0,
            release_ms: 120.0,
            makeup_db,
        }
    }
}

impl Effects {
    pub fn equalizer(&self) -> Equalizer {
        let own = self.devices.equalizer.clone();
        own.unwrap_or_else(|| self.preset.equalizer())
    }

    pub fn compressor(&self) -> Compressor {
        let own = self.devices.compressor;
        own.unwrap_or_else(|| self.preset.compressor())
    }

    pub fn limiter(&self) -> Limiter {
        self.devices.limiter.unwrap_or(Limiter {
            ceiling_db: -1.0,
            input_db: 0.0,
            release_ms: 80.0,
        })
    }

    pub fn utility(&self) -> Utility {
        self.devices.utility.unwrap_or(Utility::NEUTRAL)
    }

    pub fn reverb(&self) -> Reverb {
        self.devices.reverb.unwrap_or(Reverb::USUAL)
    }

    pub fn delay(&self) -> Delay {
        self.devices.delay.unwrap_or(Delay::USUAL)
    }

    /// Whether a device has settings of its own, different from the preset's.
    pub fn edited(&self, stage: Stage) -> bool {
        match stage {
            Stage::Cleanup => false,
            Stage::Equalizer => self.devices.equalizer.is_some(),
            Stage::Compressor => self.devices.compressor.is_some(),
            Stage::Limiter => self.devices.limiter.is_some(),
            Stage::Utility => self.devices.utility.is_some(),
            Stage::Reverb => self.devices.reverb.is_some(),
            Stage::Delay => self.devices.delay.is_some(),
        }
    }

    /// Goes back to the preset's settings for one device.
    pub fn reset(&mut self, stage: Stage) {
        match stage {
            Stage::Cleanup => {}
            Stage::Equalizer => self.devices.equalizer = None,
            Stage::Compressor => self.devices.compressor = None,
            Stage::Limiter => self.devices.limiter = None,
            Stage::Utility => self.devices.utility = None,
            Stage::Reverb => self.devices.reverb = None,
            Stage::Delay => self.devices.delay = None,
        }
    }

    pub(crate) fn check_devices(&self) -> Result<(), EditError> {
        self.devices.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_one_device_leaves_the_others_and_older_files_alone() {
        let old: Effects = serde_json::from_str(
            r#"{"preset":"podcast","order":["cleanup","equalizer","compressor","limiter"]}"#,
        )
        .unwrap();
        assert_eq!(old, Effects::new(Preset::Podcast));
        assert!(!serde_json::to_string(&old).unwrap().contains("devices"));
        assert!(!old.enabled(Stage::Utility), "added only when asked for");

        let mut effects = old.clone();
        effects.devices.compressor = Some(Compressor {
            ratio: 8.0,
            ..old.compressor()
        });
        effects.validate().unwrap();
        assert!(effects.edited(Stage::Compressor) && !effects.edited(Stage::Equalizer));
        assert_eq!(effects.equalizer(), old.equalizer());
        let saved = serde_json::to_string(&effects).unwrap();
        assert_eq!(serde_json::from_str::<Effects>(&saved).unwrap(), effects);
        effects.reset(Stage::Compressor);
        assert_eq!(effects, old);
    }

    #[test]
    fn a_room_goes_before_the_limiter_and_leaves_without_a_trace() {
        let plain = Effects::new(Preset::Podcast);
        let mut effects = plain.clone();
        assert!(!effects.rings(), "presets stay dry");
        effects.toggle(Stage::Reverb);
        effects.toggle(Stage::Delay);
        effects.devices.delay = Some(Delay::USUAL);
        effects.validate().unwrap();
        assert_eq!(effects.order.last(), Some(&Stage::Limiter));
        effects.toggle(Stage::Delay);
        effects.toggle(Stage::Reverb);
        assert!(!effects.rings(), "bypassed");
        effects.remove(Stage::Reverb);
        effects.remove(Stage::Delay);
        assert_eq!(effects, plain);
    }

    #[test]
    fn settings_outside_their_range_are_refused() {
        let effects = Effects::new(Preset::Clean);
        for frequency_hz in [0.0, 19.0, 24_000.0, f32::NAN, f32::INFINITY] {
            let mut bad = effects.clone();
            let mut equalizer = bad.equalizer();
            equalizer.bands[1].frequency_hz = frequency_hz;
            bad.devices.equalizer = Some(equalizer);
            assert!(bad.validate().is_err(), "{frequency_hz}");
        }
        let mut bad = effects.clone();
        bad.devices.compressor = Some(Compressor {
            attack_ms: f32::NAN,
            ..effects.compressor()
        });
        assert!(bad.validate().is_err());
        let mut bad = effects.clone();
        bad.devices.limiter = Some(Limiter {
            ceiling_db: 3.0,
            ..effects.limiter()
        });
        assert!(bad.validate().is_err());
        for feedback in [1.0, -0.1, f32::NAN] {
            let mut bad = effects.clone();
            bad.devices.delay = Some(Delay {
                feedback,
                ..Delay::USUAL
            });
            assert!(bad.validate().is_err(), "{feedback}");
        }
        for decay_s in [0.0, 60.0, f32::INFINITY] {
            let mut bad = effects.clone();
            bad.devices.reverb = Some(Reverb {
                decay_s,
                ..Reverb::USUAL
            });
            assert!(bad.validate().is_err(), "{decay_s}");
        }
        let mut bad = effects;
        bad.devices.utility = Some(Utility {
            width: -1.0,
            ..Utility::NEUTRAL
        });
        assert!(bad.validate().is_err());
    }
}
