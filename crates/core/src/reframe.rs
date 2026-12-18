//! Output shapes, and reframing a cut for one: each full-frame picture is scaled to fill the new
//! shape and slid to keep its camera's focus targets in view; camera moves follow the picture
//! into the new canvas. Targets that no longer fit are flagged on their clip until someone adjusts
//! its framing.

use crate::camera::Focus;
use crate::picture::{Picture, SCALE};
use crate::{Clip, Command, EditError, Micros, Project, TrackKind, invalid};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// The shape a cut is made for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aspect {
    #[default]
    Landscape,
    Portrait,
    Square,
}

impl Aspect {
    pub const ALL: [Self; 3] = [Self::Landscape, Self::Portrait, Self::Square];

    /// The output size every preview, export and agent frame of this shape is scaled from.
    pub fn canvas(self) -> (u32, u32) {
        match self {
            Self::Landscape => (1920, 1080),
            Self::Portrait => (1080, 1920),
            Self::Square => (1080, 1080),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Landscape => "Landscape",
            Self::Portrait => "Portrait",
            Self::Square => "Square",
        }
    }

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub(crate) fn is_landscape(&self) -> bool {
        *self == Self::Landscape
    }
}

/// Where a picture lands on a canvas, in canvas pixels: its centre and size before cropping.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placed {
    centre: (f64, f64),
    size: (f64, f64),
    canvas: (f64, f64),
}

impl Placed {
    pub(crate) fn new(canvas: (u32, u32), source: (u32, u32), picture: &Picture) -> Self {
        let (cw, ch) = (f64::from(canvas.0), f64::from(canvas.1));
        let (sw, sh) = (f64::from(source.0.max(1)), f64::from(source.1.max(1)));
        let fit = if sw * ch >= sh * cw {
            (cw, sh * cw / sw)
        } else {
            (sw * ch / sh, ch)
        };
        Self {
            centre: (cw / 2. + picture.x * cw, ch / 2. + picture.y * ch),
            size: (fit.0 * picture.scale, fit.1 * picture.scale),
            canvas: (cw, ch),
        }
    }

    /// Whether the picture fills the whole canvas, give or take a pixel.
    fn covers(self) -> bool {
        let (half_w, half_h) = (self.size.0 / 2., self.size.1 / 2.);
        self.centre.0 - half_w <= 1.
            && self.centre.1 - half_h <= 1.
            && self.centre.0 + half_w >= self.canvas.0 - 1.
            && self.centre.1 + half_h >= self.canvas.1 - 1.
    }

    /// A point of the source, in fractions of it, as fractions of the canvas.
    pub(crate) fn to_canvas(self, (u, v): (f64, f64)) -> (f64, f64) {
        (
            (self.centre.0 + (u - 0.5) * self.size.0) / self.canvas.0,
            (self.centre.1 + (v - 0.5) * self.size.1) / self.canvas.1,
        )
    }

    /// A point of the canvas, in fractions of it, as fractions of the source.
    fn to_source(self, (x, y): (f64, f64)) -> (f64, f64) {
        (
            (x * self.canvas.0 - self.centre.0) / self.size.0 + 0.5,
            (y * self.canvas.1 - self.centre.1) / self.size.1 + 0.5,
        )
    }
}

/// How much past the canvas a filled picture reaches, so rounding never shows an edge.
const OVERSCAN: f64 = 1.02;

/// A box as `[left, top, right, bottom]`.
type Bounds = [f64; 4];

fn bounds(focus: Focus) -> Bounds {
    [
        focus.x,
        focus.y,
        focus.x + focus.width,
        focus.y + focus.height,
    ]
}

fn through(bounds: Bounds, map: impl Fn((f64, f64)) -> (f64, f64)) -> Bounds {
    let (left, top) = map((bounds[0], bounds[1]));
    let (right, bottom) = map((bounds[2], bounds[3]));
    [left, top, right, bottom]
}

