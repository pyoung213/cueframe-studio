//! Opaque boxes that hide part of a picture clip, such as an email address or a token on
//! screen. Positions are fractions of the source picture and times are source time, so trims,
//! splits, zooms, placement and output size never move a box off what it hides.

use crate::camera::Focus;
use crate::{EditError, Micros, invalid};
use serde::{Deserialize, Serialize};

/// Where a box is at one moment of the source.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub at_us: Micros,
    pub area: Focus,
}

/// A box shown from `start_us` to `end_us` of the source. With several keys it moves in a
/// straight line from one to the next and holds the first and last outside them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mask {
    pub start_us: Micros,
    pub end_us: Micros,
    pub keys: Vec<Key>,
}

/// The most boxes one clip can carry.
pub const MAX_MASKS: usize = 16;
const MAX_KEYS: usize = 200;

fn inside(area: &Focus) -> bool {
    let Focus {
        x,
        y,
        width,
        height,
    } = *area;
    x >= 0. && y >= 0. && width > 0. && height > 0. && x + width <= 1. && y + height <= 1.
}

pub(crate) fn validate(masks: &[Mask]) -> Result<(), EditError> {
    if masks.len() > MAX_MASKS {
        return invalid("A clip can hide up to 16 areas.");
    }
    for mask in masks {
        let ordered = mask
            .keys
            .windows(2)
            .all(|pair| pair[0].at_us < pair[1].at_us);
        if mask.start_us >= mask.end_us
            || mask.keys.is_empty()
            || mask.keys.len() > MAX_KEYS
            || !ordered
            || !mask.keys.iter().all(|key| inside(&key.area))
        {
            return invalid(
                "A hidden area needs a time range and one or more positions inside the picture, in time order.",
            );
        }
    }
    Ok(())
}

impl Mask {
    /// The box at source time `t`, if the mask is showing then.
    pub fn at(&self, t: Micros) -> Option<Focus> {
        if t < self.start_us || t >= self.end_us {
            return None;
        }
        let next = self.keys.partition_point(|key| key.at_us <= t);
        let area = match (
            next.checked_sub(1).map(|i| &self.keys[i]),
            self.keys.get(next),
        ) {
            (Some(before), Some(after)) => {
                let f = (t - before.at_us) as f64 / (after.at_us - before.at_us) as f64;
                let mix = |a: f64, b: f64| a + (b - a) * f;
                Focus {
                    x: mix(before.area.x, after.area.x),
                    y: mix(before.area.y, after.area.y),
                    width: mix(before.area.width, after.area.width),
                    height: mix(before.area.height, after.area.height),
                }
            }
            (Some(only), None) | (None, Some(only)) => only.area,
            (None, None) => return None,
        };
        Some(area)
    }

    /// The same mask with the box at `area` from source time `at_us`, replacing a key there.
    pub fn with_key(&self, at_us: Micros, area: Focus) -> Self {
        let mut keys = self.keys.clone();
        keys.retain(|key| key.at_us != at_us);
        let index = keys.partition_point(|key| key.at_us < at_us);
        keys.insert(index, Key { at_us, area });
        Self {
            keys,
            ..self.clone()
        }
    }
}

impl crate::Clip {
    /// Every box hiding part of the picture at source time `t`, in fractions of the picture.
    pub fn hidden_at(&self, t: Micros) -> Vec<Focus> {
        self.masks.iter().filter_map(|mask| mask.at(t)).collect()
    }
}
