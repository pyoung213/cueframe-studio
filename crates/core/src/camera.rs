use crate::{EditError, MAX_PROJECT_US, Micros, invalid};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    Linear,
    Smooth,
    Glide,
    Still,
}

impl Motion {
    fn progress(self, fraction: f64) -> f64 {
        match self {
            Self::Linear => fraction,
            Self::Smooth => fraction * fraction * (3. - 2. * fraction),
            Self::Glide => 1. - (1. - fraction).powi(4),
            Self::Still => 1.,
        }
    }
}

/// Bounds on the unzoomed canvas, measured from the upper left.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Focus {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Move {
    pub focus: Focus,
    pub zoom: f64,
    pub motion: Motion,
    pub start_us: Micros,
    pub arrive_us: Micros,
    pub leave_us: Micros,
    pub end_us: Micros,
}

/// Affine transform in millionths of the canvas, also used as a frame cache key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Framing {
    extra: u32,
    left: u32,
    top: u32,
}

impl Framing {
    pub fn pixels(self, width: u32, height: u32) -> (u32, u32, u32, u32) {
        let scale = |size: u32, value: u32| {
            ((u64::from(size) * u64::from(value) + 500_000) / 1_000_000) as u32
        };
        (
            scale(width, self.left),
            scale(height, self.top),
            width + scale(width, self.extra),
            height + scale(height, self.extra),
        )
    }
}

pub(crate) fn validate(moves: &[Move]) -> Result<(), EditError> {
    if moves.len() > 60 {
        return invalid("A clip supports up to 60 camera moves.");
    }
    let mut previous = 0;
    for item in moves {
        let Focus {
            x,
            y,
            width,
            height,
        } = item.focus;
        if !(x >= 0.
            && y >= 0.
            && width > 0.
            && height > 0.
            && x + width <= 1.
            && y + height <= 1.
            && (1.0..=3.0).contains(&item.zoom))
        {
            return invalid("Choose a focus rectangle inside the canvas and a zoom from 1 to 3.");
        }
        if !(previous <= item.start_us
            && item.start_us <= item.arrive_us
            && item.arrive_us <= item.leave_us
            && item.leave_us <= item.end_us
            && item.start_us < item.end_us
            && item.end_us <= MAX_PROJECT_US)
        {
            return invalid("Camera moves must be ordered with no overlap.");
        }
        previous = item.end_us;
    }
    Ok(())
}

impl crate::Clip {
    pub fn framing(&self, source_us: Micros) -> Framing {
        let Some(item) = self
            .camera
            .iter()
            .find(|item| (item.start_us..item.end_us).contains(&source_us))
        else {
            return Framing::default();
        };
        let progress = if source_us < item.arrive_us {
            item.motion.progress(
                (source_us - item.start_us) as f64 / (item.arrive_us - item.start_us) as f64,
            )
        } else if source_us < item.leave_us || item.motion == Motion::Still {
            1.
        } else {
            1. - item
                .motion
                .progress((source_us - item.leave_us) as f64 / (item.end_us - item.leave_us) as f64)
        };
        let Focus {
            x,
            y,
            width,
            height,
        } = item.focus;
        let zoom = item
            .zoom
            .min((0.86 / width).max(1.))
            .min((0.62 / height).max(1.));
        let units = |value: f64| (value * progress * 1_000_000.).round() as u32;
        let offset = |center: f64| units((center * zoom - 0.5).clamp(0., zoom - 1.));
        Framing {
            extra: units(zoom - 1.),
            left: offset(x + width / 2.),
            top: offset(y + height / 2.),
        }
    }
}