fn union(a: Bounds, b: Bounds) -> Bounds {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// How far a picture `size` wide can slide from the centre of a `canvas` and still cover it,
/// as a fraction of the canvas; a move offsets the picture's centre by `-(centre - 0.5) × size`.
fn slide(centre: f64, size: f64, canvas: f64) -> f64 {
    let reach = ((size - canvas) / 2. / canvas).clamp(0., 1.);
    (-(centre - 0.5) * size / canvas).clamp(-reach, reach)
}

/// Rounds to millionths, as placements are compared.
fn exact(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// A box mapped into the new canvas, kept inside it: the part that shows, or the box slid inside
/// when hardly any of it does. True when less than all of it fits.
fn kept(mapped: Bounds) -> (Focus, bool) {
    let inside = [
        mapped[0].max(0.),
        mapped[1].max(0.),
        mapped[2].min(1.),
        mapped[3].min(1.),
    ];
    let (width, height) = (mapped[2] - mapped[0], mapped[3] - mapped[1]);
    let (shown_w, shown_h) = (inside[2] - inside[0], inside[3] - inside[1]);
    let cropped = shown_w < width * 0.99 || shown_h < height * 0.99;
    let focus = if shown_w > 0.02 && shown_h > 0.02 {
        Focus {
            x: exact(inside[0]),
            y: exact(inside[1]),
            width: exact(shown_w).min(1. - exact(inside[0])),
            height: exact(shown_h).min(1. - exact(inside[1])),
        }
    } else {
        let (w, h) = (exact(width.min(1.)), exact(height.min(1.)));
        Focus {
            x: exact(mapped[0]).clamp(0., 1. - w),
            y: exact(mapped[1]).clamp(0., 1. - h),
            width: w,
            height: h,
        }
    };
    (focus, cropped)
}

impl Clip {
    /// Reframes one picture clip from `from` to `to` for a source `source` pixels in size.
    /// Returns whether a focus target no longer fits.
    fn reframe(&mut self, from: (u32, u32), to: (u32, u32), source: (u32, u32)) -> bool {
        let before = Placed::new(from, source, &self.picture);
        // A full-frame picture fills the new shape; a smaller or cropped one keeps its place.
        let full = self.picture.crop == crate::picture::Crop::default() && before.covers();
        if self.picture.is_default() || full {
            // What the shot is about: its focus targets, or all of the picture it showed.
            let interest = self
                .camera
                .iter()
                .map(|m| through(bounds(m.focus), |p| before.to_source(p)))
                .reduce(union)
                .unwrap_or_else(|| {
                    through([0., 0., 1., 1.], |p| before.to_source(p)).map(|v| v.clamp(0., 1.))
                });
            let fitted = Placed::new(to, source, &Picture::default());
            let (cw, ch) = (f64::from(to.0), f64::from(to.1));
            // Frames round pictures down to even pixels, so a little overscan keeps the edges
            // covered at every output size; a picture the shape of the canvas already fills it.
            let cover = (cw / fitted.size.0).max(ch / fitted.size.1);
            let scale = if cover < 1. + 1e-6 {
                1.
            } else {
                (cover * OVERSCAN).clamp(*SCALE.start(), *SCALE.end())
            };
            let size = (fitted.size.0 * scale, fitted.size.1 * scale);
            self.picture = Picture {
                x: exact(slide(f64::midpoint(interest[0], interest[2]), size.0, cw)),
                y: exact(slide(f64::midpoint(interest[1], interest[3]), size.1, ch)),
                scale: exact(scale),
                ..Picture::default()
            };
        }
        let after = Placed::new(to, source, &self.picture);
        let mut cropped = false;
        for item in &mut self.camera {
            let mapped = through(bounds(item.focus), |p| after.to_canvas(before.to_source(p)));
            let (focus, lost) = kept(mapped);
            item.focus = focus;
            cropped |= lost;
        }
        cropped
    }
}

impl Project {
    /// Makes the cut for `aspect`. `sources` gives picture sizes by asset; a picture missing from
    /// it is taken to be the shape of the canvas it was made for.
    pub(crate) fn reframe(
        &mut self,
        aspect: Aspect,
        sources: &BTreeMap<Uuid, [u32; 2]>,
    ) -> Result<(), EditError> {
        if aspect == self.aspect {
            return invalid(&format!(
                "This cut is already {}.",
                aspect.name().to_lowercase()
            ));
        }
        let (from, to) = (self.aspect.canvas(), aspect.canvas());
        for track in self
            .tracks
            .iter_mut()
            .filter(|t| t.kind == TrackKind::Video)
        {
            for clip in &mut track.clips {
                let source = sources.get(&clip.asset_id).map_or(from, |s| (s[0], s[1]));
                clip.check_framing = clip.reframe(from, to, source);
                crate::camera::validate(&clip.camera)?;
                clip.picture.validate()?;
            }
        }
        self.aspect = aspect;
        Ok(())
    }

    /// Clips whose focus targets did not fit when the cut was reframed, with their timeline
    /// span, until their framing is adjusted.
    pub fn framing_to_check(&self) -> Vec<(Uuid, Uuid, Micros, Micros)> {
        self.tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(move |c| (t, c)))
            .filter(|(_, c)| c.check_framing)
            .map(|(t, c)| (t.id, c.id, c.start_us, c.start_us + c.duration_us))
            .collect()
    }

    /// Adjusting a clip's placement or camera settles its framing.
    pub(crate) fn framing_adjusted(&mut self, command: &Command) {
        let (Command::ClipPicture { track, clip, .. }
        | Command::SetCamera { track, clip, .. }
        | Command::CameraFocus { track, clip, .. }) = command
        else {
            return;
        };
        if let Some(found) = self
            .tracks
            .iter_mut()
            .filter(|t| t.id == *track)
            .flat_map(|t| &mut t.clips)
            .find(|c| c.id == *clip)
        {
            found.check_framing = false;
        }
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)]
pub(crate) fn is_false(value: &bool) -> bool {
    !*value
}
