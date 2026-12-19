use crate::{Clip, EditError, Micros, Track, TrackKind, invalid};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GainPoint {
    pub source_us: Micros,
    pub level: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Parameter {
    #[default]
    Volume,
    Pan,
    DeEss,
    Warmth,
    Clarity,
    Air,
    Evenness,
}

impl std::fmt::Display for Parameter {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str(match self {
            Self::Volume => "Volume",
            Self::Pan => "Pan",
            Self::DeEss => "De-esser",
            Self::Warmth => "Warmth",
            Self::Clarity => "Clarity",
            Self::Air => "Air",
            Self::Evenness => "Evenness",
        })
    }
}

impl Track {
    pub fn parameters(&self) -> &'static [Parameter] {
        use Parameter::{Air, Clarity, DeEss, Evenness, Pan, Volume, Warmth};
        match self.kind {
            TrackKind::Video => &[],
            TrackKind::Music => &[Volume, Pan],
            _ if self.effects.is_some() => &[Volume, Pan, DeEss],
            _ => &[Volume, Pan, DeEss, Warmth, Clarity, Air, Evenness],
        }
    }
    pub fn baseline(&self, parameter: Parameter) -> f32 {
        match parameter {
            Parameter::Volume => 1.0,
            Parameter::Pan => 0.5,
            Parameter::DeEss => self.de_ess,
            Parameter::Warmth => self.tone.warmth.midpoint(1.0),
            Parameter::Clarity => self.tone.clarity.midpoint(1.0),
            Parameter::Air => self.tone.air.midpoint(1.0),
            Parameter::Evenness => self.tone.evenness,
        }
    }
}

pub fn gain_at(points: &[GainPoint], source_us: Micros) -> f32 {
    let index = points.partition_point(|point| point.source_us <= source_us);
    if index == 0 {
        return points.first().map_or(1.0, |point| point.level);
    }
    let left = points[index - 1];
    let Some(right) = points.get(index) else {
        return left.level;
    };
    let fraction = (source_us - left.source_us) as f32 / (right.source_us - left.source_us) as f32;
    left.level + fraction * (right.level - left.level)
}

pub(crate) fn validate_points(points: &[GainPoint]) -> Result<(), EditError> {
    if points
        .iter()
        .any(|point| !(0.0..=1.0).contains(&point.level))
        || points
            .windows(2)
            .any(|pair| pair[0].source_us >= pair[1].source_us)
    {
        return invalid("Automation points must be in time order with values between 0 and 1.");
    }
    Ok(())
}

impl Clip {
    /// Anchor both edges at the heard level, even after a cut through a ramp.
    pub fn curve(&self, parameter: Parameter) -> &[GainPoint] {
        if parameter == Parameter::Volume {
            &self.automation
        } else {
            self.curves.get(&parameter).map_or(&[], Vec::as_slice)
        }
    }

    pub fn visible_curve(&self, parameter: Parameter, baseline: f32) -> Vec<GainPoint> {
        let curve = self.curve(parameter);
        let level = |source| {
            if curve.is_empty() {
                baseline
            } else {
                gain_at(curve, source)
            }
        };
        let start = self.source_in_us;
        let end = start + self.source_len();
        let mut points = vec![GainPoint {
            source_us: start,
            level: level(start),
        }];
        points.extend(
            curve
                .iter()
                .copied()
                .filter(|point| point.source_us > start && point.source_us < end),
        );
        points.push(GainPoint {
            source_us: end,
            level: level(end),
        });
        if parameter == Parameter::Volume && curve.is_empty() {
            if self.fade_in_us > 0 {
                points[0].level = 0.0;
                points.push(GainPoint {
                    source_us: start + self.scaled(self.fade_in_us),
                    level: 1.0,
                });
            }
            if self.fade_out_us > 0 {
                points[1].level = 0.0;
                points.push(GainPoint {
                    source_us: start + self.scaled(self.duration_us - self.fade_out_us),
                    level: 1.0,
                });
            }
            points.sort_by_key(|point| point.source_us);
            points.dedup_by_key(|point| point.source_us);
        }
        points
    }
}
