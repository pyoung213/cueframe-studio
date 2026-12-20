use crate::EditError;
use serde::{Deserialize, Serialize};

/// The few knobs a person sees for a track's sound. The audio crate turns them into a
/// hidden processing chain; the project stores only these values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tone {
    /// −1 thin … +1 warm (low body).
    pub warmth: f32,
    /// −1 soft … +1 clear (speech presence, less mud).
    pub clarity: f32,
    /// −1 dark … +1 airy (top-end sheen).
    pub air: f32,
    /// 0 natural dynamics … 1 even, broadcast-style levels.
    pub evenness: f32,
}

impl Tone {
    /// What a new narration or recording track starts with.
    pub const VOICE: Self = Self {
        warmth: 0.0,
        clarity: 0.3,
        air: 0.2,
        evenness: 0.5,
    };

    pub fn validate(&self) -> Result<(), EditError> {
        let bipolar = |v: f32| v.is_finite() && (-1.0..=1.0).contains(&v);
        if bipolar(self.warmth)
            && bipolar(self.clarity)
            && bipolar(self.air)
            && self.evenness.is_finite()
            && (0.0..=1.0).contains(&self.evenness)
        {
            Ok(())
        } else {
            Err(EditError::Invalid(
                "Warmth, clarity and air go from −1 to 1; evenness from 0 to 1.".into(),
            ))
        }
    }
}

/// A ready-made sound for a track, used instead of the tone knobs when a person picks one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// Rumble cut, de-mud, presence, gentle compression.
    Clean,
    /// Warmer and closer, with firmer levels.
    Podcast,
    /// Bright, dense and loud, like radio.
    Broadcast,
    /// For music under speech: rumble cut, slightly darker, gentle glue.
    MusicBed,
}

impl Preset {
    pub const ALL: [Self; 4] = [Self::Clean, Self::Podcast, Self::Broadcast, Self::MusicBed];

    pub fn name(self) -> &'static str {
        match self {
            Self::Clean => "Clean",
            Self::Podcast => "Podcast",
            Self::Broadcast => "Broadcast",
            Self::MusicBed => "Music bed",
        }
    }
}

/// One stage of a preset's chain, in the order a person may rearrange.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Cleanup,
    Equalizer,
    Compressor,
    Limiter,
    /// Level, balance and width. Off until someone adds it.
    Utility,
}

impl Stage {
    pub const ALL: [Self; 5] = [
        Self::Cleanup,
        Self::Equalizer,
        Self::Compressor,
        Self::Limiter,
        Self::Utility,
    ];
    /// What a new preset runs.
    const USUAL: [Self; 4] = [
        Self::Cleanup,
        Self::Equalizer,
        Self::Compressor,
        Self::Limiter,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Cleanup => "Cleanup",
            Self::Equalizer => "EQ",
            Self::Compressor => "Compressor",
            Self::Limiter => "Limiter",
            Self::Utility => "Utility",
        }
    }
}

/// A track's advanced sound: a preset whose stages run in `order`. Stages left out are off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effects {
    pub preset: Preset,
    pub order: Vec<Stage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bypassed: Vec<Stage>,
    /// Settings that replace the preset's. Schema 29.
    #[serde(default, skip_serializing_if = "crate::devices::Devices::is_default")]
    pub devices: crate::devices::Devices,
}

impl Effects {
    /// The preset with every stage in its usual order.
    pub fn new(preset: Preset) -> Self {
        Self {
            preset,
            order: Stage::USUAL.to_vec(),
            bypassed: Vec::new(),
            devices: crate::devices::Devices::default(),
        }
    }

    pub fn all_stages(&self) -> Vec<Stage> {
        self.order
            .iter()
            .copied()
            .chain(
                Stage::ALL
                    .into_iter()
                    .filter(|stage| !self.order.contains(stage)),
            )
            .collect()
    }
    pub fn enabled(&self, stage: Stage) -> bool {
        self.order.contains(&stage) && !self.bypassed.contains(&stage)
    }
    pub fn toggle(&mut self, stage: Stage) {
        if self.enabled(stage) {
            self.bypassed.push(stage);
        } else if self.order.contains(&stage) {
            self.bypassed.retain(|item| *item != stage);
        } else {
            self.order.push(stage);
        }
    }
    pub fn move_stage(&mut self, stage: Stage, to: usize) {
        if let Some(index) = self.order.iter().position(|item| *item == stage)
            && to < self.order.len()
        {
            self.order.remove(index);
            self.order.insert(to, stage);
        }
    }

    pub fn validate(&self) -> Result<(), EditError> {
        if self.bypassed.iter().enumerate().any(|(index, item)| {
            !self.order.contains(item) || self.bypassed[..index].contains(item)
        }) {
            return Err(EditError::Invalid(
                "Only installed devices can be bypassed once.".into(),
            ));
        }
        let unique = self
            .order
            .iter()
            .enumerate()
            .all(|(i, stage)| !self.order[..i].contains(stage));
        if self.order.is_empty() || !unique {
            return Err(EditError::Invalid(
                "An effect chain needs one to five different stages.".into(),
            ));
        }
        self.check_devices()
    }
}
