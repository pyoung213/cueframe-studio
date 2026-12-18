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
    /// How much to darken everything outside the focus, 0 (none) to 0.8. Schema 17.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dim: f64,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &f64) -> bool {
    *value == 0.
}

/// Easing in and back out takes this long, or a fifth of a short move each.
const RAMP_US: Micros = 600_000;

impl Move {
    /// A smooth move to `focus` from `from_us` to `to_us` (source time): eases in, holds and
    /// returns to the full frame.
    pub fn around(focus: Focus, zoom: f64, dim: f64, from_us: Micros, to_us: Micros) -> Self {
        let ramp = RAMP_US.min(to_us.saturating_sub(from_us) / 5);
        Self {
            focus,
            zoom,
            motion: Motion::Smooth,
            start_us: from_us,
            arrive_us: from_us + ramp,
            leave_us: to_us - ramp,
            end_us: to_us,
            dim,
        }
    }

    /// The same move stretched to run from `from_us` to `to_us`, keeping how long it takes to
    /// ease in and out where they still fit.
    pub fn spanning(&self, from_us: Micros, to_us: Micros) -> Self {
        let span = to_us.saturating_sub(from_us);
        let ramp_in = (self.arrive_us - self.start_us).min(span / 2);
        let ramp_out = (self.end_us - self.leave_us).min(span - ramp_in);
        Self {
            start_us: from_us,
            arrive_us: from_us + ramp_in,
            leave_us: to_us - ramp_out,
            end_us: to_us,
            ..*self
        }
    }
}

/// `moves` with `item` added in time order.
pub fn with(moves: &[Move], item: Move) -> Vec<Move> {
    let mut all = moves.to_vec();
    let at = all.partition_point(|m| m.start_us < item.start_us);
    all.insert(at, item);
    all
}

/// Affine transform in millionths of the canvas, also used as a frame cache key, with how
/// much to darken outside the focus at that moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Framing {
    extra: u32,
    left: u32,
    top: u32,
    /// Darkening outside `focus`, in millionths, already eased.
    dim: u32,
    /// The focus on the unzoomed canvas: x, y, width and height in millionths.
    focus: [u32; 4],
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

    /// How dark to make everything outside the focus (0–1) and the focus in a `width` ×
    /// `height` output once zoomed: x, y, width and height in pixels. `None` without dimming.
    pub fn dimmed(self, width: u32, height: u32) -> Option<(f32, [i64; 4])> {
        if self.dim == 0 {
            return None;
        }
        let (left, top, zoomed_width, zoomed_height) = self.pixels(width, height);
        let along = |size: u32, value: u32| {
            ((u64::from(size) * u64::from(value) + 500_000) / 1_000_000) as i64
        };
        let [x, y, w, h] = self.focus;
        Some((
            self.dim as f32 / 1_000_000.,
            [
                along(zoomed_width, x) - i64::from(left),
                along(zoomed_height, y) - i64::from(top),
                along(zoomed_width, w),
                along(zoomed_height, h),
            ],
        ))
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
            && (1.0..=3.0).contains(&item.zoom)
            && (0.0..=0.8).contains(&item.dim))
        {
            return invalid(
                "Choose a focus rectangle inside the canvas, a zoom from 1 to 3 and dimming up to 0.8.",
            );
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
        let whole = |value: f64| (value * 1_000_000.).round() as u32;
        let dim = units(item.dim);
        Framing {
            extra: units(zoom - 1.),
            left: offset(x + width / 2.),
            top: offset(y + height / 2.),
            dim,
            focus: if dim == 0 {
                [0; 4]
            } else {
                [whole(x), whole(y), whole(width), whole(height)]
            },
        }
    }
}
