//! Where a clip's picture sits on the canvas and how fast its source plays.

use crate::{Clip, EditError, Micros, invalid};
use serde::{Deserialize, Serialize};

/// Fractions of the source cut away from each edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Crop {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// A picture's place on the canvas: the offset of its centre from the canvas centre (fractions
/// of the canvas width and height), its size relative to fitting the canvas, and its crop.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Picture {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub crop: Crop,
}

impl Default for Picture {
    fn default() -> Self {
        Self {
            x: 0.,
            y: 0.,
            scale: 1.,
            crop: Crop::default(),
        }
    }
}

/// [`Picture`] in millionths, comparable and hashable, for frame caches. The default is a
/// picture left where it fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub scale: u32,
    pub crop: [u32; 4],
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            scale: 1_000_000,
            crop: [0; 4],
        }
    }
}

pub const SCALE: std::ops::RangeInclusive<f64> = 0.1..=4.0;
pub const SPEED: std::ops::RangeInclusive<f64> = 0.25..=4.0;

impl Picture {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), EditError> {
        let Crop {
            left,
            top,
            right,
            bottom,
        } = self.crop;
        let edge = |v: f64| (0.0..=0.9).contains(&v);
        let ok = (-1.0..=1.0).contains(&self.x)
            && (-1.0..=1.0).contains(&self.y)
            && SCALE.contains(&self.scale)
            && [left, top, right, bottom].into_iter().all(edge)
            && left + right <= 0.9
            && top + bottom <= 0.9;
        if ok {
            Ok(())
        } else {
            invalid(
                "Keep the picture within a canvas of the centre, scale it 0.1 to 4 times and leave at least a tenth uncropped.",
            )
        }
    }

    pub fn placement(&self) -> Placement {
        let millionths = |v: f64| (v * 1_000_000.).round();
        let crop = |v: f64| millionths(v) as u32;
        Placement {
            x: millionths(self.x) as i32,
            y: millionths(self.y) as i32,
            scale: millionths(self.scale) as u32,
            crop: [
                crop(self.crop.left),
                crop(self.crop.top),
                crop(self.crop.right),
                crop(self.crop.bottom),
            ],
        }
    }
}

pub(crate) fn normal_speed() -> f64 {
    1.
}

#[allow(clippy::trivially_copy_pass_by_ref)]
pub(crate) fn is_normal_speed(speed: &f64) -> bool {
    (*speed - 1.).abs() < f64::EPSILON
}

pub(crate) fn check_speed(speed: f64) -> Result<(), EditError> {
    if SPEED.contains(&speed) {
        Ok(())
    } else {
        invalid("Play a clip from a quarter of normal speed to four times as fast.")
    }
}

impl Clip {
    /// How much source plays in `timeline_us` of the timeline at this clip's speed.
    pub fn scaled(&self, timeline_us: Micros) -> Micros {
        if is_normal_speed(&self.speed) {
            timeline_us
        } else {
            (timeline_us as f64 * self.speed).round() as Micros
        }
    }

    /// How long on the timeline `source_us` of source lasts at this clip's speed.
    pub fn unscaled(&self, source_us: Micros) -> Micros {
        if is_normal_speed(&self.speed) {
            source_us
        } else {
            (source_us as f64 / self.speed).round() as Micros
        }
    }

    /// How much of its source the clip plays.
    pub fn source_len(&self) -> Micros {
        self.scaled(self.duration_us)
    }

    /// Where the source playing at timeline time `t` is; times before the clip give its in-point.
    pub fn source_at(&self, t: Micros) -> Micros {
        self.source_in_us + self.scaled(t.saturating_sub(self.start_us))
    }

    /// The timeline time at which source time `source` plays.
    pub fn timeline_at(&self, source: Micros) -> Micros {
        self.start_us + self.unscaled(source.saturating_sub(self.source_in_us))
    }
}
