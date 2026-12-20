//! What part of the edit the timeline shows: its zoom, scroll and grid. Pixels are measured from
//! the left of the lanes, so one `Scale` serves drawing, hit testing and thumbnails alike.

use cueframe_core::Micros;

/// The closest zoom: one frame is wide enough to aim at.
pub const CLOSEST: f32 = 1200.0;
/// The widest zoom, unless the whole project needs more.
const WIDEST: f32 = 5.0;
pub const USUAL: f32 = 40.0;
/// Space left after the last clip when the whole project is framed.
const MARGIN: f32 = 24.0;
/// The narrowest gap between grid lines.
const GRID_PX: f64 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub px_per_s: f32,
    /// How far the left edge is into the edit, in pixels at this zoom.
    pub scroll: f64,
    /// How wide the lanes are on screen.
    pub width: f32,
}

impl Scale {
    pub fn new(width: f32) -> Self {
        Self {
            px_per_s: USUAL,
            scroll: 0.0,
            width: width.max(1.0),
        }
    }

    pub fn x(self, at: Micros) -> f32 {
        (at as f64 / 1e6 * f64::from(self.px_per_s) - self.scroll) as f32
    }

    pub fn us(self, x: f32) -> Micros {
        ((f64::from(x) + self.scroll).max(0.0) / f64::from(self.px_per_s) * 1e6).round() as Micros
    }

    /// How wide a length of time is.
    pub fn span(self, length: Micros) -> f32 {
        (length as f64 / 1e6 * f64::from(self.px_per_s)) as f32
    }

    /// How long a width is.
    pub fn length(self, px: f32) -> Micros {
        (f64::from(px.max(0.0)) / f64::from(self.px_per_s) * 1e6) as Micros
    }

    /// Everything there is to scroll over: the project and some room to add to it.
    pub fn content(self, duration: Micros) -> f64 {
        let seconds = (duration as f64 / 1e6 + 30.0).max(90.0);
        (seconds * f64::from(self.px_per_s)).max(f64::from(self.width))
    }

    /// The same view kept within a project of this length.
    pub fn within(self, duration: Micros) -> Self {
        let last = self.content(duration) - f64::from(self.width);
        Self {
            scroll: self.scroll.clamp(0.0, last.max(0.0)),
            ..self
        }
    }

    pub fn scrolled(self, to: f64, duration: Micros) -> Self {
        let scroll = if to.is_finite() { to } else { self.scroll };
        Self { scroll, ..self }.within(duration)
    }

    /// The pixels on screen, measured from the start of the edit.
    pub fn view(self) -> (f32, f32) {
        let left = self.scroll as f32;
        (left, left + self.width)
    }

    fn whole(self, duration: Micros) -> f32 {
        let room = (self.width - MARGIN).max(1.0);
        (f64::from(room) / (duration.max(1) as f64 / 1e6)).min(f64::from(CLOSEST)) as f32
    }

    pub fn widest(self, duration: Micros) -> f32 {
        self.whole(duration).min(WIDEST)
    }

    /// Zooms so the time at `anchor` stays at that pixel, unless that would show time before the
    /// start or past the end.
    pub fn zoomed(self, px_per_s: f32, anchor: f32, duration: Micros) -> Self {
        if !px_per_s.is_finite() {
            return self;
        }
        let px = px_per_s.clamp(self.widest(duration), CLOSEST);
        let seconds = (self.scroll + f64::from(anchor)) / f64::from(self.px_per_s);
        Self {
            px_per_s: px,
            scroll: seconds * f64::from(px) - f64::from(anchor),
            ..self
        }
        .within(duration)
    }

    /// Frames the whole project.
    pub fn fitted(self, duration: Micros) -> Self {
        Self {
            px_per_s: if duration == 0 {
                USUAL
            } else {
                self.whole(duration)
            },
            scroll: 0.0,
            ..self
        }
    }

    /// Grid lines to draw, as frame counts: the closest lines and the labelled ones.
    pub fn grid(self) -> (u64, u64) {
        let px = |frames: u64| frames as f64 / 30.0 * f64::from(self.px_per_s);
        let fine = [1, 3, 15, 30, 150, 300, 1800, 9000, 18_000, 108_000];
        let fine = fine
            .into_iter()
            .find(|step| px(*step) >= GRID_PX)
            .unwrap_or(108_000);
        let labelled = [
            3, 15, 30, 60, 150, 300, 450, 900, 1800, 3600, 9000, 18_000, 54_000, 108_000,
        ];
        let labelled = labelled
            .into_iter()
            .find(|step| step % fine == 0 && px(*step) >= 70.0)
            .unwrap_or(1_080_000);
        (fine, labelled)
    }

    /// The grid line nearest a time.
    pub fn nearest_line(self, at: Micros) -> Micros {
        let (step, _) = self.grid();
        let line = |index: u64| frame_us(index * step);
        let index = (at as f64 * 30.0 / 1e6 / step as f64).round() as u64;
        line(index)
    }
}

/// When a frame of the 30 fps grid starts, as stepping frame by frame finds it.
pub fn frame_us(frame: u64) -> Micros {
    frame * 1_000_000 / 30
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Micros = 1_000_000;

    #[test]
    fn zoom_holds_the_anchor_and_stays_within_the_edit() {
        let hour = 3600 * S;
        let mut scale = Scale::new(1100.0).scrolled(50_000.0, hour);
        let held = scale.us(700.0);
        for factor in [1.1, 1.4, 3.0, 0.5, 0.2, 2.0] {
            scale = scale.zoomed(scale.px_per_s * factor, 700.0, hour);
            assert!((scale.x(held) - 700.0).abs() < 1.0, "{scale:?}");
        }
        // Near the start there is nothing further left to show.
        let start = Scale::new(1100.0).zoomed(5.0, 700.0, 18 * S);
        assert!(start.scroll.abs() < f64::EPSILON);
    }

    #[test]
    fn any_project_length_keeps_a_usable_view() {
        for duration in [0, 1, 50_000, 18 * S, 3600 * S, 1000 * 3600 * S] {
            for width in [1.0, 722.0, 4000.0] {
                let fit = Scale::new(width).fitted(duration);
                assert!(fit.px_per_s.is_finite() && fit.px_per_s > 0.0);
                assert!(fit.px_per_s <= CLOSEST);
                if width > MARGIN + 1.0 {
                    assert!(fit.x(duration) <= width, "{duration} in {width}");
                }
                assert_eq!(fit.within(duration), fit);
                for px in [0.0, f32::NAN, f32::INFINITY, 1e9, fit.px_per_s * 2.0] {
                    let zoomed = fit.zoomed(px, width / 2.0, duration);
                    assert!(zoomed.scroll >= 0.0 && zoomed.px_per_s > 0.0);
                    // And back again: zooming out reaches the whole project.
                    let back = zoomed.zoomed(1e-9, 0.0, duration);
                    assert!(back.px_per_s <= fit.px_per_s * 1.001);
                }
                let (fine, labelled) = fit.grid();
                assert_eq!(labelled % fine, 0);
            }
        }
    }

    #[test]
    fn the_grid_follows_the_zoom_down_to_frames() {
        let at = |px| {
            Scale {
                px_per_s: px,
                ..Scale::new(1100.0)
            }
            .grid()
        };
        assert_eq!(at(40.0), (15, 60));
        assert_eq!(at(5.0), (150, 450));
        assert_eq!(at(CLOSEST), (1, 3));
        let close = Scale {
            px_per_s: CLOSEST,
            ..Scale::new(1100.0)
        };
        assert_eq!(close.nearest_line(1_030_000), frame_us(31));
    }
}
