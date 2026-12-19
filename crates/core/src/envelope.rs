use crate::{Clip, EditError, Micros, invalid};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GainPoint {
    pub source_us: Micros,
    pub level: f32,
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
        return invalid("Gain points must be in time order and between silence and full volume.");
    }
    Ok(())
}

impl Clip {
    /// Anchor both edges at the heard level, even after a cut through a ramp.
    pub fn visible_gain(&self) -> Vec<GainPoint> {
        let start = self.source_in_us;
        let end = start + self.source_len();
        let mut points = vec![GainPoint {
            source_us: start,
            level: gain_at(&self.automation, start),
        }];
        points.extend(
            self.automation
                .iter()
                .copied()
                .filter(|point| point.source_us > start && point.source_us < end),
        );
        points.push(GainPoint {
            source_us: end,
            level: gain_at(&self.automation, end),
        });
        if self.automation.is_empty() {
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
