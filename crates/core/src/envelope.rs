use crate::{Clip, EditError, Micros, Track, TrackKind, invalid};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GainPoint {
    pub source_us: Micros,
    pub level: f32,
    /// Shape of the segment from here to the next point. Zero is linear.
    #[serde(default)]
    pub bend: f32,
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

impl Parameter {
    pub const TONE: [Self; 4] = [Self::Warmth, Self::Clarity, Self::Air, Self::Evenness];
}

impl Track {
    pub fn active_tone(&self) -> crate::Tone {
        if self.effects.is_some() {
            self.preset_tone
        } else {
            self.tone
        }
    }

    pub fn parameters(&self) -> &'static [Parameter] {
        use Parameter::{Air, Clarity, DeEss, Evenness, Pan, Volume, Warmth};
        match self.kind {
            TrackKind::Video => &[],
            TrackKind::Music => &[Volume, Pan],
            _ => &[Volume, Pan, DeEss, Warmth, Clarity, Air, Evenness],
        }
    }
    pub fn baseline(&self, parameter: Parameter) -> f32 {
        match parameter {
            Parameter::Volume => 1.0,
            Parameter::Pan => 0.5,
            Parameter::DeEss => self.de_ess,
            Parameter::Warmth => self.active_tone().warmth.midpoint(1.0),
            Parameter::Clarity => self.active_tone().clarity.midpoint(1.0),
            Parameter::Air => self.active_tone().air.midpoint(1.0),
            Parameter::Evenness => self.active_tone().evenness,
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
    left.interpolate(*right, fraction)
}

impl GainPoint {
    pub const MAX_BEND: f32 = 0.96;

    pub fn interpolate(self, right: Self, fraction: f32) -> f32 {
        let weight = if self.bend == 0.0 {
            fraction
        } else {
            let early = fraction * (1.0 + self.bend);
            early / (early + (1.0 - fraction) * (1.0 - self.bend))
        };
        self.level + weight * (right.level - self.level)
    }

    // Restrict the rational easing function to a trimmed interval without changing its shape.
    pub(crate) fn restricted_bend(self, right: Self, start: Micros, end: Micros) -> f32 {
        let fraction =
            |time| (time - self.source_us) as f32 / (right.source_us - self.source_us) as f32;
        let from = fraction(start);
        let to = fraction(end);
        self.bend * (to - from) / (1.0 + self.bend * (from + to - 1.0))
    }
}

/// Adds a point on the curve at a time inside it, leaving what is heard unchanged. Returns the
/// point's index, or the existing point already there.
pub fn insert_on_curve(points: &mut Vec<GainPoint>, source_us: Micros) -> usize {
    let index = points.partition_point(|point| point.source_us < source_us);
    if index == 0 || index == points.len() || points[index].source_us == source_us {
        return index.min(points.len().saturating_sub(1));
    }
    let (left, right) = (points[index - 1], points[index]);
    let level = gain_at(points, source_us);
    let after = left.restricted_bend(right, source_us, right.source_us);
    points[index - 1].bend = left.restricted_bend(right, left.source_us, source_us);
    points.insert(
        index,
        GainPoint {
            source_us,
            level,
            bend: after,
        },
    );
    index
}

pub(crate) fn validate_points(points: &[GainPoint]) -> Result<(), EditError> {
    if points.iter().any(|point| {
        !(0.0..=1.0).contains(&point.level)
            || !(-GainPoint::MAX_BEND..=GainPoint::MAX_BEND).contains(&point.bend)
    }) || points
        .windows(2)
        .any(|pair| pair[0].source_us >= pair[1].source_us)
    {
        return invalid(
            "Automation requires increasing times, levels from 0 to 1 and bends from -0.96 to 0.96.",
        );
    }
    Ok(())
}

impl Clip {
    pub(crate) fn swap_tone_curves(&mut self) {
        for parameter in Parameter::TONE {
            let active = self.curves.remove(&parameter);
            if let Some(points) = self.inactive_tone_curves.remove(&parameter) {
                self.curves.insert(parameter, points);
            }
            if let Some(points) = active {
                self.inactive_tone_curves.insert(parameter, points);
            }
        }
    }

    pub fn curve(&self, parameter: Parameter) -> &[GainPoint] {
        if parameter == Parameter::Volume {
            &self.automation
        } else {
            self.curves.get(&parameter).map_or(&[], Vec::as_slice)
        }
    }

    /// Anchor both edges at the heard level, even after a cut through a ramp.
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
            bend: 0.0,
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
            bend: 0.0,
            source_us: end,
            level: level(end),
        });
        // Interior points already carry their outgoing shape.
        for index in [0, points.len() - 2] {
            let from = points[index].source_us;
            let to = points[index + 1].source_us;
            let next = curve.partition_point(|point| point.source_us <= from);
            if next > 0 && next < curve.len() {
                points[index].bend = curve[next - 1].restricted_bend(curve[next], from, to);
            }
        }
        if parameter == Parameter::Volume && curve.is_empty() {
            if self.fade_in_us > 0 {
                points[0].level = 0.0;
                points.push(GainPoint {
                    bend: 0.0,
                    source_us: start + self.scaled(self.fade_in_us),
                    level: 1.0,
                });
            }
            if self.fade_out_us > 0 {
                points[1].level = 0.0;
                points.push(GainPoint {
                    bend: 0.0,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_added_on_a_bent_curve_changes_nothing_heard() {
        let point = |source_us, level, bend| GainPoint {
            source_us,
            level,
            bend,
        };
        let before = vec![point(0, 0.0, 0.7), point(1_000_000, 1.0, 0.0)];
        let mut after = before.clone();
        assert_eq!(insert_on_curve(&mut after, 300_000), 1);
        assert_eq!(after.len(), 3);
        for at in (0..=1_000_000).step_by(50_000) {
            assert!((gain_at(&before, at) - gain_at(&after, at)).abs() < 1e-4);
        }
        assert_eq!(insert_on_curve(&mut after, 300_000), 1, "already there");
        assert_eq!(insert_on_curve(&mut after, 2_000_000), 2, "past the end");
        assert_eq!(after.len(), 3);
    }
}
