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
